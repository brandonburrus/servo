//! Opt-in OTLP trace export shared by every session in a process.
//!
//! Tracing observes committed events after the durable write has succeeded. It
//! is never a durable sink: an unreachable collector, a full queue, or a stalled
//! export cannot fail or block a session.

use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use opentelemetry::trace::{
    Span, SpanBuilder, SpanContext, SpanKind, Status, TraceContextExt, Tracer, TracerProvider as _,
};
use opentelemetry::{Array, Context, KeyValue, StringValue, Value};
#[cfg(feature = "otlp")]
use opentelemetry_http::{Bytes, HttpClient, HttpError, Request, Response, ResponseBodyTooLarge};
#[cfg(feature = "otlp")]
use opentelemetry_otlp::{
    RetryPolicy, SpanExporter as OtlpExporter, WithExportConfig, WithHttpConfig, WithTonicConfig,
};
use opentelemetry_sdk::Resource;
use opentelemetry_sdk::trace::{
    SdkTracer, SdkTracerProvider, SpanData, SpanExporter as SdkSpanExporter, SpanProcessor,
};
use servo_agent_sdk::{EventPayload, HookPoint, SessionId, TurnReason, Usage};

use crate::config::OtlpConfig;
#[cfg(any(feature = "otlp", test))]
use crate::config::OtlpProtocol;
use crate::plugins::RedactionBoundary;
use crate::redact::Redactions;

/// The one warning a process emits when trace export fails.
pub const TELEMETRY_WARNING_CODE: &str = "telemetry.export";
/// The fixed warning text. It never includes the endpoint or exporter error.
pub const TELEMETRY_WARNING_MESSAGE: &str =
    "trace export failed; spans are dropped until a retry succeeds, and the session continues";

/// How long export waits after a failure before it is tried again, doubled for
/// each failure in a row up to [`RETRY_MAX`].
const RETRY_FIRST: Duration = Duration::from_secs(1);
const RETRY_MAX: Duration = Duration::from_secs(60);
/// How long one export attempt may take before it is treated as failed.
const EXPORT_TIMEOUT: Duration = Duration::from_secs(2);
/// How long a session-end flush waits for queued spans.
const FLUSH_TIMEOUT: Duration = Duration::from_millis(500);
/// How long a session-end acknowledgement may take while the worker is already
/// inside an export. Two export windows cover the one in flight and the final
/// batch, so a late failure can latch before the session releases its log.
const SESSION_FLUSH_TIMEOUT: Duration = Duration::from_secs(4);
/// How many spans may wait in the export queue.
const QUEUE_CAPACITY: usize = 1024;
/// The largest batch sent in one export request.
const MAX_BATCH: usize = 256;
/// How long the worker waits for more spans before exporting a partial batch.
const BATCH_WINDOW: Duration = Duration::from_millis(100);
/// Maximum response body accepted from an OTLP/HTTP collector.
#[cfg(feature = "otlp")]
const MAX_RESPONSE_BODY_BYTES: usize = 4 * 1024 * 1024;

/// A failure to build the configured exporter.
#[derive(Debug)]
pub struct TelemetryError {
    reason: &'static str,
}

impl TelemetryError {
    fn new(reason: &'static str) -> Self {
        Self { reason }
    }

    /// A fixed description that never includes the endpoint or an internal error.
    #[must_use]
    pub fn reason(&self) -> &'static str {
        self.reason
    }
}

impl fmt::Display for TelemetryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.reason)
    }
}

impl std::error::Error for TelemetryError {}

#[derive(Debug, Default)]
struct WarningState {
    pending: bool,
    claimed: Option<SessionId>,
    consumed: bool,
}

/// Export failed and is not tried again before `delay` has passed.
#[derive(Clone, Copy, Debug)]
struct Pause {
    since: Instant,
    delay: Duration,
}

#[derive(Debug, Default)]
struct Latch {
    /// Whether export has ever failed, which is what the one warning reports.
    failed: AtomicBool,
    pause: Mutex<Option<Pause>>,
    warning: Mutex<WarningState>,
}

impl Latch {
    fn pause(&self) -> std::sync::MutexGuard<'_, Option<Pause>> {
        self.pause.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_paused_at(&self, now: Instant) -> bool {
        self.pause()
            .is_some_and(|pause| now.saturating_duration_since(pause.since) < pause.delay)
    }

    fn is_paused(&self) -> bool {
        self.is_paused_at(Instant::now())
    }

    fn fail_at(&self, now: Instant) {
        {
            let mut pause = self.pause();
            let delay = pause.map_or(RETRY_FIRST, |last| (last.delay * 2).min(RETRY_MAX));
            *pause = Some(Pause { since: now, delay });
        }
        self.warn_once();
    }

    fn recover(&self) {
        *self.pause() = None;
    }

    fn is_failed(&self) -> bool {
        self.failed.load(Ordering::Acquire)
    }

    fn fail(&self) {
        self.fail_at(Instant::now());
    }

    fn warn_once(&self) {
        let first = !self.failed.swap(true, Ordering::AcqRel);
        if first {
            let mut warning = self.warning.lock().unwrap_or_else(PoisonError::into_inner);
            if !warning.consumed {
                warning.pending = true;
            }
        }
    }

    fn claim(&self, session: &SessionId) -> Option<&'static str> {
        let mut warning = self.warning.lock().unwrap_or_else(PoisonError::into_inner);
        // A claim belongs to the one commit that will write it. Accepting a
        // second claim from the same session would let two concurrent commits
        // both write the process's warning; `release` is what permits a retry
        // after the first write fails.
        if warning.pending && warning.claimed.is_none() {
            warning.claimed = Some(session.clone());
            return Some(TELEMETRY_WARNING_MESSAGE);
        }
        None
    }

    fn take_pending(&self) -> Option<&'static str> {
        let mut warning = self.warning.lock().unwrap_or_else(PoisonError::into_inner);
        if warning.pending && !warning.consumed {
            warning.pending = false;
            warning.claimed = None;
            warning.consumed = true;
            return Some(TELEMETRY_WARNING_MESSAGE);
        }
        None
    }

    fn consume(&self, session: &SessionId) {
        let mut warning = self.warning.lock().unwrap_or_else(PoisonError::into_inner);
        if warning.claimed.as_ref() == Some(session) {
            warning.pending = false;
            warning.claimed = None;
            warning.consumed = true;
        }
    }

    fn release(&self, session: &SessionId) {
        let mut warning = self.warning.lock().unwrap_or_else(PoisonError::into_inner);
        if warning.claimed.as_ref() == Some(session) && !warning.consumed {
            warning.claimed = None;
        }
    }
}

