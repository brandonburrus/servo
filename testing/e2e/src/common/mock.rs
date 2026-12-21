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
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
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

    /// Answer a request for a session title with `title` instead of nothing.
    ///
    /// The summarizer is the default model on this endpoint, so a title request
    /// arrives beside the turns a scenario scripts. It is answered here, off the
    /// script and out of every count, so a scenario's replies belong to its turns;
    /// by default the answer is empty, which is no title, so a listing keeps the
    /// first message and does not depend on how fast the answer landed.
    #[must_use]
    pub fn answering_titles(self, title: &str) -> Self {
        self.lock().title = Some(title.to_owned());
        self
    }

    /// Every title request the endpoint received, in order.
    #[must_use]
    pub fn titles(&self) -> Vec<Value> {
        self.lock().titles.clone()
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
    /// What a title request is answered with, when a test wants one.
    title: Option<String>,
    titles: Vec<Value>,
}

/// The opening of the instructions servo gives the summarizer for a title
/// (`titler::SYSTEM_PROMPT`), which is how a title request is told from a turn.
const TITLE_REQUEST: &str = "You write short titles for conversations";

/// Whether this request is servo asking for a session title.
fn asks_for_a_title(request: &Value) -> bool {
    request
        .get("messages")
        .and_then(Value::as_array)
        .and_then(|messages| messages.first())
        .and_then(|message| message.get("content"))
        .and_then(Value::as_str)
        .is_some_and(|content| content.starts_with(TITLE_REQUEST))
}

/// One request: record it, check it, then answer it.
async fn handle(
    State(script): State<Arc<Mutex<Script>>>,
    headers: HeaderMap,
    body: String,
) -> Response {
    let (reply, request) = {
        let mut state = script.lock().expect("the mock's lock");
        let number = state.requests.len() + 1;
        let Ok(request) = serde_json::from_str::<Value>(&body) else {
            state
                .failures
                .push(format!("request {number} was not json: {body}"));
            return failure(StatusCode::BAD_REQUEST, "the request was not json");
        };
        if asks_for_a_title(&request) {
            state.titles.push(request.clone());
            let streamed = request
                .get("stream")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let title = Reply {
                assert: Assert::default(),
                text: Some(state.title.clone().unwrap_or_default()),
                tool_calls: Vec::new(),
                status: None,
                retry_after_s: None,
                delay_ms: 0,
                usage: None,
            };
            drop(state);
            return respond(&title, streamed);
        }
        let previous = state.requests.last().cloned();
        state.requests.push(request.clone());
        let Some(reply) = state.replies.pop_front() else {
            state
                .failures
                .push(format!("request {number} arrived with no reply left"));
            return failure(StatusCode::INTERNAL_SERVER_ERROR, "no reply left");
        };
        let problems = reply
            .assert
            .check(&request, &headers)
            .into_iter()
            .chain(reply.assert.check_extension(previous.as_ref(), &request));
        for problem in problems {
            state.failures.push(format!("request {number}: {problem}"));
        }
        (reply, request)
    };
    // The endpoint answers in the shape it was asked for, as a real one does, so
    // `--no-stream` sees a whole reply and the default sees the deltas.
    let streamed = request
        .get("stream")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let delay = Duration::from_millis(reply.delay_ms);
    if !delay.is_zero() {
        tokio::time::sleep(delay).await;
    }
    respond(&reply, streamed)
}

