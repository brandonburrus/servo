//! Frozen encoder version 1: the Messages API as of `anthropic-version: 2026-10-21`.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde_json::{Map, Value, json};
use servo_agent_plugin_sdk::json::sorted;
use servo_agent_plugin_sdk::{
    AssistantBlock, ContentPart, Error, Message, ModelRequest, ReasoningBlock, Result, ToolCall,
    ToolDefinition, WireRequest,
};

use crate::provider::conversation::{
    Calls, IdRule, Writer, developer_text, object_arguments, take_object, take_set, walk, wire_name,
};

/// The output limit when neither the config nor the catalog knows one. Every
/// Claude model allows at least this much.
const FALLBACK_OUTPUT_LIMIT: u64 = 8_192;

const MAX_TOOL_NAME_CHARS: usize = 200;
const MAX_DOCUMENT_TITLE_CHARS: usize = 500;

/// The API takes only letters, digits, `_`, and `-` in an ID, and no empty one.
const IDS: IdRule = IdRule {
    call: |id, suffix| format!("{}{suffix}", wire_name(id, usize::MAX)),
    orphan: |id| wire_name(id, usize::MAX),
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
    let configured_limit = take_set(&mut params, "max_completion_tokens");
    let tool_choice = take_set(&mut params, "tool_choice");
    let parallel = take_set(&mut params, "parallel_tool_calls");
    let response_format = params.remove("response_format");
    body.extend(params);

    body.insert("model".to_owned(), json!(model));
    let limit = configured_limit
        .or_else(|| take_set(&mut body, "max_tokens"))
        .unwrap_or_else(|| json!(req.max_output_tokens.unwrap_or(FALLBACK_OUTPUT_LIMIT)));
    body.insert("max_tokens".to_owned(), limit);

    // A configured `thinking` is the person naming a model this build does not
    // know, and a null one asks for no such field.
    match body.get("thinking") {
        Some(Value::Null) => {
            body.remove("thinking");
        }
        Some(_) => {}
        None if takes_only_a_budget(model) => {}
        None => {
            body.insert(
                "thinking".to_owned(),
                json!({ "type": "adaptive", "display": "summarized" }),
            );
        }
    }
    output_config(&mut body, req, response_format)?;

    let cache = req.cache_markers.then(|| {
        let mut control = json!({ "type": "ephemeral" });
        if let Some(ttl) = req.cache_ttl {
            control["ttl"] = json!(ttl.as_str());
        }
        control
    });
    if !req.system_prompt.trim().is_empty() {
        let system = match &cache {
            None => json!(req.system_prompt),
            Some(control) => json!([{
                "type": "text",
                "text": req.system_prompt,
                "cache_control": control,
            }]),
        };
        body.insert("system".to_owned(), system);
    }
    if let Some(control) = &cache {
        body.insert("cache_control".to_owned(), control.clone());
    }

    if !req.tools.is_empty() {
        let tools = req
            .tools
            .iter()
            .map(|tool| wire_tool(tool, req.dialect.strict_tools))
            .collect();
        body.insert("tools".to_owned(), Value::Array(tools));
        let choice = wire_tool_choice(
            tool_choice.or_else(|| body.remove("tool_choice")),
            parallel == Some(Value::Bool(false)),
        );
        if let Some(choice) = choice {
            body.insert("tool_choice".to_owned(), choice);
        }
    }
    body.insert(
        "messages".to_owned(),
        Value::Array(Conversation::encode(req, cache.as_ref())?),
    );
    let stream = body.get("stream").and_then(Value::as_bool).unwrap_or(true);
    body.insert("stream".to_owned(), Value::Bool(stream));

    Ok((Value::Object(body), stream))
}

