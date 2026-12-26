//! The OpenAI Responses side of the mock.

use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use super::{Reply, Script, failure, handle, pieces};

/// Refuses a request that has no key, that would be stored, or whose results do not
/// each follow the call they name.
pub(super) async fn serve(
    State(script): State<Arc<Mutex<Script>>>,
    headers: HeaderMap,
    body: String,
) -> Response {
    if !headers.contains_key(header::AUTHORIZATION) {
        return failure(StatusCode::UNAUTHORIZED, "authorization is missing");
    }
    let request: Value = serde_json::from_str(&body).unwrap_or_default();
    if request["store"] != false {
        return failure(StatusCode::BAD_REQUEST, "this test stores nothing");
    }
    let mut open = Vec::new();
    for item in request["input"].as_array().into_iter().flatten() {
        match item["type"].as_str() {
            Some("function_call") => open.push(&item["call_id"]),
            Some("function_call_output") => {
                let Some(at) = open.iter().position(|id| **id == item["call_id"]) else {
                    return failure(StatusCode::BAD_REQUEST, "No tool call found for the output");
                };
                open.remove(at);
            }
            _ => {}
        }
    }
    if !open.is_empty() {
        return failure(StatusCode::BAD_REQUEST, "No tool output found for a call");
    }
    handle(script, headers, body, answer).await
}

/// The encrypted form the mock gives a thought.
#[must_use]
pub fn encrypted(thought: &str) -> String {
    format!("encrypted:{thought}")
}

fn answer(reply: &Reply, streamed: bool) -> Response {
    let mut output = Vec::new();
    if let Some(thought) = &reply.reasoning {
        output.push(json!({
            "type": "reasoning",
            "id": format!("rs_{}", output.len()),
            "summary": [{"type": "summary_text", "text": thought}],
            "encrypted_content": encrypted(thought),
        }));
    }
    let phase = if reply.tool_calls.is_empty() {
        "final_answer"
    } else {
        "commentary"
    };
    let content = match (&reply.text, &reply.refusal) {
        (_, Some(refusal)) => Some(json!({"type": "refusal", "refusal": refusal})),
        (Some(text), None) => Some(json!({"type": "output_text", "text": text, "annotations": []})),
        (None, None) => None,
    };
    if let Some(content) = content {
        output.push(json!({
            "type": "message",
            "id": format!("msg_{}", output.len()),
            "role": "assistant",
            "status": "completed",
            "phase": phase,
            "content": [content],
        }));
    }
    for (index, call) in reply.tool_calls.iter().enumerate() {
        output.push(json!({
            "type": "function_call",
            "id": format!("fc_{index}"),
            "call_id": format!("call_{index}"),
            "name": call.name,
            "arguments": call.arguments.to_string(),
        }));
    }
    let usage = reply
        .usage
        .clone()
        .unwrap_or_else(|| json!({"input_tokens": 1, "output_tokens": 1}));
    let status = match &reply.finish_reason {
        None => "completed",
        Some(_) => "incomplete",
    };
    let response = json!({
        "id": "resp_mock",
        "object": "response",
        "model": "gpt-mock",
        "status": status,
        "incomplete_details": reply.finish_reason.as_ref().map(|reason| json!({"reason": reason})),
        "output": output,
        "usage": usage,
    });
    if !streamed {
        return axum::Json(response).into_response();
    }
    let mut events = vec![json!({
        "type": "response.created",
        "response": {"id": "resp_mock", "status": "in_progress", "output": []},
    })];
    for (index, item) in output.iter().enumerate() {
        stream_item(index, item, &mut events);
    }
    events.push(json!({"type": format!("response.{status}"), "response": response}));
    let body: String = events
        .iter()
        .map(|event| {
            let name = event["type"].as_str().unwrap_or_default();
            format!("event: {name}\ndata: {event}\n\n")
        })
        .collect();
    ([(header::CONTENT_TYPE, "text/event-stream")], body).into_response()
}

/// One output item as the API streams it: opened empty, filled in pieces, and sent
/// whole once it is done.
fn stream_item(index: usize, item: &Value, events: &mut Vec<Value>) {
    let mut opened = item.clone();
    let (kind, text) = match item["type"].as_str() {
        Some("reasoning") => {
            opened["summary"] = json!([]);
            opened["encrypted_content"] = json!("");
            ("reasoning_summary_text", &item["summary"][0]["text"])
        }
        Some("function_call") => {
            opened["arguments"] = json!("");
            ("function_call_arguments", &item["arguments"])
        }
        _ => {
            opened["content"] = json!([]);
            let content = &item["content"][0];
            match content.get("refusal") {
                Some(refusal) => ("refusal", refusal),
                None => ("output_text", &content["text"]),
            }
        }
    };
    events
        .push(json!({"type": "response.output_item.added", "output_index": index, "item": opened}));
    for piece in pieces(text.as_str().unwrap_or_default()) {
        events.push(json!({
            "type": format!("response.{kind}.delta"),
            "output_index": index,
            "summary_index": 0,
            "content_index": 0,
            "delta": piece,
        }));
    }
    events.push(json!({"type": "response.output_item.done", "output_index": index, "item": item}));
}
