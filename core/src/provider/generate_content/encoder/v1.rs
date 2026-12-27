//! Frozen encoder version 1: the Generate Content API as of `v1beta`, December 2026.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde_json::{Map, Value, json};
use servo_agent_sdk::json::sorted;
use servo_agent_sdk::{
    AssistantBlock, BlobRef, ContentPart, Error, Message, ModelRequest, ProviderOpaque, Result,
    ToolCall, ToolDefinition, WireRequest,
};

use crate::provider::run_together;

/// What opens a developer message. The API has only `user` and `model`, and
/// without this line the model would take the text for the person's.
const DEVELOPER_PREFIX: &str =
    "The following message comes from Servo, the program running this session, not from the user.";

/// What Google documents for a call that has no signature because its model did not
/// make it.
const NO_SIGNATURE: &str = "skip_thought_signature_validator";

const MAX_TOOL_NAME_CHARS: usize = 128;

pub(super) fn encode_body(
    extra_body: &Map<String, Value>,
    req: &ModelRequest,
) -> Result<WireRequest> {
    let (body, stream) = body(extra_body, req)?;
    let body = serde_json::to_vec(&sorted(body))
        .map_err(|error| Error::Invalid(format!("the request body is not json: {error}")))?;
    Ok(WireRequest::new(body).with_stream(stream))
}

/// The body before its keys are put in order, and whether it asks for a stream.
pub(super) fn body(extra_body: &Map<String, Value>, req: &ModelRequest) -> Result<(Value, bool)> {
    let mut body = extra_body.clone();
    // Another API's field, which config says is never sent from here.
    body.remove("reasoning_effort");
    let mut params = req.params.clone();
    let limit = take_set(&mut params, "max_completion_tokens");
    let seed = take_set(&mut params, "seed");
    let tool_choice = take_set(&mut params, "tool_choice");
    params.remove("parallel_tool_calls");
    let response_format = params.remove("response_format");
    body.extend(params);
    // Streaming is a method of this API and not a field of its body.
    let stream = body
        .remove("stream")
        .and_then(|stream| stream.as_bool())
        .unwrap_or(true);

    let mut config = take_object(&mut body, "generationConfig")?;
    for (key, value) in [("maxOutputTokens", limit), ("seed", seed)] {
        if let Some(value) = value {
            config.insert(key.to_owned(), value);
        }
    }
    thinking_config(&mut config, req)?;
    answer_format(
        &mut config,
        response_format,
        req.dialect.google_response_format,
    );
    if !config.is_empty() {
        body.insert("generationConfig".to_owned(), Value::Object(config));
    }

    if !req.system_prompt.trim().is_empty() {
        body.insert(
            "systemInstruction".to_owned(),
            json!({ "parts": [{ "text": req.system_prompt }] }),
        );
    }
    if !req.tools.is_empty() {
        let declarations: Vec<Value> = req.tools.iter().map(wire_tool).collect();
        body.insert(
            "tools".to_owned(),
            json!([{ "functionDeclarations": declarations }]),
        );
        if let Some(calling) = calling_config(tool_choice, req.dialect.strict_tools)? {
            let mut config = take_object(&mut body, "toolConfig")?;
            config.insert("functionCallingConfig".to_owned(), calling);
            body.insert("toolConfig".to_owned(), Value::Object(config));
        }
    }
    body.insert(
        "contents".to_owned(),
        Value::Array(Conversation::encode(req)?),
    );

    Ok((Value::Object(body), stream))
}

/// Remove `key` and return its value, where `null` is the same as absent.
fn take_set(map: &mut Map<String, Value>, key: &str) -> Option<Value> {
    map.remove(key).filter(|value| !value.is_null())
}

/// Remove `key`, which the endpoint's `extra_body` may have as an object to merge
/// with.
fn take_object(map: &mut Map<String, Value>, key: &str) -> Result<Map<String, Value>> {
    match take_set(map, key) {
        Some(Value::Object(object)) => Ok(object),
        Some(_) => Err(Error::Invalid(format!(
            "{key} must be an object; fix it in the endpoint's extra_body"
        ))),
        None => Ok(Map::new()),
    }
}

/// Ask for thoughts that can be read, and for the effort. A configured `null` sends
/// nothing, for a model that does not think and refuses the field.
fn thinking_config(config: &mut Map<String, Value>, req: &ModelRequest) -> Result<()> {
    if config.get("thinkingConfig") == Some(&Value::Null) {
        config.remove("thinkingConfig");
        return Ok(());
    }
    let mut thinking = take_object(config, "thinkingConfig")?;
    thinking
        .entry("includeThoughts")
        .or_insert(Value::Bool(true));
    match &req.reasoning_effort {
        Some(effort) => thinking.insert(
            "thinkingLevel".to_owned(),
            json!(effort.as_str().to_ascii_uppercase()),
        ),
        None => thinking.remove("thinkingLevel"),
    };
    config.insert("thinkingConfig".to_owned(), Value::Object(thinking));
    Ok(())
}

