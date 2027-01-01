//! An editor and a `servo rpc` that these tests speak for, with the translator between them.

use std::time::Duration;

use serde_json::{Value, json};
use servo_agent_plugin_sdk::{ErrorCode, RpcError};
use tokio::io::{
    AsyncBufReadExt as _, AsyncWriteExt as _, BufReader, DuplexStream, Lines, ReadHalf, WriteHalf,
};

const PATIENCE: Duration = Duration::from_secs(20);

/// One of the two sides that the translator speaks to.
struct Side {
    to: Option<WriteHalf<DuplexStream>>,
    from: Lines<BufReader<ReadHalf<DuplexStream>>>,
    /// What came and nobody has asked for yet.
    kept: Vec<Value>,
}

impl Side {
    fn new(stream: DuplexStream) -> Self {
        let (from, to) = tokio::io::split(stream);
        Self {
            to: Some(to),
            from: BufReader::new(from).lines(),
            kept: Vec::new(),
        }
    }

    async fn say(&mut self, message: Value) {
        let to = self.to.as_mut().expect("it is open");
        let line = format!("{message}\n");
        to.write_all(line.as_bytes()).await.expect("it is read");
    }

    async fn next(&mut self, what: &str, wanted: impl Fn(&Value) -> bool) -> Value {
        if let Some(at) = self.kept.iter().position(&wanted) {
            return self.kept.remove(at);
        }
        loop {
            let line = tokio::time::timeout(PATIENCE, self.from.next_line()).await;
            let line = line.unwrap_or_else(|_| panic!("never said: {what}; {:#?}", self.kept));
            let line = line.expect("it can be read");
            let line = line.unwrap_or_else(|| panic!("over before {what}; {:#?}", self.kept));
            let said: Value = serde_json::from_str(&line).expect("JSON");
            match wanted(&said) {
                true => return said,
                false => self.kept.push(said),
            }
        }
    }

    /// The next call or message with this method.
    async fn heard(&mut self, method: &str) -> Value {
        self.next(method, |said| said["method"] == method).await
    }

    async fn answer_to(&mut self, id: u64) -> Value {
        let is_it = |said: &Value| said["id"] == id && said.get("method").is_none();
        self.next(&format!("the answer to {id}"), is_it).await
    }

    async fn reply(&mut self, call: &Value, result: Value) {
        self.say(json!({"jsonrpc": "2.0", "id": call["id"], "result": result}))
            .await;
    }

    /// Refuse `call`, the way Servo says why.
    async fn refuse(&mut self, call: &Value, code: ErrorCode) {
        let error = RpcError::of(code, "it broke", "look again");
        self.say(json!({"jsonrpc": "2.0", "id": call["id"], "error": error}))
            .await;
    }

    fn is_told(&self, words: &str) -> bool {
        self.kept
            .iter()
            .any(|said| said.to_string().contains(words))
    }
}

struct Talk {
    editor: Side,
    servo: Side,
    ended: tokio::task::JoinHandle<Result<(), crate::Unreadable>>,
    asked: u64,
}

const FORMS: &str = r#"{"elicitation": {"form": {}}}"#;

impl Talk {
    async fn new(can: &str) -> Self {
        let mut talk = Self::silent().await;
        let can: Value = serde_json::from_str(can).expect("JSON");
        let hello = json!({"protocolVersion": 1, "clientCapabilities": can});
        let hello = talk.call("initialize", hello).await;
        assert_eq!(hello["result"]["agentInfo"]["version"], "1.2.3");
        talk
    }

    /// One whose editor has not said anything.
    async fn silent() -> Self {
        let (editor, its_editor) = tokio::io::duplex(1 << 20);
        let (servo, its_servo) = tokio::io::duplex(1 << 20);
        let ended = tokio::spawn(async move {
            let (editor, servo) = (tokio::io::split(its_editor), tokio::io::split(its_servo));
            crate::serve("1.2.3", editor, servo).await
        });
        let mut talk = Self {
            editor: Side::new(editor),
            servo: Side::new(servo),
            ended,
            asked: 0,
        };
        let hello = talk.servo.heard("hello").await;
        assert_eq!(hello["params"]["client"]["name"], "servo acp");
        talk.servo.reply(&hello, json!({})).await;
        talk
    }

    async fn begin(&mut self, method: &str, params: Value) -> u64 {
        self.asked += 1;
        let call = json!({"jsonrpc": "2.0", "id": self.asked, "method": method, "params": params});
        self.editor.say(call).await;
        self.asked
    }

    async fn call(&mut self, method: &str, params: Value) -> Value {
        let id = self.begin(method, params).await;
        self.editor.answer_to(id).await
    }

    /// Tell something as the session.
    async fn tell(&mut self, method: &str, params: Value) {
        let method = format!("session.{method}");
        let params = json!({"handle": "h1", "params": params});
        let told = json!({"jsonrpc": "2.0", "method": method, "params": params});
        self.servo.say(told).await;
    }

    async fn block(&mut self, id: &str, turn: Option<&str>, state: &str, kind: Value) {
        self.tell("view.block", block(id, turn, state, kind)).await;
    }

    async fn state(&mut self, state: Value) {
        self.tell("state", state).await;
    }

    /// Open the session with what `servo` has to say of it, and have the editor hear of it.
    async fn open(&mut self) {
        let id = self
            .begin("session/new", json!({"cwd": "/work", "mcpServers": []}))
            .await;
        self.opened("h1").await;
        let answer = self.editor.answer_to(id).await;
        assert_eq!(answer["result"]["sessionId"], "s1", "{answer}");
        assert_eq!(
            answer["result"]["configOptions"][0]["currentValue"],
            "a/one"
        );
    }

    async fn opened(&mut self, handle: &str) {
        let open = self.servo.heard("sessions.open").await;
        let opened = json!({"handle": handle, "id": "s1"});
        self.servo.reply(&open, json!({"opened": opened})).await;
        let state = json!({
            "session": {"id": "s1", "cwd": "/work", "title": "A title"},
            "model": {"name": "a/one", "reasoning": {"supported": ["low"]}},
            "commands": [
                command("compact", false), command("sessions", true), command("say", false),
            ],
            "surfaces": 1,
        });
        self.state(state).await;
        self.view(json!([]), json!([])).await;
        let models = self.servo.heard("session.session.models").await;
        self.servo.refuse(&models, ErrorCode::Connect).await;
        let given = self.servo.heard("session.servers.give").await;
        let given_now = json!({"waits": false, "servers": []});
        self.servo.reply(&given, given_now).await;
    }

    async fn view(&mut self, blocks: Value, queue: Value) {
        let view = self.servo.heard("session.view.open").await;
        let moment = json!({"blocks": blocks, "older": false, "queue": queue, "position": 1});
        self.servo.reply(&view, moment).await;
    }

