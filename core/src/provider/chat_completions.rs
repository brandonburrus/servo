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
use servo_agent_sdk::{Error, Provider, ProviderError, Result};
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
                    return Err(ProviderError::Timeout(format!(
                        "the endpoint sent no response headers within {}",
                        duration_label(self.timeouts.first_byte)
                    ))
                    .into());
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
            return Err(ProviderError::Status {
                status: status.as_u16(),
                message: match detail {
                    "" => url,
                    detail => format!("{url}: {detail}"),
                },
                retry_after_ms,
                error_type: parsed.as_ref().and_then(|error| error.error_type.clone()),
                code: parsed.as_ref().and_then(|error| error.code.clone()),
                param: parsed.as_ref().and_then(|error| error.param.clone()),
            }
            .into());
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
            Ok(Err(error)) => Err(ProviderError::Stream(redact_error_text(
                secrets,
                &format!("reading the reply body: {error}"),
            ))
            .into()),
            Err(_) => Err(ProviderError::Timeout(format!(
                "reading the reply body took longer than {}",
                duration_label(limit)
            ))
            .into()),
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
                        self.fail(ProviderError::Timeout(format!(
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
                            self.fail(ProviderError::Stream(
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
                    self.fail(ProviderError::Stream(format!(
                        "reading the reply stream: {error}"
                    )));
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
                self.fail(ProviderError::Stream(format!(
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
            self.fail(ProviderError::Stream(format!(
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
                self.fail(ProviderError::Stream(
                    "the reply ended without a completion signal".to_owned(),
                ));
            }
            return;
        }
        let chunk: Chunk = match serde_json::from_str(&data) {
            Ok(chunk) => chunk,
            Err(error) => {
                self.done = true;
                self.fail(ProviderError::Decode(format!(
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
                self.ready.push_back(Ok(ModelDelta::Reasoning {
                    text: thought,
                    opaque: None,
                }));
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
                                opaque: None,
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
                                opaque: None,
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
    fn fail(&mut self, error: impl Into<Error>) {
        self.failed = true;
        let error = self.failure(redact_error(error.into(), &self.secrets));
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
pub(crate) fn event_end(buffer: &[u8]) -> Option<usize> {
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
pub(crate) fn data_of(event: &[u8]) -> Option<String> {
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
        ProviderError::Timeout(text).into()
    } else if error.is_connect() {
        ProviderError::Connect(text).into()
    } else if error.is_body() || error.is_decode() {
        ProviderError::Stream(text).into()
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
        Error::Plugin {
            plugin,
            point,
            message,
        } => Error::Plugin {
            plugin,
            point: point.map(|point| clean(&point)),
            message: clean(&message),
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
        Error::from(ProviderError::Decode(format!(
            "the reply is not chat_completions json: {error}"
        )))
    })?;
    if let Some(error) = envelope.error {
        return Err(in_band_error(error).into());
    }
    let Some(choice) = envelope.choices.into_iter().next() else {
        return Err(ProviderError::Decode("the reply carried no choices".to_owned()).into());
    };
    let mut deltas = Vec::new();
    if let Some(thought) = choice
        .message
        .reasoning_content
        .filter(|text| !text.is_empty())
    {
        deltas.push(ModelDelta::Reasoning {
            text: thought,
            opaque: None,
        });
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
            opaque: None,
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
            opaque: None,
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
fn in_band_error(error: WireError) -> ProviderError {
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
            return ProviderError::Decode(format!(
                "the endpoint reported an error: {}",
                error.message.as_deref().unwrap_or("no detail")
            ));
        }
    };
    ProviderError::Status {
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
    completion_tokens_details: Option<CompletionDetails>,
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

#[derive(Deserialize)]
struct CompletionDetails {
    #[serde(default)]
    reasoning_tokens: Option<u64>,
}

impl WireUsage {
    fn into_usage(self) -> Usage {
        let details = self.prompt_tokens_details;
        Usage::new(
            self.prompt_tokens,
            self.completion_tokens,
            details
                .as_ref()
                .and_then(|details| details.cached_tokens)
                .or(self.prompt_cache_hit_tokens),
            details
                .and_then(|details| details.cache_write_tokens)
                .or(self.cache_creation_input_tokens),
        )
        .with_reasoning_tokens(
            self.completion_tokens_details
                .and_then(|details| details.reasoning_tokens),
        )
    }
}

#[cfg(test)]
mod tests;
