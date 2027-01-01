//! A stand-in for the runtime, which speaks its protocol and says what a test tells it
//! to, and the tests of whole conversations with it.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use copilot_sdk::CreateSessionOptions;
use futures::StreamExt as _;
use serde_json::{Value, json};
use servo_agent_plugin_sdk::protocol::{
    AssistantBlock, CallId, Message, ModelDelta, ModelRequest, ReasoningEffort, ToolCall,
    ToolDefinition, Usage,
};
use servo_agent_plugin_sdk::{CancellationToken, Error, Registry, Result};
use tokio::io::{
    AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader, DuplexStream, ReadHalf,
};

use super::*;
use crate::body::{Body, encode};
use crate::runtime::Runtime;

/// Point a conversation on `mock/<port>` at a model server on this machine, which the
/// runtime asks without being signed in.
pub(crate) fn redirect(setup: &mut CreateSessionOptions) {
    let Some(port) = setup.model.as_deref().and_then(|m| m.strip_prefix("mock/")) else {
        return;
    };
    let providers = json!([{
        "name": "mock",
        "type": "openai",
        "wireApi": "completions",
        "baseUrl": format!("http://127.0.0.1:{port}/v1"),
        "apiKey": "x",
    }]);
    let models = json!([{
        "id": port,
        "provider": "mock",
        "wireModel": "m",
        "maxPromptTokens": 100_000,
        "maxOutputTokens": 8_000,
    }]);
    setup.inference.providers = Some(serde_json::from_value(providers).expect("a provider"));
    setup.inference.models = Some(serde_json::from_value(models).expect("a model"));
}

/// A model that the stand-in never answers for.
const HANGS: &str = "hangs";

type Calls = Arc<Mutex<Vec<(String, Value)>>>;

/// The stand-in: what it was asked, and what it says when it is next given something to
/// answer.
pub(crate) struct Standin {
    pub(crate) runtime: Arc<Runtime>,
    calls: Calls,
    says: Arc<Mutex<VecDeque<Vec<Value>>>>,
}

impl Standin {
    pub(crate) async fn new() -> Self {
        Self::with(json!({ "ok": true, "protocolVersion": 4, "version": "1.0.129" }))
            .await
            .expect("greets")
    }

    pub(crate) async fn with(hello: Value) -> Result<Self> {
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        let calls = Calls::default();
        let says = Arc::new(Mutex::new(VecDeque::new()));
        tokio::spawn(serve(theirs, hello, Arc::clone(&calls), Arc::clone(&says)));
        let (input, output) = tokio::io::split(ours);
        let folder = tempfile::tempdir().expect("a folder");
        let runtime = Runtime::over(input, output, folder, None).await?;
        Ok(Self {
            runtime,
            calls,
            says,
        })
    }

    /// Say `events` once the runtime is next given a message, or the last result it
    /// waits for.
    pub(crate) fn then(&self, events: Vec<Value>) {
        self.says.lock().expect("no panic").push_back(events);
    }

    /// The parameters of every call of `method`.
    pub(crate) fn asked(&self, method: &str) -> Vec<Value> {
        let calls = self.calls.lock().expect("no panic");
        let wanted = calls.iter().filter(|(name, _)| name == method);
        wanted.map(|(_, params)| params.clone()).collect()
    }

    pub(crate) async fn reply(&self, body: Body) -> Vec<Result<ModelDelta>> {
        let cancel = CancellationToken::new();
        match crate::live::send(Arc::clone(&self.runtime), body, cancel).await {
            Ok(stream) => stream.collect().await,
            Err(error) => vec![Err(error)],
        }
    }