/// Process-wide tracing handle injected into every session that should emit spans.
#[derive(Clone)]
pub struct Telemetry {
    inner: Arc<TelemetryInner>,
}

struct TelemetryInner {
    tracer: SdkTracer,
    provider: SdkTracerProvider,
    sender: SyncSender<Message>,
    include_content: bool,
    latch: Arc<Latch>,
    redactions: Arc<Redactions>,
}

impl fmt::Debug for Telemetry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Telemetry")
            .field("include_content", &self.inner.include_content)
            .field("failed", &self.inner.latch.is_failed())
            .finish_non_exhaustive()
    }
}

impl Telemetry {
    /// Build the process exporter for an OTLP configuration.
    #[cfg(not(feature = "otlp"))]
    pub fn from_config(_config: &OtlpConfig) -> Result<Self, TelemetryError> {
        Err(TelemetryError::new(
            "this build has no OTLP exporter; rebuild with the otlp feature",
        ))
    }

    /// Build the process exporter for an OTLP configuration.
    #[cfg(feature = "otlp")]
    pub fn from_config(config: &OtlpConfig) -> Result<Self, TelemetryError> {
        let latch = Arc::new(Latch::default());
        let resource = resource();
        let (sender, receiver) = mpsc::sync_channel::<Message>(QUEUE_CAPACITY);
        let include_content = config.include_content;
        let redactions = Arc::new(Redactions::new([config.endpoint.as_str()]));
        let config = config.clone();
        let (ready, built) = mpsc::sync_channel(1);
        spawn_worker(
            move || build_exporter(&config),
            receiver,
            resource.clone(),
            Arc::clone(&latch),
            Some(ready),
        );
        built
            .recv()
            .map_err(|_| TelemetryError::new("could not start the OTLP exporter"))??;
        Ok(Self::from_parts(
            sender,
            resource,
            include_content,
            latch,
            redactions,
        ))
    }

    /// Build tracing around a caller-supplied exporter.
    #[must_use]
    pub fn with_exporter<E>(exporter: E, include_content: bool) -> Self
    where
        E: SdkSpanExporter + Send + 'static,
    {
        let latch = Arc::new(Latch::default());
        let resource = resource();
        let (sender, receiver) = mpsc::sync_channel::<Message>(QUEUE_CAPACITY);
        spawn_worker(
            move || Ok(exporter),
            receiver,
            resource.clone(),
            Arc::clone(&latch),
            None,
        );
        Self::from_parts(
            sender,
            resource,
            include_content,
            latch,
            Arc::new(Redactions::default()),
        )
    }

    fn from_parts(
        sender: mpsc::SyncSender<Message>,
        resource: Resource,
        include_content: bool,
        latch: Arc<Latch>,
        redactions: Arc<Redactions>,
    ) -> Self {
        let processor = TelemetryProcessor {
            sender: sender.clone(),
            latch: Arc::clone(&latch),
        };
        let provider = SdkTracerProvider::builder()
            .with_resource(resource)
            .with_span_processor(processor)
            .build();
        let tracer = provider.tracer("servo-agent");
        Self {
            inner: Arc::new(TelemetryInner {
                tracer,
                provider,
                sender,
                include_content,
                latch,
                redactions,
            }),
        }
    }

    /// The same shared exporter, queue, and failure latch under another
    /// session's content permission.
    ///
    /// Telemetry config is reloaded for each session, and `include_content` may
    /// change while the process's one exporter stays alive. A new handle shares
    /// the provider (and therefore the queue and latch) so one session turning
    /// content off cannot be overridden by the immutable policy of whichever
    /// session happened to build the exporter first.
    #[must_use]
    pub fn with_include_content(&self, include_content: bool) -> Self {
        if include_content == self.inner.include_content {
            return self.clone();
        }
        Self {
            inner: Arc::new(TelemetryInner {
                tracer: self.inner.tracer.clone(),
                provider: self.inner.provider.clone(),
                sender: self.inner.sender.clone(),
                include_content,
                latch: Arc::clone(&self.inner.latch),
                redactions: Arc::clone(&self.inner.redactions),
            }),
        }
    }

    /// The same shared exporter with additional configured values that must
    /// never appear in exported content.
    ///
    /// Callers pass the configured endpoints, header values, and resolved
    /// provider credentials for the session being traced.
    #[must_use]
    pub fn with_sensitive_values<I, S>(&self, values: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        self.with_redactions(self.inner.redactions.with_values(values))
    }

    /// The same shared exporter redacting values a live boundary learns later,
    /// such as a provider key resolved on first use.
    #[must_use]
    pub fn with_redaction_boundary(&self, boundary: &RedactionBoundary) -> Self {
        self.with_redactions((*self.inner.redactions).clone().with_boundary(boundary))
    }

    fn with_redactions(&self, redactions: Redactions) -> Self {
        Self {
            inner: Arc::new(TelemetryInner {
                tracer: self.inner.tracer.clone(),
                provider: self.inner.provider.clone(),
                sender: self.inner.sender.clone(),
                include_content: self.inner.include_content,
                latch: Arc::clone(&self.inner.latch),
                redactions: Arc::new(redactions),
            }),
        }
    }

    /// Whether interaction content is allowed in span attributes.
    #[must_use]
    pub fn includes_content(&self) -> bool {
        self.inner.include_content
    }

    /// Start a session trace observer bound to one emitter.
    #[must_use]
    pub fn session(&self, session_id: SessionId) -> Arc<Mutex<SessionTrace>> {
        Arc::new(Mutex::new(SessionTrace::new(self.clone(), session_id)))
    }

    /// Ask the exporter to send queued spans, bounded and without blocking the
    /// caller's runtime while the collector responds.
    ///
    /// The wait covers an export already in flight as well as this session's
    /// final batch: a failure that latches during either one is then visible to
    /// the emitter before it releases its log.
    pub async fn flush(&self) {
        let (ack, done) = tokio::sync::oneshot::channel();
        let deadline = tokio::time::Instant::now() + SESSION_FLUSH_TIMEOUT;
        let mut message = Some(Message::Flush(FlushAck::Async(ack)));
        loop {
            let Some(pending) = message.take() else {
                return;
            };
            match self.inner.sender.try_send(pending) {
                Ok(()) => break,
                // A full queue means the worker is behind a bounded export.
                // Waiting for room here must yield rather than block, or a
                // stalled collector would freeze the caller's runtime.
                Err(mpsc::TrySendError::Full(pending)) => {
                    if tokio::time::Instant::now() >= deadline {
                        return;
                    }
                    message = Some(pending);
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                Err(mpsc::TrySendError::Disconnected(_)) => return,
            }
        }
        let _ = tokio::time::timeout_at(deadline, done).await;
    }

    /// Flush and stop the worker. The handle must not be used afterwards.
    pub fn shutdown(&self, timeout: Duration) {
        let _ = self.inner.provider.shutdown_with_timeout(timeout);
    }

    /// Whether export has failed in this process.
    #[must_use]
    pub fn has_failed(&self) -> bool {
        self.inner.latch.is_failed()
    }

    /// Take the process warning when no session could commit it, so normal
    /// process shutdown can still report it on a visible surface.
    #[must_use]
    pub fn take_pending_warning(&self) -> Option<&'static str> {
        self.inner.latch.take_pending()
    }

