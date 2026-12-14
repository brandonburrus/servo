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
use opentelemetry::{Context, KeyValue};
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

/// The one warning a process emits when trace export fails.
pub const TELEMETRY_WARNING_CODE: &str = "telemetry.export";
/// The fixed warning text. It never includes the endpoint or exporter error.
pub const TELEMETRY_WARNING_MESSAGE: &str =
    "trace export failed and is disabled for this process; the session continues";

/// How long one export attempt may take before it is treated as failed.
const EXPORT_TIMEOUT: Duration = Duration::from_secs(2);
/// How long a session-end flush waits for queued spans.
const FLUSH_TIMEOUT: Duration = Duration::from_millis(500);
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
        if warning.pending
            && warning
                .claimed
                .as_ref()
                .is_none_or(|owner| owner == session)
        {
            warning.claimed = Some(session.clone());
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
    include_content: bool,
    latch: Arc<Latch>,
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
        Ok(Self::from_parts(sender, resource, include_content, latch))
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
        Self::from_parts(sender, resource, include_content, latch)
    }

    fn from_parts(
        sender: mpsc::SyncSender<Message>,
        resource: Resource,
        include_content: bool,
        latch: Arc<Latch>,
    ) -> Self {
        let processor = TelemetryProcessor {
            sender,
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
                include_content,
                latch,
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

    /// Ask the exporter to send queued spans within a bounded delay.
    pub fn flush(&self) {
        let _ = self.inner.provider.force_flush();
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

enum Message {
    Span(Box<SpanData>),
    Flush(mpsc::SyncSender<()>),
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
                        let _ = ack.send(());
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
        if self.sender.try_send(Message::Flush(ack)).is_err() {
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
    ended: bool,
}

impl SpanNode {
    fn start(
        tracer: &SdkTracer,
        name: &'static str,
        kind: SpanKind,
        attrs: Vec<KeyValue>,
        parent: &Context,
    ) -> Self {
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
            ended: false,
        }
    }

    fn add_event(&self, name: &'static str, attrs: Vec<KeyValue>) {
        if !self.ended {
            self.span
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .add_event(name, attrs);
        }
    }

    pub(crate) fn finish(&mut self, status: Status, attrs: Vec<KeyValue>) {
        if self.ended {
            return;
        }
        self.ended = true;
        let mut span = self.span.lock().unwrap_or_else(PoisonError::into_inner);
        span.set_attributes(attrs);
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
    tools: HashMap<String, Active>,
    commands: HashMap<String, Active>,
    order: u64,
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
            tools: HashMap::new(),
            commands: HashMap::new(),
            order: 0,
        }
    }

    fn tracer(&self) -> &SdkTracer {
        &self.telemetry.inner.tracer
    }

    fn content(&self) -> bool {
        self.telemetry.inner.include_content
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
                self.start_session(session_id.clone(), attrs);
            }
            EventPayload::SessionResumed {
                recovered_events,
                dropped_bytes,
                servo_version,
                model,
                provider,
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
                self.start_session_label(session_id, attrs);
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
                );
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
                self.drain_children();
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
                ..
            } => {
                let parent = self.turn_parent();
                let attrs = vec![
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
                let span = SpanNode::start(
                    self.tracer(),
                    "gen_ai.chat",
                    SpanKind::Client,
                    attrs,
                    &parent,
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
                            finish_reason.as_str().to_owned(),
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
                }
            }
            EventPayload::ModelError {
                req_id,
                error_kind,
                status: http_status,
                message,
            } => {
                let mut attrs = vec![
                    KeyValue::new("error.kind", format!("{error_kind:?}")),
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
                if let Some(mut span) = self.models.remove(req_id.as_str()) {
                    span.span
                        .finish(Status::error("model request failed"), attrs);
                }
            }
            EventPayload::ModelRetry {
                req_id,
                error_kind,
                status: http_status,
                ..
            } => {
                if let Some(span) = self.models.get(req_id.as_str()) {
                    let mut attrs = vec![
                        KeyValue::new("error.kind", format!("{error_kind:?}")),
                        KeyValue::new("servo.outcome", "retry"),
                    ];
                    if let Some(status) = http_status {
                        attrs.push(KeyValue::new(
                            "http.response.status_code",
                            i64::from(*status),
                        ));
                    }
                    span.span.add_event("model.retry", attrs);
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
                    || exit_code.is_some_and(|code| code != 0)
                    || signal.is_some();
                let status = if failed {
                    Status::error(if *timed_out {
                        "tool timed out"
                    } else {
                        "tool failed"
                    })
                } else {
                    Status::Ok
                };
                if let Some(mut span) = self.tools.remove(call_id.as_str()) {
                    span.span.finish(status, attrs);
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

    fn drain_children(&mut self) {
        for (_, mut span) in self.models.drain() {
            span.span
                .finish(Status::error("model request undrained"), vec![]);
        }
        for (_, mut span) in self.tools.drain() {
            span.span
                .finish(Status::error("tool call undrained"), vec![]);
        }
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
        self.drain_children();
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

    use opentelemetry::trace::{SpanKind, Status};
    use opentelemetry::{KeyValue, Value};
    use opentelemetry_sdk::error::{OTelSdkError, OTelSdkResult};
    use servo_agent_sdk::{
        BlobRef, CallId, Event, EventPayload, FinishReason, HookPoint, InvocationId, MsgId, ReqId,
        Sha256Hex, StoppedBy, ToolCall, TurnId, TurnReason, Usage,
    };

    use super::*;
    use crate::{Emitter, EventSink};

    #[derive(Clone, Debug, Default)]
    struct Collector {
        spans: Arc<Mutex<Vec<SpanData>>>,
        attempts: Arc<AtomicUsize>,
        fail: bool,
        stall: bool,
    }

    impl Collector {
        fn failing() -> Self {
            Self {
                fail: true,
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
            async move {
                if stall {
                    std::future::pending::<()>().await;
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
            },
            latency_ms: 40,
            raw_blob: blob(),
            interrupted: false,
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

    #[test]
    fn all_six_spans_correlate_by_event_ids() {
        let collector = Collector::default();
        let telemetry = telemetry(collector.clone(), false);
        let trace = telemetry.session(SessionId::from("sess-1"));
        let mut trace = trace.lock().unwrap();
        observe_full_session(&mut trace, "X");
        drop(trace);
        telemetry.flush();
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
            attr(chat, "gen_ai.response.finish_reasons").as_deref(),
            Some("tool_calls")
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

    #[test]
    fn default_export_omits_all_interaction_content() {
        let collector = Collector::default();
        let telemetry = telemetry(collector.clone(), false);
        let trace = telemetry.session(SessionId::from("sess-1"));
        let mut trace = trace.lock().unwrap();
        observe_full_session(&mut trace, "SECRET");
        drop(trace);
        telemetry.flush();
        let rendered = format!("{:?}", collector.spans());
        for sentinel in [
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

    #[test]
    fn include_content_exports_allowlisted_interaction_text() {
        let collector = Collector::default();
        let telemetry = telemetry(collector.clone(), true);
        let trace = telemetry.session(SessionId::from("sess-1"));
        let mut trace = trace.lock().unwrap();
        observe_full_session(&mut trace, "VISIBLE");
        drop(trace);
        telemetry.flush();
        let rendered = format!("{:?}", collector.spans());
        for sentinel in [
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

    #[test]
    fn failed_export_warns_once_and_sessions_continue() {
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
        telemetry.flush();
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

    #[test]
    fn session_end_flushes_and_delivers_failure_warning() {
        let collector = Collector::failing();
        let telemetry = telemetry(collector.clone(), false);
        let recorder = Arc::new(Recorder::default());
        let emitter = Emitter::new(recorder.clone());
        emitter.attach_telemetry(&telemetry, &SessionId::from("sess-1"));
        emitter.commit(session_created("sess-1"));
        emitter.end_telemetry("completed", false);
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

    #[test]
    fn flush_is_bounded_and_full_queue_never_blocks_observation() {
        let collector = Collector::stalled();
        let telemetry = telemetry(collector, false);
        let trace = telemetry.session(SessionId::from("sess-1"));
        let mut trace = trace.lock().unwrap();
        trace.observe(&session_created("sess-1"));
        trace.observe(&EventPayload::TurnStarted {
            turn_id: TurnId::from("turn-1"),
        });
        trace.observe(&EventPayload::TurnFinished {
            turn_id: TurnId::from("turn-1"),
            reason: TurnReason::Completed,
            stopped_by: None,
        });
        let started = Instant::now();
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
        assert!(started.elapsed() < Duration::from_secs(1));
        let flush_started = Instant::now();
        telemetry.flush();
        assert!(flush_started.elapsed() < Duration::from_millis(900));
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
