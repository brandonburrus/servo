//! The Google Generate Content side of the mock.

use std::sync::{Arc, Mutex};

use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use super::{Reply, Script, failure, handle, pieces};

/// The signature the mock puts on a reply that thought.
#[must_use]
pub fn signature_of(thought: &str) -> String {
    format!("signed:{thought}")
}

/// Refuses what the real API refuses: a key anywhere but in its header, and a call
/// in the current turn that lost its signature.
///
/// The model and the choice to stream are in the URL here, so they are written into
/// the recorded request, where a test finds them for the other APIs.
pub(super) async fn serve(
    State(script): State<Arc<Mutex<Script>>>,
    Path(call): Path<String>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: String,
) -> Response {
    if !headers.contains_key("x-goog-api-key") {
        return failure(StatusCode::FORBIDDEN, "x-goog-api-key is missing");
    }
    let (model, streamed) = match (call.rsplit_once(':'), query.as_deref()) {
        (Some((model, "streamGenerateContent")), Some("alt=sse")) => (model, true),
        (Some((model, "generateContent")), None) => (model, false),
        _ => {
            return failure(
                StatusCode::NOT_FOUND,
                &format!("no method {call} {query:?}"),
            );
        }
    };
    let mut request: Value = serde_json::from_str(&body).unwrap_or_default();
    if let Some(unsigned) = unsigned_call(&request["contents"]) {
        return failure(
            StatusCode::BAD_REQUEST,
            &format!("Function call in content {unsigned} is missing a `thought_signature`"),
        );
    }
    request["model"] = json!(model);
    request["stream"] = json!(streamed);
    handle(script, headers, request.to_string(), answer).await
}

/// The first content of the current turn whose first call has no signature.
fn unsigned_call(contents: &Value) -> Option<usize> {
    let contents = contents.as_array()?;
    let parts = |content: &Value| content["parts"].as_array().cloned().unwrap_or_default();
    let turn = contents
        .iter()
        .rposition(|content| {
            content["role"] == "user"
                && !parts(content)
                    .iter()
                    .any(|part| part["functionResponse"].is_object())
        })
        .unwrap_or(0);
    (turn..contents.len()).find(|&index| {
        parts(&contents[index])
            .iter()
            .find(|part| part["functionCall"].is_object())
            .is_some_and(|call| !call["thoughtSignature"].is_string())
    })
}

/// A reply that thought is signed the way Gemini signs one: on its first call, or
/// when it has none, on an empty part at the very end.
fn answer(reply: &Reply, streamed: bool) -> Response {
    let mut signature = reply.reasoning.as_deref().map(signature_of);
    let mut parts = Vec::new();
    for thought in reply.reasoning.iter().flat_map(|thought| pieces(thought)) {
        parts.push(json!({"text": thought, "thought": true}));
    }
    for text in reply.text.iter().flat_map(|text| pieces(text)) {
        parts.push(json!({"text": text}));
    }
    for (index, call) in reply.tool_calls.iter().enumerate() {
        let mut part = json!({"functionCall": {
            "id": format!("fc_{index}"),
            "name": call.name,
            "args": call.arguments,
        }});
        if let Some(signature) = signature.take() {
            part["thoughtSignature"] = json!(signature);
        }
        parts.push(part);
    }
    if let Some(signature) = signature {
        parts.push(json!({"text": "", "thoughtSignature": signature}));
    }
    let usage = reply
        .usage
        .clone()
        .unwrap_or_else(|| json!({"promptTokenCount": 1, "candidatesTokenCount": 1}));
    let ending = json!({
        "candidates": [{
            "content": {"role": "model", "parts": []},
            "finishReason": reply.finish_reason.as_deref().unwrap_or("STOP"),
        }],
        "usageMetadata": usage,
        "modelVersion": "gemini-mock",
    });
    if !streamed {
        let mut whole = ending;
        whole["candidates"][0]["content"]["parts"] = json!(parts);
        return axum::Json(whole).into_response();
    }
    let body: String = parts
        .iter()
        .map(|part| json!({"candidates": [{"content": {"role": "model", "parts": [part]}}]}))
        .chain([ending])
        .map(|event| format!("data: {event}\r\n\r\n"))
        .collect();
    ([(header::CONTENT_TYPE, "text/event-stream")], body).into_response()
}