/// Put the effort and the answer's schema in `output_config`, beside anything the
/// endpoint's `extra_body` already has there.
fn output_config(
    body: &mut Map<String, Value>,
    req: &ModelRequest,
    response_format: Option<Value>,
) -> Result<()> {
    let mut config = take_object(body, "output_config")?;
    // The name Chat Completions has for it, which this API refuses.
    body.remove("reasoning_effort");
    match &req.reasoning_effort {
        Some(effort) => config.insert("effort".to_owned(), json!(effort.as_str())),
        None => config.remove("effort"),
    };
    // A `null` turns off a format the endpoint adds to every request. `text` is
    // the plain reply, which here is having no format at all.
    if let Some(format) = response_format {
        config.remove("format");
        if let Some(schema) = format.pointer("/json_schema/schema") {
            config.insert(
                "format".to_owned(),
                json!({ "type": "json_schema", "schema": schema }),
            );
        }
    }
    if !config.is_empty() {
        body.insert("output_config".to_owned(), Value::Object(config));
    }
    Ok(())
}

/// Whether `model` is a Claude model from 4.5 or before, which answers adaptive
/// thinking with a 400.
///
/// The version is the first number after `claude`, and the one right after it
/// unless that is a release date: `claude-opus-4-20250514`, `claude-3-5-haiku`,
/// and a gateway's `anthropic/claude-haiku-4.5` all read. A name with no number is
/// taken for a current model.
fn takes_only_a_budget(model: &str) -> bool {
    let model = model.to_ascii_lowercase();
    let Some((_, name)) = model.rsplit_once("claude") else {
        return false;
    };
    let mut parts = name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .skip_while(|part| part.parse::<u32>().is_err());
    let Some(major) = parts.next().and_then(|part| part.parse::<u32>().ok()) else {
        return false;
    };
    let minor = parts
        .next()
        .filter(|part| part.len() <= 2)
        .and_then(|part| part.parse::<u32>().ok())
        .unwrap_or(0);
    (major, minor) <= (4, 5)
}

fn wire_tool(tool: &ToolDefinition, strict: bool) -> Value {
    let mut schema = tool.function.parameters.clone();
    let mut wire = json!({
        "name": tool.function.name,
        "description": tool.function.description,
    });
    if strict {
        wire["strict"] = json!(true);
        if let Some(schema) = schema.as_object_mut() {
            schema.insert("additionalProperties".to_owned(), json!(false));
        }
    }
    wire["input_schema"] = schema;
    wire
}

/// The tool choice in this API's words. `None` when nothing was asked for.
fn wire_tool_choice(choice: Option<Value>, one_at_a_time: bool) -> Option<Value> {
    let mut choice = match choice {
        Some(Value::String(word)) => {
            json!({ "type": if word == "required" { "any" } else { word.as_str() } })
        }
        // The form a hook writes for Chat Completions to force one tool.
        Some(choice) if choice["type"] == "function" => {
            json!({ "type": "tool", "name": choice["function"]["name"] })
        }
        Some(choice) => choice,
        None if one_at_a_time => json!({ "type": "auto" }),
        None => return None,
    };
    if one_at_a_time
        && choice["type"] != "none"
        && let Some(choice) = choice.as_object_mut()
    {
        choice.insert("disable_parallel_tool_use".to_owned(), json!(true));
    }
    Some(choice)
}

/// The conversation as it is written: replies, and between two of them one user
/// message that holds everything else.
///
/// Tool results have to open the message that follows their calls, so a run is
/// gathered whole before it is written.
struct Conversation<'a> {
    req: &'a ModelRequest,
    cache: Option<&'a Value>,
    /// Where the newest reply is among the messages.
    newest: Option<usize>,
    wire: Vec<Value>,
    results: Vec<Value>,
    said: Vec<Value>,
    calls: Calls,
}

impl<'a> Conversation<'a> {
    fn encode(req: &'a ModelRequest, cache: Option<&'a Value>) -> Result<Vec<Value>> {
        let mut conversation = Self {
            req,
            cache,
            newest: req
                .messages
                .iter()
                .rposition(|message| matches!(message, Message::Assistant { .. })),
            wire: Vec::new(),
            results: Vec::new(),
            said: Vec::new(),
            calls: Calls::new(IDS),
        };
        walk(req, &mut conversation)?;
        conversation.end_run(None);
        Ok(conversation.wire)
    }

    fn end_run(&mut self, marker: Option<&Value>) {
        let mut blocks = std::mem::take(&mut self.results);
        blocks.append(&mut self.said);
        let Some(last) = blocks.last_mut() else {
            return;
        };
        if let Some(control) = marker {
            last["cache_control"] = control.clone();
        }
        self.wire.push(json!({ "role": "user", "content": blocks }));
    }

