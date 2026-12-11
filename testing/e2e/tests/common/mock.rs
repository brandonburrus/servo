//! The fake Chat Completions endpoint the scenarios script.
//!
//! It replays `reply` one entry per request, asserts on each request *before*
//! answering it, and remembers every request so a test can see what the wire
//! actually carried.
//!
//! A failed assertion is recorded, not returned: the client only understands
//! HTTP, and a 500 would turn a wrong request into a retry and hide the bug
//! behind the retry policy.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use serde_json::{Value, json};
use tokio::sync::oneshot;

use super::scenario::{Assert, Reply};

/// A running fake endpoint. Dropping it stops the server.
#[derive(Debug)]
pub struct Mock {
    addr: SocketAddr,
    script: Arc<Mutex<Script>>,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Mock {
    /// Bind a loopback port and start replaying `replies`.
    ///
    /// # Panics
    ///
    /// If the port cannot be bound or the server thread cannot be started.
    #[must_use]
    pub fn start(replies: Vec<Reply>) -> Self {
        let script = Arc::new(Mutex::new(Script {
            replies: replies.into(),
            ..Script::default()
        }));
        let (stop, stopped) = oneshot::channel();
        let (ready, bound) = std::sync::mpsc::channel();

        let serving = Arc::clone(&script);
        let thread = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("a runtime for the mock server");
            runtime.block_on(async move {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                    .await
                    .expect("a loopback port for the mock server");
                ready
                    .send(listener.local_addr().expect("the bound address"))
                    .expect("the test is still waiting");
                let app = Router::new()
                    .route("/v1/chat/completions", post(handle))
                    .with_state(serving);
                axum::serve(listener, app)
                    .with_graceful_shutdown(async {
                        let _ = stopped.await;
                    })
                    .await
                    .expect("the mock server keeps serving");
            });
        });

        let addr = bound.recv().expect("the mock server bound a port");
        Self {
            addr,
            script,
            stop: Some(stop),
            thread: Some(thread),
        }
    }

    /// The base URL a provider should be pointed at.
    #[must_use]
    pub fn base_url(&self) -> String {
        format!("http://{}/v1", self.addr)
    }

    /// How many requests have arrived so far.
    #[must_use]
    pub fn received(&self) -> usize {
        self.lock().requests.len()
    }

    /// Every request body the endpoint received, in order.
    #[must_use]
    pub fn requests(&self) -> Vec<Value> {
        self.lock().requests.clone()
    }

    /// Every request assertion that failed, in order.
    #[must_use]
    pub fn failures(&self) -> Vec<String> {
        self.lock().failures.clone()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Script> {
        self.script.lock().expect("the mock's lock")
    }
}

