//! Frozen encoder version 7: sends what agents answered in the `user` role, since an
//! answer must not carry the authority of the harness or of the system prompt.

use servo_agent_sdk::ReasoningBlock;
use std::collections::BTreeSet;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde_json::{Map, Value, json};
use servo_agent_sdk::{
    AssistantBlock, BlobRef, ContentPart, Dialect, Error, Media, Message, ModelRequest,
    ReasoningEcho, Result, SystemRole, ToolCall, WireRequest,
};

use super::strict::make_strict;

pub(crate) const MAX_CACHE_MARKERS: usize = 4;

pub(super) fn encode_body(
    model: &str,
    extra_body: &Map<String, Value>,
    req: &ModelRequest,
) -> Result<WireRequest> {
    let mut body = extra_body.clone();
    for (key, value) in &req.params {
        body.insert(key.clone(), value.clone());
    }
    // A `null` asks for no format at all: it is how a summarizer turns off one
    // the endpoint's `extra_body` adds to every request.
    if body.get("response_format").is_some_and(Value::is_null) {
        body.remove("response_format");
    }
    body.insert("model".to_owned(), Value::String(model.to_owned()));
    match &req.reasoning_effort {
        Some(effort) => {
            body.insert(
                "reasoning_effort".to_owned(),
                Value::String(effort.as_str().to_owned()),
            );
        }
        None => {
            body.remove("reasoning_effort");
        }
    }
    body.insert("messages".to_owned(), Value::Array(wire_messages(req)?));
    let stream = req
        .params
        .get("stream")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    body.insert("stream".to_owned(), Value::Bool(stream));
    if stream {
        body.insert(
            "stream_options".to_owned(),
            json!({ "include_usage": true }),
        );
    } else {
        body.remove("stream_options");
    }
    if body
        .get("n")
        .and_then(Value::as_f64)
        .is_some_and(|n| n > 1.0)
    {
        return Err(Error::Invalid(
            "this encoder returns only one choice; n above 1 is refused".to_owned(),
        ));
    }
    if !req.tools.is_empty() {
        let tools = req
            .tools
            .iter()
            .map(|tool| {
                let mut tool = serde_json::to_value(tool).map_err(|error| {
                    Error::Invalid(format!("the tool definition is not serializable: {error}"))
                })?;
                if req.dialect.strict_tools {
                    make_strict(&mut tool);
                }
                Ok(tool)
            })
            .collect::<Result<Vec<_>>>()?;
        body.insert("tools".to_owned(), Value::Array(tools));
    }
    let body = serde_json::to_vec(&Value::Object(body))
        .map_err(|error| Error::Invalid(format!("the request body is not json: {error}")))?;
    Ok(WireRequest::new(body).with_stream(stream))
}

fn cache_breakpoints(req: &ModelRequest) -> BTreeSet<usize> {
    let mut at = BTreeSet::from([0, req.messages.len()]);
    if let Some(newest) = req
        .messages
        .iter()
        .rposition(|message| matches!(message, Message::Assistant { .. }))
    {
        at.insert(newest);
    }
    at.retain(|&index| index == 0 || !matches!(req.messages[index - 1], Message::Assistant { .. }));
    debug_assert!(at.len() <= MAX_CACHE_MARKERS);
    at
}

fn cache_control() -> Value {
    json!({ "type": "ephemeral" })
}

fn text_part(text: &str, marked: bool) -> Value {
    let mut part = Map::from_iter([
        ("type".to_owned(), json!("text")),
        ("text".to_owned(), json!(text)),
    ]);
    if marked && !text.is_empty() {
        part.insert("cache_control".to_owned(), cache_control());
    }
    Value::Object(part)
}

