//! What every built-in provider shares: the deadlines, the event stream, the
//! waits an endpoint asks for, and the removal of credentials from its errors.
//!
//! An API brings a [`Decoder`], which says what its events mean. Everything about
//! the connection is here, so a fix to it reaches every API.

use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

use futures::stream::BoxStream;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, RETRY_AFTER};
use serde_json::Value;
use servo_agent_plugin_sdk::{
    ApiError, EndpointSecrets, Error, ErrorKind, ModelDelta, ProviderError, Result, WireRequest,
};
use tokio_util::sync::CancellationToken;

use super::classify::with_no_credit;

/// How one API's replies are read.
pub(super) trait Decoder: Default + Send + 'static {
    /// The longest one event may be.
    const MAX_EVENT_BYTES: usize = MAX_EVENT_BYTES;

    /// Decode the `data:` payload of one event into `out`. `true` means the reply
    /// is over and nothing after this event is read.
    fn event(&mut self, data: &str, out: &mut Vec<ModelDelta>) -> Result<bool, ProviderError>;

    /// The deltas that end the reply, or an error when the stream never said how
    /// it ended. Called once.
    fn finish(&mut self, out: &mut Vec<ModelDelta>) -> Result<(), ProviderError>;

    /// Decode a whole reply that was not streamed.
    fn body(body: &[u8]) -> Result<Vec<ModelDelta>>;

    /// What the body of a failed response said about itself. An API whose errors
    /// do not carry the codes Servo's rules read adds them here.
    fn api_error(_status: u16, body: &str, secrets: &EndpointSecrets) -> Option<Box<ApiError>> {
        api_error_of(body, secrets)
    }

    /// The kind of failure the API's own type and code name, as [`ErrorKind`]
    /// spells it, or `None` where only the status is left to go by.
    fn error_kind(error_type: Option<&str>, code: Option<&str>) -> Option<&'static str>;

    /// The deltas of an answer the API refused to give, when it says so with the
    /// body of a failed response.
    fn refusal(_body: &str, _secrets: &EndpointSecrets) -> Option<Vec<ModelDelta>> {
        None
    }
}

/// The error for a stream that closed before it said how the reply ended.
pub(super) fn no_ending() -> ProviderError {
    ProviderError::Stream("the reply ended without a completion signal".to_owned())
}

/// `error` with the kind of failure it is stated in it.
///
/// The one place that decides it, so an error inside a stream is the kind it would
/// be as a response. What the API says about itself wins over the status, because
/// a gateway can answer with a status of its own. Quota and context length are left
/// as they are: their codes already say so, and the retry and the meter read those.
fn with_kind(
    mut error: Error,
    named: impl Fn(Option<&str>, Option<&str>) -> Option<&'static str>,
) -> Error {
    with_no_credit(&mut error);
    if error.is_quota() || error.is_context_length() {
        return error;
    }
    let named = named(error.error_type(), error.code());
    let error_type = error.error_type().map(str::to_owned);
    let code = error.code().map(str::to_owned);
    let Error::Status {
        status, api_error, ..
    } = &mut error
    else {
        return error;
    };
    // Only one that says what it did not find: a wrong address is a 404 too.
    let unknown = |word: &str| matches!(word, "model_not_found" | "not_found_error" | "NOT_FOUND");
    let kind = named.or(match *status {
        404 if [&code, &error_type]
            .into_iter()
            .flatten()
            .any(|word| unknown(word)) =>
        {
            Some(ErrorKind::NO_MODEL)
        }
        401 => Some(ErrorKind::INVALID_KEY),
        429 => Some(ErrorKind::RATE_LIMIT),
        400..=499 => Some(ErrorKind::INVALID_REQUEST),
        500..=599 => Some(ErrorKind::SERVER),
        _ => None,
    });
    if let Some(kind) = kind {
        api_error.get_or_insert_default().error_kind = Some(ErrorKind::new(kind));
    }
    error
}

/// `base_url` with `path` on the end of its path, before any query or fragment.
pub(super) fn endpoint_url(base_url: &str, path: &str) -> String {
    let split = base_url.find(['?', '#']).unwrap_or(base_url.len());
    format!(
        "{}{path}{}",
        base_url[..split].trim_end_matches('/'),
        &base_url[split..]
    )
}

