//! The OpenAI-compatible Chat Completions dialect.
//!
//! One `POST {base_url}/chat/completions` per request. The reply is read as
//! server-sent events and each chunk becomes a delta as it arrives, so the
//! transcript fills in while the model is still talking; `stream: false` asks for
//! the whole body instead, which is the same deltas decoded at once.
//!
//! Determinism is the contract here. `encode` builds the body from sorted JSON
//! objects with no timestamps, so encoding the same request twice — in this
//! process or a year from now — produces identical bytes, which is what lets a
//! stored `body_sha256` be re-verified.

use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

use async_trait::async_trait;
use futures::stream::BoxStream;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, RETRY_AFTER};
use serde::Deserialize;
use serde_json::{Map, Value};
use servo_agent_sdk::{CallId, FinishReason, ModelDelta, ModelRequest, Usage, WireRequest};
use servo_agent_sdk::{Error, Provider, Result};
use tokio_util::sync::CancellationToken;

use crate::config::{DEFAULT_API, Endpoint, KeySource};
use crate::redact::Redactions;

mod encoder;

#[cfg(test)]
pub(crate) use encoder::MAX_CACHE_MARKERS;
pub(crate) use encoder::{
    ENCODER_VERSION, EncodeError, SUPPORTED_ENCODER_VERSIONS, encode_body, encode_body_at,
    supports_version,
};

/// How long a whole non-streaming reply may take before the request is abandoned.
///
/// Nothing in the spec pins this yet. It has to be generous: a long answer from a
/// slow model is not a failure, and the user can always cancel.
const REQUEST_TIMEOUT_S: u64 = 600;
/// How long the TCP/TLS connection may take to establish.
const CONNECT_TIMEOUT_S: u64 = 15;
/// How long the endpoint has to send response headers. Streaming headers are
/// mandatory even when the first token takes a while.
const FIRST_BYTE_TIMEOUT_S: u64 = 120;
/// How long a stream may go without sending another chunk. A slow stream that
/// keeps producing is never cut by a total request deadline.
const STREAM_IDLE_TIMEOUT_S: u64 = 120;

/// Per-request deadlines for the built-in provider.
///
/// The defaults keep a silent endpoint from delaying a turn for ten minutes,
/// while a streaming answer that keeps producing is only bounded between
/// chunks, never in total.
#[derive(Clone, Copy)]
struct Timeouts {
    request: Duration,
    connect: Duration,
    first_byte: Duration,
    stream_idle: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            request: Duration::from_secs(REQUEST_TIMEOUT_S),
            connect: Duration::from_secs(CONNECT_TIMEOUT_S),
            first_byte: Duration::from_secs(FIRST_BYTE_TIMEOUT_S),
            stream_idle: Duration::from_secs(STREAM_IDLE_TIMEOUT_S),
        }
    }
}

fn duration_label(duration: Duration) -> String {
    let seconds = duration.as_secs();
    if duration == Duration::from_secs(seconds) {
        format!("{seconds}s")
    } else {
        format!("{}ms", duration.as_millis())
    }
}

/// How much of an error body is kept for the transcript.
const ERROR_BODY_BYTES: usize = 1_024;

/// How long one unterminated event may grow before the connection is called
/// broken. A stream that never sends a blank line is not a stream.
const MAX_EVENT_BYTES: usize = 1 << 20;

/// The id a deprecated `function_call` reply is given: the older shape carries
/// none, and the loop pairs a result with its call by occurrence rather than by
/// parsing the id, so one stable id is enough.
const LEGACY_CALL_ID: &str = "call_legacy_0";

/// The built-in encoder for OpenAI-compatible endpoints.
///
/// The key is captured once, when the provider is built, and never printed: this
/// type's `Debug` names the variable the key came from instead.
pub struct ChatCompletions {
    base_url: String,
    model: String,
    key_source: KeySource,
    api_key: String,
    extra_body: Map<String, Value>,
    headers: HeaderMap,
    secrets: servo_agent_sdk::EndpointSecrets,
    client: reqwest::Client,
    timeouts: Timeouts,
}

impl fmt::Debug for ChatCompletions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChatCompletions")
            .field("base_url", &servo_agent_sdk::redacted_url(&self.base_url))
            .field("model", &self.model)
            .field("key_source", &self.key_source)
            // Values can be credentials, so only the names are printed.
            .field("extra_body", &self.extra_body.keys().collect::<Vec<_>>())
            .field("headers", &self.headers.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

/// Turn the configured headers into wire headers once, at startup, so a name or a
/// value the HTTP layer rejects is a config error rather than a failed request.
///
/// Nothing here prints a value: a configured header can be a session token, and
/// the error text ends up in a terminal.
fn build_headers(configured: &BTreeMap<String, String>) -> Result<HeaderMap> {
    let mut headers = HeaderMap::with_capacity(configured.len());
    for (name, value) in configured {
        let header = HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| Error::Invalid(format!("{name} is not a valid header name")))?;
        let value = HeaderValue::from_str(value).map_err(|_| {
            Error::Invalid(format!(
                "the {name} header has a value that is not valid in a header"
            ))
        })?;
        headers.insert(header, value);
    }
    Ok(headers)
}

impl ChatCompletions {
    /// Build the encoder with the key already in hand.
    pub fn with_key(
        endpoint: &Endpoint,
        model: impl Into<String>,
        api_key: impl Into<String>,
    ) -> Result<Self> {
        let headers = build_headers(&endpoint.headers)?;
        let timeouts = Timeouts::default();
        let client = reqwest::Client::builder()
            .connect_timeout(timeouts.connect)
            .build()
            .map_err(|error| Error::Other(format!("could not build the http client: {error}")))?;
        let api_key = api_key.into();
        let secrets = servo_agent_sdk::EndpointSecrets::derive(
            Some(&endpoint.base_url),
            Some(&api_key),
            endpoint.headers.values().map(String::as_str),
            &endpoint.extra_body,
        );
        Ok(Self {
            base_url: endpoint.base_url.trim_end_matches('/').to_owned(),
            model: model.into(),
            key_source: endpoint.key.clone(),
            api_key,
            extra_body: endpoint.extra_body.clone(),
            headers,
            secrets,
            client,
            timeouts,
        })
    }

    fn url(&self) -> String {
        let split = self
            .base_url
            .find(['?', '#'])
            .unwrap_or(self.base_url.len());
        format!(
            "{}/chat/completions{}",
            self.base_url[..split].trim_end_matches('/'),
            &self.base_url[split..]
        )
    }
}

#[async_trait]
impl Provider for ChatCompletions {
    fn id(&self) -> &str {
        DEFAULT_API
    }

    fn encoder_version(&self) -> u32 {
        ENCODER_VERSION
    }

    fn encode(&self, req: &ModelRequest) -> Result<WireRequest> {
        encode_body(&self.model, &self.extra_body, req)
    }

    async fn send(
        &self,
        wire: WireRequest,
        cancel: CancellationToken,
    ) -> Result<BoxStream<'static, Result<ModelDelta>>> {
        let url = self.url();
        let stream = streams(&wire.body);
        let deadline = (!stream).then(|| tokio::time::Instant::now() + self.timeouts.request);
        let request = self
            .client
            .post(&url)
            .headers(self.headers.clone())
            .header("authorization", format!("Bearer {}", self.api_key))
            .header("content-type", "application/json")
            .header(
                "accept",
                if stream {
                    "text/event-stream"
                } else {
                    "application/json"
                },
            )
            .body(wire.body);
        let response = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(cancelled()),
            response = tokio::time::timeout(
                self.timeouts.first_byte,
                request.send(),
            ) => match response {
                Ok(response) => response.map_err(|error| transport(error, &self.secrets))?,
                Err(_) => {
                    return Err(Error::Timeout(format!(
                        "the endpoint sent no response headers within {}",
                        duration_label(self.timeouts.first_byte)
                    )));
                }
            },
        };
        let status = response.status();
        let retry_after_ms = retry_after_ms(response.headers());
        if !status.is_success() {
            let body = read_body(
                response,
                &cancel,
                &self.secrets,
                body_timeout(deadline, self.timeouts.request),
            )
            .await?;
            // A status alone does not say which URL earned it, and a 404 is
            // almost always the URL. Name it here, where it is known.
            let url = self.secrets.scrub(&servo_agent_sdk::redacted_url(&url));
            let raw = String::from_utf8_lossy(&body);
            let parsed = serde_json::from_str::<Envelope>(&raw)
                .ok()
                .and_then(|envelope| envelope.error);
            let detail = parsed
                .as_ref()
                .and_then(|error| error.message.as_deref())
                .map(|message| excerpt(redact_error_text(&self.secrets, message).as_bytes()))
                .unwrap_or_else(|| excerpt(redact_error_text(&self.secrets, &raw).as_bytes()));
            let detail = detail.trim();
            return Err(Error::Status {
                status: status.as_u16(),
                message: match detail {
                    "" => url,
                    detail => format!("{url}: {detail}"),
                },
                retry_after_ms,
                error_type: parsed.as_ref().and_then(|error| error.error_type.clone()),
                code: parsed.as_ref().and_then(|error| error.code.clone()),
                param: parsed.as_ref().and_then(|error| error.param.clone()),
            });
        }
        if !stream {
            let body = read_body(
                response,
                &cancel,
                &self.secrets,
                body_timeout(deadline, self.timeouts.request),
            )
            .await?;
            let deltas = decode_body(&body).map_err(|error| redact_error(error, &self.secrets))?;
            return Ok(Box::pin(futures::stream::iter(deltas.into_iter().map(Ok)))
                as BoxStream<'static, Result<ModelDelta>>);
        }
        Ok(Box::pin(futures::stream::unfold(
            Events::new(
                response,
                cancel,
                self.secrets.clone(),
                self.timeouts.stream_idle,
            ),
            |mut events| async move {
                let item = events.next().await;
                item.map(|item| (item, events))
            },
        )))
    }
}

/// Whether the encoded request asked for a stream.
///
/// The body is the request, so this reads it rather than repeating the rule: one
/// place decides, and `send` obeys what was decided.
fn streams(body: &[u8]) -> bool {
    serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|body| body.get("stream").and_then(Value::as_bool))
        .unwrap_or(true)
}

fn body_timeout(deadline: Option<tokio::time::Instant>, fallback: Duration) -> Duration {
    deadline
        .map(|deadline| deadline.saturating_duration_since(tokio::time::Instant::now()))
        .unwrap_or(fallback)
}

async fn read_body(
    response: reqwest::Response,
    cancel: &CancellationToken,
    secrets: &servo_agent_sdk::EndpointSecrets,
    limit: Duration,
) -> Result<Vec<u8>> {
    tokio::select! {
        biased;
        () = cancel.cancelled() => Err(cancelled()),
        body = tokio::time::timeout(limit, response.bytes()) => match body {
            Ok(Ok(body)) => Ok(body.to_vec()),
            Ok(Err(error)) => Err(Error::Stream(redact_error_text(
                secrets,
                &format!("reading the reply body: {error}"),
            ))),
            Err(_) => Err(Error::Timeout(format!(
                "reading the reply body took longer than {}",
                duration_label(limit)
            ))),
        },
    }
}

/// Which of the two call spellings a streamed reply is using.
///
/// The shapes are one call written two ways. A reply that mixed them would
/// otherwise be assembled twice, so the first shape that carries a call decides
/// and the other is read past.
#[derive(Clone, Copy)]
enum CallShape {
    Modern,
    Legacy,
}

/// One streamed reply, decoded a chunk at a time.
///
/// The final delta is held back until the stream ends: a streamed reply says
/// `finish_reason` in one chunk and the token counts in a later one, and a delta
/// that repeated itself would apply an unfinished ending. Holding it costs a
/// single chunk, because both arrive at the end.
struct Events {
    body: reqwest::Response,
    cancel: CancellationToken,
    secrets: servo_agent_sdk::EndpointSecrets,
    idle: Duration,
    buffer: Vec<u8>,
    ready: std::collections::VecDeque<Result<ModelDelta>>,
    ending: Ending,
    /// Set once a delta has been handed out. A failure after that is not
    /// retryable: the transcript already holds text a retry would repeat.
    started: bool,
    done: bool,
    /// Set once the one `Finish` has been produced, so nothing produces it twice.
    finished: bool,
    /// Set once an error has been handed out, so the end of the stream does not
    /// report a failure the reader has already been told about.
    failed: bool,
    /// The one choice this reply is made of, taken from the first chunk that
    /// names an index. A request for several answers streams them interleaved,
    /// and merging them into one reply would mix two answers together.
    choice: Option<u32>,
    /// The call shape this reply has committed to, once a chunk carries one.
    shape: Option<CallShape>,
    /// The name the deprecated shape has spelled so far. It may arrive in pieces,
    /// and a delta carrying the whole name so far is what the reply records; the
    /// alternative is a recorded name that is only the last piece of it.
    legacy_name: String,
    /// Set until the first bytes of the stream have been looked at for a
    /// byte-order mark. A mark left in front of the first field name is a field
    /// name, so the event it opens is dropped as unread.
    pristine: bool,
}

/// What a streamed reply has said so far about how it ended.
#[derive(Default)]
struct Ending {
    finish_reason: Option<String>,
    usage: Option<WireUsage>,
}

impl Events {
    fn new(
        response: reqwest::Response,
        cancel: CancellationToken,
        secrets: servo_agent_sdk::EndpointSecrets,
        idle: Duration,
    ) -> Self {
        Self {
            body: response,
            cancel,
            secrets,
            idle,
            buffer: Vec::new(),
            ready: std::collections::VecDeque::new(),
            ending: Ending::default(),
            started: false,
            done: false,
            finished: false,
            failed: false,
            choice: None,
            shape: None,
            legacy_name: String::new(),
            pristine: true,
        }
    }

    async fn next(&mut self) -> Option<Result<ModelDelta>> {
        loop {
            if let Some(item) = self.ready.pop_front() {
                if item.is_ok() {
                    self.started = true;
                }
                return Some(item);
            }
            if self.done {
                return None;
            }
            let outcome = tokio::select! {
                biased;
                () = self.cancel.cancelled() => None,
                chunk = tokio::time::timeout(
                    self.idle,
                    self.body.chunk(),
                ) => match chunk {
                    Ok(chunk) => Some(chunk),
                    Err(_) => {
                        self.done = true;
                        self.fail(Error::Timeout(format!(
                            "the reply stream was idle for {}",
                            duration_label(self.idle)
                        )));
                        continue;
                    }
                },
            };
            let Some(outcome) = outcome else {
                self.done = true;
                return Some(Err(self.failure(cancelled())));
            };
            match outcome {
                Ok(None) => {
                    // A server that closes without a blank line still sent an
                    // event; anything left is read before the stream is over.
                    self.done = true;
                    self.strip_bom();
                    let leftover = std::mem::take(&mut self.buffer);
                    if !leftover.is_empty() {
                        self.event(&leftover);
                    }
                    if !self.finished && !self.failed {
                        if self.ending.finish_reason.is_some() {
                            self.finish();
                        } else {
                            // Text without an ending is not a reply. Reporting a
                            // stop here would invent the one thing the stream
                            // never said.
                            self.fail(Error::Stream(
                                "the reply ended without a completion signal".to_owned(),
                            ));
                        }
                    }
                }
                Ok(Some(chunk)) => {
                    self.buffer.extend_from_slice(&chunk);
                    self.drain();
                }
                Err(error) => {
                    self.done = true;
                    self.fail(Error::Stream(format!("reading the reply stream: {error}")));
                }
            }
        }
    }