impl Drop for Mock {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[derive(Debug, Default)]
struct Script {
    replies: VecDeque<Reply>,
    requests: Vec<Value>,
    failures: Vec<String>,
}

/// One request: record it, check it, then answer it.
async fn handle(State(script): State<Arc<Mutex<Script>>>, body: String) -> Response {
    let reply = {
        let mut state = script.lock().expect("the mock's lock");
        let number = state.requests.len() + 1;
        let Ok(request) = serde_json::from_str::<Value>(&body) else {
            state
                .failures
                .push(format!("request {number} was not json: {body}"));
            return failure(StatusCode::BAD_REQUEST, "the request was not json");
        };
        state.requests.push(request.clone());
        let Some(reply) = state.replies.pop_front() else {
            state
                .failures
                .push(format!("request {number} arrived with no reply left"));
            return failure(StatusCode::INTERNAL_SERVER_ERROR, "no reply left");
        };
        for problem in reply.assert.check(&request) {
            state.failures.push(format!("request {number}: {problem}"));
        }
        reply
    };
    let delay = Duration::from_millis(reply.delay_ms);
    if !delay.is_zero() {
        tokio::time::sleep(delay).await;
    }
    respond(&reply)
}

fn respond(reply: &Reply) -> Response {
    if let Some(status) = reply.status {
        let status = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let mut response = failure(status, "scenario failure");
        if let Some(seconds) = reply.retry_after_s {
            let value = HeaderValue::from_str(&seconds.to_string());
            if let Ok(value) = value {
                response.headers_mut().insert(header::RETRY_AFTER, value);
            }
        }
        return response;
    }

    let tool_calls: Vec<Value> = reply
        .tool_calls
        .iter()
        .enumerate()
        .map(|(index, call)| {
            json!({
                "id": format!("call_{index}"),
                "type": "function",
                "function": {
                    "name": call.name,
                    "arguments": call.arguments.to_string(),
                },
            })
        })
        .collect();
    let finish_reason = if tool_calls.is_empty() {
        "stop"
    } else {
        "tool_calls"
    };
    let mut message = json!({"role": "assistant", "content": reply.text});
    if !tool_calls.is_empty() {
        message["tool_calls"] = Value::Array(tool_calls);
        message["content"] = Value::Null;
    }
    axum::Json(json!({
        "id": "chatcmpl-scenario",
        "object": "chat.completion",
        "created": 0,
        "model": "scenario",
        "choices": [{"index": 0, "message": message, "finish_reason": finish_reason}],
        "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2},
    }))
    .into_response()
}

fn failure(status: StatusCode, message: &str) -> Response {
    (status, axum::Json(json!({"error": {"message": message}}))).into_response()
}

impl Assert {
    /// Every assertion this request breaks, in the order they are checked.
    fn check(&self, request: &Value) -> Vec<String> {
        let mut problems = Vec::new();
        if let Some(expected) = self.messages {
            let actual = request["messages"].as_array().map_or(0, Vec::len);
            if actual != expected {
                problems.push(format!("expected {expected} messages, got {actual}"));
            }
        }
        if let Some(expected) = self.tools {
            let offered = request["tools"]
                .as_array()
                .is_some_and(|tools| tools.iter().any(|tool| tool["function"]["name"] == "bash"));
            if offered != expected {
                problems.push(format!("expected tools to be {expected}, were {offered}"));
            }
        }
        if let Some(pattern) = &self.last_tool_result {
            let newest = request["messages"]
                .as_array()
                .and_then(|messages| {
                    messages
                        .iter()
                        .rev()
                        .find(|message| message["role"] == "tool")
                })
                .and_then(|message| message["content"].as_str())
                .unwrap_or("");
            match pattern_matches(pattern, newest) {
                Ok(true) => {}
                Ok(false) => problems.push(format!(
                    "newest tool result {newest:?} does not match {pattern:?}"
                )),
                Err(error) => problems.push(invalid(pattern, &error)),
            }
        }
        if let Some(pattern) = &self.tool_schema {
            let schema = request["tools"].to_string();
            match pattern_matches(pattern, &schema) {
                Ok(true) => {}
                Ok(false) => problems.push(format!("tool schema does not match {pattern:?}")),
                Err(error) => problems.push(invalid(pattern, &error)),
            }
        }
        if let Some(pattern) = &self.body {
            match pattern_matches(pattern, &request.to_string()) {
                Ok(true) => {}
                Ok(false) => problems.push(format!("request body does not match {pattern:?}")),
                Err(error) => problems.push(invalid(pattern, &error)),
            }
        }
        if let Some(pattern) = &self.body_not {
            match pattern_matches(pattern, &request.to_string()) {
                Ok(true) => problems.push(format!(
                    "request body matches {pattern:?}, which it must not"
                )),
                Ok(false) => {}
                Err(error) => problems.push(invalid(pattern, &error)),
            }
        }
        problems
    }
}

/// Whether `text` matches `pattern`, or why the pattern cannot be asked.
///
/// The error is returned rather than folded into `false`, because `false` is a
/// different answer for each kind of assertion: it fails a match and it satisfies
/// an absence. A pattern that does not compile would pass every `body_not`.
fn pattern_matches(pattern: &str, text: &str) -> Result<bool, regex::Error> {
    Ok(regex::Regex::new(pattern)?.is_match(text))
}

fn invalid(pattern: &str, error: &regex::Error) -> String {
    format!("{pattern:?} is not a valid regex, so it asserts nothing: {error}")
}

#[cfg(test)]
mod tests {
    use super::Assert;

    #[test]
    fn a_pattern_that_does_not_compile_is_reported_whichever_way_it_asserts() {
        // `body_not` is satisfied by "no match", so a pattern that cannot compile
        // would verify nothing at all: it has to be reported like any other
        // assertion the request breaks.
        let absent = Assert {
            body_not: Some("[".to_owned()),
            ..Assert::default()
        };
        let problems = absent.check(&serde_json::json!({"messages": []}));
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("not a valid regex"), "{problems:?}");

        let present = Assert {
            body: Some("[".to_owned()),
            ..Assert::default()
        };
        let problems = present.check(&serde_json::json!({"messages": []}));
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("not a valid regex"), "{problems:?}");
    }

    #[test]
    fn a_body_not_pattern_that_compiles_still_asserts_absence() {
        let absent = Assert {
            body_not: Some("delegate".to_owned()),
            ..Assert::default()
        };
        assert!(
            absent
                .check(&serde_json::json!({"messages": []}))
                .is_empty()
        );
        assert_eq!(
            absent
                .check(&serde_json::json!({"messages": [{"content": "delegate"}]}))
                .len(),
            1
        );
    }
}