    /// Send `text`, which turn `turn` reads.
    async fn send(&mut self, text: &str, turn: &str) -> u64 {
        let id = self.prompt(text).await;
        let sent = self.servo.heard("session.send").await;
        assert_eq!(sent["params"]["params"]["text"], text);
        self.servo.reply(&sent, json!({"turn_id": turn})).await;
        id
    }

    async fn prompt(&mut self, text: &str) -> u64 {
        let prompt = json!([{"type": "text", "text": text}]);
        self.begin(
            "session/prompt",
            json!({"sessionId": "s1", "prompt": prompt}),
        )
        .await
    }

    async fn end(&mut self, turn: &str, reason: &str) {
        let end = json!({"kind": "turn_end", "reason": reason, "messages": ["m1"]});
        self.block("90.0", Some(turn), "done", end).await;
    }

    /// The answer to prompt `id`, once Servo has said how full the context is.
    async fn stopped(&mut self, id: u64) -> Value {
        let context = self.servo.heard("session.context.use").await;
        self.servo
            .reply(&context, json!({"used": 5, "window": 10}))
            .await;
        self.editor.answer_to(id).await
    }

    /// The next thing the chat says that has `words`.
    async fn chat(&mut self, words: &str) -> Value {
        let is_it = |said: &Value| {
            said["method"] == "session/update" && said["params"].to_string().contains(words)
        };
        let said = self.editor.next(words, is_it).await;
        said["params"]["update"].clone()
    }

    /// Have the editor answer `call`, the way the owner chose.
    async fn choose(&mut self, call: &Value, option: &str) {
        let outcome = json!({"outcome": "selected", "optionId": option});
        self.editor.reply(call, json!({"outcome": outcome})).await;
    }
}

fn block(id: &str, turn: Option<&str>, state: &str, kind: Value) -> Value {
    let mut block = kind;
    block["id"] = json!(id);
    block["order"] = json!(1);
    block["state"] = json!(state);
    if let Some(turn) = turn {
        block["turn"] = json!(turn);
    }
    if block.get("text").is_none() {
        block["text"] = json!("Some words");
    }
    block
}

fn command(name: &str, opens: bool) -> Value {
    json!({
        "name": name, "summary": "Does it", "cancellable": true, "echoed": false, "opens": opens,
    })
}

fn reply(markdown: &str) -> Value {
    json!({"kind": "reply", "markdown": markdown})
}

fn stop_reason(answer: &Value) -> &str {
    let reason = answer["result"]["stopReason"].as_str();
    reason.unwrap_or_else(|| panic!("no reason: {answer}"))
}

// ---- The start and the end ----

#[tokio::test]
async fn an_editor_says_what_it_can_do_first() {
    let mut talk = Talk::silent().await;
    let early = talk.call("session/list", json!({})).await;
    assert_eq!(early["error"]["message"], "initialize has to come first");
    let can = json!({"auth": {"terminal": true}});
    let hello = json!({"protocolVersion": 1, "clientCapabilities": can});
    let hello = talk.call("initialize", hello).await;
    assert_eq!(
        hello["result"]["authMethods"][0]["args"],
        json!(["--setup"])
    );
    let signed_in = talk
        .call("authenticate", json!({"methodId": "setup"}))
        .await;
    assert_eq!(signed_in["result"], json!({}));
    let unknown = talk.call("session/fork", json!({})).await;
    assert_eq!(unknown["error"]["code"], -32601);
    talk.editor.say(json!({"id": 77, "method": 5})).await;
    assert!(talk.editor.answer_to(77).await.get("error").is_some());
}

#[tokio::test]
async fn it_ends_when_the_editor_does() {
    let mut talk = Talk::new("{}").await;
    talk.editor
        .to
        .take()
        .expect("it is open")
        .shutdown()
        .await
        .expect("it closes");
    assert!(talk.ended.await.expect("no panic").is_ok());

    let mut talk = Talk::new("{}").await;
    let to = talk.editor.to.as_mut().expect("it is open");
    to.write_all(b"what?\n").await.expect("it is read");
    let error = talk
        .editor
        .next("the error", |said| said.get("error").is_some())
        .await;
    assert_eq!(error["error"]["code"], -32700);
    let ended = talk
        .ended
        .await
        .expect("no panic")
        .expect_err("it cannot go on");
    assert!(ended.to_string().contains("not JSON"), "{ended}");
}

#[tokio::test]
async fn it_ends_when_servo_does() {
    let mut talk = Talk::new("{}").await;
    talk.servo
        .to
        .take()
        .expect("it is open")
        .shutdown()
        .await
        .expect("it closes");
    assert!(talk.ended.await.expect("no panic").is_ok());
}

// ---- Opening a session ----

#[tokio::test]
async fn a_new_session_is_introduced_after_its_answer() {
    let mut talk = Talk::new("{}").await;
    talk.open().await;
    let commands = talk.chat("available_commands_update").await;
    let names: Vec<&str> = commands["availableCommands"]
        .as_array()
        .expect("a list")
        .iter()
        .map(|it| it["name"].as_str().expect("a name"))
        .collect();
    assert_eq!(names, ["compact", "say"]);
    talk.chat("A title").await;
    let error = talk.call("session/new", json!({"cwd": "work"})).await;
    assert!(
        error["error"]["message"]
            .as_str()
            .is_some_and(|it| it.contains("whole path"))
    );
}

#[tokio::test]
async fn what_the_session_needs_is_said_in_words() {
    let mut talk = Talk::new("{}").await;
    let busy = json!({"turn": true, "queued": 0, "jobs": 0});
    for (need, code, words) in [
        (json!({"kind": "provider"}), -32000, "no provider yet"),
        (
            json!({"kind": "locked", "pid": 7}),
            -32603,
            "Process 7 has this session",
        ),
        (
            json!({"kind": "locked"}),
            -32603,
            "Another process has this session",
        ),
        (
            json!({"kind": "stop_old", "version": "0.1.0", "running": busy}),
            -32603,
            "at work in Servo 0.1.0",
        ),
        (
            json!({
                "kind": "trust", "root": "/work", "files": [], "keys": [],
                "opens_without": false, "digest": "d",
            }),
            -32603,
            "servo trust grant",
        ),
    ] {
        let id = talk
            .begin("session/load", json!({"sessionId": "s1", "cwd": "/work"}))
            .await;
        let open = talk.servo.heard("sessions.open").await;
        talk.servo.reply(&open, json!({"needs": need})).await;
        let error = &talk.editor.answer_to(id).await["error"];
        assert_eq!(error["code"], code, "{error}");
        assert!(error["message"].to_string().contains(words), "{error}");
    }
    let id = talk
        .begin("session/load", json!({"sessionId": "s1", "cwd": "/work"}))
        .await;
    let open = talk.servo.heard("sessions.open").await;
    talk.servo.refuse(&open, ErrorCode::NotFound).await;
    let error = &talk.editor.answer_to(id).await["error"];
    assert_eq!(error["code"], -32002);
    assert_eq!(error["message"], "it broke. Look again");
}

