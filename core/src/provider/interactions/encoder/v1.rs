//! Frozen encoder version 1: the Interactions API as `v1` had it in December 2026.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde_json::{Map, Value, json};
use servo_agent_sdk::json::sorted;
use servo_agent_sdk::{
    AssistantBlock, ContentPart, Error, Message, ModelRequest, ReasoningBlock, Result, ToolCall,
    WireRequest,
};

use crate::provider::run_together;

/// What opens a developer message. The API's own step for one is taken by a few
/// models and never beside tool results, so it is user text, and without this line
/// the model would take it for the person's.
const DEVELOPER_PREFIX: &str =
    "The following message comes from Servo, the program running this session, not from the user.";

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

/// Remove `key` and return its value, where `null` is the same as absent.
fn take_set(map: &mut Map<String, Value>, key: &str) -> Option<Value> {
    map.remove(key).filter(|value| !value.is_null())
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
    let mut config = match take_set(body, "generation_config") {
        Some(Value::Object(config)) => config,
        Some(_) => {
            return Err(Error::Invalid(
                "generation_config must be an object; fix it in the endpoint's extra_body"
                    .to_owned(),
            ));
        }
        None => Map::new(),
    };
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
#[derive(Default)]
struct Conversation {
    steps: Vec<Value>,
    results: Vec<Value>,
    said: Vec<Value>,
    /// Every call ID already written. A result is matched to its call by ID alone,
    /// and other endpoints reuse theirs from reply to reply.
    used: BTreeSet<String>,
    /// The newest reply's calls as they were written, by the ID they had.
    open: BTreeMap<String, VecDeque<WrittenCall>>,
}

struct WrittenCall {
    id: String,
    name: String,
}

impl Conversation {
    fn encode(req: &ModelRequest) -> Result<Vec<Value>> {
        let mut conversation = Self::default();
        for (index, message) in req.messages.iter().enumerate() {
            if let Message::Assistant { blocks, .. } = message {
                conversation.end_run();
                conversation.reply(blocks, req.replay_thinking.contains(&index));
            } else {
                conversation.other(message, req)?;
            }
        }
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

    fn other(&mut self, message: &Message, req: &ModelRequest) -> Result<()> {
        match message {
            // The API has no field for who of several people spoke.
            Message::User { content, .. } => self.said.extend(wire_parts(content, req)?),
            // The lines Servo puts around the words are one text with them.
            Message::Outside { content, .. } => {
                self.said.extend(wire_parts(&run_together(content), req)?);
            }
            Message::Developer { content } => {
                self.said
                    .extend(text_part(&format!("{DEVELOPER_PREFIX}\n\n{content}")));
            }
            Message::Report { content } => self.said.extend(text_part(content)),
            Message::Tool {
                tool_call_id,
                content,
                is_error,
                ..
            } => {
                let call = self
                    .open
                    .get_mut(tool_call_id.as_str())
                    .and_then(VecDeque::pop_front);
                let mut result = json!({
                    "type": "function_result",
                    "call_id": call.as_ref().map_or(tool_call_id.as_str(), |call| &call.id),
                    "result": wire_parts(content, req)?,
                });
                if let Some(call) = call {
                    result["name"] = json!(call.name);
                }
                if *is_error {
                    result["is_error"] = json!(true);
                }
                self.results.push(result);
            }
            _ => {
                return Err(Error::Invalid(
                    "this kind of message is not supported by this encoder".to_owned(),
                ));
            }
        }
        Ok(())
    }

    fn reply(&mut self, blocks: &[AssistantBlock], with_thinking: bool) {
        self.open.clear();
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

    fn call(&mut self, call: &ToolCall, with_signature: bool) -> Value {
        let base = named(call.call_id.as_str());
        let mut id = base.to_owned();
        let mut copy = 2;
        while !self.used.insert(id.clone()) {
            id = format!("{base}_{copy}");
            copy += 1;
        }
        let name = named(&call.name);
        let mut step = json!({
            "type": "function_call",
            "id": id,
            "name": name,
            "arguments": wire_arguments(&call.arguments_raw),
        });
        if with_signature
            && let Some(signature) = call
                .opaque
                .as_ref()
                .and_then(|o| o.value().get("signature"))
        {
            step["signature"] = signature.clone();
        }
        self.open
            .entry(call.call_id.as_str().to_owned())
            .or_default()
            .push_back(WrittenCall {
                id,
                name: name.to_owned(),
            });
        step
    }
}

/// A call's ID or name, which other endpoints can leave empty.
fn named(text: &str) -> &str {
    if text.is_empty() { "_" } else { text }
}

/// A call's arguments as the object the API requires. What the model wrote may be
/// no such thing, and refusing it here would end the session at that call.
fn wire_arguments(raw: &str) -> Value {
    if raw.trim().is_empty() {
        return json!({});
    }
    match serde_json::from_str(raw) {
        Ok(Value::Object(arguments)) => Value::Object(arguments),
        _ => json!({ "invalid_arguments": raw }),
    }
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
