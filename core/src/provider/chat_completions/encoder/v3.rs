//! Frozen encoder version 3: streams reasoning back on assistant turns, before
//! canonical reasoning effort.

use serde_json::{Map, Value, json};
use servo_agent_sdk::json::sorted;
use servo_agent_sdk::{ContentPart, Error, Message, ModelRequest, Result, ToolCall, WireRequest};

pub(super) fn encode_body(
    model: &str,
    extra_body: &Map<String, Value>,
    req: &ModelRequest,
) -> Result<WireRequest> {
    let mut body = extra_body.clone();
    for (key, value) in &req.params {
        body.insert(key.clone(), value.clone());
    }
    body.insert("model".to_owned(), Value::String(model.to_owned()));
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
    if !req.tools.is_empty() {
        let tools = req
            .tools
            .iter()
            .map(|tool| {
                serde_json::to_value(tool).map_err(|error| {
                    Error::Invalid(format!("the tool definition is not serializable: {error}"))
                })
            })
            .collect::<Result<Vec<_>>>()?;
        body.insert("tools".to_owned(), Value::Array(tools));
    }
    let body = serde_json::to_vec(&sorted(Value::Object(body)))
        .map_err(|error| Error::Invalid(format!("the request body is not json: {error}")))?;
    Ok(WireRequest::new(body).with_stream(stream))
}

fn wire_messages(req: &ModelRequest) -> Result<Vec<Value>> {
    let mut messages = Vec::with_capacity(req.messages.len() + 1);
    messages.push(json!({ "role": "system", "content": req.system_prompt }));
    for message in &req.messages {
        messages.push(wire_message(message)?);
    }
    Ok(messages)
}

fn wire_message(message: &Message) -> Result<Value> {
    Ok(match message {
        Message::User { content, .. } => match content.as_slice() {
            [ContentPart::Text { text }] => json!({ "role": "user", "content": text }),
            parts => Value::Object(Map::from_iter([
                ("role".to_owned(), json!("user")),
                (
                    "content".to_owned(),
                    Value::Array(parts.iter().map(wire_part).collect::<Result<Vec<_>>>()?),
                ),
            ])),
        },
        Message::Developer { content } => json!({ "role": "developer", "content": content }),
        Message::Assistant { .. } => {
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
            if let Some(reasoning) = message.reasoning() {
                object.insert("reasoning_content".to_owned(), json!(reasoning));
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
        } => json!({
            "role": "tool",
            "tool_call_id": &tool_call_id,
            "content": tool_text(content)?,
        }),
        _ => {
            return Err(Error::Invalid(
                "this kind of message is not supported by this encoder".to_owned(),
            ));
        }
    })
}

fn wire_part(part: &ContentPart) -> Result<Value> {
    match part {
        ContentPart::Text { text } => Ok(json!({ "type": "text", "text": text })),
        ContentPart::Image { media_type, .. } => Err(Error::Invalid(format!(
            "{media_type} image input is not supported by this encoder"
        ))),
        _ => Err(Error::Invalid(
            "this kind of content is not supported by this encoder version".to_owned(),
        )),
    }
}

fn tool_text(content: &[ContentPart]) -> Result<String> {
    match content {
        [ContentPart::Text { text }] => Ok(text.clone()),
        _ => Err(Error::Invalid(
            "this encoder version writes a tool result as one text part".to_owned(),
        )),
    }
}

fn wire_tool_call(call: &ToolCall) -> Value {
    json!({
        "id": &call.call_id,
        "type": "function",
        "function": { "name": call.name, "arguments": call.arguments_raw },
    })
}