#[tokio::test]
async fn only_the_owner_trusts_a_project() {
    let mut talk = Talk::new(FORMS).await;
    let id = talk.begin("session/new", json!({"cwd": "/work"})).await;
    let open = talk.servo.heard("sessions.open").await;
    let need = json!({
        "kind": "trust", "root": "/work", "files": ["a"], "keys": [], "opens_without": true,
        "digest": "d",
    });
    talk.servo.reply(&open, json!({"needs": need})).await;
    let form = talk.editor.heard("elicitation/create").await;
    assert_eq!(form["params"]["requestId"], id);
    let yes = json!({"action": "accept", "content": {"trust": "yes"}});
    talk.editor.reply(&form, yes).await;
    let open = talk.servo.heard("sessions.open").await;
    let trust = &open["params"]["answers"]["trust"];
    assert_eq!(trust["digest"], "d", "{open}");
    assert_eq!(trust["accept"], true, "{open}");
    // One that is of an older Servo and does nothing gives way without a question.
    let idle = json!({"turn": false, "queued": 0, "jobs": 0});
    let old = json!({"kind": "stop_old", "version": "0.1.0", "running": idle});
    talk.servo.reply(&open, json!({"needs": old})).await;
    let open = talk.servo.heard("sessions.open").await;
    assert_eq!(open["params"]["answers"]["stop_old"], true, "{open}");
}

#[tokio::test]
async fn a_loaded_session_comes_with_what_was_said() {
    let mut talk = Talk::new("{}").await;
    let id = talk
        .begin("session/load", json!({"sessionId": "s1", "cwd": "/other"}))
        .await;
    let open = talk.servo.heard("sessions.open").await;
    let warning = json!({"message": "odd", "hint": "look"});
    let opened = json!({"handle": "h1", "id": "s1", "notes": ["A note"], "warnings": [warning]});
    talk.servo.reply(&open, json!({"opened": opened})).await;
    let view = talk.servo.heard("session.view.open").await;
    let user = json!({"kind": "user", "msg_id": null, "message": "First"});
    let newest = json!([block("20.0", Some("t2"), "done", reply("Second"))]);
    let moment = json!({"blocks": newest, "older": true, "queue": [], "position": 30});
    talk.servo.reply(&view, moment).await;
    let page = talk.servo.heard("session.view.history").await;
    assert!(page["params"].to_string().contains("20.0"), "{page}");
    let older = json!({"blocks": [block("10.0", Some("t1"), "done", user)], "older": false});
    talk.servo.reply(&page, older).await;
    let model = json!({"name": "a/one", "reasoning": {"supported": []}});
    let session = json!({"id": "s1", "cwd": "/work"});
    talk.state(json!({"model": model, "session": session}))
        .await;
    let answer = talk.editor.answer_to(id).await;
    assert_eq!(answer["result"].get("sessionId"), None);
    let said: Vec<&str> = talk
        .editor
        .kept
        .iter()
        .filter_map(|said| said["params"]["update"]["content"]["text"].as_str())
        .collect();
    let wanted = [
        "First",
        "Second",
        "\n\nThis session works in `/work`.",
        "\n\nA note",
        "\n\nodd. Look",
    ];
    assert_eq!(said, wanted);
}

#[tokio::test]
async fn the_sessions_of_a_folder_are_listed() {
    let mut talk = Talk::new("{}").await;
    let id = talk.begin("session/list", json!({"cwd": "/work"})).await;
    let list = talk.servo.heard("sessions.list").await;
    let row = |id: &str, cwd: &str| {
        json!({
            "id": id, "cwd": cwd, "title": "T", "model": "a/one",
            "provider": "a", "api": "messages", "depth": 0, "status": "idle", "servo_version": "1.0.0",
            "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z",
        })
    };
    let page = json!({"sessions": [row("s1", "/work"), row("s2", "/work/sub")], "more": true});
    talk.servo.reply(&list, page).await;
    let list = talk.servo.heard("sessions.list").await;
    assert_eq!(list["params"]["after"], "s2");
    talk.servo
        .reply(&list, json!({"sessions": [], "more": false}))
        .await;
    let answer = talk.editor.answer_to(id).await;
    let sessions = answer["result"]["sessions"].as_array().expect("a list");
    assert_eq!(sessions.len(), 1, "{answer}");
    assert_eq!(sessions[0]["sessionId"], "s1");
}

#[tokio::test]
async fn closing_a_session_ends_it() {
    let mut talk = Talk::new("{}").await;
    talk.open().await;
    let prompt = talk.send("Hello", "t1").await;
    let id = talk
        .begin("session/close", json!({"sessionId": "s1"}))
        .await;
    assert_eq!(
        stop_reason(&talk.editor.answer_to(prompt).await),
        "cancelled"
    );
    let close = talk.servo.heard("sessions.close").await;
    assert_eq!(close["params"]["end"], true);
    talk.servo.reply(&close, json!({})).await;
    assert_eq!(talk.editor.answer_to(id).await["result"], json!({}));
    let error = talk.call("session/close", json!({"sessionId": "s1"})).await;
    assert_eq!(error["error"]["code"], -32002);
}

#[tokio::test]
async fn a_session_that_is_loaded_again_starts_over() {
    let mut talk = Talk::new("{}").await;
    talk.open().await;
    talk.begin("session/resume", json!({"sessionId": "s1", "cwd": "/work"}))
        .await;
    let close = talk.servo.heard("sessions.close").await;
    // It is left as it is, and not ended.
    assert_ne!(close["params"]["end"], true);
    talk.servo.reply(&close, json!({})).await;
    talk.opened("h1").await;
}

// ---- Messages ----

#[tokio::test]
async fn a_message_is_answered_when_its_turn_ends() {
    let mut talk = Talk::new("{}").await;
    talk.open().await;
    let id = talk.send("Hello", "t1").await;
    let own = json!({"kind": "user", "msg_id": "m1", "message": "Hello"});
    talk.block("1.0", None, "done", own.clone()).await;
    talk.block("1.0", Some("t1"), "done", own).await;
    talk.block("2.0", Some("t1"), "live", reply("Hi")).await;
    talk.tell(
        "view.text",
        json!({"id": "2.0", "part": "markdown", "add": " there"}),
    )
    .await;
    talk.block("2.0", Some("t1"), "done", reply("Hi there"))
        .await;
    talk.end("t1", "completed").await;
    assert_eq!(stop_reason(&talk.stopped(id).await), "end_turn");
    // The editor shows what it sent by itself.
    assert!(!talk.editor.is_told("user_message_chunk"));
    talk.chat("Hi").await;
    talk.chat(" there").await;
    let usage = talk.chat("usage_update").await;
    assert_eq!((&usage["used"], &usage["size"]), (&json!(5), &json!(10)));
}