    /// Claim the process's one warning for a session that is about to commit it.
    pub(crate) fn claim_warning(&self, session: &SessionId) -> Option<&'static str> {
        self.inner.latch.claim(session)
    }

    /// Mark a claimed warning as committed so no other session reports it.
    pub(crate) fn consume_warning(&self, session: &SessionId) {
        self.inner.latch.consume(session);
    }

    /// Return a claimed warning whose commit failed, so a later session can report it.
    pub(crate) fn release_warning(&self, session: &SessionId) {
        self.inner.latch.release(session);
    }
}

fn resource() -> Resource {
    Resource::builder_empty()
        .with_service_name("servo")
        .with_attributes([KeyValue::new("service.version", env!("CARGO_PKG_VERSION"))])
        .build()
}

#[cfg(feature = "otlp")]
fn build_exporter(config: &OtlpConfig) -> Result<OtlpExporter, TelemetryError> {
    match config.protocol {
        OtlpProtocol::Grpc => OtlpExporter::builder()
            .with_tonic()
            .with_endpoint(config.endpoint.as_str())
            .with_timeout(EXPORT_TIMEOUT)
            .with_retry_policy(RetryPolicy::disabled())
            .build()
            .map_err(|_| TelemetryError::new("could not configure the OTLP/gRPC exporter")),
        OtlpProtocol::Http => {
            let client = reqwest::Client::builder()
                .timeout(EXPORT_TIMEOUT)
                // The collector named in config is the only destination these
                // spans may reach. Following a redirect would let a collector
                // send opted-in content somewhere else; a redirect response is
                // therefore a non-success export the exporter reports as a
                // failure, not a second request.
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(|_| TelemetryError::new("could not configure the OTLP/HTTP client"))?;
            OtlpExporter::builder()
                .with_http()
                .with_endpoint(config.endpoint.as_str())
                .with_timeout(EXPORT_TIMEOUT)
                .with_http_client(ReqwestHttpClient(client))
                .with_retry_policy(RetryPolicy::disabled())
                .build()
                .map_err(|_| TelemetryError::new("could not configure the OTLP/HTTP exporter"))
        }
    }
}

/// A reqwest HTTP client for OTLP/HTTP, using the workspace's reqwest instead
/// of pulling a second HTTP stack.
#[cfg(feature = "otlp")]
#[derive(Debug)]
struct ReqwestHttpClient(reqwest::Client);

#[cfg(feature = "otlp")]
#[async_trait::async_trait]
impl HttpClient for ReqwestHttpClient {
    async fn send_bytes(&self, request: Request<Bytes>) -> Result<Response<Bytes>, HttpError> {
        let request: reqwest::Request = request.try_into()?;
        let mut response = self.0.execute(request).await?;
        let status = response.status();
        let headers = std::mem::take(response.headers_mut());
        let capacity = response
            .content_length()
            .unwrap_or(0)
            .min(MAX_RESPONSE_BODY_BYTES as u64) as usize;
        let mut body = Vec::with_capacity(capacity);
        while let Some(chunk) = response.chunk().await? {
            if body.len() + chunk.len() > MAX_RESPONSE_BODY_BYTES {
                return Err(Box::new(ResponseBodyTooLarge::new()));
            }
            body.extend_from_slice(&chunk);
        }
        let mut result = Response::builder().status(status).body(Bytes::from(body))?;
        *result.headers_mut() = headers;
        Ok(result)
    }
}

enum FlushAck {
    Sync(mpsc::SyncSender<()>),
    Async(tokio::sync::oneshot::Sender<()>),
}

impl FlushAck {
    fn send(self) {
        match self {
            Self::Sync(ack) => {
                let _ = ack.send(());
            }
            Self::Async(ack) => {
                let _ = ack.send(());
            }
        }
    }
}

enum Message {
    Span(Box<SpanData>),
    Flush(FlushAck),
    Shutdown(mpsc::SyncSender<()>),
}

fn spawn_worker<E, F>(
    build: F,
    receiver: mpsc::Receiver<Message>,
    resource: Resource,
    latch: Arc<Latch>,
    ready: Option<mpsc::SyncSender<Result<(), TelemetryError>>>,
) where
    E: SdkSpanExporter + Send + 'static,
    F: FnOnce() -> Result<E, TelemetryError> + Send + 'static,
{
    let _ = thread::Builder::new()
        .name("servo-otlp".to_owned())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(_) => {
                    latch.fail();
                    if let Some(ready) = ready {
                        let _ = ready.send(Err(TelemetryError::new(
                            "could not start the telemetry runtime",
                        )));
                    }
                    return;
                }
            };
            let mut exporter = {
                let _guard = runtime.enter();
                match build() {
                    Ok(exporter) => exporter,
                    Err(error) => {
                        if let Some(ready) = ready {
                            let _ = ready.send(Err(error));
                        }
                        return;
                    }
                }
            };
            if let Some(ready) = ready {
                let _ = ready.send(Ok(()));
            }
            exporter.set_resource(&resource);
            let mut batch: Vec<SpanData> = Vec::with_capacity(MAX_BATCH);
            loop {
                let message = match receiver.recv_timeout(BATCH_WINDOW) {
                    Ok(message) => Some(message),
                    Err(mpsc::RecvTimeoutError::Timeout) => None,
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        if !batch.is_empty() {
                            export_batch(&runtime, &mut exporter, &mut batch, &latch);
                        }
                        let _ = exporter.shutdown_with_timeout(EXPORT_TIMEOUT);
                        break;
                    }
                };
                match message {
                    Some(Message::Span(span)) => {
                        if latch.is_paused() {
                            continue;
                        }
                        batch.push(*span);
                        if batch.len() >= MAX_BATCH {
                            export_batch(&runtime, &mut exporter, &mut batch, &latch);
                        }
                    }
                    Some(Message::Flush(ack)) => {
                        if !batch.is_empty() {
                            export_batch(&runtime, &mut exporter, &mut batch, &latch);
                        }
                        ack.send();
                    }
                    Some(Message::Shutdown(ack)) => {
                        if !batch.is_empty() {
                            export_batch(&runtime, &mut exporter, &mut batch, &latch);
                        }
                        let _ = exporter.shutdown_with_timeout(EXPORT_TIMEOUT);
                        let _ = ack.send(());
                        break;
                    }
                    None => {
                        if !batch.is_empty() {
                            export_batch(&runtime, &mut exporter, &mut batch, &latch);
                        }
                    }
                }
            }
        });
}

