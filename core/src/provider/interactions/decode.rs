//! Reads an Interactions reply: its steps, its usage, and how it ended.

use serde::Deserialize;
use serde_json::{Map, Value, json};
use servo_agent_sdk::{
    ApiError, CallId, EndpointSecrets, ErrorKind, FinishReason, ModelDelta, ProviderError,
    ProviderOpaque, ReasoningDelta, ReasoningField, Result, ServedBy, TextDelta, Usage,
};

use crate::provider::http::{self, label};

#[derive(Deserialize)]
#[serde(tag = "event_type")]
enum Event {
    #[serde(rename = "step.start")]
    StepStart { index: u32, step: Step },
    #[serde(rename = "step.delta")]
    StepDelta { index: u32, delta: Value },
    #[serde(rename = "interaction.completed")]
    Completed { interaction: Interaction },
    #[serde(rename = "error")]
    Error { error: WireError },
    /// `interaction.created`, `step.stop`, status updates, and whatever is added
    /// later.
    #[serde(other)]
    Other,
}

/// A whole reply, or the one without steps that a stream ends with.
#[derive(Default, Deserialize)]
struct Interaction {
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    service_tier: Option<String>,
    #[serde(default)]
    steps: Vec<Step>,
    #[serde(default)]
    usage: Option<WireUsage>,
    #[serde(default)]
    errors: Vec<WireError>,
}

/// The first event of a step can already carry some of it.
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Step {
    ModelOutput {
        #[serde(default)]
        content: Vec<Value>,
    },
    Thought {
        #[serde(default)]
        summary: Vec<Value>,
        #[serde(default)]
        signature: Option<String>,
    },
    FunctionCall {
        id: String,
        name: String,
        #[serde(default)]
        arguments: Map<String, Value>,
        #[serde(default)]
        signature: Option<String>,
    },
    #[serde(other)]
    Other,
}

#[derive(Clone, Copy, Default, Deserialize)]
struct WireUsage {
    #[serde(default)]
    total_input_tokens: Option<u64>,
    #[serde(default)]
    total_cached_tokens: Option<u64>,
    #[serde(default)]
    total_output_tokens: Option<u64>,
    #[serde(default)]
    total_thought_tokens: Option<u64>,
}

impl WireUsage {
    /// Here the output leaves out the thinking, and Servo's count has it in.
    fn total(&self) -> Usage {
        let output = self.total_output_tokens.unwrap_or_default();
        Usage::new(
            self.total_input_tokens.unwrap_or_default(),
            output.saturating_add(self.total_thought_tokens.unwrap_or_default()),
            self.total_cached_tokens,
            None,
        )
        .with_reasoning_tokens(self.total_thought_tokens)
    }
}

#[derive(Default, Deserialize)]
struct WireError {
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    message: String,
}

impl WireError {
    fn code(&self) -> &str {
        self.code.as_deref().unwrap_or_default()
    }

    /// Whether Google's policies stopped the answer, which ends a turn and is not
    /// a failure of the request.
    fn is_refusal(&self) -> bool {
        matches!(
            self.code(),
            "blocklist"
                | "content_blocked"
                | "language"
                | "prohibited_content"
                | "recitation"
                | "safety"
                | "spii"
        )
    }

    /// The status this error has when it is a response and not an event. A code
    /// this build does not know has none, because a guess could repeat a request
    /// that was refused for good.
    fn status(&self) -> Option<u16> {
        Some(match self.code() {
            "failed_precondition" | "invalid_request" | "parameter_unknown" => 400,
            "authentication" => 401,
            "payment_required" => 402,
            "permission_denied" => 403,
            "model_not_found" | "not_found" => 404,
            "aborted" | "already_exists" => 409,
            "out_of_range" => 416,
            "quota_exceeded" | "rate_limit_exceeded" | "too_many_requests" => 429,
            "cancelled" => 499,
            "api_error" => 500,
            "unimplemented" => 501,
            "service_unavailable" => 503,
            "deadline_exceeded" | "gateway_timeout" => 504,
            _ => return None,
        })
    }

    fn in_stream(self) -> ProviderError {
        let message = match (self.code(), self.message.as_str()) {
            ("", "") => "the endpoint reported that the reply failed".to_owned(),
            (code, "") => format!("the endpoint reported an error: {}", label(code)),
            (_, message) => format!("the endpoint reported an error: {message}"),
        };
        match (self.status(), self.code()) {
            (Some(status), code) => ProviderError::Status {
                status,
                message,
                retry_after_ms: None,
                code: Some(known_code(code)),
                error_type: None,
                param: None,
            },
            // The model wrote the call wrong, so asking again can go better.
            (None, "malformed_function_call" | "malformed_tool_call" | "unexpected_tool_call") => {
                ProviderError::Stream(message)
            }
            (None, _) => ProviderError::Decode(message),
        }
    }
}