/// Send one encoded request and read its reply as deltas.
///
/// `request` carries the URL, the configured headers, and the API's own auth;
/// the media types and the body are added here.
pub(super) async fn send<D: Decoder>(
    request: reqwest::RequestBuilder,
    url: &str,
    wire: WireRequest,
    cancel: CancellationToken,
    secrets: &EndpointSecrets,
    timeouts: Timeouts,
) -> Result<BoxStream<'static, Result<ModelDelta>>> {
    let stream = wire
        .declared_stream()
        .unwrap_or_else(|| streams(&wire.body));
    let deadline = (!stream).then(|| tokio::time::Instant::now() + timeouts.request);
    let request = request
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
    // The headers of a whole reply come when the model is done with it.
    let limit = if stream {
        timeouts.first_byte
    } else {
        timeouts.request
    };
    let response = headers(request, url, &cancel, secrets, limit).await?;
    let status = response.status();
    let retry_after_ms = retry_after_ms(response.headers(), jiff::Timestamp::now());
    if !status.is_success() {
        let (body, _) = read_body(
            response,
            &cancel,
            secrets,
            body_timeout(deadline, timeouts.request),
            ERROR_READ_BYTES,
        )
        .await?;
        let raw = String::from_utf8_lossy(&body);
        if let Some(deltas) = D::refusal(&raw, secrets) {
            return Ok(Box::pin(futures::stream::iter(deltas.into_iter().map(Ok))));
        }
        return Err(status_error::<D>(
            status.as_u16(),
            retry_after_ms,
            &raw,
            url,
            secrets,
        ));
    }
    if !stream {
        let body = read_body(
            response,
            &cancel,
            secrets,
            body_timeout(deadline, timeouts.request),
            MAX_BODY_BYTES,
        )
        .await?;
        let body = whole(body, url, secrets)?;
        let deltas = D::body(&body)
            .map_err(|error| redact_error(with_kind(error, D::error_kind), secrets))?;
        return Ok(Box::pin(futures::stream::iter(deltas.into_iter().map(Ok)))
            as BoxStream<'static, Result<ModelDelta>>);
    }
    Ok(Box::pin(futures::stream::unfold(
        Events::<D>::new(response, cancel, secrets.clone(), timeouts.stream_idle),
        |mut events| async move {
            let item = events.next().await;
            item.map(|item| (item, events))
        },
    )))
}

/// Send `request` and wait for the headers of its response.
async fn headers(
    request: reqwest::RequestBuilder,
    url: &str,
    cancel: &CancellationToken,
    secrets: &EndpointSecrets,
    limit: Duration,
) -> Result<reqwest::Response> {
    tokio::select! {
        biased;
        () = cancel.cancelled() => Err(cancelled()),
        response = tokio::time::timeout(limit, request.send()) => match response {
            Ok(response) => response.map_err(|error| transport(error, url, secrets)),
            Err(_) => Err(ProviderError::Timeout(format!(
                "the endpoint sent no response headers within {}",
                duration_label(limit)
            ))
            .into()),
        },
    }
}

/// The error for a response with a failure status and the body `raw`.
fn failed(
    status: u16,
    url: &str,
    raw: &str,
    retry_after_ms: Option<u64>,
    api_error: Option<Box<ApiError>>,
    secrets: &EndpointSecrets,
) -> Error {
    // A status alone does not say which URL earned it, and a 404 is
    // almost always the URL. Name it here, where it is known.
    let url = secrets.scrub(&servo_agent_plugin_sdk::redacted_url(url));
    let parsed = serde_json::from_str::<Value>(raw).ok();
    let detail = parsed
        .as_ref()
        .and_then(|body| body.get("error")?.get("message")?.as_str())
        .map_or_else(
            || error_excerpt(raw, secrets),
            |message| error_excerpt(message, secrets),
        );
    Error::Status {
        status,
        message: match detail.trim() {
            "" => url,
            detail => format!("{url}: {detail}"),
        },
        retry_after_ms,
        api_error,
    }
}