/// On failure it raises the process warning, drops the batch, and pauses export;
/// spans finished during the pause are dropped.
fn export_batch<E>(
    runtime: &tokio::runtime::Runtime,
    exporter: &mut E,
    batch: &mut Vec<SpanData>,
    latch: &Latch,
) where
    E: SdkSpanExporter + Send + 'static,
{
    let spans = std::mem::take(batch);
    let result = runtime.block_on(async {
        tokio::time::timeout(EXPORT_TIMEOUT, exporter.export(spans))
            .await
            .map_err(|_| ())
            .and_then(|result| result.map_err(|_| ()))
    });
    if result.is_err() {
        latch.fail();
    } else {
        latch.recover();
    }
}

struct TelemetryProcessor {
    sender: SyncSender<Message>,
    latch: Arc<Latch>,
}

impl fmt::Debug for TelemetryProcessor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TelemetryProcessor").finish_non_exhaustive()
    }
}

impl SpanProcessor for TelemetryProcessor {
    fn on_start(&self, _span: &mut opentelemetry_sdk::trace::Span, _cx: &Context) {}

    fn on_end(&self, span: SpanData) {
        if self.latch.is_paused() {
            return;
        }
        match self.sender.try_send(Message::Span(Box::new(span))) {
            Ok(()) | Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {}
        }
    }

    fn force_flush(&self) -> opentelemetry_sdk::error::OTelSdkResult {
        let (ack, done) = mpsc::sync_channel(1);
        // A full queue means the worker is already behind a bounded export;
        // waiting for room would turn that bound into an unbounded wait.
        if self
            .sender
            .try_send(Message::Flush(FlushAck::Sync(ack)))
            .is_err()
        {
            return Ok(());
        }
        let _ = done.recv_timeout(FLUSH_TIMEOUT);
        Ok(())
    }

    fn shutdown_with_timeout(&self, timeout: Duration) -> opentelemetry_sdk::error::OTelSdkResult {
        let (ack, done) = mpsc::sync_channel(1);
        if self.sender.try_send(Message::Shutdown(ack)).is_err() {
            return Ok(());
        }
        let _ = done.recv_timeout(timeout.max(Duration::from_millis(1)));
        Ok(())
    }

    fn set_resource(&mut self, _resource: &Resource) {}
}

/// A live span together with the context children use as their parent.
pub(crate) struct SpanNode {
    context: Context,
    span: Arc<Mutex<opentelemetry_sdk::trace::Span>>,
    redactions: Arc<Redactions>,
    ended: bool,
}

impl SpanNode {
    fn start(
        tracer: &SdkTracer,
        name: &'static str,
        kind: SpanKind,
        attrs: Vec<KeyValue>,
        parent: &Context,
        redactions: Arc<Redactions>,
    ) -> Self {
        let attrs = redactions.filter_attrs(attrs);
        let builder = SpanBuilder::from_name(name)
            .with_kind(kind)
            .with_attributes(attrs);
        let span = tracer.build_with_context(builder, parent);
        let context_id = span.span_context().clone();
        let shared = Arc::new(Mutex::new(span));
        let wrapper = SharedSpan {
            span: Arc::clone(&shared),
            context_id: context_id.clone(),
        };
        let context = parent.with_span(wrapper);
        Self {
            context,
            span: shared,
            redactions,
            ended: false,
        }
    }

    fn add_event(&self, name: &'static str, attrs: Vec<KeyValue>) {
        if !self.ended {
            self.span
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .add_event(name, self.redactions.filter_attrs(attrs));
        }
    }

    pub(crate) fn finish(&mut self, status: Status, attrs: Vec<KeyValue>) {
        if self.ended {
            return;
        }
        self.ended = true;
        let mut span = self.span.lock().unwrap_or_else(PoisonError::into_inner);
        span.set_attributes(self.redactions.filter_attrs(attrs));
        span.set_status(status);
        span.end();
    }

    fn parent_context(&self) -> &Context {
        &self.context
    }
}

impl Drop for SpanNode {
    fn drop(&mut self) {
        if !self.ended {
            self.finish(Status::error("span abandoned"), vec![]);
        }
    }
}

/// A reusable parent handle that never presents itself as a remote parent.
struct SharedSpan {
    span: Arc<Mutex<opentelemetry_sdk::trace::Span>>,
    context_id: SpanContext,
}

impl Span for SharedSpan {
    fn add_event<T>(&mut self, name: T, attributes: Vec<KeyValue>)
    where
        T: Into<std::borrow::Cow<'static, str>>,
    {
        self.span
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .add_event(name, attributes);
    }

    fn add_event_with_timestamp<T>(
        &mut self,
        name: T,
        timestamp: std::time::SystemTime,
        attributes: Vec<KeyValue>,
    ) where
        T: Into<std::borrow::Cow<'static, str>>,
    {
        self.span
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .add_event_with_timestamp(name, timestamp, attributes);
    }

    fn span_context(&self) -> &SpanContext {
        &self.context_id
    }

    fn is_recording(&self) -> bool {
        self.span
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_recording()
    }

    fn set_attribute(&mut self, attribute: KeyValue) {
        self.span
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .set_attribute(attribute);
    }

    fn set_status(&mut self, status: Status) {
        self.span
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .set_status(status);
    }

    fn update_name<T>(&mut self, new_name: T)
    where
        T: Into<std::borrow::Cow<'static, str>>,
    {
        self.span
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .update_name(new_name);
    }

    fn add_link(&mut self, span_context: SpanContext, attributes: Vec<KeyValue>) {
        self.span
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .add_link(span_context, attributes);
    }

    fn end(&mut self) {
        self.span
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .end();
    }

    fn end_with_timestamp(&mut self, timestamp: std::time::SystemTime) {
        self.span
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .end_with_timestamp(timestamp);
    }
}

struct Active {
    span: SpanNode,
    order: u64,
}

/// Trace state for one session, driven by committed events and hook boundaries.
pub struct SessionTrace {
    telemetry: Telemetry,
    session_id: Option<SessionId>,
    session: Option<Active>,
    turn: Option<TurnActive>,
    models: HashMap<String, Active>,
    failed_models: HashMap<String, FailedModel>,
    tools: HashMap<String, Active>,
    commands: HashMap<String, Active>,
    pending_user: Vec<String>,
    pending_developer: Vec<String>,
    order: u64,
}