#[tokio::test]
async fn how_a_turn_ended_is_how_the_prompt_is_answered() {
    let mut talk = Talk::new("{}").await;
    talk.open().await;
    let mut cut = reply("Half");
    cut["cut"] = json!("length");
    let mut filtered = reply("Half");
    filtered["cut"] = json!("content_filter");
    for (turn, said, reason, wanted) in [
        ("t1", cut, "completed", "max_tokens"),
        ("t2", filtered, "completed", "end_turn"),
        ("t3", reply("Half"), "interrupted", "cancelled"),
        ("t4", reply("Half"), "stopped", "end_turn"),
    ] {
        let id = talk.send("Go", turn).await;
        talk.block(&format!("{}.0", &turn[1..]), Some(turn), "done", said)
            .await;
        talk.end(turn, reason).await;
        assert_eq!(stop_reason(&talk.stopped(id).await), wanted, "{turn}");
    }
    talk.chat("did not finish this reply (`content_filter`)")
        .await;
}

#[tokio::test]
async fn a_failure_is_the_answer_and_not_said_twice() {
    let mut talk = Talk::new("{}").await;
    talk.open().await;
    let failure = json!({"kind": "failure", "hint": "try later", "text": "The provider is down"});
    let id = talk.send("Go", "t1").await;
    talk.block("1.0", Some("t1"), "done", failure.clone()).await;
    talk.end("t1", "error").await;
    let answer = talk.stopped(id).await;
    assert_eq!(
        answer["error"]["message"],
        "The provider is down. Try later"
    );
    assert!(!talk.editor.is_told("The provider is down"));

    // One that the turn got over is a line of the chat.
    let id = talk.send("Go", "t2").await;
    talk.block("2.0", Some("t2"), "done", failure).await;
    talk.end("t2", "completed").await;
    assert_eq!(stop_reason(&talk.stopped(id).await), "end_turn");
    talk.chat("The provider is down").await;

    let id = talk.send("Go", "t3").await;
    talk.block(
        "3.0",
        Some("t3"),
        "done",
        json!({
            "kind": "turn_end", "reason": "stopped", "text": "A hook refused it",
        }),
    )
    .await;
    let answer = talk.stopped(id).await;
    assert_eq!(answer["error"]["message"], "A hook refused it");
}

#[tokio::test]
async fn a_turn_can_end_before_it_is_known_whose_it_is() {
    let mut talk = Talk::new("{}").await;
    talk.open().await;
    let id = talk.prompt("Quick").await;
    let sent = talk.servo.heard("session.send").await;
    let user = json!({"kind": "user", "msg_id": "m1", "message": "Quick"});
    talk.block(
        "1.0",
        Some("t0"),
        "done",
        json!({"kind": "note", "about": "model"}),
    )
    .await;
    talk.end("t1", "completed").await;
    talk.block("91.0", Some("t1"), "done", user).await;
    talk.servo.reply(&sent, json!({"turn_id": "t1"})).await;
    assert_eq!(stop_reason(&talk.stopped(id).await), "end_turn");
    assert!(!talk.editor.is_told("user_message_chunk"));
}

#[tokio::test]
async fn what_another_surface_says_is_shown() {
    let mut talk = Talk::new("{}").await;
    talk.open().await;
    let user = json!({"kind": "user", "msg_id": "m1", "message": "From the terminal"});
    talk.block("1.0", Some("t1"), "done", user).await;
    let said = talk.chat("From the terminal").await;
    assert_eq!(said["sessionUpdate"], "user_message_chunk");
}

#[tokio::test]
async fn an_image_is_with_the_session_before_the_message() {
    let mut talk = Talk::new("{}").await;
    talk.open().await;
    let prompt = json!([
        {"type": "text", "text": "Look"},
        {"type": "image", "data": "AAAA", "mimeType": "image/png"},
        {"type": "audio", "data": "AAAA", "mimeType": "audio/wav"},
    ]);
    let send = json!({"sessionId": "s1", "prompt": prompt});
    talk.begin("session/prompt", send.clone()).await;
    let staged = talk.servo.heard("session.attachment").await;
    assert_eq!(staged["params"]["params"]["name"], "image-1.png");
    let file =
        json!({"attachment_id": "f1", "name": "image-1.png", "media_type": "image/png", "size": 3});
    talk.servo.reply(&staged, file).await;
    let sent = talk.servo.heard("session.send").await;
    assert_eq!(sent["params"]["params"]["attachments"], json!(["f1"]));
    talk.chat("Not sent: Servo cannot read a part of it").await;
    // One that the session does not take is the answer.
    let id = talk.begin("session/prompt", send).await;
    let staged = talk.servo.heard("session.attachment").await;
    talk.servo.refuse(&staged, ErrorCode::Connect).await;
    let answer = talk.editor.answer_to(id).await;
    assert_eq!(answer["error"]["message"], "it broke. Look again");
}

#[tokio::test]
async fn a_lost_session_is_opened_again_by_the_next_message() {
    let mut talk = Talk::new("{}").await;
    talk.open().await;
    let id = talk.send("Hello", "t1").await;
    let ended = |problem: Value| {
        let params = json!({"handle": "h1", "how": "crashed", "problem": problem});
        json!({"jsonrpc": "2.0", "method": "sessions.ended", "params": params})
    };
    talk.servo.say(ended(json!(null))).await;
    let answer = talk.editor.answer_to(id).await;
    assert!(
        answer["error"]["message"]
            .to_string()
            .contains("opens it again"),
        "{answer}"
    );
    let set = json!({"sessionId": "s1", "configId": "model", "value": "a/one"});
    let error = talk.call("session/set_config_option", set).await;
    assert!(
        error["error"]["message"].to_string().contains("has ended"),
        "{error}"
    );

    let id = talk.prompt("Again").await;
    talk.opened("h1").await;
    let sent = talk.servo.heard("session.send").await;
    talk.servo.reply(&sent, json!({"turn_id": "t2"})).await;
    talk.end("t2", "completed").await;
    assert_eq!(stop_reason(&talk.stopped(id).await), "end_turn");
}

#[tokio::test]
async fn a_session_that_moves_is_followed() {
    let mut talk = Talk::new("{}").await;
    talk.open().await;
    let moved = json!({"handle": "h1", "id": "s2"});
    talk.servo
        .say(json!({"jsonrpc": "2.0", "method": "sessions.moved", "params": moved}))
        .await;
    talk.view(
        json!([block("1.0", None, "done", reply("Known"))]),
        json!([]),
    )
    .await;
    talk.block("2.0", Some("t1"), "done", reply("New")).await;
    talk.chat("New").await;
    assert!(!talk.editor.is_told("Known"));
}

// ---- Stopping ----

fn queued(turn: &str) -> Value {
    json!([{"id": "q1", "turn_id": turn, "text": "Later"}])
}

