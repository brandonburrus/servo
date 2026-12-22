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
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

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
    /// When the previous scripted reply was sent, for `min_gap_ms`.
    last_answered: Option<Instant>,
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
                text: Some(state.title.clone().unwrap_or_default()),
                ..Reply::default()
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
            .chain(reply.assert.check_extension(previous.as_ref(), &request))
            .chain(
                reply
                    .assert
                    .check_gap(state.last_answered.map(|answered| answered.elapsed())),
            );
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
    script.lock().expect("the mock's lock").last_answered = Some(Instant::now());
    respond(&reply, streamed)
}

fn respond(reply: &Reply, streamed: bool) -> Response {
    let mut response = answer(reply, streamed);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    for (name, value) in &reply.headers {
        if let (Ok(name), Ok(value)) = (
            header::HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(&expand_dates(value, now)),
        ) {
            response.headers_mut().insert(name, value);
        }
    }
    response
}

fn answer(reply: &Reply, streamed: bool) -> Response {
    if let Some(status) = reply.status {
        let status = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let mut response = match &reply.error_body {
            Some(body) => (status, axum::Json(body.clone())).into_response(),
            None => failure(status, "scenario failure"),
        };
        if let Some(seconds) = reply.retry_after_s {
            let value = HeaderValue::from_str(&seconds.to_string());
            if let Ok(value) = value {
                response.headers_mut().insert(header::RETRY_AFTER, value);
            }
        }
        return response;
    }

    let ordinary = if reply.tool_calls.is_empty() {
        "stop"
    } else {
        "tool_calls"
    };
    let finish_reason = reply.finish_reason.as_deref().unwrap_or(ordinary);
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
        let mut message = json!({
            "role": "assistant",
            "content": reply.text.clone().unwrap_or_default(),
            "tool_calls": tool_calls,
        });
        for (field, thought) in thoughts(reply) {
            message[field] = json!(thought);
        }
        if let Some(refusal) = &reply.refusal {
            message["content"] = Value::Null;
            message["refusal"] = json!(refusal);
        }
        let body = served_by(
            json!({
                "choices": [{
                    "index": 0,
                    "message": message,
                    "finish_reason": finish_reason,
                }],
                "usage": usage,
            }),
            reply,
        );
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
    for (field, thought) in thoughts(reply) {
        for piece in pieces(thought) {
            events.push(json!({"choices": [{"index": 0, "delta": {field: piece}}]}));
        }
    }
    if let Some(text) = &reply.text {
        for piece in pieces(text) {
            events.push(json!({"choices": [{"index": 0, "delta": {"content": piece}}]}));
        }
    }
    if let Some(refusal) = &reply.refusal {
        for piece in pieces(refusal) {
            events.push(json!({"choices": [{"index": 0, "delta": {"refusal": piece}}]}));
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
        body.push_str(&served_by(event, reply).to_string());
        body.push_str("\n\n");
    }
    body.push_str("data: [DONE]\n\n");
    ([(header::CONTENT_TYPE, "text/event-stream")], body).into_response()
}

/// The thought a reply scripts, under the field or fields it names.
fn thoughts(reply: &Reply) -> impl Iterator<Item = (&'static str, &String)> {
    [
        ("reasoning_content", &reply.reasoning_content),
        ("reasoning", &reply.reasoning),
    ]
    .into_iter()
    .filter_map(|(field, thought)| Some((field, thought.as_ref()?)))
}

/// `body` with the fields a gateway adds at the top level to say who answered.
fn served_by(mut body: Value, reply: &Reply) -> Value {
    if let Some(served) = &reply.served {
        for (name, value) in [
            ("model", &served.model),
            ("system_fingerprint", &served.system_fingerprint),
            ("service_tier", &served.service_tier),
        ] {
            if let Some(value) = value {
                body[name] = json!(value);
            }
        }
    }
    body
}

/// `value` with each `{now+Ns}` or `{now-Ns}` written as the HTTP date that many
/// seconds from `now` (seconds since the epoch). Anything else is left alone, so
/// a header that is not a date passes through untouched.
fn expand_dates(value: &str, now: u64) -> String {
    let placeholder = regex::Regex::new(r"\{now([+-])(\d+)s\}").expect("a valid pattern");
    placeholder
        .replace_all(value, |captures: &regex::Captures| {
            let offset: u64 = captures[2].parse().unwrap_or(0);
            let at = if &captures[1] == "+" {
                now.saturating_add(offset)
            } else {
                now.saturating_sub(offset)
            };
            http_date(at)
        })
        .into_owned()
}

/// Seconds since the epoch as an IMF-fixdate, the one form HTTP servers must
/// send (`Sun, 06 Nov 1994 08:49:37 GMT`).
fn http_date(seconds: u64) -> String {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let days = seconds / 86_400;
    let in_day = seconds % 86_400;
    // Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm), shifted
    // so a year starts on 1 March and the leap day is its last.
    let shifted = days + 719_468;
    let era = shifted / 146_097;
    let day_of_era = shifted % 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 2
    } else {
        month_index - 10
    };
    let year = year_of_era + era * 400 + u64::from(month < 2);
    format!(
        "{}, {day:02} {} {year} {:02}:{:02}:{:02} GMT",
        DAYS[(days % 7) as usize],
        MONTHS[month as usize],
        in_day / 3_600,
        in_day % 3_600 / 60,
        in_day % 60,
    )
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
    /// What stops this request from having waited as long as the scenario says,
    /// given how long ago the previous reply was sent.
    fn check_gap(&self, since_last_reply: Option<Duration>) -> Vec<String> {
        let Some(required) = self.min_gap_ms else {
            return Vec::new();
        };
        match since_last_reply {
            None => vec!["min_gap_ms needs an earlier reply, and this is the first".to_owned()],
            Some(gap) if gap < Duration::from_millis(required) => vec![format!(
                "the request came {}ms after the previous reply, expected at least {required}ms",
                gap.as_millis()
            )],
            Some(_) => Vec::new(),
        }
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
    use std::time::Duration;

    use axum::http::HeaderMap;

    use super::Assert;

    use super::{Reply, expand_dates, http_date, respond};

    fn body_of(response: axum::response::Response) -> String {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("a runtime");
        let bytes = runtime
            .block_on(axum::body::to_bytes(response.into_body(), usize::MAX))
            .expect("the body");
        String::from_utf8(bytes.to_vec()).expect("utf-8")
    }

    fn chunks(body: &str) -> Vec<serde_json::Value> {
        body.lines()
            .filter_map(|line| line.strip_prefix("data: "))
            .filter_map(|data| serde_json::from_str(data).ok())
            .collect()
    }

    fn served() -> super::super::scenario::Served {
        super::super::scenario::Served {
            model: Some("other-model".to_owned()),
            system_fingerprint: Some("fp_1".to_owned()),
            service_tier: Some("default".to_owned()),
        }
    }

    #[test]
    fn a_failure_with_no_body_of_its_own_says_scenario_failure() {
        let reply = Reply {
            status: Some(500),
            ..Reply::default()
        };
        let body = body_of(respond(&reply, false));
        assert_eq!(body, r#"{"error":{"message":"scenario failure"}}"#);
    }

    #[test]
    fn a_failure_carries_the_error_body_and_headers_the_scenario_names() {
        let reply = Reply {
            status: Some(429),
            error_body: Some(serde_json::json!({"error": {"code": "insufficient_quota"}})),
            headers: [("retry-after-ms".to_owned(), "1500".to_owned())].into(),
            ..Reply::default()
        };
        let response = respond(&reply, false);
        assert_eq!(response.status(), 429);
        assert_eq!(response.headers()["retry-after-ms"], "1500");
        assert_eq!(
            body_of(response),
            r#"{"error":{"code":"insufficient_quota"}}"#
        );
    }

    #[test]
    fn a_whole_reply_carries_a_refusal_the_ending_and_the_served_fields() {
        let reply = Reply {
            refusal: Some("I cannot help".to_owned()),
            finish_reason: Some("content_filter".to_owned()),
            served: Some(served()),
            headers: [("x-extra".to_owned(), "yes".to_owned())].into(),
            ..Reply::default()
        };
        let response = respond(&reply, false);
        assert_eq!(response.headers()["x-extra"], "yes");
        let body: serde_json::Value = serde_json::from_str(&body_of(response)).expect("json");
        assert_eq!(body["choices"][0]["message"]["refusal"], "I cannot help");
        assert!(body["choices"][0]["message"]["content"].is_null(), "{body}");
        assert_eq!(body["choices"][0]["finish_reason"], "content_filter");
        assert_eq!(body["model"], "other-model");
        assert_eq!(body["system_fingerprint"], "fp_1");
        assert_eq!(body["service_tier"], "default");
    }

    #[test]
    fn a_streamed_reply_carries_the_refusal_in_pieces_and_the_served_fields_in_each_chunk() {
        let reply = Reply {
            refusal: Some("I cannot help with that".to_owned()),
            finish_reason: Some("weird_reason".to_owned()),
            served: Some(served()),
            ..Reply::default()
        };
        let body = body_of(respond(&reply, true));
        let chunks = chunks(&body);
        let refusal: String = chunks
            .iter()
            .filter_map(|chunk| chunk["choices"][0]["delta"]["refusal"].as_str())
            .collect();
        assert_eq!(refusal, "I cannot help with that");
        assert!(
            chunks
                .iter()
                .all(|chunk| chunk["choices"][0]["delta"].get("content").is_none())
        );
        assert!(
            chunks
                .iter()
                .any(|chunk| chunk["choices"][0]["finish_reason"] == "weird_reason")
        );
        assert!(
            chunks
                .iter()
                .filter(|chunk| !chunk["choices"].as_array().is_some_and(Vec::is_empty))
                .all(|chunk| chunk["model"] == "other-model"
                    && chunk["system_fingerprint"] == "fp_1"
                    && chunk["service_tier"] == "default"),
            "{body}"
        );
    }

    #[test]
    fn an_http_date_is_written_the_way_the_header_is_defined() {
        assert_eq!(http_date(784_111_777), "Sun, 06 Nov 1994 08:49:37 GMT");
        assert_eq!(http_date(0), "Thu, 01 Jan 1970 00:00:00 GMT");
        assert_eq!(http_date(951_782_400), "Tue, 29 Feb 2000 00:00:00 GMT");
    }

    #[test]
    fn a_now_placeholder_becomes_a_date_that_far_from_the_clock() {
        let now = 1_000_000;
        assert_eq!(expand_dates("{now+2s}", now), http_date(1_000_002));
        assert_eq!(expand_dates("{now-60s}", now), http_date(999_940));
        assert_eq!(expand_dates("5", now), "5");
        assert_eq!(expand_dates("{now+x}", now), "{now+x}");
    }

    #[test]
    fn a_minimum_gap_is_met_missed_or_asked_of_the_first_reply() {
        let asks = Assert {
            min_gap_ms: Some(100),
            ..Assert::default()
        };
        assert!(asks.check_gap(Some(Duration::from_millis(100))).is_empty());
        let missed = asks.check_gap(Some(Duration::from_millis(40)));
        assert_eq!(missed.len(), 1, "{missed:?}");
        assert!(missed[0].contains("40ms"), "{missed:?}");
        let first = asks.check_gap(None);
        assert!(first[0].contains("needs an earlier reply"), "{first:?}");
        assert!(Assert::default().check_gap(Some(Duration::ZERO)).is_empty());
    }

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
