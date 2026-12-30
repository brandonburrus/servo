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

use servo_agent_sdk::{ReasoningDelta, TextDelta};
use std::fmt;

use async_trait::async_trait;
use futures::stream::BoxStream;
use reqwest::header::HeaderMap;
use serde::Deserialize;
use serde_json::{Map, Value};
use servo_agent_sdk::{
    CallId, FinishReason, ModelDelta, ModelRequest, ReasoningField, ServedBy, Usage, WireRequest,
};
use servo_agent_sdk::{Error, ErrorKind, Provider, ProviderError, Result};
use tokio_util::sync::CancellationToken;

use crate::config::{DEFAULT_API, Endpoint, KeySource};
use crate::provider::http::{self, Timeouts, build_headers, label};

mod encoder;

#[cfg(test)]
pub(crate) use encoder::MAX_CACHE_MARKERS;
pub(super) use encoder::make_strict;
pub(crate) use encoder::{
    ENCODER_VERSION, EncodeError, SUPPORTED_ENCODER_VERSIONS, encode_body, encode_body_at,
};

/// The headers this provider sets on every request. A request carries exactly
/// one auth scheme and one media type, so a configured one would be a silent
/// duplicate.
pub(super) const OWN_HEADERS: &[&str] = &["accept", "authorization", "content-type"];
pub(super) const OWN_HEADERS_HINT: &str = "servo sets authorization (a bearer token), \
     content-type, and accept itself";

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

impl ChatCompletions {
    /// Build the encoder with the key already in hand.
    pub fn with_key(
        endpoint: &Endpoint,
        model: impl Into<String>,
        api_key: impl Into<String>,
    ) -> Result<Self> {
        let headers = build_headers(&endpoint.headers)?;
        refuse_discarded_answers(&endpoint.extra_body)?;
        let timeouts = Timeouts::default();
        let client = crate::provider::shared_http_client(&endpoint.base_url)
            .map_err(|error| Error::Other(format!("could not build the http client: {error}")))?;
        let api_key = api_key.into();
        let secrets = servo_agent_sdk::EndpointSecrets::derive(
            Some(&endpoint.base_url),
            Some(&api_key),
            servo_agent_sdk::secret_header_values(&endpoint.headers),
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
        http::endpoint_url(&self.base_url, "/chat/completions")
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
            "{key} {why}; remove {key} from the endpoint's extra_body or the request params"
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
pub(super) fn validate_knobs(params: &Map<String, Value>, body: &Map<String, Value>) -> Result<()> {
    let set = |key: &str| params.get(key).filter(|value| !value.is_null());
    let bad = |key: &str, want: &str| {
        Err(Error::Invalid(format!(
            "{key} must be {want}; fix {key} in the model's request settings"
        )))
    };
    if let Some(value) = set("tool_choice")
        && !is_tool_choice(value)
    {
        return bad(
            "tool_choice",
            "auto, none, required, or an object with a type (and function.name for a function)",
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
            "max_tokens and max_completion_tokens are both set, and the endpoint rejects a \
             request that names both; remove max_tokens from the endpoint's extra_body or the \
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
            "response_format {want}; fix response_format in the model's request settings"
        )))
    };
    let Some(kind) = value.get("type").and_then(Value::as_str) else {
        return bad("must be an object with a type of text, json_object, or json_schema");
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
                bad("of type json_schema needs a json_schema object with a name")
            }
        }
        other => bad(&format!(
            "has an unknown type {other}; use text, json_object, or json_schema"
        )),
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
        refuse_unsendable(&self.extra_body, &req.params)?;
        encode_body(&self.model, &self.extra_body, req)
    }

    async fn send(
        &self,
        wire: WireRequest,
        cancel: CancellationToken,
    ) -> Result<BoxStream<'static, Result<ModelDelta>>> {
        let url = self.url();
        let request = self
            .client
            .post(&url)
            .headers(self.headers.clone())
            .headers(super::bearer(&self.api_key)?);
        http::send::<Reply>(request, &url, wire, cancel, &self.secrets, self.timeouts).await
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
#[derive(Default)]
pub(super) struct Reply {
    ending: Ending,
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

impl http::Decoder for Reply {
    /// Gateways put the same words in either field.
    fn error_kind(error_type: Option<&str>, code: Option<&str>) -> Option<&'static str> {
        [code, error_type]
            .into_iter()
            .flatten()
            .find_map(|word| match word {
                "rate_limit_exceeded" | "rate_limit_error" => Some(ErrorKind::RATE_LIMIT),
                "overloaded_error" => Some(ErrorKind::OVERLOADED),
                "authentication_error" => Some(ErrorKind::INVALID_KEY),
                _ => None,
            })
    }

