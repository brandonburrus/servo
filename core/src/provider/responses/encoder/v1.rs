//! Frozen encoder version 1: the Responses API as documented on 2026-12-24.
//!
//! Every request carries the whole conversation and asks for nothing to be stored,
//! so no item refers to one the endpoint would have to remember.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde_json::{Map, Value, json};
use servo_agent_plugin_sdk::json::sorted;
use servo_agent_plugin_sdk::{
    AssistantBlock, ContentPart, Error, ModelRequest, ReasoningBlock, Result, TextBlock, ToolCall,
    WireRequest,
};

use crate::provider::chat_completions::make_strict;
use crate::provider::conversation::{
    Calls, IdRule, Writer, take_object, take_set, walk, wire_name,
};

const MAX_CALL_ID_CHARS: usize = 64;
const MAX_TOOL_NAME_CHARS: usize = 128;

const IDS: IdRule = IdRule {
    call: shortened,
    orphan: |id| shortened(id, ""),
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
    let limit = take_set(&mut params, "max_completion_tokens");
    let response_format = params.remove("response_format");
    body.extend(params);
    // Names Chat Completions has and this API refuses, even where they are null.
    for key in ["reasoning_effort", "seed", "n", "logprobs"] {
        body.remove(key);
    }

    body.insert("model".to_owned(), json!(model));
    body.insert("store".to_owned(), json!(false));
    if let Some(limit) = limit {
        body.insert("max_output_tokens".to_owned(), limit);
    }
    // A configured key wins, and a null one asks for none.
    if let Some(key) = &req.cache_key {
        body.entry("prompt_cache_key").or_insert_with(|| json!(key));
    }
    if body.get("prompt_cache_key").is_some_and(Value::is_null) {
        body.remove("prompt_cache_key");
    }
    reasoning(&mut body, req)?;
    text_format(&mut body, response_format)?;
    if req.tools.is_empty() {
        body.remove("tool_choice");
        body.remove("parallel_tool_calls");
    } else {
        body.insert("tools".to_owned(), wire_tools(req)?);
        if let Some(choice) = take_set(&mut body, "tool_choice") {
            body.insert("tool_choice".to_owned(), wire_tool_choice(choice));
        }
    }
    body.insert("input".to_owned(), Value::Array(Input::encode(req)?));
    let stream = body.get("stream").and_then(Value::as_bool).unwrap_or(true);
    body.insert("stream".to_owned(), json!(stream));

    Ok((Value::Object(body), stream))
}

/// Ask for the effort and a readable summary, beside anything the endpoint's
/// `extra_body` already has there. A `null` there asks for no such field, for a
/// model that does not reason.
fn reasoning(body: &mut Map<String, Value>, req: &ModelRequest) -> Result<()> {
    if body.get("reasoning").is_some_and(Value::is_null) {
        body.remove("reasoning");
        return Ok(());
    }
    let mut reasoning = take_object(body, "reasoning")?;
    match &req.reasoning_effort {
        Some(effort) => reasoning.insert("effort".to_owned(), json!(effort.as_str())),
        None => reasoning.remove("effort"),
    };
    reasoning.entry("summary").or_insert_with(|| json!("auto"));
    body.insert("reasoning".to_owned(), Value::Object(reasoning));
    Ok(())
}

/// Put the answer's format in `text`, where this API reads it. A `null` or a plain
/// `text` turns off one the endpoint adds to every request.
fn text_format(body: &mut Map<String, Value>, response_format: Option<Value>) -> Result<()> {
    let Some(asked) = response_format else {
        return Ok(());
    };
    let mut text = take_object(body, "text")?;
    text.remove("format");
    let format = match asked["type"].as_str() {
        Some("json_schema") => {
            let mut format = asked["json_schema"]
                .as_object()
                .cloned()
                .unwrap_or_default();
            format.insert("type".to_owned(), json!("json_schema"));
            format.entry("strict").or_insert(json!(true));
            Some(Value::Object(format))
        }
        Some("json_object") => Some(json!({ "type": "json_object" })),
        _ => None,
    };
    if let Some(format) = format {
        text.insert("format".to_owned(), format);
    }
    if !text.is_empty() {
        body.insert("text".to_owned(), Value::Object(text));
    }
    Ok(())
}

/// The tools without the wrapper Chat Completions puts around a function. `strict`
/// is always stated, because the API may turn it on where it is left out.
fn wire_tools(req: &ModelRequest) -> Result<Value> {
    let mut tools = Vec::with_capacity(req.tools.len());
    for tool in &req.tools {
        let mut tool = serde_json::to_value(tool).map_err(|error| {
            Error::Invalid(format!("the tool definition is not serializable: {error}"))
        })?;
        if req.dialect.strict_tools {
            make_strict(&mut tool);
        }
        let mut function = tool["function"].take();
        function["type"] = json!("function");
        function["strict"] = json!(req.dialect.strict_tools);
        tools.push(function);
    }
    Ok(Value::Array(tools))
}

/// A hook forces one tool in the form Chat Completions has, and this API names the
/// function one level higher.
fn wire_tool_choice(choice: Value) -> Value {
    match choice.pointer("/function/name") {
        Some(name) if choice["type"] == "function" => json!({ "type": "function", "name": name }),
        _ => choice,
    }
}

/// The conversation as a flat list of items.
struct Input<'a> {
    req: &'a ModelRequest,
    wire: Vec<Value>,
    calls: Calls,
}

impl<'a> Input<'a> {
    fn encode(req: &'a ModelRequest) -> Result<Vec<Value>> {
        let mut input = Self {
            req,
            wire: Vec::new(),
            calls: Calls::new(IDS),
        };
        if !req.system_prompt.trim().is_empty() {
            input.say("developer", json!(req.system_prompt));
        }
        walk(req, &mut input)?;
        Ok(input.wire)
    }