fn wire_messages(req: &ModelRequest) -> Result<Vec<Value>> {
    let breakpoints = req.cache_markers.then(|| cache_breakpoints(req));
    let marking = |index: usize| {
        breakpoints
            .as_ref()
            .map(|breakpoints| breakpoints.contains(&index))
    };
    let role = match req.dialect.system_role {
        SystemRole::Developer => "developer",
        _ => "system",
    };
    let mut messages = Vec::with_capacity(req.messages.len() + 1);
    messages.push(match marking(0) {
        None => json!({ "role": role, "content": req.system_prompt }),
        Some(marked) => {
            json!({ "role": role, "content": [text_part(&req.system_prompt, marked)] })
        }
    });
    for (index, message) in req.messages.iter().enumerate() {
        messages.push(wire_message(
            message,
            marking(index + 1),
            &req.media,
            req.dialect,
        )?);
    }
    Ok(messages)
}

fn wire_message(
    message: &Message,
    marking: Option<bool>,
    media: &Media,
    dialect: Dialect,
) -> Result<Value> {
    let mut wire = match message {
        Message::User { content, .. } => user_message(content, marking, media)?,
        // The lines Servo puts around the words are one text with them, as the words of an
        // agent are.
        Message::Outside { content, .. } => user_message(&run_together(content), marking, media)?,
        Message::Developer { content } => json!({
            "role": "developer",
            "content": match marking {
                None => json!(content),
                Some(marked) => json!([text_part(content, marked)]),
            },
        }),
        Message::Report { content } => json!({
            "role": "user",
            "content": match marking {
                None => json!(content),
                Some(marked) => json!([text_part(content, marked)]),
            },
        }),
        Message::Assistant {
            reasoning_details,
            reasoning_field,
            ..
        } => {
            let content = message.text();
            let tool_calls = message.tool_calls();
            let mut object = Map::new();
            object.insert("role".to_owned(), json!("assistant"));
            object.insert(
                "content".to_owned(),
                if content.is_empty() {
                    Value::Null
                } else {
                    Value::String(content)
                },
            );
            // Thinking-mode endpoints reject a request that carries tools and
            // drops the reasoning of an earlier turn, so what the model thought
            // has to go back with it, in the shape the endpoint reads. Absent
            // stays absent: an endpoint that never reasons must not see the
            // field at all.
            // A reply that recorded an empty thought still echoes it as one.
            let reasoning = message.reasoning().or_else(|| {
                message
                    .blocks()
                    .iter()
                    .any(|block| {
                        matches!(
                            block,
                            AssistantBlock::Reasoning(ReasoningBlock { opaque: None, .. })
                        )
                    })
                    .then(String::new)
            });
            match dialect.reasoning_echo {
                ReasoningEcho::ReasoningContent => {
                    if let Some(reasoning) = reasoning {
                        object.insert("reasoning_content".to_owned(), json!(reasoning));
                    }
                }
                ReasoningEcho::Reasoning => {
                    if let Some(reasoning) = reasoning {
                        object.insert("reasoning".to_owned(), json!(reasoning));
                    }
                }
                // The entries go back exactly as the endpoint sent them. With
                // none stored nothing is sent: details rebuilt from the text
                // would be a guess the endpoint can reject.
                ReasoningEcho::ReasoningDetails => {
                    if let Some(details) = reasoning_details {
                        object.insert("reasoning_details".to_owned(), json!(details));
                    }
                }
                ReasoningEcho::None => {}
                // Nothing names a shape, so a thought goes back only where it came
                // from: an endpoint that answered under `reasoning` was never sent
                // it, and a strict one rejects a field it does not know.
                _ => {
                    if let Some(reasoning) = reasoning
                        && reasoning_field.is_none()
                    {
                        object.insert("reasoning_content".to_owned(), json!(reasoning));
                    }
                }
            }
            if !tool_calls.is_empty() {
                object.insert(
                    "tool_calls".to_owned(),
                    Value::Array(tool_calls.iter().map(wire_tool_call).collect()),
                );
            }
            Value::Object(object)
        }
        Message::Tool {
            tool_call_id,
            content,
            ..
        } => {
            let content = tool_text(content)?;
            json!({
                "role": "tool",
                "tool_call_id": &tool_call_id,
                "content": match marking {
                    None => json!(content),
                    Some(marked) => json!([text_part(&content, marked)]),
                },
            })
        }
        _ => {
            return Err(Error::Invalid(
                "this kind of message is not supported by this encoder".to_owned(),
            ));
        }
    };
    // `name` is on user and assistant messages only: `Message::name` is `None` for
    // a tool message, and a blank name counts as absent, so an unnamed message
    // adds no key and encodes as it always did.
    if let (Some(name), Value::Object(object)) = (message.name(), &mut wire) {
        object.insert("name".to_owned(), json!(name));
    }
    Ok(wire)
}

