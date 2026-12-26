//! Reads a Responses reply: its output items, its usage, and how it ended.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::{Value, json};
use servo_agent_sdk::{
    ApiError, CallId, EndpointSecrets, ErrorKind, FinishReason, ModelDelta, ProviderError,
    ProviderOpaque, ReasoningDelta, ReasoningField, Result, ServedBy, TextDelta, Usage,
};

use crate::provider::http::{self, label};

#[derive(Deserialize)]
#[serde(tag = "type")]
enum Event {
    #[serde(rename = "response.output_item.added")]
    ItemAdded { output_index: u32, item: Value },
    #[serde(rename = "response.output_item.done")]
    ItemDone { output_index: u32, item: Value },
    #[serde(rename = "response.output_text.delta")]
    Text { output_index: u32, delta: String },
    #[serde(rename = "response.refusal.delta")]
    Refusal { output_index: u32, delta: String },
    #[serde(rename = "response.reasoning_summary_text.delta")]
    Summary {
        output_index: u32,
        #[serde(default)]
        summary_index: u32,
        delta: String,
    },
    #[serde(rename = "response.reasoning_text.delta")]
    Thought {
        output_index: u32,
        #[serde(default)]
        content_index: u32,
        delta: String,
    },
    #[serde(rename = "response.function_call_arguments.delta")]
    Arguments { output_index: u32, delta: String },
    #[serde(rename = "response.completed")]
    Completed { response: Reply },
    #[serde(rename = "response.incomplete")]
    Incomplete { response: Reply },
    #[serde(rename = "response.failed")]
    Failed { response: Reply },
    #[serde(rename = "error")]
    Error {
        #[serde(default)]
        error: Option<WireError>,
        #[serde(flatten)]
        flat: WireError,
    },
    /// Progress events, and whatever is added later.
    #[serde(other)]
    Other,
}

/// A whole reply, which also ends a stream.
#[derive(Default, Deserialize)]
struct Reply {
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    service_tier: Option<String>,
    #[serde(default)]
    output: Vec<Value>,
    #[serde(default)]
    usage: Option<WireUsage>,
    #[serde(default)]
    incomplete_details: Option<IncompleteDetails>,
    #[serde(default)]
    error: Option<WireError>,
}

#[derive(Deserialize)]
struct IncompleteDetails {
    #[serde(default)]
    reason: Option<String>,
}

/// The token counts. `input_tokens` is the whole prompt, cached or not.
#[derive(Deserialize)]
struct WireUsage {
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
    #[serde(default)]
    input_tokens_details: Option<InputDetails>,
    #[serde(default)]
    output_tokens_details: Option<OutputDetails>,
}

#[derive(Deserialize)]
struct InputDetails {
    #[serde(default)]
    cached_tokens: Option<u64>,
    #[serde(default)]
    cache_write_tokens: Option<u64>,
}

#[derive(Deserialize)]
struct OutputDetails {
    #[serde(default)]
    reasoning_tokens: Option<u64>,
}

impl WireUsage {
    fn total(self) -> Usage {
        let input = self.input_tokens_details.as_ref();
        Usage::new(
            self.input_tokens,
            self.output_tokens,
            input.and_then(|details| details.cached_tokens),
            input.and_then(|details| details.cache_write_tokens),
        )
        .with_reasoning_tokens(
            self.output_tokens_details
                .and_then(|details| details.reasoning_tokens),
        )
    }
}

#[derive(Default, Deserialize)]
struct WireError {
    #[serde(default)]
    code: Option<Value>,
    #[serde(default, rename = "type")]
    kind: Option<String>,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    param: Option<String>,
}

/// The code Servo's own rules read, for one the API has its own name for.
fn known_code(code: &str) -> Option<&'static str> {
    Some(match code {
        "invalid_encrypted_content" => "invalid_thinking",
        "billing_not_active"
        | "credit_balance_exhausted"
        | "organization_spend_limit_exceeded"
        | "project_spend_limit_exceeded"
        | "api_key_spend_limit_exceeded"
        | "organization_usage_limit_exceeded" => "insufficient_quota",
        _ => return None,
    })
}