    /// Take every complete event out of the buffer.
    ///
    /// The size bound is on one event, not on what arrived in one read: a read
    /// that carries several small events is exactly what a healthy stream looks
    /// like, and refusing it would make the limit depend on how the transport
    /// happened to split the bytes.
    fn drain(&mut self) {
        self.strip_bom();
        while let Some(end) = event_end(&self.buffer) {
            let event = self.buffer.drain(..end).collect::<Vec<_>>();
            if event.len() > MAX_EVENT_BYTES {
                self.done = true;
                self.fail(Error::Stream(format!(
                    "one event is longer than {MAX_EVENT_BYTES} bytes"
                )));
                return;
            }
            self.event(&event);
            // Whatever followed the mark is the stream proper: there is only ever
            // one, in front of the first byte a server sent.
            self.pristine = false;
            if self.done {
                return;
            }
        }
        if self.buffer.len() > MAX_EVENT_BYTES {
            self.done = true;
            self.fail(Error::Stream(format!(
                "one event grew past {MAX_EVENT_BYTES} bytes without ending"
            )));
        }
    }

    /// Drop a leading byte-order mark, whose three bytes can arrive split across
    /// reads: a prefix of one is waited out rather than read as content.
    fn strip_bom(&mut self) {
        const BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];
        if !self.pristine {
            return;
        }
        let matched = self
            .buffer
            .iter()
            .zip(BOM)
            .take_while(|(arrived, wanted)| *arrived == wanted)
            .count();
        match matched {
            matched if matched == BOM.len() => {
                self.pristine = false;
                self.buffer.drain(..BOM.len());
            }
            // Part of a mark and nothing after it: the next read decides, since a
            // stream cannot end inside one and still be followed by an event.
            matched if matched == self.buffer.len() => {}
            _ => self.pristine = false,
        }
    }

    /// Decode one event's `data:` payload into deltas.
    fn event(&mut self, event: &[u8]) {
        let Some(data) = data_of(event) else {
            return;
        };
        if data.trim() == "[DONE]" {
            self.done = true;
            if self.ending.finish_reason.is_some() {
                self.finish();
            } else {
                self.fail(Error::Stream(
                    "the reply ended without a completion signal".to_owned(),
                ));
            }
            return;
        }
        let chunk: Chunk = match serde_json::from_str(&data) {
            Ok(chunk) => chunk,
            Err(error) => {
                self.done = true;
                self.fail(Error::Decode(format!(
                    "a streamed chunk is not json: {error}"
                )));
                return;
            }
        };
        if let Some(error) = chunk.error {
            self.done = true;
            self.fail(in_band_error(error));
            return;
        }
        for choice in chunk.choices {
            let ChunkChoice {
                index,
                delta,
                finish_reason,
            } = choice;
            let index = index.unwrap_or(0);
            if *self.choice.get_or_insert(index) != index {
                continue;
            }
            let ChunkDelta {
                reasoning_content,
                content,
                tool_calls,
                function_call,
            } = delta;
            // Thought comes before words, and only thinking-mode endpoints send
            // it at all: an endpoint that does not reason leaves the field absent.
            if let Some(thought) = reasoning_content.filter(|t| !t.is_empty()) {
                self.ready
                    .push_back(Ok(ModelDelta::Reasoning { text: thought }));
            }
            if let Some(text) = content.filter(|text| !text.is_empty()) {
                self.ready.push_back(Ok(ModelDelta::Text { text }));
            }
            let carries_modern = !tool_calls.is_empty();
            let carries_legacy = function_call.as_ref().is_some_and(carries_call);
            if carries_modern || carries_legacy {
                // The first shape that carries a call owns the reply: a chunk of
                // the other spelling later in the same stream is read past, so
                // one call is not drawn or run twice.
                let shape = *self.shape.get_or_insert(if carries_modern {
                    CallShape::Modern
                } else {
                    CallShape::Legacy
                });
                match shape {
                    CallShape::Modern => {
                        for (position, call) in tool_calls.into_iter().enumerate() {
                            let index = call
                                .index
                                .unwrap_or_else(|| u32::try_from(position).unwrap_or(u32::MAX));
                            self.ready.push_back(Ok(ModelDelta::ToolCall {
                                index,
                                id: call.id.map(CallId::new),
                                name: call.function.as_ref().and_then(|f| f.name.clone()),
                                arguments: call.function.and_then(|f| f.arguments),
                            }));
                        }
                    }
                    CallShape::Legacy => {
                        if let Some(call) = function_call.filter(carries_call) {
                            // The older shape has no id. Mint one when the name
                            // arrives, the way the modern shape sends its id once;
                            // the argument chunks after it carry no id.
                            let named = call.name.is_some();
                            if let Some(fragment) = call.name {
                                self.legacy_name.push_str(&fragment);
                            }
                            self.ready.push_back(Ok(ModelDelta::ToolCall {
                                index: 0,
                                id: named.then(|| CallId::new(LEGACY_CALL_ID)),
                                name: named.then(|| self.legacy_name.clone()),
                                arguments: call.arguments,
                            }));
                        }
                    }
                }
            }
            if finish_reason.is_some() {
                self.ending.finish_reason = finish_reason;
            }
        }
        // The chunk that carries usage carries no choices, so this is read after
        // them whether or not any arrived.
        if let Some(usage) = chunk.usage {
            self.ending.usage = Some(usage);
        }
    }

    /// Produce the one `Finish` a reply ends with.
    ///
    /// It is produced once, at the end, so a chunk carrying `finish_reason` and a
    /// later one carrying usage become a single delta with both.
    fn finish(&mut self) {
        if self.finished {
            return;
        }
        self.finished = true;
        let finish_reason = canonical_finish(self.ending.finish_reason.take());
        let usage = self.ending.usage.take().map(WireUsage::into_usage);
        self.ready.push_back(Ok(ModelDelta::Finish {
            finish_reason,
            usage: usage.unwrap_or_default(),
        }));
    }

    /// Hand the reader one failure, and remember that it has been told.
    fn fail(&mut self, error: Error) {
        self.failed = true;
        let error = self.failure(redact_error(error, &self.secrets));
        self.ready.push_back(Err(error));
    }

    /// Wrap a failure so a retry cannot repeat text already handed out.
    ///
    /// Text can be queued and not yet drawn when the stream breaks: a read that
    /// carried one whole event and part of a second, or an end of stream after a
    /// chunk that carried text. The retry wrapper decides by kind, so the queue
    /// counts as sent, or a retry would repeat what the screen already has.
    fn failure(&self, error: Error) -> Error {
        if self.started || self.ready.iter().any(std::result::Result::is_ok) {
            // The retry wrapper decides by kind, and a stream error is retryable
            // by kind because the first byte has not arrived. Here it has.
            Error::Other(format!("the reply broke off: {error}"))
        } else {
            error
        }
    }
}

/// Where the first complete event in `buffer` ends, if one has arrived.
///
/// An event ends at a blank line. A line ends with CRLF, LF or CR, so a blank
/// line is any two of those in a row: `\n\n`, `\r\r`, `\r\n\r\n`, and the mixed
/// pairs between them. The returned index is past the terminator.
fn event_end(buffer: &[u8]) -> Option<usize> {
    let mut index = 0;
    let mut endings = 0;
    while index < buffer.len() {
        match buffer[index] {
            b'\r' if buffer.get(index + 1) == Some(&b'\n') => index += 2,
            b'\r' | b'\n' => index += 1,
            _ => {
                endings = 0;
                index += 1;
                continue;
            }
        }
        endings += 1;
        if endings == 2 {
            return Some(index);
        }
    }
    None
}

/// The `data:` payload of one event, with multi-line payloads joined.
///
/// Every other field is ignored: `event:`, `id:` and `retry:` mean nothing to a
/// reply whose type is carried in its JSON.
fn data_of(event: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(event);
    let mut data = String::new();
    // A bare CR ends a line as surely as LF does, and `str::lines` only knows LF.
    // Splitting on both leaves an empty line where a CRLF was, which the skip
    // below already handles.
    for line in text.split(['\r', '\n']) {
        if line.is_empty() || line.starts_with(':') {
            continue;
        }
        let Some(value) = line.strip_prefix("data:") else {
            continue;
        };
        if !data.is_empty() {
            data.push('\n');
        }
        data.push_str(value.strip_prefix(' ').unwrap_or(value));
    }
    (!data.is_empty()).then_some(data)
}

fn cancelled() -> Error {
    Error::Other("request cancelled".to_owned())
}

/// The deprecated spelling of the ending that means the model made a call.
const FUNCTION_CALL_FINISH: &str = "function_call";

/// Translate the one deprecated ending into servo's vocabulary. Every other
/// reason is passed through as the endpoint wrote it, because the set is open.
fn canonical_finish(reason: Option<String>) -> FinishReason {
    match reason {
        None => FinishReason::new(FinishReason::STOP),
        Some(reason) if reason == FUNCTION_CALL_FINISH => {
            FinishReason::new(FinishReason::TOOL_CALLS)
        }
        Some(reason) => FinishReason::new(reason),
    }
}

/// Map a transport failure onto the kind the retry wrapper understands.
fn transport(error: reqwest::Error, secrets: &servo_agent_sdk::EndpointSecrets) -> Error {
    let text = redact_error_text(secrets, &error.to_string());
    if error.is_timeout() {
        Error::Timeout(text)
    } else if error.is_connect() {
        Error::Connect(text)
    } else if error.is_body() || error.is_decode() {
        Error::Stream(text)
    } else {
        Error::Other(text)
    }
}

/// How long the endpoint asked the caller to wait, in milliseconds, from
/// `retry-after-ms` (milliseconds), `Retry-After` seconds, or an HTTP-date.
fn retry_after_ms(headers: &HeaderMap) -> Option<u64> {
    retry_after_ms_at(headers, std::time::SystemTime::now())
}

fn retry_after_ms_at(headers: &HeaderMap, now: std::time::SystemTime) -> Option<u64> {
    if let Some(value) = headers
        .get(HeaderName::from_static("retry-after-ms"))
        .and_then(|value| value.to_str().ok())
    {
        if let Ok(milliseconds) = value.trim().parse::<u64>() {
            return Some(milliseconds);
        }
        if let Ok(milliseconds) = value.trim().parse::<f64>()
            && milliseconds.is_finite()
            && milliseconds >= 0.0
        {
            return Some(milliseconds.ceil().min(u64::MAX as f64) as u64);
        }
    }
    let value = headers.get(RETRY_AFTER)?.to_str().ok()?.trim();
    if let Ok(seconds) = value.parse::<u64>() {
        return Some(seconds.saturating_mul(1_000));
    }
    if let Ok(seconds) = value.parse::<f64>()
        && seconds.is_finite()
        && seconds >= 0.0
    {
        return Some((seconds * 1_000.0).ceil().min(u64::MAX as f64) as u64);
    }
    let date = httpdate::parse_http_date(value).ok()?;
    let wait = date.duration_since(now).unwrap_or_default();
    Some(wait.as_millis().try_into().unwrap_or(u64::MAX))
}

/// Remove the endpoint's credentials and shared credential patterns from text
/// an endpoint sent back, before it reaches the transcript or a terminal.
fn redact_error_text(secrets: &servo_agent_sdk::EndpointSecrets, text: &str) -> String {
    let sanitized = Redactions::from_values(secrets.values().to_vec()).sanitize(text);
    secrets.scrub(&sanitized)
}

/// Redact every error string while keeping the variant, status, and pacing.
fn redact_error(error: Error, secrets: &servo_agent_sdk::EndpointSecrets) -> Error {
    let clean = |text: &str| redact_error_text(secrets, text);
    match error {
        Error::Connect(text) => Error::Connect(clean(&text)),
        Error::Timeout(text) => Error::Timeout(clean(&text)),
        Error::Status {
            status,
            message,
            retry_after_ms,
            error_type,
            code,
            param,
        } => Error::Status {
            status,
            message: clean(&message),
            retry_after_ms,
            error_type: error_type.map(|text| clean(&text)),
            code: code.map(|text| clean(&text)),
            param: param.map(|text| clean(&text)),
        },
        Error::Stream(text) => Error::Stream(clean(&text)),
        Error::Decode(text) => Error::Decode(clean(&text)),
        Error::Process(text) => Error::Process(clean(&text)),
        Error::Invalid(text) => Error::Invalid(clean(&text)),
        Error::Reentrant(text) => Error::Reentrant(clean(&text)),
        Error::Locked(text) => Error::Locked(clean(&text)),
        Error::Secret { problem, hint } => Error::Secret {
            problem: clean(&problem),
            hint: clean(&hint),
        },
        Error::Other(text) => Error::Other(clean(&text)),
        _ => error,
    }
}

fn excerpt(body: &[u8]) -> String {
    let text = String::from_utf8_lossy(body);
    if text.len() <= ERROR_BODY_BYTES {
        return text.into_owned();
    }
    let mut end = ERROR_BODY_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

fn decode_body(body: &[u8]) -> Result<Vec<ModelDelta>> {
    let envelope: Envelope = serde_json::from_slice(body).map_err(|error| {
        Error::Decode(format!("the reply is not chat_completions json: {error}"))
    })?;
    if let Some(error) = envelope.error {
        return Err(in_band_error(error));
    }
    let Some(choice) = envelope.choices.into_iter().next() else {
        return Err(Error::Decode("the reply carried no choices".to_owned()));
    };
    let mut deltas = Vec::new();
    if let Some(thought) = choice
        .message
        .reasoning_content
        .filter(|text| !text.is_empty())
    {
        deltas.push(ModelDelta::Reasoning { text: thought });
    }
    if let Some(text) = choice.message.content.filter(|text| !text.is_empty()) {
        deltas.push(ModelDelta::Text { text });
    }
    let has_modern_calls = !choice.message.tool_calls.is_empty();
    for (index, call) in choice.message.tool_calls.into_iter().enumerate() {
        deltas.push(ModelDelta::ToolCall {
            index: u32::try_from(index).unwrap_or(u32::MAX),
            id: call.id.map(CallId::new),
            name: Some(call.function.name),
            arguments: Some(call.function.arguments),
        });
    }
    // The older single-call shape is the same call under another spelling. The
    // modern one wins when a reply somehow carries both, so one message cannot
    // become two calls.
    if !has_modern_calls && let Some(call) = choice.message.function_call {
        deltas.push(ModelDelta::ToolCall {
            index: 0,
            id: Some(CallId::new(LEGACY_CALL_ID)),
            name: Some(call.name),
            arguments: Some(call.arguments.unwrap_or_default()),
        });
    }
    deltas.push(ModelDelta::Finish {
        finish_reason: canonical_finish(choice.finish_reason),
        usage: envelope
            .usage
            .map(WireUsage::into_usage)
            .unwrap_or_default(),
    });
    Ok(deltas)
}

#[derive(Deserialize)]
struct Envelope {
    #[serde(default)]
    choices: Vec<Choice>,
    #[serde(default)]
    usage: Option<WireUsage>,
    #[serde(default)]
    error: Option<WireError>,
}

#[derive(Deserialize)]
struct Choice {
    message: WireMessage,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Default, Deserialize)]
struct WireMessage {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    reasoning_content: Option<String>,
    #[serde(default)]
    tool_calls: Vec<WireCall>,
    /// The deprecated single-call spelling. Read when `tool_calls` is empty.
    #[serde(default)]
    function_call: Option<WireFunctionCall>,
}

#[derive(Deserialize)]
struct WireCall {
    #[serde(default)]
    id: Option<String>,
    function: WireFunction,
}

#[derive(Deserialize)]
struct WireFunction {
    name: String,
    #[serde(default)]
    arguments: String,
}

/// The deprecated `function_call` object: one call, no id, and an argument
/// string that some implementations omit when the function takes none.
#[derive(Deserialize)]
struct WireFunctionCall {
    name: String,
    #[serde(default)]
    arguments: Option<String>,
}

#[derive(Deserialize)]
struct Chunk {
    #[serde(default)]
    choices: Vec<ChunkChoice>,
    #[serde(default)]
    usage: Option<WireUsage>,
    #[serde(default)]
    error: Option<WireError>,
}

