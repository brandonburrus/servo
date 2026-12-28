//! The Anthropic Messages side of the mock.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use super::{Reply, Script, event_stream, failure, handle, pieces};

/// Refuses what the real API refuses before it reads a word of the request, so a
/// client that leaves one out fails here too.
pub(super) async fn serve(
    State(script): State<Arc<Mutex<Script>>>,
    headers: HeaderMap,
    body: String,
) -> Response {
    for name in ["x-api-key", "anthropic-version"] {
        if !headers.contains_key(name) {
            return failure(StatusCode::UNAUTHORIZED, &format!("{name} is missing"));
        }
    }
    let request: Value = serde_json::from_str(&body).unwrap_or_default();
    if !request["max_tokens"].is_u64() {
        return failure(StatusCode::BAD_REQUEST, "max_tokens: Field required");
    }
    handle(script, headers, body, answer).await
}

/// The signature the mock puts on a thought.
#[must_use]
pub fn signature_of(thought: &str) -> String {
    format!("signed:{thought}")
}

fn answer(reply: &Reply, streamed: bool) -> Response {
    let mut blocks = Vec::new();
    if let Some(thought) = &reply.reasoning {
        blocks.push(
            json!({"type": "thinking", "thinking": thought, "signature": signature_of(thought)}),
        );
    }
    if let Some(text) = &reply.text {
        blocks.push(json!({"type": "text", "text": text}));
    }
    for (index, call) in reply.tool_calls.iter().enumerate() {
        blocks.push(json!({
            "type": "tool_use",
            "id": format!("toolu_{index}"),
            "name": call.name,
            "input": call.arguments,
        }));
    }
    let ordinary = if reply.tool_calls.is_empty() {
        "end_turn"
    } else {
        "tool_use"
    };
    let ending = json!({
        "stop_reason": reply.finish_reason.as_deref().unwrap_or(ordinary),
        "stop_sequence": null,
    });
    let usage = reply
        .usage
        .clone()
        .unwrap_or_else(|| json!({"input_tokens": 1, "output_tokens": 1}));
    let mut message = json!({
        "id": "msg_mock",
        "type": "message",
        "role": "assistant",
        "model": "claude-mock",
        "content": blocks,
        "stop_reason": ending["stop_reason"],
        "usage": usage,
    });
    if !streamed {
        return axum::Json(message).into_response();
    }
    message["content"] = json!([]);
    message["stop_reason"] = Value::Null;
    let mut events = vec![json!({"type": "message_start", "message": message})];
    for (index, block) in blocks.iter().enumerate() {
        stream_block(index, block, &mut events);
    }
    events.push(json!({"type": "message_delta", "delta": ending, "usage": usage}));
    events.push(json!({"type": "message_stop"}));
    let lines = events
        .iter()
        .map(|event| {
            let name = event["type"].as_str().unwrap_or_default();
            format!("event: {name}\ndata: {event}\n\n")
        })
        .collect();
    event_stream(lines, Duration::from_millis(reply.piece_ms))
}

/// One content block as the API streams it: opened empty, filled in pieces, and
/// closed.
fn stream_block(index: usize, block: &Value, events: &mut Vec<Value>) {
    let mut opened = block.clone();
    let mut deltas = Vec::new();
    match block["type"].as_str() {
        Some("thinking") => {
            opened["thinking"] = json!("");
            opened["signature"] = json!("");
            for piece in pieces(block["thinking"].as_str().unwrap_or_default()) {
                deltas.push(json!({"type": "thinking_delta", "thinking": piece}));
            }
            deltas.push(json!({"type": "signature_delta", "signature": block["signature"]}));
        }
        Some("tool_use") => {
            opened["input"] = json!({});
            for piece in pieces(&block["input"].to_string()) {
                deltas.push(json!({"type": "input_json_delta", "partial_json": piece}));
            }
        }
        _ => {
            opened["text"] = json!("");
            for piece in pieces(block["text"].as_str().unwrap_or_default()) {
                deltas.push(json!({"type": "text_delta", "text": piece}));
            }
        }
    }
    events.push(json!({"type": "content_block_start", "index": index, "content_block": opened}));
    for delta in deltas {
        events.push(json!({"type": "content_block_delta", "index": index, "delta": delta}));
    }
    events.push(json!({"type": "content_block_stop", "index": index}));
}
