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

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use futures::stream::BoxStream;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, RETRY_AFTER};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use servo_agent_sdk::{
    ApiError, BlobRef, CallId, ContentPart, Dialect, FinishReason, Media, Message, ModelDelta,
    ModelRequest, ReasoningEcho, ReasoningField, ServedBy, SystemRole, ToolCall, Usage,
    WireRequest,
};
use servo_agent_sdk::{Error, Provider, Result};
use tokio_util::sync::CancellationToken;

use crate::config::{DEFAULT_API, Endpoint, KeySource};
use crate::redact::Redactions;

/// Bumped whenever the bytes `encode` produces would change.
pub(crate) const ENCODER_VERSION: u32 = 4;

/// How long a whole non-streaming reply may take before the request is abandoned.
///
/// Nothing in the spec pins this yet. It has to be generous: a long answer from a
/// slow model is not a failure, and the user can always cancel.
const REQUEST_TIMEOUT_S: u64 = 600;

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
    client: reqwest::Client,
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
        refuse_discarded_answers(&endpoint.extra_body)?;
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(REQUEST_TIMEOUT_S))
            .build()
            .map_err(|error| Error::Other(format!("could not build the http client: {error}")))?;
        Ok(Self {
            base_url: endpoint.base_url.trim_end_matches('/').to_owned(),
            model: model.into(),
            key_source: endpoint.key.clone(),
            api_key: api_key.into(),
            extra_body: endpoint.extra_body.clone(),
            headers,
            client,
        })
    }

    fn url(&self) -> String {
        format!("{}/chat/completions", self.base_url)
    }
}

/// Refuse a body that asks for an answer servo would read past.
///
/// Servo reads one text answer. A request for several answers, log probabilities,
/// audio, or search annotations is paid for and then thrown away, which is worse
/// than a refusal because nothing says it happened. It runs over `extra_body` when
/// the provider is configured and built, and over the merged body of every request
/// about to be sent ([`refuse_unsendable`]), so neither a configured value, a
/// request param, nor a hook can send one. `null` is the knob unset, and `n` of 1
/// or `logprobs` of false asks for nothing extra.
pub(super) fn refuse_discarded_answers(body: &Map<String, Value>) -> Result<()> {
    let set = |key: &str| body.get(key).filter(|value| !value.is_null());
    let refuse = |key: &str, why: String| {
        Err(Error::Invalid(format!(
            "`{key}` {why}; remove `{key}` from the endpoint's extra_body or the request params"
        )))
    };
    if let Some(n) = set("n").and_then(Value::as_f64).filter(|n| *n > 1.0) {
        return refuse(
            "n",
            format!("asks for {n} answers, but servo reads one answer and would discard the rest"),
        );
    }
    if set("logprobs") == Some(&Value::Bool(true)) {
        return refuse(
            "logprobs",
            "adds log probabilities servo does not read, so it would discard them".to_owned(),
        );
    }
    for (key, why) in [
        (
            "top_logprobs",
            "adds log probabilities servo does not read, so it would discard them",
        ),
        (
            "modalities",
            "asks for output other than text, which servo does not read and would discard",
        ),
        (
            "audio",
            "asks for spoken output, which servo does not read and would discard",
        ),
        (
            "web_search_options",
            "adds search citations to the reply, which servo does not read and would discard",
        ),
    ] {
        if set(key).is_some() {
            return refuse(key, why.to_owned());
        }
    }
    Ok(())
}

/// Refuse a request knob whose value the endpoint would reject.
///
/// The knobs a model profile sets ride `params` under their wire names, so a bad
/// value would otherwise reach the endpoint as an opaque 400 on every turn. Only
/// `params` is checked: `extra_body` is the endpoint's own verbatim config, and
/// `null` is a knob unset, as it is for the discarded answers above. The two
/// output limits are checked over the merged body, since the legacy one may come
/// from either place and OpenAI rejects a request that names both.
fn validate_knobs(params: &Map<String, Value>, body: &Map<String, Value>) -> Result<()> {
    let set = |key: &str| params.get(key).filter(|value| !value.is_null());
    let bad = |key: &str, want: &str| {
        Err(Error::Invalid(format!(
            "`{key}` must be {want}; fix `{key}` in the model's request settings"
        )))
    };
    if let Some(value) = set("tool_choice")
        && !is_tool_choice(value)
    {
        return bad(
            "tool_choice",
            "auto, none, required, or an object with a `type` (and `function.name` for a function)",
        );
    }
    if let Some(value) = set("parallel_tool_calls")
        && !value.is_boolean()
    {
        return bad("parallel_tool_calls", "true or false");
    }
    if let Some(value) = set("max_completion_tokens")
        && value.as_u64().is_none_or(|tokens| tokens == 0)
    {
        return bad("max_completion_tokens", "a whole number above zero");
    }
    if let Some(value) = set("seed")
        && !(value.is_i64() || value.is_u64())
    {
        return bad("seed", "a whole number");
    }
    if let Some(value) = set("response_format") {
        validate_response_format(value)?;
    }
    let present = |key: &str| body.get(key).is_some_and(|value| !value.is_null());
    if present("max_tokens") && present("max_completion_tokens") {
        return Err(Error::Invalid(
            "`max_tokens` and `max_completion_tokens` are both set, and the endpoint rejects a \
             request that names both; remove `max_tokens` from the endpoint's extra_body or the \
             request params"
                .to_owned(),
        ));
    }
    Ok(())
}

/// The refusals for a request about to be sent, over the body the endpoint would
/// get. [`encode_body`] does not make them: `servo session inspect request`
/// re-encodes history with it, and a record of what an older build sent has to
/// verify whatever this build would now refuse.
fn refuse_unsendable(extra_body: &Map<String, Value>, params: &Map<String, Value>) -> Result<()> {
    let mut body = extra_body.clone();
    body.extend(params.clone());
    refuse_discarded_answers(&body)?;
    validate_knobs(params, &body)
}

/// A `tool_choice` the endpoint will take: one of the three strings a model
/// profile can set, or an object a `model.request` hook wrote to force one tool
/// or narrow the set. The object's `type` is an open list, so only the function
/// form, which is useless without a name, is read further.
fn is_tool_choice(value: &Value) -> bool {
    match value {
        Value::String(choice) => matches!(choice.as_str(), "auto" | "none" | "required"),
        Value::Object(choice) => {
            let text = |value: Option<&Value>| {
                value
                    .and_then(Value::as_str)
                    .is_some_and(|text| !text.is_empty())
            };
            match choice.get("type").and_then(Value::as_str) {
                Some("function") => text(choice.get("function").and_then(|f| f.get("name"))),
                _ => text(choice.get("type")),
            }
        }
        _ => false,
    }
}

/// A `response_format` the endpoint will take: a `type` it knows, and for
/// `json_schema` the named schema it asks for.
fn validate_response_format(value: &Value) -> Result<()> {
    let bad = |want: &str| {
        Err(Error::Invalid(format!(
            "`response_format` {want}; fix `response_format` in the model's request settings"
        )))
    };
    let Some(kind) = value.get("type").and_then(Value::as_str) else {
        return bad("must be an object with a `type` of text, json_object, or json_schema");
    };
    match kind {
        "text" | "json_object" => Ok(()),
        "json_schema" => {
            let named = value
                .get("json_schema")
                .and_then(|schema| schema.get("name"))
                .and_then(Value::as_str)
                .is_some_and(|name| !name.is_empty());
            if named {
                Ok(())
            } else {
                bad("of type json_schema needs a `json_schema` object with a `name`")
            }
        }
        other => bad(&format!(
            "has an unknown type `{other}`; use text, json_object, or json_schema"
        )),
    }
}

/// Rewrite one serialized tool definition to the form a strict endpoint validates
/// arguments against: `strict` set, no properties beyond the declared ones, and
/// every property required.
///
/// Strict mode has no optional fields, so a property that was optional becomes
/// required but nullable ([`make_nullable`]), which is how the model still says
/// "not given". The rewrite is idempotent and runs on the serialized copy, so the
/// constant the model is documented against stays as it is. Only top-level
/// properties are rewritten; nested objects keep the schema their tool declared.
fn make_strict(tool: &mut Value) {
    let Some(function) = tool.get_mut("function").and_then(Value::as_object_mut) else {
        return;
    };
    function.insert("strict".to_owned(), Value::Bool(true));
    let Some(parameters) = function
        .get_mut("parameters")
        .and_then(Value::as_object_mut)
    else {
        return;
    };
    let required: BTreeSet<String> = parameters
        .get("required")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|name| name.as_str().map(str::to_owned))
        .collect();
    // The map is sorted, so the order of `required` is the same on every run.
    let mut names = Vec::new();
    if let Some(properties) = parameters
        .get_mut("properties")
        .and_then(Value::as_object_mut)
    {
        for (name, property) in properties {
            names.push(Value::String(name.clone()));
            if !required.contains(name) {
                make_nullable(property);
            }
        }
    }
    parameters.insert("required".to_owned(), Value::Array(names));
    parameters.insert("additionalProperties".to_owned(), Value::Bool(false));
}

/// Let `property` be `null`. A value has to satisfy every keyword that restricts
/// it, so each of `type`, `enum`, `anyOf`, and `oneOf` that is present is widened;
/// a schema with none of them already admits `null`.
fn make_nullable(property: &mut Value) {
    let Some(property) = property.as_object_mut() else {
        return;
    };
    match property.get_mut("type") {
        Some(Value::String(kind)) if kind != "null" => {
            let kind = std::mem::take(kind);
            property.insert("type".to_owned(), json!([kind, "null"]));
        }
        Some(Value::Array(kinds)) if !kinds.iter().any(|kind| kind == "null") => {
            kinds.push(json!("null"));
        }
        _ => {}
    }
    if let Some(Value::Array(values)) = property.get_mut("enum")
        && !values.contains(&Value::Null)
    {
        values.push(Value::Null);
    }
    for keyword in ["anyOf", "oneOf"] {
        if let Some(Value::Array(branches)) = property.get_mut(keyword)
            && !branches.iter().any(admits_null)
        {
            branches.push(json!({"type": "null"}));
        }
    }
}

/// Whether a branch already matches `null` by its `type` or `enum`. A second
/// matching branch would break `oneOf`.
fn admits_null(schema: &Value) -> bool {
    let listed = |keyword: &str| schema.get(keyword).and_then(Value::as_array);
    schema.get("type").is_some_and(|kind| kind == "null")
        || listed("type").is_some_and(|kinds| kinds.iter().any(|kind| kind == "null"))
        || listed("enum").is_some_and(|values| values.contains(&Value::Null))
}