/// `code` in the word Servo's own rules read, where they have one. The quota is a
/// daily one, so a retry within the turn cannot succeed, and neither can one
/// without credit.
fn known_code(code: &str) -> String {
    if matches!(code, "quota_exceeded" | "payment_required") {
        "insufficient_quota".to_owned()
    } else {
        label(code)
    }
}

/// One streamed reply, decoded an event at a time.
#[derive(Default)]
pub(super) struct Decoder {
    /// How the reply ended, once it has.
    ending: Option<Interaction>,
    /// Whether the reply has any text, so a refusal without a word gets one.
    spoke: bool,
}

impl Decoder {
    fn open(&mut self, index: u32, step: Step, out: &mut Vec<ModelDelta>) {
        match step {
            Step::ModelOutput { content } => {
                for part in &content {
                    self.text(index, text_of(part), out);
                }
            }
            Step::Thought { summary, signature } => {
                // Only its text is kept, as from a stream. Anything else would sit
                // beside the signature, where redaction does not look.
                let text: String = summary.iter().map(text_of).collect();
                thought(index, &text, None, out);
                sign(index, signature.as_deref(), out);
            }
            Step::FunctionCall {
                id,
                name,
                arguments,
                signature,
            } => out.push(ModelDelta::ToolCall {
                index,
                id: Some(CallId::new(id)),
                name: Some(name),
                // A stream opens every call with no arguments and sends them after.
                arguments: (!arguments.is_empty()).then(|| Value::Object(arguments).to_string()),
                opaque: signature
                    .filter(|signature| !signature.is_empty())
                    .map(|signature| ProviderOpaque::new(json!({ "signature": signature }))),
            }),
            Step::Other => {}
        }
    }

    fn add(&mut self, index: u32, delta: &Value, out: &mut Vec<ModelDelta>) {
        match delta["type"].as_str() {
            Some("text") => self.text(index, text_of(delta), out),
            Some("thought_summary") => thought(index, text_of(&delta["content"]), None, out),
            Some("thought_signature") => sign(index, delta["signature"].as_str(), out),
            Some("arguments_delta") => {
                let arguments = delta["arguments"].as_str().unwrap_or_default();
                if !arguments.is_empty() {
                    out.push(ModelDelta::ToolCall {
                        index,
                        id: None,
                        name: None,
                        arguments: Some(arguments.to_owned()),
                        opaque: None,
                    });
                }
            }
            _ => {}
        }
    }

    fn text(&mut self, index: u32, text: &str, out: &mut Vec<ModelDelta>) {
        if !text.is_empty() {
            self.spoke = true;
            out.push(ModelDelta::Text(
                TextDelta::new(text).with_block(Some(index)),
            ));
        }
    }
}

/// The text of a content part, or nothing for a part of another kind.
fn text_of(part: &Value) -> &str {
    part["text"].as_str().unwrap_or_default()
}

fn thought(index: u32, text: &str, opaque: Option<Value>, out: &mut Vec<ModelDelta>) {
    if !text.is_empty() || opaque.is_some() {
        out.push(ModelDelta::Reasoning(
            ReasoningDelta::new(text)
                .with_field(Some(ReasoningField::Native))
                .with_block(Some(index))
                .with_opaque(opaque.map(ProviderOpaque::new)),
        ));
    }
}

fn sign(index: u32, signature: Option<&str>, out: &mut Vec<ModelDelta>) {
    let Some(signature) = signature.filter(|signature| !signature.is_empty()) else {
        return;
    };
    let step = json!({ "type": "thought", "signature": signature });
    thought(index, "", Some(step), out);
}

impl http::Decoder for Decoder {
    fn event(&mut self, data: &str, out: &mut Vec<ModelDelta>) -> Result<bool, ProviderError> {
        if data == "[DONE]" {
            return Ok(true);
        }
        let event = serde_json::from_str(data).map_err(|error| {
            ProviderError::Decode(format!(
                "a streamed event is not interactions json: {error}"
            ))
        })?;
        match event {
            Event::StepStart { index, step } => self.open(index, step, out),
            Event::StepDelta { index, delta } => self.add(index, &delta, out),
            Event::Completed { interaction } => {
                self.ending = Some(interaction);
                return Ok(true);
            }
            Event::Error { error } if error.is_refusal() => {
                self.ending = Some(refused(error));
                return Ok(true);
            }
            Event::Error { error } => {
                let unnamed = error.code().is_empty();
                return Err(match error.in_stream() {
                    // It said nothing about itself, so it is a stream that broke.
                    ProviderError::Decode(message) if unnamed => ProviderError::Stream(message),
                    error => error,
                });
            }
            Event::Other => {}
        }
        Ok(false)
    }