/// Send a JSON body and read the whole JSON answer, for an API that streams nothing.
pub(super) async fn exchange(
    request: reqwest::RequestBuilder,
    url: &str,
    body: Vec<u8>,
    cancel: &CancellationToken,
    secrets: &EndpointSecrets,
    limit: Duration,
) -> Result<Vec<u8>> {
    let deadline = tokio::time::Instant::now() + limit;
    let request = request
        .header("content-type", "application/json")
        .header("accept", "application/json")
        .body(body);
    let response = headers(request, url, cancel, secrets, limit).await?;
    let status = response.status();
    let retry_after_ms = retry_after_ms(response.headers(), jiff::Timestamp::now());
    let cap = if status.is_success() {
        MAX_BODY_BYTES
    } else {
        ERROR_READ_BYTES
    };
    let body = read_body(
        response,
        cancel,
        secrets,
        body_timeout(Some(deadline), limit),
        cap,
    )
    .await?;
    if status.is_success() {
        return whole(body, url, secrets);
    }
    let (body, _) = body;
    let raw = String::from_utf8_lossy(&body);
    let api_error = api_error_of(&raw, secrets);
    let error = failed(
        status.as_u16(),
        url,
        &raw,
        retry_after_ms,
        api_error,
        secrets,
    );
    Err(with_kind(error, |_, _| None))
}

/// The error for a response with a failure `status`, whose body is `raw`.
pub(super) fn status_error<D: Decoder>(
    status: u16,
    retry_after_ms: Option<u64>,
    raw: &str,
    url: &str,
    secrets: &EndpointSecrets,
) -> Error {
    // From the body as sent: redacting it as text can break its JSON.
    let api_error = D::api_error(status, raw, secrets);
    let error = failed(status, url, raw, retry_after_ms, api_error, secrets);
    with_kind(error, D::error_kind)
}

/// One streamed reply, read an event at a time.
struct Events<D> {
    body: reqwest::Response,
    cancel: CancellationToken,
    secrets: EndpointSecrets,
    idle: Duration,
    buffer: Vec<u8>,
    /// How many bytes the stream has sent.
    received: usize,
    ready: VecDeque<Result<ModelDelta>>,
    decoder: D,
    /// Set once a delta has been handed out. A failure after that is not
    /// retryable: the transcript already holds text a retry would repeat.
    started: bool,
    done: bool,
    /// Set once the ending has been asked for, so nothing produces it twice.
    finished: bool,
    /// Set once an error has been handed out, so the end of the stream does not
    /// report a failure the reader has already been told about.
    failed: bool,
    /// Set until the first bytes of the stream have been looked at for a
    /// byte-order mark. A mark left in front of the first field name is a field
    /// name, so the event it opens is dropped as unread.
    pristine: bool,
    form: Form,
}

/// What a successful answer to a request for a stream turned out to be. Endpoints that
/// ignore `stream`, or report an error with the status 200, answer with something else.
#[derive(Debug, PartialEq, Eq)]
enum Form {
    /// Nothing but blanks and comments has arrived.
    Unknown,
    /// A stream of events.
    Events,
    /// One JSON value: the whole reply, or an error.
    Json,
    /// Neither, such as the page of a proxy, with how it begins.
    Other(String),
}

impl<D: Decoder> Events<D> {
    fn new(
        response: reqwest::Response,
        cancel: CancellationToken,
        secrets: EndpointSecrets,
        idle: Duration,
    ) -> Self {
        Self {
            body: response,
            cancel,
            secrets,
            idle,
            buffer: Vec::new(),
            received: 0,
            ready: VecDeque::new(),
            decoder: D::default(),
            started: false,
            done: false,
            finished: false,
            failed: false,
            pristine: true,
            form: Form::Unknown,
        }
    }