fn user_message(content: &[ContentPart], marking: Option<bool>, media: &Media) -> Result<Value> {
    let (parts, marking) = match (content, marking) {
        ([ContentPart::Text { text }], None) => {
            return Ok(json!({ "role": "user", "content": text }));
        }
        content_and_marking => content_and_marking,
    };
    let mut parts = parts
        .iter()
        .map(|part| wire_part(part, media))
        .collect::<Result<Vec<_>>>()?;
    if marking == Some(true)
        && let Some(Value::Object(last)) = parts.last_mut()
        && last
            .get("text")
            .and_then(Value::as_str)
            .is_some_and(|text| !text.is_empty())
    {
        last.insert("cache_control".to_owned(), cache_control());
    }
    Ok(json!({ "role": "user", "content": parts }))
}

/// `content` with each run of texts in it made one.
fn run_together(content: &[ContentPart]) -> Vec<ContentPart> {
    let mut parts: Vec<ContentPart> = Vec::new();
    for part in content {
        match (parts.last_mut(), part) {
            (Some(ContentPart::Text { text: said }), ContentPart::Text { text }) => {
                said.push_str(text);
            }
            _ => parts.push(part.clone()),
        }
    }
    parts
}

fn wire_part(part: &ContentPart, media: &Media) -> Result<Value> {
    match part {
        ContentPart::Text { text } => Ok(json!({ "type": "text", "text": text })),
        ContentPart::Image {
            media_type, blob, ..
        } => Ok(json!({
            "type": "image_url",
            "image_url": { "url": data_url(media_type, attached(media, blob)?) },
        })),
        ContentPart::Document {
            media_type,
            blob,
            name,
        } if media_type == "application/pdf" => Ok(json!({
            "type": "file",
            "file": { "filename": name, "file_data": data_url(media_type, attached(media, blob)?) },
        })),
        ContentPart::Document { media_type, .. } => Err(Error::Invalid(format!(
            "{media_type} documents are not supported by this encoder; it sends application/pdf only"
        ))),
        // `input_audio` takes the bytes and a format word, not a media type, and
        // knows two formats. Any other recording is refused here, naming what it
        // was, instead of sent to be refused there.
        ContentPart::Audio {
            media_type, blob, ..
        } => {
            let format = match media_type.as_str() {
                "audio/wav" | "audio/x-wav" => "wav",
                "audio/mpeg" | "audio/mp3" => "mp3",
                other => {
                    return Err(Error::Invalid(format!(
                        "{other} audio is not supported by this encoder; it sends wav and mp3 only"
                    )));
                }
            };
            Ok(json!({
                "type": "input_audio",
                "input_audio": { "data": BASE64.encode(attached(media, blob)?), "format": format },
            }))
        }
        _ => Err(Error::Invalid(
            "this kind of content is not supported by this encoder".to_owned(),
        )),
    }
}

fn attached<'a>(media: &'a Media, blob: &BlobRef) -> Result<&'a [u8]> {
    media.get(blob).ok_or_else(|| {
        Error::Invalid(format!(
            "the bytes of attachment {blob} were not supplied with the request"
        ))
    })
}

fn data_url(media_type: &str, bytes: &[u8]) -> String {
    format!("data:{media_type};base64,{}", BASE64.encode(bytes))
}

fn tool_text(content: &[ContentPart]) -> Result<String> {
    let mut text = String::new();
    for part in content {
        match part {
            ContentPart::Text { text: part } => text.push_str(part),
            _ => {
                return Err(Error::Invalid(
                    "this encoder writes a tool result's text parts only".to_owned(),
                ));
            }
        }
    }
    Ok(text)
}

fn wire_tool_call(call: &ToolCall) -> Value {
    json!({
        "id": &call.call_id,
        "type": "function",
        "function": { "name": call.name, "arguments": call.arguments_raw },
    })
}