fn respond(reply: &Reply, streamed: bool) -> Response {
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

    let finish_reason = if reply.tool_calls.is_empty() {
        "stop"
    } else {
        "tool_calls"
    };
    let usage = reply
        .usage
        .clone()
        .unwrap_or_else(|| json!({"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}));
    if !streamed {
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
        let body = json!({
            "choices": [{
                "index": 0,
                "message": {
                    "role": "assistant",
                    "content": reply.text.clone().unwrap_or_default(),
                    "tool_calls": tool_calls,
                },
                "finish_reason": finish_reason,
            }],
            "usage": usage,
        });
        return (
            [(header::CONTENT_TYPE, "application/json")],
            body.to_string(),
        )
            .into_response();
    }
    // The streamed reply: the text in pieces, one chunk per tool call, then the
    // ending and the usage in chunks of their own, and finally the terminator. A
    // scripted reply is still written as one whole answer in the scenario file;
    // this is what puts it on the wire.
    let mut events = Vec::new();
    if let Some(text) = &reply.text {
        for piece in pieces(text) {
            events.push(json!({"choices": [{"index": 0, "delta": {"content": piece}}]}));
        }
    }
    for (index, call) in reply.tool_calls.iter().enumerate() {
        events.push(json!({"choices": [{"index": 0, "delta": {"tool_calls": [{
            "index": index,
            "id": format!("call_{index}"),
            "type": "function",
            "function": {"name": call.name, "arguments": call.arguments.to_string()},
        }]}}]}));
    }
    events.push(json!({"choices": [{"index": 0, "delta": {}, "finish_reason": finish_reason}]}));
    // Usage comes in a chunk with no choices, which is the one shape the client
    // has to read without a delta in it.
    events.push(json!({
        "choices": [],
        "usage": usage,
    }));
    let mut body = String::new();
    for event in events {
        body.push_str("data: ");
        body.push_str(&event.to_string());
        body.push_str("\n\n");
    }
    body.push_str("data: [DONE]\n\n");
    ([(header::CONTENT_TYPE, "text/event-stream")], body).into_response()
}

/// A reply's text cut into pieces, so reassembling it is part of what is proven.
fn pieces(text: &str) -> Vec<&str> {
    let mut pieces = Vec::new();
    let mut start = 0;
    for (count, (index, _)) in text.char_indices().enumerate() {
        if count > 0 && count % 8 == 0 {
            pieces.push(&text[start..index]);
            start = index;
        }
    }
    if start < text.len() {
        pieces.push(&text[start..]);
    }
    pieces
}

fn failure(status: StatusCode, message: &str) -> Response {
    (status, axum::Json(json!({"error": {"message": message}}))).into_response()
}

impl Assert {
    /// Every assertion this request breaks, in the order they are checked.
    fn check(&self, request: &Value, headers: &HeaderMap) -> Vec<String> {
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
        if let Some(expected) = &self.authorization {
            let actual = headers
                .get(header::AUTHORIZATION)
                .and_then(|value| value.to_str().ok());
            if actual != Some(expected.as_str()) {
                problems.push(match actual {
                    Some(actual) => {
                        format!("expected Authorization header {expected:?}, got {actual:?}")
                    }
                    None => format!(
                        "expected Authorization header {expected:?}, but it was absent or not text"
                    ),
                });
            }
        }
        problems
    }
}

impl Assert {
    /// What stops `request` from being the previous request plus more, when the
    /// scenario says it must be.
    ///
    /// Parsed values are compared rather than bytes because the mock only keeps
    /// what it parsed. That is enough here: the encoder writes sorted keys, so two
    /// equal values are the same bytes.
    fn check_extension(&self, previous: Option<&Value>, request: &Value) -> Vec<String> {
        if !self.extends_previous {
            return Vec::new();
        }
        let Some(previous) = previous else {
            return vec![
                "extends_previous needs an earlier request, and this is the first".to_owned(),
            ];
        };
        let mut problems = Vec::new();
        if previous["tools"] != request["tools"] {
            problems.push("the tool schema changed since the previous request".to_owned());
        }
        let before = previous["messages"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        let now = request["messages"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        if let Some(index) = before.iter().zip(now).position(|(was, is)| was != is) {
            problems.push(format!(
                "message {index} changed since the previous request: was {}, is {}",
                before[index], now[index]
            ));
        }
        if now.len() <= before.len() {
            problems.push(format!(
                "expected more than the previous request's {} messages, got {}",
                before.len(),
                now.len()
            ));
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
    use axum::http::HeaderMap;

    use super::Assert;

    #[test]
    fn a_pattern_that_does_not_compile_is_reported_whichever_way_it_asserts() {
        // `body_not` is satisfied by "no match", so a pattern that cannot compile
        // would verify nothing at all: it has to be reported like any other
        // assertion the request breaks.
        let headers = HeaderMap::new();
        let absent = Assert {
            body_not: Some("[".to_owned()),
            ..Assert::default()
        };
        let problems = absent.check(&serde_json::json!({"messages": []}), &headers);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("not a valid regex"), "{problems:?}");

        let present = Assert {
            body: Some("[".to_owned()),
            ..Assert::default()
        };
        let problems = present.check(&serde_json::json!({"messages": []}), &headers);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("not a valid regex"), "{problems:?}");
    }

    #[test]
    fn a_body_not_pattern_that_compiles_still_asserts_absence() {
        let headers = HeaderMap::new();
        let absent = Assert {
            body_not: Some("delegate".to_owned()),
            ..Assert::default()
        };
        assert!(
            absent
                .check(&serde_json::json!({"messages": []}), &headers)
                .is_empty()
        );
        assert_eq!(
            absent
                .check(
                    &serde_json::json!({"messages": [{"content": "delegate"}]}),
                    &headers
                )
                .len(),
            1
        );
    }

    fn extends() -> Assert {
        Assert {
            extends_previous: true,
            ..Assert::default()
        }
    }

    fn request(tools: &str, messages: &[&str]) -> serde_json::Value {
        let messages: Vec<_> = messages
            .iter()
            .map(|content| serde_json::json!({"role": "user", "content": content}))
            .collect();
        serde_json::json!({"tools": [tools], "messages": messages})
    }

    #[test]
    fn a_request_that_only_adds_messages_extends_the_previous_one() {
        let previous = request("bash", &["system", "one"]);
        let next = request("bash", &["system", "one", "two"]);
        assert!(extends().check_extension(Some(&previous), &next).is_empty());
    }

    #[test]
    fn an_assertion_nobody_asked_for_checks_nothing() {
        let previous = request("bash", &["system", "one"]);
        let unrelated = request("other", &["different"]);
        let unasked = Assert::default();
        assert!(
            unasked
                .check_extension(Some(&previous), &unrelated)
                .is_empty()
        );
        assert!(unasked.check_extension(None, &unrelated).is_empty());
    }

    #[test]
    fn a_changed_earlier_message_names_the_first_one_that_differs() {
        let previous = request("bash", &["system", "one", "two"]);
        let next = request("bash", &["system", "ONE", "TWO", "three"]);
        let problems = extends().check_extension(Some(&previous), &next);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].starts_with("message 1 changed"), "{problems:?}");
    }

    #[test]
    fn a_changed_tool_schema_and_a_request_that_adds_nothing_are_both_reported() {
        let previous = request("bash", &["system", "one"]);
        let next = request("other", &["system", "one"]);
        let problems = extends().check_extension(Some(&previous), &next);
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(problems[0].contains("tool schema"), "{problems:?}");
        assert!(
            problems[1].contains("more than the previous"),
            "{problems:?}"
        );
    }

    #[test]
    fn extends_previous_on_the_first_request_is_reported_not_passed() {
        let first = request("bash", &["system"]);
        let problems = extends().check_extension(None, &first);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(
            problems[0].contains("needs an earlier request"),
            "{problems:?}"
        );
    }

    #[test]
    fn authorization_must_match_exactly_and_report_when_absent_or_wrong() {
        let expected = Assert {
            authorization: Some("Bearer expected".to_owned()),
            ..Assert::default()
        };
        let empty = HeaderMap::new();
        assert_eq!(
            expected
                .check(&serde_json::json!({"messages": []}), &empty)
                .len(),
            1
        );

        let mut wrong = HeaderMap::new();
        wrong.insert("authorization", "Bearer other".parse().expect("header"));
        let problems = expected.check(&serde_json::json!({"messages": []}), &wrong);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("Bearer other"), "{problems:?}");

        let mut right = HeaderMap::new();
        right.insert("authorization", "Bearer expected".parse().expect("header"));
        assert!(
            expected
                .check(&serde_json::json!({"messages": []}), &right)
                .is_empty()
        );
    }
}