#[derive(Deserialize)]
struct ChunkChoice {
    /// Which of the answers asked for this chunk belongs to. A request for one
    /// answer still streams it, so an absent index means the first.
    #[serde(default)]
    index: Option<u32>,
    #[serde(default)]
    delta: ChunkDelta,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Default, Deserialize)]
struct ChunkDelta {
    /// What the model thought before it wrote anything. Only thinking-mode
    /// endpoints send it, and it has to be sent back or the next request fails.
    #[serde(default)]
    reasoning_content: Option<String>,
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    tool_calls: Vec<ChunkCall>,
    /// The deprecated single-call spelling, streamed a fragment at a time.
    #[serde(default)]
    function_call: Option<ChunkFunction>,
}

/// A tool call the model is still writing.
///
/// The id and name arrive once, in the first chunk of the call; the arguments
/// arrive spread over the chunks after it. `index` is what says which call a
/// chunk continues, and it is absent on a chunk that has nowhere else to go.
#[derive(Deserialize)]
struct ChunkCall {
    #[serde(default)]
    index: Option<u32>,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    function: Option<ChunkFunction>,
}

#[derive(Deserialize)]
struct ChunkFunction {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    arguments: Option<String>,
}

/// Whether a deprecated `function_call` chunk carries any part of a call. A
/// gateway that sends `{}` in every chunk is not asking for one.
fn carries_call(call: &ChunkFunction) -> bool {
    call.name.as_deref().is_some_and(|name| !name.is_empty())
        || call
            .arguments
            .as_deref()
            .is_some_and(|arguments| !arguments.is_empty())
}

#[derive(Deserialize)]
struct WireError {
    #[serde(default)]
    message: Option<String>,
    #[serde(default, rename = "type")]
    error_type: Option<String>,
    #[serde(default, deserialize_with = "string_or_number")]
    code: Option<String>,
    #[serde(default)]
    param: Option<String>,
}

fn string_or_number<'de, D>(deserializer: D) -> std::result::Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<Value>::deserialize(deserializer)?;
    Ok(value.and_then(|value| match value {
        Value::String(text) => Some(text),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }))
}

/// Give an endpoint's in-band error the same typed status classification as an
/// HTTP error, retaining its envelope fields for the caller.
fn in_band_error(error: WireError) -> Error {
    let code = error.code.as_deref();
    let status = match (error.error_type.as_deref(), code) {
        (_, Some("context_length_exceeded")) => 400,
        (Some("context_length_exceeded"), _) => 400,
        (_, Some("insufficient_quota" | "rate_limit_exceeded")) => 429,
        (Some("insufficient_quota" | "rate_limit_error"), _) => 429,
        (_, Some("server_error")) => 500,
        (_, Some("overloaded_error")) => 503,
        (Some("server_error"), _) => 500,
        (Some("overloaded_error"), _) => 503,
        (Some("invalid_request_error"), _) => 400,
        (Some("authentication_error"), _) => 401,
        (Some("permission_error"), _) => 403,
        (Some("not_found_error"), _) => 404,
        _ => {
            return Error::Decode(format!(
                "the endpoint reported an error: {}",
                error.message.as_deref().unwrap_or("no detail")
            ));
        }
    };
    Error::Status {
        status,
        message: format!(
            "the endpoint reported an error: {}",
            error.message.as_deref().unwrap_or("no detail")
        ),
        retry_after_ms: None,
        error_type: error.error_type,
        code: error.code,
        param: error.param,
    }
}

/// The usage object, with the three spellings gateways give a prompt cache.
///
/// OpenAI and OpenRouter nest reads and writes under `prompt_tokens_details`,
/// DeepSeek states reads as `prompt_cache_hit_tokens`, and Anthropic through
/// LiteLLM states writes as `cache_creation_input_tokens`. The nested form wins
/// where an endpoint sends both. In every one of them `prompt_tokens` is the
/// whole prompt, so the counts are carried as they came and never added to it.
#[derive(Deserialize)]
struct WireUsage {
    #[serde(default)]
    prompt_tokens: u64,
    #[serde(default)]
    completion_tokens: u64,
    #[serde(default)]
    prompt_tokens_details: Option<PromptDetails>,
    #[serde(default)]
    prompt_cache_hit_tokens: Option<u64>,
    #[serde(default)]
    cache_creation_input_tokens: Option<u64>,
}

#[derive(Deserialize)]
struct PromptDetails {
    #[serde(default)]
    cached_tokens: Option<u64>,
    #[serde(default)]
    cache_write_tokens: Option<u64>,
}