    /// Wait until `method` was called `times` times, for what is told and not awaited.
    pub(crate) async fn called(&self, method: &str, times: usize) {
        for _ in 0..500 {
            if self.asked(method).len() == times {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        }
        panic!("{method} was called {} times", self.asked(method).len());
    }
}

fn framed(message: &Value) -> Vec<u8> {
    let body = message.to_string();
    format!("Content-Length: {}\r\n\r\n{body}", body.len()).into_bytes()
}

async fn read_message(input: &mut BufReader<ReadHalf<DuplexStream>>) -> Option<Value> {
    let mut length = 0;
    loop {
        let mut line = String::new();
        if input.read_line(&mut line).await.ok()? == 0 {
            return None;
        }
        match line.trim().split_once(':') {
            Some((_, stated)) => length = stated.trim().parse().ok()?,
            None => break,
        }
    }
    let mut body = vec![0; length];
    input.read_exact(&mut body).await.ok()?;
    serde_json::from_slice(&body).ok()
}

async fn serve(
    stream: DuplexStream,
    hello: Value,
    calls: Calls,
    says: Arc<Mutex<VecDeque<Vec<Value>>>>,
) {
    let (input, mut output) = tokio::io::split(stream);
    let mut input = BufReader::new(input);
    let mut open = 0_usize;
    while let Some(message) = read_message(&mut input).await {
        let method = message["method"].as_str().unwrap_or_default().to_owned();
        let params = message["params"].clone();
        calls
            .lock()
            .expect("no panic")
            .push((method.clone(), params.clone()));
        if params["model"] == HANGS {
            continue;
        }
        let result = match method.as_str() {
            "connect" => hello.clone(),
            "session.create" => json!({ "sessionId": params["sessionId"] }),
            "session.sendMessages" => json!({ "messageIds": [] }),
            "session.send" => json!({ "messageId": "u1" }),
            "session.tools.handlePendingToolCall" | "session.options.update" => {
                json!({ "success": true })
            }
            "account.getCurrentAuth" => json!({ "authErrors": ["no token"] }),
            "models.list" => {
                json!({ "models": [{ "id": "m", "name": "Model M", "capabilities": {} }] })
            }
            _ => json!({}),
        };
        let mut bytes = framed(&json!({ "jsonrpc": "2.0", "id": message["id"], "result": result }));
        if method == "session.tools.handlePendingToolCall" {
            open = open.saturating_sub(1);
        }
        let answers = method == "session.sendMessages"
            || (method == "session.tools.handlePendingToolCall" && open == 0);
        if answers {
            let events = says.lock().expect("no panic").pop_front();
            for event in events.unwrap_or_default() {
                if event["type"] == "external_tool.requested" {
                    open += 1;
                }
                bytes.extend(framed(&json!({
                    "jsonrpc": "2.0",
                    "method": "session.event",
                    "params": { "sessionId": params["sessionId"], "event": event },
                })));
            }
        }
        if output.write_all(&bytes).await.is_err() {
            return;
        }
    }
}

pub(crate) fn event(kind: &str, data: Value) -> Value {
    json!({
        "id": "e1",
        "timestamp": "2026-12-26T12:00:00Z",
        "parentId": null,
        "type": kind,
        "data": data,
    })
}

pub(crate) fn delta(text: &str) -> Value {
    event(
        "assistant.message_delta",
        json!({ "messageId": "m1", "deltaContent": text }),
    )
}

pub(crate) fn usage(input: u64, output: u64, credits: f64) -> Value {
    event(
        "assistant.usage",
        json!({
            "model": "claude-opus-5.6",
            "inputTokens": input,
            "outputTokens": output,
            "cacheReadTokens": 3,
            "finishReason": "stop",
            "copilotUsage": { "totalNanoAiu": credits },
        }),
    )
}

pub(crate) fn idle() -> Value {
    event("session.idle", json!({}))
}

/// A reply that says `text` and ends the turn.
pub(crate) fn answers(text: &str) -> Vec<Value> {
    vec![
        delta(text),
        usage(10, 2, 1e9),
        event(
            "assistant.message",
            json!({ "messageId": "m1", "content": text }),
        ),
        idle(),
    ]
}

/// A reply that says `text` and runs `commands`, each a call id and a command.
pub(crate) fn runs(text: &str, commands: &[(&str, &str)]) -> Vec<Value> {
    let requests: Vec<Value> = commands
        .iter()
        .map(|(id, command)| {
            json!({ "toolCallId": id, "name": "bash", "arguments": { "command": command } })
        })
        .collect();
    let mut events = vec![
        usage(10, 2, 1e9),
        event(
            "assistant.message",
            json!({ "messageId": "m2", "content": text, "toolRequests": requests }),
        ),
    ];
    events.extend(commands.iter().map(|(id, command)| request(id, command)));
    events
}

pub(crate) fn request(id: &str, command: &str) -> Value {
    event(
        "external_tool.requested",
        json!({
            // What the runtime says of a tool the SDK was given no handler for.
            "hasHandler": false,
            "requestId": format!("r-{id}"),
            "toolCallId": id,
            "toolName": "bash",
            "arguments": { "command": command },
        }),
    )
}

pub(crate) fn bash() -> ToolDefinition {
    serde_json::from_value(json!({ "type": "function", "function": {
        "name": "bash",
        "description": "Run a command.",
        "parameters": { "type": "object", "properties": { "command": { "type": "string" } } },
    } }))
    .expect("a tool")
}

pub(crate) fn asks(messages: Vec<Message>) -> ModelRequest {
    ModelRequest::new(
        "You are Servo.".to_owned(),
        messages,
        vec![bash()],
        serde_json::Map::new(),
        None,
        false,
        servo_agent_plugin_sdk::protocol::Media::default(),
    )
}

pub(crate) fn body_of(model: &str, request: &ModelRequest) -> Body {
    let bytes = encode(model, request).expect("encodes");
    serde_json::from_slice(&bytes).expect("a body")
}

fn body(messages: Vec<Message>) -> Body {
    body_of("claude-opus-5.6", &asks(messages))
}

fn said_and_ran(text: &str, commands: &[(&str, &str)]) -> Message {
    let mut blocks = vec![AssistantBlock::text(text)];
    blocks.extend(commands.iter().map(|(id, command)| {
        AssistantBlock::tool_call(ToolCall::new(
            CallId::from(*id),
            "bash".to_owned(),
            // Written with a space, as a model may.
            format!("{{\"command\": \"{command}\"}}"),
        ))
    }));
    Message::assistant_blocks(blocks)
}

fn result(id: &str, text: &str) -> Message {
    Message::tool_text(CallId::from(id), text)
}

/// The text, the call ids, the finish reason, and the usage of a reply that worked.
pub(crate) fn read(deltas: Vec<Result<ModelDelta>>) -> (String, Vec<String>, String, Usage) {
    let (mut text, mut calls, mut end) = (String::new(), Vec::new(), None);
    for delta in deltas {
        match delta.expect("no error") {
            ModelDelta::Text(piece) => text.push_str(&piece.text),
            ModelDelta::ToolCall { id, .. } => calls.push(id.expect("an id").to_string()),
            ModelDelta::Finish {
                finish_reason,
                usage,
            } => end = Some((finish_reason.as_str().to_owned(), usage)),
            _ => {}
        }
    }
    let (reason, usage) = end.expect("a finish");
    (text, calls, reason, usage)
}

#[tokio::test]
async fn it_registers_one_provider_and_takes_no_settings() {
    let plugin = plugin();
    let mut registry = Registry::new(ID);
    let none = PluginConfig::new(serde_json::Map::new());
    plugin
        .register(&mut registry, &none)
        .await
        .expect("registers");
    let contributions = registry.into_contributions();
    assert_eq!(contributions.providers().len(), 1);

    // Whatever registers it, there is one program for each sign-in.
    let (one, other) = (CopilotFactory::shared(), CopilotFactory::shared());
    assert!(one.shares_with(&other));
    assert!(!one.shares_with(&CopilotFactory::default()));

    let mut settings = serde_json::Map::new();
    settings.insert("path".to_owned(), json!("/x"));
    let mut registry = Registry::new(ID);
    let settings = PluginConfig::new(settings);
    assert!(plugin.register(&mut registry, &settings).await.is_err());
    assert_eq!(
        plugin.config_schema().expect("a schema")["additionalProperties"],
        false
    );
}

#[tokio::test]
async fn a_conversation_goes_on_in_the_runtime_that_holds_it() {
    let standin = Standin::new().await;
    standin.then(runs("Looking.", &[("a", "ls"), ("b", "pwd")]));
    let (text, calls, reason, spent) = read(standin.reply(body(vec![Message::user("Go")])).await);
    assert_eq!((text.as_str(), reason.as_str()), ("Looking.", "tool_calls"));
    assert_eq!(calls, ["a", "b"]);
    assert_eq!(spent.input_tokens, 10);
    assert_eq!(spent.cached_tokens, Some(3));
    // A credit is a cent.
    assert_eq!(spent.charged_nano_usd, Some(10_000_000));

    standin.then(answers("Done."));
    let mut messages = vec![
        Message::user("Go"),
        said_and_ran("Looking.", &[("a", "ls"), ("b", "pwd")]),
        result("a", "x"),
        result("b", "/"),
    ];
    let (text, calls, reason, _) = read(standin.reply(body(messages.clone())).await);
    assert_eq!((text.as_str(), reason.as_str()), ("Done.", "stop"));
    assert!(calls.is_empty());
    let results = standin.asked("session.tools.handlePendingToolCall");
    assert_eq!(results[0]["requestId"], "r-a");
    assert_eq!(results[0]["result"]["textResultForLlm"], "x");
    assert_eq!(results[1]["requestId"], "r-b");

    standin.then(answers("Again."));
    messages.extend([Message::assistant("Done."), Message::user("More")]);
    let (text, ..) = read(standin.reply(body(messages)).await);
    assert_eq!(text, "Again.");
    assert_eq!(standin.asked("session.create").len(), 1);
    assert!(
        standin
            .asked("session.history.importConversation")
            .is_empty()
    );
    let sent = standin.asked("session.sendMessages");
    assert_eq!(sent[1]["messages"], json!([{ "prompt": "More" }]));
}

#[tokio::test]
async fn a_changed_history_is_written_into_a_new_conversation() {
    let standin = Standin::new().await;
    standin.then(answers("One."));
    read(standin.reply(body(vec![Message::user("Go")])).await);

    // The first message was dropped, and the turn is at a command's result.
    standin.then(answers("Two."));
    let messages = vec![
        Message::user("A summary"),
        said_and_ran("", &[("a", "ls")]),
        result("a", "x"),
    ];
    let (text, ..) = read(standin.reply(body(messages)).await);
    assert_eq!(text, "Two.");
    assert_eq!(standin.asked("session.create").len(), 2);
    let imported = standin.asked("session.history.importConversation");
    let kinds: Vec<&str> = imported[0]["events"]
        .as_array()
        .expect("events")
        .iter()
        .map(|event| event["type"].as_str().expect("a type"))
        .collect();
    assert_eq!(
        kinds,
        [
            "user.message",
            "assistant.message",
            "tool.execution_start",
            "tool.execution_complete"
        ]
    );
    assert_eq!(imported[0]["events"][2]["data"]["toolName"], "bash");
    // Nothing new was said, so the conversation goes on from the result.
    assert_eq!(
        standin.asked("session.sendMessages")[1]["messages"],
        json!([])
    );
}

#[tokio::test]
async fn what_is_said_while_a_command_runs_joins_the_turn() {
    let standin = Standin::new().await;
    standin.then(runs("", &[("a", "ls")]));
    read(standin.reply(body(vec![Message::user("Go")])).await);
    standin.then(answers("Ok."));
    let messages = vec![
        Message::user("Go"),
        said_and_ran("", &[("a", "ls")]),
        result("a", "x"),
        Message::user("Hurry"),
    ];
    read(standin.reply(body(messages)).await);
    let sent = standin.asked("session.send");
    assert_eq!(sent[0]["prompt"], "Hurry");
    assert_eq!(sent[0]["mode"], "immediate");
    let calls = standin.calls.lock().expect("no panic");
    let at = |method: &str| calls.iter().position(|(name, _)| name == method);
    assert!(at("session.send") < at("session.tools.handlePendingToolCall"));
}

#[tokio::test]
async fn a_result_waits_for_a_runtime_that_has_not_asked_for_it() {
    let standin = Standin::new().await;
    let mut events = runs("", &[("a", "ls")]);
    let late = events.pop().expect("the request");
    standin.then(events);
    let first = read(standin.reply(body(vec![Message::user("Go")])).await);
    assert_eq!(first.1, ["a"]);

    let messages = vec![
        Message::user("Go"),
        said_and_ran("", &[("a", "ls")]),
        result("a", "x"),
    ];
    let runtime = Arc::clone(&standin.runtime);
    let stream = crate::live::send(runtime, body(messages), CancellationToken::new());
    let mut stream = stream.await.expect("starts");
    assert!(
        standin
            .asked("session.tools.handlePendingToolCall")
            .is_empty()
    );
    // Any call lets the stand-in speak for the conversation.
    standin.then(vec![late]);
    let session = &standin.asked("session.create")[0]["sessionId"];
    let nudge = json!({ "sessionId": session, "messages": [] });
    standin.runtime.tell("session.sendMessages", nudge);
    standin.then(answers("Ok."));
    let mut deltas = Vec::new();
    while let Some(delta) = stream.next().await {
        deltas.push(delta);
    }
    assert_eq!(read(deltas).0, "Ok.");
    assert_eq!(
        standin.asked("session.tools.handlePendingToolCall")[0]["requestId"],
        "r-a"
    );
}

#[tokio::test]
async fn a_command_no_reply_named_is_run_through_servo_too() {
    let standin = Standin::new().await;
    // A step that reviews the work asks for two at once.
    standin.then(vec![request("a", "git diff"), request("b", "ls")]);
    let first = read(standin.reply(body(vec![Message::user("Go")])).await);
    assert_eq!(
        (first.1.as_slice(), first.2.as_str()),
        (&["a".to_owned()][..], "tool_calls")
    );
    let mut messages = vec![
        Message::user("Go"),
        said_and_ran("", &[("a", "git diff")]),
        result("a", "x"),
    ];
    let second = read(standin.reply(body(messages.clone())).await);
    assert_eq!(second.1, ["b"]);
    standin.then(answers("Good."));
    messages.extend([said_and_ran("", &[("b", "ls")]), result("b", "y")]);
    assert_eq!(read(standin.reply(body(messages)).await).0, "Good.");
    assert_eq!(standin.asked("session.create").len(), 1);
}

#[tokio::test]
async fn a_reply_that_is_stopped_or_dropped_ends_its_conversation() {
    let standin = Standin::new().await;
    standin.then(vec![delta("Star")]);
    let cancel = CancellationToken::new();
    let runtime = Arc::clone(&standin.runtime);
    let stream = crate::live::send(runtime, body(vec![Message::user("Go")]), cancel.clone());
    let mut stream = stream.await.expect("starts");
    assert!(matches!(stream.next().await, Some(Ok(ModelDelta::Text(_)))));
    cancel.cancel();
    assert!(stream.next().await.is_none());
    drop(stream);
    standin.called("session.abort", 1).await;
    standin.called("session.delete", 1).await;
    assert_eq!(standin.runtime.lives.len(), 0);

    let gone = CancellationToken::new();
    gone.cancel();
    let runtime = Arc::clone(&standin.runtime);
    let refused = crate::live::send(runtime, body(vec![Message::user("Go")]), gone).await;
    assert!(refused.is_err());
}

#[tokio::test]
async fn a_request_without_tools_leaves_no_conversation() {
    let standin = Standin::new().await;
    standin.then(answers("A title"));
    let mut request = asks(vec![Message::user("Name this")]);
    request.tools.clear();
    read(standin.reply(body_of("m", &request)).await);
    standin.called("session.delete", 1).await;
    assert_eq!(standin.runtime.lives.len(), 0);
}

#[tokio::test]
async fn the_least_recent_conversation_makes_room() {
    let standin = Standin::new().await;
    for number in 0..33 {
        standin.then(answers("Ok."));
        read(
            standin
                .reply(body(vec![Message::user(format!("{number}"))]))
                .await,
        );
    }
    standin.called("session.delete", 1).await;
    assert_eq!(
        standin.asked("session.delete")[0]["sessionId"],
        standin.asked("session.create")[0]["sessionId"]
    );
}

#[tokio::test]
async fn an_error_before_any_text_can_be_retried_and_one_after_cannot() {
    let standin = Standin::new().await;
    let failed = event(
        "session.error",
        json!({ "errorType": "query", "message": "bad gateway", "statusCode": 502 }),
    );
    standin.then(vec![failed.clone()]);
    let deltas = standin.reply(body(vec![Message::user("Go")])).await;
    let Err(error) = &deltas[0] else {
        panic!("{deltas:?}")
    };
    assert!(error.is_retryable());

    standin.then(vec![delta("Star"), failed]);
    let deltas = standin.reply(body(vec![Message::user("Go")])).await;
    let Err(error) = &deltas[1] else {
        panic!("{deltas:?}")
    };
    assert!(!error.is_retryable());
    assert!(error.message().starts_with("the reply broke off: "));
}

#[tokio::test]
async fn the_setup_is_servos_own_and_nothing_of_the_runtimes() {
    let standin = Standin::new().await;
    standin.then(answers("Ok."));
    let mut request = asks(vec![Message::user("Go")]);
    request.reasoning_effort = Some(ReasoningEffort::parse("high").expect("a level"));
    read(standin.reply(body_of("claude-opus-5.6", &request)).await);
    standin.then(answers("Ok."));
    read(standin.reply(body_of("fusion", &request)).await);
    let made = standin.asked("session.create");
    let setup = &made[0];
    assert_eq!(
        setup["systemMessage"],
        json!({ "mode": "replace", "content": request.with_harness_tags().system_prompt })
    );
    assert_eq!(setup["tools"]["availableTools"], json!(["custom:bash"]));
    assert_eq!(setup["enableConfigDiscovery"], false);
    assert_eq!(setup["inference"]["reasoningEffort"], "high");
    assert_eq!(setup["github"]["capi"].get("fusionTier"), None);
    assert_eq!(made[1]["model"], "fusion");
    assert_eq!(made[1]["github"]["capi"]["fusionTier"], "high");
    assert_eq!(made[1]["inference"], json!({}));
}

#[tokio::test]
async fn a_request_without_tools_names_a_filter_that_no_tool_matches() {
    let standin = Standin::new().await;
    standin.then(answers("Ok."));
    let mut request = asks(vec![Message::user("Go")]);
    request.tools = Vec::new();
    read(standin.reply(body_of("claude-opus-5.6", &request)).await);
    let made = standin.asked("session.create");
    let available = &made[0]["tools"]["availableTools"];
    assert_eq!(available, &json!([crate::live::NO_TOOL]));
}

#[tokio::test]
async fn a_runtime_of_another_protocol_is_refused_with_what_to_update() {
    for (version, told) in [(3, "copilot update"), (5, "update Servo")] {
        let hello = json!({ "ok": true, "protocolVersion": version, "version": "9.9.9" });
        let Err(Error::Invalid(problem)) = Standin::with(hello).await.map(drop) else {
            panic!("protocol {version} was taken");
        };
        assert!(problem.contains(told), "{problem}");
    }
}

#[tokio::test]
async fn being_signed_out_says_how_to_sign_in() {
    let standin = Standin::new().await;
    let Err(Error::Secret { problem, hint }) = standin.runtime.check_signed_in().await else {
        panic!("signed in");
    };
    assert_eq!(problem, "GitHub Copilot is not signed in (no token)");
    assert!(hint.contains("copilot login"));
    let models = standin.runtime.models().await.expect("a list");
    let ids: Vec<&str> = models.iter().map(|model| model.id.as_str()).collect();
    assert_eq!(ids, ["m", "fusion"]);
    assert_eq!(models[0].name.as_deref(), Some("Model M"));
}

/// Answers each model request with a call of `bash` until a result is in it, then with
/// what the last message said.
async fn model_server(seen: Arc<Mutex<Vec<Value>>>) -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("binds");
    let port = listener.local_addr().expect("an address").port();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let seen = Arc::clone(&seen);
            tokio::spawn(async move {
                let mut bytes = Vec::new();
                let body = loop {
                    let mut piece = [0; 8192];
                    let Ok(read @ 1..) = stream.read(&mut piece).await else {
                        return;
                    };
                    bytes.extend_from_slice(&piece[..read]);
                    let text = String::from_utf8_lossy(&bytes);
                    if let Some((_, body)) = text.split_once("\r\n\r\n")
                        && let Ok(body) = serde_json::from_str::<Value>(body)
                    {
                        break body;
                    }
                };
                let last = body["messages"]
                    .as_array()
                    .and_then(|messages| messages.last())
                    .cloned()
                    .unwrap_or_default();
                seen.lock().expect("no panic").push(body);
                let (delta, end) = if last["content"].to_string().contains("run it") {
                    let call = json!({ "index": 0, "id": "call_1", "type": "function",
                        "function": { "name": "bash", "arguments": "{\"command\":\"ls\"}" } });
                    (
                        json!({ "role": "assistant", "tool_calls": [call] }),
                        "tool_calls",
                    )
                } else {
                    (
                        json!({ "role": "assistant", "content": format!("after {}", last["role"]) }),
                        "stop",
                    )
                };
                let chunk = |delta: Value, end: Value| {
                    let choice = json!({ "index": 0, "delta": delta, "finish_reason": end });
                    format!(
                        "data: {}\n\n",
                        json!({ "id": "c", "object": "chat.completion.chunk",
                        "created": 1, "model": "m", "choices": [choice],
                        "usage": { "prompt_tokens": 5, "completion_tokens": 7, "total_tokens": 12 } })
                    )
                };
                let text = format!(
                    "{}{}data: [DONE]\n\n",
                    chunk(delta, Value::Null),
                    chunk(json!({}), json!(end))
                );
                let _ = stream
                    .write_all(
                        format!(
                            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: \
                             {}\r\nconnection: close\r\n\r\n{text}",
                            text.len()
                        )
                        .as_bytes(),
                    )
                    .await;
            });
        }
    });
    port
}