impl WireError {
    /// The status this error has when it is a response and not an event. A code
    /// this build does not know has none, because a guess could repeat a request
    /// that was refused for good.
    fn status(&self, code: Option<&str>) -> Option<u16> {
        Some(match (code, self.kind.as_deref()) {
            (Some("context_length_exceeded" | "invalid_thinking" | "invalid_prompt"), _) => 400,
            // The API has over a dozen, all for an image it could not use.
            (Some(code), _) if code.contains("image") => 400,
            (Some("misalignment_policy_violation"), _) => 403,
            (Some("insufficient_quota" | "rate_limit_exceeded" | "slow_down"), _)
            | (_, Some("insufficient_quota" | "rate_limit_error")) => 429,
            (Some("server_error"), _) => 500,
            (Some("server_is_overloaded"), _) => 503,
            (_, Some("invalid_request_error")) => 400,
            (_, Some("authentication_error")) => 401,
            (_, Some("permission_error")) => 403,
            (_, Some("not_found_error")) => 404,
            (_, Some("server_error")) => 500,
            _ => return None,
        })
    }

    fn in_stream(self) -> ProviderError {
        let message = format!(
            "the endpoint reported an error: {}",
            self.message.as_deref().unwrap_or("no detail")
        );
        let code = match &self.code {
            Some(Value::String(code)) => {
                Some(known_code(code).map_or_else(|| label(code), Into::into))
            }
            Some(Value::Number(code)) => Some(code.to_string()),
            _ => None,
        };
        match self.status(code.as_deref()) {
            Some(status) => ProviderError::Status {
                status,
                message,
                retry_after_ms: None,
                code,
                error_type: self.kind,
                param: self.param,
            },
            // It said nothing about itself, so it is a stream that broke.
            None if code.is_none() && self.kind.is_none() => ProviderError::Stream(message),
            None => ProviderError::Decode(message),
        }
    }
}

/// What has been handed out of one output item so far.
#[derive(Default)]
struct Item {
    /// Its text, thought, or arguments.
    said: String,
    /// Whether a call's ID and name have been handed out.
    named: bool,
    /// The part of a thought the last piece belongs to.
    part: Option<(&'static str, u32)>,
}

/// One streamed reply, decoded an event at a time.
///
/// Every item is sent twice: in pieces, and whole once it is done. The whole one
/// adds whatever the pieces left out, so an endpoint that sends few pieces or none
/// reads the same.
#[derive(Default)]
pub(in crate::provider) struct Decoder {
    items: BTreeMap<u32, Item>,
    refused: bool,
    called: bool,
    reply: Reply,
}

impl Decoder {
    fn text(&mut self, index: u32, text: &str, out: &mut Vec<ModelDelta>) {
        if !text.is_empty() {
            self.items.entry(index).or_default().said.push_str(text);
            out.push(ModelDelta::Text(
                TextDelta::new(text).with_block(Some(index)),
            ));
        }
    }

    fn thought(
        &mut self,
        index: u32,
        part: (&'static str, u32),
        text: &str,
        out: &mut Vec<ModelDelta>,
    ) {
        if text.is_empty() {
            return;
        }
        let item = self.items.entry(index).or_default();
        let opens_a_part = item.part.replace(part) != Some(part) && !item.said.is_empty();
        let text = format!("{}{text}", if opens_a_part { "\n\n" } else { "" });
        item.said.push_str(&text);
        out.push(ModelDelta::Reasoning(
            ReasoningDelta::new(text)
                .with_field(Some(ReasoningField::Native))
                .with_block(Some(index)),
        ));
    }

    fn arguments(&mut self, index: u32, arguments: &str, out: &mut Vec<ModelDelta>) {
        if !arguments.is_empty() {
            self.items
                .entry(index)
                .or_default()
                .said
                .push_str(arguments);
            out.push(ModelDelta::ToolCall {
                index,
                id: None,
                name: None,
                arguments: Some(arguments.to_owned()),
                opaque: None,
            });
        }
    }

    fn call(&mut self, index: u32, item: &Value, out: &mut Vec<ModelDelta>) {
        self.called = true;
        let field = |key: &str| item[key].as_str().map(str::to_owned);
        if !std::mem::replace(&mut self.items.entry(index).or_default().named, true) {
            out.push(ModelDelta::ToolCall {
                index,
                id: field("call_id").map(CallId::new),
                name: field("name"),
                arguments: None,
                opaque: None,
            });
        }
    }

    /// What of `whole` has not been handed out yet. Nothing when the pieces said
    /// something else: what is on the screen stays.
    fn unsaid<'a>(&self, index: u32, whole: &'a str) -> &'a str {
        let said = self.items.get(&index).map_or("", |item| &item.said);
        whole.strip_prefix(said).unwrap_or_default()
    }

