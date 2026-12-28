//! Reads a Generate Content reply: its parts, its usage, and how it ended.

use serde::Deserialize;
use serde_json::{Map, Value, json};
use servo_agent_sdk::{
    ApiError, CallId, EndpointSecrets, ErrorKind, FinishReason, ModelDelta, ProviderError,
    ProviderOpaque, ReasoningDelta, ReasoningField, Result, ServedBy, TextDelta, Usage,
};

use crate::provider::http::{self, label};

/// The reason Google gives for a key it does not know.
const INVALID_KEY: &str = "API_KEY_INVALID";

/// A whole reply, or one event of a stream, which has the same shape.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Reply {
    candidates: Vec<Candidate>,
    prompt_feedback: Option<PromptFeedback>,
    usage_metadata: Option<WireUsage>,
    model_version: Option<String>,
    error: Option<WireError>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Candidate {
    content: Content,
    finish_reason: Option<String>,
    finish_message: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Content {
    parts: Vec<Part>,
}

/// One part. A kind this build does not know has none of these fields.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Part {
    text: Option<String>,
    thought: bool,
    thought_signature: Option<String>,
    function_call: Option<FunctionCall>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct FunctionCall {
    id: String,
    name: String,
    args: Map<String, Value>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct PromptFeedback {
    block_reason: Option<String>,
}

/// The token counts so far. Each report replaces the one before it.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct WireUsage {
    prompt_token_count: u64,
    cached_content_token_count: Option<u64>,
    candidates_token_count: u64,
    thoughts_token_count: Option<u64>,
    service_tier: Option<String>,
}

impl WireUsage {
    /// The prompt count includes what the cache read, and the candidates' count
    /// leaves out the thoughts, which are billed as output.
    fn total(&self) -> Usage {
        let output = self
            .candidates_token_count
            .saturating_add(self.thoughts_token_count.unwrap_or_default());
        Usage::new(
            self.prompt_token_count,
            output,
            self.cached_content_token_count,
            None,
        )
        .with_reasoning_tokens(self.thoughts_token_count)
    }
}

#[derive(Deserialize)]
struct WireError {
    /// The status as a number. A gateway can put a word of its own here.
    #[serde(default)]
    code: Value,
    #[serde(default)]
    message: String,
    /// The kind of error, such as `INVALID_ARGUMENT`.
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    details: Vec<ErrorDetail>,
}

#[derive(Deserialize)]
struct ErrorDetail {
    #[serde(default)]
    reason: Option<String>,
}

impl WireError {
    /// The code Servo's own rules read, else the reason Google gives.
    fn code(&self, status: u16) -> Option<String> {
        if status == 402 {
            return Some("insufficient_quota".to_owned());
        }
        self.details.iter().find_map(|detail| detail.reason.clone())
    }

    fn in_stream(self) -> ProviderError {
        let message = format!("the endpoint reported an error: {}", self.message);
        let status = self.code.as_u64().and_then(|code| u16::try_from(code).ok());
        match status.filter(|status| (400..=599).contains(status)) {
            Some(status) => {
                let code = self.code(status).as_deref().map(label);
                ProviderError::Status {
                    status: status_for(status, code.as_deref()),
                    message,
                    retry_after_ms: None,
                    code,
                    error_type: self.status.as_deref().map(label),
                    param: None,
                }
            }
            // Nothing says it will not pass, and the attempt limit bounds a retry.
            None if self.code.is_null() && self.status.is_none() => ProviderError::Stream(message),
            None => ProviderError::Decode(message),
        }
    }
}

/// The status an error is reported with. Google answers a key it does not know with
/// a 400, and what Servo says about a key goes by 401.
pub(super) fn status_for(status: u16, code: Option<&str>) -> u16 {
    if status == 400 && code == Some(INVALID_KEY) {
        401
    } else {
        status
    }
}

/// The text block that the next unsigned piece of its kind joins.
#[derive(Clone, Copy)]
struct OpenBlock {
    thought: bool,
    number: u32,
}

/// One streamed reply, decoded an event at a time.
#[derive(Default)]
pub(in crate::provider) struct Decoder {
    model: Option<String>,
    usage: WireUsage,
    /// What the last event said was used, until it is passed on.
    counted: Option<Usage>,
    finish_reason: Option<String>,
    finish_message: Option<String>,
    block_reason: Option<String>,
    open: Option<OpenBlock>,
    blocks: u32,
    calls: u32,
    /// Whether the reply has any text, so a refusal without a word gets one.
    spoke: bool,
}

impl Decoder {
    fn take(&mut self, reply: Reply, out: &mut Vec<ModelDelta>) -> Result<(), ProviderError> {
        if let Some(error) = reply.error {
            return Err(error.in_stream());
        }
        self.model = reply.model_version.or(self.model.take());
        if let Some(usage) = reply.usage_metadata {
            self.counted = Some(usage.total());
            self.usage = usage;
        }
        if let Some(feedback) = reply.prompt_feedback {
            self.block_reason = feedback.block_reason.or(self.block_reason.take());
        }
        if let Some(candidate) = reply.candidates.into_iter().next() {
            for part in candidate.content.parts {
                self.part(part, out);
            }
            self.finish_reason = candidate.finish_reason.or(self.finish_reason.take());
            self.finish_message = candidate.finish_message.or(self.finish_message.take());
        }
        Ok(())
    }

    fn part(&mut self, part: Part, out: &mut Vec<ModelDelta>) {
        let opaque = part
            .thought_signature
            .filter(|signature| !signature.is_empty())
            .map(|signature| ProviderOpaque::new(json!({ "thoughtSignature": signature })));
        if let Some(call) = part.function_call {
            self.open = None;
            out.push(ModelDelta::ToolCall {
                index: self.calls,
                // Older models give a call no ID, and Servo needs one to pair the
                // call with its result.
                id: Some(CallId::new(if call.id.is_empty() {
                    format!("call_{}", crate::id::new_id_string())
                } else {
                    call.id
                })),
                name: Some(call.name),
                arguments: Some(Value::Object(call.args).to_string()),
                opaque,
            });
            self.calls = self.calls.saturating_add(1);
        } else if let Some(text) = part.text
            && (!text.is_empty() || opaque.is_some())
        {
            let number = Some(self.block(part.thought, opaque.is_some()));
            out.push(if part.thought {
                ModelDelta::Reasoning(
                    ReasoningDelta::new(text)
                        .with_field(Some(ReasoningField::Native))
                        .with_block(number)
                        .with_opaque(opaque),
                )
            } else {
                self.spoke |= !text.is_empty();
                ModelDelta::Text(TextDelta::new(text).with_block(number).with_opaque(opaque))
            });
        }
    }

    /// The number of the block a piece of text belongs to. Google wants a signature
    /// back on the exact part it came on, so a signed piece is a block of its own.
    fn block(&mut self, thought: bool, signed: bool) -> u32 {
        if let Some(open) = self.open
            && open.thought == thought
            && !signed
        {
            return open.number;
        }
        let number = self.blocks;
        self.blocks = self.blocks.saturating_add(1);
        self.open = (!signed).then_some(OpenBlock { thought, number });
        number
    }

    /// The ending in Servo's words, or the error it stands for.
    fn ending(&self, reason: &str) -> Result<String, ProviderError> {
        let detail = match self.finish_message.as_deref() {
            Some(message) if !message.is_empty() => format!("{}: {message}", label(reason)),
            _ => label(reason),
        };
        Ok(match reason {
            "STOP" if self.calls > 0 => FinishReason::TOOL_CALLS.to_owned(),
            "STOP" => FinishReason::STOP.to_owned(),
            // The second is an answer above 65,536 tokens, which Google continues
            // only in another request.
            "MAX_TOKENS" | "CONTINUATION" => FinishReason::LENGTH.to_owned(),
            "SAFETY" | "RECITATION" | "BLOCKLIST" | "PROHIBITED_CONTENT" | "SPII" => {
                FinishReason::REFUSAL.to_owned()
            }
            // The model can do better on a second try, which the transport makes
            // only while nothing of this reply has been shown.
            "MALFORMED_FUNCTION_CALL" | "MALFORMED_RESPONSE" | "UNEXPECTED_TOOL_CALL" => {
                return Err(ProviderError::Stream(format!(
                    "the model's reply could not be read ({detail})"
                )));
            }
            // The same request would fail again.
            "MISSING_THOUGHT_SIGNATURE" | "TOO_MANY_TOOL_CALLS" => {
                return Err(ProviderError::Status {
                    status: 400,
                    message: format!("the endpoint refused the request ({detail})"),
                    retry_after_ms: None,
                    code: Some(reason.to_owned()),
                    error_type: None,
                    param: None,
                });
            }
            other => label(other),
        })
    }
}

impl http::Decoder for Decoder {
    fn event(&mut self, data: &str, out: &mut Vec<ModelDelta>) -> Result<bool, ProviderError> {
        let reply = serde_json::from_str(data).map_err(|error| {
            ProviderError::Decode(format!(
                "a streamed event is not generate_content json: {error}"
            ))
        })?;
        self.take(reply, out)?;
        out.extend(self.counted.take().map(ModelDelta::Usage));
        // Nothing marks the last event, so the reply is over when the stream is.
        Ok(false)
    }

    fn finish(&mut self, out: &mut Vec<ModelDelta>) -> Result<(), ProviderError> {
        let (reason, blocked) = match (self.finish_reason.take(), self.block_reason.take()) {
            (Some(reason), _) => (self.ending(&reason)?, reason),
            // A blocked prompt has no candidate to say how it ended.
            (None, Some(reason)) => (FinishReason::REFUSAL.to_owned(), reason),
            (None, None) => return Err(http::no_ending()),
        };
        if reason == FinishReason::REFUSAL && !self.spoke {
            let text = self
                .finish_message
                .take()
                .filter(|message| !message.is_empty())
                .unwrap_or_else(|| format!("The endpoint refused to answer: {}", label(&blocked)));
            out.push(ModelDelta::Text(TextDelta::new(text)));
        }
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
        let reply = serde_json::from_slice(body).map_err(|error| {
            ProviderError::Decode(format!("the reply is not generate_content json: {error}"))
        })?;
        let mut decoder = Self::default();
        let mut deltas = Vec::new();
        decoder.take(reply, &mut deltas)?;
        decoder.finish(&mut deltas)?;
        Ok(deltas)
    }

    fn error_kind(error_type: Option<&str>, code: Option<&str>) -> Option<&'static str> {
        Some(match (error_type, code) {
            (_, Some(INVALID_KEY)) | (Some("PERMISSION_DENIED"), _) => ErrorKind::INVALID_KEY,
            (Some("UNAVAILABLE"), _) => ErrorKind::OVERLOADED,
            _ => return None,
        })
    }

    fn api_error(status: u16, body: &str, secrets: &EndpointSecrets) -> Option<Box<ApiError>> {
        #[derive(Deserialize)]
        struct Envelope {
            error: WireError,
        }
        let error = match serde_json::from_str(body) {
            Ok(Envelope { error }) if !error.code.is_string() => error,
            // Not Google's shape. A gateway can answer in its own.
            _ => return http::api_error_of(body, secrets),
        };
        // Redacted before it is cut, or a part of a key could be left at the end.
        let clean = |text: &str| label(&http::redact_error_text(secrets, text));
        let mut api_error = ApiError::default();
        api_error.code = error.code(status).as_deref().map(clean);
        api_error.kind = error.status.as_deref().map(clean);
        (api_error != ApiError::default()).then(|| Box::new(api_error))
    }
}

#[cfg(test)]
mod tests;