struct FailedModel {
    active: Active,
    attrs: Vec<KeyValue>,
    reason: &'static str,
}

struct TurnActive {
    id: String,
    active: Active,
}

impl fmt::Debug for SessionTrace {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionTrace")
            .field("session", &self.session_id)
            .field(
                "active_turn",
                &self.turn.as_ref().map(|turn| turn.id.as_str()),
            )
            .field("models", &self.models.len())
            .field("failed_models", &self.failed_models.len())
            .field("tools", &self.tools.len())
            .field("commands", &self.commands.len())
            .finish_non_exhaustive()
    }
}

impl SessionTrace {
    fn new(telemetry: Telemetry, session_id: SessionId) -> Self {
        Self {
            telemetry,
            session_id: Some(session_id),
            session: None,
            turn: None,
            models: HashMap::new(),
            failed_models: HashMap::new(),
            tools: HashMap::new(),
            commands: HashMap::new(),
            pending_user: Vec::new(),
            pending_developer: Vec::new(),
            order: 0,
        }
    }

    fn tracer(&self) -> &SdkTracer {
        &self.telemetry.inner.tracer
    }

    fn content(&self) -> bool {
        self.telemetry.inner.include_content
    }

    fn redactions(&self) -> Arc<Redactions> {
        Arc::clone(&self.telemetry.inner.redactions)
    }

    fn next_order(&mut self) -> u64 {
        self.order += 1;
        self.order
    }

    fn session_label(&self) -> String {
        self.session_id
            .as_ref()
            .map_or_else(String::new, ToString::to_string)
    }

    fn turn_label(&self) -> String {
        self.turn
            .as_ref()
            .map_or_else(String::new, |turn| turn.id.clone())
    }

    fn root_parent(&self) -> Context {
        Context::new()
    }

    fn turn_parent(&self) -> Context {
        if let Some(turn) = &self.turn {
            return turn.active.span.parent_context().clone();
        }
        if let Some(session) = &self.session {
            return session.span.parent_context().clone();
        }
        self.root_parent()
    }

    /// The deepest active span's context, preferring the most recently started.
    fn deepest_parent(&self) -> Context {
        self.deepest_active().map_or_else(
            || self.root_parent(),
            |active| active.span.parent_context().clone(),
        )
    }

    fn deepest_active(&self) -> Option<&Active> {
        let mut best: Option<&Active> = None;
        for active in self.commands.values() {
            if best.is_none_or(|current| active.order > current.order) {
                best = Some(active);
            }
        }
        for active in self.tools.values() {
            if best.is_none_or(|current| active.order > current.order) {
                best = Some(active);
            }
        }
        for active in self.models.values() {
            if best.is_none_or(|current| active.order > current.order) {
                best = Some(active);
            }
        }
        if let Some(turn) = &self.turn
            && best.is_none_or(|current| turn.active.order > current.order)
        {
            best = Some(&turn.active);
        }
        if let Some(session) = &self.session
            && best.is_none_or(|current| session.order > current.order)
        {
            best = Some(session);
        }
        best
    }

    pub(crate) fn observe(&mut self, payload: &EventPayload) {
        self.observe_inner(payload);
    }