#[tokio::test]
async fn stopping_takes_back_what_waits() {
    let mut talk = Talk::new("{}").await;
    talk.open().await;
    let first = talk.send("Now", "t1").await;
    let second = talk.send("Later", "t2").await;
    talk.tell("view.queue", json!({"queue": queued("t2")}))
        .await;
    talk.block("1.0", Some("t1"), "live", reply("On it")).await;
    talk.chat("On it").await;
    let cancel =
        json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": "s1"}});
    talk.editor.say(cancel).await;
    let dropped = talk.servo.heard("session.queue.drop").await;
    talk.servo.reply(&dropped, json!({})).await;
    talk.servo.heard("session.interrupt").await;
    talk.tell("view.queue", json!({"queue": [], "withdrawn": ["q1"]}))
        .await;
    assert_eq!(
        stop_reason(&talk.editor.answer_to(second).await),
        "cancelled"
    );
    talk.end("t1", "interrupted").await;
    assert_eq!(stop_reason(&talk.stopped(first).await), "cancelled");
}

#[tokio::test]
async fn one_message_can_be_taken_back_by_itself() {
    let mut talk = Talk::new("{}").await;
    talk.open().await;
    talk.send("Now", "t1").await;
    let second = talk.send("Later", "t2").await;
    talk.tell("view.queue", json!({"queue": queued("t2")}))
        .await;
    talk.block("1.0", Some("t1"), "live", reply("On it")).await;
    talk.chat("On it").await;
    let params = json!({"requestId": second});
    talk.editor
        .say(json!({"jsonrpc": "2.0", "method": "$/cancel_request", "params": params}))
        .await;
    let dropped = talk.servo.heard("session.queue.drop").await;
    // The turn before it goes on.
    assert!(!talk.servo.is_told("session.interrupt"));
    // Its turn has begun meanwhile, so that is stopped.
    talk.servo.refuse(&dropped, ErrorCode::NotFound).await;
    talk.servo.heard("session.interrupt").await;
}

#[tokio::test]
async fn a_message_that_is_not_sent_yet_can_be_stopped() {
    let mut talk = Talk::new("{}").await;
    talk.open().await;
    let id = talk.prompt("Never mind").await;
    let sent = talk.servo.heard("session.send").await;
    let cancel =
        json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": "s1"}});
    talk.editor.say(cancel).await;
    talk.servo.heard("session.interrupt").await;
    talk.servo.reply(&sent, json!({"turn_id": "t1"})).await;
    talk.servo.heard("session.interrupt").await;
    talk.end("t1", "completed").await;
    assert_eq!(stop_reason(&talk.stopped(id).await), "cancelled");
}

/// Also when it is a command, and its session has to be opened again for it.
#[tokio::test]
async fn a_command_that_did_not_begin_can_be_stopped() {
    let mut talk = Talk::new("{}").await;
    talk.open().await;
    let sent = talk.send("Hello", "t1").await;
    let ended = json!({"handle": "h1", "how": "crashed"});
    talk.servo
        .say(json!({"jsonrpc": "2.0", "method": "sessions.ended", "params": ended}))
        .await;
    talk.editor.answer_to(sent).await;
    let id = talk.prompt("/compact").await;
    let cancel =
        json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": "s1"}});
    talk.editor.say(cancel).await;
    talk.opened("h1").await;
    assert_eq!(stop_reason(&talk.editor.answer_to(id).await), "cancelled");
    assert!(!talk.servo.is_told("session.slash.run"));
}

// ---- Commands ----

#[tokio::test]
async fn a_command_says_what_it_did() {
    let mut talk = Talk::new("{}").await;
    talk.open().await;
    let id = talk.prompt("/compact the tests").await;
    let run = talk.servo.heard("session.slash.run").await;
    assert_eq!(
        run["params"]["params"],
        json!({"name": "compact", "args": "the tests"})
    );
    talk.servo
        .reply(&run, json!({"outcome": "done", "done": true}))
        .await;
    talk.chat("Done.").await;
    assert_eq!(stop_reason(&talk.editor.answer_to(id).await), "end_turn");

    let id = talk.prompt("/compact").await;
    let run = talk.servo.heard("session.slash.run").await;
    talk.tell("ui.print", json!({"text": "**Compacted**"}))
        .await;
    talk.tell("ui.print", json!({"text": "a *note*", "notice": "info"}))
        .await;
    talk.servo
        .reply(&run, json!({"outcome": "done", "done": true}))
        .await;
    talk.chat("**Compacted**").await;
    talk.chat("a \\\\*note\\\\*").await;
    talk.editor.answer_to(id).await;
    assert!(!talk.editor.is_told("Done."));

    let id = talk.prompt("/compact").await;
    let run = talk.servo.heard("session.slash.run").await;
    talk.servo.refuse(&run, ErrorCode::Connect).await;
    talk.chat("it broke. Look again").await;
    assert_eq!(stop_reason(&talk.editor.answer_to(id).await), "end_turn");
}

#[tokio::test]
async fn a_command_that_takes_a_screen_names_the_terminal() {
    let mut talk = Talk::new("{}").await;
    talk.open().await;
    let id = talk.prompt("/sessions").await;
    talk.chat("`/sessions` doesn't work in an editor").await;
    assert_eq!(stop_reason(&talk.editor.answer_to(id).await), "end_turn");
}

#[tokio::test]
async fn a_command_can_send_a_message() {
    let mut talk = Talk::new("{}").await;
    talk.open().await;
    let id = talk.prompt("/say hello").await;
    let run = talk.servo.heard("session.slash.run").await;
    talk.tell(
        "ui.submit",
        json!({"session_id": "s1", "text": "Say hello to them"}),
    )
    .await;
    let sent = talk.servo.heard("session.send").await;
    assert_eq!(sent["params"]["params"]["text"], "Say hello to them");
    assert_eq!(sent["params"]["params"]["typed"], "/say hello");
    talk.servo.reply(&run, json!({"outcome": "done"})).await;
    talk.servo.reply(&sent, json!({"turn_id": "t1"})).await;
    talk.end("t1", "completed").await;
    assert_eq!(stop_reason(&talk.stopped(id).await), "end_turn");
}

#[tokio::test]
async fn a_command_that_runs_can_be_stopped() {
    let mut talk = Talk::new("{}").await;
    talk.open().await;
    let id = talk.prompt("/compact").await;
    let run = talk.servo.heard("session.slash.run").await;
    let cancel =
        json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": "s1"}});
    talk.editor.say(cancel).await;
    talk.servo.heard("session.slash.cancel").await;
    talk.servo
        .reply(&run, json!({"outcome": "cancelled"}))
        .await;
    assert_eq!(stop_reason(&talk.editor.answer_to(id).await), "cancelled");
}