    async fn next(&mut self) -> Option<Result<ModelDelta>> {
        loop {
            if let Some(item) = self.ready.pop_front() {
                self.started |= is_said(&item);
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
                    if self.form == Form::Json {
                        self.whole(&leftover);
                    } else if is_cut_off(&leftover) {
                        self.fail(no_ending());
                    } else if !leftover.is_empty() {
                        self.event(&leftover);
                    }
                    if !self.finished && !self.failed {
                        self.finish();
                    }
                }
                Ok(Some(chunk)) => {
                    self.received = self.received.saturating_add(chunk.len());
                    if self.received > MAX_STREAM_BYTES {
                        self.done = true;
                        self.fail(ProviderError::Decode(format!(
                            "the reply stream sent more than {MAX_STREAM_BYTES} bytes"
                        )));
                        continue;
                    }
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
        if self.form == Form::Unknown {
            let first = self.buffer.iter().find(|byte| !byte.is_ascii_whitespace());
            if matches!(first, Some(b'{' | b'[')) {
                self.form = Form::Json;
            }
        }
        if self.form == Form::Json {
            if self.buffer.len() > MAX_BODY_BYTES {
                self.done = true;
                self.fail(ProviderError::Decode(format!(
                    "the reply is longer than {MAX_BODY_BYTES} bytes"
                )));
            }
            return;
        }
        while let Some(end) = event_end(&self.buffer) {
            let event = self.buffer.drain(..end).collect::<Vec<_>>();
            if event.len() > D::MAX_EVENT_BYTES {
                self.done = true;
                self.fail(ProviderError::Stream(format!(
                    "one event is longer than {} bytes",
                    D::MAX_EVENT_BYTES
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
        if self.buffer.len() > D::MAX_EVENT_BYTES {
            self.done = true;
            self.fail(ProviderError::Stream(format!(
                "one event grew past {} bytes without ending",
                D::MAX_EVENT_BYTES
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
            if self.form == Form::Unknown && !has_fields(event) {
                self.form = Form::Other(String::from_utf8_lossy(event).trim().to_owned());
            }
            return;
        };
        self.form = Form::Events;
        let mut deltas = Vec::new();
        let outcome = self.decoder.event(&data, &mut deltas);
        self.ready.extend(deltas.into_iter().map(Ok));
        match outcome {
            Ok(false) => {}
            Ok(true) => {
                self.done = true;
                self.finish();
            }
            Err(error) => {
                self.done = true;
                self.fail(error);
            }
        }
    }

    /// Read an answer that came whole though a stream was asked for.
    fn whole(&mut self, body: &[u8]) {
        self.finished = true;
        match D::body(body) {
            Ok(deltas) => self.ready.extend(deltas.into_iter().map(Ok)),
            Err(Error::Decode(why)) => {
                let said = error_excerpt(&String::from_utf8_lossy(body), &self.secrets);
                self.fail(ProviderError::Decode(format!("{why}: {said}")));
            }
            Err(error) => self.fail(error),
        }
    }

    /// Ask the decoder for the one ending of the reply.
    fn finish(&mut self) {
        self.finished = true;
        if let Form::Other(said) = &self.form {
            let said = error_excerpt(said, &self.secrets);
            self.fail(ProviderError::Decode(format!(
                "the endpoint answered with something other than a reply stream: {said}"
            )));
            return;
        }
        let mut deltas = Vec::new();
        let outcome = self.decoder.finish(&mut deltas);
        self.ready.extend(deltas.into_iter().map(Ok));
        if let Err(error) = outcome {
            self.fail(error);
        }
    }

    /// Hand the reader one failure, and remember that it has been told.
    fn fail(&mut self, error: impl Into<Error>) {
        self.failed = true;
        let error = self.failure(redact_error(
            with_kind(error.into(), D::error_kind),
            &self.secrets,
        ));
        self.ready.push_back(Err(error));
    }

    /// Wrap a failure so a retry cannot repeat text already handed out.
    ///
    /// Text can be queued and not yet drawn when the stream breaks: a read that
    /// carried one whole event and part of a second, or an end of stream after a
    /// chunk that carried text. The retry wrapper decides by kind, so the queue
    /// counts as sent, or a retry would repeat what the screen already has.
    fn failure(&self, error: Error) -> Error {
        if self.started || self.ready.iter().any(is_said) {
            // The retry wrapper decides by kind, and a stream error is retryable
            // by kind because the first byte has not arrived. Here it has.
            Error::Other(format!("the reply broke off: {error}"))
        } else {
            error
        }
    }
}

/// Whether `item` is part of what the model said. What the request used so far is not,
/// and does not keep it from being sent again.
fn is_said(item: &Result<ModelDelta>) -> bool {
    matches!(item, Ok(delta) if !matches!(delta, ModelDelta::Usage(_)))
}

/// How long a whole non-streaming reply may take before the request is abandoned.
///
/// Nothing in the spec pins this yet. It has to be generous: a long answer from a
/// slow model is not a failure, and the user can always cancel.
const REQUEST_TIMEOUT_S: u64 = 600;

/// How long the endpoint has to send the response headers of a stream, which come even when
/// the first token takes a while.
const FIRST_BYTE_TIMEOUT_S: u64 = 120;

/// How long a stream may go without sending another chunk. A slow stream that
/// keeps producing is never cut by a total request deadline.
const STREAM_IDLE_TIMEOUT_S: u64 = 120;

/// Per-request deadlines for a built-in provider.
///
/// The defaults keep a silent endpoint from delaying a turn for ten minutes,
/// while a streaming answer that keeps producing is only bounded between
/// chunks, never in total.
#[derive(Clone, Copy)]
pub(super) struct Timeouts {
    pub(super) request: Duration,
    pub(super) first_byte: Duration,
    pub(super) stream_idle: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            request: Duration::from_secs(REQUEST_TIMEOUT_S),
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

/// How much of the body of a failed response is read. Far more than an API's
/// error says, and the rest of a longer one is left unread.
const ERROR_READ_BYTES: usize = 1 << 20;

/// The longest reply that is read whole, not streamed.
const MAX_BODY_BYTES: usize = 16 << 20;

/// The most one streamed reply may send, framing included. A reply of the longest
/// output a model has, at a kilobyte of framing for each token, is half of this.
const MAX_STREAM_BYTES: usize = 256 << 20;

/// How much of an error body is kept for the transcript.
pub(super) const ERROR_BODY_BYTES: usize = 1_024;

/// How long one unterminated event may grow before the connection is called
/// broken. A stream that never sends a blank line is not a stream.
pub(super) const MAX_EVENT_BYTES: usize = 1 << 20;

/// Turn the configured headers into wire headers once, at startup, so a name or a
/// value the HTTP layer rejects is a config error rather than a failed request.
///
/// Nothing here prints a value: a configured header can be a session token, and
/// the error text ends up in a terminal.
pub(super) fn build_headers(configured: &BTreeMap<String, String>) -> Result<HeaderMap> {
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

/// Read a body up to `cap` bytes, and say whether there was more.
async fn read_body(
    mut response: reqwest::Response,
    cancel: &CancellationToken,
    secrets: &EndpointSecrets,
    limit: Duration,
    cap: usize,
) -> Result<(Vec<u8>, bool)> {
    let read = async move {
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            let room = cap - body.len();
            if chunk.len() > room {
                body.extend_from_slice(&chunk[..room]);
                return Ok((body, true));
            }
            body.extend_from_slice(&chunk);
        }
        Ok::<_, reqwest::Error>((body, false))
    };
    tokio::select! {
        biased;
        () = cancel.cancelled() => Err(cancelled()),
        body = tokio::time::timeout(limit, read) => match body {
            Ok(Ok(body)) => Ok(body),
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

/// The body of a reply, refused when only its start was read.
fn whole((body, cut): (Vec<u8>, bool), url: &str, secrets: &EndpointSecrets) -> Result<Vec<u8>> {
    if cut {
        return Err(ProviderError::Decode(format!(
            "the reply from {} is longer than {MAX_BODY_BYTES} bytes",
            secrets.scrub(&servo_agent_plugin_sdk::redacted_url(url))
        ))
        .into());
    }
    Ok(body)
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

/// Whether `event` has a line that belongs in an event stream: a comment, a field, or the
/// start of one that was cut off.
fn has_fields(event: &[u8]) -> bool {
    const FIELDS: [&str; 4] = ["data", "event", "id", "retry"];
    let text = String::from_utf8_lossy(event);
    let mut lines = text
        .split(['\r', '\n'])
        .filter(|line| !line.trim().is_empty())
        .peekable();
    lines.peek().is_none()
        || lines.any(|line| match line.split_once(':') {
            Some((name, _)) => name.is_empty() || FIELDS.contains(&name),
            None => FIELDS.iter().any(|field| field.starts_with(line)),
        })
}

/// Whether `event`, which the stream ended in without a blank line, stops in the middle of
/// its payload.
fn is_cut_off(event: &[u8]) -> bool {
    data_of(event).is_some_and(|data| {
        data.trim() != "[DONE]" && serde_json::from_str::<serde::de::IgnoredAny>(&data).is_err()
    })
}

fn cancelled() -> Error {
    Error::Other("request cancelled".to_owned())
}

/// The most characters kept of a name or code an endpoint reports.
const MAX_LABEL_CHARS: usize = 256;

/// A name or code an endpoint reports, fit to be printed and logged: without
/// control characters, which a terminal would act on, or bidirectional controls,
/// which it would reorder the line around, and no longer than
/// [`MAX_LABEL_CHARS`].
pub(super) fn label(text: &str) -> String {
    printable(text).take(MAX_LABEL_CHARS).collect()
}

/// `text` without the control and bidirectional characters.
fn printable(text: &str) -> impl Iterator<Item = char> {
    text.chars()
        .filter(|c| !c.is_control() && !is_bidi_control(*c))
}

/// Unicode's `Bidi_Control` set. These are format characters, so
/// [`char::is_control`] does not cover them.
fn is_bidi_control(c: char) -> bool {
    matches!(
        c,
        '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
    )
}

/// Map a transport failure onto the kind the retry wrapper understands. The words
/// are the client's and not the endpoint's, so `url`, the one the request was sent
/// to, is named as a status failure names it.
pub(super) fn transport(error: reqwest::Error, url: &str, secrets: &EndpointSecrets) -> Error {
    let error = error.without_url();
    let text = format!(
        "{} for url ({})",
        redact_error_text(secrets, &error.to_string()),
        secrets.scrub(&servo_agent_plugin_sdk::redacted_url(url))
    );
    // First, because a connection that was not made in time is both, and nothing was sent.
    if error.is_connect() {
        ProviderError::Connect(text).into()
    } else if error.is_timeout() {
        ProviderError::Timeout(text).into()
    } else if error.is_request() || error.is_body() || error.is_decode() {
        // The endpoint was reached. A connection that drops before the response headers
        // is a failed request, and one that drops after them is a failed body.
        ProviderError::Stream(text).into()
    } else {
        Error::Other(text)
    }
}

/// How long the endpoint asked to wait, in milliseconds, measured at `now`.
///
/// Endpoints say it three ways, and the most precise wins: `retry-after-ms`
/// (OpenAI and Azure send it, and rounding a 200 ms hint up to a second would
/// only slow the retry), then `Retry-After` in whole seconds, then `Retry-After`
/// as an HTTP date. The date is measured against `now`, which the caller passes
/// in so a test names the clock instead of racing it; one already past is a wait
/// of zero, not a refusal to wait. A header that is not a wait at all, or a
/// negative one, is skipped, and with nothing left the backoff paces the retry.
/// Only the IMF-fixdate form of the date is read: it is the one HTTP requires
/// servers to send, and jiff reads neither obsolete form for free.
///
/// A value too large for the arithmetic saturates rather than wraps. The retry
/// wrapper clamps whatever this says to its own ceiling, so a hostile or broken
/// hint costs one maximum wait and no more.
pub(super) fn retry_after_ms(headers: &HeaderMap, now: jiff::Timestamp) -> Option<u64> {
    let text = |name: &str| headers.get(name)?.to_str().ok().map(str::trim);
    text(RETRY_AFTER_MS)
        .and_then(milliseconds)
        .or_else(|| text(RETRY_AFTER.as_str()).and_then(|value| seconds_or_date(value, now)))
}

/// The header OpenAI-compatible endpoints use for a wait finer than a second.
const RETRY_AFTER_MS: &str = "retry-after-ms";

/// A count of milliseconds written as digits with an optional fraction, rounded
/// up. Floats are not involved: `1e3`, `inf`, a sign, and `.5` are not waits.
fn milliseconds(value: &str) -> Option<u64> {
    let (whole, fraction) = value.split_once('.').unwrap_or((value, ""));
    let digits = |text: &str| text.bytes().all(|byte| byte.is_ascii_digit());
    if whole.is_empty()
        || !digits(whole)
        || !digits(fraction)
        || (fraction.is_empty() && value.contains('.'))
    {
        return None;
    }
    // Digits that overflow a `u64` are a number too big to wait, not a bad one.
    let whole = whole.parse::<u64>().unwrap_or(u64::MAX);
    let rounds_up = fraction.bytes().any(|byte| byte != b'0');
    Some(whole.saturating_add(u64::from(rounds_up)))
}

/// `Retry-After` as whole seconds, else as an HTTP date measured at `now`.
fn seconds_or_date(value: &str, now: jiff::Timestamp) -> Option<u64> {
    if !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()) {
        let seconds = value.parse::<u64>().unwrap_or(u64::MAX);
        return Some(seconds.saturating_mul(1_000));
    }
    let date = jiff::fmt::rfc2822::DateTimeParser::new()
        .parse_timestamp(value)
        .ok()?;
    let wait = date.duration_since(now).as_millis();
    Some(u64::try_from(wait.max(0)).unwrap_or(u64::MAX))
}

/// What an endpoint's error body said about itself, each field redacted and then
/// made fit to print.
///
/// The envelope is `{"error": {"type", "code", "param", "message"}}`. Reading is
/// tolerant because endpoints are not uniform: `code` is a string at OpenAI and a
/// number at others, and a gateway's error page is not JSON at all. Anything
/// that is not that shape, or says none of the three fields, is `None` and the
/// failure keeps only its message, as it always did.
///
/// The message is never read for a code. Two phrases that mean "too long" or "no
/// quota" are not a contract, and a wrong guess here would stop a retry that
/// should have happened.
pub(super) fn api_error_of(body: &str, secrets: &EndpointSecrets) -> Option<Box<ApiError>> {
    let value: Value = serde_json::from_str(body).ok()?;
    let error = value.get("error")?.as_object()?;
    // The unprintable characters go before the redaction looks, so one cannot
    // split the key and then be stripped out of it.
    let clean = |text: &str| {
        let text: String = printable(text).collect();
        Some(label(&redact_error_text(secrets, &text))).filter(|text| !text.is_empty())
    };
    let field = |name: &str| match error.get(name)? {
        Value::String(text) => clean(text),
        Value::Number(number) if name == "code" => clean(&number.to_string()),
        _ => None,
    };
    let (kind, code, param) = (field("type"), field("code"), field("param"));
    if kind.is_none() && code.is_none() && param.is_none() {
        return None;
    }
    let mut api_error = ApiError::default();
    api_error.kind = kind;
    api_error.code = code;
    api_error.param = param;
    Some(Box::new(api_error))
}

/// Remove the endpoint's credentials and shared credential patterns from text
/// an endpoint sent back, and cut its links to their hosts, before it reaches the
/// transcript or a terminal.
pub(super) fn redact_error_text(secrets: &EndpointSecrets, text: &str) -> String {
    // Control characters go before the redaction looks, as they do for the
    // envelope's other fields. Lines and tabs stay.
    let text: String = text
        .chars()
        .filter(|c| matches!(c, '\n' | '\t') || (!c.is_control() && !is_bidi_control(*c)))
        .collect();
    secrets.scrub(&crate::redact::endpoint_text(secrets.values(), &text))
}

/// Redact every error string while keeping the variant, status, and pacing.
pub(super) fn redact_error(error: Error, secrets: &EndpointSecrets) -> Error {
    clean_error(error, |text| redact_error_text(secrets, text))
}

/// Replace every string of an error with what `clean` makes of it, while keeping the
/// variant, status, and pacing.
pub(super) fn clean_error(error: Error, clean: impl Fn(&str) -> String) -> Error {
    match error {
        Error::Connect(text) => Error::Connect(clean(&text)),
        Error::Timeout(text) => Error::Timeout(clean(&text)),
        Error::Status {
            status,
            message,
            retry_after_ms,
            api_error,
        } => Error::Status {
            status,
            message: clean(&message),
            retry_after_ms,
            // Edited in place because the type is non-exhaustive: it cannot
            // be rebuilt from outside its crate.
            api_error: api_error.map(|mut api_error| {
                api_error.kind = api_error.kind.map(|text| clean(&text));
                api_error.code = api_error.code.map(|text| clean(&text));
                api_error.param = api_error.param.map(|text| clean(&text));
                api_error
            }),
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
        Error::Hinted { problem, hint } => Error::Hinted {
            problem: clean(&problem),
            hint: clean(&hint),
        },
        _ => error,
    }
}

/// The start of what an endpoint said went wrong, without its credentials.
pub(super) fn error_excerpt(text: &str, secrets: &EndpointSecrets) -> String {
    excerpt(redact_error_text(secrets, text).as_bytes())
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