    fn event(&mut self, data: &str, out: &mut Vec<ModelDelta>) -> Result<bool, ProviderError> {
        if data.trim() == "[DONE]" {
            return Ok(true);
        }
        let chunk: Chunk = serde_json::from_str(data).map_err(|error| {
            ProviderError::Decode(format!("a streamed chunk is not json: {error}"))
        })?;
        if let Some(error) = chunk.error {
            return Err(in_band_error(error));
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
                out.push(thought);
            }
            if let Some(text) = content.filter(|text| !text.is_empty()) {
                out.push(ModelDelta::Text(TextDelta::new(text)));
            }
            // A refusal is the reply's text: it is what the model said instead of
            // answering, and a surface shows it the way it shows any answer.
            if let Some(text) = refusal.filter(|text| !text.is_empty()) {
                self.ending.refused = true;
                out.push(ModelDelta::Text(TextDelta::new(text)));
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
                            // Some endpoints repeat both as empty text with every piece of
                            // the arguments, which takes nothing back.
                            let named = call.function.as_ref().and_then(|f| f.name.clone());
                            out.push(ModelDelta::ToolCall {
                                index,
                                id: call.id.filter(|id| !id.is_empty()).map(CallId::new),
                                name: named.filter(|name| !name.is_empty()),
                                arguments: call.function.and_then(|f| f.arguments),
                                opaque: None,
                            });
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
                            out.push(ModelDelta::ToolCall {
                                index: 0,
                                id: named.then(|| CallId::new(LEGACY_CALL_ID)),
                                name: named.then(|| self.legacy_name.clone()),
                                arguments: call.arguments,
                                opaque: None,
                            });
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
        Ok(false)
    }

    /// Produce the one `Finish` a reply ends with.
    ///
    /// It is produced once, at the end, so a chunk carrying `finish_reason` and a
    /// later one carrying usage become a single delta with both.
    fn finish(&mut self, out: &mut Vec<ModelDelta>) -> Result<(), ProviderError> {
        // Text without an ending is not a reply. Reporting a stop here would
        // invent the one thing the stream never said.
        if self.ending.finish_reason.is_none() {
            return Err(http::no_ending());
        }
        let refused = self.ending.refused && self.shape.is_none();
        let finish_reason = canonical_finish(self.ending.finish_reason.take(), refused);
        let usage = self.ending.usage.take().map(WireUsage::into_usage);
        out.extend(served_delta(std::mem::take(&mut self.ending.served)));
        out.push(ModelDelta::Finish {
            finish_reason,
            usage: usage.unwrap_or_default(),
        });
        Ok(())
    }

    fn body(body: &[u8]) -> Result<Vec<ModelDelta>> {
        decode_body(body)
    }
}

/// The deprecated spelling of the ending that means the model made a call.
const FUNCTION_CALL_FINISH: &str = "function_call";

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
    deltas.extend(reasoning_delta(
        thought(choice.message.reasoning_content, choice.message.reasoning),
        details_of(choice.message.reasoning_details),
    ));
    if let Some(text) = choice.message.content.filter(|text| !text.is_empty()) {
        deltas.push(ModelDelta::Text(TextDelta::new(text)));
    }
    let refusal = choice.message.refusal.filter(|text| !text.is_empty());
    let refused = refusal.is_some();
    if let Some(text) = refusal {
        deltas.push(ModelDelta::Text(TextDelta::new(text)));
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
    let mut called = has_modern_calls;
    if !has_modern_calls && let Some(call) = choice.message.function_call {
        called = true;
        deltas.push(ModelDelta::ToolCall {
            index: 0,
            id: Some(CallId::new(LEGACY_CALL_ID)),
            name: Some(call.name),
            arguments: Some(call.arguments.unwrap_or_default()),
            opaque: None,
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
        ModelDelta::Reasoning(
            ReasoningDelta::new(text)
                .with_details(details)
                .with_field(field),
        )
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
    #[serde(default, deserialize_with = "or_default")]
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
    #[serde(default, deserialize_with = "or_default")]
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
    #[serde(default, deserialize_with = "or_default")]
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
    #[serde(default, deserialize_with = "or_default")]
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
    #[serde(default, deserialize_with = "or_default")]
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
    #[serde(default, deserialize_with = "or_default")]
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

/// What stands there, or nothing where the endpoint says `null`: some write one for every
/// field that they have nothing to say in.
fn or_default<'de, D, T>(deserializer: D) -> std::result::Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Option::unwrap_or_default)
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
///
/// A gateway often names no type: a numeric `code` is then the HTTP status it
/// stands for, and an error with neither is a broken stream, which is tried
/// again within the retry limit. A type or code this build does not know stays
/// a decode failure, because a guess there could repeat a request the endpoint
/// refused for good.
fn in_band_error(error: WireError) -> ProviderError {
    let message = format!(
        "the endpoint reported an error: {}",
        error.message.as_deref().unwrap_or("no detail")
    );
    let code = error.code.as_deref();
    let numbered = code
        .and_then(|code| code.parse::<u16>().ok())
        .filter(|status| (400..=599).contains(status));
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
        (kind, code) => match numbered {
            Some(status) => status,
            None if kind.is_none() && code.is_none() => return ProviderError::Stream(message),
            None => return ProviderError::Decode(message),
        },
    };
    ProviderError::Status {
        status,
        message,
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
    #[serde(default, deserialize_with = "or_default")]
    prompt_tokens: u64,
    #[serde(default, deserialize_with = "or_default")]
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
