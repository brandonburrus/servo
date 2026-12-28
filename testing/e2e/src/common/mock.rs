//! The fake endpoint the scenarios script: Chat Completions, and Messages, Responses,
//! Generate Content, and Interactions at the paths those APIs have.
//!
//! It replays `reply` one entry per request, asserts on each request *before*
//! answering it, and remembers every request so a test can see what the wire
//! actually carried.
//!
//! A failed assertion is recorded, not returned: the client only understands
//! HTTP, and a 500 would turn a wrong request into a retry and hide the bug
//! behind the retry policy.

use std::collections::VecDeque;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use futures::{StreamExt as _, stream};
use serde_json::{Value, json};
use tokio::sync::oneshot;

use super::scenario::{Assert, Reply};

pub mod generate_content;
pub mod interactions;
pub mod messages;
pub mod responses;
pub mod reviewer;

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
                    .route("/v1/chat/completions", post(chat_completions))
                    .route("/v1/messages", post(messages::serve))
                    .route("/v1/responses", post(responses::serve))
                    .route("/v1/models", get(models))
                    .route("/v1/models/{*call}", post(generate_content::serve))
                    .route("/v1/interactions", post(interactions::serve))
                    .route("/v1/systemone", post(reviewer::serve))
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

    /// The requests of the session one of whose user messages holds `text`.
    #[must_use]
    pub fn requests_to(&self, text: &str) -> Vec<Value> {
        self.lock()
            .requests
            .iter()
            .filter(|request| was_told(request, text))
            .cloned()
            .collect()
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

    /// List `models`, the `data` of the answer to `GET /v1/models`. Without this the
    /// address is not there, as on an endpoint that has no list.
    #[must_use]
    pub fn listing(self, models: Value) -> Self {
        self.lock().models = Some(models);
        self
    }

    /// How many times the endpoint was asked for its models.
    #[must_use]
    pub fn asked_for_models(&self) -> usize {
        self.lock().asked_for_models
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
    /// How reviews are answered.
    verdicts: Vec<reviewer::Verdict>,
    reviews: Vec<reviewer::Review>,
    /// The models it lists, when a test gives it a list.
    models: Option<Value>,
    asked_for_models: usize,
    /// When the previous scripted reply was sent, for `min_gap_ms`.
    last_answered: Option<Instant>,
}

async fn models(State(script): State<Arc<Mutex<Script>>>) -> Response {
    let mut script = script.lock().expect("the mock's lock");
    script.asked_for_models += 1;
    match &script.models {
        Some(models) => axum::Json(json!({"object": "list", "data": models})).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// The opening of the instructions servo gives the summarizer for a title
/// (`titler::SYSTEM_PROMPT`), which is how a title request is told from a turn.
const TITLE_REQUEST: &str = "You write short titles for conversations";

/// Whether this request is servo asking for a session title.
fn asks_for_a_title(request: &Value) -> bool {
    let chat_completions = &request["messages"][0]["content"];
    let messages = &request["system"];
    let responses = &request["input"][0]["content"];
    let generate_content = &request["systemInstruction"]["parts"][0]["text"];
    let interactions = &request["system_instruction"];
    let instructions = [
        chat_completions,
        messages,
        &messages[0]["text"],
        responses,
        generate_content,
        interactions,
    ];
    instructions
        .into_iter()
        .filter_map(Value::as_str)
        .any(|content| content.starts_with(TITLE_REQUEST))
}

/// How an API writes a reply, streamed or whole.
type Answer = fn(&Reply, bool) -> Response;

async fn chat_completions(
    State(script): State<Arc<Mutex<Script>>>,
    headers: HeaderMap,
    body: String,
) -> Response {
    handle(script, headers, body, answer).await
}

/// Whether the session that sent `request` was told `text`.
fn was_told(request: &Value, text: &str) -> bool {
    request
        .get("messages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|message| message.get("role").and_then(Value::as_str) == Some("user"))
        .filter_map(|message| message.get("content"))
        .any(|content| match content {
            Value::String(content) => content.contains(text),
            // The words themselves: the parts as JSON would escape them and hold `type`.
            parts => parts
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|part| part.get("text").and_then(Value::as_str))
                .any(|words| words.contains(text)),
        })
}

impl Script {
    /// The reply `request` gets: one that names its session, else one that names
    /// nobody.
    fn next_reply(&mut self, request: &Value) -> Option<Reply> {
        let named = self
            .replies
            .iter()
            .position(|reply| reply.to.as_deref().is_some_and(|to| was_told(request, to)));
        let index = named.or_else(|| self.replies.iter().position(|reply| reply.to.is_none()))?;
        self.replies.remove(index)
    }
}

/// Wait until the endpoint has received `count` requests, for as long as a scenario
/// is given at most.
async fn arrived(script: &Mutex<Script>, count: usize) {
    let give_up = Instant::now() + Duration::from_secs(20);
    while Instant::now() < give_up {
        if script.lock().expect("the mock's lock").requests.len() >= count {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    script
        .lock()
        .expect("the mock's lock")
        .failures
        .push(format!(
            "a reply waited for request {count}, which never came"
        ));
}

/// One request: record it, check it, then answer it.
async fn handle(
    script: Arc<Mutex<Script>>,
    headers: HeaderMap,
    body: String,
    answer: Answer,
) -> Response {
    if let Ok(request) = serde_json::from_str::<Value>(&body)
        && let Some(review) = reviewer::asked_of_a_chat_model(&request)
    {
        let streamed = request["stream"].as_bool().unwrap_or(false);
        return respond(
            &reviewer::as_a_chat_model(script, review).await,
            streamed,
            answer,
        );
    }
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
            return respond(&title, streamed, answer);
        }
        let previous = state.requests.last().cloned();
        state.requests.push(request.clone());
        let Some(reply) = state.next_reply(&request) else {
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
    if reply.after_requests > 0 {
        arrived(&script, reply.after_requests).await;
    }
    let delay = Duration::from_millis(reply.delay_ms);
    if !delay.is_zero() {
        tokio::time::sleep(delay).await;
    }
    script.lock().expect("the mock's lock").last_answered = Some(Instant::now());
    respond(&reply, streamed, answer)
}

fn respond(reply: &Reply, streamed: bool, answer: Answer) -> Response {
    if reply.disconnect {
        return hang_up();
    }
    let mut response = match reply.status {
        Some(status) => refuse(reply, status),
        None => answer(reply, streamed),
    };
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

/// A response whose body fails before its first byte, which makes the server close the
/// connection in the middle of it.
fn hang_up() -> Response {
    let broken = std::io::Error::from(std::io::ErrorKind::ConnectionReset);
    Body::from_stream(stream::once(async { Err::<String, _>(broken) })).into_response()
}

fn refuse(reply: &Reply, status: u16) -> Response {
    let status = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let mut response = match &reply.error_body {
        Some(body) => (status, axum::Json(body.clone())).into_response(),
        None => failure(status, "scenario failure"),
    };
    if let Some(seconds) = reply.retry_after_s
        && let Ok(value) = HeaderValue::from_str(&seconds.to_string())
    {
        response.headers_mut().insert(header::RETRY_AFTER, value);
    }
    response
}

fn answer(reply: &Reply, streamed: bool) -> Response {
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
    // The streamed reply: the text in pieces, one chunk per tool call unless the reply has pauses, then the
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
        let arguments = call.arguments.to_string();
        // A reply with pauses writes its calls in pieces too, for them to fall between.
        let (first, rest) = match reply.piece_ms {
            0 => (arguments.as_str(), Vec::new()),
            _ => ("", pieces(&arguments)),
        };
        events.push(json!({"choices": [{"index": 0, "delta": {"tool_calls": [{
            "index": index,
            "id": format!("call_{index}"),
            "type": "function",
            "function": {"name": call.name, "arguments": first},
        }]}}]}));
        for piece in rest {
            events.push(json!({"choices": [{"index": 0, "delta": {"tool_calls": [{
                "index": index,
                "function": {"arguments": piece},
            }]}}]}));
        }
    }
    events.push(json!({"choices": [{"index": 0, "delta": {}, "finish_reason": finish_reason}]}));
    // Usage comes in a chunk with no choices, which is the one shape the client
    // has to read without a delta in it.
    events.push(json!({
        "choices": [],
        "usage": usage,
    }));
    let mut lines: Vec<String> = events
        .into_iter()
        .map(|event| format!("data: {}\n\n", served_by(event, reply)))
        .collect();
    lines.push("data: [DONE]\n\n".to_owned());
    event_stream(lines, Duration::from_millis(reply.piece_ms))
}

/// A streamed body of `lines`, with `pause` before each.
fn event_stream(lines: Vec<String>, pause: Duration) -> Response {
    let body = if pause.is_zero() {
        Body::from(lines.concat())
    } else {
        Body::from_stream(stream::iter(lines).then(move |line| async move {
            tokio::time::sleep(pause).await;
            Ok::<_, Infallible>(line)
        }))
    };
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
mod tests;