#[tokio::test]
async fn a_command_can_ask_for_a_line() {
    let mut talk = Talk::new(FORMS).await;
    talk.open().await;
    let ask = |id: u64, method: &str| {
        let params =
            json!({"handle": "h1", "params": {"session_id": "s1", "question": "Which name?"}});
        json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
    };
    // Nobody at this editor ran anything, so it is not theirs to answer.
    talk.servo.say(ask(1, "session.ui.ask")).await;
    assert!(talk.servo.answer_to(1).await.get("error").is_some());
    talk.prompt("/say").await;
    talk.servo.heard("session.slash.run").await;
    talk.servo.say(ask(2, "session.ui.ask")).await;
    let form = talk.editor.heard("elicitation/create").await;
    assert_eq!(form["params"]["message"], "Which name?");
    let answer = json!({"action": "accept", "content": {"answer": "Bo"}});
    talk.editor.reply(&form, answer).await;
    assert_eq!(talk.servo.answer_to(2).await["result"]["answer"], "Bo");
    talk.servo.say(ask(3, "session.ui.ask")).await;
    let form = talk.editor.heard("elicitation/create").await;
    talk.editor.reply(&form, json!({"action": "decline"})).await;
    assert_eq!(
        talk.servo.answer_to(3).await["error"]["message"],
        "nobody answered"
    );
    talk.servo.say(ask(4, "session.ui.pick")).await;
    let refused = talk.servo.answer_to(4).await;
    assert!(
        refused["error"]["message"]
            .to_string()
            .contains("use the terminal")
    );
    // The owner is told too, and once.
    talk.chat("`/say` doesn't work in an editor").await;
}

// ---- Menus ----

#[tokio::test]
async fn a_menu_sets_the_session() {
    let mut talk = Talk::new("{}").await;
    talk.open().await;
    let set = json!({"sessionId": "s1", "configId": "effort", "value": "low"});
    let id = talk.begin("session/set_config_option", set).await;
    let call = talk.servo.heard("session.set").await;
    talk.servo.reply(&call, json!({})).await;
    let answer = talk.editor.answer_to(id).await;
    assert_eq!(
        answer["result"]["configOptions"][1]["currentValue"], "low",
        "{answer}"
    );
    let set = json!({"sessionId": "s1", "configId": "effort", "value": "huge"});
    let error = talk.call("session/set_config_option", set).await;
    assert_eq!(error["error"]["code"], -32602);
    // What another surface chose shows here too.
    let model = json!({"name": "b/two", "reasoning": {"supported": []}});
    talk.state(json!({"model": model, "commands": [command("other", false)]}))
        .await;
    talk.chat("b/two").await;
    talk.chat("other").await;
}

#[tokio::test]
async fn the_servers_of_the_editor_are_named() {
    let mut talk = Talk::new("{}").await;
    let server = json!({"name": "files", "command": "npx", "args": [], "env": []});
    talk.begin(
        "session/new",
        json!({"cwd": "/work", "mcpServers": [server]}),
    )
    .await;
    let open = talk.servo.heard("sessions.open").await;
    assert_eq!(open["params"]["mcp_servers"][0]["name"], "files", "{open}");
    talk.servo
        .reply(&open, json!({"opened": {"handle": "h1", "id": "s1"}}))
        .await;
    let give = talk.servo.heard("session.servers.give").await;
    let one = json!({"name": "files", "command": "mcp-files", "detail": "npx"});
    talk.servo
        .reply(&give, json!({"waits": false, "servers": [one]}))
        .await;
    talk.state(json!({"model": {"name": "a/one", "reasoning": {"supported": []}}}))
        .await;
    talk.chat("`mcp-files`: `npx`").await;
}

#[tokio::test]
async fn servers_that_cannot_be_given_are_no_reason_to_stop() {
    let mut talk = Talk::new("{}").await;
    talk.begin("session/new", json!({"cwd": "/work", "mcpServers": []}))
        .await;
    let open = talk.servo.heard("sessions.open").await;
    talk.servo
        .reply(&open, json!({"opened": {"handle": "h1", "id": "s1"}}))
        .await;
    let view = talk.servo.heard("session.view.open").await;
    talk.servo.refuse(&view, ErrorCode::Connect).await;
    let give = talk.servo.heard("session.servers.give").await;
    talk.servo.refuse(&give, ErrorCode::Connect).await;
    talk.state(json!({"model": {"name": "a/one", "reasoning": {"supported": []}}}))
        .await;
    talk.chat("The conversation cannot be shown. it broke. Look again")
        .await;
    talk.chat("The editor's MCP servers cannot be used. it broke. Look again")
        .await;
}

// ---- Questions ----

fn permission(state: &str) -> (Value, &str) {
    let cause = json!({"type": "mode", "mode": "manual"});
    let item = json!({
        "kind": "command", "words": ["make"], "verdict": "ask", "cause": cause, "suggested": "make",
    });
    let asked = json!({
        "kind": "permission", "permission_id": "p1", "line": "make", "items": [item],
    });
    (asked, if state == "live" { "live" } else { "done" })
}

#[tokio::test]
async fn a_permission_is_the_owners_to_give() {
    let mut talk = Talk::new("{}").await;
    talk.open().await;
    let (asked, live) = permission("live");
    talk.block("3.0", Some("t1"), live, asked.clone()).await;
    let ask = talk.editor.heard("session/request_permission").await;
    assert_eq!(ask["params"]["toolCall"]["title"], "Run this command?");
    // It is not asked again while it is open.
    talk.block("3.0", Some("t1"), live, asked.clone()).await;
    talk.choose(&ask, "session").await;
    let answer = talk.servo.heard("session.answer").await;
    assert!(answer["params"].to_string().contains("p1"), "{answer}");
    assert!(answer["params"].to_string().contains("session"), "{answer}");
    let closed = talk.chat("tool_call_update").await;
    assert_eq!(closed["toolCallId"], "ask-3.0");
    talk.block("3.0", Some("t1"), "done", asked).await;
    talk.block("4.0", Some("t1"), "done", reply("Thanks")).await;
    talk.chat("Thanks").await;
    assert!(!talk.editor.is_told("request_permission"));
    assert!(!talk.editor.is_told("$/cancel_request"));
}

#[tokio::test]
async fn a_question_that_another_surface_answered_is_taken_back() {
    let mut talk = Talk::new("{}").await;
    talk.open().await;
    let (asked, live) = permission("live");
    talk.block("3.0", Some("t1"), live, asked.clone()).await;
    let ask = talk.editor.heard("session/request_permission").await;
    talk.block("3.0", Some("t1"), "done", asked).await;
    let withdrawn = talk.editor.heard("$/cancel_request").await;
    assert_eq!(withdrawn["params"]["requestId"], ask["id"]);
    talk.chat("ask-3.0").await;
}

#[tokio::test]
async fn a_stopped_command_can_run_past_the_sandbox() {
    let mut talk = Talk::new("{}").await;
    talk.open().await;
    let ran = json!({"kind": "command", "command": "make", "ran": "running", "call_id": "c1"});
    talk.block("2.0", Some("t1"), "live", ran).await;
    let denial = json!({"operation": "file-write", "target": "/etc/x"});
    let detail = json!({"exit_code": 1, "denials": [denial]});
    let asked = json!({
        "kind": "sandbox", "approval_id": "a1", "call_id": "c1", "detail": detail,
    });
    talk.block("3.0", Some("t1"), "live", asked).await;
    let ask = talk.editor.heard("session/request_permission").await;
    assert!(
        ask["params"]["toolCall"]["content"]
            .to_string()
            .contains("make"),
        "{ask}"
    );
    talk.choose(&ask, "unsandboxed").await;
    let answer = talk.servo.heard("session.answer").await;
    assert!(
        answer["params"].to_string().contains("allow_unsandboxed"),
        "{answer}"
    );
}