impl WireUsage {
    fn into_usage(self) -> Usage {
        let details = self.prompt_tokens_details;
        Usage {
            input_tokens: self.prompt_tokens,
            output_tokens: self.completion_tokens,
            cached_tokens: details
                .as_ref()
                .and_then(|details| details.cached_tokens)
                .or(self.prompt_cache_hit_tokens),
            cache_write_tokens: details
                .and_then(|details| details.cache_write_tokens)
                .or(self.cache_creation_input_tokens),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;
    use std::time::Duration;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD as BASE64;
    use serde_json::json;

    use super::*;
    use crate::config::Endpoint;
    use servo_agent_sdk::{BlobRef, ContentPart, Message, ToolCall, ToolDefinition};

    fn endpoint(extra_body: Map<String, Value>) -> Endpoint {
        Endpoint {
            api: DEFAULT_API.to_owned(),
            base_url: "http://127.0.0.1:1/v1".to_owned(),
            key: KeySource::Env("SERVO_TEST_KEY".to_owned()),
            extra_body,
            headers: BTreeMap::new(),
        }
    }

    fn subject(extra_body: Map<String, Value>) -> ChatCompletions {
        ChatCompletions::with_key(&endpoint(extra_body), "test-model", "sk-test")
            .expect("the client builds")
    }

    fn request() -> ModelRequest {
        ModelRequest {
            system_prompt: "You are servo.".to_owned(),
            messages: vec![Message::User {
                content: vec![ContentPart::Text {
                    text: "make notes.txt".to_owned(),
                }],
            }],
            tools: ToolDefinition::bash(),
            params: Map::new(),
            reasoning_effort: None,
            cache_markers: false,
            media: servo_agent_sdk::Media::default(),
        }
    }

    /// The reply stream is not `Debug`, so the usual `expect_err` does not apply.
    fn expect_error<T>(result: Result<T>) -> Error {
        match result {
            Ok(_) => panic!("expected an error"),
            Err(error) => error,
        }
    }

    fn body(request: &ModelRequest) -> Value {
        let wire = subject(Map::new()).encode(request).expect("encodes");
        serde_json::from_slice(&wire.body).expect("the body is json")
    }

    #[test]
    fn the_same_request_always_encodes_to_the_same_bytes() {
        let provider = subject(Map::new());
        let request = request();
        let first = provider.encode(&request).expect("encodes");
        let second = provider.encode(&request).expect("encodes");
        assert_eq!(first.body, second.body);
        // Byte-for-byte stable across instances, too: nothing here is random or
        // clock-derived.
        let third = subject(Map::new()).encode(&request).expect("encodes");
        assert_eq!(first.body, third.body);
    }

    #[test]
    fn canonical_reasoning_effort_sets_the_field_and_overrides_configured_values() {
        let mut extra_body = Map::new();
        extra_body.insert("reasoning_effort".to_owned(), json!("low"));
        let mut req = request();
        req.params
            .insert("reasoning_effort".to_owned(), json!("medium"));
        req.reasoning_effort = Some(servo_agent_sdk::ReasoningEffort::parse("high").unwrap());
        let wire = subject(extra_body).encode(&req).expect("encodes");
        let body: Value = serde_json::from_slice(&wire.body).expect("the body is json");
        assert_eq!(body["reasoning_effort"], "high");
    }

    #[test]
    fn an_absent_reasoning_effort_leaves_no_configured_field_behind() {
        let mut extra_body = Map::new();
        extra_body.insert("reasoning_effort".to_owned(), json!("low"));
        let body = body_with(&request(), extra_body);
        assert!(body.get("reasoning_effort").is_none(), "{body}");

        let mut req = request();
        req.params
            .insert("reasoning_effort".to_owned(), json!("medium"));
        let body = body_with(&req, Map::new());
        assert!(body.get("reasoning_effort").is_none(), "{body}");
    }

    #[test]
    fn the_wire_body_has_the_dialect_shape() {
        let body = body(&request());
        assert_eq!(body["model"], "test-model");
        assert_eq!(body["stream"], true);
        // Streamed usage arrives in a final chunk, and only when it is asked for.
        assert_eq!(body["stream_options"]["include_usage"], true);
        assert_eq!(body["messages"][0]["role"], "system");
        assert_eq!(body["messages"][0]["content"], "You are servo.");
        assert_eq!(body["messages"][1]["role"], "user");
        assert_eq!(body["messages"][1]["content"], "make notes.txt");
        assert_eq!(body["tools"][0]["type"], "function");
        assert_eq!(body["tools"][0]["function"]["name"], "bash");
        assert!(body["tools"][0]["function"]["parameters"]["properties"]["command"].is_object());
    }

    #[test]
    fn an_assistant_turn_with_tool_calls_encodes_as_the_dialect_expects() {
        let mut request = request();
        request.messages.push(Message::Assistant {
            content: String::new(),
            reasoning: None,
            tool_calls: vec![ToolCall {
                call_id: CallId::new("call_7"),
                name: "bash".to_owned(),
                arguments_raw: r#"{"command":"touch notes.txt","description":"Create notes"}"#
                    .to_owned(),
            }],
        });
        request.messages.push(Message::Tool {
            tool_call_id: CallId::new("call_7"),
            content: "exit=0 0.0s\n".to_owned(),
        });
        let body = body(&request);
        let assistant = &body["messages"][2];
        assert_eq!(assistant["role"], "assistant");
        assert_eq!(assistant["content"], Value::Null);
        assert_eq!(assistant["tool_calls"][0]["id"], "call_7");
        assert_eq!(assistant["tool_calls"][0]["function"]["name"], "bash");
        assert_eq!(
            assistant["tool_calls"][0]["function"]["arguments"],
            r#"{"command":"touch notes.txt","description":"Create notes"}"#
        );
        let tool = &body["messages"][3];
        assert_eq!(tool["role"], "tool");
        assert_eq!(tool["tool_call_id"], "call_7");
        assert_eq!(tool["content"], "exit=0 0.0s\n");
    }

    #[test]
    fn params_beat_extra_body_and_the_fixed_keys_beat_both() {
        let mut extra_body = Map::new();
        extra_body.insert("temperature".to_owned(), json!(0.0));
        extra_body.insert("model".to_owned(), json!("from-config"));
        extra_body.insert("stream".to_owned(), json!(false));
        let mut request = request();
        request.params.insert("temperature".to_owned(), json!(0.7));
        let body = body_with(&request, extra_body);
        assert_eq!(body["temperature"], 0.7);
        assert_eq!(body["model"], "test-model");
        // Streaming is the dialect's own business, so neither a config nor a
        // hook gets to turn it off by accident.
        assert_eq!(body["stream"], true);
    }

    #[test]
    fn no_stream_asks_for_the_whole_reply_and_drops_the_stream_options() {
        let mut request = request();
        request.params.insert("stream".to_owned(), json!(false));
        let body = body(&request);
        assert_eq!(body["stream"], false);
        assert!(body.get("stream_options").is_none());
    }

    fn body_with(request: &ModelRequest, extra_body: Map<String, Value>) -> Value {
        let wire = subject(extra_body).encode(request).expect("encodes");
        serde_json::from_slice(&wire.body).expect("the body is json")
    }

    #[test]
    fn a_request_without_tools_omits_the_key_entirely() {
        let mut request = request();
        request.tools.clear();
        assert!(body(&request).get("tools").is_none());
    }

    const PNG_BYTES: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";
    const PDF_BYTES: &[u8] = b"%PDF-1.7\n%%EOF\n";

    fn attached_request(parts: Vec<ContentPart>, held: &[(&str, &[u8])]) -> ModelRequest {
        let mut request = request();
        request.messages = vec![Message::User { content: parts }];
        for (blob, bytes) in held {
            request.media.insert(BlobRef::new(*blob), bytes.to_vec());
        }
        request
    }

    fn image(blob: &str) -> ContentPart {
        ContentPart::Image {
            media_type: "image/png".to_owned(),
            blob: BlobRef::new(blob),
            name: Some("shot.png".to_owned()),
        }
    }

    fn text(text: &str) -> ContentPart {
        ContentPart::Text {
            text: text.to_owned(),
        }
    }

    #[test]
    fn an_image_goes_over_as_a_data_url_ahead_of_the_text_it_was_sent_with() {
        let request = attached_request(
            vec![image("sha256:img"), text("what is this?")],
            &[("sha256:img", PNG_BYTES)],
        );
        let body = body(&request);
        assert_eq!(
            body["messages"][1]["content"],
            json!([
                {
                    "type": "image_url",
                    "image_url": { "url": format!("data:image/png;base64,{}", BASE64.encode(PNG_BYTES)) }
                },
                { "type": "text", "text": "what is this?" }
            ])
        );
    }

    #[test]
    fn a_pdf_goes_over_as_a_file_part_with_its_name() {
        let request = attached_request(
            vec![
                ContentPart::Document {
                    media_type: "application/pdf".to_owned(),
                    blob: BlobRef::new("sha256:pdf"),
                    name: "spec.pdf".to_owned(),
                },
                text("summarize"),
            ],
            &[("sha256:pdf", PDF_BYTES)],
        );
        let body = body(&request);
        assert_eq!(
            body["messages"][1]["content"][0],
            json!({
                "type": "file",
                "file": {
                    "filename": "spec.pdf",
                    "file_data": format!("data:application/pdf;base64,{}", BASE64.encode(PDF_BYTES))
                }
            })
        );
        assert_eq!(body["messages"][1]["content"][1]["text"], "summarize");
    }

    /// The request holds references; an encoder given none of the bytes refuses
    /// instead of sending a hash where the endpoint expects a picture.
    #[test]
    fn an_attachment_whose_bytes_were_not_supplied_is_refused_by_name() {
        let request = attached_request(vec![image("sha256:missing"), text("hi")], &[]);
        let error = subject(Map::new())
            .encode(&request)
            .expect_err("no bytes to send");
        assert!(
            matches!(&error, Error::Invalid(message) if message.contains("sha256:missing")),
            "{error:?}"
        );
    }

    #[test]
    fn a_document_that_is_not_a_pdf_is_refused_naming_its_type() {
        let request = attached_request(
            vec![ContentPart::Document {
                media_type: "text/plain".to_owned(),
                blob: BlobRef::new("sha256:doc"),
                name: "notes.txt".to_owned(),
            }],
            &[("sha256:doc", b"words")],
        );
        let error = subject(Map::new())
            .encode(&request)
            .expect_err("only pdf is sent");
        assert!(
            matches!(&error, Error::Invalid(message) if message.contains("text/plain") && message.contains("application/pdf")),
            "{error:?}"
        );
    }

    #[test]
    fn an_attachment_with_no_text_is_still_a_part_list_not_a_bare_string() {
        let request = attached_request(vec![image("sha256:img")], &[("sha256:img", PNG_BYTES)]);
        let body = body(&request);
        assert!(body["messages"][1]["content"].is_array());
    }

    /// Two encodings of one request are byte-identical, which is what lets a
    /// stored hash be checked later by encoding it again.
    #[test]
    fn a_request_with_attachments_encodes_to_the_same_bytes_every_time() {
        let request = attached_request(
            vec![image("sha256:img"), text("again")],
            &[("sha256:img", PNG_BYTES)],
        );
        let first = subject(Map::new()).encode(&request).expect("encodes");
        let second = subject(Map::new()).encode(&request).expect("encodes");
        assert_eq!(first.body, second.body);
    }

    #[test]
    fn media_not_cited_by_a_message_adds_nothing_to_the_body() {
        let plain = request();
        let mut held = request();
        held.media
            .insert(BlobRef::new("sha256:unused"), vec![1, 2, 3]);
        assert_eq!(
            subject(Map::new()).encode(&plain).expect("encodes").body,
            subject(Map::new()).encode(&held).expect("encodes").body
        );
    }

    #[test]
    fn the_reply_decodes_into_text_tool_calls_usage_and_a_finish() {
        let reply = br#"{"choices":[{"message":{"role":"assistant","content":"working",
            "tool_calls":[{"id":"call_1","type":"function",
            "function":{"name":"bash","arguments":"{\"command\":\"ls\"}"}}]},
            "finish_reason":"tool_calls"}],
            "usage":{"prompt_tokens":11,"completion_tokens":7,"prompt_tokens_details":{"cached_tokens":3}}}"#;
        let deltas = decode_body(reply).expect("decodes");
        assert_eq!(
            deltas[0],
            ModelDelta::Text {
                text: "working".into()
            }
        );
        assert_eq!(
            deltas[1],
            ModelDelta::ToolCall {
                index: 0,
                id: Some(CallId::new("call_1")),
                name: Some("bash".into()),
                arguments: Some(r#"{"command":"ls"}"#.into()),
            }
        );
        assert_eq!(
            deltas[2],
            ModelDelta::Finish {
                finish_reason: FinishReason::new(FinishReason::TOOL_CALLS),
                usage: Usage {
                    input_tokens: 11,
                    output_tokens: 7,
                    cached_tokens: Some(3),
                    cache_write_tokens: None,
                },
            }
        );
        assert_eq!(deltas.len(), 3);
    }

    /// An endpoint older than `tool_calls` sends one `function_call` and says so
    /// in the ending. It is the same call, so the loop must execute it rather
    /// than end the turn with an unexecuted one.
    #[test]
    fn the_deprecated_function_call_decodes_as_one_call() {
        let reply = br#"{"choices":[{"message":{"role":"assistant","content":"working",
            "function_call":{"name":"bash","arguments":"{\"command\":\"ls\"}"}},
            "finish_reason":"function_call"}],
            "usage":{"prompt_tokens":5,"completion_tokens":2}}"#;
        let deltas = decode_body(reply).expect("decodes");
        assert_eq!(
            deltas,
            vec![
                ModelDelta::Text {
                    text: "working".into()
                },
                ModelDelta::ToolCall {
                    index: 0,
                    id: Some(CallId::new(LEGACY_CALL_ID)),
                    name: Some("bash".into()),
                    arguments: Some(r#"{"command":"ls"}"#.into()),
                },
                ModelDelta::Finish {
                    finish_reason: FinishReason::new(FinishReason::TOOL_CALLS),
                    usage: Usage {
                        input_tokens: 5,
                        output_tokens: 2,
                        cached_tokens: None,
                        cache_write_tokens: None,
                    },
                },
            ]
        );
    }

    fn usage_of(usage: &str) -> Usage {
        serde_json::from_str::<WireUsage>(usage)
            .expect("the usage object parses")
            .into_usage()
    }

    #[test]
    fn a_gateway_that_nests_reads_and_writes_reports_both() {
        // OpenRouter and OpenAI: reads and writes under `prompt_tokens_details`.
        let usage = usage_of(
            r#"{"prompt_tokens":10339,"completion_tokens":7,
                "prompt_tokens_details":{"cached_tokens":10318,"cache_write_tokens":21}}"#,
        );
        assert_eq!(
            usage,
            Usage {
                input_tokens: 10_339,
                output_tokens: 7,
                cached_tokens: Some(10_318),
                cache_write_tokens: Some(21),
            }
        );
    }

    #[test]
    fn deepseeks_top_level_hit_count_is_the_cache_read() {
        let usage = usage_of(
            r#"{"prompt_tokens":900,"completion_tokens":4,
                "prompt_cache_hit_tokens":768,"prompt_cache_miss_tokens":132}"#,
        );
        assert_eq!(usage.cached_tokens, Some(768));
        assert_eq!(usage.cache_write_tokens, None);
        assert_eq!(
            usage.input_tokens, 900,
            "the hit count is part of the prompt"
        );
    }

    #[test]
    fn litellms_anthropic_write_count_is_the_cache_write() {
        let usage = usage_of(
            r#"{"prompt_tokens":2000,"completion_tokens":9,
                "prompt_tokens_details":{"cached_tokens":1500},
                "cache_creation_input_tokens":300}"#,
        );
        assert_eq!(usage.cached_tokens, Some(1_500));
        assert_eq!(usage.cache_write_tokens, Some(300));
    }

    #[test]
    fn the_nested_counts_win_where_an_endpoint_sends_both_spellings() {
        let usage = usage_of(
            r#"{"prompt_tokens":100,"completion_tokens":1,
                "prompt_tokens_details":{"cached_tokens":40,"cache_write_tokens":5},
                "prompt_cache_hit_tokens":99,"cache_creation_input_tokens":98}"#,
        );
        assert_eq!(usage.cached_tokens, Some(40));
        assert_eq!(usage.cache_write_tokens, Some(5));
    }

    #[test]
    fn a_zero_is_a_report_and_an_absent_count_is_not() {
        // A miss is the signal a hit rate needs, so zero stays zero.
        let zero = usage_of(
            r#"{"prompt_tokens":10,"completion_tokens":1,
                "prompt_tokens_details":{"cached_tokens":0,"cache_write_tokens":0}}"#,
        );
        assert_eq!(zero.cached_tokens, Some(0));
        assert_eq!(zero.cache_write_tokens, Some(0));

        let silent = usage_of(r#"{"prompt_tokens":10,"completion_tokens":1}"#);
        assert_eq!(silent.cached_tokens, None);
        assert_eq!(silent.cache_write_tokens, None);

        let empty_details =
            usage_of(r#"{"prompt_tokens":10,"completion_tokens":1,"prompt_tokens_details":{}}"#);
        assert_eq!(empty_details.cached_tokens, None);
        assert_eq!(empty_details.cache_write_tokens, None);
    }

    #[test]
    fn a_whole_replys_finish_carries_the_cache_counts() {
        let usage = r#""usage":{"prompt_tokens":50,"completion_tokens":2,
            "prompt_tokens_details":{"cached_tokens":30,"cache_write_tokens":8}}"#;
        let whole = format!(
            r#"{{"choices":[{{"message":{{"content":"hi"}},"finish_reason":"stop"}}],{usage}}}"#
        );
        let deltas = decode_body(whole.as_bytes()).expect("decodes");
        let Some(ModelDelta::Finish { usage: whole, .. }) = deltas.last() else {
            panic!("a reply ends in a finish: {deltas:?}");
        };
        assert_eq!(whole.cached_tokens, Some(30));
        assert_eq!(whole.cache_write_tokens, Some(8));
    }

    /// The old shape can omit the arguments of a function that takes none. The
    /// call still decodes, and the loop's argument parse is what tells the model
    /// what was missing.
    #[test]
    fn a_function_call_without_arguments_still_decodes_the_call() {
        let reply = br#"{"choices":[{"message":{"function_call":{"name":"bash"}}}]}"#;
        let deltas = decode_body(reply).expect("decodes");
        assert_eq!(
            deltas[0],
            ModelDelta::ToolCall {
                index: 0,
                id: Some(CallId::new(LEGACY_CALL_ID)),
                name: Some("bash".into()),
                arguments: Some(String::new()),
            }
        );
    }

    /// A function call with no function to call is not a call.
    #[test]
    fn a_function_call_without_a_name_is_a_decode_error() {
        let reply = br#"{"choices":[{"message":{"function_call":{"arguments":"{}"}}}]}"#;
        assert!(matches!(decode_body(reply), Err(Error::Decode(_))));
    }

    /// An endpoint that carries both spellings is still one reply with one call.
    #[test]
    fn the_modern_tool_calls_shape_wins_when_a_reply_carries_both() {
        let reply = br#"{"choices":[{"message":{"content":"",
            "tool_calls":[{"id":"call_1","type":"function",
            "function":{"name":"bash","arguments":"{\"command\":\"new\"}"}}],
            "function_call":{"name":"bash","arguments":"{\"command\":\"old\"}"}},
            "finish_reason":"tool_calls"}]}"#;
        let deltas = decode_body(reply).expect("decodes");
        let calls: Vec<_> = deltas
            .iter()
            .filter(|delta| matches!(delta, ModelDelta::ToolCall { .. }))
            .collect();
        assert_eq!(calls.len(), 1, "{deltas:?}");
        assert!(matches!(
            calls[0],
            ModelDelta::ToolCall { id: Some(id), arguments: Some(arguments), .. }
                if id.as_str() == "call_1" && arguments.as_str() == r#"{"command":"new"}"#
        ));
    }

    /// The vocabulary is open for a reason: an ending servo does not know is
    /// recorded as the endpoint wrote it.
    #[test]
    fn an_unknown_ending_is_recorded_as_the_endpoint_wrote_it() {
        let reply = br#"{"choices":[{"message":{"content":""},"finish_reason":"content_filter"}]}"#;
        let deltas = decode_body(reply).expect("decodes");
        assert!(matches!(
            &deltas[0],
            ModelDelta::Finish { finish_reason, .. }
                if finish_reason.as_str() == "content_filter"
        ));
    }

    #[test]
    fn a_reply_without_usage_or_a_finish_reason_still_decodes() {
        let reply = br#"{"choices":[{"message":{"content":"done"}}]}"#;
        let deltas = decode_body(reply).expect("decodes");
        assert_eq!(
            deltas[1],
            ModelDelta::Finish {
                finish_reason: FinishReason::new(FinishReason::STOP),
                usage: Usage::default(),
            }
        );
    }

    /// Thinking-mode endpoints send the thought before the answer, and it goes
    /// over as its own delta so a surface can draw the wait rather than the reply.
    #[test]
    fn a_reasoning_content_becomes_a_delta_before_the_text() {
        let reply =
            br#"{"choices":[{"message":{"reasoning_content":"counting","content":"three"}}]}"#;
        let deltas = decode_body(reply).expect("decodes");
        assert_eq!(
            deltas[0],
            ModelDelta::Reasoning {
                text: "counting".into()
            }
        );
        assert_eq!(
            deltas[1],
            ModelDelta::Text {
                text: "three".into()
            }
        );
    }

    /// The streaming path reads the same field out of each chunk, ahead of that
    /// chunk's content.
    #[tokio::test]
    async fn a_streamed_thought_arrives_before_the_words() {
        let (base_url, server) = serve_once(sse(&[
            r#"{"choices":[{"delta":{"reasoning_content":"thinking"}}]}"#,
            r#"{"choices":[{"delta":{"content":"hi"}}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
        ]))
        .await;
        let provider = served(&base_url);
        let wire = provider.encode(&request()).expect("encodes");
        let mut stream = provider
            .send(wire, CancellationToken::new())
            .await
            .expect("sends");
        let mut deltas = Vec::new();
        while let Some(delta) = futures::StreamExt::next(&mut stream).await {
            deltas.push(delta.expect("a delta"));
        }
        server.await.expect("the server finishes");
        assert_eq!(
            deltas[0],
            ModelDelta::Reasoning {
                text: "thinking".into()
            }
        );
        assert_eq!(deltas[1], ModelDelta::Text { text: "hi".into() });
    }

    #[test]
    fn an_empty_content_is_not_a_delta() {
        let reply = br#"{"choices":[{"message":{"content":"","tool_calls":[]}}]}"#;
        let deltas = decode_body(reply).expect("decodes");
        assert_eq!(deltas.len(), 1);
    }

    #[test]
    fn a_malformed_reply_is_a_decode_error_not_a_stream_error() {
        // Decode is not retryable; letting a 200 with junk be retried would hide
        // a broken endpoint behind six identical failures.
        assert!(matches!(
            decode_body(b"not json"),
            Err(error) if matches!(error, Error::Decode(_)) && !error.is_retryable()
        ));
        assert!(matches!(
            decode_body(br#"{"choices":[]}"#),
            Err(Error::Decode(_))
        ));
        assert!(matches!(
            decode_body(br#"{"error":{"message":"overloaded"}}"#),
            Err(Error::Decode(message)) if message.contains("overloaded")
        ));
    }

    #[test]
    fn a_retry_after_in_seconds_is_carried_in_milliseconds() {
        let mut headers = HeaderMap::new();
        headers.insert(RETRY_AFTER, "2".parse().expect("a header value"));
        assert_eq!(retry_after_ms(&headers), Some(2_000));
        headers.insert(RETRY_AFTER, "2.5".parse().expect("a header value"));
        assert_eq!(retry_after_ms(&headers), Some(2_500));
        headers.insert(
            RETRY_AFTER,
            "Wed, 21 Oct 2015 07:28:00 GMT"
                .parse()
                .expect("a header value"),
        );
        let before = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_445_412_478);
        assert_eq!(retry_after_ms_at(&headers, before), Some(2_000));
        let after = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_445_412_500);
        assert_eq!(retry_after_ms_at(&headers, after), Some(0));
        headers.insert(
            HeaderName::from_static("retry-after-ms"),
            "1250".parse().expect("a header value"),
        );
        assert_eq!(retry_after_ms(&headers), Some(1_250));
        assert_eq!(retry_after_ms(&HeaderMap::new()), None);
    }

    /// One request to a real socket, with the request bytes captured.
    async fn serve_once(response: String) -> (String, tokio::task::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("binds");
        let address: SocketAddr = listener.local_addr().expect("has an address");
        let handle = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accepts");
            let mut request = Vec::new();
            let mut chunk = [0_u8; 4_096];
            loop {
                let read = socket.read(&mut chunk).await.expect("reads");
                if read == 0 {
                    break;
                }
                request.extend_from_slice(&chunk[..read]);
                let text = String::from_utf8_lossy(&request);
                if let Some(head) = text.find("\r\n\r\n") {
                    let length = text[..head]
                        .lines()
                        .find_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            name.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<usize>().ok())?
                        })
                        .unwrap_or(0);
                    if request.len() >= head + 4 + length {
                        break;
                    }
                }
            }
            socket.write_all(response.as_bytes()).await.expect("writes");
            socket.flush().await.expect("flushes");
            String::from_utf8_lossy(&request).into_owned()
        });
        (format!("http://{address}"), handle)
    }

    fn served(response: &str) -> ChatCompletions {
        ChatCompletions::with_key(
            &Endpoint {
                api: DEFAULT_API.to_owned(),
                base_url: response.to_owned(),
                key: KeySource::Env("SERVO_TEST_KEY".to_owned()),
                extra_body: Map::new(),
                headers: BTreeMap::new(),
            },
            "test-model",
            "sk-test",
        )
        .expect("the client builds")
    }

    fn post(body: &str) -> String {
        let content_type = "content-type: application/json\r\n";
        let length = format!("content-length: {}\r\n", body.len());
        format!("HTTP/1.1 200 OK\r\n{content_type}{length}connection: close\r\n\r\n{body}")
    }
    fn sse(chunks: &[&str]) -> String {
        let mut body = String::new();
        for chunk in chunks {
            body.push_str("data: ");
            body.push_str(chunk);
            body.push_str("\n\n");
        }
        body.push_str("data: [DONE]\n\n");
        format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    #[tokio::test]
    async fn a_request_reaches_the_endpoint_and_its_reply_becomes_deltas() {
        let (base_url, server) = serve_once(sse(&[
            r#"{"choices":[{"delta":{"content":"hi"}}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
            r#"{"choices":[],"usage":{"prompt_tokens":3,"completion_tokens":1}}"#,
        ]))
        .await;
        let provider = served(&base_url);
        let wire = provider.encode(&request()).expect("encodes");
        let sent = wire.body.clone();
        let mut stream = provider
            .send(wire, CancellationToken::new())
            .await
            .expect("sends");
        let mut deltas = Vec::new();
        while let Some(delta) = futures::StreamExt::next(&mut stream).await {
            deltas.push(delta.expect("a delta"));
        }
        assert_eq!(deltas.len(), 2);
        assert_eq!(deltas[0], ModelDelta::Text { text: "hi".into() });
        assert!(
            matches!(&deltas[1], ModelDelta::Finish { finish_reason, usage } if finish_reason.as_str() == "stop"
                && usage.input_tokens == 3 && usage.output_tokens == 1),
            "{:?}",
            deltas[1]
        );
        let captured = server.await.expect("the server finishes");
        assert!(
            captured.starts_with("POST /chat/completions HTTP/1.1"),
            "{captured}"
        );
        assert!(captured.contains("accept: text/event-stream"), "{captured}");
        assert!(
            captured.contains("authorization: Bearer sk-test"),
            "{captured}"
        );
        // The body arrived byte-for-byte as encoded.
        assert!(
            captured.ends_with(std::str::from_utf8(&sent).expect("utf-8 body")),
            "{captured}"
        );
    }

    /// A reply whose events end with bare CRs, as a server may send them.
    fn sse_cr(chunks: &[&str]) -> String {
        let mut body = String::new();
        for chunk in chunks {
            body.push_str("data: ");
            body.push_str(chunk);
            body.push_str("\r\r");
        }
        body.push_str("data: [DONE]\r\r");
        format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    #[test]
    fn a_blank_line_is_any_two_line_endings() {
        // A terminator split across reads is not an event: the second half has
        // not arrived, so there is nothing to hand on yet.
        assert_eq!(event_end(b"data: 1\r"), None);
        assert_eq!(event_end(b"data: 1\r\n"), None);
        assert_eq!(event_end(b"data: 1\n"), None);
        for terminator in ["\n\n", "\r\r", "\r\n\r\n", "\r\n\r", "\n\r\n"] {
            let buffer = format!("data: 1{terminator}data: 2\n\n");
            let end = event_end(buffer.as_bytes()).expect("one event");
            assert_eq!(
                end,
                "data: 1".len() + terminator.len(),
                "{terminator:?} ended the event at {end}"
            );
        }
    }

    #[test]
    fn a_payload_of_several_lines_joins_on_any_line_ending() {
        let data = data_of(b"event: chunk\rdata: {\rdata: 1}\r\r");
        assert_eq!(data.as_deref(), Some("{\n1}"));
    }

    #[tokio::test]
    async fn a_reply_whose_events_end_with_carriage_returns_still_streams() {
        let (base_url, server) = serve_once(sse_cr(&[
            r#"{"choices":[{"delta":{"content":"hi"}}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
        ]))
        .await;
        let provider = served(&base_url);
        let wire = provider.encode(&request()).expect("encodes");
        let mut stream = provider
            .send(wire, CancellationToken::new())
            .await
            .expect("sends");
        let mut deltas = Vec::new();
        while let Some(delta) = futures::StreamExt::next(&mut stream).await {
            deltas.push(delta.expect("a delta"));
        }
        server.await.expect("the server finishes");
        assert_eq!(deltas[0], ModelDelta::Text { text: "hi".into() });
        assert!(
            matches!(&deltas[1], ModelDelta::Finish { finish_reason, .. } if finish_reason.as_str() == "stop"),
            "{:?}",
            deltas[1]
        );
    }

    #[tokio::test]
    async fn a_configured_header_reaches_the_wire() {
        let (base_url, server) = serve_once(sse(&[
            r#"{"choices":[{"delta":{"content":"hi"}}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
        ]))
        .await;
        let mut endpoint = endpoint(Map::new());
        endpoint.base_url = base_url;
        endpoint.headers = BTreeMap::from([
            ("user-agent".to_owned(), "servo/0.0.0".to_owned()),
            ("x-opencode-session".to_owned(), "ses_123".to_owned()),
        ]);
        let provider =
            ChatCompletions::with_key(&endpoint, "test-model", "sk-test").expect("builds");
        let wire = provider.encode(&request()).expect("encodes");
        let mut stream = provider
            .send(wire, CancellationToken::new())
            .await
            .expect("sends");
        while let Some(delta) = futures::StreamExt::next(&mut stream).await {
            delta.expect("a delta");
        }
        let captured = server.await.expect("the server finishes");
        assert!(
            captured.contains("x-opencode-session: ses_123"),
            "{captured}"
        );
        assert!(captured.contains("user-agent: servo/0.0.0"), "{captured}");
        // The endpoint's own headers are still exactly one each.
        assert_eq!(captured.matches("authorization:").count(), 1, "{captured}");
    }

    #[test]
    fn a_header_the_http_layer_rejects_fails_at_startup() {
        let mut bad_name = endpoint(Map::new());
        bad_name.headers = BTreeMap::from([("no spaces".to_owned(), "v".to_owned())]);
        assert!(
            ChatCompletions::with_key(&bad_name, "test-model", "sk-test").is_err(),
            "a malformed name is a config error, not a failed request"
        );

        let mut bad_value = endpoint(Map::new());
        bad_value.headers = BTreeMap::from([("x-session".to_owned(), "a\nb".to_owned())]);
        assert!(
            ChatCompletions::with_key(&bad_value, "test-model", "sk-test").is_err(),
            "a value with a newline would split the request"
        );
    }

    #[tokio::test]
    async fn a_delta_arrives_before_the_reply_ends() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("binds");
        let address: SocketAddr = listener.local_addr().expect("has an address");
        let (release, released) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accepts");
            socket
                .write_all(
                    b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n",
                )
                .await
                .expect("writes");
            socket
                .write_all(b"data: {\"choices\":[{\"delta\":{\"content\":\"first\"}}]}\n\n")
                .await
                .expect("writes");
            socket.flush().await.expect("flushes");
            // The rest is only sent once the first delta has been handed out, so
            // a reader that waited for the whole body would hang here.
            released.await.expect("the rest is asked for");
            socket
                .write_all(b"data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n")
                .await
                .expect("writes");
            socket.flush().await.expect("flushes");
        });
        let provider = served(&format!("http://{address}"));
        let wire = provider.encode(&request()).expect("encodes");
        let mut stream = provider
            .send(wire, CancellationToken::new())
            .await
            .expect("sends");
        let first = tokio::time::timeout(
            Duration::from_secs(10),
            futures::StreamExt::next(&mut stream),
        )
        .await
        .expect("the first delta arrives while the reply is still open")
        .expect("a delta")
        .expect("a delta");
        assert_eq!(
            first,
            ModelDelta::Text {
                text: "first".into()
            }
        );
        release.send(()).expect("the server is waiting");
        server.await.expect("the server finishes");
    }

    #[tokio::test]
    async fn a_tool_call_arrives_in_pieces_and_the_usage_comes_last() {
        let (base_url, server) = serve_once(sse(&[
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"bash","arguments":""}}]}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{\"command\":"}}]}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"ls\"}"}}]}}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#,
            r#"{"choices":[],"usage":{"prompt_tokens":9,"completion_tokens":4}}"#,
        ]))
        .await;
        let provider = served(&base_url);
        let wire = provider.encode(&request()).expect("encodes");
        let deltas = collect(provider, wire).await;
        assert_eq!(deltas.len(), 4, "{deltas:?}");
        assert_eq!(
            deltas[0],
            ModelDelta::ToolCall {
                index: 0,
                id: Some("call_1".into()),
                name: Some("bash".into()),
                arguments: Some(String::new()),
            }
        );
        assert_eq!(
            deltas[1],
            ModelDelta::ToolCall {
                index: 0,
                id: None,
                name: None,
                arguments: Some("{\"command\":".into()),
            }
        );
        assert_eq!(
            deltas[2],
            ModelDelta::ToolCall {
                index: 0,
                id: None,
                name: None,
                arguments: Some("\"ls\"}".into()),
            }
        );
        // One ending, with the reason from one chunk and the counts from another.
        assert!(
            matches!(&deltas[3], ModelDelta::Finish { finish_reason, usage }
                if finish_reason.as_str() == "tool_calls"
                    && usage.input_tokens == 9
                    && usage.output_tokens == 4),
            "{:?}",
            deltas[3]
        );
        server.await.expect("the server finishes");
    }

    /// A gateway may send each parallel call whole with no index. Both arrive
    /// under position 0, so their distinct ids are what tells the calls apart.
    #[tokio::test]
    async fn parallel_calls_without_indices_keep_their_ids() {
        let (base_url, server) = serve_once(sse(&[
            r#"{"choices":[{"delta":{"tool_calls":[{"id":"call_a","function":{"name":"bash","arguments":"{\"command\":\"ls\"}"}}]}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"id":"call_b","function":{"name":"bash","arguments":"{\"command\":\"pwd\"}"}}]}}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#,
        ]))
        .await;
        let provider = served(&base_url);
        let wire = provider.encode(&request()).expect("encodes");
        let deltas = collect(provider, wire).await;
        let calls: Vec<_> = deltas
            .iter()
            .filter(|delta| matches!(delta, ModelDelta::ToolCall { .. }))
            .collect();
        assert_eq!(calls.len(), 2, "{deltas:?}");
        assert!(matches!(
            calls[0],
            ModelDelta::ToolCall { index: 0, id: Some(id), .. } if id.as_str() == "call_a"
        ));
        assert!(matches!(
            calls[1],
            ModelDelta::ToolCall { index: 0, id: Some(id), .. } if id.as_str() == "call_b"
        ));
        server.await.expect("the server finishes");
    }

    #[tokio::test]
    async fn a_streamed_function_call_arrives_in_pieces_and_ends_as_a_tool_call() {
        let (base_url, server) = serve_once(sse(&[
            r#"{"choices":[{"delta":{"function_call":{"name":"bash","arguments":""}}}]}"#,
            r#"{"choices":[{"delta":{"function_call":{"arguments":"{\"command\":"}}}]}"#,
            r#"{"choices":[{"delta":{"function_call":{"arguments":"\"ls\"}"}}}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"function_call"}]}"#,
            r#"{"choices":[],"usage":{"prompt_tokens":7,"completion_tokens":3}}"#,
        ]))
        .await;
        let provider = served(&base_url);
        let wire = provider.encode(&request()).expect("encodes");
        let deltas = collect(provider, wire).await;
        assert_eq!(deltas.len(), 4, "{deltas:?}");
        assert_eq!(
            deltas[0],
            ModelDelta::ToolCall {
                index: 0,
                id: Some(CallId::new(LEGACY_CALL_ID)),
                name: Some("bash".into()),
                arguments: Some(String::new()),
            }
        );
        assert_eq!(
            deltas[1],
            ModelDelta::ToolCall {
                index: 0,
                id: None,
                name: None,
                arguments: Some("{\"command\":".into()),
            }
        );
        assert_eq!(
            deltas[2],
            ModelDelta::ToolCall {
                index: 0,
                id: None,
                name: None,
                arguments: Some("\"ls\"}".into()),
            }
        );
        assert!(
            matches!(&deltas[3], ModelDelta::Finish { finish_reason, usage }
                if finish_reason.as_str() == "tool_calls"
                    && usage.input_tokens == 7
                    && usage.output_tokens == 3),
            "{:?}",
            deltas[3]
        );
        server.await.expect("the server finishes");
    }

    /// The older shape has no id and may spell the name a piece at a time, so a
    /// delta that carries the name carries all of it so far: a reply that only
    /// recorded the piece it was handed would end up calling `sh`.
    #[tokio::test]
    async fn a_streamed_function_call_name_arrives_in_pieces() {
        let (base_url, server) = serve_once(sse(&[
            r#"{"choices":[{"delta":{"function_call":{"name":"ba"}}}]}"#,
            r#"{"choices":[{"delta":{"function_call":{"name":"sh"}}}]}"#,
            r#"{"choices":[{"delta":{"function_call":{"arguments":"{\"command\":\"ls\"}"}}}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"function_call"}]}"#,
        ]))
        .await;
        let provider = served(&base_url);
        let wire = provider.encode(&request()).expect("encodes");
        let deltas = collect(provider, wire).await;
        assert_eq!(
            deltas[0],
            ModelDelta::ToolCall {
                index: 0,
                id: Some(CallId::new(LEGACY_CALL_ID)),
                name: Some("ba".into()),
                arguments: None,
            }
        );
        assert_eq!(
            deltas[1],
            ModelDelta::ToolCall {
                index: 0,
                id: Some(CallId::new(LEGACY_CALL_ID)),
                name: Some("bash".into()),
                arguments: None,
            }
        );
        server.await.expect("the server finishes");
    }

    #[tokio::test]
    async fn a_stream_that_carries_both_shapes_runs_one_call() {
        let (base_url, server) = serve_once(sse(&[
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"bash","arguments":"{\"command\":\"new\"}"}}]}}]}"#,
            r#"{"choices":[{"delta":{"function_call":{"name":"bash","arguments":"{\"command\":\"old\"}"}}}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#,
        ]))
        .await;
        let provider = served(&base_url);
        let wire = provider.encode(&request()).expect("encodes");
        let deltas = collect(provider, wire).await;
        let calls: Vec<_> = deltas
            .iter()
            .filter(|delta| matches!(delta, ModelDelta::ToolCall { .. }))
            .collect();
        assert_eq!(calls.len(), 1, "{deltas:?}");
        assert!(matches!(
            calls[0],
            ModelDelta::ToolCall { id: Some(id), arguments: Some(arguments), .. }
                if id.as_str() == "call_1" && arguments.as_str() == r#"{"command":"new"}"#
        ));
        server.await.expect("the server finishes");
    }

    #[tokio::test]
    async fn an_empty_function_call_chunk_is_not_a_call() {
        let (base_url, server) = serve_once(sse(&[
            r#"{"choices":[{"delta":{"function_call":{}}}]}"#,
            r#"{"choices":[{"delta":{"content":"hi"}}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
        ]))
        .await;
        let provider = served(&base_url);
        let wire = provider.encode(&request()).expect("encodes");
        let deltas = collect(provider, wire).await;
        assert_eq!(
            deltas,
            vec![
                ModelDelta::Text { text: "hi".into() },
                ModelDelta::Finish {
                    finish_reason: FinishReason::new(FinishReason::STOP),
                    usage: Usage::default(),
                },
            ]
        );
        server.await.expect("the server finishes");
    }

    #[tokio::test]
    async fn a_stream_that_breaks_after_the_first_delta_is_not_retryable() {
        let body = "data: {\"choices\":[{\"delta\":{\"content\":\"half\"}}]}\n\n";
        // The body promises more than the socket delivers, which is how a
        // connection dropped mid-reply looks to the reader.
        let (base_url, _server) = serve_once(format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len() + 64
        ))
        .await;
        let provider = served(&base_url);
        let wire = provider.encode(&request()).expect("encodes");
        let mut stream = provider
            .send(wire, CancellationToken::new())
            .await
            .expect("sends");
        let first = futures::StreamExt::next(&mut stream)
            .await
            .expect("a delta")
            .expect("a delta");
        assert_eq!(
            first,
            ModelDelta::Text {
                text: "half".into()
            }
        );
        let error = futures::StreamExt::next(&mut stream)
            .await
            .expect("an error")
            .expect_err("the reply did not end");
        assert!(
            !error.is_retryable(),
            "a retry would repeat the text already applied: {error}"
        );
        assert!(format!("{error}").contains("broke off"), "{error}");
    }

    #[tokio::test]
    async fn a_stream_that_closes_without_a_completion_signal_fails() {
        let body = "data: {\"choices\":[{\"delta\":{\"content\":\"half\"}}]}\n\n";
        let (base_url, _server) = serve_once(format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        ))
        .await;
        let provider = served(&base_url);
        let wire = provider.encode(&request()).expect("encodes");
        let mut stream = provider
            .send(wire, CancellationToken::new())
            .await
            .expect("sends");
        let first = futures::StreamExt::next(&mut stream)
            .await
            .expect("a delta")
            .expect("a delta");
        assert_eq!(
            first,
            ModelDelta::Text {
                text: "half".into()
            }
        );
        let error = futures::StreamExt::next(&mut stream)
            .await
            .expect("an error")
            .expect_err("the reply never said it ended");
        assert!(!error.is_retryable(), "{error}");
        assert!(
            format!("{error}").contains("without a completion signal"),
            "text without an ending is not a reply: {error}"
        );
        assert!(
            futures::StreamExt::next(&mut stream).await.is_none(),
            "a failed reply is over"
        );
    }

    #[tokio::test]
    async fn a_done_without_a_blank_line_after_it_ends_the_reply_once() {
        let body = "data: {\"choices\":[{\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]";
        let (base_url, _server) = serve_once(format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        ))
        .await;
        let provider = served(&base_url);
        let wire = provider.encode(&request()).expect("encodes");
        let deltas = collect(provider, wire).await;
        assert_eq!(deltas.len(), 2, "{deltas:?}");
        assert_eq!(deltas[0], ModelDelta::Text { text: "hi".into() });
        assert!(
            matches!(&deltas[1], ModelDelta::Finish { finish_reason, .. }
                if finish_reason.as_str() == "stop"),
            "{:?}",
            deltas[1]
        );
    }

    #[tokio::test]
    async fn a_done_without_a_finish_reason_fails_instead_of_inventing_stop() {
        let body = "data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\ndata: [DONE]";
        let (base_url, _server) = serve_once(format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        ))
        .await;
        let provider = served(&base_url);
        let wire = provider.encode(&request()).expect("encodes");
        let mut stream = provider
            .send(wire, CancellationToken::new())
            .await
            .expect("sends");
        let first = futures::StreamExt::next(&mut stream)
            .await
            .expect("a delta")
            .expect("a delta");
        assert_eq!(first, ModelDelta::Text { text: "hi".into() });
        let error = futures::StreamExt::next(&mut stream)
            .await
            .expect("an error")
            .expect_err("the reply never named its ending");
        assert!(!error.is_retryable(), "{error}");
        assert!(format!("{error}").contains("completion signal"), "{error}");
    }

    #[tokio::test]
    async fn a_byte_order_mark_ahead_of_the_first_event_is_not_part_of_it() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("binds");
        let address: SocketAddr = listener.local_addr().expect("has an address");
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accepts");
            // The request is read before the reply starts: closing a socket with
            // request bytes still unread resets the connection under the reader.
            let mut request = Vec::new();
            let mut chunk = [0_u8; 4_096];
            while let read = socket.read(&mut chunk).await.expect("reads")
                && read > 0
            {
                request.extend_from_slice(&chunk[..read]);
                let text = String::from_utf8_lossy(&request);
                if let Some(head) = text.find("\r\n\r\n") {
                    let length = text[..head]
                        .lines()
                        .find_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            name.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<usize>().ok())?
                        })
                        .unwrap_or(0);
                    if request.len() >= head + 4 + length {
                        break;
                    }
                }
            }
            let body = "data: {\"choices\":[{\"delta\":{\"content\":\"first\"}}]}\n\ndata: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n";
            let head = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                body.len() + 3
            );
            socket.write_all(head.as_bytes()).await.expect("writes");
            // A mark is three bytes, and a socket can hand over a prefix of them:
            // the reader has to wait for the rest instead of reading the prefix as
            // the first field name, which would drop the event it opens.
            socket.write_all(&[0xEF, 0xBB]).await.expect("writes");
            socket.flush().await.expect("flushes");
            tokio::time::sleep(Duration::from_millis(50)).await;
            socket.write_all(b"\xBF").await.expect("writes");
            socket.write_all(body.as_bytes()).await.expect("writes");
            socket.flush().await.expect("flushes");
        });
        let mut provider = served(&format!("http://{address}"));
        provider.timeouts = Timeouts {
            request: Duration::from_millis(30),
            connect: Duration::from_secs(1),
            first_byte: Duration::from_secs(1),
            stream_idle: Duration::from_millis(200),
        };
        let wire = provider.encode(&request()).expect("encodes");
        let deltas = collect(provider, wire).await;
        assert_eq!(
            deltas[0],
            ModelDelta::Text {
                text: "first".into()
            },
            "the event behind the mark was read: {deltas:?}"
        );
        assert!(
            matches!(&deltas[1], ModelDelta::Finish { finish_reason, .. }
                if finish_reason.as_str() == "stop"),
            "{:?}",
            deltas[1]
        );
        server.await.expect("the server finishes");
    }

    #[tokio::test]
    async fn several_events_in_one_read_are_all_read() {
        // Each event is under the limit and together they are over it, which is
        // what a healthy stream looks like when the transport coalesces reads.
        let text = "x".repeat(MAX_EVENT_BYTES / 3);
        let mut body = String::new();
        for _ in 0..3 {
            body.push_str(&format!(
                "data: {}\n\n",
                json!({ "choices": [{ "delta": { "content": text } }] })
            ));
        }
        body.push_str("data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n");
        body.push_str("data: [DONE]\n\n");
        let (base_url, _server) = serve_once(format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        ))
        .await;
        let provider = served(&base_url);
        let wire = provider.encode(&request()).expect("encodes");
        let deltas = collect(provider, wire).await;
        assert_eq!(deltas.len(), 4, "{} deltas", deltas.len());
        assert!(
            matches!(&deltas[3], ModelDelta::Finish { .. }),
            "{:?}",
            deltas[3]
        );
    }

    #[tokio::test]
    async fn one_event_over_the_limit_fails_the_reply() {
        let oversized = "x".repeat(MAX_EVENT_BYTES);
        let body = format!(
            "data: {}\n\n",
            json!({ "choices": [{ "delta": { "content": oversized } }] })
        );
        let (base_url, _server) = serve_once(format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        ))
        .await;
        let provider = served(&base_url);
        let wire = provider.encode(&request()).expect("encodes");
        let mut stream = provider
            .send(wire, CancellationToken::new())
            .await
            .expect("sends");
        let error = futures::StreamExt::next(&mut stream)
            .await
            .expect("an error")
            .expect_err("the event is over the limit");
        assert!(matches!(error, Error::Stream(_)), "{error}");
        assert!(
            format!("{error}").contains(&MAX_EVENT_BYTES.to_string()),
            "{error}"
        );
    }

    #[tokio::test]
    async fn only_the_first_of_several_answers_is_decoded() {
        let (base_url, _server) = serve_once(sse(&[
            r#"{"choices":[{"index":0,"delta":{"content":"a"}},{"index":1,"delta":{"content":"b"}}]}"#,
            r#"{"choices":[{"index":1,"delta":{"content":"B"}}]}"#,
            r#"{"choices":[{"index":1,"delta":{},"finish_reason":"stop"}]}"#,
            r#"{"choices":[{"index":0,"delta":{},"finish_reason":"length"}]}"#,
        ]))
        .await;
        let provider = served(&base_url);
        let wire = provider.encode(&request()).expect("encodes");
        let deltas = collect(provider, wire).await;
        assert_eq!(deltas.len(), 2, "{deltas:?}");
        assert_eq!(deltas[0], ModelDelta::Text { text: "a".into() });
        assert!(
            matches!(&deltas[1], ModelDelta::Finish { finish_reason, .. }
                if finish_reason.as_str() == "length"),
            "the answer that was read is the one that ends it: {:?}",
            deltas[1]
        );
    }

    /// A reply that says something and then stops without saying it is done fails
    /// as a reply that could not finish, not as one the wrapper may retry: the text
    /// is already queued for the screen, so a second attempt would show it twice.
    #[tokio::test]
    async fn a_reply_that_breaks_after_text_is_not_retryable() {
        let body = "data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\n";
        let (base_url, _server) = serve_once(format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        ))
        .await;
        let provider = served(&base_url);
        let wire = provider.encode(&request()).expect("encodes");
        let mut stream = provider
            .send(wire, CancellationToken::new())
            .await
            .expect("sends");
        let first = futures::StreamExt::next(&mut stream)
            .await
            .expect("a delta")
            .expect("the text is read");
        assert_eq!(first, ModelDelta::Text { text: "hi".into() });
        let error = futures::StreamExt::next(&mut stream)
            .await
            .expect("an error")
            .expect_err("the reply never said it was done");
        assert!(!error.is_retryable(), "a retry would repeat `hi`: {error}");
        assert!(!matches!(error, Error::Stream(_)), "{error}");
        assert!(
            format!("{error}").contains("the reply broke off"),
            "{error}"
        );
        assert!(
            futures::StreamExt::next(&mut stream).await.is_none(),
            "the stream is over after one failure"
        );
    }

    #[tokio::test]
    async fn a_chunk_that_is_not_json_fails_the_reply() {
        let (base_url, _server) = serve_once(sse(&["not json"])).await;
        let provider = served(&base_url);
        let wire = provider.encode(&request()).expect("encodes");
        let mut stream = provider
            .send(wire, CancellationToken::new())
            .await
            .expect("sends");
        let error = futures::StreamExt::next(&mut stream)
            .await
            .expect("an error")
            .expect_err("the chunk does not decode");
        assert!(matches!(error, Error::Decode(_)), "{error}");
    }

    #[tokio::test]
    async fn a_whole_reply_is_read_when_the_stream_is_turned_off() {
        let (base_url, server) = serve_once(post(
            r#"{"choices":[{"message":{"content":"hi","tool_calls":[]},"finish_reason":"stop"}]}"#,
        ))
        .await;
        let provider = served(&base_url);
        let mut request = request();
        request.params.insert("stream".to_owned(), json!(false));
        let wire = provider.encode(&request).expect("encodes");
        let deltas = collect(provider, wire).await;
        assert_eq!(deltas[0], ModelDelta::Text { text: "hi".into() });
        let captured = server.await.expect("the server finishes");
        assert!(captured.contains("accept: application/json"), "{captured}");
    }

    #[test]
    fn an_event_ends_at_a_blank_line_in_either_ending() {
        assert_eq!(event_end(b"data: 1\n\n"), Some(9));
        assert_eq!(event_end(b"data: 1\r\n\r\n"), Some(11));
        assert_eq!(
            event_end(b"data: 1\n"),
            None,
            "a single newline is not the end"
        );
        // Two events in one read are found one at a time.
        assert_eq!(event_end(b"data: 1\n\ndata: 2\n\n"), Some(9));
    }

    #[test]
    fn an_event_payload_is_the_data_lines_joined() {
        assert_eq!(
            data_of(b"event: x\ndata: {\"a\":1}\n\n").as_deref(),
            Some("{\"a\":1}")
        );
        assert_eq!(
            data_of(b"data: one\ndata: two\n\n").as_deref(),
            Some("one\ntwo")
        );
        assert_eq!(
            data_of(b": keep-alive\n\n"),
            None,
            "a comment carries nothing"
        );
    }

    async fn collect(provider: ChatCompletions, wire: WireRequest) -> Vec<ModelDelta> {
        let mut stream = provider
            .send(wire, CancellationToken::new())
            .await
            .expect("sends");
        let mut deltas = Vec::new();
        while let Some(delta) = futures::StreamExt::next(&mut stream).await {
            deltas.push(delta.expect("a delta"));
        }
        deltas
    }

    #[tokio::test]
    async fn a_rate_limit_becomes_a_retryable_status_error_with_its_hint() {
        let (base_url, server) = serve_once(
            "HTTP/1.1 429 Too Many Requests\r\nretry-after: 2\r\ncontent-length: 10\r\nconnection: close\r\n\r\nslow down!".to_owned(),
        )
        .await;
        let provider = served(&base_url);
        let wire = provider.encode(&request()).expect("encodes");
        let error = expect_error(provider.send(wire, CancellationToken::new()).await);
        assert!(
            matches!(error, Error::Status { status: 429, .. }),
            "{error:?}"
        );
        assert!(error.is_retryable());
        assert_eq!(error.retry_after(), Some(Duration::from_secs(2)));
        assert!(error.to_string().contains("slow down!"), "{error}");
        server.await.expect("the server finishes");
    }

    #[tokio::test]
    async fn a_status_failure_names_the_url_it_earned() {
        let (base_url, server) = serve_once(
            "HTTP/1.1 404 Not Found\r\ncontent-length: 9\r\nconnection: close\r\n\r\nNot Found"
                .to_owned(),
        )
        .await;
        let provider = served(&base_url);
        let wire = provider.encode(&request()).expect("encodes");
        let error = expect_error(provider.send(wire, CancellationToken::new()).await);
        // The status alone does not say which URL was asked for, and a 404 is
        // almost always the URL.
        let shown = error.to_string();
        assert!(shown.starts_with("HTTP 404: "), "{shown}");
        assert!(shown.contains("/chat/completions"), "{shown}");
        assert!(shown.contains("Not Found"), "{shown}");
        assert!(
            shown.contains(&format!("{base_url}/chat/completions")),
            "{shown}"
        );
        server.await.expect("the server finishes");
    }

    #[tokio::test]
    async fn a_status_failure_does_not_echo_the_key_back() {
        let body = r#"{"error":{"message":"invalid api key sk-test"}}"#;
        let (base_url, server) = serve_once(format!(
            "HTTP/1.1 401 Unauthorized\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        ))
        .await;
        let provider = served(&base_url);
        let wire = provider.encode(&request()).expect("encodes");
        let error = expect_error(provider.send(wire, CancellationToken::new()).await);
        let shown = format!("{error}");
        assert_eq!(error.status(), Some(401));
        assert!(!shown.contains("sk-test"), "{shown}");
        assert!(shown.contains("[redacted]"), "{shown}");
        assert!(
            shown.contains(&format!("{base_url}/chat/completions")),
            "{shown}"
        );
        server.await.expect("the server finishes");
    }

    fn credentialed_endpoint(base_url: String) -> Endpoint {
        Endpoint {
            api: DEFAULT_API.to_owned(),
            base_url,
            key: KeySource::Env("SERVO_TEST_KEY".to_owned()),
            extra_body: Map::from_iter([(
                "credentials".to_owned(),
                json!({"token": "nested-body-secret-123"}),
            )]),
            headers: BTreeMap::from([(
                "x-api-key".to_owned(),
                "configured-header-secret-123".to_owned(),
            )]),
        }
    }

    fn credential_echo() -> &'static str {
        "endpoint-url-password endpoint-query-secret-123 endpoint-fragment-secret-123 \
         sk-endpoint-api-key configured-header-secret-123 nested-body-secret-123"
    }

    fn assert_scrubbed(shown: &str) {
        for secret in [
            "endpoint-url-password",
            "endpoint-query-secret-123",
            "endpoint-fragment-secret-123",
            "sk-endpoint-api-key",
            "configured-header-secret-123",
            "nested-body-secret-123",
        ] {
            assert!(!shown.contains(secret), "{secret} leaked: {shown}");
        }
    }

    #[tokio::test]
    async fn a_credentialed_endpoint_does_not_echo_credentials_in_a_status_error() {
        let body = format!(r#"{{"error":{{"message":"{}"}}}}"#, credential_echo());
        let response = format!(
            "HTTP/1.1 401 Unauthorized\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        let (address, server) = serve_once(response).await;
        let base_url = format!(
            "http://endpoint-user:endpoint-url-password@{}/v1?api-key=endpoint-query-secret-123#endpoint-fragment-secret-123",
            address.strip_prefix("http://").expect("http address")
        );
        let provider = ChatCompletions::with_key(
            &credentialed_endpoint(base_url),
            "test-model",
            "sk-endpoint-api-key",
        )
        .expect("the client builds");
        let wire = provider.encode(&request()).expect("encodes");
        let error = expect_error(provider.send(wire, CancellationToken::new()).await);
        let shown = format!("{error}");
        assert_eq!(error.status(), Some(401));
        assert_scrubbed(&shown);
        assert!(shown.contains("http://[redacted]@127.0.0.1:"), "{shown}");
        assert!(shown.contains("/v1/chat/completions?[redacted]"), "{shown}");
        server.await.expect("the server finishes");
    }

    #[tokio::test]
    async fn a_credentialed_endpoint_does_not_leak_through_transport_errors() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("binds");
        let address = listener.local_addr().expect("has an address");
        drop(listener);
        let base_url = format!(
            "http://endpoint-user:endpoint-url-password@{address}/v1?api-key=endpoint-query-secret-123#endpoint-fragment-secret-123"
        );
        let provider = ChatCompletions::with_key(
            &credentialed_endpoint(base_url),
            "test-model",
            "sk-endpoint-api-key",
        )
        .expect("the client builds");
        let wire = provider.encode(&request()).expect("encodes");
        let error = expect_error(provider.send(wire, CancellationToken::new()).await);
        assert!(matches!(error, Error::Connect(_)), "{error:?}");
        assert_scrubbed(&error.to_string());
    }

    #[tokio::test]
    async fn a_credentialed_endpoint_does_not_leak_through_decode_errors() {
        let body = format!(r#"{{"error":{{"message":"{}"}}}}"#, credential_echo());
        let (address, server) = serve_once(post(&body)).await;
        let base_url = format!(
            "http://endpoint-user:endpoint-url-password@{}/v1?api-key=endpoint-query-secret-123#endpoint-fragment-secret-123",
            address.strip_prefix("http://").expect("http address")
        );
        let provider = ChatCompletions::with_key(
            &credentialed_endpoint(base_url),
            "test-model",
            "sk-endpoint-api-key",
        )
        .expect("the client builds");
        let mut request = request();
        request.params.insert("stream".to_owned(), json!(false));
        let wire = provider.encode(&request).expect("encodes");
        let error = expect_error(provider.send(wire, CancellationToken::new()).await);
        assert!(matches!(error, Error::Decode(_)), "{error:?}");
        assert_scrubbed(&error.to_string());
        server.await.expect("the server finishes");
    }

    #[tokio::test]
    async fn a_credentialed_endpoint_does_not_leak_through_stream_errors() {
        let event = format!(r#"{{"error":{{"message":"{}"}}}}"#, credential_echo());
        let (address, server) = serve_once(sse(&[&event])).await;
        let base_url = format!(
            "http://endpoint-user:endpoint-url-password@{}/v1?api-key=endpoint-query-secret-123#endpoint-fragment-secret-123",
            address.strip_prefix("http://").expect("http address")
        );
        let provider = ChatCompletions::with_key(
            &credentialed_endpoint(base_url),
            "test-model",
            "sk-endpoint-api-key",
        )
        .expect("the client builds");
        let wire = provider.encode(&request()).expect("encodes");
        let mut stream = provider
            .send(wire, CancellationToken::new())
            .await
            .expect("sends");
        let error = futures::StreamExt::next(&mut stream)
            .await
            .expect("an error")
            .expect_err("the endpoint reported an error");
        assert_scrubbed(&error.to_string());
        server.await.expect("the server finishes");
    }

    #[tokio::test]
    async fn a_streamed_endpoint_error_does_not_echo_the_key_back() {
        let (base_url, server) =
            serve_once(sse(&[r#"{"error":{"message":"invalid api key sk-test"}}"#])).await;
        let provider = served(&base_url);
        let wire = provider.encode(&request()).expect("encodes");
        let mut stream = provider
            .send(wire, CancellationToken::new())
            .await
            .expect("sends");
        let error = futures::StreamExt::next(&mut stream)
            .await
            .expect("an error")
            .expect_err("the endpoint reported an error");
        let shown = format!("{error}");
        assert!(!shown.contains("sk-test"), "{shown}");
        assert!(shown.contains("[redacted]"), "{shown}");
        server.await.expect("the server finishes");
    }

    #[tokio::test]
    async fn a_whole_reply_error_body_does_not_echo_the_key_back() {
        let (base_url, server) =
            serve_once(post(r#"{"error":{"message":"invalid api key sk-test"}}"#)).await;
        let provider = served(&base_url);
        let mut request = request();
        request.params.insert("stream".to_owned(), json!(false));
        let wire = provider.encode(&request).expect("encodes");
        let error = expect_error(provider.send(wire, CancellationToken::new()).await);
        let shown = format!("{error}");
        assert!(matches!(error, Error::Decode(_)), "{shown}");
        assert!(!shown.contains("sk-test"), "{shown}");
        assert!(shown.contains("[redacted]"), "{shown}");
        server.await.expect("the server finishes");
    }

    #[tokio::test]
    async fn a_quota_status_error_keeps_the_envelope_and_is_permanent() {
        let (base_url, server) = serve_once(post(
            r#"{"error":{"type":"insufficient_quota","code":"insufficient_quota","message":"quota spent","param":"model"}}"#,
        ))
        .await;
        let provider = served(&base_url);
        let mut request = request();
        request.params.insert("stream".to_owned(), json!(false));
        let wire = provider.encode(&request).expect("encodes");
        let error = expect_error(provider.send(wire, CancellationToken::new()).await);
        assert!(
            matches!(error, Error::Status { status: 429, .. }),
            "{error:?}"
        );
        assert_eq!(error.error_type(), Some("insufficient_quota"));
        assert_eq!(error.code(), Some("insufficient_quota"));
        assert_eq!(error.param(), Some("model"));
        assert!(!error.is_retryable());
        server.await.expect("the server finishes");
    }

    #[tokio::test]
    async fn a_context_length_error_is_typed_and_carries_its_code() {
        let (base_url, server) = serve_once(sse(&[
            r#"{"error":{"type":"invalid_request_error","code":"context_length_exceeded","message":"too many tokens","param":"messages"}}"#,
        ]))
        .await;
        let provider = served(&base_url);
        let wire = provider.encode(&request()).expect("encodes");
        let mut stream = provider
            .send(wire, CancellationToken::new())
            .await
            .expect("sends");
        let error = futures::StreamExt::next(&mut stream)
            .await
            .expect("an error")
            .expect_err("the endpoint reported context overflow");
        assert!(
            matches!(error, Error::Status { status: 400, .. }),
            "{error:?}"
        );
        assert!(error.is_context_length_exceeded());
        assert_eq!(error.code(), Some("context_length_exceeded"));
        assert_eq!(error.param(), Some("messages"));
        assert!(!error.is_retryable());
        server.await.expect("the server finishes");
    }

    #[tokio::test]
    async fn a_server_error_chunk_is_a_typed_retryable_status() {
        let (base_url, server) = serve_once(sse(&[
            r#"{"error":{"type":"server_error","code":500,"message":"upstream failed"}}"#,
        ]))
        .await;
        let provider = served(&base_url);
        let wire = provider.encode(&request()).expect("encodes");
        let mut stream = provider
            .send(wire, CancellationToken::new())
            .await
            .expect("sends");
        let error = futures::StreamExt::next(&mut stream)
            .await
            .expect("an error")
            .expect_err("the endpoint reported an error");
        assert!(
            matches!(error, Error::Status { status: 500, .. }),
            "{error:?}"
        );
        assert_eq!(error.code(), Some("500"));
        assert!(error.is_retryable());
        server.await.expect("the server finishes");
    }

    #[test]
    fn a_whole_reply_call_id_is_optional() {
        let deltas = decode_body(
            br#"{"choices":[{"message":{"tool_calls":[{"function":{"name":"bash","arguments":"{}"}}]},"finish_reason":"tool_calls"}]}"#,
        )
        .expect("decodes");
        assert!(matches!(
            &deltas[0],
            ModelDelta::ToolCall { id: None, name: Some(name), .. } if name == "bash"
        ));
    }

    fn short_timeouts() -> Timeouts {
        Timeouts {
            request: Duration::from_millis(120),
            connect: Duration::from_secs(1),
            first_byte: Duration::from_millis(80),
            stream_idle: Duration::from_millis(80),
        }
    }

    async fn hanging_response(
        response_head: String,
        first_chunk: Option<Vec<u8>>,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("binds");
        let address = listener.local_addr().expect("has an address");
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accepts");
            let mut request = Vec::new();
            let mut chunk = [0_u8; 4_096];
            loop {
                let read = socket.read(&mut chunk).await.expect("reads");
                if read == 0 {
                    break;
                }
                request.extend_from_slice(&chunk[..read]);
                if String::from_utf8_lossy(&request).contains("\r\n\r\n") {
                    break;
                }
            }
            socket
                .write_all(response_head.as_bytes())
                .await
                .expect("writes headers");
            if let Some(chunk) = first_chunk {
                socket.write_all(&chunk).await.expect("writes chunk");
                socket.flush().await.expect("flushes");
            }
            tokio::time::sleep(Duration::from_secs(10)).await;
            drop(socket);
        });
        (format!("http://{address}"), server)
    }

    #[tokio::test]
    async fn a_silent_endpoint_times_out_waiting_for_headers() {
        let (base_url, server) = hanging_response(String::new(), None).await;
        let mut provider = served(&base_url);
        provider.timeouts = short_timeouts();
        let wire = provider.encode(&request()).expect("encodes");
        let error = expect_error(provider.send(wire, CancellationToken::new()).await);
        assert!(matches!(error, Error::Timeout(_)), "{error:?}");
        assert!(error.is_retryable());
        server.abort();
    }

    #[tokio::test]
    async fn a_stream_that_goes_idle_between_chunks_times_out_retryably() {
        let head =
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n";
        let event = b"data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\n".to_vec();
        let (base_url, server) = hanging_response(head.to_owned(), Some(event)).await;
        let mut provider = served(&base_url);
        provider.timeouts = short_timeouts();
        let wire = provider.encode(&request()).expect("encodes");
        let mut stream = provider
            .send(wire, CancellationToken::new())
            .await
            .expect("sends");
        assert_eq!(
            futures::StreamExt::next(&mut stream)
                .await
                .expect("a delta")
                .expect("a delta"),
            ModelDelta::Text { text: "hi".into() }
        );
        let error = futures::StreamExt::next(&mut stream)
            .await
            .expect("an error")
            .expect_err("the stream went idle");
        assert!(matches!(error, Error::Other(_)), "{error:?}");
        assert!(!error.is_retryable());
        assert!(format!("{error}").contains("idle for 80ms"), "{error}");
        server.abort();
    }

    #[tokio::test]
    async fn a_stream_that_goes_idle_before_its_first_delta_times_out_retryably() {
        let head =
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n";
        let (base_url, server) = hanging_response(head.to_owned(), None).await;
        let mut provider = served(&base_url);
        provider.timeouts = short_timeouts();
        let wire = provider.encode(&request()).expect("encodes");
        let mut stream = provider
            .send(wire, CancellationToken::new())
            .await
            .expect("sends");
        let error = futures::StreamExt::next(&mut stream)
            .await
            .expect("an error")
            .expect_err("the stream went idle");
        assert!(matches!(error, Error::Timeout(_)), "{error:?}");
        assert!(error.is_retryable());
        server.abort();
    }

    #[tokio::test]
    async fn a_whole_reply_times_out_after_headers_with_no_body() {
        let head = "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 10\r\nconnection: close\r\n\r\n";
        let (base_url, server) = hanging_response(head.to_owned(), None).await;
        let mut provider = served(&base_url);
        provider.timeouts = short_timeouts();
        let mut request = request();
        request.params.insert("stream".to_owned(), json!(false));
        let wire = provider.encode(&request).expect("encodes");
        let error = expect_error(provider.send(wire, CancellationToken::new()).await);
        assert!(matches!(error, Error::Timeout(_)), "{error:?}");
        server.abort();
    }

    #[tokio::test]
    async fn a_stream_that_keeps_sending_chunks_is_not_cut_by_a_total_deadline() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("binds");
        let address = listener.local_addr().expect("has an address");
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accepts");
            let mut request = Vec::new();
            let mut chunk = [0_u8; 4_096];
            while !String::from_utf8_lossy(&request).contains("\r\n\r\n") {
                let read = socket.read(&mut chunk).await.expect("reads");
                if read == 0 {
                    return;
                }
                request.extend_from_slice(&chunk[..read]);
            }
            socket.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n").await.expect("headers");
            for _ in 0..10 {
                tokio::time::sleep(Duration::from_millis(25)).await;
                socket
                    .write_all(b"data: {\"choices\":[{\"delta\":{\"content\":\"x\"}}]}\n\n")
                    .await
                    .expect("chunk");
                socket.flush().await.expect("flush");
            }
            socket
                .write_all(b"data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n")
                .await
                .expect("finish");
            socket.flush().await.expect("flush");
            drop(socket);
        });
        let provider = served(&format!("http://{address}"));
        let wire = provider.encode(&request()).expect("encodes");
        let deltas = collect(provider, wire).await;
        assert_eq!(deltas.len(), 11, "{deltas:?}");
        assert!(matches!(&deltas[10], ModelDelta::Finish { .. }));
        server.await.expect("the server finishes");
    }

    #[tokio::test]
    async fn an_unreachable_endpoint_is_a_connect_error() {
        // Bind and drop, so the port is a real one that nothing answers.
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("binds");
        let address = listener.local_addr().expect("has an address");
        drop(listener);
        let provider = served(&format!("http://{address}"));
        let wire = provider.encode(&request()).expect("encodes");
        let error = expect_error(provider.send(wire, CancellationToken::new()).await);
        assert!(matches!(error, Error::Connect(_)), "{error:?}");
        assert!(error.is_retryable());
    }

    #[tokio::test]
    async fn a_cancelled_token_stops_the_request() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("binds");
        let address = listener.local_addr().expect("has an address");
        // Accept and then say nothing: the client waits for a reply.
        let server = tokio::spawn(async move {
            let (_socket, _) = listener.accept().await.expect("accepts");
            tokio::time::sleep(Duration::from_secs(30)).await;
        });
        let provider = served(&format!("http://{address}"));
        let wire = provider.encode(&request()).expect("encodes");
        let cancel = CancellationToken::new();
        let token = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            token.cancel();
        });
        let error = expect_error(provider.send(wire, cancel).await);
        assert!(matches!(error, Error::Other(_)), "{error:?}");
        assert!(!error.is_retryable());
        server.abort();
    }

    #[test]
    fn the_key_never_appears_in_debug() {
        let rendered = format!("{:?}", subject(Map::new()));
        assert!(!rendered.contains("sk-test"), "{rendered}");
        assert!(rendered.contains("SERVO_TEST_KEY"), "{rendered}");
    }

    #[test]
    fn credentials_in_the_url_or_extra_body_stay_out_of_debug_output() {
        let mut extra_body = Map::new();
        extra_body.insert("token".to_owned(), Value::from("body-secret"));
        let mut provider = subject(extra_body);
        provider.base_url = "https://user:url-secret@host.test/v1?key=query-secret".to_owned();
        let rendered = format!("{provider:?}");
        for secret in ["url-secret", "query-secret", "body-secret"] {
            assert!(!rendered.contains(secret), "{rendered}");
        }
        assert!(rendered.contains("host.test"), "{rendered}");
        assert!(rendered.contains("token"), "{rendered}");
    }

    #[test]
    fn the_encoder_version_is_pinned() {
        // Changing this without changing the bytes, or the other way round, makes
        // stored `body_sha256` values uninterpretable.
        assert_eq!(subject(Map::new()).encoder_version(), 5);
        assert_eq!(subject(Map::new()).id(), "chat_completions");
    }

    /// An endpoint whose key variable is unset says which one rather than
    /// sending an empty key.
    #[test]
    fn a_key_that_is_not_in_the_environment_names_the_variable_it_came_from() {
        let mut endpoint = endpoint(Map::new());
        endpoint.key = KeySource::Env("SERVO_TEST_KEY_THAT_IS_NOT_SET".to_owned());
        let error = crate::provider::resolve_key(&endpoint, &BTreeMap::new(), None)
            .expect_err("an unset variable has no key");
        assert!(
            error
                .to_string()
                .contains("the environment variable `SERVO_TEST_KEY_THAT_IS_NOT_SET` is not set"),
            "{error}"
        );

        endpoint.key = KeySource::Env("PATH".to_owned());
        let env = BTreeMap::from([("PATH".to_owned(), "/bin".to_owned())]);
        crate::provider::resolve_key(&endpoint, &env, None)
            .expect("a variable that is set provides the key");
    }

    /// What the model thought goes back with the turn it thought it in: an
    /// endpoint in thinking mode rejects a tool continuation that drops it.
    #[test]
    fn an_assistant_turn_echoes_its_reasoning() {
        let mut request = request();
        request.messages.push(Message::Assistant {
            content: "three".to_owned(),
            tool_calls: Vec::new(),
            reasoning: Some("counting".to_owned()),
        });
        let body = body(&request);
        assert_eq!(body["messages"][2]["reasoning_content"], "counting");
    }

    /// A turn that did not reason sends no such field, so an endpoint that never
    /// reasons sees the bytes it always did.
    #[test]
    fn a_turn_that_did_not_reason_carries_no_reasoning_field() {
        let mut request = request();
        request.messages.push(Message::Assistant {
            content: "on it".to_owned(),
            tool_calls: Vec::new(),
            reasoning: None,
        });
        let body = body(&request);
        assert_eq!(body["messages"][2].get("reasoning_content"), None);
    }

    #[test]
    fn an_assistant_turn_with_text_encodes_that_text() {
        let mut request = request();
        request.messages.push(Message::Assistant {
            content: "on it".to_owned(),
            tool_calls: Vec::new(),
            reasoning: None,
        });
        let body = body(&request);
        assert_eq!(body["messages"][2]["content"], "on it");
        assert_eq!(
            body["messages"][2].get("tool_calls"),
            None,
            "a turn with no calls carries none"
        );
    }

    /// A cancel that lands before the next chunk arrives ends the reply where it
    /// is, and the error says the turn was cancelled rather than that the
    /// endpoint failed.
    #[tokio::test]
    async fn a_reply_cancelled_between_chunks_ends_as_cancelled() {
        let (base_url, _server) = serve_once(sse(&[
            r#"{"choices":[{"delta":{"content":"hi"}}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
        ]))
        .await;
        let provider = served(&base_url);
        let wire = provider.encode(&request()).expect("encodes");
        let cancel = CancellationToken::new();
        let mut stream = provider.send(wire, cancel.clone()).await.expect("sends");
        cancel.cancel();
        let error = futures::StreamExt::next(&mut stream)
            .await
            .expect("an error")
            .expect_err("a cancelled reply does not finish");
        assert!(!error.is_retryable(), "{error}");
        assert!(format!("{error}").contains("cancel"), "{error}");
    }

    /// A line that is not a `data:` payload carries nothing to decode, and the
    /// events around it are still read.
    #[tokio::test]
    async fn an_event_with_no_payload_is_skipped() {
        let body = ": keepalive\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\ndata: [DONE]\n\n";
        let (base_url, _server) = serve_once(format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        ))
        .await;
        let provider = served(&base_url);
        let wire = provider.encode(&request()).expect("encodes");
        let mut stream = provider
            .send(wire, CancellationToken::new())
            .await
            .expect("sends");
        let first = futures::StreamExt::next(&mut stream)
            .await
            .expect("a delta")
            .expect("a delta");
        assert_eq!(first, ModelDelta::Text { text: "hi".into() });
    }

    /// An endpoint that reports a failure mid-stream is reported with what it
    /// said, and the reply stops there.
    #[tokio::test]
    async fn an_error_reported_mid_stream_says_what_the_endpoint_said() {
        let (base_url, _server) = serve_once(sse(&[r#"{"error":{"message":"overloaded"}}"#])).await;
        let provider = served(&base_url);
        let wire = provider.encode(&request()).expect("encodes");
        let mut stream = provider
            .send(wire, CancellationToken::new())
            .await
            .expect("sends");
        let error = futures::StreamExt::next(&mut stream)
            .await
            .expect("an error")
            .expect_err("the endpoint failed");
        assert!(format!("{error}").contains("overloaded"), "{error}");
    }

    /// An event that grows past the limit without ever ending is a failure of the
    /// stream rather than a buffer that keeps growing.
    #[tokio::test]
    async fn an_event_that_never_ends_is_refused_once_it_is_too_long() {
        let body = format!("data: {}", "x".repeat(MAX_EVENT_BYTES + 1));
        let (base_url, _server) = serve_once(format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        ))
        .await;
        let provider = served(&base_url);
        let wire = provider.encode(&request()).expect("encodes");
        let mut stream = provider
            .send(wire, CancellationToken::new())
            .await
            .expect("sends");
        let error = futures::StreamExt::next(&mut stream)
            .await
            .expect("an error")
            .expect_err("the event is too long");
        assert!(format!("{error}").contains("grew past"), "{error}");
    }

    #[tokio::test]
    async fn a_key_straddling_the_failure_body_limit_does_not_leak_its_prefix() {
        let mut body = "a".repeat(ERROR_BODY_BYTES - 5);
        body.push_str("sk-test");
        body.push_str("tail");
        let (base_url, _server) = serve_once(format!(
            "HTTP/1.1 500 Internal Server Error\r\ncontent-type: text/plain\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        ))
        .await;
        let provider = served(&base_url);
        let wire = provider.encode(&request()).expect("encodes");
        let error = expect_error(provider.send(wire, CancellationToken::new()).await);
        let quoted = format!("{error}");
        assert!(!quoted.contains("sk-"), "{quoted}");
        assert!(quoted.contains("[red"), "{quoted}");
    }

    /// A tool call with one result, the shape every tool round has.
    fn call(id: &str) -> Message {
        Message::Assistant {
            content: String::new(),
            reasoning: None,
            tool_calls: vec![ToolCall {
                call_id: CallId::new(id),
                name: "bash".to_owned(),
                arguments_raw: r#"{"command":"true","description":"Run"}"#.to_owned(),
            }],
        }
    }

    fn result(id: &str, text: &str) -> Message {
        Message::Tool {
            tool_call_id: CallId::new(id),
            content: text.to_owned(),
        }
    }

    fn marked(messages: Vec<Message>) -> ModelRequest {
        ModelRequest {
            messages,
            cache_markers: true,
            ..request()
        }
    }

    /// The wire indexes that carry a `cache_control` key, whatever the content form.
    fn breakpoints_in(body: &Value) -> Vec<usize> {
        let carries = |message: &Value| {
            message["content"]
                .as_array()
                .is_some_and(|parts| parts.iter().any(|part| part.get("cache_control").is_some()))
        };
        body["messages"]
            .as_array()
            .expect("messages")
            .iter()
            .enumerate()
            .filter(|(_, message)| carries(message))
            .map(|(index, _)| index)
            .collect()
    }

    #[test]
    fn a_request_without_markers_has_no_cache_control_and_keeps_plain_strings() {
        let mut request = request();
        request.messages.push(call("c1"));
        request.messages.push(result("c1", "exit=0\n"));
        let wire = String::from_utf8(subject(Map::new()).encode(&request).unwrap().body).unwrap();
        assert!(!wire.contains("cache_control"), "{wire}");
        let body = body(&request);
        assert_eq!(body["messages"][0]["content"], "You are servo.");
        assert_eq!(body["messages"][1]["content"], "make notes.txt");
        assert_eq!(body["messages"][3]["content"], "exit=0\n");
    }

    #[test]
    fn a_developer_message_uses_the_developer_role_and_is_never_a_user_message() {
        let mut request = request();
        request.messages.clear();
        request.messages.push(Message::developer("a job settled"));
        let body = body(&request);
        assert_eq!(body["messages"].as_array().unwrap().len(), 2);
        let message = &body["messages"][1];
        assert_eq!(message["role"], "developer");
        assert_eq!(message["content"], "a job settled");
        assert!(!body.to_string().contains("\"role\":\"user\""));
    }

    #[test]
    fn a_marked_developer_message_is_a_markable_text_part() {
        let body = body(&marked(vec![
            Message::user("first"),
            Message::assistant("done"),
            Message::developer("a job settled"),
        ]));
        assert_eq!(breakpoints_in(&body), [0, 1, 3]);
        assert_eq!(
            body["messages"][3]["content"],
            json!([{"cache_control": {"type": "ephemeral"}, "text": "a job settled", "type": "text"}])
        );
    }

    #[test]
    fn a_first_request_marks_the_system_prompt_and_the_task() {
        let body = body(&marked(vec![Message::user("make notes.txt")]));
        assert_eq!(breakpoints_in(&body), [0, 1]);
        assert_eq!(
            body["messages"][0]["content"],
            json!([{"cache_control": {"type": "ephemeral"}, "text": "You are servo.", "type": "text"}])
        );
        assert_eq!(body["messages"][1]["content"][0]["text"], "make notes.txt");
    }

    #[test]
    fn a_tool_round_marks_where_the_last_request_ended_and_where_this_one_does() {
        let body = body(&marked(vec![
            Message::user("task"),
            call("c1"),
            result("c1", "first"),
            call("c2"),
            result("c2", "second"),
        ]));
        // Wire: 0 system, 1 task, 2 call, 3 first, 4 call, 5 second. The last
        // request ended at `first`, the newest result before this call.
        assert_eq!(breakpoints_in(&body), [0, 3, 5]);
        // Every system, user, and tool message is parts, marked or not.
        for index in [0, 1, 3, 5] {
            assert!(body["messages"][index]["content"].is_array(), "{index}");
        }
        assert!(
            body["messages"][2]["content"].is_null(),
            "assistant stays plain"
        );
    }

    #[test]
    fn several_results_after_one_call_mark_the_task_and_the_last_result_only() {
        let mut two_calls = call("c1");
        if let Message::Assistant { tool_calls, .. } = &mut two_calls {
            tool_calls.push(tool_calls[0].clone());
        }
        let body = body(&marked(vec![
            Message::user("task"),
            two_calls,
            result("c1", "a"),
            result("c1", "b"),
        ]));
        assert_eq!(breakpoints_in(&body), [0, 1, 4]);
    }

    #[test]
    fn a_new_turn_marks_the_end_of_the_turn_before() {
        let body = body(&marked(vec![
            Message::user("one"),
            Message::assistant("done"),
            Message::user("two"),
        ]));
        assert_eq!(breakpoints_in(&body), [0, 1, 3]);
    }

    #[test]
    fn an_assistant_is_never_marked_so_adjacent_ones_cost_a_breakpoint() {
        // A drop can leave two assistant messages side by side. The slot before
        // the newest one is then an assistant, which cannot carry a breakpoint.
        let body = body(&marked(vec![
            Message::user("one"),
            Message::assistant("a"),
            Message::assistant("b"),
            Message::user("two"),
        ]));
        assert_eq!(breakpoints_in(&body), [0, 4]);
    }

    #[test]
    fn a_transcript_that_opens_with_an_assistant_marks_the_system_prompt_once() {
        let body = body(&marked(vec![
            Message::assistant("a summary"),
            Message::user("two"),
        ]));
        assert_eq!(breakpoints_in(&body), [0, 2]);
    }

    #[test]
    fn a_request_with_no_messages_marks_only_the_system_prompt() {
        assert_eq!(breakpoints_in(&body(&marked(Vec::new()))), [0]);
    }

    #[test]
    fn no_shape_carries_more_breakpoints_than_the_provider_allows() {
        for rounds in 0..12 {
            let mut messages = vec![Message::user("task")];
            for round in 0..rounds {
                messages.push(call("c"));
                messages.push(result("c", &format!("result {round}")));
                if round % 3 == 2 {
                    messages.push(Message::assistant("answer"));
                    messages.push(Message::user("next"));
                }
            }
            let count = breakpoints_in(&body(&marked(messages))).len();
            assert!(count <= MAX_CACHE_MARKERS, "{rounds} rounds: {count}");
        }
    }

    #[test]
    fn an_empty_text_is_never_marked() {
        let body = body(&marked(vec![
            Message::user("task"),
            call("c1"),
            result("c1", ""),
            Message::user(""),
        ]));
        // The empty result and the empty last message are parts without a marker.
        assert_eq!(breakpoints_in(&body), [0, 1]);
        assert_eq!(body["messages"][3]["content"][0]["text"], "");
        assert_eq!(body["messages"][4]["content"][0]["text"], "");
    }

    #[test]
    fn a_marker_lands_on_the_last_part_of_a_multi_part_message() {
        let request = marked(vec![Message::User {
            content: vec![
                ContentPart::Text {
                    text: "first".to_owned(),
                },
                ContentPart::Text {
                    text: "second".to_owned(),
                },
            ],
        }]);
        let body = body(&request);
        let parts = body["messages"][1]["content"].as_array().unwrap();
        assert!(parts[0].get("cache_control").is_none());
        assert_eq!(parts[1]["cache_control"], json!({"type": "ephemeral"}));
    }

    #[test]
    fn the_same_marked_request_always_encodes_to_the_same_bytes() {
        let request = marked(vec![Message::user("one"), call("c1"), result("c1", "x")]);
        let first = subject(Map::new()).encode(&request).expect("encodes");
        let second = subject(Map::new()).encode(&request).expect("encodes");
        assert_eq!(first.body, second.body);
    }

    #[test]
    fn a_marker_that_moves_on_changes_that_key_and_nothing_else() {
        // Request 2 is request 1 plus a reply and a result. What request 1 marked
        // at its end is still marked, and every earlier message is otherwise the
        // same bytes, so the provider finds the entry it wrote.
        let first = marked(vec![Message::user("task")]);
        let mut second = first.clone();
        second.messages.push(call("c1"));
        second.messages.push(result("c1", "out"));
        let (before, after) = (body(&first), body(&second));
        assert_eq!(before["messages"][0], after["messages"][0]);
        assert_eq!(before["messages"][1], after["messages"][1]);
        assert_eq!(before["tools"], after["tools"]);
    }

    #[test]
    fn markers_do_not_change_a_request_that_asked_for_none() {
        let plain = request();
        let mut flagged = request();
        flagged.cache_markers = false;
        assert_eq!(
            subject(Map::new()).encode(&plain).unwrap().body,
            subject(Map::new()).encode(&flagged).unwrap().body
        );
    }

    /// A failure body quoted back to the caller is cut at the limit on a character
    /// boundary, so the quote is still text.
    #[tokio::test]
    async fn a_long_failure_body_is_cut_on_a_character_boundary() {
        let mut body = "a".repeat(ERROR_BODY_BYTES - 1);
        body.push('é');
        body.push_str("tail");
        let (base_url, _server) = serve_once(format!(
            "HTTP/1.1 500 Internal Server Error\r\ncontent-type: text/plain\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        ))
        .await;
        let provider = served(&base_url);
        let wire = provider.encode(&request()).expect("encodes");
        let error = expect_error(provider.send(wire, CancellationToken::new()).await);
        let quoted = format!("{error}");
        assert!(quoted.contains('…'), "{quoted}");
        assert!(!quoted.contains("tail"), "the body is cut: {quoted}");
    }

    #[test]
    fn the_endpoint_path_is_joined_before_a_query_or_fragment() {
        for (base, expected) in [
            ("http://host/v1/", "http://host/v1/chat/completions"),
            (
                "http://host/v1/?api-version=1",
                "http://host/v1/chat/completions?api-version=1",
            ),
            (
                "http://host/v1#frag",
                "http://host/v1/chat/completions#frag",
            ),
            (
                "http://host/v1/?api-version=1#frag",
                "http://host/v1/chat/completions?api-version=1#frag",
            ),
        ] {
            let mut endpoint = endpoint(Map::new());
            endpoint.base_url = base.to_owned();
            let provider = ChatCompletions::with_key(&endpoint, "test-model", "sk-test").unwrap();
            assert_eq!(provider.url(), expected, "{base}");
        }
    }

    #[test]
    fn wire_object_keys_keep_their_sorted_order() {
        let mut object = Map::new();
        object.insert("z".to_owned(), json!(1));
        object.insert("a".to_owned(), json!(2));
        assert_eq!(
            serde_json::to_string(&Value::Object(object)).unwrap(),
            r#"{"a":2,"z":1}"#
        );
    }
}
