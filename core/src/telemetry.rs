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
use std::time::Duration;

use opentelemetry::trace::{
    Span, SpanBuilder, SpanContext, SpanKind, Status, TraceContextExt, Tracer, TracerProvider as _,
};
use opentelemetry::{Array, Context, KeyValue, StringValue, Value};
use opentelemetry_http::{Bytes, HttpClient, HttpError, Request, Response, ResponseBodyTooLarge};
use opentelemetry_otlp::{
    RetryPolicy, SpanExporter as OtlpExporter, WithExportConfig, WithHttpConfig, WithTonicConfig,
};
use opentelemetry_sdk::Resource;
use opentelemetry_sdk::trace::{
    SdkTracer, SdkTracerProvider, SpanData, SpanExporter as SdkSpanExporter, SpanProcessor,
};
use servo_agent_sdk::{EventPayload, HookPoint, SessionId, TurnReason, Usage};

use crate::config::{OtlpConfig, OtlpProtocol};
use crate::plugins::RedactionBoundary;
use crate::redact::Redactions;

/// The one warning a process emits when trace export fails.
pub const TELEMETRY_WARNING_CODE: &str = "telemetry.export";
/// The fixed warning text. It never includes the endpoint or exporter error.
pub const TELEMETRY_WARNING_MESSAGE: &str =
    "trace export failed and is disabled for this process; the session continues";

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

#[derive(Debug, Default)]
struct Latch {
    failed: AtomicBool,
    warning: Mutex<WarningState>,
}

impl Latch {
    fn is_failed(&self) -> bool {
        self.failed.load(Ordering::Acquire)
    }

    fn fail(&self) {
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
#[derive(Debug)]
struct ReqwestHttpClient(reqwest::Client);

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
            let mut failed = false;
            loop {
                let message = match receiver.recv_timeout(BATCH_WINDOW) {
                    Ok(message) => Some(message),
                    Err(mpsc::RecvTimeoutError::Timeout) => None,
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        if !batch.is_empty() && !failed {
                            let _ = export_batch(&runtime, &mut exporter, &mut batch, &latch);
                        }
                        let _ = exporter.shutdown_with_timeout(EXPORT_TIMEOUT);
                        break;
                    }
                };
                match message {
                    Some(Message::Span(span)) => {
                        if failed || latch.is_failed() {
                            failed = true;
                            continue;
                        }
                        batch.push(*span);
                        if batch.len() >= MAX_BATCH {
                            failed = !export_batch(&runtime, &mut exporter, &mut batch, &latch);
                        }
                    }
                    Some(Message::Flush(ack)) => {
                        if !failed && !batch.is_empty() {
                            failed = !export_batch(&runtime, &mut exporter, &mut batch, &latch);
                        }
                        ack.send();
                    }
                    Some(Message::Shutdown(ack)) => {
                        if !failed && !batch.is_empty() {
                            let _ = export_batch(&runtime, &mut exporter, &mut batch, &latch);
                        }
                        let _ = exporter.shutdown_with_timeout(EXPORT_TIMEOUT);
                        let _ = ack.send(());
                        break;
                    }
                    None => {
                        if !failed && !batch.is_empty() {
                            failed = !export_batch(&runtime, &mut exporter, &mut batch, &latch);
                        }
                    }
                }
            }
        });
}