    fn done(&mut self, index: u32, mut item: Value, out: &mut Vec<ModelDelta>) {
        match item["type"].as_str() {
            Some("message") => {
                let mut whole = String::new();
                for part in item["content"].as_array().into_iter().flatten() {
                    let refusal = part["refusal"].as_str();
                    self.refused |= refusal.is_some();
                    whole.push_str(part["text"].as_str().or(refusal).unwrap_or_default());
                }
                let rest = self.unsaid(index, &whole);
                self.text(index, rest, out);
                if let Some(phase @ ("commentary" | "final_answer")) = item["phase"].as_str()
                    && self.items.contains_key(&index)
                {
                    let phase = ProviderOpaque::new(json!({ "phase": phase }));
                    out.push(ModelDelta::Text(
                        TextDelta::new("")
                            .with_block(Some(index))
                            .with_opaque(Some(phase)),
                    ));
                }
            }
            Some("function_call") => {
                self.call(index, &item, out);
                let rest = self.unsaid(index, item["arguments"].as_str().unwrap_or_default());
                self.arguments(index, rest, out);
            }
            Some("reasoning") => {
                let whole = set_text_aside(&mut item);
                let rest = self.unsaid(index, &whole);
                if !rest.is_empty() {
                    self.items.entry(index).or_default().said.push_str(rest);
                    out.push(ModelDelta::Reasoning(
                        ReasoningDelta::new(rest)
                            .with_field(Some(ReasoningField::Native))
                            .with_block(Some(index)),
                    ));
                }
                let said = self.items.get(&index).map_or("", |item| &item.said);
                if said == whole && can_go_back(&item) {
                    out.push(ModelDelta::Reasoning(
                        ReasoningDelta::new("")
                            .with_block(Some(index))
                            .with_opaque(Some(ProviderOpaque::new(item))),
                    ));
                }
            }
            _ => {}
        }
    }
}

/// Take the readable text out of a reasoning item, leaving each part's length in
/// bytes for the encoder to put it back by.
///
/// The text is the block's own, where a redaction finds it. Provider data is shown
/// on the live stream as it came.
fn set_text_aside(item: &mut Value) -> String {
    let mut whole = String::new();
    for key in ["summary", "content"] {
        let parts = item.get_mut(key).and_then(Value::as_array_mut);
        for part in parts.into_iter().flatten() {
            let Some(part) = part.as_object_mut() else {
                continue;
            };
            let text = part.get("text").and_then(Value::as_str).unwrap_or_default();
            if !text.is_empty() && !whole.is_empty() {
                whole.push_str("\n\n");
            }
            whole.push_str(text);
            let length = text.len();
            part.insert("text".to_owned(), json!(length));
        }
    }
    whole
}

/// Whether an item holds anything the model can read again. Its ID names nothing
/// where nothing is stored, and a summary is only for people.
fn can_go_back(item: &Value) -> bool {
    item["encrypted_content"]
        .as_str()
        .is_some_and(|content| !content.is_empty())
        || item["content"]
            .as_array()
            .is_some_and(|content| !content.is_empty())
}

impl http::Decoder for Decoder {
    /// The event that ends a stream repeats the whole reply, encrypted thinking
    /// and all, which a long one takes past the usual bound.
    const MAX_EVENT_BYTES: usize = 4 * http::MAX_EVENT_BYTES;