    fn say(&mut self, role: &str, content: Value) {
        self.wire
            .push(json!({ "type": "message", "role": role, "content": content }));
    }

    fn call(&mut self, call: &ToolCall) -> Value {
        let name = wire_name(&call.name, MAX_TOOL_NAME_CHARS);
        json!({
            "type": "function_call",
            "call_id": self.calls.write(call.call_id.as_str(), &name),
            "name": name,
            "arguments": call.arguments_raw,
        })
    }
}

impl Writer for Input<'_> {
    fn reply(&mut self, index: usize, blocks: &[AssistantBlock]) {
        let with_thinking = self.req.replay_thinking.contains(&index);
        self.calls.new_reply();
        // The thoughts since the last word or call. One with nothing after it is
        // left out: a reply cut off while it was thinking ends that way, and the
        // API says a thought goes back with the item it led to.
        let mut thoughts = Vec::new();
        for block in blocks {
            let item = match block {
                AssistantBlock::Reasoning(thought) if with_thinking => {
                    thoughts.extend(wire_reasoning(thought));
                    continue;
                }
                AssistantBlock::Text(text) if !text.text.is_empty() => wire_text(text),
                AssistantBlock::ToolCall(call) => self.call(call),
                _ => continue,
            };
            self.wire.append(&mut thoughts);
            self.wire.push(item);
        }
    }

    fn user(&mut self, content: &[ContentPart]) -> Result<()> {
        let parts = wire_parts(content, self.req)?;
        self.say("user", parts);
        Ok(())
    }

    fn developer(&mut self, content: &str) {
        self.say("developer", json!(content));
    }

    fn report(&mut self, content: &str) {
        self.say("user", json!(content));
    }

    fn result(&mut self, call_id: &str, content: &[ContentPart], _: bool) -> Result<()> {
        let output = match texts(content) {
            Some(text) => json!(text),
            None => wire_parts(content, self.req)?,
        };
        let id = self.calls.answer(call_id).id;
        self.wire
            .push(json!({ "type": "function_call_output", "call_id": id, "output": output }));
        Ok(())
    }
}

/// `id` with `suffix` on it, within the length the API allows.
fn shortened(id: &str, suffix: &str) -> String {
    let id = if id.is_empty() { "call" } else { id };
    let mut id: String = id
        .chars()
        .take(MAX_CALL_ID_CHARS.saturating_sub(suffix.len()))
        .collect();
    id.push_str(suffix);
    id
}

/// What the model said, with the phase it gave it. Without its phase a remark made
/// before a call can be taken for the final answer.
fn wire_text(text: &TextBlock) -> Value {
    let mut item = json!({ "type": "message", "role": "assistant", "content": text.text });
    if let Some(phase) = text
        .opaque
        .as_ref()
        .and_then(|opaque| opaque.value().get("phase")?.as_str())
    {
        item["phase"] = json!(phase);
    }
    item
}

/// One reasoning item as it came. The decoder keeps the item without its readable
/// text and writes each part's length in bytes in its place, and this puts the text
/// back. `None` when the two no longer fit, or for a thought of another API.
fn wire_reasoning(thought: &ReasoningBlock) -> Option<Value> {
    let mut item = thought.opaque.as_ref()?.value().clone();
    if item.get("type")?.as_str()? != "reasoning" {
        return None;
    }
    let mut rest = thought.text.as_str();
    let mut first = true;
    for key in ["summary", "content"] {
        let Some(parts) = item.get_mut(key).and_then(Value::as_array_mut) else {
            continue;
        };
        for part in parts {
            let length = usize::try_from(part.get("text")?.as_u64()?).ok()?;
            if length > 0 && !std::mem::take(&mut first) {
                rest = rest.strip_prefix("\n\n")?;
            }
            part["text"] = json!(rest.get(..length)?);
            rest = &rest[length..];
        }
    }
    rest.is_empty().then_some(item)
}

/// The text of `content` when it holds nothing else.
fn texts(content: &[ContentPart]) -> Option<String> {
    content
        .iter()
        .map(|part| match part {
            ContentPart::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn wire_parts(content: &[ContentPart], req: &ModelRequest) -> Result<Value> {
    content
        .iter()
        .map(|part| wire_part(part, req))
        .collect::<Result<_>>()
        .map(Value::Array)
}

fn wire_part(part: &ContentPart, req: &ModelRequest) -> Result<Value> {
    let data_url = |media_type: &str, blob| {
        let bytes = req.media.get(blob).ok_or_else(|| {
            Error::Invalid(format!(
                "the bytes of attachment {blob} were not supplied with the request"
            ))
        })?;
        Ok::<_, Error>(format!("data:{media_type};base64,{}", BASE64.encode(bytes)))
    };
    match part {
        ContentPart::Text { text } => Ok(json!({ "type": "input_text", "text": text })),
        ContentPart::Image {
            media_type, blob, ..
        } => Ok(json!({
            "type": "input_image",
            "image_url": data_url(media_type, blob)?,
            "detail": "auto",
        })),
        ContentPart::Document {
            media_type,
            blob,
            name,
        } if media_type == "application/pdf" => Ok(json!({
            "type": "input_file",
            "filename": name,
            "file_data": data_url(media_type, blob)?,
        })),
        ContentPart::Document { media_type, .. } => Err(Error::Invalid(format!(
            "{media_type} documents are not supported by this encoder; it sends application/pdf only"
        ))),
        ContentPart::Audio { .. } => Err(Error::Invalid(
            "audio is not supported by this encoder; use a model whose endpoint takes it"
                .to_owned(),
        )),
        _ => Err(Error::Invalid(
            "this kind of content is not supported by this encoder".to_owned(),
        )),
    }
}