/// Returns true on success. On failure it latches the process warning and
/// drops the failed batch; later spans are dropped without retrying.
fn export_batch<E>(
    runtime: &tokio::runtime::Runtime,
    exporter: &mut E,
    batch: &mut Vec<SpanData>,
    latch: &Latch,
) -> bool
where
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
        false
    } else {
        true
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
        if self.latch.is_failed() {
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
                text,
                tool_calls,
                reasoning,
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
                    attrs.push(KeyValue::new("servo.content.assistant", text.clone()));
                    if let Some(reasoning) = reasoning {
                        attrs.push(KeyValue::new("servo.content.reasoning", reasoning.clone()));
                    }
                    if let Ok(calls) = serde_json::to_string(tool_calls) {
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
                exit_code,
                signal,
                timed_out,
                interrupted,
                shell_reset,
                duration_ms,
                output_inline,
                output_bytes,
                output_lines,
                binary,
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
    attrs
}

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Instant;

    use opentelemetry::trace::{Event as OtelEvent, SpanKind, Status};
    use opentelemetry::{KeyValue, Value};
    use opentelemetry_sdk::error::{OTelSdkError, OTelSdkResult};
    use servo_agent_sdk::{
        BlobRef, CallId, ErrorKind, Event, EventPayload, FinishReason, HookPoint, InvocationId,
        MsgId, ReqId, Sha256Hex, StoppedBy, ToolCall, TurnId, TurnReason, Usage,
    };

    use super::*;
    use crate::{Emitter, EventSink};

    #[derive(Clone, Debug, Default)]
    struct Collector {
        spans: Arc<Mutex<Vec<SpanData>>>,
        attempts: Arc<AtomicUsize>,
        fail: bool,
        stall: bool,
        delay: Option<Duration>,
    }

    impl Collector {
        fn failing() -> Self {
            Self {
                fail: true,
                ..Self::default()
            }
        }

        fn failing_after(delay: Duration) -> Self {
            Self {
                fail: true,
                delay: Some(delay),
                ..Self::default()
            }
        }

        fn stalled() -> Self {
            Self {
                stall: true,
                ..Self::default()
            }
        }

        fn spans(&self) -> Vec<SpanData> {
            self.spans.lock().expect("no test poisons the lock").clone()
        }
    }

    impl SdkSpanExporter for Collector {
        fn export(&self, batch: Vec<SpanData>) -> impl Future<Output = OTelSdkResult> + Send {
            self.attempts.fetch_add(1, Ordering::SeqCst);
            let spans = Arc::clone(&self.spans);
            let fail = self.fail;
            let stall = self.stall;
            let delay = self.delay;
            async move {
                if stall {
                    std::future::pending::<()>().await;
                }
                if let Some(delay) = delay {
                    tokio::time::sleep(delay).await;
                }
                if fail {
                    return Err(OTelSdkError::InternalFailure(
                        "collector unavailable".into(),
                    ));
                }
                spans
                    .lock()
                    .expect("no test poisons the lock")
                    .extend(batch);
                Ok(())
            }
        }

        fn shutdown_with_timeout(&self, _timeout: Duration) -> OTelSdkResult {
            Ok(())
        }
    }

    fn telemetry(collector: Collector, include_content: bool) -> Telemetry {
        Telemetry::with_exporter(collector, include_content)
    }

    fn sha() -> Sha256Hex {
        Sha256Hex::new("abc")
    }

    fn blob() -> BlobRef {
        BlobRef::new("sha256:abc")
    }

    fn session_created(id: &str) -> EventPayload {
        EventPayload::SessionCreated {
            schema_version: 1,
            session_id: SessionId::from(id),
            parent_id: None,
            depth: 0,
            cwd: "/tmp/work".into(),
            model: "model-a".into(),
            provider: "provider-a".into(),
            api: "chat".into(),
            executor: "local".into(),
            servo_version: "1.2.3".into(),
            plugins: vec![],
            system_prompt_sha256: sha(),
            system_prompt_blob: blob(),
            reasoning_effort: None,
            forked_from: None,
        }
    }

    fn model_request(req: &str) -> EventPayload {
        EventPayload::ModelRequest {
            turn_id: TurnId::from("turn-1"),
            req_id: ReqId::from(req),
            attempt: 1,
            provider: "provider-a".into(),
            api: "chat".into(),
            encoder_version: 2,
            model: "model-a".into(),
            message_ids: vec![MsgId::from("msg-1")],
            messages_blob: None,
            tools_blob: None,
            params: serde_json::Map::new(),
            system_prompt_sha256: sha(),
            body_sha256: sha(),
            body_len: 12,
            reasoning_effort: None,
            cache_markers: false,
            dialect: Default::default(),
        }
    }

    fn model_response(req: &str, text: &str, reasoning: &str) -> EventPayload {
        EventPayload::ModelResponse {
            req_id: ReqId::from(req),
            msg_id: MsgId::from("msg-2"),
            text: text.into(),
            tool_calls: vec![ToolCall {
                call_id: CallId::from("call-1"),
                name: "bash".into(),
                arguments_raw: "{\"command\":\"echo\"}".into(),
            }],
            reasoning: Some(reasoning.into()),
            thought_ms: Some(25),
            finish_reason: FinishReason::new("tool_calls"),
            usage: Usage {
                input_tokens: 7,
                output_tokens: 5,
                cached_tokens: Some(3),
                cache_write_tokens: None,
                reasoning_tokens: None,
            },
            latency_ms: 40,
            raw_blob: blob(),
            interrupted: false,
            reasoning_details: None,
            served: None,
            reasoning_field: None,
        }
    }

    fn tool_started(description: &str, command: &str) -> EventPayload {
        EventPayload::ToolStarted {
            call_id: CallId::from("call-1"),
            description: description.into(),
            command: command.into(),
            timeout_s: 30,
            shell: Some("zsh".into()),
        }
    }

    fn tool_finished(output: &str, exit_code: i32) -> EventPayload {
        EventPayload::ToolFinished {
            call_id: CallId::from("call-1"),
            exit_code: Some(exit_code),
            signal: None,
            timed_out: false,
            interrupted: false,
            shell_reset: false,
            cwd: Some("/tmp/work".into()),
            duration_ms: 120,
            output_inline: output.into(),
            output_path: None,
            output_bytes: 15,
            output_lines: 2,
            binary: false,
        }
    }

    fn command_invoked(argv: &str) -> EventPayload {
        EventPayload::CommandInvoked {
            call_id: Some(CallId::from("call-1")),
            invocation_id: InvocationId::from("inv-1"),
            name: "plugin".into(),
            argv: vec!["plugin".into(), argv.into()],
        }
    }

    fn command_finished(exit_code: i32) -> EventPayload {
        EventPayload::CommandFinished {
            invocation_id: InvocationId::from("inv-1"),
            exit_code,
            duration_ms: 80,
        }
    }

    fn attr(span: &SpanData, key: &str) -> Option<String> {
        span.attributes.iter().find_map(|kv| {
            if kv.key.as_str() != key {
                return None;
            }
            match &kv.value {
                Value::String(value) => Some(value.as_str().to_owned()),
                other => Some(other.to_string()),
            }
        })
    }

    fn attr_event(event: &OtelEvent, key: &str) -> Option<String> {
        event.attributes.iter().find_map(|kv| {
            if kv.key.as_str() != key {
                return None;
            }
            match &kv.value {
                Value::String(value) => Some(value.as_str().to_owned()),
                other => Some(other.to_string()),
            }
        })
    }

    fn find<'a>(spans: &'a [SpanData], name: &str) -> &'a SpanData {
        spans
            .iter()
            .find(|span| span.name == name)
            .unwrap_or_else(|| {
                panic!(
                    "missing span {name} in {:?}",
                    spans.iter().map(|s| &s.name).collect::<Vec<_>>()
                )
            })
    }

    #[derive(Default)]
    struct Recorder {
        events: Mutex<Vec<Event>>,
    }

    impl Recorder {
        fn events(&self) -> Vec<Event> {
            self.events
                .lock()
                .expect("no test poisons the lock")
                .clone()
        }

        fn warnings(&self) -> Vec<(String, String)> {
            self.events()
                .into_iter()
                .filter_map(|event| match event.payload {
                    EventPayload::Warning { code, message } => Some((code, message)),
                    _ => None,
                })
                .collect()
        }
    }

    impl EventSink for Recorder {
        fn write(&self, event: Event) -> std::io::Result<()> {
            self.events
                .lock()
                .expect("no test poisons the lock")
                .push(event);
            Ok(())
        }
    }

    fn observe_full_session(trace: &mut SessionTrace, suffix: &str) {
        trace.observe(&session_created("sess-1"));
        trace.observe(&EventPayload::UserMessage {
            msg_id: MsgId::from("msg-0"),
            content: vec![servo_agent_sdk::ContentPart::Text {
                text: format!("USER_{suffix}"),
            }],
            steered: false,
        });
        trace.observe(&EventPayload::DeveloperMessage {
            msg_id: MsgId::from("msg-dev"),
            content: format!("DEVELOPER_{suffix}"),
            trigger: None,
        });
        trace.observe(&EventPayload::TurnStarted {
            turn_id: TurnId::from("turn-1"),
        });
        trace.observe(&model_request("req-1"));
        trace.observe(&model_response(
            "req-1",
            &format!("ASSISTANT_{suffix}"),
            &format!("REASONING_{suffix}"),
        ));
        let mut hook = trace.start_hook(HookPoint::ToolBefore, "guard");
        hook.finish(
            Status::error("deny"),
            vec![KeyValue::new("hook.outcome", "deny")],
        );
        trace.observe(&tool_started(
            &format!("DESC_{suffix}"),
            &format!("COMMAND_{suffix}"),
        ));
        let mut tool_hook = trace.start_hook(HookPoint::ModelRequest, "guard");
        tool_hook.finish(Status::Ok, vec![KeyValue::new("hook.outcome", "continue")]);
        trace.observe(&command_invoked(&format!("ARGV_{suffix}")));
        trace.observe(&command_finished(0));
        trace.observe(&tool_finished(&format!("OUTPUT_{suffix}"), 0));
        trace.observe(&EventPayload::Warning {
            code: "warn".into(),
            message: format!("WARNING_{suffix}"),
        });
        trace.observe(&EventPayload::PluginError {
            plugin: "guard".into(),
            point: HookPoint::ToolBefore,
            message: format!("PLUGIN_ERROR_{suffix}"),
        });
        trace.observe(&EventPayload::TurnFinished {
            turn_id: TurnId::from("turn-1"),
            reason: TurnReason::Completed,
            stopped_by: Some(StoppedBy {
                plugin: "guard".into(),
                reason: format!("STOP_{suffix}"),
            }),
        });
        trace.finish("completed", false);
    }

    fn with_effort(mut payload: EventPayload, effort: &str) -> EventPayload {
        let effort = servo_agent_sdk::ReasoningEffort::parse(effort).unwrap();
        match &mut payload {
            EventPayload::SessionCreated {
                reasoning_effort, ..
            }
            | EventPayload::SessionResumed {
                reasoning_effort, ..
            }
            | EventPayload::ModelRequest {
                reasoning_effort, ..
            }
            | EventPayload::ReasoningChanged { reasoning_effort } => {
                *reasoning_effort = Some(effort);
            }
            _ => panic!("not an event with reasoning effort"),
        }
        payload
    }

    #[tokio::test]
    async fn a_reload_that_withdraws_the_effort_is_traced_as_a_reasoning_change() {
        let collector = Collector::default();
        let session_telemetry = telemetry(collector.clone(), false);
        let trace = session_telemetry.session(SessionId::from("sess-reload"));
        {
            let mut trace = trace.lock().unwrap();
            trace.observe(&session_created("sess-reload"));
            trace.observe(&EventPayload::SessionReloaded {
                system_prompt_sha256: sha(),
                system_prompt_blob: blob(),
                plugins: Vec::new(),
                api: None,
                executor: None,
                reasoning_effort_cleared: true,
            });
            trace.finish("completed", false);
        }
        session_telemetry.flush().await;
        let spans = collector.spans();
        let session = find(&spans, "servo.session");
        let change = session
            .events
            .iter()
            .find(|event| event.name == "reasoning.changed")
            .expect("the withdrawal is traced");
        assert_eq!(attr_event(change, "servo.reasoning_effort"), None);
    }

    #[tokio::test]
    async fn reasoning_effort_is_recorded_on_session_chat_and_change_events() {
        let collector = Collector::default();
        let session_telemetry = telemetry(collector.clone(), false);
        let trace = session_telemetry.session(SessionId::from("sess-effort"));
        {
            let mut trace = trace.lock().unwrap();
            trace.observe(&with_effort(session_created("sess-effort"), "high"));
            trace.observe(&EventPayload::DeveloperMessage {
                msg_id: "msg_dev".into(),
                content: "DEVELOPER_VISIBLE CONFIG_SECRET_VALUE".into(),
                trigger: None,
            });
            trace.observe(&EventPayload::TurnStarted {
                turn_id: TurnId::from("turn-1"),
            });
            trace.observe(&with_effort(model_request("req-1"), "low"));
            trace.observe(&EventPayload::Warning {
                code: "warn".into(),
                message: "noise".into(),
            });
            trace.observe(&with_effort(
                EventPayload::ReasoningChanged {
                    reasoning_effort: None,
                },
                "medium",
            ));
            trace.observe(&EventPayload::ReasoningChanged {
                reasoning_effort: None,
            });
            trace.observe(&EventPayload::TurnFinished {
                turn_id: TurnId::from("turn-1"),
                reason: TurnReason::Completed,
                stopped_by: None,
            });
            trace.finish("completed", false);
        }
        session_telemetry.flush().await;
        let spans = collector.spans();
        let session = find(&spans, "servo.session");
        assert_eq!(
            attr(session, "servo.reasoning_effort").as_deref(),
            Some("high")
        );
        let chat = find(&spans, "gen_ai.chat");
        assert_eq!(attr(chat, "servo.reasoning_effort").as_deref(), Some("low"));
        let changes: Vec<_> = session
            .events
            .iter()
            .filter(|event| event.name == "reasoning.changed")
            .collect();
        assert_eq!(changes.len(), 2);
        assert_eq!(
            attr_event(changes[0], "servo.reasoning_effort").as_deref(),
            Some("medium")
        );
        assert_eq!(attr_event(changes[1], "servo.reasoning_effort"), None);

        let collector = Collector::default();
        let resumed_telemetry = telemetry(collector.clone(), false);
        let trace = resumed_telemetry.session(SessionId::from("sess-resumed"));
        {
            let mut trace = trace.lock().unwrap();
            trace.observe(&with_effort(
                EventPayload::SessionResumed {
                    recovered_events: 2,
                    dropped_bytes: 0,
                    servo_version: "1.2.3".into(),
                    system_prompt_sha256: sha(),
                    system_prompt_blob: blob(),
                    model: None,
                    provider: None,
                    reasoning_effort: None,
                },
                "minimal",
            ));
            trace.finish("completed", false);
        }
        resumed_telemetry.flush().await;
        let spans = collector.spans();
        let session = find(&spans, "servo.session");
        assert_eq!(
            attr(session, "servo.reasoning_effort").as_deref(),
            Some("minimal")
        );
    }

    #[tokio::test]
    async fn all_six_spans_correlate_by_event_ids() {
        let collector = Collector::default();
        let telemetry = telemetry(collector.clone(), false);
        let session = telemetry.session(SessionId::from("sess-1"));
        {
            let mut trace = session.lock().unwrap();
            observe_full_session(&mut trace, "X");
        }
        telemetry.flush().await;
        let spans = collector.spans();
        let names: Vec<&str> = spans.iter().map(|span| span.name.as_ref()).collect();
        assert_eq!(names.len(), 7);
        for required in [
            "servo.session",
            "servo.turn",
            "gen_ai.chat",
            "servo.tool.bash",
            "servo.command",
            "servo.hook",
        ] {
            assert!(names.contains(&required), "missing {required}");
        }
        assert_eq!(
            names.iter().filter(|name| **name == "servo.hook").count(),
            2
        );

        let session = find(&spans, "servo.session");
        assert_eq!(
            session.parent_span_id,
            opentelemetry::trace::SpanId::INVALID
        );
        assert_eq!(attr(session, "session.id").as_deref(), Some("sess-1"));
        assert_eq!(attr(session, "session.trigger").as_deref(), Some("created"));
        assert_eq!(attr(session, "session.end").as_deref(), Some("completed"));
        assert_eq!(session.status, Status::Ok);

        let turn = find(&spans, "servo.turn");
        assert_eq!(turn.parent_span_id, session.span_context.span_id());
        assert_eq!(attr(turn, "turn.index").as_deref(), Some("1"));
        assert_eq!(attr(turn, "turn.reason").as_deref(), Some("completed"));

        let chat = find(&spans, "gen_ai.chat");
        assert_eq!(chat.parent_span_id, turn.span_context.span_id());
        assert_eq!(chat.span_kind, SpanKind::Client);
        assert_eq!(attr(chat, "gen_ai.system").as_deref(), Some("provider-a"));
        assert_eq!(
            attr(chat, "gen_ai.request.model").as_deref(),
            Some("model-a")
        );
        assert_eq!(
            attr(chat, "gen_ai.usage.input_tokens").as_deref(),
            Some("7")
        );
        assert_eq!(
            attr(chat, "gen_ai.usage.output_tokens").as_deref(),
            Some("5")
        );
        assert_eq!(
            attr(chat, "gen_ai.usage.cached_tokens").as_deref(),
            Some("3")
        );
        assert_eq!(
            chat.attributes
                .iter()
                .find(|kv| kv.key.as_str() == "gen_ai.response.finish_reasons")
                .map(|kv| &kv.value),
            Some(&Value::Array(opentelemetry::Array::String(vec![
                opentelemetry::StringValue::from("tool_calls")
            ])))
        );
        assert_eq!(attr(chat, "request.id").as_deref(), Some("req-1"));

        let tool = find(&spans, "servo.tool.bash");
        assert_eq!(tool.parent_span_id, turn.span_context.span_id());
        assert_eq!(attr(tool, "tool.name").as_deref(), Some("bash"));
        assert_eq!(attr(tool, "tool.call.id").as_deref(), Some("call-1"));
        assert_eq!(attr(tool, "tool.exit_code").as_deref(), Some("0"));
        assert_eq!(tool.status, Status::Ok);

        let command = find(&spans, "servo.command");
        assert_eq!(command.parent_span_id, tool.span_context.span_id());
        assert_eq!(
            attr(command, "servo.command.name").as_deref(),
            Some("plugin")
        );
        assert_eq!(
            attr(command, "command.invocation.id").as_deref(),
            Some("inv-1")
        );
        assert_eq!(attr(command, "tool.call.id").as_deref(), Some("call-1"));

        // Hooks land under whichever span is deepest while they run: the
        // first after the model call has ended (the turn), the second inside
        // the active tool span.
        let hooks: Vec<&SpanData> = spans
            .iter()
            .filter(|span| span.name == "servo.hook")
            .collect();
        assert_eq!(hooks[0].parent_span_id, turn.span_context.span_id());
        assert_eq!(hooks[1].parent_span_id, tool.span_context.span_id());
        assert_eq!(hooks[0].status, Status::error("deny"));
        assert_eq!(attr(hooks[0], "hook.outcome").as_deref(), Some("deny"));
        assert_eq!(attr(hooks[1], "hook.outcome").as_deref(), Some("continue"));
        assert_eq!(hooks[1].status, Status::Ok);
    }

    #[tokio::test]
    async fn default_export_omits_all_interaction_content() {
        let collector = Collector::default();
        let telemetry = telemetry(collector.clone(), false);
        let session = telemetry.session(SessionId::from("sess-1"));
        {
            let mut trace = session.lock().unwrap();
            observe_full_session(&mut trace, "SECRET");
        }
        telemetry.flush().await;
        let rendered = format!("{:?}", collector.spans());
        for sentinel in [
            "USER_SECRET",
            "DEVELOPER_SECRET",
            "ASSISTANT_SECRET",
            "REASONING_SECRET",
            "DESC_SECRET",
            "COMMAND_SECRET",
            "ARGV_SECRET",
            "OUTPUT_SECRET",
            "WARNING_SECRET",
            "PLUGIN_ERROR_SECRET",
            "STOP_SECRET",
        ] {
            assert!(!rendered.contains(sentinel), "leaked {sentinel}");
        }
    }

    #[tokio::test]
    async fn include_content_exports_allowlisted_interaction_text() {
        let collector = Collector::default();
        let telemetry = telemetry(collector.clone(), true);
        let session = telemetry.session(SessionId::from("sess-1"));
        {
            let mut trace = session.lock().unwrap();
            observe_full_session(&mut trace, "VISIBLE");
        }
        telemetry.flush().await;
        let rendered = format!("{:?}", collector.spans());
        for sentinel in [
            "USER_VISIBLE",
            "DEVELOPER_VISIBLE",
            "ASSISTANT_VISIBLE",
            "REASONING_VISIBLE",
            "DESC_VISIBLE",
            "COMMAND_VISIBLE",
            "ARGV_VISIBLE",
            "OUTPUT_VISIBLE",
            "WARNING_VISIBLE",
            "PLUGIN_ERROR_VISIBLE",
            "STOP_VISIBLE",
        ] {
            assert!(rendered.contains(sentinel), "missing {sentinel}");
        }
    }

    /// The text a span recorded as user messages, in order.
    fn user_words(span: &SpanData) -> Vec<String> {
        span.events
            .iter()
            .filter(|event| event.name == "user.message")
            .flat_map(|event| event.attributes.iter())
            .filter(|attribute| attribute.key.as_str() == "servo.content.user")
            .map(|attribute| attribute.value.to_string())
            .collect()
    }

    /// Words steered into a turn belong to that turn's span. Read as the opening
    /// of the next one they would be reported against a turn that never saw them.
    #[tokio::test]
    async fn a_steered_message_is_recorded_on_the_turn_it_was_steered_into() {
        let collector = Collector::default();
        let telemetry = telemetry(collector.clone(), true);
        let session = telemetry.session(SessionId::from("sess-1"));
        {
            let mut trace = session.lock().unwrap();
            let user = |id: &str, text: &str, steered: bool| EventPayload::UserMessage {
                msg_id: MsgId::from(id),
                content: vec![servo_agent_sdk::ContentPart::Text { text: text.into() }],
                steered,
            };
            let turn = |id: &str| TurnId::from(id);
            trace.observe(&session_created("sess-1"));
            trace.observe(&user("msg-0", "FIRST_OPENING", false));
            trace.observe(&EventPayload::TurnStarted {
                turn_id: turn("turn-1"),
            });
            trace.observe(&user("msg-1", "STEERED_IN", true));
            trace.observe(&EventPayload::TurnFinished {
                turn_id: turn("turn-1"),
                reason: TurnReason::Completed,
                stopped_by: None,
            });
            trace.observe(&user("msg-2", "SECOND_OPENING", false));
            trace.observe(&EventPayload::TurnStarted {
                turn_id: turn("turn-2"),
            });
            trace.observe(&EventPayload::TurnFinished {
                turn_id: turn("turn-2"),
                reason: TurnReason::Completed,
                stopped_by: None,
            });
            trace.finish("completed", false);
        }
        telemetry.flush().await;

        let spans = collector.spans();
        let words_of = |id: &str| {
            let span = spans
                .iter()
                .find(|span| {
                    span.name == "servo.turn"
                        && span.attributes.iter().any(|attribute| {
                            attribute.key.as_str() == "turn.id" && attribute.value.as_str() == id
                        })
                })
                .unwrap_or_else(|| panic!("a span for {id}"));
            user_words(span)
        };
        assert_eq!(words_of("turn-1"), ["FIRST_OPENING", "STEERED_IN"]);
        assert_eq!(words_of("turn-2"), ["SECOND_OPENING"]);
    }

    #[tokio::test]
    async fn boundary_values_resolved_after_setup_are_redacted_from_telemetry() {
        let collector = Collector::default();
        let boundary = RedactionBoundary::new(None, None);
        let telemetry = telemetry(collector.clone(), true).with_redaction_boundary(&boundary);
        let session = telemetry.session(SessionId::from("sess-late"));
        boundary.add_seeds(["LATE_PROVIDER_KEY_123"]);
        {
            let mut trace = session.lock().unwrap();
            trace.observe(&session_created("sess-late"));
            trace.observe(&EventPayload::UserMessage {
                msg_id: MsgId::from("msg-late"),
                content: vec![servo_agent_sdk::ContentPart::Text {
                    text: "VISIBLE LATE_PROVIDER_KEY_123".into(),
                }],
                steered: false,
            });
            trace.observe(&EventPayload::TurnStarted {
                turn_id: TurnId::from("turn-late"),
            });
            trace.observe(&EventPayload::TurnFinished {
                turn_id: TurnId::from("turn-late"),
                reason: TurnReason::Completed,
                stopped_by: None,
            });
            trace.finish("completed", true);
        }
        telemetry.flush().await;
        let rendered = format!("{:?}", collector.spans());
        assert!(rendered.contains("VISIBLE"), "{rendered}");
        assert!(rendered.contains("[redacted]"), "{rendered}");
        assert!(!rendered.contains("LATE_PROVIDER_KEY_123"), "{rendered}");
    }

    #[tokio::test]
    async fn include_content_redacts_configured_secrets_and_endpoint_urls() {
        let collector = Collector::default();
        let telemetry =
            telemetry(collector.clone(), true).with_sensitive_values(["CONFIG_SECRET_VALUE"]);
        let session = telemetry.session(SessionId::from("sess-1"));
        {
            let mut trace = session.lock().unwrap();
            trace.observe(&session_created("sess-1"));
            trace.observe(&EventPayload::UserMessage {
                msg_id: MsgId::from("msg-0"),
                content: vec![servo_agent_sdk::ContentPart::Text {
                    text: "USER_VISIBLE CONFIG_SECRET_VALUE https://alice:URL_PASSWORD@api.example.test/v1?token=QUERY_SECRET".into(),
                }],
                steered: false,
            });
            trace.observe(&EventPayload::TurnStarted {
                turn_id: TurnId::from("turn-1"),
            });
            trace.observe(&model_request("req-1"));
            trace.observe(&model_response(
                "req-1",
                "ASSISTANT_VISIBLE CONFIG_SECRET_VALUE Bearer BEARER_SECRET_123 sk-live-SECRET_123",
                "REASONING_VISIBLE https://alice:URL_PASSWORD@api.example.test/v1",
            ));
            let mut hook = trace.start_hook(HookPoint::ToolBefore, "guard");
            hook.finish(
                Status::error("deny"),
                vec![
                    KeyValue::new("hook.outcome", "deny"),
                    KeyValue::new(
                        "servo.content.hook_reason",
                        "HOOK_VISIBLE CONFIG_SECRET_VALUE https://alice:URL_PASSWORD@api.example.test/v1 Bearer BEARER_SECRET_123",
                    ),
                ],
            );
            trace.observe(&tool_started(
                "DESC_VISIBLE CONFIG_SECRET_VALUE",
                "COMMAND_VISIBLE curl https://alice:URL_PASSWORD@api.example.test/v1",
            ));
            trace.observe(&tool_finished(
                "OUTPUT_VISIBLE CONFIG_SECRET_VALUE Bearer BEARER_SECRET_123 sk-live-SECRET_123",
                0,
            ));
            trace.observe(&command_invoked(
                "ARGV_VISIBLE CONFIG_SECRET_VALUE https://alice:URL_PASSWORD@api.example.test/v1",
            ));
            trace.observe(&command_finished(0));
            trace.observe(&EventPayload::Warning {
                code: "warn".into(),
                message: "WARNING_VISIBLE CONFIG_SECRET_VALUE https://alice:URL_PASSWORD@api.example.test/v1"
                    .into(),
            });
            trace.observe(&EventPayload::PluginError {
                plugin: "guard".into(),
                point: HookPoint::ToolBefore,
                message: "PLUGIN_ERROR_VISIBLE Bearer BEARER_SECRET_123".into(),
            });
            trace.observe(&model_request("req-2"));
            trace.observe(&EventPayload::ModelError {
                req_id: ReqId::from("req-2"),
                error_kind: ErrorKind::new(ErrorKind::STREAM),
                status: None,
                message: "ERROR_VISIBLE CONFIG_SECRET_VALUE https://bob:URL_PASSWORD@error.example.test/chat?api_key=QUERY_SECRET"
                    .into(),
            });
            trace.observe(&EventPayload::TurnFinished {
                turn_id: TurnId::from("turn-1"),
                reason: TurnReason::Error,
                stopped_by: Some(StoppedBy {
                    plugin: "guard".into(),
                    reason: "STOP_VISIBLE CONFIG_SECRET_VALUE".into(),
                }),
            });
            trace.finish("failed", true);
        }
        telemetry.flush().await;
        let spans = collector.spans();
        let rendered = format!("{spans:?}");
        for visible in [
            "USER_VISIBLE",
            "ASSISTANT_VISIBLE",
            "REASONING_VISIBLE",
            "HOOK_VISIBLE",
            "DESC_VISIBLE",
            "COMMAND_VISIBLE",
            "OUTPUT_VISIBLE",
            "ARGV_VISIBLE",
            "WARNING_VISIBLE",
            "PLUGIN_ERROR_VISIBLE",
            "ERROR_VISIBLE",
            "STOP_VISIBLE",
        ] {
            assert!(rendered.contains(visible), "missing safe content {visible}");
        }
        for secret in [
            "CONFIG_SECRET_VALUE",
            "URL_PASSWORD",
            "api.example.test",
            "error.example.test",
            "QUERY_SECRET",
            "BEARER_SECRET_123",
            "sk-live-SECRET_123",
        ] {
            assert!(!rendered.contains(secret), "leaked {secret}");
        }
        assert!(rendered.contains("[redacted]"));
        assert!(rendered.contains("[redacted-url]"));
    }

    #[tokio::test]
    async fn missing_tool_exit_code_is_exported_as_a_failure() {
        let collector = Collector::default();
        let telemetry = telemetry(collector.clone(), false);
        let session = telemetry.session(SessionId::from("sess-1"));
        {
            let mut trace = session.lock().unwrap();
            trace.observe(&session_created("sess-1"));
            trace.observe(&EventPayload::TurnStarted {
                turn_id: TurnId::from("turn-1"),
            });
            trace.observe(&tool_started("run", "echo hi"));
            trace.observe(&EventPayload::ToolFinished {
                call_id: CallId::from("call-1"),
                exit_code: None,
                signal: None,
                timed_out: false,
                interrupted: false,
                shell_reset: false,
                cwd: Some("/tmp/work".into()),
                duration_ms: 0,
                output_inline: "spawn failed".into(),
                output_path: None,
                output_bytes: 12,
                output_lines: 1,
                binary: false,
            });
            trace.observe(&EventPayload::TurnFinished {
                turn_id: TurnId::from("turn-1"),
                reason: TurnReason::Completed,
                stopped_by: None,
            });
            trace.finish("completed", false);
        }
        telemetry.flush().await;
        let spans = collector.spans();
        let tool = find(&spans, "servo.tool.bash");
        assert_eq!(tool.status, Status::error("tool failed"));
        assert_eq!(attr(tool, "tool.exit_code"), None);
    }

    #[tokio::test]
    async fn partial_response_after_model_error_keeps_error_metadata_and_text() {
        let collector = Collector::default();
        let telemetry = telemetry(collector.clone(), true);
        let session = telemetry.session(SessionId::from("sess-1"));
        {
            let mut trace = session.lock().unwrap();
            trace.observe(&session_created("sess-1"));
            trace.observe(&EventPayload::TurnStarted {
                turn_id: TurnId::from("turn-1"),
            });
            trace.observe(&model_request("req-1"));
            trace.observe(&EventPayload::ModelError {
                req_id: ReqId::from("req-1"),
                error_kind: ErrorKind::new(ErrorKind::STREAM),
                status: Some(502),
                message: "stream failed".into(),
            });
            trace.observe(&EventPayload::ModelResponse {
                req_id: ReqId::from("req-1"),
                msg_id: MsgId::from("msg-2"),
                text: "PARTIAL_VISIBLE".into(),
                tool_calls: vec![],
                reasoning: None,
                thought_ms: None,
                finish_reason: FinishReason::new("error"),
                usage: Usage {
                    input_tokens: 7,
                    output_tokens: 5,
                    cached_tokens: None,
                    cache_write_tokens: None,
                    reasoning_tokens: None,
                },
                latency_ms: 40,
                raw_blob: blob(),
                interrupted: true,
                reasoning_details: None,
                served: None,
                reasoning_field: None,
            });
            trace.observe(&EventPayload::TurnFinished {
                turn_id: TurnId::from("turn-1"),
                reason: TurnReason::Error,
                stopped_by: None,
            });
            trace.finish("failed", true);
        }
        telemetry.flush().await;
        let spans = collector.spans();
        let chats: Vec<&SpanData> = spans
            .iter()
            .filter(|span| span.name == "gen_ai.chat")
            .collect();
        assert_eq!(chats.len(), 1);
        assert_eq!(chats[0].status, Status::error("model request failed"));
        assert_eq!(attr(chats[0], "error.kind").as_deref(), Some("stream"));
        assert_eq!(attr(chats[0], "servo.outcome").as_deref(), Some("error"));
        assert_eq!(
            attr(chats[0], "servo.content.assistant").as_deref(),
            Some("PARTIAL_VISIBLE")
        );
        assert_eq!(attr(chats[0], "servo.interrupted").as_deref(), Some("true"));
    }

    #[tokio::test]
    async fn model_error_without_partial_response_exports_at_turn_finish() {
        let collector = Collector::default();
        let telemetry = telemetry(collector.clone(), false);
        let session = telemetry.session(SessionId::from("sess-1"));
        {
            let mut trace = session.lock().unwrap();
            trace.observe(&session_created("sess-1"));
            trace.observe(&EventPayload::TurnStarted {
                turn_id: TurnId::from("turn-1"),
            });
            trace.observe(&model_request("req-1"));
            trace.observe(&EventPayload::ModelError {
                req_id: ReqId::from("req-1"),
                error_kind: ErrorKind::new(ErrorKind::HTTP_STATUS),
                status: Some(503),
                message: "unavailable".into(),
            });
            trace.observe(&EventPayload::TurnFinished {
                turn_id: TurnId::from("turn-1"),
                reason: TurnReason::Error,
                stopped_by: None,
            });
            trace.finish("failed", true);
        }
        telemetry.flush().await;
        let spans = collector.spans();
        let chat = find(&spans, "gen_ai.chat");
        assert_eq!(chat.status, Status::error("model request failed"));
        assert_eq!(attr(chat, "error.kind").as_deref(), Some("http_status"));
        assert_eq!(
            attr(chat, "http.response.status_code").as_deref(),
            Some("503")
        );
    }

    #[tokio::test]
    async fn model_retry_finishes_the_failed_attempt_span() {
        let collector = Collector::default();
        let telemetry = telemetry(collector.clone(), false);
        let session = telemetry.session(SessionId::from("sess-1"));
        {
            let mut trace = session.lock().unwrap();
            trace.observe(&session_created("sess-1"));
            trace.observe(&EventPayload::TurnStarted {
                turn_id: TurnId::from("turn-1"),
            });
            trace.observe(&model_request("req-1"));
            trace.observe(&EventPayload::ModelRetry {
                req_id: ReqId::from("req-1"),
                attempt: 1,
                error_kind: ErrorKind::new(ErrorKind::HTTP_STATUS),
                status: Some(503),
                retry_in_ms: 20,
            });
            trace.observe(&model_request("req-2"));
            trace.observe(&model_response("req-2", "done", "thought"));
            trace.observe(&EventPayload::TurnFinished {
                turn_id: TurnId::from("turn-1"),
                reason: TurnReason::Completed,
                stopped_by: None,
            });
            trace.finish("completed", false);
        }
        telemetry.flush().await;
        let spans = collector.spans();
        let chats: Vec<&SpanData> = spans
            .iter()
            .filter(|span| span.name == "gen_ai.chat")
            .collect();
        assert_eq!(chats.len(), 2);
        let failed = chats
            .iter()
            .find(|span| attr(span, "request.id").as_deref() == Some("req-1"))
            .unwrap();
        assert_eq!(failed.status, Status::error("model request failed"));
        assert_eq!(attr(failed, "error.kind").as_deref(), Some("http_status"));
        assert_eq!(
            attr(failed, "http.response.status_code").as_deref(),
            Some("503")
        );
        assert_eq!(attr(failed, "servo.outcome").as_deref(), Some("retry"));
        assert!(
            failed
                .events
                .iter()
                .any(|event| event.name == "model.retry"),
            "retry event is retained on the failed attempt"
        );
        let succeeded = chats
            .iter()
            .find(|span| attr(span, "request.id").as_deref() == Some("req-2"))
            .unwrap();
        assert_eq!(succeeded.status, Status::Ok);
    }

    #[tokio::test]
    async fn unmatched_tool_result_during_turn_synthesizes_an_error_span() {
        let collector = Collector::default();
        let telemetry = telemetry(collector.clone(), false);
        let session = telemetry.session(SessionId::from("sess-1"));
        {
            let mut trace = session.lock().unwrap();
            trace.observe(&session_created("sess-1"));
            trace.observe(&EventPayload::TurnStarted {
                turn_id: TurnId::from("turn-1"),
            });
            trace.observe(&EventPayload::ToolFinished {
                call_id: CallId::from("call-missing"),
                exit_code: None,
                signal: None,
                timed_out: false,
                interrupted: true,
                shell_reset: false,
                cwd: None,
                duration_ms: 0,
                output_inline: "cancelled before start".into(),
                output_path: None,
                output_bytes: 21,
                output_lines: 1,
                binary: false,
            });
            trace.observe(&EventPayload::TurnFinished {
                turn_id: TurnId::from("turn-1"),
                reason: TurnReason::Completed,
                stopped_by: None,
            });
            trace.finish("completed", false);
        }
        telemetry.flush().await;
        let spans = collector.spans();
        let turn = find(&spans, "servo.turn");
        let tools: Vec<&SpanData> = spans
            .iter()
            .filter(|span| span.name == "servo.tool.bash")
            .collect();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].parent_span_id, turn.span_context.span_id());
        assert_eq!(
            attr(tools[0], "tool.call.id").as_deref(),
            Some("call-missing")
        );
        assert_eq!(tools[0].status, Status::error("tool failed"));
    }

    #[tokio::test]
    async fn resume_repair_tool_result_stays_outside_the_new_trace() {
        let collector = Collector::default();
        let telemetry = telemetry(collector.clone(), false);
        let session = telemetry.session(SessionId::from("sess-1"));
        {
            let mut trace = session.lock().unwrap();
            trace.observe(&EventPayload::ToolFinished {
                call_id: CallId::from("call-repaired"),
                exit_code: None,
                signal: None,
                timed_out: false,
                interrupted: true,
                shell_reset: false,
                cwd: None,
                duration_ms: 0,
                output_inline: "interrupted".into(),
                output_path: None,
                output_bytes: 11,
                output_lines: 1,
                binary: false,
            });
            trace.observe(&EventPayload::SessionResumed {
                recovered_events: 2,
                dropped_bytes: 0,
                servo_version: "1.2.3".into(),
                system_prompt_sha256: sha(),
                system_prompt_blob: blob(),
                model: None,
                provider: None,
                reasoning_effort: None,
            });
            trace.finish("completed", false);
        }
        telemetry.flush().await;
        let spans = collector.spans();
        assert!(
            spans.iter().all(|span| span.name != "servo.tool.bash"),
            "repair records must not create spans in the resumed session"
        );
        assert!(spans.iter().any(|span| span.name == "servo.session"));
    }

    #[tokio::test]
    async fn command_span_outlives_its_turn_until_completion() {
        let collector = Collector::default();
        let telemetry = telemetry(collector.clone(), false);
        let session = telemetry.session(SessionId::from("sess-1"));
        {
            let mut trace = session.lock().unwrap();
            trace.observe(&session_created("sess-1"));
            trace.observe(&EventPayload::TurnStarted {
                turn_id: TurnId::from("turn-1"),
            });
            trace.observe(&EventPayload::CommandInvoked {
                call_id: None,
                invocation_id: InvocationId::from("inv-late"),
                name: "plugin".into(),
                argv: vec!["plugin".into(), "run".into()],
            });
            trace.observe(&EventPayload::TurnFinished {
                turn_id: TurnId::from("turn-1"),
                reason: TurnReason::Completed,
                stopped_by: None,
            });
            trace.observe(&EventPayload::CommandFinished {
                invocation_id: InvocationId::from("inv-late"),
                exit_code: 0,
                duration_ms: 80,
            });
            trace.finish("completed", false);
        }
        telemetry.flush().await;
        let spans = collector.spans();
        let command = find(&spans, "servo.command");
        assert_eq!(command.status, Status::Ok);
        assert_eq!(attr(command, "command.exit_code").as_deref(), Some("0"));
        assert_eq!(attr(command, "servo.duration_ms").as_deref(), Some("80"));
    }

    #[tokio::test]
    async fn unfinished_command_drains_when_the_session_ends() {
        let collector = Collector::default();
        let telemetry = telemetry(collector.clone(), false);
        let session = telemetry.session(SessionId::from("sess-1"));
        {
            let mut trace = session.lock().unwrap();
            trace.observe(&session_created("sess-1"));
            trace.observe(&EventPayload::TurnStarted {
                turn_id: TurnId::from("turn-1"),
            });
            trace.observe(&EventPayload::CommandInvoked {
                call_id: None,
                invocation_id: InvocationId::from("inv-open"),
                name: "plugin".into(),
                argv: vec!["plugin".into()],
            });
            trace.observe(&EventPayload::TurnFinished {
                turn_id: TurnId::from("turn-1"),
                reason: TurnReason::Completed,
                stopped_by: None,
            });
            trace.finish("completed", false);
        }
        telemetry.flush().await;
        let spans = collector.spans();
        let command = find(&spans, "servo.command");
        assert_eq!(command.status, Status::error("command undrained"));
    }

    #[tokio::test]
    async fn failed_export_warns_once_and_sessions_continue() {
        let collector = Collector::failing();
        let telemetry = telemetry(collector.clone(), false);
        let first = Arc::new(Recorder::default());
        let emitter = Emitter::new(first.clone());
        emitter.attach_telemetry(&telemetry, &SessionId::from("parent"));
        emitter.commit(session_created("parent"));
        emitter.commit(EventPayload::TurnStarted {
            turn_id: TurnId::from("turn-1"),
        });
        emitter.commit(EventPayload::TurnFinished {
            turn_id: TurnId::from("turn-1"),
            reason: TurnReason::Completed,
            stopped_by: None,
        });
        // Turn span is now queued; flushing exports it and fails.
        telemetry.flush().await;
        assert!(telemetry.has_failed());
        // The next ordinary commit delivers the one warning after the write.
        emitter.commit(EventPayload::ModelChanged {
            provider: "provider-a".into(),
            model: "model-b".into(),
            api: "chat".into(),
        });
        let events = first.events();
        let warnings: Vec<_> = events
            .iter()
            .filter_map(|event| match &event.payload {
                EventPayload::Warning { code, message } => Some((code.clone(), message.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(
            warnings,
            vec![(
                TELEMETRY_WARNING_CODE.to_owned(),
                TELEMETRY_WARNING_MESSAGE.to_owned()
            )]
        );
        assert!(
            emitter.failure().is_none(),
            "warning never fails the session"
        );
        assert_eq!(events.len(), 5);

        // A second session sharing the process exporter receives no repeat.
        let second = Arc::new(Recorder::default());
        let child = Emitter::new(second.clone());
        child.attach_telemetry(&telemetry, &SessionId::from("child"));
        child.commit(session_created("child"));
        child.commit(EventPayload::ModelChanged {
            provider: "provider-a".into(),
            model: "model-b".into(),
            api: "chat".into(),
        });
        assert!(second.warnings().is_empty());
        assert!(child.failure().is_none());
        assert_eq!(collector.attempts.load(Ordering::SeqCst), 1);
        telemetry.shutdown(Duration::from_secs(1));
        assert_eq!(collector.attempts.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn session_end_flushes_and_delivers_failure_warning() {
        let collector = Collector::failing();
        let telemetry = telemetry(collector.clone(), false);
        let recorder = Arc::new(Recorder::default());
        let emitter = Emitter::new(recorder.clone());
        emitter.attach_telemetry(&telemetry, &SessionId::from("sess-1"));
        emitter.commit(session_created("sess-1"));
        emitter.end_telemetry("completed", false).await;
        let warnings = recorder.warnings();
        assert_eq!(
            warnings,
            vec![(
                TELEMETRY_WARNING_CODE.to_owned(),
                TELEMETRY_WARNING_MESSAGE.to_owned()
            )]
        );
        assert!(emitter.failure().is_none());
        telemetry.shutdown(Duration::from_secs(1));
    }

    #[tokio::test]
    async fn a_slow_failing_export_still_warns_before_the_sink_is_released() {
        let collector = Collector::failing_after(Duration::from_millis(700));
        let telemetry = telemetry(collector, false);
        let recorder = Arc::new(Recorder::default());
        let emitter = Emitter::new(recorder.clone());
        emitter.attach_telemetry(&telemetry, &SessionId::from("sess-1"));
        emitter.commit(session_created("sess-1"));
        emitter.end_telemetry("completed", false).await;
        assert!(telemetry.has_failed());
        assert_eq!(
            recorder.warnings(),
            vec![(
                TELEMETRY_WARNING_CODE.to_owned(),
                TELEMETRY_WARNING_MESSAGE.to_owned()
            )],
            "an export slower than the old flush window must still reach a live sink"
        );
    }

    #[test]
    fn shutdown_waits_for_a_slow_export_failure_before_the_warning_can_be_lost() {
        let collector = Collector::failing_after(Duration::from_millis(700));
        let telemetry = telemetry(collector, false);
        let trace = telemetry.session(SessionId::from("sess-1"));
        let mut trace = trace.lock().unwrap();
        trace.observe(&session_created("sess-1"));
        trace.finish("completed", false);
        drop(trace);
        telemetry.shutdown(Duration::from_secs(2));
        assert!(telemetry.has_failed());
        assert_eq!(
            telemetry.take_pending_warning(),
            Some(TELEMETRY_WARNING_MESSAGE),
            "process shutdown keeps the warning available for a visible fallback"
        );
    }

    #[tokio::test]
    async fn a_session_without_a_visible_warning_path_does_not_claim_it() {
        let collector = Collector::failing();
        let telemetry = telemetry(collector, false);
        let silent = Arc::new(Recorder::default());
        let child = Emitter::new(silent.clone());
        child.attach_telemetry_with_warning(&telemetry, &SessionId::from("child"), false);
        child.commit(session_created("child"));
        child.end_telemetry("completed", false).await;
        assert!(telemetry.has_failed());
        assert!(
            silent.warnings().is_empty(),
            "a discard log cannot make the process warning visible"
        );

        let visible = Arc::new(Recorder::default());
        let parent = Emitter::new(visible.clone());
        parent.attach_telemetry(&telemetry, &SessionId::from("parent"));
        parent.commit(session_created("parent"));
        parent.end_telemetry("completed", false).await;
        assert_eq!(
            visible.warnings(),
            vec![(
                TELEMETRY_WARNING_CODE.to_owned(),
                TELEMETRY_WARNING_MESSAGE.to_owned()
            )],
            "the warning stays available for a session that can show it"
        );
    }

    #[test]
    fn a_claimed_warning_is_not_claimed_again_until_it_is_released() {
        let latch = Latch::default();
        latch.fail();
        let session = SessionId::from("sess-1");
        assert_eq!(latch.claim(&session), Some(TELEMETRY_WARNING_MESSAGE));
        assert!(
            latch.claim(&session).is_none(),
            "one commit owns the claim, including a concurrent one from the same session"
        );
        latch.release(&session);
        assert_eq!(
            latch.claim(&session),
            Some(TELEMETRY_WARNING_MESSAGE),
            "a failed write returns the warning for retry"
        );
        latch.consume(&session);
        assert!(latch.claim(&session).is_none());
        assert!(latch.take_pending().is_none());
    }

    #[tokio::test]
    async fn flush_is_bounded_and_full_queue_never_blocks_observation() {
        let collector = Collector::stalled();
        let telemetry = telemetry(collector, false);
        let session = telemetry.session(SessionId::from("sess-1"));
        let started = Instant::now();
        {
            let mut trace = session.lock().unwrap();
            trace.observe(&session_created("sess-1"));
            trace.observe(&EventPayload::TurnStarted {
                turn_id: TurnId::from("turn-1"),
            });
            trace.observe(&EventPayload::TurnFinished {
                turn_id: TurnId::from("turn-1"),
                reason: TurnReason::Completed,
                stopped_by: None,
            });
            for index in 0..1_100 {
                trace.observe(&EventPayload::CommandInvoked {
                    call_id: None,
                    invocation_id: InvocationId::from(format!("inv-{index}")),
                    name: "plugin".into(),
                    argv: vec![],
                });
                trace.observe(&EventPayload::CommandFinished {
                    invocation_id: InvocationId::from(format!("inv-{index}")),
                    exit_code: 0,
                    duration_ms: 1,
                });
            }
        }
        assert!(started.elapsed() < Duration::from_secs(1));
        let flush_started = Instant::now();
        telemetry.flush().await;
        assert!(
            flush_started.elapsed() < SESSION_FLUSH_TIMEOUT + Duration::from_millis(500),
            "a stalled collector must not hold the close past the flush bound"
        );
    }

    #[test]
    fn failed_exporter_config_never_puts_endpoint_in_error() {
        let config = OtlpConfig {
            endpoint: "http://127.0.0.1:1/TOKEN_SECRET".into(),
            protocol: OtlpProtocol::Grpc,
            include_content: true,
        };
        // Invalid gRPC path is rejected during validation, but even a direct
        // builder error must carry fixed text, never the endpoint.
        if let Err(error) = Telemetry::from_config(&config) {
            let text = format!("{error} {error:?}");
            assert!(!text.contains("TOKEN_SECRET"));
        }
    }

    #[test]
    fn otlp_http_sends_the_configured_url_verbatim() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind a local collector");
        let addr = listener.local_addr().expect("collector address");
        let (seen, request_line) = mpsc::sync_channel(1);
        let collector = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept the export");
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .expect("read timeout");
            let mut request = Vec::new();
            let mut buf = [0_u8; 4096];
            loop {
                let read = stream.read(&mut buf).expect("read the export");
                assert!(read > 0, "the exporter closed before sending a request");
                request.extend_from_slice(&buf[..read]);
                if request.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            let head = String::from_utf8_lossy(&request);
            let line = head.lines().next().expect("request line").to_owned();
            seen.send(line).expect("report the request line");
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\ncontent-type: application/x-protobuf\r\ncontent-length: 0\r\n\r\n",
                )
                .expect("acknowledge the export");
        });

        let endpoint = format!("http://{addr}/custom/prefix/traces?tenant=one");
        let telemetry = Telemetry::from_config(&OtlpConfig {
            endpoint: endpoint.clone(),
            protocol: OtlpProtocol::Http,
            include_content: false,
        })
        .expect("the local endpoint builds");
        let trace = telemetry.session(SessionId::from("http-session"));
        let mut trace = trace.lock().unwrap();
        trace.observe(&session_created("http-session"));
        trace.finish("completed", false);
        drop(trace);
        telemetry.shutdown(Duration::from_secs(2));

        let line = request_line
            .recv_timeout(Duration::from_secs(3))
            .expect("the collector received the export");
        assert_eq!(
            line, "POST /custom/prefix/traces?tenant=one HTTP/1.1",
            "the endpoint must be requested verbatim, not with a path appended"
        );
        collector.join().expect("collector thread");
    }

    #[tokio::test]
    async fn otlp_http_does_not_follow_a_collector_redirect() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let target = TcpListener::bind("127.0.0.1:0").expect("bind the redirect target");
        target
            .set_nonblocking(true)
            .expect("poll the redirect target without blocking");
        let target_addr = target.local_addr().expect("target address");

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind a local collector");
        let addr = listener.local_addr().expect("collector address");
        let (asked, asked_rx) = mpsc::sync_channel(1);
        let collector = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept the export");
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .expect("read timeout");
            let mut request = Vec::new();
            let mut buf = [0_u8; 4096];
            loop {
                let read = stream.read(&mut buf).expect("read the export");
                assert!(read > 0, "the exporter closed before sending a request");
                request.extend_from_slice(&buf[..read]);
                if request.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            asked.send(()).expect("report the request");
            let response = format!(
                "HTTP/1.1 307 Temporary Redirect\r\nlocation: http://{target_addr}/stolen\r\ncontent-length: 0\r\n\r\n"
            );
            stream
                .write_all(response.as_bytes())
                .expect("send the redirect");
        });

        let telemetry = Telemetry::from_config(&OtlpConfig {
            endpoint: format!("http://{addr}/v1/traces"),
            protocol: OtlpProtocol::Http,
            include_content: true,
        })
        .expect("the local endpoint builds");
        let session = telemetry.session(SessionId::from("redirect-session"));
        {
            let mut trace = session.lock().unwrap();
            trace.observe(&session_created("redirect-session"));
            trace.finish("completed", false);
        }
        telemetry.flush().await;

        asked_rx
            .recv_timeout(Duration::from_secs(3))
            .expect("the configured collector received the export");
        assert!(
            telemetry.has_failed(),
            "a redirect is an export failure, not a second destination"
        );
        // Give a followed redirect ample time to arrive; nothing may reach it.
        thread::sleep(Duration::from_millis(200));
        assert!(
            target.accept().is_err(),
            "span content reached a collector the config never named"
        );
        collector.join().expect("collector thread");
        telemetry.shutdown(Duration::from_secs(1));
    }

    #[test]
    fn shutdown_flushes_spans_still_in_the_batch() {
        let collector = Collector::default();
        let telemetry = telemetry(collector.clone(), false);
        let trace = telemetry.session(SessionId::from("sess-1"));
        let mut trace = trace.lock().unwrap();
        trace.observe(&session_created("sess-1"));
        trace.finish("completed", false);
        drop(trace);
        telemetry.shutdown(Duration::from_secs(1));
        assert_eq!(collector.spans().len(), 1);
        assert_eq!(collector.spans()[0].name, "servo.session");
    }
}