/// Put the answer's shape in the config. Any `response_format`, `null` and `text`
/// included, replaces a shape the endpoint adds to every request.
fn answer_format(config: &mut Map<String, Value>, response_format: Option<Value>, newer: bool) {
    let Some(format) = response_format else {
        return;
    };
    for key in [
        "responseFormat",
        "responseJsonSchema",
        "responseMimeType",
        "responseSchema",
    ] {
        config.remove(key);
    }
    let schema = format.pointer("/json_schema/schema").cloned();
    if schema.is_none() && format["type"] != "json_object" {
        return;
    }
    if newer {
        let mut text = json!({ "mimeType": "APPLICATION_JSON" });
        if let Some(schema) = schema {
            text["schema"] = schema;
        }
        config.insert("responseFormat".to_owned(), json!({ "text": text }));
    } else {
        config.insert("responseMimeType".to_owned(), json!("application/json"));
        if let Some(schema) = schema {
            config.insert("responseJsonSchema".to_owned(), schema);
        }
    }
}

fn wire_tool(tool: &ToolDefinition) -> Value {
    json!({
        "name": tool.function.name,
        "description": tool.function.description,
        "parametersJsonSchema": tool.function.parameters,
    })
}

/// The tool choice in this API's words. `None` when nothing was asked for.
fn calling_config(choice: Option<Value>, strict: bool) -> Result<Option<Value>> {
    let word = match &choice {
        None if strict => return Ok(Some(json!({ "mode": "VALIDATED" }))),
        None => return Ok(None),
        Some(Value::String(word)) => word.as_str(),
        // The form a hook writes for Chat Completions to force one tool.
        Some(choice) if choice["type"] == "function" => {
            return Ok(Some(json!({
                "mode": "ANY",
                "allowedFunctionNames": [choice["function"]["name"]],
            })));
        }
        Some(_) => "",
    };
    let mode = match word {
        "auto" if strict => "VALIDATED",
        "auto" => "AUTO",
        "none" => "NONE",
        // Google holds these calls to the schema as well.
        "required" => "ANY",
        _ => {
            return Err(Error::Invalid(
                "the generate_content api takes a tool_choice of auto, none, required, or one \
                 function; fix tool_choice in the model's request settings"
                    .to_owned(),
            ));
        }
    };
    Ok(Some(json!({ "mode": mode })))
}

/// The conversation as it is written: replies, and between two of them one user
/// message that holds everything else.
///
/// Google refuses results that are mixed with calls, so a run is gathered whole
/// before it is written.
#[derive(Default)]
struct Conversation {
    wire: Vec<Value>,
    results: Vec<Value>,
    said: Vec<Value>,
    /// Every call ID already written. Other endpoints reuse theirs from reply to
    /// reply, and a result has to match one call.
    used: BTreeSet<String>,
    /// The newest reply's calls as they were written, by the ID they had.
    open: BTreeMap<String, VecDeque<OpenCall>>,
}