    fn observe_inner(&mut self, payload: &EventPayload) {
        let content = self.content();
        match payload {
            EventPayload::SessionCreated {
                session_id,
                parent_id,
                depth,
                provider,
                api,
                executor,
                servo_version,
                schema_version,
                reasoning_effort,
                ..
            } => {
                let mut attrs = vec![
                    KeyValue::new("session.id", session_id.to_string()),
                    KeyValue::new("session.trigger", "created"),
                    KeyValue::new("session.depth", i64::from(*depth)),
                    KeyValue::new("servo.schema_version", i64::from(*schema_version)),
                    KeyValue::new("servo.version", servo_version.clone()),
                    KeyValue::new("servo.provider", provider.clone()),
                    KeyValue::new("servo.api", api.clone()),
                    KeyValue::new("servo.executor", executor.clone()),
                ];
                if let Some(parent) = parent_id {
                    attrs.push(KeyValue::new("session.parent_id", parent.to_string()));
                }
                if let Some(effort) = reasoning_effort {
                    attrs.push(KeyValue::new(
                        "servo.reasoning_effort",
                        effort.as_str().to_owned(),
                    ));
                }
                self.start_session(session_id.clone(), attrs);
            }
            EventPayload::SessionResumed {
                recovered_events,
                dropped_bytes,
                servo_version,
                model,
                provider,
                reasoning_effort,
                ..
            } => {
                let session_id = self.session_label();
                let mut attrs = vec![
                    KeyValue::new("session.id", session_id.to_string()),
                    KeyValue::new("session.trigger", "resumed"),
                    KeyValue::new("servo.version", servo_version.clone()),
                    KeyValue::new(
                        "servo.recovered_events",
                        i64::try_from(*recovered_events).unwrap_or(i64::MAX),
                    ),
                    KeyValue::new(
                        "servo.dropped_bytes",
                        i64::try_from(*dropped_bytes).unwrap_or(i64::MAX),
                    ),
                ];
                if let Some(model) = model {
                    attrs.push(KeyValue::new("servo.model", model.clone()));
                }
                if let Some(provider) = provider {
                    attrs.push(KeyValue::new("servo.provider", provider.clone()));
                }
                if let Some(effort) = reasoning_effort {
                    attrs.push(KeyValue::new(
                        "servo.reasoning_effort",
                        effort.as_str().to_owned(),
                    ));
                }
                self.start_session_label(session_id, attrs);
            }
            EventPayload::SessionReloaded {
                plugins,
                reasoning_effort_cleared,
                ..
            } => {
                let session_id = self.session_label();
                if let Some(session) = &self.session {
                    session.span.add_event(
                        "session.reloaded",
                        vec![
                            KeyValue::new("session.id", session_id),
                            KeyValue::new("servo.plugins", plugins.len() as i64),
                        ],
                    );
                    // The withdrawal has no event of its own here: traced as
                    // the change it is, like one made any other way.
                    if *reasoning_effort_cleared {
                        session.span.add_event("reasoning.changed", Vec::new());
                    }
                }
            }
            EventPayload::UserMessage {
                content: parts,
                steered,
                ..
            } => {
                if content {
                    let text: Vec<&str> = parts
                        .iter()
                        .filter_map(|part| match part {
                            servo_agent_sdk::ContentPart::Text { text } => Some(text.as_str()),
                            _ => None,
                        })
                        .collect();
                    if !text.is_empty() {
                        let text = text.join("\n");
                        match &self.turn {
                            // Steered into a turn that is already running: its span
                            // exists, and the next turn's is not where these words
                            // belong. A message that opens a turn is written before
                            // that turn's start, so it waits for its span.
                            Some(turn) if *steered => turn.active.span.add_event(
                                "user.message",
                                vec![KeyValue::new("servo.content.user", text)],
                            ),
                            _ => self.pending_user.push(text),
                        }
                    }
                }
            }
            EventPayload::DeveloperMessage { content: text, .. } => {
                // Developer input is always the message that opens its turn, so
                // it waits for that turn's span like a user message does.
                if content && !text.is_empty() {
                    self.pending_developer.push(text.clone());
                }
            }
            EventPayload::TurnStarted { turn_id } => {
                let id = turn_id.to_string();
                let parent = self.session.as_ref().map_or_else(
                    || self.root_parent(),
                    |session| session.span.parent_context().clone(),
                );
                let mut attrs = vec![
                    KeyValue::new("session.id", self.session_label()),
                    KeyValue::new("turn.id", id.clone()),
                ];
                if let Some(index) = id
                    .rsplit('-')
                    .next()
                    .and_then(|part| part.parse::<i64>().ok())
                {
                    attrs.push(KeyValue::new("turn.index", index));
                }
                let span = SpanNode::start(
                    self.tracer(),
                    "servo.turn",
                    SpanKind::Internal,
                    attrs,
                    &parent,
                    self.redactions(),
                );
                for text in self.pending_user.drain(..) {
                    span.add_event(
                        "user.message",
                        vec![KeyValue::new("servo.content.user", text)],
                    );
                }
                for text in self.pending_developer.drain(..) {
                    span.add_event(
                        "developer.message",
                        vec![KeyValue::new("servo.content.developer", text)],
                    );
                }
                let order = self.next_order();
                self.turn = Some(TurnActive {
                    id,
                    active: Active { span, order },
                });
            }
            EventPayload::TurnFinished {
                turn_id,
                reason,
                stopped_by,
            } => {
                let mut attrs = vec![
                    KeyValue::new("turn.id", turn_id.to_string()),
                    KeyValue::new("turn.reason", turn_reason(*reason)),
                ];
                if let Some(stopped_by) = stopped_by {
                    attrs.push(KeyValue::new(
                        "servo.stopped_by_plugin",
                        stopped_by.plugin.clone(),
                    ));
                    if content {
                        attrs.push(KeyValue::new(
                            "servo.content.stop_reason",
                            stopped_by.reason.clone(),
                        ));
                    }
                }
                let failed = matches!(reason, TurnReason::Error);
                let status = if failed {
                    Status::error("turn failed")
                } else {
                    Status::Ok
                };
                self.drain_turn_children();
                if let Some(mut turn) = self.turn.take() {
                    turn.active.span.finish(status, attrs);
                }
            }
            EventPayload::ModelRequest {
                req_id,
                attempt,
                provider,
                api,
                model,
                encoder_version,
                body_len,
                turn_id,
                reasoning_effort,
                ..
            } => {
                let parent = self.turn_parent();
                let mut attrs = vec![
                    KeyValue::new("gen_ai.system", provider.clone()),
                    KeyValue::new("gen_ai.request.model", model.clone()),
                    KeyValue::new("gen_ai.request.attempt", i64::from(*attempt)),
                    KeyValue::new("servo.provider", provider.clone()),
                    KeyValue::new("servo.api", api.clone()),
                    KeyValue::new("servo.encoder_version", i64::from(*encoder_version)),
                    KeyValue::new(
                        "servo.body_len",
                        i64::try_from(*body_len).unwrap_or(i64::MAX),
                    ),
                    KeyValue::new("request.id", req_id.to_string()),
                    KeyValue::new("turn.id", turn_id.to_string()),
                    KeyValue::new("session.id", self.session_label()),
                ];
                if let Some(effort) = reasoning_effort {
                    attrs.push(KeyValue::new(
                        "servo.reasoning_effort",
                        effort.as_str().to_owned(),
                    ));
                }
                let span = SpanNode::start(
                    self.tracer(),
                    "gen_ai.chat",
                    SpanKind::Client,
                    attrs,
                    &parent,
                    self.redactions(),
                );
                let order = self.next_order();
                self.models
                    .insert(req_id.to_string(), Active { span, order });
            }
            EventPayload::ModelResponse {
                req_id,
                blocks,
                finish_reason,
                usage,
                latency_ms,
                interrupted,
                thought_ms,
                ..
            } => {
                let mut attrs = [
                    usage_attributes(*usage),
                    vec![
                        KeyValue::new(
                            "gen_ai.response.finish_reasons",
                            Value::Array(Array::String(vec![StringValue::from(
                                finish_reason.as_str().to_owned(),
                            )])),
                        ),
                        KeyValue::new(
                            "servo.latency_ms",
                            i64::try_from(*latency_ms).unwrap_or(i64::MAX),
                        ),
                        KeyValue::new("servo.interrupted", *interrupted),
                    ],
                ]
                .concat();
                if let Some(thought_ms) = thought_ms {
                    attrs.push(KeyValue::new(
                        "servo.thought_ms",
                        i64::try_from(*thought_ms).unwrap_or(i64::MAX),
                    ));
                }
                if content {
                    let message = servo_agent_sdk::Message::assistant_blocks(blocks.clone());
                    attrs.push(KeyValue::new("servo.content.assistant", message.text()));
                    if let Some(reasoning) = message.reasoning() {
                        attrs.push(KeyValue::new("servo.content.reasoning", reasoning));
                    }
                    if let Ok(calls) = serde_json::to_string(&message.tool_calls()) {
                        attrs.push(KeyValue::new("servo.content.tool_calls", calls));
                    }
                }
                let status = if *interrupted || finish_reason.as_str() == "error" {
                    Status::error("model response interrupted")
                } else {
                    Status::Ok
                };
                if let Some(mut span) = self.models.remove(req_id.as_str()) {
                    span.span.finish(status, attrs);
                } else if let Some(mut failed) = self.failed_models.remove(req_id.as_str()) {
                    let mut combined = failed.attrs;
                    combined.extend(attrs);
                    failed
                        .active
                        .span
                        .finish(Status::error(failed.reason), combined);
                }
            }
            EventPayload::ModelError {
                req_id,
                error_kind,
                status: http_status,
                message,
            } => {
                let mut attrs = vec![
                    KeyValue::new("error.kind", error_kind.as_str().to_owned()),
                    KeyValue::new("servo.outcome", "error"),
                ];
                if let Some(status) = http_status {
                    attrs.push(KeyValue::new(
                        "http.response.status_code",
                        i64::from(*status),
                    ));
                }
                if content {
                    attrs.push(KeyValue::new(
                        "servo.content.error_message",
                        message.clone(),
                    ));
                }
                if let Some(active) = self.models.remove(req_id.as_str()) {
                    self.failed_models.insert(
                        req_id.to_string(),
                        FailedModel {
                            active,
                            attrs,
                            reason: "model request failed",
                        },
                    );
                }
            }
            EventPayload::ModelRetry {
                req_id,
                error_kind,
                status: http_status,
                ..
            } => {
                if let Some(mut span) = self.models.remove(req_id.as_str()) {
                    let mut attrs = vec![
                        KeyValue::new("error.kind", error_kind.as_str().to_owned()),
                        KeyValue::new("servo.outcome", "retry"),
                    ];
                    if let Some(status) = http_status {
                        attrs.push(KeyValue::new(
                            "http.response.status_code",
                            i64::from(*status),
                        ));
                    }
                    span.span.add_event("model.retry", attrs.clone());
                    span.span
                        .finish(Status::error("model request failed"), attrs);
                }
            }
            EventPayload::ToolStarted {
                call_id,
                description,
                command,
                timeout_s,
                shell,
            } => {
                let parent = self.turn_parent();
                let mut attrs = vec![
                    KeyValue::new("tool.name", "bash"),
                    KeyValue::new("tool.call.id", call_id.to_string()),
                    KeyValue::new("turn.id", self.turn_label()),
                    KeyValue::new("session.id", self.session_label()),
                    KeyValue::new(
                        "servo.timeout_s",
                        i64::try_from(*timeout_s).unwrap_or(i64::MAX),
                    ),
                ];
                if let Some(shell) = shell {
                    attrs.push(KeyValue::new("servo.shell", shell.clone()));
                }
                if content {
                    attrs.push(KeyValue::new(
                        "servo.content.tool_description",
                        description.clone(),
                    ));
                    attrs.push(KeyValue::new("servo.content.tool_command", command.clone()));
                }
                let span = SpanNode::start(
                    self.tracer(),
                    "servo.tool.bash",
                    SpanKind::Internal,
                    attrs,
                    &parent,
                    self.redactions(),
                );
                let order = self.next_order();
                self.tools
                    .insert(call_id.to_string(), Active { span, order });
            }
            EventPayload::ToolFinished {
                call_id,
                shell_reset,
                outcome:
                    servo_agent_sdk::protocol::ExecOutcome {
                        exit_code,
                        signal,
                        timed_out,
                        interrupted,
                        duration_ms,
                        output_inline,
                        output_bytes,
                        output_lines,
                        binary,
                        ..
                    },
                ..
            } => {
                let mut attrs = vec![
                    KeyValue::new("tool.call.id", call_id.to_string()),
                    KeyValue::new("servo.timed_out", *timed_out),
                    KeyValue::new("servo.interrupted", *interrupted),
                    KeyValue::new("servo.shell_reset", *shell_reset),
                    KeyValue::new(
                        "servo.duration_ms",
                        i64::try_from(*duration_ms).unwrap_or(i64::MAX),
                    ),
                    KeyValue::new(
                        "servo.output_bytes",
                        i64::try_from(*output_bytes).unwrap_or(i64::MAX),
                    ),
                    KeyValue::new(
                        "servo.output_lines",
                        i64::try_from(*output_lines).unwrap_or(i64::MAX),
                    ),
                    KeyValue::new("servo.binary", *binary),
                ];
                if let Some(exit_code) = exit_code {
                    attrs.push(KeyValue::new("tool.exit_code", i64::from(*exit_code)));
                }
                if let Some(signal) = signal {
                    attrs.push(KeyValue::new("tool.signal", i64::from(*signal)));
                }
                if content {
                    attrs.push(KeyValue::new(
                        "servo.content.tool_output",
                        output_inline.clone(),
                    ));
                }
                let failed = *timed_out
                    || *interrupted
                    || exit_code.is_none_or(|code| code != 0)
                    || signal.is_some();
                let failure_reason = if *timed_out {
                    Some("tool timed out")
                } else if failed {
                    Some("tool failed")
                } else {
                    None
                };
                if let Some(mut span) = self.tools.remove(call_id.as_str()) {
                    span.span
                        .finish(failure_reason.map_or(Status::Ok, Status::error), attrs);
                } else if self.turn.is_some() {
                    let parent = self.turn_parent();
                    let mut span = SpanNode::start(
                        self.tracer(),
                        "servo.tool.bash",
                        SpanKind::Internal,
                        vec![
                            KeyValue::new("tool.name", "bash"),
                            KeyValue::new("tool.call.id", call_id.to_string()),
                            KeyValue::new("turn.id", self.turn_label()),
                            KeyValue::new("session.id", self.session_label()),
                        ],
                        &parent,
                        self.redactions(),
                    );
                    span.finish(
                        Status::error(failure_reason.unwrap_or("tool result without start")),
                        attrs,
                    );
                }
            }
            EventPayload::ToolVetoed {
                call_id,
                plugin,
                reason,
            } => {
                let parent = self.turn_parent();
                let mut attrs = vec![
                    KeyValue::new("tool.name", "bash"),
                    KeyValue::new("tool.call.id", call_id.to_string()),
                    KeyValue::new("servo.outcome", "vetoed"),
                    KeyValue::new("servo.plugin", plugin.clone()),
                    KeyValue::new("session.id", self.session_label()),
                ];
                if let Some(turn) = &self.turn {
                    attrs.push(KeyValue::new("turn.id", turn.id.clone()));
                }
                if content {
                    attrs.push(KeyValue::new("servo.content.veto_reason", reason.clone()));
                }
                let mut span = SpanNode::start(
                    self.tracer(),
                    "servo.tool.bash",
                    SpanKind::Internal,
                    attrs,
                    &parent,
                    self.redactions(),
                );
                span.finish(Status::error("tool vetoed"), vec![]);
            }
            EventPayload::CommandInvoked {
                call_id,
                invocation_id,
                name,
                argv,
            } => {
                let parent = call_id
                    .as_ref()
                    .and_then(|id| self.tools.get(id.as_str()))
                    .map_or_else(
                        || self.turn_parent(),
                        |tool| tool.span.parent_context().clone(),
                    );
                let mut attrs = vec![
                    KeyValue::new("servo.command.name", name.clone()),
                    KeyValue::new("command.invocation.id", invocation_id.to_string()),
                    KeyValue::new("session.id", self.session_label()),
                ];
                if let Some(call_id) = call_id {
                    attrs.push(KeyValue::new("tool.call.id", call_id.to_string()));
                }
                if let Some(turn) = &self.turn {
                    attrs.push(KeyValue::new("turn.id", turn.id.clone()));
                }
                if content && let Ok(argv) = serde_json::to_string(argv) {
                    attrs.push(KeyValue::new("servo.content.command.argv", argv));
                }
                let span = SpanNode::start(
                    self.tracer(),
                    "servo.command",
                    SpanKind::Internal,
                    attrs,
                    &parent,
                    self.redactions(),
                );
                let order = self.next_order();
                self.commands
                    .insert(invocation_id.to_string(), Active { span, order });
            }
            EventPayload::CommandFinished {
                invocation_id,
                exit_code,
                duration_ms,
            } => {
                let attrs = vec![
                    KeyValue::new("command.invocation.id", invocation_id.to_string()),
                    KeyValue::new("command.exit_code", i64::from(*exit_code)),
                    KeyValue::new(
                        "servo.duration_ms",
                        i64::try_from(*duration_ms).unwrap_or(i64::MAX),
                    ),
                ];
                let status = if *exit_code == 0 {
                    Status::Ok
                } else {
                    Status::error("command failed")
                };
                if let Some(mut span) = self.commands.remove(invocation_id.as_str()) {
                    span.span.finish(status, attrs);
                }
            }
            EventPayload::ReasoningChanged { reasoning_effort } => {
                if let Some(session) = &self.session {
                    let mut attrs = Vec::new();
                    if let Some(effort) = reasoning_effort {
                        attrs.push(KeyValue::new(
                            "servo.reasoning_effort",
                            effort.as_str().to_owned(),
                        ));
                    }
                    session.span.add_event("reasoning.changed", attrs);
                }
            }
            EventPayload::Warning { message, .. } if content => {
                if let Some(span) = self.deepest_active() {
                    span.span.add_event(
                        "warning",
                        vec![KeyValue::new("servo.content.message", message.clone())],
                    );
                }
            }
            EventPayload::PluginError {
                plugin,
                point,
                message,
            } if content => {
                if let Some(span) = self.deepest_active() {
                    span.span.add_event(
                        "plugin.error",
                        vec![
                            KeyValue::new("servo.plugin", plugin.clone()),
                            KeyValue::new("hook.point", point.as_str()),
                            KeyValue::new("servo.content.error_message", message.clone()),
                        ],
                    );
                }
            }
            _ => {}
        }
    }