/// The same conversation with GitHub's own program and a model server on this machine,
/// so it uses no account. `COPILOT_CLI_PATH` names the program.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs the GitHub Copilot CLI"]
async fn the_real_program_holds_a_conversation() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let port = model_server(Arc::clone(&seen)).await;
    let runtime = Runtime::start(None).await.expect("starts");
    let send = |messages: Vec<Message>| {
        let body = body_of(&format!("mock/{port}"), &asks(messages));
        let runtime = Arc::clone(&runtime);
        async move {
            let stream = crate::live::send(runtime, body, CancellationToken::new());
            read(stream.await.expect("sends").collect().await)
        }
    };
    let first = send(vec![Message::user("run it")]).await;
    assert_eq!(
        (first.1.as_slice(), first.2.as_str()),
        (&["call_1".to_owned()][..], "tool_calls")
    );
    let long = format!("{}END", "x".repeat(60_000));
    let failed = Message::tool(
        CallId::from("call_1"),
        vec![servo_agent_plugin_sdk::protocol::ContentPart::Text { text: long.clone() }],
        true,
    );
    let ran = vec![
        Message::user("run it"),
        said_and_ran("", &[("call_1", "ls")]),
        failed,
        Message::user("quickly"),
    ];
    let second = send(ran.clone()).await;
    assert_eq!(second.0, "after \"user\"");
    let mut third = ran.clone();
    third.extend([
        Message::assistant(second.0),
        Message::user("one"),
        Message::user("two"),
    ]);
    assert_eq!(send(third).await.0, "after \"user\"");
    assert_eq!(runtime.lives.len(), 1);

    // A history that no conversation holds, which ends in a command's result.
    let edited = vec![
        Message::user("a summary"),
        said_and_ran("", &[("call_9", "ls")]),
        result("call_9", "out"),
    ];
    assert_eq!(send(edited).await.0, "after \"tool\"");
    assert_eq!(runtime.lives.len(), 2);

    let seen = seen.lock().expect("no panic");
    let steered = seen[1]["messages"].as_array().expect("messages");
    let roles: Vec<&str> = steered.iter().filter_map(|m| m["role"].as_str()).collect();
    assert_eq!(roles, ["system", "user", "assistant", "tool", "user"]);
    assert_eq!(steered[0]["content"], "You are Servo.");
    assert!(
        steered[3]["content"].to_string().contains("xEND"),
        "{}",
        steered[3]
    );
    let tools: Vec<&Value> = seen[1]["tools"].as_array().expect("tools").iter().collect();
    assert_eq!(tools.len(), 1);
    let last = seen.last().expect("a request")["messages"].clone();
    assert_eq!(last.as_array().expect("messages").len(), 4);
    assert_eq!(last[2]["tool_calls"][0]["id"], "call_9");
}