fn question() -> Value {
    json!({"kind": "question", "question_id": "q1", "call_id": "c1", "question": "Which?"})
}

#[tokio::test]
async fn a_question_is_a_form() {
    let mut talk = Talk::new(FORMS).await;
    talk.open().await;
    talk.block("3.0", Some("t1"), "live", question()).await;
    let form = talk.editor.heard("elicitation/create").await;
    assert_eq!(form["params"]["sessionId"], "s1");
    let content = json!({"answer": "That one"});
    talk.editor
        .reply(&form, json!({"action": "accept", "content": content}))
        .await;
    let answer = talk.servo.heard("session.answer").await;
    assert!(
        answer["params"].to_string().contains("That one"),
        "{answer}"
    );
    // One that the editor cannot show after all is nobody's no.
    talk.block("4.0", Some("t1"), "live", question()).await;
    let form = talk.editor.heard("elicitation/create").await;
    talk.editor.refuse(&form, ErrorCode::Connect).await;
    let answer = talk.servo.heard("session.answer").await;
    assert!(
        answer["params"].to_string().contains("unavailable"),
        "{answer}"
    );
}

/// The model works on, so the editor is not interrupted with a form before the turn is over.
#[tokio::test]
async fn a_question_for_later_is_asked_when_the_turn_is_over() {
    let mut talk = Talk::new(FORMS).await;
    talk.open().await;
    let mut asked = question();
    asked["later"] = json!(true);
    talk.block("3.0", Some("t1"), "live", asked).await;
    talk.chat("Servo has a question for you and goes on with its work: Which?")
        .await;
    assert!(!talk.editor.is_told("elicitation/create"));
    for turn in ["t1", "t2"] {
        let end = json!({"kind": "turn_end", "reason": "completed"});
        talk.block("9.0", Some(turn), "done", end).await;
        let form = talk.editor.heard("elicitation/create").await;
        // A form that is only closed is asked again.
        let answer = match turn {
            "t1" => json!({"action": "cancel"}),
            _ => json!({"action": "decline"}),
        };
        talk.editor.reply(&form, answer).await;
        // Servo's next words come by another way, so the answer has to be read before them.
        let read = talk.begin("no/such/call", json!({})).await;
        talk.editor.answer_to(read).await;
    }
    let answer = talk.servo.heard("session.answer").await;
    assert!(
        answer["params"].to_string().contains("declined"),
        "{answer}"
    );
}

#[tokio::test]
async fn a_question_without_forms_waits_for_who_can_answer() {
    let mut talk = Talk::new("{}").await;
    talk.open().await;
    talk.state(json!({"surfaces": 2})).await;
    talk.block("3.0", Some("t1"), "live", question()).await;
    talk.block("4.0", Some("t1"), "done", reply("Meanwhile"))
        .await;
    talk.chat("Meanwhile").await;
    assert!(!talk.servo.is_told("session.answer"));
    // The terminal is gone, so nobody is left who could.
    talk.state(json!({"surfaces": 1})).await;
    let answer = talk.servo.heard("session.answer").await;
    assert!(
        answer["params"].to_string().contains("unavailable"),
        "{answer}"
    );
    talk.block("5.0", Some("t1"), "live", question()).await;
    let answer = talk.servo.heard("session.answer").await;
    assert!(
        answer["params"].to_string().contains("unavailable"),
        "{answer}"
    );
}

/// An editor can show and keep what is typed in a form, so it never gets a secret.
#[tokio::test]
async fn a_question_for_a_secret_is_not_a_form() {
    let mut talk = Talk::new(FORMS).await;
    talk.open().await;
    let mut asked = question();
    asked["secret"] = json!(true);
    asked["one_line"] = json!(true);
    talk.block("3.0", Some("t1"), "live", asked).await;
    let answer = talk.servo.heard("session.answer").await;
    assert!(
        answer["params"].to_string().contains("unavailable"),
        "{answer}"
    );
    assert!(!talk.editor.is_told("elicitation/create"));
}

/// Nobody could tell here if the page was read, so not even an editor with forms asks it.
#[tokio::test]
async fn a_question_with_a_page_waits_for_a_terminal() {
    let mut talk = Talk::new(FORMS).await;
    talk.open().await;
    let mut asked = question();
    asked["choices"] = json!(["Turn it on", "No"]);
    asked["page"] = json!({"path": ["Proposed"], "about": "Nightly", "sections": []});
    talk.block("3.0", Some("t1"), "live", asked.clone()).await;
    talk.chat("servo session resume s1").await;
    talk.state(json!({"surfaces": 1})).await;
    asked["outcome"] = json!("answered");
    talk.block("3.0", Some("t1"), "done", asked).await;
    talk.block("4.0", Some("t1"), "done", reply("Meanwhile"))
        .await;
    talk.chat("Meanwhile").await;
    assert!(!talk.servo.is_told("session.answer"));
    assert!(!talk.editor.is_told("elicitation/create"));
}

fn plan_question() -> Value {
    let tasks = json!({"type": "tasks", "tasks": [
        {"type": "task", "number": "1", "words": "Read the `cache`"},
        {"type": "task", "number": "2", "words": "Write it"},
    ]});
    let text = json!({"type": "markdown", "text": "# Cache the models\n\nWhy it helps."});
    let review = json!({
        "tabs": [
            {"name": "Plan", "parts": [tasks, {"type": "rule"}, text]},
            {"name": "Tasks", "parts": [tasks]},
        ],
        "hint": "",
        "wanted": "Write what to change",
        "answers": [
            {"id": "approve", "label": "Approve", "says": "Servo starts"},
            {"id": "hand_off", "label": "Hand off", "says": "A new session", "then": "/plan x"},
            {"id": "send_back", "label": "Send back with notes", "says": "", "needs_notes": true},
        ],
    });
    let mut asked = question();
    asked["page"] = json!({"path": ["Plan 1"], "about": "", "sections": [], "review": review});
    asked
}