    fn event(&mut self, data: &str, out: &mut Vec<ModelDelta>) -> Result<bool, ProviderError> {
        let event = serde_json::from_str(data).map_err(|error| {
            ProviderError::Decode(format!("a streamed event is not responses json: {error}"))
        })?;
        let (status, reply) = match event {
            Event::ItemAdded { output_index, item } => {
                if item["type"] == "function_call" {
                    self.call(output_index, &item, out);
                }
                return Ok(false);
            }
            Event::ItemDone { output_index, item } => {
                self.done(output_index, item, out);
                return Ok(false);
            }
            Event::Text {
                output_index,
                delta,
            } => {
                self.text(output_index, &delta, out);
                return Ok(false);
            }
            Event::Refusal {
                output_index,
                delta,
            } => {
                self.refused = true;
                self.text(output_index, &delta, out);
                return Ok(false);
            }
            Event::Summary {
                output_index,
                summary_index,
                delta,
            } => {
                self.thought(output_index, ("summary", summary_index), &delta, out);
                return Ok(false);
            }
            Event::Thought {
                output_index,
                content_index,
                delta,
            } => {
                self.thought(output_index, ("content", content_index), &delta, out);
                return Ok(false);
            }
            Event::Arguments {
                output_index,
                delta,
            } => {
                self.arguments(output_index, &delta, out);
                return Ok(false);
            }
            Event::Error { error, flat } => return Err(error.unwrap_or(flat).in_stream()),
            Event::Other => return Ok(false),
            Event::Completed { response } => ("completed", response),
            Event::Incomplete { response } => ("incomplete", response),
            Event::Failed { response } => ("failed", response),
        };
        self.reply = reply;
        self.reply.status = Some(status.to_owned());
        Ok(true)
    }

    fn finish(&mut self, out: &mut Vec<ModelDelta>) -> Result<(), ProviderError> {
        let reply = std::mem::take(&mut self.reply);
        let reason = match reply.status.as_deref() {
            Some("completed") if self.called => FinishReason::TOOL_CALLS.to_owned(),
            Some("completed") if self.refused => FinishReason::REFUSAL.to_owned(),
            Some("completed") => FinishReason::STOP.to_owned(),
            Some("incomplete") => {
                match reply.incomplete_details.and_then(|details| details.reason) {
                    Some(reason) if reason == "max_output_tokens" => {
                        FinishReason::LENGTH.to_owned()
                    }
                    Some(reason) => label(&reason),
                    None => "incomplete".to_owned(),
                }
            }
            Some("failed") => return Err(reply.error.unwrap_or_default().in_stream()),
            _ => return Err(http::no_ending()),
        };
        let name = |text: Option<String>| text.map(|text| label(&text)).filter(|t| !t.is_empty());
        let served = ServedBy::new(name(reply.model), None, name(reply.service_tier));
        if served != ServedBy::default() {
            out.push(ModelDelta::Served(served));
        }
        out.push(ModelDelta::Finish {
            finish_reason: FinishReason::new(reason),
            usage: reply.usage.map(WireUsage::total).unwrap_or_default(),
        });
        Ok(())
    }

    fn body(body: &[u8]) -> Result<Vec<ModelDelta>> {
        let mut reply: Reply = serde_json::from_slice(body).map_err(|error| {
            ProviderError::Decode(format!("the reply is not responses json: {error}"))
        })?;
        let mut deltas = Vec::new();
        let mut decoder = Self::default();
        for (index, item) in (0..).zip(std::mem::take(&mut reply.output)) {
            decoder.done(index, item, &mut deltas);
        }
        decoder.reply = reply;
        decoder.finish(&mut deltas)?;
        Ok(deltas)
    }

    fn error_kind(error_type: Option<&str>, code: Option<&str>) -> Option<&'static str> {
        Some(match (code, error_type) {
            (Some("rate_limit_exceeded" | "slow_down"), _) => ErrorKind::RATE_LIMIT,
            (Some("server_is_overloaded"), _) => ErrorKind::OVERLOADED,
            (_, Some("rate_limit_error")) => ErrorKind::RATE_LIMIT,
            (_, Some("authentication_error")) => ErrorKind::INVALID_KEY,
            _ => return None,
        })
    }

    fn api_error(_status: u16, body: &str, secrets: &EndpointSecrets) -> Option<Box<ApiError>> {
        let mut api_error = http::api_error_of(body, secrets)?;
        if let Some(known) = api_error.code.as_deref().and_then(known_code) {
            api_error.code = Some(known.to_owned());
        }
        Some(api_error)
    }
}

#[cfg(test)]
mod tests;