    fn finish(&mut self, out: &mut Vec<ModelDelta>) -> Result<(), ProviderError> {
        let Some(mut ending) = self.ending.take() else {
            return Err(http::no_ending());
        };
        let status = ending.status.take().unwrap_or_default();
        let error = (!ending.errors.is_empty()).then(|| ending.errors.swap_remove(0));
        let reason = match (status.as_str(), error) {
            (_, Some(error)) if error.is_refusal() => {
                if !self.spoke && !error.message.is_empty() {
                    out.push(ModelDelta::Text(TextDelta::new(error.message)));
                }
                FinishReason::REFUSAL.to_owned()
            }
            ("completed", _) => FinishReason::STOP.to_owned(),
            ("requires_action", _) => FinishReason::TOOL_CALLS.to_owned(),
            (status, Some(error)) => match error.in_stream() {
                // Google does not say whether it names a limit it stopped at, so
                // a code nothing is known about leaves the answer cut off.
                ProviderError::Decode(_) if status == "incomplete" => {
                    FinishReason::LENGTH.to_owned()
                }
                error => return Err(error),
            },
            ("incomplete" | "requires_continuation", None) => FinishReason::LENGTH.to_owned(),
            ("" | "cancelled" | "failed", None) => return Err(WireError::default().in_stream()),
            (other, None) => label(other),
        };
        let name = |text: Option<String>| text.map(|text| label(&text)).filter(|t| !t.is_empty());
        let served = ServedBy::new(name(ending.model), None, name(ending.service_tier));
        if served != ServedBy::default() {
            out.push(ModelDelta::Served(served));
        }
        out.push(ModelDelta::Finish {
            finish_reason: FinishReason::new(reason),
            usage: ending.usage.unwrap_or_default().total(),
        });
        Ok(())
    }

    fn body(body: &[u8]) -> Result<Vec<ModelDelta>> {
        let mut reply: Interaction = serde_json::from_slice(body).map_err(|error| {
            ProviderError::Decode(format!("the reply is not interactions json: {error}"))
        })?;
        let mut decoder = Self::default();
        let mut deltas = Vec::new();
        for (index, step) in (0..).zip(std::mem::take(&mut reply.steps)) {
            decoder.open(index, step, &mut deltas);
        }
        decoder.ending = Some(reply);
        decoder.finish(&mut deltas)?;
        Ok(deltas)
    }

    fn error_kind(_error_type: Option<&str>, code: Option<&str>) -> Option<&'static str> {
        Some(match code? {
            "rate_limit_exceeded" | "too_many_requests" => ErrorKind::RATE_LIMIT,
            "service_unavailable" => ErrorKind::OVERLOADED,
            "authentication" => ErrorKind::INVALID_KEY,
            _ => return None,
        })
    }

    fn api_error(_status: u16, body: &str, secrets: &EndpointSecrets) -> Option<Box<ApiError>> {
        let mut api_error = http::api_error_of(body, secrets)?;
        api_error.code = api_error.code.map(|code| known_code(&code));
        Some(api_error)
    }

    /// Google does not say whether a blocked answer is an event or a response.
    fn refusal(body: &str, secrets: &EndpointSecrets) -> Option<Vec<ModelDelta>> {
        let mut error = error_of(body).filter(WireError::is_refusal)?;
        error.message = http::error_excerpt(&error.message, secrets);
        let mut decoder = Self {
            ending: Some(refused(error)),
            spoke: false,
        };
        let mut deltas = Vec::new();
        decoder.finish(&mut deltas).ok()?;
        Some(deltas)
    }
}

/// The ending of a reply that `error` blocked.
fn refused(error: WireError) -> Interaction {
    Interaction {
        errors: vec![error],
        ..Interaction::default()
    }
}

fn error_of(body: &str) -> Option<WireError> {
    #[derive(Deserialize)]
    struct Envelope {
        error: WireError,
    }
    serde_json::from_str::<Envelope>(body)
        .ok()
        .map(|envelope| envelope.error)
}

#[cfg(test)]
mod tests;