    fn start_session_label(&mut self, session_id: String, attrs: Vec<KeyValue>) {
        if let Some(mut previous) = self.session.take() {
            previous
                .span
                .finish(Status::error("session replaced"), vec![]);
        }
        let _ = session_id;
        let span = self.start_session_span(attrs);
        let order = self.next_order();
        self.session = Some(Active { span, order });
    }

    fn start_session_span(&self, attrs: Vec<KeyValue>) -> SpanNode {
        let parent = self.root_parent();
        SpanNode::start(
            self.tracer(),
            "servo.session",
            SpanKind::Internal,
            attrs,
            &parent,
            self.redactions(),
        )
    }

    fn start_session(&mut self, session_id: SessionId, attrs: Vec<KeyValue>) {
        if let Some(mut previous) = self.session.take() {
            previous
                .span
                .finish(Status::error("session replaced"), vec![]);
        }
        self.session_id = Some(session_id);
        let span = self.start_session_span(attrs);
        let order = self.next_order();
        self.session = Some(Active { span, order });
    }

    fn drain_turn_children(&mut self) {
        for (_, mut span) in self.models.drain() {
            span.span
                .finish(Status::error("model request undrained"), vec![]);
        }
        for (_, mut failed) in self.failed_models.drain() {
            failed
                .active
                .span
                .finish(Status::error(failed.reason), failed.attrs);
        }
        for (_, mut span) in self.tools.drain() {
            span.span
                .finish(Status::error("tool call undrained"), vec![]);
        }
    }