/// The one that was used last is kept, also while others wait for a result that never comes.
#[tokio::test]
async fn the_least_recent_conversation_goes_first() {
    let standin = Standin::new().await;
    for turn in 0..32 {
        standin.then(runs("", &[("a", "ls")]));
        read(
            standin
                .reply(body(vec![Message::user(turn.to_string())]))
                .await,
        );
    }
    standin.then(answers("One."));
    read(standin.reply(body(vec![Message::user("Go")])).await);
    assert_eq!(standin.runtime.lives.len(), 32);
    standin.called("session.delete", 1).await;
    let first = &standin.asked("session.create")[0]["sessionId"];
    assert_eq!(standin.asked("session.delete")[0]["sessionId"], *first);

    standin.then(answers("Two."));
    let on = [
        Message::user("Go"),
        Message::assistant("One."),
        Message::user("On"),
    ];
    read(standin.reply(body(on.to_vec())).await);
    assert_eq!(standin.asked("session.create").len(), 33);
}

#[tokio::test(start_paused = true)]
async fn a_program_that_does_not_answer_is_not_asked_again() {
    let standin = Standin::new().await;
    assert!(!standin.runtime.is_over());
    let hangs = body_of(HANGS, &asks(vec![Message::user("Go")]));
    let reply = standin.reply(hangs).await;
    assert!(matches!(reply[..], [Err(Error::Timeout(_))]), "{reply:?}");
    assert!(standin.runtime.is_over());
}

#[tokio::test(start_paused = true)]
async fn nor_is_one_that_stops_in_the_middle_of_a_reply() {
    let standin = Standin::new().await;
    standin.then(vec![delta("One")]);
    let reply = standin.reply(body(vec![Message::user("Go")])).await;
    assert!(reply.last().is_some_and(Result::is_err), "{reply:?}");
    assert!(standin.runtime.is_over());
}
