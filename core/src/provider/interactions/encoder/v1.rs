//! Frozen encoder version 1: the Interactions API as `v1` had it in December 2026.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde_json::{Map, Value, json};
use servo_agent_plugin_sdk::json::sorted;
use servo_agent_plugin_sdk::{
    AssistantBlock, ContentPart, Error, ModelRequest, ReasoningBlock, Result, ToolCall, WireRequest,
};

use crate::provider::conversation::{
    Calls, IdRule, Writer, developer_text, object_arguments, take_object, take_set, walk,
};

/// An ID goes as it was. An empty one is `_` on a call, and stays empty on a result
/// that answers none.
const IDS: IdRule = IdRule {
    call: |id, suffix| format!("{}{suffix}", named(id)),
    orphan: str::to_owned,
};

pub(super) fn encode_body(
    model: &str,
    extra_body: &Map<String, Value>,
    req: &ModelRequest,
) -> Result<WireRequest> {
    let (body, stream) = body(model, extra_body, req)?;
    let body = serde_json::to_vec(&sorted(body))
        .map_err(|error| Error::Invalid(format!("the request body is not json: {error}")))?;
    Ok(WireRequest::new(body).with_stream(stream))
}

/// The body before its keys are put in order, and whether it asks for a stream.
pub(super) fn body(
    model: &str,
    extra_body: &Map<String, Value>,
    req: &ModelRequest,
) -> Result<(Value, bool)> {
    let mut body = extra_body.clone();
    let mut params = req.params.clone();
    let knobs = Knobs {
        limit: take_set(&mut params, "max_completion_tokens"),
        seed: take_set(&mut params, "seed"),
        tool_choice: take_set(&mut params, "tool_choice"),
    };
    // The API has no such setting. The provider refuses `false`, and `true` is what
    // the API does anyway.
    params.remove("parallel_tool_calls");
    let response_format = params.remove("response_format");
    body.extend(params);
    // The name Chat Completions has for the effort, which this API does not take.
    body.remove("reasoning_effort");

    body.insert("model".to_owned(), json!(model));
    body.insert("store".to_owned(), json!(false));
    generation_config(&mut body, req, knobs)?;
    // A `null` turns off a format the endpoint adds to every request. `text` is
    // the plain reply, which here is having no format at all.
    if let Some(format) = response_format {
        body.remove("response_format");
        if let Some(format) = wire_format(&format) {
            body.insert("response_format".to_owned(), format);
        }
    }
    if !req.system_prompt.trim().is_empty() {
        body.insert("system_instruction".to_owned(), json!(req.system_prompt));
    }
    if !req.tools.is_empty() {
        let tools = req.tools.iter().map(|tool| {
            json!({
                "type": "function",
                "name": tool.function.name,
                "description": tool.function.description,
                "parameters": tool.function.parameters,
            })
        });
        body.insert("tools".to_owned(), tools.collect());
    }
    body.insert("input".to_owned(), Value::Array(Conversation::encode(req)?));
    let stream = body.get("stream").and_then(Value::as_bool).unwrap_or(true);
    body.insert("stream".to_owned(), json!(stream));

    Ok((Value::Object(body), stream))
}

/// The settings this API keeps in `generation_config`.
struct Knobs {
    limit: Option<Value>,
    seed: Option<Value>,
    tool_choice: Option<Value>,
}

/// Put Servo's settings in `generation_config`, beside anything the endpoint's
/// `extra_body` already has there.
fn generation_config(
    body: &mut Map<String, Value>,
    req: &ModelRequest,
    knobs: Knobs,
) -> Result<()> {
    let mut config = take_object(body, "generation_config")?;
    // Summaries are off unless asked for. A configured `null` sends no such field,
    // for a model that refuses it.
    if !config.contains_key("thinking_summaries") {
        config.insert("thinking_summaries".to_owned(), json!("auto"));
    }
    config.remove("thinking_level");
    if let Some(effort) = &req.reasoning_effort {
        config.insert("thinking_level".to_owned(), json!(effort.as_str()));
    }
    let configured = take_set(&mut config, "tool_choice");
    if !req.tools.is_empty() {
        let choice = wire_tool_choice(knobs.tool_choice.or(configured), req.dialect.strict_tools);
        config.extend(choice.map(|choice| ("tool_choice".to_owned(), choice)));
    }
    for (key, value) in [("max_output_tokens", knobs.limit), ("seed", knobs.seed)] {
        config.extend(value.map(|value| (key.to_owned(), value)));
    }
    config.retain(|_, value| !value.is_null());
    if !config.is_empty() {
        body.insert("generation_config".to_owned(), Value::Object(config));
    }
    Ok(())
}

/// The tool choice in this API's words. `None` when nothing was asked for.
fn wire_tool_choice(choice: Option<Value>, strict: bool) -> Option<Value> {
    match choice {
        // `validated` is `auto` with every call held to its schema, which `any`
        // does as well.
        None if strict => Some(json!("validated")),
        Some(choice) if strict && choice == "auto" => Some(json!("validated")),
        Some(choice) if choice == "required" => Some(json!("any")),
        // The form a hook writes for Chat Completions to force one tool.
        Some(choice) if choice["type"] == "function" => Some(json!({
            "allowed_tools": { "mode": "any", "tools": [choice["function"]["name"]] }
        })),
        choice => choice,
    }
}

/// The answer's format in this API's words. `None` for plain text.
fn wire_format(format: &Value) -> Option<Value> {
    let mut wire = json!({ "type": "text", "mime_type": "application/json" });
    match format["type"].as_str()? {
        "json_object" => {}
        "json_schema" => wire["schema"] = format.pointer("/json_schema/schema")?.clone(),
        _ => return None,
    }
    Some(wire)
}