    fn drain_all_children(&mut self) {
        self.drain_turn_children();
        for (_, mut span) in self.commands.drain() {
            span.span.finish(Status::error("command undrained"), vec![]);
        }
    }

    /// Close the session span and any undrained children.
    pub fn finish(&mut self, outcome: &str, failed: bool) {
        let status = if failed {
            Status::error("session failed")
        } else {
            Status::Ok
        };
        let attrs = vec![
            KeyValue::new("session.end", outcome.to_owned()),
            KeyValue::new("servo.outcome", outcome.to_owned()),
        ];
        self.drain_all_children();
        if let Some(mut turn) = self.turn.take() {
            turn.active
                .span
                .finish(Status::error("turn interrupted"), vec![]);
        }
        if let Some(mut session) = self.session.take() {
            session.span.finish(status, attrs);
        }
    }

    /// Start a `servo.hook` span, parented under the deepest active span.
    pub(crate) fn start_hook(&mut self, point: HookPoint, plugin: &str) -> SpanNode {
        let parent = self.deepest_parent();
        let attrs = vec![
            KeyValue::new("hook.point", point.as_str()),
            KeyValue::new("servo.plugin", plugin.to_owned()),
            KeyValue::new("session.id", self.session_label()),
        ];
        SpanNode::start(
            self.tracer(),
            "servo.hook",
            SpanKind::Internal,
            attrs,
            &parent,
            self.redactions(),
        )
    }
}

fn turn_reason(reason: TurnReason) -> &'static str {
    match reason {
        TurnReason::Completed => "completed",
        TurnReason::Interrupted => "interrupted",
        TurnReason::Error => "error",
        TurnReason::Stopped => "stopped",
        _ => "unknown",
    }
}

fn usage_attributes(usage: Usage) -> Vec<KeyValue> {
    let mut attrs = vec![
        KeyValue::new(
            "gen_ai.usage.input_tokens",
            i64::try_from(usage.input_tokens).unwrap_or(i64::MAX),
        ),
        KeyValue::new(
            "gen_ai.usage.output_tokens",
            i64::try_from(usage.output_tokens).unwrap_or(i64::MAX),
        ),
    ];
    if let Some(cached) = usage.cached_tokens {
        attrs.push(KeyValue::new(
            "gen_ai.usage.cached_tokens",
            i64::try_from(cached).unwrap_or(i64::MAX),
        ));
    }
    if let Some(reasoning) = usage.reasoning_tokens {
        attrs.push(KeyValue::new(
            "gen_ai.usage.reasoning_tokens",
            i64::try_from(reasoning).unwrap_or(i64::MAX),
        ));
    }
    attrs
}

#[cfg(test)]
mod tests;