    fn call(&mut self, call: &ToolCall) -> Value {
        let name = wire_name(&call.name, MAX_TOOL_NAME_CHARS);
        json!({
            "type": "tool_use",
            "id": self.calls.write(call.call_id.as_str(), &name),
            "name": name,
            "input": object_arguments(&call.arguments_raw),
        })
    }
}

impl Writer for Conversation<'_> {
    fn reply(&mut self, index: usize, blocks: &[AssistantBlock]) {
        // The end of the previous request. The lookup of a cached prefix goes back
        // only 20 blocks from a marker, and one turn can add more than that.
        let marker = self.cache.filter(|_| Some(index) == self.newest);
        self.end_run(marker);
        let with_thinking = self.req.replay_thinking.contains(&index);
        self.calls.new_reply();
        let mut content = Vec::with_capacity(blocks.len());
        for block in blocks {
            match block {
                AssistantBlock::Text(text) => content.extend(text_block(&text.text)),
                AssistantBlock::Reasoning(thought) if with_thinking => {
                    content.extend(wire_thinking(thought));
                }
                AssistantBlock::ToolCall(call) => content.push(self.call(call)),
                _ => {}
            }
        }
        if !content.is_empty() {
            self.wire
                .push(json!({ "role": "assistant", "content": content }));
        }
    }

    fn user(&mut self, content: &[ContentPart]) -> Result<()> {
        for part in content {
            self.said.extend(wire_part(part, self.req)?);
        }
        Ok(())
    }

    fn developer(&mut self, content: &str) {
        self.said.extend(text_block(&developer_text(content)));
    }

    fn report(&mut self, content: &str) {
        self.said.extend(text_block(content));
    }

    fn result(&mut self, call_id: &str, content: &[ContentPart], is_error: bool) -> Result<()> {
        let id = self.calls.answer(call_id).id;
        let mut parts = Vec::with_capacity(content.len());
        for part in content {
            parts.extend(wire_part(part, self.req)?);
        }
        let mut result = json!({ "type": "tool_result", "tool_use_id": id });
        // The API refuses a failed result that holds anything but text.
        if is_error && parts.iter().all(|part| part["type"] == "text") {
            result["is_error"] = json!(true);
        }
        if !parts.is_empty() {
            result["content"] = Value::Array(parts);
        }
        self.results.push(result);
        Ok(())
    }
}

/// One thinking block as it came: a signature to put beside the text, or a whole
/// redacted block. Thinking with neither is not Claude's and is left out.
fn wire_thinking(thought: &ReasoningBlock) -> Option<Value> {
    let mut block = thought.opaque.as_ref()?.value().as_object()?.clone();
    if block.get("type")?.as_str()? == "thinking" {
        block.insert("thinking".to_owned(), json!(thought.text));
    }
    Some(Value::Object(block))
}

/// `None` for blank text, which the API refuses.
fn text_block(text: &str) -> Option<Value> {
    (!text.trim().is_empty()).then(|| json!({ "type": "text", "text": text }))
}

fn wire_part(part: &ContentPart, req: &ModelRequest) -> Result<Option<Value>> {
    let source = |media_type: &str, blob| {
        let bytes = req.media.get(blob).ok_or_else(|| {
            Error::Invalid(format!(
                "the bytes of attachment {blob} were not supplied with the request"
            ))
        })?;
        Ok::<_, Error>(json!({
            "type": "base64",
            "media_type": media_type,
            "data": BASE64.encode(bytes),
        }))
    };
    match part {
        ContentPart::Text { text } => Ok(text_block(text)),
        ContentPart::Image {
            media_type, blob, ..
        } => Ok(Some(
            json!({ "type": "image", "source": source(media_type, blob)? }),
        )),
        ContentPart::Document {
            media_type,
            blob,
            name,
        } if media_type == "application/pdf" => {
            let mut document = json!({ "type": "document", "source": source(media_type, blob)? });
            let title: String = name.chars().take(MAX_DOCUMENT_TITLE_CHARS).collect();
            if !title.is_empty() {
                document["title"] = json!(title);
            }
            Ok(Some(document))
        }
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