struct OpenCall {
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
        fill_in_signatures(&mut conversation.wire);
        Ok(conversation.wire)
    }

    fn end_run(&mut self) {
        let mut parts = std::mem::take(&mut self.results);
        parts.append(&mut self.said);
        if !parts.is_empty() {
            self.wire.push(json!({ "role": "user", "parts": parts }));
        }
    }

    fn other(&mut self, message: &Message, req: &ModelRequest) -> Result<()> {
        match message {
            // The API has no field for who of several people spoke.
            Message::User { content, .. } => {
                for part in content {
                    self.said.extend(wire_part(part, req)?);
                }
            }
            // The lines Servo puts around the words are one text with them.
            Message::Outside { content, .. } => {
                for part in &run_together(content) {
                    self.said.extend(wire_part(part, req)?);
                }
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
                let result = self.result(tool_call_id.as_str(), content, *is_error, req)?;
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

    fn result(
        &mut self,
        call_id: &str,
        content: &[ContentPart],
        is_error: bool,
        req: &ModelRequest,
    ) -> Result<Value> {
        let call = self
            .open
            .get_mut(call_id)
            .and_then(VecDeque::pop_front)
            .unwrap_or_else(|| OpenCall {
                id: call_id.to_owned(),
                name: wire_name(""),
            });
        let mut text = String::new();
        let mut files = Vec::new();
        for part in content {
            match part {
                ContentPart::Text { text: part } => text.push_str(part),
                part => files.extend(wire_part(part, req)?),
            }
        }
        let key = if is_error { "error" } else { "output" };
        let mut result = json!({
            "id": call.id,
            "name": call.name,
            "response": { key: text },
        });
        if !files.is_empty() {
            result["parts"] = Value::Array(files);
        }
        Ok(json!({ "functionResponse": result }))
    }

    /// Write one reply. Its thoughts and signatures go back when `with_thinking`
    /// says they are this model's own, and when the reply has a signature: one that
    /// has none broke off before it arrived.
    fn reply(&mut self, blocks: &[AssistantBlock], with_thinking: bool) {
        self.open.clear();
        let with_thinking = with_thinking && blocks.iter().any(|block| signature(block).is_some());
        let mut parts = Vec::with_capacity(blocks.len());
        for block in blocks {
            let signature = signature(block).filter(|_| with_thinking);
            let mut part = match block {
                AssistantBlock::Text(said) => {
                    if signature.is_none() && said.text.trim().is_empty() {
                        continue;
                    }
                    json!({ "text": said.text })
                }
                AssistantBlock::Reasoning(thought) if with_thinking => {
                    if signature.is_none() && thought.text.is_empty() {
                        continue;
                    }
                    json!({ "text": thought.text, "thought": true })
                }
                AssistantBlock::ToolCall(call) => self.call(call),
                _ => continue,
            };
            if let Some(signature) = signature {
                part["thoughtSignature"] = json!(signature);
            }
            parts.push(part);
        }
        if !parts.is_empty() {
            self.wire.push(json!({ "role": "model", "parts": parts }));
        }
    }

    fn call(&mut self, call: &ToolCall) -> Value {
        let base = call.call_id.as_str();
        let mut id = base.to_owned();
        let mut copy = 2;
        while !self.used.insert(id.clone()) {
            id = format!("{base}_{copy}");
            copy += 1;
        }
        let name = wire_name(&call.name);
        self.open
            .entry(base.to_owned())
            .or_default()
            .push_back(OpenCall {
                id: id.clone(),
                name: name.clone(),
            });
        json!({
            "functionCall": { "id": id, "name": name, "args": wire_args(&call.arguments_raw) },
        })
    }
}

/// Give the first call of each step in the current turn the placeholder when it has
/// no signature. Google refuses the request without one.
///
/// A turn opens at a user message with no result in it. One with both is what the
/// person said while the model worked, and Google does not say which it counts as,
/// so the steps before it keep their signatures too.
fn fill_in_signatures(wire: &mut [Value]) {
    let turn = wire
        .iter()
        .rposition(|content| {
            content["role"] == "user"
                && content["parts"]
                    .as_array()
                    .is_some_and(|parts| parts.iter().all(|p| p.get("functionResponse").is_none()))
        })
        .unwrap_or(0);
    for content in &mut wire[turn..] {
        let first_call = content["parts"]
            .as_array_mut()
            .and_then(|parts| parts.iter_mut().find(|p| p.get("functionCall").is_some()));
        if let Some(part) = first_call
            && part.get("thoughtSignature").is_none()
        {
            part["thoughtSignature"] = json!(NO_SIGNATURE);
        }
    }
}

/// The signature Google put on this block. Another API's provider data has none.
fn signature(block: &AssistantBlock) -> Option<&str> {
    let opaque = match block {
        AssistantBlock::Text(text) => &text.opaque,
        AssistantBlock::Reasoning(thought) => &thought.opaque,
        AssistantBlock::ToolCall(call) => &call.opaque,
        _ => return None,
    };
    opaque
        .as_ref()
        .map(ProviderOpaque::value)?
        .get("thoughtSignature")?
        .as_str()
}

/// `name` in the characters and length the API allows for a function.
fn wire_name(name: &str) -> String {
    let name: String = name
        .chars()
        .take(MAX_TOOL_NAME_CHARS)
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if name.is_empty() {
        "_".to_owned()
    } else {
        name
    }
}

/// A call's arguments as the object the API requires. What the model wrote may be
/// no such thing, and refusing it here would end the session at that call.
fn wire_args(raw: &str) -> Value {
    if raw.trim().is_empty() {
        return json!({});
    }
    match serde_json::from_str(raw) {
        Ok(Value::Object(args)) => Value::Object(args),
        _ => json!({ "invalid_arguments": raw }),
    }
}

/// `None` for blank text, which says nothing.
fn text_part(text: &str) -> Option<Value> {
    (!text.trim().is_empty()).then(|| json!({ "text": text }))
}

fn wire_part(part: &ContentPart, req: &ModelRequest) -> Result<Option<Value>> {
    let inline = |media_type: &str, blob: &BlobRef| {
        let bytes = req.media.get(blob).ok_or_else(|| {
            Error::Invalid(format!(
                "the bytes of attachment {blob} were not supplied with the request"
            ))
        })?;
        Ok(Some(json!({
            "inlineData": { "mimeType": media_type, "data": BASE64.encode(bytes) },
        })))
    };
    match part {
        ContentPart::Text { text } => Ok(text_part(text)),
        ContentPart::Image {
            media_type, blob, ..
        }
        | ContentPart::Audio {
            media_type, blob, ..
        } => inline(media_type, blob),
        ContentPart::Document {
            media_type, blob, ..
        } if media_type == "application/pdf" => inline(media_type, blob),
        ContentPart::Document { media_type, .. } => Err(Error::Invalid(format!(
            "{media_type} documents are not supported by this encoder; it sends application/pdf only"
        ))),
        _ => Err(Error::Invalid(
            "this kind of content is not supported by this encoder".to_owned(),
        )),
    }
}
