//! The Google Interactions side of the mock.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use super::{Reply, Script, failure, handle, pieces};

/// Refuses what the real API refuses before it reads a word of the request, so a
/// client that gets one wrong fails here too. A request that would be stored is
/// refused as well: the API takes it, and Servo promises never to send one.
pub(super) async fn serve(
    State(script): State<Arc<Mutex<Script>>>,
    headers: HeaderMap,
    body: String,
) -> Response {
    if !headers.contains_key("x-goog-api-key") {
        return failure(StatusCode::UNAUTHORIZED, "the API key is missing");
    }
    let request: Value = serde_json::from_str(&body).unwrap_or_default();
    match problem(&request) {
        Some(problem) => failure(StatusCode::BAD_REQUEST, &problem),
        None => handle(script, headers, body, answer).await,
    }
}

fn problem(request: &Value) -> Option<String> {
    if request["store"] != false {
        return Some("the request would be stored".to_owned());
    }
    let Some(steps) = request["input"].as_array() else {
        return Some("input is not a list of steps".to_owned());
    };
    let mut calls = BTreeSet::new();
    let mut answered = BTreeSet::new();
    for step in steps {
        match step["type"].as_str() {
            Some("function_call") if !calls.insert(step["id"].as_str()) => {
                return Some(format!("two calls share an id: {step}"));
            }
            Some("function_result")
                if !calls.contains(&step["call_id"].as_str())
                    || !answered.insert(step["call_id"].as_str()) =>
            {
                return Some(format!("a result has no call of its own: {step}"));
            }
            Some("thought") if step["signature"].as_str().is_none_or(str::is_empty) => {
                return Some(format!("a thought has no signature: {step}"));
            }
            _ => {}
        }
    }
    let last = steps.last().map_or(&Value::Null, |step| &step["type"]);
    (last != "user_input" && last != "function_result")
        .then(|| format!("the request ends with a turn of the model's: {last}"))
}

/// The signature the mock puts on a thought.
#[must_use]
pub fn signature_of(thought: &str) -> String {
    format!("signed:{thought}")
}

fn answer(reply: &Reply, streamed: bool) -> Response {
    let mut steps = Vec::new();
    if let Some(thought) = &reply.reasoning {
        steps.push(json!({
            "type": "thought",
            "signature": signature_of(thought),
            "summary": [{"type": "text", "text": thought}],
        }));
    }
    if let Some(text) = &reply.text {
        steps.push(json!({"type": "model_output", "content": [{"type": "text", "text": text}]}));
    }
    for (index, call) in reply.tool_calls.iter().enumerate() {
        steps.push(json!({
            "type": "function_call",
            "id": format!("call_{index}"),
            "name": call.name,
            "arguments": call.arguments,
        }));
    }
    let ordinary = if reply.tool_calls.is_empty() {
        "completed"
    } else {
        "requires_action"
    };
    let mut interaction = json!({
        "id": "",
        "object": "interaction",
        "model": "gemini-mock",
        "status": reply.finish_reason.as_deref().unwrap_or(ordinary),
        "usage": reply.usage.clone().unwrap_or_else(
            || json!({"total_input_tokens": 1, "total_output_tokens": 1}),
        ),
    });
    if !streamed {
        interaction["steps"] = Value::Array(steps);
        return axum::Json(interaction).into_response();
    }
    let mut events = vec![json!({
        "event_type": "interaction.created",
        "interaction": {"id": "", "status": "in_progress", "model": "gemini-mock"},
    })];
    for (index, step) in steps.iter().enumerate() {
        stream_step(index, step, &mut events);
    }
    events.push(json!({"event_type": "interaction.completed", "interaction": interaction}));
    let mut body: String = events
        .iter()
        .map(|event| {
            let name = event["event_type"].as_str().unwrap_or_default();
            format!("event: {name}\ndata: {event}\n\n")
        })
        .collect();
    body.push_str("event: done\ndata: [DONE]\n\n");
    ([(header::CONTENT_TYPE, "text/event-stream")], body).into_response()
}

/// One step as the API streams it: opened empty, filled in pieces, and closed.
fn stream_step(index: usize, step: &Value, events: &mut Vec<Value>) {
    let mut opened = step.clone();
    let mut deltas = Vec::new();
    match step["type"].as_str() {
        Some("thought") => {
            opened = json!({"type": "thought", "signature": ""});
            for piece in pieces(step["summary"][0]["text"].as_str().unwrap_or_default()) {
                deltas.push(
                    json!({"type": "thought_summary", "content": {"type": "text", "text": piece}}),
                );
            }
            deltas.push(json!({"type": "thought_signature", "signature": step["signature"]}));
        }
        Some("function_call") => {
            opened["arguments"] = json!({});
            for piece in pieces(&step["arguments"].to_string()) {
                deltas.push(json!({"type": "arguments_delta", "arguments": piece}));
            }
        }
        _ => {
            opened = json!({"type": "model_output"});
            for piece in pieces(step["content"][0]["text"].as_str().unwrap_or_default()) {
                deltas.push(json!({"type": "text", "text": piece}));
            }
        }
    }
    events.push(json!({"event_type": "step.start", "index": index, "step": opened}));
    for delta in deltas {
        events.push(json!({"event_type": "step.delta", "index": index, "delta": delta}));
    }
    events.push(json!({"event_type": "step.stop", "index": index}));
}