/// The body the dialect sends for `req`, from the two things the endpoint adds to
/// every request: the model id on the wire and `extra_body`.
///
/// Separate from [`ChatCompletions`] because encoding needs neither a client nor a
/// key: `servo session inspect request` re-encodes a stored request with this, and a
/// path that reads a log must not have to reach an endpoint to do it.
pub(crate) fn encode_body(
    model: &str,
    extra_body: &Map<String, Value>,
    req: &ModelRequest,
) -> Result<WireRequest> {
    let mut body = extra_body.clone();
    // `params` is the request's own knobs, so they win over what the endpoint
    // configures for every request; the fixed keys below win over both
    // because the encoder, not the config, decides the dialect's shape.
    for (key, value) in &req.params {
        body.insert(key.clone(), value.clone());
    }
    // A `null` asks for no format at all: it is how a summarizer turns off one
    // the endpoint's `extra_body` adds to every request.
    if body.get("response_format").is_some_and(Value::is_null) {
        body.remove("response_format");
    }
    body.insert("model".to_owned(), Value::String(model.to_owned()));
    // The canonical effort wins over `extra_body` and `params` for this key, and
    // an absent one leaves no stale value from either behind.
    match &req.reasoning_effort {
        Some(effort) => {
            body.insert(
                "reasoning_effort".to_owned(),
                Value::String(effort.as_str().to_owned()),
            );
        }
        None => {
            body.remove("reasoning_effort");
        }
    }
    body.insert("messages".to_owned(), Value::Array(wire_messages(req)?));
    // Streaming is the default, because it is what lets a turn show text while
    // the model is still writing it. `params` may turn it off: `--no-stream` is
    // a per-run choice, and the request is where a per-run choice lands.
    let stream = req
        .params
        .get("stream")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    body.insert("stream".to_owned(), Value::Bool(stream));
    if stream {
        // Usage comes in a final chunk with no choices, and only when asked
        // for. A streamed reply without it would lose the token counts the
        // status line and the evals both read.
        body.insert(
            "stream_options".to_owned(),
            json!({ "include_usage": true }),
        );
    } else {
        body.remove("stream_options");
    }
    if !req.tools.is_empty() {
        let tools = req
            .tools
            .iter()
            .map(|tool| {
                let mut tool = serde_json::to_value(tool).map_err(|error| {
                    Error::Invalid(format!("the tool definition is not serializable: {error}"))
                })?;
                if req.dialect.strict_tools {
                    make_strict(&mut tool);
                }
                Ok(tool)
            })
            .collect::<Result<Vec<_>>>()?;
        body.insert("tools".to_owned(), Value::Array(tools));
    }
    let body = serde_json::to_vec(&Value::Object(body))
        .map_err(|error| Error::Invalid(format!("the request body is not json: {error}")))?;
    Ok(WireRequest { body })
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
        refuse_unsendable(&self.extra_body, &req.params)?;
        encode_body(&self.model, &self.extra_body, req)
    }

    async fn send(
        &self,
        wire: WireRequest,
        cancel: CancellationToken,
    ) -> Result<BoxStream<'static, Result<ModelDelta>>> {
        let url = self.url();
        let stream = streams(&wire.body);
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
            response = request.send() => response.map_err(transport)?,
        };
        let status = response.status();
        let retry_after_ms = retry_after_ms(response.headers(), jiff::Timestamp::now());
        if !status.is_success() {
            let body = read_body(response, &cancel).await?;
            // A status alone does not say which URL earned it, and a 404 is
            // almost always the URL. Name it here, where it is known.
            let url = redact_secret_value(&self.api_key, &url);
            let raw = String::from_utf8_lossy(&body);
            let sanitized = redact_error_text(&self.api_key, &raw);
            let detail = excerpt(sanitized.as_bytes());
            let detail = detail.trim();
            return Err(Error::Status {
                status: status.as_u16(),
                message: match detail {
                    "" => url,
                    detail => format!("{url}: {detail}"),
                },
                retry_after_ms,
                // From the body as sent: redacting it as text can break its JSON.
                api_error: api_error_of(&raw, &self.api_key),
            });
        }
        if !stream {
            let body = read_body(response, &cancel).await?;
            let deltas = decode_body(&body).map_err(|error| redact_decode(error, &self.api_key))?;
            return Ok(Box::pin(futures::stream::iter(deltas.into_iter().map(Ok)))
                as BoxStream<'static, Result<ModelDelta>>);
        }
        Ok(Box::pin(futures::stream::unfold(
            Events::new(response, cancel, self.api_key.clone()),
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

async fn read_body(response: reqwest::Response, cancel: &CancellationToken) -> Result<Vec<u8>> {
    tokio::select! {
        biased;
        () = cancel.cancelled() => Err(cancelled()),
        body = response.bytes() => body
            .map(|body| body.to_vec())
            .map_err(|error| Error::Stream(format!("reading the reply body: {error}"))),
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
    api_key: String,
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
    /// Set once a non-empty refusal has been read. The ending is decided when the
    /// stream ends, because whether the reply also made a call is only known then.
    refused: bool,
    /// Who served the reply, gathered across every chunk: the usage chunk after
    /// the ending can be the one that names the model.
    served: ServedBy,
}

impl Events {
    fn new(response: reqwest::Response, cancel: CancellationToken, api_key: String) -> Self {
        Self {
            body: response,
            cancel,
            api_key,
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
                chunk = self.body.chunk() => Some(chunk),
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
                    let error = Error::Stream(format!("reading the reply stream: {error}"));
                    self.fail(error);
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
            self.finish();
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
            self.fail(Error::Decode(format!(
                "the endpoint reported an error: {}",
                error.message.as_deref().unwrap_or("no detail")
            )));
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
                reasoning,
                reasoning_details,
                content,
                refusal,
                tool_calls,
                function_call,
            } = delta;
            // Thought comes before words, and only thinking-mode endpoints send
            // it at all: an endpoint that does not reason leaves the field absent.
            // Fragments of `reasoning_details` go out as they came; the reply joins
            // each to the entry it continues.
            if let Some(thought) = reasoning_delta(
                thought(reasoning_content, reasoning),
                details_of(reasoning_details),
            ) {
                self.ready.push_back(Ok(thought));
            }
            if let Some(text) = content.filter(|text| !text.is_empty()) {
                self.ready.push_back(Ok(ModelDelta::Text { text }));
            }
            // A refusal is the reply's text: it is what the model said instead of
            // answering, and a surface shows it the way it shows any answer.
            if let Some(text) = refusal.filter(|text| !text.is_empty()) {
                self.ending.refused = true;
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
        chunk.served.note_in(&mut self.ending.served);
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
        let refused = self.ending.refused && self.shape.is_none();
        let finish_reason = canonical_finish(self.ending.finish_reason.take(), refused);
        let usage = self.ending.usage.take().map(WireUsage::into_usage);
        if let Some(served) = served_delta(std::mem::take(&mut self.ending.served)) {
            self.ready.push_back(Ok(served));
        }
        self.ready.push_back(Ok(ModelDelta::Finish {
            finish_reason,
            usage: usage.unwrap_or_default(),
        }));
    }

    /// Hand the reader one failure, and remember that it has been told.
    fn fail(&mut self, error: Error) {
        self.failed = true;
        let error = self.failure(redact_decode(error, &self.api_key));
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

/// The most characters kept of a name or code an endpoint reports.
const MAX_LABEL_CHARS: usize = 256;

/// A name or code an endpoint reports, fit to be printed and logged: without
/// control characters, which a terminal would act on, or bidirectional controls,
/// which it would reorder the line around, and no longer than
/// [`MAX_LABEL_CHARS`].
fn label(text: &str) -> String {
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

/// Translate the endpoint's ending into servo's vocabulary.
///
/// The deprecated `function_call` ending becomes `tool_calls`. A reply that only
/// refused (`refused`: it said so and made no call) ends as a `refusal` where the
/// endpoint said `stop`, because endpoints report a refusal as an ordinary stop
/// and the loop would otherwise see an empty reply that finished normally. Any
/// other ending is passed through as the endpoint wrote it, because the set is
/// open: a refusal cut off by `length` or `content_filter` is that ending.
fn canonical_finish(reason: Option<String>, refused: bool) -> FinishReason {
    match reason.map(|reason| label(&reason)) {
        None if refused => FinishReason::new(FinishReason::REFUSAL),
        None => FinishReason::new(FinishReason::STOP),
        Some(reason) if reason == FUNCTION_CALL_FINISH => {
            FinishReason::new(FinishReason::TOOL_CALLS)
        }
        Some(reason) if refused && reason == FinishReason::STOP => {
            FinishReason::new(FinishReason::REFUSAL)
        }
        Some(reason) => FinishReason::new(reason),
    }
}

/// Map a transport failure onto the kind the retry wrapper understands.
fn transport(error: reqwest::Error) -> Error {
    if error.is_timeout() {
        Error::Timeout(error.to_string())
    } else if error.is_connect() {
        Error::Connect(error.to_string())
    } else if error.is_body() || error.is_decode() {
        Error::Stream(error.to_string())
    } else {
        Error::Other(error.to_string())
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
fn retry_after_ms(headers: &HeaderMap, now: jiff::Timestamp) -> Option<u64> {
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
fn api_error_of(body: &str, api_key: &str) -> Option<Box<ApiError>> {
    let value: Value = serde_json::from_str(body).ok()?;
    let error = value.get("error")?.as_object()?;
    // The unprintable characters go before the redaction looks, so one cannot
    // split the key and then be stripped out of it.
    let clean = |text: &str| {
        let text: String = printable(text).collect();
        Some(label(&redact_error_text(api_key, &text))).filter(|text| !text.is_empty())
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

/// Remove the resolved key and credential patterns from text an endpoint sent
/// back, before it reaches the transcript or a terminal.
fn redact_error_text(api_key: &str, text: &str) -> String {
    Redactions::from_values(vec![api_key.to_owned()]).sanitize(text)
}

/// Remove only the resolved key from text whose shape must be kept, such as the
/// endpoint URL a status error names.
fn redact_secret_value(api_key: &str, text: &str) -> String {
    if api_key.is_empty() {
        return text.to_owned();
    }
    text.replace(api_key, crate::redact::REDACTED)
}

/// Redact a decode failure's message, which may quote an endpoint's error body.
fn redact_decode(error: Error, api_key: &str) -> Error {
    match error {
        Error::Decode(message) => Error::Decode(redact_error_text(api_key, &message)),
        other => other,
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

/// The most breakpoints a request may carry: Anthropic's documented limit. The
/// placement below uses at most three, one under it.
const MAX_CACHE_MARKERS: usize = 4;

/// Where a marked request carries its cache breakpoints, as indexes into the wire
/// messages (the system message is 0, `req.messages[i]` is `i + 1`).
///
/// A request is the previous one with more after it, so the previous request ended
/// at the message just before the newest assistant message, and that is where its
/// own last breakpoint sat: marking it again is what lets the provider find the
/// entry it wrote last time. The system message keeps the prefix that never moves,
/// and the last message is where the next request will read from. Assistant
/// messages are never marked, so a request whose neighbour is one (after a drop)
/// carries one breakpoint fewer rather than a wrong one.
fn cache_breakpoints(req: &ModelRequest) -> BTreeSet<usize> {
    let mut at = BTreeSet::from([0, req.messages.len()]);
    if let Some(newest) = req
        .messages
        .iter()
        .rposition(|message| matches!(message, Message::Assistant { .. }))
    {
        at.insert(newest);
    }
    at.retain(|&index| index == 0 || !matches!(req.messages[index - 1], Message::Assistant { .. }));
    debug_assert!(at.len() <= MAX_CACHE_MARKERS);
    at
}

/// The `cache_control` value a breakpoint carries.
fn cache_control() -> Value {
    json!({ "type": "ephemeral" })
}

/// One text part, marked as a breakpoint when asked. An empty part is never
/// marked: a provider refuses a breakpoint with nothing to cache.
fn text_part(text: &str, marked: bool) -> Value {
    let mut part = Map::from_iter([
        ("type".to_owned(), json!("text")),
        ("text".to_owned(), json!(text)),
    ]);
    if marked && !text.is_empty() {
        part.insert("cache_control".to_owned(), cache_control());
    }
    Value::Object(part)
}

fn wire_messages(req: &ModelRequest) -> Result<Vec<Value>> {
    let breakpoints = req.cache_markers.then(|| cache_breakpoints(req));
    // `None` is the plain encoding. `Some` is the marked one, where every
    // system, user, developer, and tool message is a list of text parts,
    // whether or not it carries a breakpoint, so a breakpoint that moves on
    // changes one key and not the shape of the message.
    let marking = |index: usize| {
        breakpoints
            .as_ref()
            .map(|breakpoints| breakpoints.contains(&index))
    };
    let role = match req.dialect.system_role {
        SystemRole::System => "system",
        SystemRole::Developer => "developer",
    };
    let mut messages = Vec::with_capacity(req.messages.len() + 1);
    messages.push(match marking(0) {
        None => json!({ "role": role, "content": req.system_prompt }),
        Some(marked) => {
            json!({ "role": role, "content": [text_part(&req.system_prompt, marked)] })
        }
    });
    for (index, message) in req.messages.iter().enumerate() {
        messages.push(wire_message(
            message,
            marking(index + 1),
            &req.media,
            req.dialect,
        )?);
    }
    Ok(messages)
}

fn wire_message(
    message: &Message,
    marking: Option<bool>,
    media: &Media,
    dialect: Dialect,
) -> Result<Value> {
    let mut wire = match message {
        // A one-part text message goes over as the plain string, the form every
        // implementation of this dialect accepts.
        Message::User { content, .. } => match (content.as_slice(), marking) {
            ([ContentPart::Text { text }], None) => json!({ "role": "user", "content": text }),
            (parts, marking) => {
                let mut parts = parts
                    .iter()
                    .map(|part| wire_part(part, media))
                    .collect::<Result<Vec<_>>>()?;
                // The breakpoint goes on the text the person wrote, which is last:
                // a file ahead of it is not text and takes none.
                if marking == Some(true)
                    && let Some(Value::Object(last)) = parts.last_mut()
                    && last
                        .get("text")
                        .and_then(Value::as_str)
                        .is_some_and(|text| !text.is_empty())
                {
                    last.insert("cache_control".to_owned(), cache_control());
                }
                json!({ "role": "user", "content": parts })
            }
        },
        Message::Developer { content } => json!({
            "role": "developer",
            "content": match marking {
                None => json!(content),
                Some(marked) => json!([text_part(content, marked)]),
            },
        }),
        Message::Assistant {
            content,
            tool_calls,
            reasoning,
            reasoning_details,
            reasoning_field,
            ..
        } => {
            let mut object = Map::new();
            object.insert("role".to_owned(), json!("assistant"));
            object.insert(
                "content".to_owned(),
                if content.is_empty() {
                    Value::Null
                } else {
                    Value::String(content.clone())
                },
            );
            // Thinking-mode endpoints reject a request that carries tools and
            // drops the reasoning of an earlier turn, so what the model thought
            // has to go back with it, in the shape the endpoint reads. Absent
            // stays absent: an endpoint that never reasons must not see the
            // field at all, or the same transcript encodes differently than it
            // did before.
            match dialect.reasoning_echo {
                // Nothing names a shape, so a thought goes back only where it came
                // from: an endpoint that answered under `reasoning` was never sent
                // it, and a strict one rejects a field it does not know.
                ReasoningEcho::Undeclared => {
                    if let Some(reasoning) = reasoning
                        && reasoning_field.is_none()
                    {
                        object.insert("reasoning_content".to_owned(), json!(reasoning));
                    }
                }
                ReasoningEcho::ReasoningContent => {
                    if let Some(reasoning) = reasoning {
                        object.insert("reasoning_content".to_owned(), json!(reasoning));
                    }
                }
                ReasoningEcho::Reasoning => {
                    if let Some(reasoning) = reasoning {
                        object.insert("reasoning".to_owned(), json!(reasoning));
                    }
                }
                // The entries go back exactly as the endpoint sent them. With
                // none stored nothing is sent: details rebuilt from the text
                // would be a guess the endpoint can reject.
                ReasoningEcho::ReasoningDetails => {
                    if let Some(details) = reasoning_details {
                        object.insert("reasoning_details".to_owned(), json!(details));
                    }
                }
                ReasoningEcho::None => {}
            }
            if !tool_calls.is_empty() {
                object.insert(
                    "tool_calls".to_owned(),
                    Value::Array(tool_calls.iter().map(wire_tool_call).collect()),
                );
            }
            Value::Object(object)
        }
        Message::Tool {
            tool_call_id,
            content,
        } => json!({
            "role": "tool",
            "tool_call_id": &tool_call_id,
            "content": match marking {
                None => json!(content),
                Some(marked) => json!([text_part(content, marked)]),
            },
        }),
    };
    // `name` is on user and assistant messages only: `Message::name` is `None` for
    // a tool message, and a blank name counts as absent, so an unnamed message
    // adds no key and encodes as it always did.
    if let (Some(name), Value::Object(object)) = (message.name(), &mut wire) {
        object.insert("name".to_owned(), json!(name));
    }
    Ok(wire)
}

fn wire_part(part: &ContentPart, media: &Media) -> Result<Value> {
    match part {
        ContentPart::Text { text } => Ok(json!({ "type": "text", "text": text })),
        ContentPart::Image {
            media_type, blob, ..
        } => Ok(json!({
            "type": "image_url",
            "image_url": { "url": data_url(media_type, attached(media, blob)?) },
        })),
        // The dialect's `file` part takes a PDF and nothing else, so another kind
        // of document is refused here instead of sent to be refused there.
        ContentPart::Document {
            media_type,
            blob,
            name,
        } if media_type == "application/pdf" => Ok(json!({
            "type": "file",
            "file": { "filename": name, "file_data": data_url(media_type, attached(media, blob)?) },
        })),
        ContentPart::Document { media_type, .. } => Err(Error::Invalid(format!(
            "{media_type} documents are not supported by this encoder; it sends application/pdf only"
        ))),
        // `input_audio` takes the bytes and a format word, not a media type, and
        // knows two formats. Any other recording is refused here, naming what it
        // was, instead of sent to be refused there.
        ContentPart::Audio {
            media_type, blob, ..
        } => {
            let format = match media_type.as_str() {
                "audio/wav" | "audio/x-wav" => "wav",
                "audio/mpeg" | "audio/mp3" => "mp3",
                other => {
                    return Err(Error::Invalid(format!(
                        "`{other}` audio is not supported by this encoder; it sends wav and mp3 only"
                    )));
                }
            };
            Ok(json!({
                "type": "input_audio",
                "input_audio": { "data": BASE64.encode(attached(media, blob)?), "format": format },
            }))
        }
        _ => Err(Error::Invalid(
            "this kind of content is not supported by this encoder".to_owned(),
        )),
    }
}

/// The bytes the host supplied for an attachment. A request cites a blob the host
/// did not load only when something other than the loop built it, and sending the
/// reference itself would hand the endpoint text it cannot read as an image.
fn attached<'a>(media: &'a Media, blob: &BlobRef) -> Result<&'a [u8]> {
    media.get(blob).ok_or_else(|| {
        Error::Invalid(format!(
            "the bytes of attachment {blob} were not supplied with the request"
        ))
    })
}

fn data_url(media_type: &str, bytes: &[u8]) -> String {
    format!("data:{media_type};base64,{}", BASE64.encode(bytes))
}

fn wire_tool_call(call: &ToolCall) -> Value {
    json!({
        "id": &call.call_id,
        "type": "function",
        "function": { "name": call.name, "arguments": call.arguments_raw },
    })
}

fn decode_body(body: &[u8]) -> Result<Vec<ModelDelta>> {
    let envelope: Envelope = serde_json::from_slice(body).map_err(|error| {
        Error::Decode(format!("the reply is not chat_completions json: {error}"))
    })?;
    if let Some(error) = envelope.error {
        return Err(Error::Decode(format!(
            "the endpoint reported an error: {}",
            error.message.as_deref().unwrap_or("no detail")
        )));
    }
    let Some(choice) = envelope.choices.into_iter().next() else {
        return Err(Error::Decode("the reply carried no choices".to_owned()));
    };
    let mut deltas = Vec::new();
    deltas.extend(reasoning_delta(
        thought(choice.message.reasoning_content, choice.message.reasoning),
        details_of(choice.message.reasoning_details),
    ));
    if let Some(text) = choice.message.content.filter(|text| !text.is_empty()) {
        deltas.push(ModelDelta::Text { text });
    }
    let refusal = choice.message.refusal.filter(|text| !text.is_empty());
    let refused = refusal.is_some();
    if let Some(text) = refusal {
        deltas.push(ModelDelta::Text { text });
    }
    let has_modern_calls = !choice.message.tool_calls.is_empty();
    for (index, call) in choice.message.tool_calls.into_iter().enumerate() {
        deltas.push(ModelDelta::ToolCall {
            index: u32::try_from(index).unwrap_or(u32::MAX),
            id: Some(CallId::new(call.id)),
            name: Some(call.function.name),
            arguments: Some(call.function.arguments),
        });
    }
    // The older single-call shape is the same call under another spelling. The
    // modern one wins when a reply somehow carries both, so one message cannot
    // become two calls.
    let mut called = has_modern_calls;
    if !has_modern_calls && let Some(call) = choice.message.function_call {
        called = true;
        deltas.push(ModelDelta::ToolCall {
            index: 0,
            id: Some(CallId::new(LEGACY_CALL_ID)),
            name: Some(call.name),
            arguments: Some(call.arguments.unwrap_or_default()),
        });
    }
    let mut served = ServedBy::default();
    envelope.served.note_in(&mut served);
    deltas.extend(served_delta(served));
    deltas.push(ModelDelta::Finish {
        finish_reason: canonical_finish(choice.finish_reason, refused && !called),
        usage: envelope
            .usage
            .map(WireUsage::into_usage)
            .unwrap_or_default(),
    });
    Ok(deltas)
}

/// The top-level fields that say who served a reply, on a whole body and on
/// every streamed chunk alike.
#[derive(Default, Deserialize)]
struct WireServed {
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    system_fingerprint: Option<String>,
    #[serde(default)]
    service_tier: Option<String>,
}

impl WireServed {
    /// Fold these fields into `into`. The latest non-empty value of each field
    /// wins: a gateway can repeat the model on every chunk, or send an empty one
    /// on the usage chunk, and neither should erase what was said.
    fn note_in(self, into: &mut ServedBy) {
        for (from, to) in [
            (self.model, &mut into.model),
            (self.system_fingerprint, &mut into.system_fingerprint),
            (self.service_tier, &mut into.service_tier),
        ] {
            if let Some(value) = from
                .map(|value| label(&value))
                .filter(|value| !value.is_empty())
            {
                *to = Some(value);
            }
        }
    }
}

/// The thought of one message or chunk: `reasoning_content`, else `reasoning`,
/// with the field it came from when that was `reasoning`. An empty one is not a
/// thought, so a blank in one spelling does not hide the other.
fn thought(
    reasoning_content: Option<String>,
    reasoning: Option<String>,
) -> Option<(String, Option<ReasoningField>)> {
    reasoning_content
        .filter(|text| !text.is_empty())
        .map(|text| (text, None))
        .or_else(|| {
            reasoning
                .filter(|text| !text.is_empty())
                .map(|text| (text, Some(ReasoningField::Reasoning)))
        })
}

/// The structured reasoning entries a message or chunk carried, verbatim. Only a
/// non-empty array counts: the entries are echoed back to the endpoint, so a shape
/// this does not recognise is dropped rather than guessed at.
fn details_of(value: Option<Value>) -> Option<Vec<Value>> {
    match value {
        Some(Value::Array(entries)) if !entries.is_empty() => Some(entries),
        _ => None,
    }
}

/// One reasoning delta, when there is a thought or entries to carry. Entries with
/// no text yield an empty `text`, which a surface draws as nothing.
fn reasoning_delta(
    thought: Option<(String, Option<ReasoningField>)>,
    details: Option<Vec<Value>>,
) -> Option<ModelDelta> {
    (thought.is_some() || details.is_some()).then(|| {
        let (text, field) = thought.unwrap_or_default();
        ModelDelta::Reasoning {
            text,
            details,
            field,
        }
    })
}

/// The one served-by delta a reply carries, and only when it said something.
fn served_delta(served: ServedBy) -> Option<ModelDelta> {
    let said = served.model.is_some()
        || served.system_fingerprint.is_some()
        || served.service_tier.is_some();
    said.then_some(ModelDelta::Served(served))
}

#[derive(Deserialize)]
struct Envelope {
    #[serde(flatten)]
    served: WireServed,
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
    /// The other spelling of the thought, from gateways that do not use
    /// `reasoning_content`.
    #[serde(default)]
    reasoning: Option<String>,
    /// Structured reasoning entries, kept verbatim. Read loosely: a field that is
    /// not an array is no details rather than a reply that fails to decode.
    #[serde(default)]
    reasoning_details: Option<Value>,
    /// What the model said instead of answering. `null` on every reply that did.
    #[serde(default)]
    refusal: Option<String>,
    #[serde(default)]
    tool_calls: Vec<WireCall>,
    /// The deprecated single-call spelling. Read when `tool_calls` is empty.
    #[serde(default)]
    function_call: Option<WireFunctionCall>,
}

#[derive(Deserialize)]
struct WireCall {
    id: String,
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
    #[serde(flatten)]
    served: WireServed,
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
    /// The other spelling of the thought, from gateways that do not use
    /// `reasoning_content`.
    #[serde(default)]
    reasoning: Option<String>,
    #[serde(default)]
    reasoning_details: Option<Value>,
    #[serde(default)]
    content: Option<String>,
    /// The refusal, streamed a fragment at a time. Present as `null` on the
    /// chunks of a reply that did not refuse.
    #[serde(default)]
    refusal: Option<String>,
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
    #[serde(default)]
    completion_tokens_details: Option<CompletionDetails>,
}

/// The output side of the usage object. Reasoning tokens are already part of
/// `completion_tokens`, so they are carried beside the output count and never added
/// to it.
#[derive(Deserialize)]
struct CompletionDetails {
    #[serde(default)]
    reasoning_tokens: Option<u64>,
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
            reasoning_tokens: self
                .completion_tokens_details
                .and_then(|details| details.reasoning_tokens),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;
    use std::time::Duration;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;
    use crate::config::Endpoint;
    use servo_agent_sdk::{ToolCall, ToolDefinition};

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
                name: None,
            }],
            tools: ToolDefinition::bash(),
            params: Map::new(),
            reasoning_effort: None,
            cache_markers: false,
            media: servo_agent_sdk::Media::default(),
            dialect: Default::default(),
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
            name: None,
            reasoning_details: None,
            reasoning_field: None,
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
        request.messages = vec![Message::User {
            content: parts,
            name: None,
        }];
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
                    reasoning_tokens: None,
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
                        reasoning_tokens: None,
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
                reasoning_tokens: None,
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
                text: "counting".into(),
                details: None,
                field: None,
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
                text: "thinking".into(),
                details: None,
                field: None,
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

    /// A fixed reading of the clock, so a date's wait is a number a test can name.
    fn now() -> jiff::Timestamp {
        "2015-10-21T07:28:00Z".parse().expect("a timestamp")
    }

    fn waits(headers: &[(&str, &str)]) -> Option<u64> {
        let mut map = HeaderMap::new();
        for (name, value) in headers {
            map.insert(
                HeaderName::from_bytes(name.as_bytes()).expect("a header name"),
                value.parse().expect("a header value"),
            );
        }
        retry_after_ms(&map, now())
    }

    #[test]
    fn a_retry_after_in_seconds_is_carried_in_milliseconds() {
        assert_eq!(waits(&[("retry-after", "2")]), Some(2_000));
        assert_eq!(waits(&[("retry-after", " 7 ")]), Some(7_000));
        assert_eq!(waits(&[]), None);
    }

    #[test]
    fn retry_after_ms_is_read_in_milliseconds_and_a_decimal_rounds_up() {
        assert_eq!(waits(&[("retry-after-ms", "1500")]), Some(1_500));
        assert_eq!(waits(&[("retry-after-ms", "0")]), Some(0));
        assert_eq!(waits(&[("retry-after-ms", "1500.2")]), Some(1_501));
        assert_eq!(waits(&[("retry-after-ms", "1500.0")]), Some(1_500));
    }

    #[test]
    fn retry_after_ms_wins_over_the_seconds_form_which_wins_over_a_date() {
        let date = "Wed, 21 Oct 2015 07:28:30 GMT";
        assert_eq!(
            waits(&[
                ("retry-after-ms", "250"),
                ("retry-after", "9"),
                ("x-unrelated", "1")
            ]),
            Some(250)
        );
        assert_eq!(waits(&[("retry-after", "9")]), Some(9_000));
        assert_eq!(waits(&[("retry-after", date)]), Some(30_000));
        assert_eq!(
            waits(&[("retry-after-ms", "250"), ("retry-after", date)]),
            Some(250)
        );
    }

    #[test]
    fn a_retry_after_date_is_measured_against_the_clock() {
        assert_eq!(
            waits(&[("retry-after", "Wed, 21 Oct 2015 07:28:30 GMT")]),
            Some(30_000)
        );
        // The clock has milliseconds and the date does not: the wait is the gap.
        let mut headers = HeaderMap::new();
        headers.insert(
            RETRY_AFTER,
            "Wed, 21 Oct 2015 07:28:30 GMT"
                .parse()
                .expect("a header value"),
        );
        let later: jiff::Timestamp = "2015-10-21T07:28:00.250Z".parse().expect("a timestamp");
        assert_eq!(retry_after_ms(&headers, later), Some(29_750));
    }

    #[test]
    fn a_retry_after_date_already_past_is_a_wait_of_zero() {
        assert_eq!(
            waits(&[("retry-after", "Wed, 21 Oct 2015 07:27:00 GMT")]),
            Some(0)
        );
        assert_eq!(
            waits(&[("retry-after", "Wed, 21 Oct 2015 07:28:00 GMT")]),
            Some(0),
            "a date that is now"
        );
    }

    #[test]
    fn a_retry_after_that_is_not_a_wait_leaves_the_pacing_to_the_backoff() {
        for garbage in [
            "",
            "soon",
            "-5",
            "2.5",
            "1e3",
            "+4",
            "Wed, 32 Oct 2015 07:28:30 GMT",
            "Tue, 21 Oct 2015 07:28:30 GMT",
        ] {
            assert_eq!(waits(&[("retry-after", garbage)]), None, "{garbage:?}");
        }
        for garbage in ["", "soon", "-5", "NaN", "inf", "1e3", ".5", "5."] {
            assert_eq!(waits(&[("retry-after-ms", garbage)]), None, "{garbage:?}");
        }
    }

    /// A malformed millisecond header is no answer, so the standard header after
    /// it still gets to pace the retry.
    #[test]
    fn a_malformed_retry_after_ms_falls_through_to_retry_after() {
        assert_eq!(
            waits(&[("retry-after-ms", "soon"), ("retry-after", "3")]),
            Some(3_000)
        );
    }

    #[test]
    fn a_huge_retry_after_saturates_instead_of_overflowing() {
        assert_eq!(
            waits(&[("retry-after", "18446744073709551615")]),
            Some(u64::MAX)
        );
        assert_eq!(
            waits(&[("retry-after", "99999999999999999999999999")]),
            Some(u64::MAX)
        );
        assert_eq!(
            waits(&[("retry-after-ms", "99999999999999999999999999.5")]),
            Some(u64::MAX)
        );
        assert_eq!(
            waits(&[("retry-after", "Thu, 30 Dec 9999 12:00:00 GMT")]),
            Some(251_956_758_720_000)
        );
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
        let body = "data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\ndata: [DONE]";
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
        let provider = served(&format!("http://{address}"));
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

    fn envelope(body: &str) -> Option<(Option<String>, Option<String>, Option<String>)> {
        api_error_of(body, "sk-test").map(|error| (error.kind, error.code, error.param))
    }

    fn strings(
        kind: Option<&str>,
        code: Option<&str>,
        param: Option<&str>,
    ) -> Option<(Option<String>, Option<String>, Option<String>)> {
        Some((
            kind.map(str::to_owned),
            code.map(str::to_owned),
            param.map(str::to_owned),
        ))
    }

    #[test]
    fn an_error_envelope_gives_its_type_code_and_param() {
        assert_eq!(
            envelope(
                r#"{"error":{"message":"too long","type":"invalid_request_error","code":"context_length_exceeded","param":"messages"}}"#
            ),
            strings(
                Some("invalid_request_error"),
                Some("context_length_exceeded"),
                Some("messages")
            )
        );
    }

    #[test]
    fn a_numeric_code_is_kept_as_its_digits() {
        assert_eq!(
            envelope(r#"{"error":{"code":429,"type":"x"}}"#),
            strings(Some("x"), Some("429"), None)
        );
    }

    #[test]
    fn a_field_the_envelope_leaves_out_is_none() {
        assert_eq!(
            envelope(r#"{"error":{"type":"server_error"}}"#),
            strings(Some("server_error"), None, None)
        );
        assert_eq!(
            envelope(r#"{"error":{"code":null,"param":"","type":7}}"#),
            None,
            "null, empty, and mistyped fields say nothing"
        );
        assert_eq!(
            envelope(r#"{"error":{"message":"only words"}}"#),
            None,
            "an envelope with no field to read is no envelope"
        );
    }

    /// A body that is not the envelope is still the endpoint's answer: it is the
    /// message's job, and no part of it is guessed at.
    #[test]
    fn a_body_that_is_not_the_envelope_gives_nothing() {
        for body in [
            "",
            "   ",
            "not json",
            "<html><body>502 Bad Gateway</body></html>",
            "[]",
            "null",
            r#"{"error":"flat words"}"#,
            r#"{"error":["a"]}"#,
            r#"{"message":"no envelope"}"#,
            r#"{"error":{"code":"x""#,
        ] {
            assert_eq!(envelope(body), None, "{body:?}");
        }
    }

    /// The text of a message is never read for an over-limit or a quota: only the
    /// structured fields say so.
    #[test]
    fn words_in_a_message_do_not_become_a_code() {
        assert_eq!(
            envelope(
                r#"{"error":{"message":"maximum context length exceeded: insufficient_quota"}}"#
            ),
            None
        );
    }

    /// One request per connection until the test ends, counted, for a retry that
    /// must be seen stopping or not.
    async fn serve_counted(
        response: String,
    ) -> (String, std::sync::Arc<std::sync::atomic::AtomicU32>) {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicU32, Ordering};

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("binds");
        let address: SocketAddr = listener.local_addr().expect("has an address");
        let seen = Arc::new(AtomicU32::new(0));
        let counter = Arc::clone(&seen);
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let mut request = Vec::new();
                let mut chunk = [0_u8; 4_096];
                loop {
                    let Ok(read) = socket.read(&mut chunk).await else {
                        break;
                    };
                    if read == 0 {
                        break;
                    }
                    request.extend_from_slice(&chunk[..read]);
                    if String::from_utf8_lossy(&request).contains("\r\n\r\n") {
                        break;
                    }
                }
                counter.fetch_add(1, Ordering::SeqCst);
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.flush().await;
            }
        });
        (format!("http://{address}"), seen)
    }

    fn failing(status: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    #[tokio::test]
    async fn a_status_failure_carries_what_the_error_envelope_said() {
        let body = r#"{"error":{"message":"You exceeded your current quota","type":"insufficient_quota","code":"insufficient_quota","param":null}}"#;
        let (base_url, server) = serve_once(failing("429 Too Many Requests", body)).await;
        let provider = served(&base_url);
        let wire = provider.encode(&request()).expect("encodes");
        let error = expect_error(provider.send(wire, CancellationToken::new()).await);

        let Error::Status {
            status,
            message,
            api_error,
            ..
        } = &error
        else {
            panic!("a status error: {error:?}");
        };
        assert_eq!(*status, 429);
        let api_error = api_error.as_deref().expect("the envelope was read");
        assert_eq!(api_error.kind.as_deref(), Some("insufficient_quota"));
        assert_eq!(api_error.code.as_deref(), Some("insufficient_quota"));
        assert_eq!(api_error.param, None);
        // The words are what they always were: the url, then the body as sent.
        assert_eq!(*message, format!("{base_url}/chat/completions: {body}"));
        assert!(error.is_quota());
        assert!(!error.is_retryable());
        server.await.expect("the server finishes");
    }

    /// Redacting the body as text can break its JSON: `"token":null` loses its
    /// quotes-free value to the placeholder. The envelope is read first, so a
    /// permanent 429 is still known as one.
    #[tokio::test]
    async fn an_envelope_that_redaction_would_break_is_still_read() {
        let body = r#"{"error":{"message":"quota","code":"insufficient_quota"},"token":null}"#;
        let (base_url, server) = serve_once(failing("429 Too Many Requests", body)).await;
        let provider = served(&base_url);
        let wire = provider.encode(&request()).expect("encodes");
        let error = expect_error(provider.send(wire, CancellationToken::new()).await);

        assert!(error.is_quota(), "{error:?}");
        assert!(!error.is_retryable(), "{error:?}");
        let message = error.to_string();
        assert!(message.contains(r#""token":[redacted]"#), "{message}");
        server.await.expect("the server finishes");
    }

    /// Each field is redacted on its own, after the control characters that
    /// could hide the key from the match are gone.
    #[tokio::test]
    async fn no_field_of_the_error_envelope_carries_the_key() {
        let body = serde_json::json!({"error": {
            "type": "sk-test",
            "code": "Bearer sk-test",
            "param": "sk-te\u{7}st and api_key=hunter2hunter2",
        }})
        .to_string();
        let (base_url, server) = serve_once(failing("401 Unauthorized", &body)).await;
        let provider = served(&base_url);
        let wire = provider.encode(&request()).expect("encodes");
        let error = expect_error(provider.send(wire, CancellationToken::new()).await);

        let Error::Status {
            api_error: Some(api_error),
            ..
        } = &error
        else {
            panic!("a status error with its envelope: {error:?}");
        };
        assert_eq!(api_error.kind.as_deref(), Some("[redacted]"));
        assert_eq!(api_error.code.as_deref(), Some("Bearer [redacted]"));
        assert_eq!(
            api_error.param.as_deref(),
            Some("[redacted] and api_key=[redacted]")
        );
        server.await.expect("the server finishes");
    }

    #[tokio::test]
    async fn a_body_that_is_not_json_leaves_the_message_as_it_was_and_no_envelope() {
        let (base_url, server) =
            serve_once(failing("502 Bad Gateway", "<html>bad gateway</html>")).await;
        let provider = served(&base_url);
        let wire = provider.encode(&request()).expect("encodes");
        let error = expect_error(provider.send(wire, CancellationToken::new()).await);

        let Error::Status {
            message, api_error, ..
        } = &error
        else {
            panic!("a status error: {error:?}");
        };
        assert_eq!(*api_error, None);
        assert_eq!(
            *message,
            format!("{base_url}/chat/completions: <html>bad gateway</html>")
        );
        assert!(error.is_retryable());
        server.await.expect("the server finishes");
    }

    #[tokio::test]
    async fn a_key_echoed_into_the_code_is_redacted_before_it_is_read() {
        let body = r#"{"error":{"message":"bad key","type":"sk-test","code":"sk-test","param":"sk-test"}}"#;
        let (base_url, server) = serve_once(failing("401 Unauthorized", body)).await;
        let provider = served(&base_url);
        let wire = provider.encode(&request()).expect("encodes");
        let error = expect_error(provider.send(wire, CancellationToken::new()).await);

        let Error::Status { api_error, .. } = &error else {
            panic!("a status error: {error:?}");
        };
        let api_error = api_error.as_deref().expect("the envelope was read");
        for field in [&api_error.kind, &api_error.code, &api_error.param] {
            let field = field.as_deref().expect("a field");
            assert!(!field.contains("sk-test"), "{api_error:?}");
            assert!(field.contains("[redacted]"), "{api_error:?}");
        }
        assert!(!format!("{error}").contains("sk-test"));
        server.await.expect("the server finishes");
    }

    /// A permanent 429 must not spend the attempts a transient one gets, and the
    /// failure the turn ends with is the endpoint's own words, logged as `quota`.
    #[tokio::test]
    async fn an_exhausted_quota_stops_the_real_retry_wrapper_after_one_request() {
        use crate::retry::{RetryPolicy, attempt_with_retry, error_kind};
        use std::sync::atomic::Ordering;

        let body = r#"{"error":{"message":"You exceeded your current quota","code":"insufficient_quota"}}"#;
        let (base_url, seen) = serve_counted(failing("429 Too Many Requests", body)).await;
        let provider = served(&base_url);
        let wire = provider.encode(&request()).expect("encodes");

        let outcome = attempt_with_retry(
            &RetryPolicy::immediate(),
            &CancellationToken::new(),
            || {
                let (provider, wire) = (&provider, wire.clone());
                async move {
                    provider
                        .send(wire, CancellationToken::new())
                        .await
                        .map(|_| ())
                }
            },
            |_| {},
        )
        .await;

        let error = outcome.expect_err("the account has no quota left");
        assert_eq!(seen.load(Ordering::SeqCst), 1, "no second request was made");
        assert_eq!(error_kind(&error).as_str(), "quota");
        assert!(
            error
                .to_string()
                .contains("You exceeded your current quota"),
            "{error}"
        );
    }

    #[tokio::test]
    async fn a_plain_rate_limit_still_spends_every_attempt() {
        use crate::retry::{RetryPolicy, attempt_with_retry, error_kind};
        use std::sync::atomic::Ordering;

        let body = r#"{"error":{"message":"slow down","code":"rate_limit_exceeded"}}"#;
        let (base_url, seen) = serve_counted(failing("429 Too Many Requests", body)).await;
        let provider = served(&base_url);
        let wire = provider.encode(&request()).expect("encodes");
        let policy = RetryPolicy {
            max_attempts: 3,
            ..RetryPolicy::immediate()
        };

        let outcome = attempt_with_retry(
            &policy,
            &CancellationToken::new(),
            || {
                let (provider, wire) = (&provider, wire.clone());
                async move {
                    provider
                        .send(wire, CancellationToken::new())
                        .await
                        .map(|_| ())
                }
            },
            |_| {},
        )
        .await;

        let error = outcome.expect_err("every attempt was refused");
        assert_eq!(seen.load(Ordering::SeqCst), 3);
        assert_eq!(error_kind(&error).as_str(), "http_status");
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
        assert_eq!(subject(Map::new()).encoder_version(), 4);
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
            name: None,
            reasoning_details: None,
            reasoning_field: None,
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
            name: None,
            reasoning_details: None,
            reasoning_field: None,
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
            name: None,
            reasoning_details: None,
            reasoning_field: None,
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
            name: None,
            reasoning_details: None,
            reasoning_field: None,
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
            name: None,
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

    /// What the encoder sends for the dialect a model declared. Every choice is
    /// default-off, so a request that sets none of them is the bytes it always was.
    mod dialect {
        use super::*;
        use servo_agent_sdk::{Dialect, ReasoningEcho, SystemRole};

        fn developer() -> Dialect {
            Dialect {
                system_role: SystemRole::Developer,
                ..Dialect::default()
            }
        }

        fn echoing(reasoning_echo: ReasoningEcho) -> Dialect {
            Dialect {
                reasoning_echo,
                ..Dialect::default()
            }
        }

        fn assistant(reasoning: Option<&str>, reasoning_details: Option<Vec<Value>>) -> Message {
            Message::Assistant {
                content: "three".to_owned(),
                tool_calls: Vec::new(),
                reasoning: reasoning.map(str::to_owned),
                name: None,
                reasoning_details,
                reasoning_field: None,
            }
        }

        fn with_assistant(message: Message, dialect: Dialect) -> ModelRequest {
            let mut req = request();
            req.messages.push(message);
            req.dialect = dialect;
            req
        }

        fn encode_error(req: &ModelRequest) -> String {
            match subject(Map::new()).encode(req) {
                Ok(_) => panic!("expected the request to be refused"),
                Err(Error::Invalid(message)) => message,
                Err(other) => panic!("expected Error::Invalid, got {other:?}"),
            }
        }

        /// A request that sets nothing encodes to exactly these bytes, which is
        /// what keeps `ENCODER_VERSION` 4 valid for every stored `body_sha256`.
        #[test]
        fn a_default_request_encodes_to_the_pinned_bytes() {
            let mut req = request();
            req.tools.clear();
            let wire = subject(Map::new()).encode(&req).expect("encodes");
            assert_eq!(
                String::from_utf8(wire.body).expect("utf-8"),
                r#"{"messages":[{"content":"You are servo.","role":"system"},{"content":"make notes.txt","role":"user"}],"model":"test-model","stream":true,"stream_options":{"include_usage":true}}"#
            );
            assert_eq!(ENCODER_VERSION, 4);
        }

        #[test]
        fn a_default_dialect_sends_the_system_role_and_the_untouched_tools() {
            let body = body(&request());
            assert_eq!(body["messages"][0]["role"], "system");
            assert_eq!(
                body["tools"],
                serde_json::to_value(ToolDefinition::bash()).expect("serializes")
            );
        }

        #[test]
        fn a_developer_dialect_sends_the_first_message_as_developer() {
            let mut req = request();
            req.dialect = developer();
            let body = body(&req);
            assert_eq!(body["messages"][0]["role"], "developer");
            assert_eq!(body["messages"][0]["content"], "You are servo.");
            assert_eq!(body["messages"][1]["role"], "user");
        }

        #[test]
        fn a_developer_dialect_with_cache_markers_keeps_the_marked_text_part() {
            let mut req = marked(request().messages);
            req.dialect = developer();
            let body = body(&req);
            assert_eq!(body["messages"][0]["role"], "developer");
            assert_eq!(
                body["messages"][0]["content"][0]["cache_control"]["type"],
                "ephemeral"
            );
        }

        #[test]
        fn a_developer_dialect_changes_only_the_role() {
            let plain = body(&request());
            let mut req = request();
            req.dialect = developer();
            let mut changed = body(&req);
            assert_eq!(changed["messages"][0]["role"], "developer");
            changed["messages"][0]["role"] = json!("system");
            assert_eq!(changed, plain);
        }

        fn named_user(name: Option<&str>) -> Message {
            Message::User {
                content: vec![text("hello")],
                name: name.map(str::to_owned),
            }
        }

        #[test]
        fn a_named_user_and_assistant_message_carry_the_name() {
            let mut req = request();
            req.messages = vec![
                named_user(Some("ada")),
                Message::Assistant {
                    content: "hi".to_owned(),
                    tool_calls: Vec::new(),
                    reasoning: None,
                    name: Some("servo".to_owned()),
                    reasoning_details: None,
                    reasoning_field: None,
                },
            ];
            let body = body(&req);
            assert_eq!(body["messages"][1]["name"], "ada");
            assert_eq!(body["messages"][2]["name"], "servo");
        }

        #[test]
        fn a_named_user_message_with_attachments_carries_the_name_too() {
            let mut req = attached_request(
                vec![image("sha256:img"), text("look")],
                &[("sha256:img", PNG_BYTES)],
            );
            req.messages = vec![Message::User {
                content: vec![image("sha256:img"), text("look")],
                name: Some("ada".to_owned()),
            }];
            let body = body(&req);
            assert_eq!(body["messages"][1]["name"], "ada");
            assert!(body["messages"][1]["content"].is_array());
        }

        #[test]
        fn an_absent_or_blank_name_adds_no_key() {
            for name in [None, Some(""), Some("  \t")] {
                let mut req = request();
                req.messages = vec![named_user(name)];
                let body = body(&req);
                assert!(body["messages"][1].get("name").is_none(), "{name:?}");
            }
        }

        #[test]
        fn a_tool_message_never_carries_a_name() {
            let mut req = request();
            req.messages.push(Message::Tool {
                tool_call_id: CallId::new("call_1"),
                content: "ok".to_owned(),
            });
            let body = body(&req);
            assert!(body["messages"][2].get("name").is_none());
        }

        fn with_param(key: &str, value: Value) -> ModelRequest {
            let mut req = request();
            req.params.insert(key.to_owned(), value);
            req
        }

        #[test]
        fn each_valid_knob_travels_in_the_body_under_its_wire_name() {
            for (key, value) in [
                ("tool_choice", json!("auto")),
                ("tool_choice", json!("none")),
                ("tool_choice", json!("required")),
                ("parallel_tool_calls", json!(true)),
                ("parallel_tool_calls", json!(false)),
                ("max_completion_tokens", json!(4096)),
                ("seed", json!(7)),
                ("seed", json!(0)),
                ("seed", json!(-3)),
                ("response_format", json!({"type": "text"})),
                ("response_format", json!({"type": "json_object"})),
                (
                    "response_format",
                    json!({"type": "json_schema", "json_schema": {"name": "answer", "schema": {"type": "object"}, "strict": true}}),
                ),
            ] {
                let body = body(&with_param(key, value.clone()));
                assert_eq!(body[key], value, "{key}");
            }
        }

        /// A `model.request` hook may force one tool, or narrow the set, with
        /// the object forms the endpoint takes. Config writes only the strings.
        #[test]
        fn the_object_forms_of_tool_choice_travel_as_a_hook_wrote_them() {
            for value in [
                json!({"type": "function", "function": {"name": "bash"}}),
                json!({"type": "allowed_tools", "allowed_tools": {"mode": "auto", "tools": []}}),
                json!({"type": "custom", "custom": {"name": "grep"}}),
            ] {
                let body = body(&with_param("tool_choice", value.clone()));
                assert_eq!(body["tool_choice"], value);
            }
        }

        /// A summarizer asks for prose with a `null` of its own, which has to
        /// beat a format the endpoint adds to every request.
        #[test]
        fn a_null_response_format_is_left_out_of_the_body() {
            let format = json!({"type": "json_object"});
            let extra = Map::from_iter([("response_format".to_owned(), format.clone())]);
            let null = with_param("response_format", Value::Null);
            let sent = |extra: &Map<String, Value>, request: &ModelRequest| {
                let wire = subject(extra.clone()).encode(request).expect("encodes");
                wire.body
            };
            let parsed =
                |body: Vec<u8>| serde_json::from_slice::<Value>(&body).expect("the body is json");

            assert!(parsed(sent(&extra, &null)).get("response_format").is_none());
            assert_eq!(parsed(sent(&extra, &request()))["response_format"], format);
            // An endpoint that names no format is sent the bytes it always was.
            assert_eq!(sent(&Map::new(), &null), sent(&Map::new(), &request()));
        }

        #[test]
        fn a_null_knob_counts_as_unset() {
            for key in [
                "tool_choice",
                "parallel_tool_calls",
                "max_completion_tokens",
                "seed",
                "response_format",
            ] {
                subject(Map::new())
                    .encode(&with_param(key, Value::Null))
                    .unwrap_or_else(|error| panic!("{key}: {error}"));
            }
        }

        #[test]
        fn a_bad_knob_is_refused_at_encode_time_naming_the_key() {
            for (key, value) in [
                ("tool_choice", json!("sometimes")),
                ("tool_choice", json!(true)),
                ("tool_choice", json!({"type": "function"})),
                ("tool_choice", json!({"type": "function", "function": {}})),
                (
                    "tool_choice",
                    json!({"type": "function", "function": {"name": ""}}),
                ),
                (
                    "tool_choice",
                    json!({"type": "function", "function": "bash"}),
                ),
                ("tool_choice", json!({})),
                ("tool_choice", json!({"type": ""})),
                ("tool_choice", json!({"type": 7})),
                ("parallel_tool_calls", json!("yes")),
                ("parallel_tool_calls", json!(1)),
                ("max_completion_tokens", json!(0)),
                ("max_completion_tokens", json!(-5)),
                ("max_completion_tokens", json!(1.5)),
                ("max_completion_tokens", json!("many")),
                ("seed", json!(1.5)),
                ("seed", json!("seven")),
                ("response_format", json!("json_object")),
                ("response_format", json!({})),
                ("response_format", json!({"type": "xml"})),
                ("response_format", json!({"type": 7})),
                ("response_format", json!({"type": "json_schema"})),
                (
                    "response_format",
                    json!({"type": "json_schema", "json_schema": "x"}),
                ),
                (
                    "response_format",
                    json!({"type": "json_schema", "json_schema": {"schema": {}}}),
                ),
                (
                    "response_format",
                    json!({"type": "json_schema", "json_schema": {"name": ""}}),
                ),
            ] {
                let message = encode_error(&with_param(key, value.clone()));
                assert!(
                    message.contains(&format!("`{key}`")),
                    "{key} {value}: {message}"
                );
            }
        }

        /// OpenAI rejects a request that names both limits, so servo refuses it
        /// instead of sending one that fails there with a worse message.
        #[test]
        fn both_output_limits_are_refused_with_a_hint() {
            let mut req = with_param("max_completion_tokens", json!(100));
            req.params.insert("max_tokens".to_owned(), json!(100));
            let message = encode_error(&req);
            assert!(
                message.contains("max_tokens") && message.contains("max_completion_tokens"),
                "{message}"
            );
            assert!(message.contains("remove"), "{message}");

            // The legacy limit may come from the endpoint's extra body.
            let extra = json!({"max_tokens": 50})
                .as_object()
                .cloned()
                .expect("object");
            let error = subject(extra).encode(&with_param("max_completion_tokens", json!(100)));
            assert!(matches!(error, Err(Error::Invalid(_))));
        }

        #[test]
        fn either_output_limit_alone_is_sent() {
            assert_eq!(
                body(&with_param("max_tokens", json!(100)))["max_tokens"],
                100
            );
            let body = body(&with_param("max_completion_tokens", json!(100)));
            assert_eq!(body["max_completion_tokens"], 100);
            assert!(body.get("max_tokens").is_none());
        }

        fn strict() -> Dialect {
            Dialect {
                strict_tools: true,
                ..Dialect::default()
            }
        }

        fn strict_body(tools: Vec<ToolDefinition>) -> Value {
            let mut req = request();
            req.tools = tools;
            req.dialect = strict();
            body(&req)
        }

        fn tool(parameters: Value) -> ToolDefinition {
            ToolDefinition {
                kind: servo_agent_sdk::ToolKind::Function,
                function: servo_agent_sdk::FunctionDefinition {
                    name: "probe".to_owned(),
                    description: "a probe".to_owned(),
                    parameters,
                },
            }
        }

        #[test]
        fn strict_tools_rewrite_the_bash_schema_to_the_strict_form() {
            let mut expected =
                serde_json::to_value(&ToolDefinition::bash()[0]).expect("serializes");
            let function = &mut expected["function"];
            function["strict"] = json!(true);
            function["parameters"]["additionalProperties"] = json!(false);
            function["parameters"]["required"] =
                json!(["command", "description", "dir", "timeout"]);
            function["parameters"]["properties"]["dir"]["type"] = json!(["string", "null"]);
            function["parameters"]["properties"]["timeout"]["type"] = json!(["integer", "null"]);
            assert_eq!(strict_body(ToolDefinition::bash())["tools"][0], expected);
        }

        /// The rewrite is the encoder's: the constant the model is documented
        /// against, and its pinned test, stay as they are.
        #[test]
        fn the_strict_rewrite_leaves_the_request_and_the_constant_untouched() {
            let mut req = request();
            req.dialect = strict();
            let before = req.tools.clone();
            subject(Map::new()).encode(&req).expect("encodes");
            assert_eq!(req.tools, before);
            assert_eq!(ToolDefinition::bash(), before);
            assert!(
                before[0]
                    .function
                    .parameters
                    .get("additionalProperties")
                    .is_none(),
                "the constant is not strict"
            );
        }

        #[test]
        fn a_tool_already_in_the_strict_form_is_left_as_it_is() {
            let already = json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string"},
                    "depth": {"type": ["integer", "null"]}
                },
                "required": ["depth", "path"],
                "additionalProperties": false
            });
            let tools = strict_body(vec![tool(already.clone())])["tools"].clone();
            assert_eq!(
                tools[0]["function"]["parameters"]["properties"],
                already["properties"]
            );
            assert_eq!(
                tools[0]["function"]["parameters"]["additionalProperties"],
                false
            );
            assert_eq!(
                tools[0]["function"]["parameters"]["required"],
                json!(["depth", "path"])
            );
            assert_eq!(tools[0]["function"]["strict"], true);

            // Rewriting what was already rewritten changes nothing further.
            let again = strict_body(vec![ToolDefinition {
                function: servo_agent_sdk::FunctionDefinition {
                    parameters: tools[0]["function"]["parameters"].clone(),
                    ..tool(Value::Null).function
                },
                ..tool(Value::Null)
            }])["tools"]
                .clone();
            assert_eq!(
                again[0]["function"]["parameters"],
                tools[0]["function"]["parameters"]
            );
        }

        /// Every keyword that restricts an optional property has to admit
        /// `null`, or a strict model cannot say the property was not given.
        #[test]
        fn an_optional_property_admits_null_under_every_keyword_that_restricts_it() {
            let text = || json!({"type": "string"});
            let number = || json!({"type": "integer"});
            let nothing = || json!({"type": "null"});
            let tools = strict_body(vec![tool(json!({
                "type": "object",
                "properties": {
                    "any": {"anyOf": [text(), number()]},
                    "choice": {"type": "string", "enum": ["a", "b"]},
                    "either": {"type": ["string", "integer"]},
                    "free": {"description": "anything"},
                    "listed": {"enum": [1, 2]},
                    "nothing": {"type": "null"},
                    "one": {"oneOf": [text(), number()]}
                }
            }))])["tools"]
                .clone();
            let properties = &tools[0]["function"]["parameters"]["properties"];
            assert_eq!(
                properties["any"],
                json!({"anyOf": [text(), number(), nothing()]})
            );
            assert_eq!(
                properties["choice"],
                json!({"type": ["string", "null"], "enum": ["a", "b", null]})
            );
            assert_eq!(
                properties["either"],
                json!({"type": ["string", "integer", "null"]})
            );
            assert_eq!(properties["free"], json!({"description": "anything"}));
            assert_eq!(properties["listed"], json!({"enum": [1, 2, null]}));
            assert_eq!(properties["nothing"], nothing());
            assert_eq!(
                properties["one"],
                json!({"oneOf": [text(), number(), nothing()]})
            );
        }

        /// A second `null` would be a duplicate in a `type` or `enum` list, and
        /// a second branch that matches it breaks `oneOf`'s exactly-one rule.
        #[test]
        fn an_optional_property_that_already_admits_null_is_left_as_it_is() {
            let properties = json!({
                "any": {"anyOf": [{"type": "string"}, {"type": "null"}]},
                "choice": {"type": ["string", "null"], "enum": ["a", null]},
                "one": {"oneOf": [{"type": ["string", "null"]}, {"type": "integer"}]},
                "picked": {"oneOf": [{"enum": [null]}, {"type": "integer"}]}
            });
            let tools = strict_body(vec![tool(json!({
                "type": "object",
                "properties": properties.clone()
            }))])["tools"]
                .clone();
            assert_eq!(tools[0]["function"]["parameters"]["properties"], properties);
        }

        /// Required properties keep the shape their tool declared: the model
        /// always gives them.
        #[test]
        fn a_required_property_is_not_made_nullable() {
            let properties = json!({
                "any": {"anyOf": [{"type": "string"}]},
                "choice": {"type": "string", "enum": ["a"]},
                "either": {"type": ["string", "integer"]}
            });
            let tools = strict_body(vec![tool(json!({
                "type": "object",
                "properties": properties.clone(),
                "required": ["any", "choice", "either"]
            }))])["tools"]
                .clone();
            assert_eq!(tools[0]["function"]["parameters"]["properties"], properties);
        }

        /// A schema with nothing to rewrite is made strict without inventing
        /// properties, and one that is not an object schema is not touched.
        #[test]
        fn a_tool_with_no_properties_or_no_object_schema_is_handled() {
            let tools =
                strict_body(vec![tool(json!({"type": "object"})), tool(Value::Null)])["tools"]
                    .clone();
            assert_eq!(
                tools[0]["function"]["parameters"]["additionalProperties"],
                false
            );
            assert_eq!(tools[0]["function"]["parameters"]["required"], json!([]));
            assert_eq!(tools[1]["function"]["parameters"], Value::Null);
            assert_eq!(tools[1]["function"]["strict"], true);
        }

        #[test]
        fn a_strict_request_encodes_to_the_same_bytes_every_time() {
            let mut req = request();
            req.dialect = strict();
            let first = subject(Map::new()).encode(&req).expect("encodes");
            let second = subject(Map::new()).encode(&req).expect("encodes");
            assert_eq!(first.body, second.body);
        }

        #[test]
        fn strict_tools_do_nothing_to_a_request_without_tools() {
            let mut req = request();
            req.tools.clear();
            let plain = subject(Map::new()).encode(&req).expect("encodes").body;
            req.dialect = strict();
            assert_eq!(
                subject(Map::new()).encode(&req).expect("encodes").body,
                plain
            );
        }

        /// The rewrite makes `dir` and `timeout` required-but-nullable, so a model
        /// that obeys it sends `null` for them. The loop parses with `BashArgs`,
        /// which must read that as absent.
        #[test]
        fn a_bash_call_with_null_optionals_parses_like_one_without_them() {
            let nulls: servo_agent_sdk::BashArgs = serde_json::from_str(
                r#"{"command":"ls","description":"List files","dir":null,"timeout":null}"#,
            )
            .expect("null optionals are accepted");
            let absent: servo_agent_sdk::BashArgs =
                serde_json::from_str(r#"{"command":"ls","description":"List files"}"#)
                    .expect("absent optionals are accepted");
            assert_eq!(nulls, absent);
            assert!(nulls.dir.is_none() && nulls.timeout.is_none());
        }

        fn audio(media_type: &str) -> ContentPart {
            ContentPart::Audio {
                media_type: media_type.to_owned(),
                blob: BlobRef::new("sha256:aud"),
                name: "memo".to_owned(),
            }
        }

        const AUDIO_BYTES: &[u8] = b"RIFF\x24\0\0\0WAVEfmt ";

        #[test]
        fn a_wav_and_an_mp3_go_over_as_input_audio_in_message_order() {
            for (media_type, format) in [
                ("audio/wav", "wav"),
                ("audio/x-wav", "wav"),
                ("audio/mpeg", "mp3"),
                ("audio/mp3", "mp3"),
            ] {
                let req = attached_request(
                    vec![text("transcribe"), audio(media_type)],
                    &[("sha256:aud", AUDIO_BYTES)],
                );
                let body = body(&req);
                assert_eq!(
                    body["messages"][1]["content"],
                    json!([
                        { "type": "text", "text": "transcribe" },
                        {
                            "type": "input_audio",
                            "input_audio": { "data": BASE64.encode(AUDIO_BYTES), "format": format }
                        }
                    ]),
                    "{media_type}"
                );
            }
        }

        #[test]
        fn an_audio_type_the_endpoint_cannot_take_is_refused_naming_it() {
            for media_type in ["audio/ogg", "audio/flac", "audio/wave", ""] {
                let req = attached_request(
                    vec![audio(media_type), text("hi")],
                    &[("sha256:aud", AUDIO_BYTES)],
                );
                let message = encode_error(&req);
                assert!(message.contains(&format!("`{media_type}`")), "{message}");
                assert!(
                    message.contains("wav") && message.contains("mp3"),
                    "{message}"
                );
            }
        }

        #[test]
        fn audio_whose_bytes_were_not_supplied_is_refused_by_name() {
            let req = attached_request(vec![audio("audio/wav"), text("hi")], &[]);
            let message = encode_error(&req);
            assert!(message.contains("sha256:aud"), "{message}");
        }

        /// A breakpoint goes on the text the person wrote; audio is not text and
        /// takes none, whether it comes first or last.
        #[test]
        fn audio_is_never_marked_as_a_cache_breakpoint() {
            let mut req = marked(Vec::new());
            req.messages = vec![Message::User {
                content: vec![audio("audio/wav"), text("transcribe")],
                name: None,
            }];
            req.media
                .insert(BlobRef::new("sha256:aud"), AUDIO_BYTES.to_vec());
            let first = body(&req);
            let content = &first["messages"][1]["content"];
            assert!(content[0].get("cache_control").is_none());
            assert_eq!(content[1]["cache_control"]["type"], "ephemeral");

            req.messages = vec![Message::User {
                content: vec![text("transcribe"), audio("audio/wav")],
                name: None,
            }];
            let second = body(&req);
            let content = &second["messages"][1]["content"];
            assert!(content[1].get("cache_control").is_none());
            assert!(content[0].get("cache_control").is_none());
        }

        fn details() -> Vec<Value> {
            vec![
                json!({"type": "reasoning.text", "index": 0, "text": "counting", "signature": "sig"}),
                json!({"type": "reasoning.encrypted", "index": 1, "data": "opaque"}),
            ]
        }

        fn echoed(message: &Value) -> (Option<&Value>, Option<&Value>, Option<&Value>) {
            (
                message.get("reasoning_content"),
                message.get("reasoning"),
                message.get("reasoning_details"),
            )
        }

        #[test]
        fn the_default_echo_is_reasoning_content() {
            let req = with_assistant(assistant(Some("counting"), None), Dialect::default());
            let body = body(&req);
            assert_eq!(body["messages"][2]["reasoning_content"], "counting");
            assert_eq!(
                echoed(&body["messages"][2]),
                (Some(&json!("counting")), None, None)
            );
        }

        /// A thought the endpoint sent as `reasoning`, as the transcript holds it.
        fn from_reasoning(text: &str) -> Message {
            let mut message = assistant(Some(text), None);
            if let Message::Assistant {
                reasoning_field, ..
            } = &mut message
            {
                *reasoning_field = Some(servo_agent_sdk::ReasoningField::Reasoning);
            }
            message
        }

        /// Nothing declared: an endpoint that answered under `reasoning` was never
        /// sent it back, and a strict one rejects the field it does not know.
        #[test]
        fn an_undeclared_echo_sends_back_only_what_arrived_as_reasoning_content() {
            for text in ["counting", ""] {
                let req = with_assistant(from_reasoning(text), Dialect::default());
                assert_eq!(
                    echoed(&body(&req)["messages"][2]),
                    (None, None, None),
                    "{text:?}"
                );
            }
        }

        /// A request to a `reasoning_content` endpoint keeps the bytes it had.
        #[test]
        fn an_undeclared_echo_of_reasoning_content_encodes_to_the_pinned_bytes() {
            let mut req = with_assistant(assistant(Some("counting"), None), Dialect::default());
            req.tools.clear();
            let wire = subject(Map::new()).encode(&req).expect("encodes");
            assert_eq!(
                String::from_utf8(wire.body).expect("utf-8"),
                r#"{"messages":[{"content":"You are servo.","role":"system"},{"content":"make notes.txt","role":"user"},{"content":"three","reasoning_content":"counting","role":"assistant"}],"model":"test-model","stream":true,"stream_options":{"include_usage":true}}"#
            );
        }

        /// A declaration, from config or the catalog, names the field for every
        /// thought, however it arrived.
        #[test]
        fn a_declared_echo_sends_a_reasoning_thought_under_the_field_it_names() {
            let counting = json!("counting");
            for (echo, expected) in [
                (
                    ReasoningEcho::ReasoningContent,
                    (Some(&counting), None, None),
                ),
                (ReasoningEcho::Reasoning, (None, Some(&counting), None)),
                (ReasoningEcho::None, (None, None, None)),
            ] {
                let req = with_assistant(from_reasoning("counting"), echoing(echo));
                assert_eq!(echoed(&body(&req)["messages"][2]), expected, "{echo:?}");
            }
        }

        #[test]
        fn the_reasoning_echo_sends_the_text_under_reasoning() {
            let req = with_assistant(
                assistant(Some("counting"), None),
                echoing(ReasoningEcho::Reasoning),
            );
            let body = body(&req);
            assert_eq!(
                echoed(&body["messages"][2]),
                (None, Some(&json!("counting")), None)
            );
        }

        #[test]
        fn the_details_echo_sends_the_stored_details_verbatim_and_no_text() {
            let req = with_assistant(
                assistant(Some("counting"), Some(details())),
                echoing(ReasoningEcho::ReasoningDetails),
            );
            let body = body(&req);
            assert_eq!(
                echoed(&body["messages"][2]),
                (None, None, Some(&Value::Array(details())))
            );
        }

        /// Details the endpoint never sent are not rebuilt from the text: a
        /// guessed `reasoning_details` is one the endpoint may reject.
        #[test]
        fn the_details_echo_without_stored_details_sends_nothing() {
            let req = with_assistant(
                assistant(Some("counting"), None),
                echoing(ReasoningEcho::ReasoningDetails),
            );
            let body = body(&req);
            assert_eq!(echoed(&body["messages"][2]), (None, None, None));
        }

        #[test]
        fn the_none_echo_never_sends_reasoning() {
            let req = with_assistant(
                assistant(Some("counting"), Some(details())),
                echoing(ReasoningEcho::None),
            );
            let body = body(&req);
            assert_eq!(echoed(&body["messages"][2]), (None, None, None));
        }

        /// Details held on a message are not an echo under a text shape: the text
        /// goes, the details stay in the log.
        #[test]
        fn details_on_a_message_are_not_sent_under_a_text_echo() {
            for echo in [ReasoningEcho::ReasoningContent, ReasoningEcho::Reasoning] {
                let req =
                    with_assistant(assistant(Some("counting"), Some(details())), echoing(echo));
                let body = body(&req);
                assert!(body["messages"][2].get("reasoning_details").is_none());
                let text = body["messages"][2]
                    .get("reasoning_content")
                    .or_else(|| body["messages"][2].get("reasoning"));
                assert_eq!(text, Some(&json!("counting")), "{echo:?}");
            }
        }

        #[test]
        fn a_turn_that_did_not_reason_sends_none_under_every_echo() {
            for echo in [
                ReasoningEcho::ReasoningContent,
                ReasoningEcho::Reasoning,
                ReasoningEcho::ReasoningDetails,
                ReasoningEcho::None,
            ] {
                let req = with_assistant(assistant(None, None), echoing(echo));
                let body = body(&req);
                assert_eq!(echoed(&body["messages"][2]), (None, None, None), "{echo:?}");
            }
        }

        /// Empty text is today's behavior: the field is sent, empty.
        #[test]
        fn empty_reasoning_text_is_still_sent_under_the_text_shapes() {
            let req = with_assistant(assistant(Some(""), None), Dialect::default());
            assert_eq!(body(&req)["messages"][2]["reasoning_content"], "");
            let req = with_assistant(assistant(Some(""), None), echoing(ReasoningEcho::Reasoning));
            assert_eq!(body(&req)["messages"][2]["reasoning"], "");
        }

        #[test]
        fn a_name_and_an_echo_ride_the_same_assistant_message() {
            let mut message = assistant(Some("counting"), None);
            if let Message::Assistant { name, .. } = &mut message {
                *name = Some("servo".to_owned());
            }
            let body = body(&with_assistant(message, Dialect::default()));
            assert_eq!(body["messages"][2]["name"], "servo");
            assert_eq!(body["messages"][2]["reasoning_content"], "counting");
        }

        #[test]
        fn a_name_is_encoded_in_marker_mode_as_well() {
            let mut req = marked(vec![named_user(Some("ada"))]);
            req.dialect = Dialect::default();
            let body = body(&req);
            assert_eq!(body["messages"][1]["name"], "ada");
        }
    }

    /// The fields F112 reads beyond the base reply. Each is decoded from a whole
    /// body and from a stream, and the two must agree: the loop cannot tell which
    /// mode produced a reply.
    mod coverage {
        use super::*;

        /// What a reply amounts to once its deltas are folded, which is all the
        /// loop sees of the difference between a stream and a whole body.
        #[derive(Debug, Default, PartialEq)]
        struct Folded {
            text: String,
            reasoning: String,
            details: Option<Vec<Value>>,
            served: Option<servo_agent_sdk::ServedBy>,
            calls: usize,
            finish: Option<(String, Usage)>,
        }

        fn fold(deltas: &[ModelDelta]) -> Folded {
            let mut folded = Folded::default();
            for delta in deltas {
                match delta {
                    ModelDelta::Text { text } => folded.text.push_str(text),
                    ModelDelta::Reasoning { text, details, .. } => {
                        folded.reasoning.push_str(text);
                        if let Some(details) = details {
                            crate::reasoning_details::append(
                                folded.details.get_or_insert_with(Vec::new),
                                details.clone(),
                            );
                        }
                    }
                    ModelDelta::Served(served) => folded.served = Some(served.clone()),
                    ModelDelta::ToolCall { id, .. } => folded.calls += usize::from(id.is_some()),
                    ModelDelta::Finish {
                        finish_reason,
                        usage,
                    } => folded.finish = Some((finish_reason.as_str().to_owned(), *usage)),
                }
            }
            folded
        }

        async fn streamed(chunks: &[&str]) -> Vec<ModelDelta> {
            let (base_url, _server) = serve_once(sse(chunks)).await;
            let provider = served(&base_url);
            let wire = provider.encode(&request()).expect("encodes");
            collect(provider, wire).await
        }

        /// Both modes, folded, asserted equal, and the shared result returned.
        async fn both(whole: &str, chunks: &[&str]) -> Folded {
            let whole = fold(&decode_body(whole.as_bytes()).expect("the whole body decodes"));
            let streamed = fold(&streamed(chunks).await);
            assert_eq!(whole, streamed, "a stream and a whole body must agree");
            whole
        }

        fn reasoning_tokens_of(usage: &str) -> Option<u64> {
            usage_of(usage).reasoning_tokens
        }

        #[test]
        fn reasoning_tokens_are_read_from_the_completion_details_and_not_added_to_the_output() {
            let usage = usage_of(
                r#"{"prompt_tokens":10,"completion_tokens":50,
                    "completion_tokens_details":{"reasoning_tokens":30}}"#,
            );
            assert_eq!(usage.reasoning_tokens, Some(30));
            assert_eq!(usage.output_tokens, 50, "the thought is already in the 50");
        }

        #[test]
        fn a_reply_that_reports_no_reasoning_tokens_leaves_the_count_absent() {
            assert_eq!(
                reasoning_tokens_of(r#"{"prompt_tokens":1,"completion_tokens":2}"#),
                None
            );
            assert_eq!(
                reasoning_tokens_of(
                    r#"{"prompt_tokens":1,"completion_tokens":2,"completion_tokens_details":{}}"#
                ),
                None
            );
            assert_eq!(
                reasoning_tokens_of(
                    r#"{"prompt_tokens":1,"completion_tokens":2,
                        "completion_tokens_details":{"reasoning_tokens":null}}"#
                ),
                None
            );
        }

        #[test]
        fn a_reported_zero_reasoning_tokens_is_a_report() {
            assert_eq!(
                reasoning_tokens_of(
                    r#"{"prompt_tokens":1,"completion_tokens":2,
                        "completion_tokens_details":{"reasoning_tokens":0}}"#
                ),
                Some(0)
            );
        }

        #[tokio::test]
        async fn reasoning_tokens_reach_the_finish_of_a_stream_and_of_a_whole_body() {
            let usage = r#""usage":{"prompt_tokens":4,"completion_tokens":9,"completion_tokens_details":{"reasoning_tokens":6}}"#;
            let whole = format!(
                r#"{{"choices":[{{"message":{{"content":"hi"}},"finish_reason":"stop"}}],{usage}}}"#
            );
            let chunks = [
                r#"{"choices":[{"delta":{"content":"hi"}}]}"#.to_owned(),
                r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#.to_owned(),
                format!(r#"{{"choices":[],{usage}}}"#),
            ];
            let chunks: Vec<&str> = chunks.iter().map(String::as_str).collect();
            let folded = both(&whole, &chunks).await;
            let (_, usage) = folded.finish.expect("a finish");
            assert_eq!(usage.reasoning_tokens, Some(6));
        }

        /// The served fields and the ending of one reply, whole and streamed.
        async fn labelled(model: &str, fingerprint: &str, tier: &str, ending: &str) -> Folded {
            let envelope = serde_json::json!({
                "model": model,
                "system_fingerprint": fingerprint,
                "service_tier": tier,
            });
            let with = |choices: Value| {
                let mut body = envelope.clone();
                body["choices"] = choices;
                body.to_string()
            };
            let whole = with(serde_json::json!([
                {"message": {"content": "hi"}, "finish_reason": ending}
            ]));
            let chunks = [
                with(serde_json::json!([{"delta": {"content": "hi"}}])),
                with(serde_json::json!([{"delta": {}, "finish_reason": ending}])),
            ];
            let chunks: Vec<&str> = chunks.iter().map(String::as_str).collect();
            both(&whole, &chunks).await
        }

        /// What an endpoint calls itself is printed on a terminal and written to
        /// the log, so control characters go and the length is bounded, and a
        /// known ending still matches what it was.
        #[tokio::test]
        async fn names_an_endpoint_reports_lose_control_characters_and_are_bounded() {
            let long = "é".repeat(400);
            let folded = labelled(
                "gpt\u{1b}[31m-5\r\n",
                &long,
                "de\u{7}fault\u{0}",
                "content\u{8}_filter",
            )
            .await;

            let served = folded.served.expect("the reply names what served it");
            assert_eq!(served.model.as_deref(), Some("gpt[31m-5"));
            assert_eq!(served.system_fingerprint, Some("é".repeat(256)));
            assert_eq!(served.service_tier.as_deref(), Some("default"));
            assert_eq!(folded.finish.expect("a finish").0, "content_filter");
        }

        #[tokio::test]
        async fn a_name_at_the_bound_is_kept_whole_and_one_of_only_controls_is_absent() {
            let at_bound = "m".repeat(256);
            let folded = labelled(&at_bound, "\u{1b}\u{7}", "default", "stop").await;

            let served = folded.served.expect("the reply names what served it");
            assert_eq!(served.model, Some(at_bound));
            assert_eq!(served.system_fingerprint, None);
            assert_eq!(folded.finish.expect("a finish").0, "stop");

            let folded = labelled("gpt-5", "fp_1", "default", &"z".repeat(1_000)).await;
            assert_eq!(folded.finish.expect("a finish").0, "z".repeat(256));
        }

        /// A direction override is not a control character, yet a terminal that
        /// honours it draws the rest of the warning backwards.
        #[tokio::test]
        async fn names_an_endpoint_reports_lose_direction_overrides() {
            let folded = labelled(
                "gpt\u{202e}-5\u{2066}x\u{2069}",
                "fp\u{200f}_\u{61c}1",
                "de\u{200e}fault",
                "st\u{202a}op",
            )
            .await;

            let served = folded.served.expect("the reply names what served it");
            assert_eq!(served.model.as_deref(), Some("gpt-5x"));
            assert_eq!(served.system_fingerprint.as_deref(), Some("fp_1"));
            assert_eq!(served.service_tier.as_deref(), Some("default"));
            assert_eq!(folded.finish.expect("a finish").0, "stop");
        }

        #[test]
        fn an_error_envelope_is_cleaned_and_bounded_and_still_read_for_what_it_says() {
            let body = serde_json::json!({"error": {
                "type": "insufficient\u{1b}_quota",
                "code": "context_length_exceeded\u{0}",
                "param": "p".repeat(400),
            }});

            let error = api_error_of(&body.to_string(), "sk-test").expect("the envelope is read");

            assert_eq!(error.kind.as_deref(), Some("insufficient_quota"));
            assert_eq!(error.code.as_deref(), Some("context_length_exceeded"));
            assert_eq!(error.param, Some("p".repeat(256)));
            assert_eq!(
                api_error_of(r#"{"error":{"type":"\u001b"}}"#, "sk-test"),
                None,
                "a field of only controls says nothing"
            );
        }

        fn finish_of(deltas: &[ModelDelta]) -> &str {
            match deltas.last() {
                Some(ModelDelta::Finish { finish_reason, .. }) => finish_reason.as_str(),
                other => panic!("a reply ends in a finish: {other:?}"),
            }
        }

        #[tokio::test]
        async fn a_refusal_is_the_replys_text_and_ends_it_as_a_refusal() {
            let whole = r#"{"choices":[{"message":{"content":null,"refusal":"I can't help with that."},"finish_reason":"stop"}]}"#;
            let deltas = decode_body(whole.as_bytes()).expect("decodes");
            assert_eq!(
                deltas[0],
                ModelDelta::Text {
                    text: "I can't help with that.".into()
                }
            );
            assert_eq!(finish_of(&deltas), "refusal");

            let chunks = [
                r#"{"choices":[{"delta":{"role":"assistant","content":null,"refusal":"I can't "}}]}"#,
                r#"{"choices":[{"delta":{"refusal":"help with that."}}]}"#,
                r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
            ];
            let folded = both(whole, &chunks).await;
            assert_eq!(folded.text, "I can't help with that.");
            assert_eq!(
                folded.finish.map(|(reason, _)| reason).as_deref(),
                Some("refusal")
            );
        }

        #[tokio::test]
        async fn a_null_refusal_on_every_chunk_changes_nothing() {
            let whole = r#"{"choices":[{"message":{"content":"hi","refusal":null},"finish_reason":"stop"}]}"#;
            let chunks = [
                r#"{"choices":[{"delta":{"content":"hi","refusal":null}}]}"#,
                r#"{"choices":[{"delta":{"refusal":null},"finish_reason":"stop"}]}"#,
            ];
            let folded = both(whole, &chunks).await;
            assert_eq!(folded.text, "hi");
            assert_eq!(
                folded.finish.map(|(reason, _)| reason).as_deref(),
                Some("stop")
            );
        }

        #[tokio::test]
        async fn an_empty_refusal_is_not_a_refusal() {
            let whole =
                r#"{"choices":[{"message":{"content":"hi","refusal":""},"finish_reason":"stop"}]}"#;
            let chunks = [
                r#"{"choices":[{"delta":{"content":"hi","refusal":""}}]}"#,
                r#"{"choices":[{"delta":{"refusal":""},"finish_reason":"stop"}]}"#,
            ];
            let folded = both(whole, &chunks).await;
            assert_eq!(folded.text, "hi");
            assert_eq!(
                folded.finish.map(|(reason, _)| reason).as_deref(),
                Some("stop")
            );
        }

        #[tokio::test]
        async fn a_refusal_beside_a_tool_call_does_not_end_the_reply_as_a_refusal() {
            let whole = r#"{"choices":[{"message":{"refusal":"no","tool_calls":[{"id":"c1","type":"function","function":{"name":"bash","arguments":"{}"}}]},"finish_reason":"tool_calls"}]}"#;
            let chunks = [
                r#"{"choices":[{"delta":{"refusal":"no"}}]}"#,
                r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","function":{"name":"bash","arguments":"{}"}}]}}]}"#,
                r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#,
            ];
            let folded = both(whole, &chunks).await;
            assert_eq!(folded.calls, 1);
            assert_eq!(
                folded.finish.map(|(reason, _)| reason).as_deref(),
                Some("tool_calls")
            );
        }

        #[test]
        fn a_whole_refusal_with_no_ending_named_is_still_a_refusal() {
            let deltas =
                decode_body(br#"{"choices":[{"message":{"refusal":"no"}}]}"#).expect("decodes");
            assert_eq!(finish_of(&deltas), "refusal");
        }

        fn served_by(
            model: Option<&str>,
            fingerprint: Option<&str>,
            tier: Option<&str>,
        ) -> servo_agent_sdk::ServedBy {
            servo_agent_sdk::ServedBy {
                model: model.map(str::to_owned),
                system_fingerprint: fingerprint.map(str::to_owned),
                service_tier: tier.map(str::to_owned),
            }
        }

        fn served_deltas(deltas: &[ModelDelta]) -> Vec<&servo_agent_sdk::ServedBy> {
            deltas
                .iter()
                .filter_map(|delta| match delta {
                    ModelDelta::Served(served) => Some(served),
                    _ => None,
                })
                .collect()
        }

        #[tokio::test]
        async fn the_served_by_record_comes_once_right_before_the_finish() {
            let whole = r#"{"model":"gpt-5-2025-08-07","system_fingerprint":"fp_1","service_tier":"default","choices":[{"message":{"content":"hi"},"finish_reason":"stop"}]}"#;
            let deltas = decode_body(whole.as_bytes()).expect("decodes");
            let at = deltas.len() - 2;
            assert_eq!(
                deltas[at],
                ModelDelta::Served(served_by(
                    Some("gpt-5-2025-08-07"),
                    Some("fp_1"),
                    Some("default")
                ))
            );
            assert_eq!(served_deltas(&deltas).len(), 1);

            let streamed = streamed(&[
                r#"{"model":"gpt-5-2025-08-07","system_fingerprint":"fp_1","service_tier":"default","choices":[{"delta":{"content":"hi"}}]}"#,
                r#"{"model":"gpt-5-2025-08-07","system_fingerprint":"fp_1","service_tier":"default","choices":[{"delta":{},"finish_reason":"stop"}]}"#,
            ])
            .await;
            assert_eq!(served_deltas(&streamed).len(), 1, "{streamed:?}");
            assert!(
                matches!(streamed[streamed.len() - 2], ModelDelta::Served(_)),
                "{streamed:?}"
            );
            assert_eq!(fold(&streamed), fold(&deltas));
        }

        #[tokio::test]
        async fn a_partial_served_record_carries_only_what_was_said() {
            let whole =
                r#"{"model":"m","choices":[{"message":{"content":"hi"},"finish_reason":"stop"}]}"#;
            let chunks = [
                r#"{"model":"m","choices":[{"delta":{"content":"hi"}}]}"#,
                r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
            ];
            let folded = both(whole, &chunks).await;
            assert_eq!(folded.served, Some(served_by(Some("m"), None, None)));
        }

        #[tokio::test]
        async fn a_reply_that_names_nothing_has_no_served_record() {
            let whole = r#"{"choices":[{"message":{"content":"hi"},"finish_reason":"stop"}]}"#;
            let chunks = [
                r#"{"model":null,"system_fingerprint":"","choices":[{"delta":{"content":"hi"}}]}"#,
                r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
            ];
            let folded = both(whole, &chunks).await;
            assert_eq!(folded.served, None);
            assert!(served_deltas(&decode_body(whole.as_bytes()).unwrap()).is_empty());
        }

        /// A gateway can say the model on the first chunk, the fingerprint on a
        /// later one, and the tier only on the usage chunk after the ending.
        #[tokio::test]
        async fn served_fields_gathered_from_different_chunks_are_one_record() {
            let whole = r#"{"model":"m-2","system_fingerprint":"fp_2","service_tier":"flex","choices":[{"message":{"content":"hi"},"finish_reason":"stop"}]}"#;
            let chunks = [
                r#"{"model":"m-1","choices":[{"delta":{"content":"hi"}}]}"#,
                r#"{"model":"m-2","system_fingerprint":"fp_2","choices":[{"delta":{},"finish_reason":"stop"}]}"#,
                r#"{"model":"","choices":[],"service_tier":"flex","usage":{"prompt_tokens":1,"completion_tokens":1}}"#,
            ];
            let streamed = streamed(&chunks).await;
            assert_eq!(
                served_deltas(&streamed),
                vec![&served_by(Some("m-2"), Some("fp_2"), Some("flex"))],
                "the latest non-empty value of each field wins: {streamed:?}"
            );
            let whole = fold(&decode_body(whole.as_bytes()).unwrap());
            assert_eq!(whole.served, fold(&streamed).served);
        }

        #[tokio::test]
        async fn a_usage_only_trailing_chunk_can_carry_the_model() {
            let chunks = [
                r#"{"choices":[{"delta":{"content":"hi"}}]}"#,
                r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
                r#"{"model":"late","choices":[],"usage":{"prompt_tokens":3,"completion_tokens":1}}"#,
            ];
            let streamed = streamed(&chunks).await;
            let folded = fold(&streamed);
            assert_eq!(folded.served, Some(served_by(Some("late"), None, None)));
            assert_eq!(folded.finish.map(|(_, usage)| usage.input_tokens), Some(3));
            assert!(matches!(
                streamed[streamed.len() - 2],
                ModelDelta::Served(_)
            ));
        }

        fn text_entry(text: &str, signature: Value) -> Value {
            json!({"type": "reasoning.text", "text": text, "signature": signature, "format": "unknown", "index": 0})
        }

        fn thought_of(deltas: &[ModelDelta]) -> String {
            deltas
                .iter()
                .filter_map(|delta| match delta {
                    ModelDelta::Reasoning { text, .. } => Some(text.as_str()),
                    _ => None,
                })
                .collect()
        }

        #[tokio::test]
        async fn the_reasoning_spelling_is_read_when_reasoning_content_is_absent() {
            let whole = r#"{"choices":[{"message":{"reasoning":"counting","content":"three"},"finish_reason":"stop"}]}"#;
            let chunks = [
                r#"{"choices":[{"delta":{"reasoning":"coun"}}]}"#,
                r#"{"choices":[{"delta":{"reasoning":"ting","content":"three"}}]}"#,
                r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
            ];
            let folded = both(whole, &chunks).await;
            assert_eq!(folded.reasoning, "counting");
            assert_eq!(folded.text, "three");
            assert_eq!(folded.details, None);
        }

        #[tokio::test]
        async fn reasoning_content_wins_where_a_reply_carries_both_spellings() {
            let whole = r#"{"choices":[{"message":{"reasoning_content":"the first","reasoning":"the second"},"finish_reason":"stop"}]}"#;
            let chunks = [
                r#"{"choices":[{"delta":{"reasoning_content":"the first","reasoning":"the second"}}]}"#,
                r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
            ];
            let folded = both(whole, &chunks).await;
            assert_eq!(folded.reasoning, "the first");
        }

        /// An empty `reasoning_content` beside a real `reasoning` is the endpoint
        /// that fills in one spelling and leaves the other blank.
        #[test]
        fn an_empty_reasoning_content_does_not_hide_the_reasoning_beside_it() {
            let whole = br#"{"choices":[{"message":{"reasoning_content":"","reasoning":"kept"}}]}"#;
            assert_eq!(thought_of(&decode_body(whole).expect("decodes")), "kept");
        }

        /// The field each piece of thought says it arrived in.
        fn fields_of(deltas: &[ModelDelta]) -> Vec<Option<servo_agent_sdk::ReasoningField>> {
            deltas
                .iter()
                .filter_map(|delta| match delta {
                    ModelDelta::Reasoning { text, field, .. } if !text.is_empty() => Some(*field),
                    _ => None,
                })
                .collect()
        }

        /// Which field a thought arrived in decides whether it goes back, so it
        /// travels with the text, streamed or whole.
        #[tokio::test]
        async fn a_thought_says_when_it_arrived_as_reasoning() {
            use servo_agent_sdk::ReasoningField;
            for (spelling, field) in [
                ("reasoning", Some(ReasoningField::Reasoning)),
                ("reasoning_content", None),
            ] {
                let whole = json!({"choices": [{
                    "message": {spelling: "counting", "content": "three"},
                    "finish_reason": "stop"}]})
                .to_string();
                let chunk = |delta: Value| json!({"choices": [{"delta": delta}]}).to_string();
                let chunks = [
                    chunk(json!({spelling: "coun"})),
                    chunk(json!({spelling: "ting", "content": "three"})),
                    json!({"choices": [{"delta": {}, "finish_reason": "stop"}]}).to_string(),
                ];
                let chunks: Vec<&str> = chunks.iter().map(String::as_str).collect();

                let decoded = decode_body(whole.as_bytes()).expect("decodes");
                assert_eq!(fields_of(&decoded), [field], "{spelling}, whole");
                assert_eq!(
                    fields_of(&streamed(&chunks).await),
                    [field, field],
                    "{spelling}, streamed"
                );
            }

            let both = br#"{"choices":[{"message":{"reasoning_content":"a","reasoning":"b"}}]}"#;
            assert_eq!(fields_of(&decode_body(both).expect("decodes")), [None]);
        }

        #[tokio::test]
        async fn details_streamed_in_pieces_equal_the_details_of_a_whole_reply() {
            let sealed = json!({"type": "reasoning.encrypted", "data": "AAAA", "id": "rs_1", "format": "openai-responses-v1", "index": 1});
            let summary = json!({"type": "reasoning.summary", "summary": "weighed it", "index": 2});
            let whole = json!({"choices": [{"message": {
                "reasoning": "step one, step two",
                "reasoning_details": [
                    text_entry("step one, step two", json!("sig-1")),
                    sealed, summary,
                ],
                "content": "ok"}, "finish_reason": "stop"}]})
            .to_string();
            let chunk = |delta: Value| json!({"choices": [{"delta": delta}]}).to_string();
            let chunks = [
                chunk(
                    json!({"reasoning": "step one, ", "reasoning_details": [text_entry("step one, ", Value::Null)]}),
                ),
                chunk(
                    json!({"reasoning": "step two", "reasoning_details": [text_entry("step two", json!("sig-1"))]}),
                ),
                chunk(json!({"reasoning_details": [
                    {"type": "reasoning.encrypted", "data": "AAAA", "id": "rs_1", "format": "openai-responses-v1", "index": 1},
                    {"type": "reasoning.summary", "summary": "weighed", "index": 2},
                ]})),
                chunk(
                    json!({"reasoning_details": [{"type": "reasoning.summary", "summary": " it", "index": 2}], "content": "ok"}),
                ),
                json!({"choices": [{"delta": {}, "finish_reason": "stop"}]}).to_string(),
            ];
            let chunks: Vec<&str> = chunks.iter().map(String::as_str).collect();
            let folded = both(&whole, &chunks).await;
            let details = folded.details.expect("the details are kept");
            assert_eq!(details.len(), 3, "{details:?}");
            assert_eq!(details[0], text_entry("step one, step two", json!("sig-1")));
            assert_eq!(folded.reasoning, "step one, step two");
        }

        /// A whole body is the endpoint's finished array: two entries in it are
        /// two thoughts, however alike, and merging them would echo back a shape
        /// the endpoint never wrote.
        #[test]
        fn a_whole_bodys_reasoning_entries_are_kept_as_sent() {
            let entries = vec![
                text_entry("a", Value::Null),
                text_entry("b", json!("sig")),
                json!({"type": "reasoning.text", "id": "r2", "text": "c"}),
            ];
            let whole = json!({"choices": [{"message": {"reasoning_details": entries.clone()}}]})
                .to_string();
            let deltas = decode_body(whole.as_bytes()).expect("decodes");
            assert_eq!(fold(&deltas).details, Some(entries));
        }

        #[tokio::test]
        async fn details_with_no_text_are_kept_and_draw_no_thought() {
            let sealed = json!({"type": "reasoning.encrypted", "data": "AAAA", "id": "rs_1", "format": "f", "index": 0});
            let whole = json!({"choices": [{"message": {"content": "ok", "reasoning_details": [sealed.clone()]}, "finish_reason": "stop"}]}).to_string();
            let chunks = [
                json!({"choices": [{"delta": {"reasoning_details": [sealed.clone()]}}]})
                    .to_string(),
                json!({"choices": [{"delta": {"content": "ok"}, "finish_reason": "stop"}]})
                    .to_string(),
            ];
            let chunks: Vec<&str> = chunks.iter().map(String::as_str).collect();
            let folded = both(&whole, &chunks).await;
            assert_eq!(folded.reasoning, "");
            assert_eq!(folded.details, Some(vec![sealed]));
        }

        #[tokio::test]
        async fn empty_null_and_malformed_details_are_not_a_delta() {
            for details in ["null", "[]", r#""text""#, r#"{"type":"reasoning.text"}"#] {
                let whole = format!(
                    r#"{{"choices":[{{"message":{{"content":"hi","reasoning_details":{details}}},"finish_reason":"stop"}}]}}"#
                );
                let chunk = format!(
                    r#"{{"choices":[{{"delta":{{"content":"hi","reasoning_details":{details}}}}}]}}"#
                );
                let folded = both(
                    &whole,
                    &[
                        &chunk,
                        r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
                    ],
                )
                .await;
                assert_eq!(folded.details, None, "{details}");
                assert_eq!(folded.text, "hi");
            }
        }

        /// Every knob whose answer servo would discard, with a value that asks for it.
        fn refused_knobs() -> Vec<(&'static str, Value)> {
            vec![
                ("n", json!(2)),
                ("logprobs", json!(true)),
                ("top_logprobs", json!(5)),
                ("modalities", json!(["text", "audio"])),
                ("audio", json!({"voice": "alloy", "format": "wav"})),
                ("web_search_options", json!({})),
            ]
        }

        fn invalid_text<T>(result: Result<T>) -> String {
            match result {
                Err(Error::Invalid(text)) => text,
                Err(other) => panic!("an invalid-request error, not {other}"),
                Ok(_) => panic!("expected the knob to be refused"),
            }
        }

        #[test]
        fn a_knob_whose_answer_is_discarded_is_refused_when_the_provider_is_built() {
            for (key, value) in refused_knobs() {
                let extra = Map::from_iter([(key.to_owned(), value)]);
                let text = invalid_text(ChatCompletions::with_key(
                    &endpoint(extra),
                    "test-model",
                    "sk-test",
                ));
                assert!(text.contains(&format!("`{key}`")), "{key}: {text}");
                assert!(text.contains("remove"), "the hint says what to do: {text}");
            }
        }

        #[test]
        fn a_knob_set_by_the_request_or_a_hook_is_refused_at_encode_time() {
            for (key, value) in refused_knobs() {
                let mut request = request();
                request.params.insert(key.to_owned(), value.clone());
                let text = invalid_text(subject(Map::new()).encode(&request));
                assert!(text.contains(&format!("`{key}`")), "{key}: {text}");

                // Set after the build, which refuses it, to reach the check over
                // the merged body.
                let mut provider = subject(Map::new());
                provider.extra_body = Map::from_iter([(key.to_owned(), value)]);
                let text = invalid_text(provider.encode(&self::request()));
                assert!(text.contains(&format!("`{key}`")), "{key}: {text}");
            }
        }

        #[test]
        fn the_hint_says_why_the_answer_would_be_lost() {
            let text = invalid_text(ChatCompletions::with_key(
                &endpoint(Map::from_iter([("n".to_owned(), json!(3))])),
                "test-model",
                "sk-test",
            ));
            assert!(text.contains("one answer"), "{text}");
            let text = invalid_text(ChatCompletions::with_key(
                &endpoint(Map::from_iter([("logprobs".to_owned(), json!(true))])),
                "test-model",
                "sk-test",
            ));
            assert!(text.contains("discard"), "{text}");
        }

        #[test]
        fn one_answer_and_no_log_probabilities_are_accepted() {
            for extra in [
                Map::from_iter([("n".to_owned(), json!(1))]),
                Map::from_iter([("logprobs".to_owned(), json!(false))]),
                Map::from_iter([
                    ("n".to_owned(), json!(1)),
                    ("logprobs".to_owned(), json!(false)),
                    ("top_logprobs".to_owned(), Value::Null),
                    ("temperature".to_owned(), json!(0.2)),
                ]),
            ] {
                ChatCompletions::with_key(&endpoint(extra), "test-model", "sk-test")
                    .expect("a harmless knob builds")
                    .encode(&request())
                    .expect("and encodes");
            }
        }

        /// A refusal that the endpoint cut short, or that its filter produced, is
        /// still that ending: the refusal name is for the plain `stop`.
        #[tokio::test]
        async fn a_length_or_content_filter_ending_is_kept_as_the_endpoint_said() {
            for ending in ["length", "content_filter"] {
                let whole = format!(
                    r#"{{"choices":[{{"message":{{"refusal":"no"}},"finish_reason":"{ending}"}}]}}"#
                );
                let delta = r#"{"choices":[{"delta":{"refusal":"no"}}]}"#;
                let last =
                    format!(r#"{{"choices":[{{"delta":{{}},"finish_reason":"{ending}"}}]}}"#);
                let folded = both(&whole, &[delta, &last]).await;
                assert_eq!(
                    folded.finish.map(|(reason, _)| reason).as_deref(),
                    Some(ending)
                );
            }
        }
    }
}