/// The conversation as steps: those of each reply in the order they came, and
/// between two replies the results of its calls and then one step for the rest.
///
/// The API's own step for a developer message is taken by a few models and never
/// beside tool results, so it is user text.
struct Conversation<'a> {
    req: &'a ModelRequest,
    steps: Vec<Value>,
    results: Vec<Value>,
    said: Vec<Value>,
    calls: Calls,
}

impl<'a> Conversation<'a> {
    fn encode(req: &'a ModelRequest) -> Result<Vec<Value>> {
        let mut conversation = Self {
            req,
            steps: Vec::new(),
            results: Vec::new(),
            said: Vec::new(),
            calls: Calls::new(IDS),
        };
        walk(req, &mut conversation)?;
        conversation.end_run();
        Ok(conversation.steps)
    }

    fn end_run(&mut self) {
        self.steps.append(&mut self.results);
        if !self.said.is_empty() {
            let content = std::mem::take(&mut self.said);
            self.steps
                .push(json!({ "type": "user_input", "content": content }));
        }
    }

    fn call(&mut self, call: &ToolCall, with_signature: bool) -> Value {
        let name = named(&call.name);
        let mut step = json!({
            "type": "function_call",
            "id": self.calls.write(call.call_id.as_str(), name),
            "name": name,
            "arguments": object_arguments(&call.arguments_raw),
        });
        if with_signature
            && let Some(signature) = call
                .opaque
                .as_ref()
                .and_then(|o| o.value().get("signature"))
        {
            step["signature"] = signature.clone();
        }
        step
    }
}

impl Writer for Conversation<'_> {
    fn reply(&mut self, index: usize, blocks: &[AssistantBlock]) {
        self.end_run();
        self.calls.new_reply();
        let with_thinking = self.req.replay_thinking.contains(&index);
        for block in blocks {
            match block {
                AssistantBlock::Text(text) => {
                    if let Some(part) = text_part(&text.text) {
                        self.steps
                            .push(json!({ "type": "model_output", "content": [part] }));
                    }
                }
                AssistantBlock::Reasoning(thought) if with_thinking => {
                    self.steps.extend(wire_thought(thought));
                }
                AssistantBlock::ToolCall(call) => {
                    let step = self.call(call, with_thinking);
                    self.steps.push(step);
                }
                _ => {}
            }
        }
    }

    fn user(&mut self, content: &[ContentPart]) -> Result<()> {
        self.said.extend(wire_parts(content, self.req)?);
        Ok(())
    }

    fn developer(&mut self, content: &str) {
        self.said.extend(text_part(&developer_text(content)));
    }

    fn report(&mut self, content: &str) {
        self.said.extend(text_part(content));
    }

    fn result(&mut self, call_id: &str, content: &[ContentPart], is_error: bool) -> Result<()> {
        let call = self.calls.answer(call_id);
        let mut result = json!({
            "type": "function_result",
            "call_id": call.id,
            "result": wire_parts(content, self.req)?,
        });
        if let Some(name) = call.name {
            result["name"] = json!(name);
        }
        if is_error {
            result["is_error"] = json!(true);
        }
        self.results.push(result);
        Ok(())
    }
}

/// A call's ID or name, which other endpoints can leave empty.
fn named(text: &str) -> &str {
    if text.is_empty() { "_" } else { text }
}

/// One thought with its signature. `None` for thinking that is not this API's.
fn wire_thought(thought: &ReasoningBlock) -> Option<Value> {
    let mut step = thought.opaque.as_ref()?.value().as_object()?.clone();
    if step.get("type")? != "thought" {
        return None;
    }
    if let Some(part) = text_part(&thought.text) {
        step.insert("summary".to_owned(), json!([part]));
    }
    Some(Value::Object(step))
}

/// `None` for blank text, which says nothing.
fn text_part(text: &str) -> Option<Value> {
    (!text.trim().is_empty()).then(|| json!({ "type": "text", "text": text }))
}

fn wire_parts(content: &[ContentPart], req: &ModelRequest) -> Result<Vec<Value>> {
    let mut parts = Vec::with_capacity(content.len());
    for part in content {
        parts.extend(wire_part(part, req)?);
    }
    Ok(parts)
}

fn wire_part(part: &ContentPart, req: &ModelRequest) -> Result<Option<Value>> {
    let (kind, media_type, blob) = match part {
        ContentPart::Text { text } => return Ok(text_part(text)),
        ContentPart::Image {
            media_type, blob, ..
        } => ("image", media_type, blob),
        ContentPart::Document {
            media_type, blob, ..
        } if media_type == "application/pdf" => ("document", media_type, blob),
        ContentPart::Document { media_type, .. } => {
            return Err(Error::Invalid(format!(
                "{media_type} documents are not supported by this encoder; it sends application/pdf only"
            )));
        }
        ContentPart::Audio {
            media_type, blob, ..
        } => ("audio", media_type, blob),
        _ => {
            return Err(Error::Invalid(
                "this kind of content is not supported by this encoder".to_owned(),
            ));
        }
    };
    let bytes = req.media.get(blob).ok_or_else(|| {
        Error::Invalid(format!(
            "the bytes of attachment {blob} were not supplied with the request"
        ))
    })?;
    Ok(Some(json!({
        "type": kind,
        "mime_type": media_type,
        "data": BASE64.encode(bytes),
    })))
}
