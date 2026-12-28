//! Reads a Messages reply: its content blocks, its usage, and how it ended.

use serde::Deserialize;
use serde_json::{Map, Value, json};
use servo_agent_sdk::{
    ApiError, CallId, EndpointSecrets, ErrorKind, FinishReason, ModelDelta, ProviderError,
    ProviderOpaque, ReasoningDelta, ReasoningField, Result, ServedBy, TextDelta, Usage,
};

use crate::provider::http::{self, label};

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Event {
    MessageStart {
        message: Reply,
    },
    ContentBlockStart {
        index: u32,
        content_block: Block,
    },
    ContentBlockDelta {
        index: u32,
        delta: BlockDelta,
    },
    MessageDelta {
        delta: WireEnding,
        #[serde(default)]
        usage: WireUsage,
    },
    MessageStop,
    Error {
        error: WireError,
    },
    /// `ping`, `content_block_stop`, and whatever is added later.
    #[serde(other)]
    Other,
}

/// A whole reply, or the empty one a stream opens with.
#[derive(Deserialize)]
struct Reply {
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    content: Vec<Block>,
    #[serde(flatten)]
    ending: WireEnding,
    #[serde(default)]
    usage: WireUsage,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Block {
    Text {
        text: String,
    },
    Thinking {
        #[serde(default)]
        thinking: String,
        #[serde(default)]
        signature: String,
    },
    RedactedThinking {
        data: String,
    },
    ToolUse {
        id: String,
        name: String,
        #[serde(default)]
        input: Map<String, Value>,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum BlockDelta {
    TextDelta {
        text: String,
    },
    InputJsonDelta {
        partial_json: String,
    },
    ThinkingDelta {
        thinking: String,
    },
    SignatureDelta {
        signature: String,
    },
    #[serde(other)]
    Other,
}

#[derive(Default, Deserialize)]
struct WireEnding {
    #[serde(default)]
    stop_reason: Option<String>,
    #[serde(default)]
    stop_details: Option<StopDetails>,
}

#[derive(Deserialize)]
struct StopDetails {
    #[serde(default)]
    explanation: Option<String>,
}

/// The token counts. A stream reports them twice, and the later report repeats
/// only some, so each is kept until it is replaced.
#[derive(Default, Deserialize)]
struct WireUsage {
    #[serde(default)]
    input_tokens: Option<u64>,
    #[serde(default)]
    output_tokens: Option<u64>,
    #[serde(default)]
    cache_creation_input_tokens: Option<u64>,
    #[serde(default)]
    cache_read_input_tokens: Option<u64>,
    #[serde(default)]
    output_tokens_details: Option<OutputDetails>,
    #[serde(default)]
    service_tier: Option<String>,
}

#[derive(Deserialize)]
struct OutputDetails {
    #[serde(default)]
    thinking_tokens: Option<u64>,
}

impl WireUsage {
    fn update(&mut self, newer: Self) {
        self.input_tokens = newer.input_tokens.or(self.input_tokens);
        self.output_tokens = newer.output_tokens.or(self.output_tokens);
        self.cache_creation_input_tokens = newer
            .cache_creation_input_tokens
            .or(self.cache_creation_input_tokens);
        self.cache_read_input_tokens = newer
            .cache_read_input_tokens
            .or(self.cache_read_input_tokens);
        self.output_tokens_details = newer
            .output_tokens_details
            .or(self.output_tokens_details.take());
        self.service_tier = newer.service_tier.or(self.service_tier.take());
    }

    /// Here `input_tokens` leaves out what the cache read and wrote, and Servo's
    /// count is the whole prompt.
    fn total(&self) -> Usage {
        let input = [
            self.input_tokens,
            self.cache_creation_input_tokens,
            self.cache_read_input_tokens,
        ]
        .into_iter()
        .flatten()
        .fold(0, u64::saturating_add);
        Usage::new(
            input,
            self.output_tokens.unwrap_or_default(),
            self.cache_read_input_tokens,
            self.cache_creation_input_tokens,
        )
        .with_reasoning_tokens(
            self.output_tokens_details
                .as_ref()
                .and_then(|details| details.thinking_tokens),
        )
    }
}

#[derive(Deserialize)]
struct WireError {
    #[serde(default, rename = "type")]
    kind: Option<String>,
    #[serde(default)]
    message: String,
    #[serde(default)]
    details: Option<ErrorDetails>,
}

#[derive(Deserialize)]
struct ErrorDetails {
    #[serde(default)]
    error_code: Option<String>,
}

impl WireError {
    fn error_code(&self) -> Option<&str> {
        self.details.as_ref()?.error_code.as_deref()
    }

    /// The code Servo's own rules read, taken from the API's code or, where it has
    /// none, from its words. The words are not a contract. Missing them costs a
    /// recovery: the failure is then reported as it came.
    fn code(&self, status: u16) -> Option<String> {
        let code = self.error_code();
        let says = |words: &str| self.message.contains(words);
        let known = if code == Some("enforced_spend_limit_reached") || status == 402 {
            "insufficient_quota"
        } else if status == 413 || (status == 400 && says("prompt is too long")) {
            "context_length_exceeded"
        } else if status == 400
            && says("thinking")
            && (says("signature")
                || says("bound to a different conversation")
                || says("cannot be modified"))
        {
            "invalid_thinking"
        } else {
            return code.map(label);
        };
        Some(known.to_owned())
    }

    /// The status this error has when it is a response and not an event. A type
    /// this build does not know has none, because a guess could repeat a request
    /// that was refused for good.
    fn status(&self) -> Option<u16> {
        Some(match self.kind.as_deref()? {
            "invalid_request_error" => 400,
            "authentication_error" => 401,
            "billing_error" => 402,
            "permission_error" => 403,
            "not_found_error" => 404,
            "conflict_error" => 409,
            "request_too_large" => 413,
            "rate_limit_error" => 429,
            "api_error" => 500,
            "timeout_error" => 504,
            "overloaded_error" => 529,
            _ => return None,
        })
    }

    fn in_stream(self) -> ProviderError {
        let message = format!("the endpoint reported an error: {}", self.message);
        match self.status() {
            Some(status) => ProviderError::Status {
                status,
                message,
                retry_after_ms: None,
                code: self.code(status),
                error_type: self.kind,
                param: None,
            },
            // Nothing says it will not pass, and the attempt limit bounds a retry.
            None if self.kind.is_none() && self.error_code().is_none() => {
                ProviderError::Stream(message)
            }
            None => ProviderError::Decode(message),
        }
    }
}

/// One streamed reply, decoded an event at a time.
#[derive(Default)]
pub(in crate::provider) struct Decoder {
    model: Option<String>,
    usage: WireUsage,
    ending: WireEnding,
    /// Whether the reply has any text, so a refusal without a word gets one.
    spoke: bool,
}

impl Decoder {
    fn open(&mut self, index: u32, block: Block, out: &mut Vec<ModelDelta>) {
        match block {
            Block::Text { text } => self.text(index, text, out),
            Block::Thinking {
                thinking,
                signature,
            } => {
                thought(index, thinking, None, out);
                sign(index, &signature, out);
            }
            Block::RedactedThinking { data } => {
                let block = json!({ "type": "redacted_thinking", "data": data });
                thought(index, String::new(), Some(block), out);
            }
            Block::ToolUse { id, name, input } => out.push(ModelDelta::ToolCall {
                index,
                id: Some(CallId::new(id)),
                name: Some(name),
                // A stream opens every call with an empty input and sends the
                // arguments after it.
                arguments: (!input.is_empty()).then(|| Value::Object(input).to_string()),
                opaque: None,
            }),
            Block::Other => {}
        }
    }

    fn text(&mut self, index: u32, text: String, out: &mut Vec<ModelDelta>) {
        if !text.is_empty() {
            self.spoke = true;
            out.push(ModelDelta::Text(
                TextDelta::new(text).with_block(Some(index)),
            ));
        }
    }
}

fn thought(index: u32, text: String, opaque: Option<Value>, out: &mut Vec<ModelDelta>) {
    if !text.is_empty() || opaque.is_some() {
        out.push(ModelDelta::Reasoning(
            ReasoningDelta::new(text)
                .with_field(Some(ReasoningField::Native))
                .with_block(Some(index))
                .with_opaque(opaque.map(ProviderOpaque::new)),
        ));
    }
}

fn sign(index: u32, signature: &str, out: &mut Vec<ModelDelta>) {
    if !signature.is_empty() {
        let opaque = json!({ "type": "thinking", "signature": signature });
        thought(index, String::new(), Some(opaque), out);
    }
}

impl http::Decoder for Decoder {
    fn event(&mut self, data: &str, out: &mut Vec<ModelDelta>) -> Result<bool, ProviderError> {
        let event = serde_json::from_str(data).map_err(|error| {
            ProviderError::Decode(format!("a streamed event is not messages json: {error}"))
        })?;
        match event {
            Event::MessageStart { message } => {
                self.model = message.model;
                self.usage.update(message.usage);
                out.push(ModelDelta::Usage(self.usage.total()));
            }
            Event::ContentBlockStart {
                index,
                content_block,
            } => self.open(index, content_block, out),
            Event::ContentBlockDelta { index, delta } => match delta {
                BlockDelta::TextDelta { text } => self.text(index, text, out),
                BlockDelta::InputJsonDelta { partial_json } if !partial_json.is_empty() => {
                    out.push(ModelDelta::ToolCall {
                        index,
                        id: None,
                        name: None,
                        arguments: Some(partial_json),
                        opaque: None,
                    });
                }
                BlockDelta::ThinkingDelta { thinking } => thought(index, thinking, None, out),
                BlockDelta::SignatureDelta { signature } => sign(index, &signature, out),
                BlockDelta::InputJsonDelta { .. } | BlockDelta::Other => {}
            },
            Event::MessageDelta { delta, usage } => {
                self.usage.update(usage);
                self.ending = delta;
            }
            Event::MessageStop => return Ok(true),
            Event::Error { error } => return Err(error.in_stream()),
            Event::Other => {}
        }
        Ok(false)
    }

    fn finish(&mut self, out: &mut Vec<ModelDelta>) -> Result<(), ProviderError> {
        let Some(reason) = self.ending.stop_reason.take() else {
            return Err(http::no_ending());
        };
        let reason = match reason.as_str() {
            "end_turn" | "stop_sequence" => FinishReason::STOP.to_owned(),
            "tool_use" => FinishReason::TOOL_CALLS.to_owned(),
            "max_tokens" | "model_context_window_exceeded" => FinishReason::LENGTH.to_owned(),
            "refusal" => {
                let explanation = self
                    .ending
                    .stop_details
                    .take()
                    .and_then(|details| details.explanation)
                    .filter(|text| !self.spoke && !text.is_empty());
                if let Some(text) = explanation {
                    out.push(ModelDelta::Text(TextDelta::new(text)));
                }
                FinishReason::REFUSAL.to_owned()
            }
            // An error, so that the calls of a reply the API says to discard are
            // never run.
            "schema_enforcement_failed" => {
                return Err(ProviderError::Stream(
                    "the reply did not match the schema it was asked for".to_owned(),
                ));
            }
            other => label(other),
        };
        let name = |text: Option<String>| text.map(|text| label(&text)).filter(|t| !t.is_empty());
        let served = ServedBy::new(
            name(self.model.take()),
            None,
            name(self.usage.service_tier.take()),
        );
        if served != ServedBy::default() {
            out.push(ModelDelta::Served(served));
        }
        out.push(ModelDelta::Finish {
            finish_reason: FinishReason::new(reason),
            usage: self.usage.total(),
        });
        Ok(())
    }

    fn body(body: &[u8]) -> Result<Vec<ModelDelta>> {
        let reply: Reply = serde_json::from_slice(body).map_err(|error| {
            ProviderError::Decode(format!("the reply is not messages json: {error}"))
        })?;
        let mut decoder = Self {
            model: reply.model,
            usage: reply.usage,
            ending: reply.ending,
            spoke: false,
        };
        let mut deltas = Vec::new();
        for (index, block) in (0..).zip(reply.content) {
            decoder.open(index, block, &mut deltas);
        }
        decoder.finish(&mut deltas)?;
        Ok(deltas)
    }

    fn error_kind(error_type: Option<&str>, _code: Option<&str>) -> Option<&'static str> {
        Some(match error_type? {
            "rate_limit_error" => ErrorKind::RATE_LIMIT,
            "overloaded_error" => ErrorKind::OVERLOADED,
            "authentication_error" => ErrorKind::INVALID_KEY,
            _ => return None,
        })
    }

    fn api_error(status: u16, body: &str, secrets: &EndpointSecrets) -> Option<Box<ApiError>> {
        #[derive(Deserialize)]
        struct Envelope {
            error: WireError,
        }
        let mut api_error = http::api_error_of(body, secrets).unwrap_or_default();
        // A 413 can come from the network in front of the API, as a page.
        let code = match serde_json::from_str::<Envelope>(body) {
            Ok(envelope) => envelope
                .error
                .code(status)
                .map(|code| http::redact_error_text(secrets, &code)),
            Err(_) => (status == 413).then(|| "context_length_exceeded".to_owned()),
        };
        api_error.code = code.or(api_error.code);
        (*api_error != ApiError::default()).then_some(api_error)
    }
}

#[cfg(test)]
mod tests;