/// The plan is read in the chat, and an answer that needs notes is not taken without them.
#[tokio::test]
async fn a_plan_is_read_in_the_chat_and_answered_by_a_form() {
    let mut talk = Talk::new(FORMS).await;
    talk.open().await;
    talk.block("3.0", Some("t1"), "live", plan_question()).await;
    let shown = r"- Read the `cache`\n- Write it\n\n---\n\n# Cache the models\n\nWhy it helps.";
    talk.chat(shown).await;
    let form = talk.editor.heard("elicitation/create").await;
    let offered = &form["params"]["requestedSchema"]["properties"]["choice"]["oneOf"];
    let ids: Vec<_> = offered.as_array().expect("answers").iter().collect();
    // A hand-off goes on in a window of its own, which an editor does not have.
    assert_eq!(ids.len(), 2, "{form}");
    assert_eq!(ids[0]["title"], "Approve: Servo starts");
    let bare = json!({"action": "accept", "content": {"choice": "send_back"}});
    talk.editor.reply(&form, bare).await;
    let form = talk.editor.heard("elicitation/create").await;
    let message = form["params"]["message"].to_string();
    assert!(message.contains("Write what to change"), "{form}");
    assert!(!talk.servo.is_told("session.answer"));
    let noted = json!({"choice": "send_back", "answer": "Smaller"});
    let noted = json!({"action": "accept", "content": noted});
    talk.editor.reply(&form, noted).await;
    let answer = talk.servo.heard("session.answer").await.to_string();
    assert!(answer.contains("send_back"), "{answer}");
    assert!(answer.contains("Smaller"), "{answer}");
}

#[tokio::test]
async fn a_closed_form_leaves_the_plan_waiting() {
    let mut talk = Talk::new(FORMS).await;
    talk.open().await;
    talk.block("3.0", Some("t1"), "live", plan_question()).await;
    let form = talk.editor.heard("elicitation/create").await;
    talk.editor.reply(&form, json!({"action": "cancel"})).await;
    let answer = talk.servo.heard("session.answer").await.to_string();
    assert!(answer.contains("reviewed"), "{answer}");
    assert!(!answer.contains("approve"), "{answer}");
    talk.chat("The plan waits for your answer").await;
}

#[tokio::test]
async fn a_plan_is_approved_without_forms() {
    let mut talk = Talk::new("{}").await;
    talk.open().await;
    talk.block("3.0", Some("t1"), "live", plan_question()).await;
    let ask = talk.editor.heard("session/request_permission").await;
    let options = ask["params"]["options"].as_array().expect("options");
    let names: Vec<_> = options.iter().map(|it| it["name"].as_str()).collect();
    assert_eq!(names, [Some("Approve: Servo starts"), Some("Not yet")]);
    talk.choose(&ask, "answer-1").await;
    let answer = talk.servo.heard("session.answer").await.to_string();
    assert!(answer.contains("approve"), "{answer}");
}

/// An approval would be one to something that the person did not see.
#[tokio::test]
async fn a_plan_with_a_part_unknown_here_waits_for_a_terminal() {
    let mut talk = Talk::new(FORMS).await;
    talk.open().await;
    let mut asked = plan_question();
    asked["page"]["review"]["tabs"][0]["parts"][1] = json!({"type": "hologram"});
    talk.block("3.0", Some("t1"), "live", asked).await;
    talk.chat("servo session resume s1").await;
    assert!(!talk.editor.is_told("elicitation/create"));
}

#[tokio::test]
async fn the_tasks_are_the_plan_of_the_editor() {
    let mut talk = Talk::new("{}").await;
    talk.open().await;
    let plan = json!({"id": 1, "state": "working", "tasks": [
        {"type": "task", "number": "1", "words": "First", "state": "done"},
        {"type": "any_order", "tasks": [
            {"type": "task", "number": "2", "words": "Group", "below": [
                {"type": "task", "number": "2.1", "words": "Bad", "state": "failed", "why": "No"},
                {"type": "task", "number": "2.2", "words": "Next"},
            ]},
        ]},
        {"type": "task", "number": "3", "words": "Last"},
        {"type": "task", "number": "4", "words": "Gone", "state": "dropped"},
    ]});
    talk.tell("view.plan", plan).await;
    let told = talk.chat(r#""sessionUpdate":"plan""#).await;
    let entries = told["entries"].as_array().expect("entries").iter();
    let entries: Vec<_> = entries
        .map(|it| (it["content"].as_str(), it["status"].as_str()))
        .collect();
    let wanted = [
        (Some("First"), Some("completed")),
        (Some("Failed: Bad (No)"), Some("completed")),
        (Some("Next"), Some("in_progress")),
        (Some("Last"), Some("pending")),
    ];
    assert_eq!(entries, wanted);
}

// ---- What a turn changed ----

#[tokio::test]
async fn what_a_turn_changed_is_shown_before_it_is_over() {
    let mut talk = Talk::new("{}").await;
    talk.open().await;
    let id = talk.send("Write", "t1").await;
    let ran = json!({"kind": "command", "command": "touch a", "ran": "ok", "call_id": "c1"});
    talk.block("2.0", Some("t1"), "done", ran).await;
    talk.end("t1", "completed").await;
    let changes = talk.servo.heard("session.changes").await;
    let view = json!({"kind": "one_turn", "turn_id": "t1"});
    assert_eq!(changes["params"]["params"]["view"], view, "{changes}");
    let file = json!({"path": "a", "status": "added", "sizes": [null, 1], "content": [null, "x"]});
    let set = json!({"view": view, "about": "A turn", "root": "/work", "files": [file]});
    talk.servo.reply(&changes, set).await;
    let diff = talk.servo.heard("session.changes.file").await;
    let line = json!({"side": "after", "text": "new"});
    let hunk = json!({"before": 0, "after": 1, "lines": [line]});
    talk.servo
        .reply(&diff, json!({"kind": "hunks", "hunks": [hunk]}))
        .await;
    let answer = talk.stopped(id).await;
    assert_eq!(stop_reason(&answer), "end_turn");
    let entry = talk.chat("changes-t1").await;
    assert_eq!(entry["content"][0]["newText"], "new\n", "{entry}");
}

#[tokio::test]
async fn turns_are_settled_in_their_order() {
    let mut talk = Talk::new("{}").await;
    talk.open().await;
    let first = talk.send("One", "t1").await;
    let second = talk.send("Two", "t2").await;
    talk.end("t1", "completed").await;
    talk.end("t2", "completed").await;
    // The second is not looked at before the first is answered.
    let context = talk.servo.heard("session.context.use").await;
    talk.block("9.0", None, "done", reply("Meanwhile")).await;
    talk.chat("Meanwhile").await;
    assert!(!talk.servo.is_told("session.context.use"));
    talk.servo.reply(&context, json!({})).await;
    talk.editor.answer_to(first).await;
    talk.stopped(second).await;
}

#[tokio::test]
async fn an_output_is_sent_now_and_then() {
    let mut talk = Talk::new("{}").await;
    talk.open().await;
    let ran = json!({"kind": "command", "command": "make", "ran": "running", "call_id": "c1"});
    talk.block("2.0", Some("t1"), "live", ran).await;
    for add in ["one\n", "two\n"] {
        talk.tell(
            "view.text",
            json!({"id": "2.0", "part": "output", "add": add}),
        )
        .await;
    }
    let said = talk.chat("one").await;
    assert!(said.to_string().contains("two"), "{said}");
    talk.tell("view.removed", json!({"id": "2.0"})).await;
    talk.chat("It did not run.").await;
}
