//! `servo acp`: an editor with sessions open, which this process stands in for. Every message
//! that Servo writes is held to the official schema of the protocol.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead as _, BufReader, Write as _};
use std::process::{Child, ChildStdin};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};

use agent_client_protocol_schema::v1 as acp;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::*;

/// An editor with a `servo acp` of its own.
struct Editor {
    process: Child,
    input: Option<ChildStdin>,
    output: Receiver<String>,
    /// What came and nobody has asked for yet.
    kept: RefCell<Vec<Value>>,
    /// The method of each call that waits for its answer.
    asked: RefCell<BTreeMap<u64, String>>,
    last: Cell<u64>,
}

/// One that can show forms, as Zed can.
fn forms() -> Value {
    json!({"elicitation": {"form": {}}})
}

impl Editor {
    fn start(home: &Home, mock: &Mock, can: Value) -> Self {
        Self::of(home, mock, can, |_| {})
    }

    fn of(home: &Home, mock: &Mock, can: Value, with: impl FnOnce(&mut Command)) -> Self {
        let mut command = harness::command_for("servo-fixture", home.path(), &mock.base_url());
        with(&mut command);
        let mut process = command
            .env("FIXTURE_COPIES", "1")
            .current_dir(home.path())
            .arg("acp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("it starts");
        let output = BufReader::new(process.stdout.take().expect("it is piped"));
        let (tell, told) = channel();
        std::thread::spawn(move || {
            for line in output.lines().map_while(Result::ok) {
                if tell.send(line).is_err() {
                    return;
                }
            }
        });
        let mut editor = Self {
            input: process.stdin.take(),
            process,
            output: told,
            kept: RefCell::default(),
            asked: RefCell::default(),
            last: Cell::new(0),
        };
        let hello = editor.call(
            "initialize",
            json!({"protocolVersion": 1, "clientCapabilities": can}),
        );
        assert_eq!(hello["protocolVersion"], 1, "{hello}");
        assert_eq!(hello["agentInfo"]["name"], "servo", "{hello}");
        editor
    }

    fn write(&mut self, message: &Value) {
        let input = self.input.as_mut().expect("it is open");
        writeln!(input, "{message}").expect("it is written");
    }

    fn begin(&mut self, method: &str, params: Value) -> u64 {
        let id = self.last.get() + 1;
        self.last.set(id);
        self.asked.borrow_mut().insert(id, method.to_owned());
        self.write(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        id
    }

    fn tell(&mut self, method: &str, params: Value) {
        self.write(&json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    fn reply(&mut self, id: &Value, result: Value) {
        self.write(&json!({"jsonrpc": "2.0", "id": id, "result": result}));
    }

    /// The next message for which `wanted` has something to say. The others are kept.
    fn next<T>(&self, what: &str, wanted: impl Fn(&Value) -> Option<T>) -> T {
        let mut kept = self.kept.borrow_mut();
        if let Some(at) = kept.iter().position(|said| wanted(said).is_some()) {
            let said = kept.remove(at);
            return wanted(&said).expect("as before");
        }
        let give_up = Instant::now() + PATIENCE;
        loop {
            let left = give_up.saturating_duration_since(Instant::now());
            let line = match self.output.recv_timeout(left) {
                Ok(line) => line,
                Err(RecvTimeoutError::Timeout) => panic!("never said: {what}; {kept:#?}"),
                Err(RecvTimeoutError::Disconnected) => panic!("over before {what}; {kept:#?}"),
            };
            let said: Value = serde_json::from_str(&line).expect("JSON");
            self.is_of_the_protocol(&said);
            match wanted(&said) {
                Some(found) => return found,
                None => kept.push(said),
            }
        }
    }

    fn answer(&self, id: u64) -> Result<Value, Value> {
        self.next(&format!("the answer to call {id}"), |said| {
            let is_it = said.get("method").is_none() && said["id"] == id;
            is_it.then(|| match said.get("error") {
                Some(error) => Err(error.clone()),
                None => Ok(said["result"].clone()),
            })
        })
    }

    fn call(&mut self, method: &str, params: Value) -> Value {
        let id = self.begin(method, params);
        self.answer(id)
            .unwrap_or_else(|error| panic!("{method}: {error}"))
    }

    fn refused(&mut self, method: &str, params: Value) -> Value {
        let id = self.begin(method, params);
        self.answer(id).expect_err("it is refused")
    }

    /// The next call of Servo, with its number.
    fn asks(&self, method: &str) -> (Value, Value) {
        self.next(method, |said| {
            let is_it = said["method"] == method && said.get("id").is_some();
            is_it.then(|| (said["id"].clone(), said["params"].clone()))
        })
    }

    /// A new session in `folder`.
    fn open(&mut self, folder: &Path) -> String {
        let ready = self.call("session/new", json!({"cwd": folder, "mcpServers": []}));
        ready["sessionId"].as_str().expect("an ID").to_owned()
    }

    fn send(&mut self, session: &str, text: &str) -> u64 {
        let prompt = json!([{"type": "text", "text": text}]);
        self.begin(
            "session/prompt",
            json!({"sessionId": session, "prompt": prompt}),
        )
    }

    fn stopped(&self, prompt: u64) -> String {
        let answer = self.answer(prompt).expect("it is not refused");
        answer["stopReason"].as_str().expect("a reason").to_owned()
    }

    /// Take every update that came so far, as they came.
    fn updates(&self) -> Vec<Value> {
        let mut kept = self.kept.borrow_mut();
        let (updates, others) = std::mem::take(&mut *kept)
            .into_iter()
            .partition(|said| said["method"] == "session/update");
        *kept = others;
        let updates: Vec<Value> = updates;
        let updates = updates.into_iter();
        updates
            .map(|said| said["params"]["update"].clone())
            .collect()
    }

    fn update<T>(&self, what: &str, wanted: impl Fn(&Value) -> Option<T>) -> T {
        self.next(what, |said| {
            let is_it = said["method"] == "session/update";
            is_it.then(|| wanted(&said["params"]["update"])).flatten()
        })
    }

    fn exits(&mut self) -> i32 {
        let give_up = Instant::now() + PATIENCE;
        loop {
            if let Some(status) = self.process.try_wait().expect("it can be asked") {
                return status.code().unwrap_or(-1);
            }
            assert!(Instant::now() < give_up, "it does not end");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Quit the editor, which tells its agent nothing.
    fn quit(mut self) {
        self.input.take();
        assert_eq!(self.exits(), 0);
    }

    fn is_of_the_protocol(&self, said: &Value) {
        assert_eq!(said["jsonrpc"], "2.0", "{said}");
        let params = &said["params"];
        if let Some(method) = said["method"].as_str() {
            return match method {
                "session/update" => reads::<acp::SessionNotification>(params),
                "session/request_permission" => reads::<acp::RequestPermissionRequest>(params),
                "elicitation/create" => reads::<acp::CreateElicitationRequest>(params),
                "$/cancel_request" => reads::<acp::CancelRequestNotification>(params),
                _ => panic!("the protocol has no {method}"),
            };
        }
        if let Some(error) = said.get("error") {
            return reads::<acp::Error>(error);
        }
        let id = said["id"].as_u64().expect("a number");
        let method = self.asked.borrow_mut().remove(&id).expect("it was asked");
        let result = &said["result"];
        match &*method {
            "initialize" => reads::<acp::InitializeResponse>(result),
            "authenticate" => reads::<acp::AuthenticateResponse>(result),
            "session/new" => reads::<acp::NewSessionResponse>(result),
            "session/load" => reads::<acp::LoadSessionResponse>(result),
            "session/resume" => reads::<acp::ResumeSessionResponse>(result),
            "session/list" => reads::<acp::ListSessionsResponse>(result),
            "session/close" => reads::<acp::CloseSessionResponse>(result),
            "session/prompt" => reads::<acp::PromptResponse>(result),
            "session/set_config_option" => reads::<acp::SetSessionConfigOptionResponse>(result),
            _ => panic!("{method} has no answer"),
        }
    }
}

impl Drop for Editor {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// Everything that `said` holds is known to the protocol: read as a `T` and written again, it
/// is all still there.
fn reads<T: DeserializeOwned + Serialize>(said: &Value) {
    let read: T =
        serde_json::from_value(said.clone()).unwrap_or_else(|error| panic!("{error} in {said:#}"));
    let again = serde_json::to_value(read).expect("JSON");
    is_within(said, &again, said);
}

fn is_within(said: &Value, again: &Value, whole: &Value) {
    match (said, again) {
        (Value::Object(said), Value::Object(again)) => {
            for (key, value) in said {
                // The schema leaves out what is the default.
                if key == "status" && value == "pending" {
                    continue;
                }
                let kept = again.get(key);
                let kept = kept.unwrap_or_else(|| panic!("{key} is unknown in {whole:#}"));
                is_within(value, kept, whole);
            }
        }
        (Value::Array(said), Value::Array(again)) => {
            assert_eq!(said.len(), again.len(), "{whole:#}");
            for (said, again) in said.iter().zip(again) {
                is_within(said, again, whole);
            }
        }
        _ => assert_eq!(said, again, "{whole:#}"),
    }
}

/// The agent's text in `updates`.
fn text(updates: &[Value]) -> String {
    let said = updates
        .iter()
        .filter(|update| update["sessionUpdate"] == "agent_message_chunk");
    said.map(|update| update["content"]["text"].as_str().expect("text"))
        .collect()
}

/// The tool calls in `updates`, each as it is after all of them.
fn calls_in(updates: &[Value]) -> Vec<Value> {
    let mut calls: Vec<Value> = Vec::new();
    for update in updates {
        let id = &update["toolCallId"];
        match update["sessionUpdate"].as_str() {
            Some("tool_call") => calls.push(update.clone()),
            Some("tool_call_update") => {
                let Some(call) = calls.iter_mut().find(|call| call["toolCallId"] == *id) else {
                    continue;
                };
                for (key, value) in update.as_object().expect("an object") {
                    if key != "sessionUpdate" {
                        call[key] = value.clone();
                    }
                }
            }
            _ => {}
        }
    }
    calls
}

/// From an empty home to a session that ran a command, was asked for again, and closed.
#[test]
fn an_editor_opens_talks_to_loads_and_closes_a_session() {
    let home = Home::new();
    let mock = Mock::start(vec![
        calls("echo hello"),
        says("The first answer."),
        says("More."),
    ]);
    let mut editor = Editor::start(&home, &mock, forms());
    let id = editor.open(home.path());
    assert_eq!(home.host().session.as_str(), id);
    let prompt = editor.send(&id, "say something");
    assert_eq!(editor.stopped(prompt), "end_turn");
    let updates = editor.updates();
    assert!(text(&updates).contains("The first answer."), "{updates:#?}");
    let ran = calls_in(&updates);
    assert_eq!(ran.len(), 1, "{ran:#?}");
    assert_eq!(ran[0]["title"], "Do it");
    assert_eq!(ran[0]["status"], "completed");
    let output = ran[0]["content"].to_string();
    assert!(
        output.contains("echo hello") && output.contains("hello\\n"),
        "{output}"
    );
    let mine = |update: &&Value| update["sessionUpdate"] == "user_message_chunk";
    assert_eq!(
        updates.iter().filter(mine).count(),
        0,
        "the editor has it: {updates:#?}"
    );

    let listed = editor.call("session/list", json!({"cwd": home.path()}));
    assert_eq!(listed["sessions"][0]["sessionId"], id.as_str(), "{listed}");
    assert_eq!(listed["sessions"][0]["title"], "say something");
    let elsewhere = editor.call("session/list", json!({"cwd": home.servo()}));
    assert_eq!(elsewhere, json!({"sessions": []}));
    editor.quit();
    eventually("nobody shows it", || home.host().surfaces == 0);

    let mut again = Editor::start(&home, &mock, forms());
    let load = json!({"sessionId": id, "cwd": home.path(), "mcpServers": []});
    again.call("session/load", load);
    let updates = again.updates();
    assert_eq!(updates.iter().filter(mine).count(), 1, "{updates:#?}");
    assert!(text(&updates).contains("The first answer."), "{updates:#?}");
    let prompt = again.send(&id, "and more");
    assert_eq!(again.stopped(prompt), "end_turn");
    assert!(text(&again.updates()).contains("More."));
    assert_eq!(
        again.call("session/close", json!({"sessionId": id})),
        json!({})
    );
    eventually("it ended", || home.hosts().is_empty());
    let gone = again.refused("session/prompt", json!({"sessionId": id, "prompt": []}));
    assert_eq!(gone["code"], -32002, "{gone}");
    again.quit();
}

/// The prompt that is read, the one that waits, and the one that never runs are each answered.
#[test]
fn a_cancel_takes_back_what_waits_and_stops_what_runs() {
    let home = Home::new();
    let mock = Mock::start(vec![calls("sleep 60"), says("After it.")]);
    let mut editor = Editor::start(&home, &mock, forms());
    let id = editor.open(home.path());
    let first = editor.send(&id, "wait");
    editor.update("that it runs", |update| {
        (update["status"] == "in_progress").then_some(())
    });
    let second = editor.send(&id, "and then this");
    let about = json!({"sessionId": id});
    editor.tell("session/cancel", about.clone());
    assert_eq!(editor.stopped(second), "cancelled");
    assert_eq!(editor.stopped(first), "cancelled");
    let third = editor.send(&id, "go on");
    assert_eq!(editor.stopped(third), "end_turn");
    assert!(text(&editor.updates()).contains("After it."));
    assert_eq!(mock.received(), 2, "the second was never read");
    editor.call("session/close", about);
    editor.quit();
    eventually("it ended", || home.hosts().is_empty());
}

/// A turn that fails is an error with its reason, and the session goes on after it.
#[test]
fn a_turn_that_fails_is_an_error() {
    let home = Home::new();
    let refused = Reply {
        status: Some(401),
        ..says("no such key")
    };
    let mock = Mock::start(vec![refused, says("Better.")]);
    let mut editor = Editor::start(&home, &mock, json!({}));
    let id = editor.open(home.path());
    let failed = editor.send(&id, "try");
    let error = editor.answer(failed).expect_err("it failed");
    assert_eq!(error["code"], -32603, "{error}");
    assert!(
        error["message"].as_str().expect("text").len() > 20,
        "{error}"
    );
    let again = editor.send(&id, "try again");
    assert_eq!(editor.stopped(again), "end_turn");
    editor.call("session/close", json!({"sessionId": id}));
    editor.quit();
}

/// A host that is killed ends the prompt with an error, and the next one opens the session
/// again.
#[test]
fn a_session_that_crashes_is_opened_again_by_the_next_message() {
    let home = Home::new();
    let mock = Mock::start(vec![calls("sleep 60"), says("Here again.")]);
    let mut editor = Editor::start(&home, &mock, forms());
    let id = editor.open(home.path());
    let first = editor.send(&id, "wait");
    editor.update("that it runs", |update| {
        (update["status"] == "in_progress").then_some(())
    });
    signal(home.host().pid, "KILL");
    let error = editor.answer(first).expect_err("it is over");
    assert!(error.to_string().contains("ended"), "{error}");
    let second = editor.send(&id, "are you there?");
    assert_eq!(editor.stopped(second), "end_turn");
    assert!(text(&editor.updates()).contains("Here again."));
    editor.call("session/close", json!({"sessionId": id}));
    editor.quit();
}

/// A config that has every command asked about.
fn asks_first(home: &Home) {
    let config = json!({"permissions": {"mode": "manual"}});
    std::fs::write(home.servo().join("config.json"), config.to_string()).expect("a config");
}

fn choose(editor: &mut Editor, id: &Value, option: &str) {
    let outcome = json!({"outcome": "selected", "optionId": option});
    editor.reply(id, json!({"outcome": outcome}));
}

/// Each choice does what it says, and what is not among them is a no.
#[test]
fn a_command_is_asked_about_with_choices_that_say_what_they_do() {
    let home = Home::new();
    asks_first(&home);
    let tricky = "touch one; echo '```\u{202e}**ok**'";
    let mock = Mock::start(vec![
        calls(tricky),
        calls("touch two"),
        calls("touch three"),
        calls("rm four"),
        says("All done."),
    ]);
    let mut editor = Editor::start(&home, &mock, json!({}));
    let id = editor.open(home.path());
    let prompt = editor.send(&id, "make files");

    let (asked, question) = editor.asks("session/request_permission");
    let call = &question["toolCall"];
    assert_eq!(call["title"], "Run this command?", "{question:#}");
    let said = call["content"][0]["content"]["text"]
        .as_str()
        .expect("text");
    assert!(said.starts_with("````sh\ntouch one;"), "{said}");
    assert!(
        said.contains("\\u{202e}") && !said.contains('\u{202e}'),
        "{said}"
    );
    let names = |question: &Value| -> Vec<String> {
        let options = question["options"].as_array().expect("choices").iter();
        options
            .map(|option| option["name"].as_str().expect("a name").to_owned())
            .collect()
    };
    let offered = names(&question);
    assert_eq!(offered.first().map(String::as_str), Some("Allow once"));
    assert_eq!(offered.last().map(String::as_str), Some("No"));
    choose(&mut editor, &asked, "once");

    let (asked, question) = editor.asks("session/request_permission");
    assert!(
        names(&question).contains(&"Allow `touch *` in this session".to_owned())
            || names(&question)
                .iter()
                .any(|name| name.contains("in this session")),
        "{question:#}"
    );
    choose(&mut editor, &asked, "session");
    // The third is allowed by that, and the fourth is another.
    let (asked, _) = editor.asks("session/request_permission");
    choose(&mut editor, &asked, "whatever");
    assert_eq!(editor.stopped(prompt), "end_turn");
    for made in ["one", "two", "three"] {
        assert!(home.path().join(made).exists(), "{made}");
    }
    let told = mock.requests()[4].to_string();
    assert!(
        told.contains("denied") || told.contains("refused"),
        "{told}"
    );
    editor.call("session/close", json!({"sessionId": id}));
    editor.quit();
}

/// The first answer counts. The editor is told that its own is not needed any more.
#[test]
fn a_question_that_is_answered_elsewhere_is_withdrawn() {
    let home = Home::new();
    asks_first(&home);
    let mock = Mock::start(vec![calls("touch one"), says("Done.")]);
    let mut one = Editor::start(&home, &mock, json!({}));
    let mut other = Editor::start(&home, &mock, json!({}));
    let id = one.open(home.path());
    let resume = json!({"sessionId": id, "cwd": home.path()});
    other.call("session/resume", resume);
    let prompt = one.send(&id, "make it");
    let (here, _) = one.asks("session/request_permission");
    let (there, _) = other.asks("session/request_permission");
    choose(&mut other, &there, "once");
    one.next("that it is withdrawn", |said| {
        (said["method"] == "$/cancel_request" && said["params"]["requestId"] == here).then_some(())
    });
    choose(&mut one, &here, "no");
    assert_eq!(one.stopped(prompt), "end_turn");
    assert!(home.path().join("one").exists());
    let seen = other.update("the message", |update| {
        let is_it = update["sessionUpdate"] == "user_message_chunk";
        is_it.then(|| update["content"]["text"].clone())
    });
    assert_eq!(seen, "make it");
    // With the other there, closing leaves the session to it.
    one.call("session/close", json!({"sessionId": id}));
    eventually("one is left", || home.host().surfaces == 1);
    other.call("session/close", json!({"sessionId": id}));
    eventually("it ended", || home.hosts().is_empty());
    one.quit();
    other.quit();
}

/// The model's question is a form. Without one it is told to ask in its reply.
#[test]
fn a_question_of_the_model_is_a_form_or_cannot_be_answered() {
    let ask = "ask-user -c red -c blue 'Which color?'";
    let home = Home::new();
    let mock = Mock::start(vec![calls(ask), says("Blue it is.")]);
    let mut editor = Editor::start(&home, &mock, forms());
    let id = editor.open(home.path());
    let prompt = editor.send(&id, "paint it");
    let (asked, form) = editor.asks("elicitation/create");
    assert_eq!(form["message"], "Which color?", "{form:#}");
    let answer = json!({"choice": "blue", "answer": "a dark one"});
    editor.reply(&asked, json!({"action": "accept", "content": answer}));
    assert_eq!(editor.stopped(prompt), "end_turn");
    let told = mock.requests()[1].to_string();
    assert!(
        told.contains("blue") && told.contains("a dark one"),
        "{told}"
    );
    editor.call("session/close", json!({"sessionId": id}));
    editor.quit();

    let home = Home::new();
    let mock = Mock::start(vec![calls(ask), says("Which color?")]);
    let mut editor = Editor::start(&home, &mock, json!({}));
    let id = editor.open(home.path());
    let prompt = editor.send(&id, "paint it");
    assert_eq!(editor.stopped(prompt), "end_turn");
    let told = mock.requests()[1].to_string();
    assert!(told.contains("ask it in your reply"), "{told}");
    editor.call("session/close", json!({"sessionId": id}));
    editor.quit();
}

/// Several questions are one form. One that waits comes with the end of the turn.
#[test]
fn several_questions_are_one_form_and_one_that_waits_comes_after_the_turn() {
    let several = "ask-user -t Storage -r SQLite -c Postgres 'Which database?' \
                   --and -t Naming 'What is the table called?'";
    let later = "ask-user --later -c red -c blue 'Which color?'";
    let home = Home::new();
    let replies = vec![calls(several), calls(later), says("On."), says("Done.")];
    let mock = Mock::start(replies);
    let mut editor = Editor::start(&home, &mock, forms());
    let id = editor.open(home.path());
    let prompt = editor.send(&id, "design it");
    let (asked, form) = editor.asks("elicitation/create");
    let first = &form["requestedSchema"]["properties"]["choice_1"]["oneOf"][0]["title"];
    assert_eq!(first, "SQLite (recommended)", "{form:#}");
    let answer = json!({"choice_1": "SQLite"});
    editor.reply(&asked, json!({"action": "accept", "content": answer}));
    assert_eq!(editor.stopped(prompt), "end_turn");
    let told = mock.requests()[1].to_string();
    let answers = r"[Storage]\nSQLite\n\n[Naming]\n(not answered)";
    assert!(told.contains(answers), "{told}");

    let (asked, form) = editor.asks("elicitation/create");
    assert_eq!(form["message"], "Which color?", "{form:#}");
    let answer = json!({"choice": "blue"});
    editor.reply(&asked, json!({"action": "accept", "content": answer}));
    eventually("the answer starts a turn", || mock.received() == 4);
    let told = mock.requests()[3].to_string();
    assert!(told.contains("blue"), "{told}");
    editor.call("session/close", json!({"sessionId": id}));
    editor.quit();
}

/// A plan is read in the chat, a form takes the answer, and its tasks are the editor's plan.
#[test]
fn a_plan_is_answered_by_a_form_and_its_tasks_are_shown() {
    let write = "printf '%s\\n' --- 'title: Greet' tasks: '  - Write the greeting' \
                 '  - Translate it' --- '' 'It says hello.' > \"$SESSION/plan/1/plan.md\"
                 plan propose";
    let home = Home::new();
    let replies = vec![
        calls("plan start 'to look first'"),
        calls(write),
        says("Read it."),
        calls("plan done 1 && plan drop 2 'one language is enough'"),
        says("It greets."),
    ];
    let mock = Mock::start(replies);
    let mut editor = Editor::start(&home, &mock, forms());
    let id = editor.open(home.path());
    let prompt = editor.send(&id, "greet people");
    let (asked, form) = editor.asks("elicitation/create");
    let offered = form["requestedSchema"]["properties"]["choice"]["oneOf"].to_string();
    assert!(offered.contains("approve"), "{form:#}");
    assert!(!offered.contains("hand_off"), "{form:#}");
    let answer = json!({"choice": "approve", "answer": "Be brief"});
    editor.reply(&asked, json!({"action": "accept", "content": answer}));
    assert_eq!(editor.stopped(prompt), "end_turn");
    eventually("the plan is carried out", || mock.received() == 5);
    let told = mock.requests()[3].to_string();
    assert!(told.contains("Be brief"), "{told}");
    assert!(told.contains("It says hello."), "{told}");
    editor.call("session/close", json!({"sessionId": id}));
    editor.quit();
}

/// A project with a config of its own, which runs a command.
fn project(home: &Home) -> PathBuf {
    let project = home.path().join("project");
    std::fs::create_dir_all(project.join(".git")).expect("a repository");
    let hooks = json!({"hooks": {"handlers": [
        {"event": "session_start", "type": "command", "command": "/bin/true"}
    ]}});
    std::fs::write(project.join(".servo.json"), hooks.to_string()).expect("a config");
    project
}

fn trusting() -> Value {
    json!({"action": "accept", "content": {"trust": "yes"}})
}

/// Only the owner says that a project is trusted: closing the form, leaving it empty, and an
/// editor without forms all open nothing.
#[test]
fn a_project_is_trusted_by_its_owner_only() {
    let home = Home::new();
    let mock = Mock::start(Vec::new());
    let project = project(&home);
    let new = json!({"cwd": project, "mcpServers": []});
    let mut plain = Editor::start(&home, &mock, json!({}));
    let error = plain.refused("session/new", new.clone());
    assert!(error.to_string().contains("servo trust grant"), "{error}");
    plain.quit();

    let mut editor = Editor::start(&home, &mock, forms());
    for answer in [
        json!({"action": "cancel"}),
        json!({"action": "accept", "content": {}}),
        json!({"action": "accept", "content": {"trust": "no"}}),
    ] {
        let call = editor.begin("session/new", new.clone());
        let (asked, form) = editor.asks("elicitation/create");
        assert_eq!(form["requestId"], call, "{form:#}");
        let message = form["message"].as_str().expect("text");
        assert!(message.contains(".servo.json"), "{message}");
        assert!(message.contains("hooks"), "{message}");
        editor.reply(&asked, answer);
        let error = editor.answer(call).expect_err("it is not trusted");
        assert!(error.to_string().contains("not trusted"), "{error}");
    }
    assert!(home.hosts().is_empty());
    let call = editor.begin("session/new", new);
    let (asked, _) = editor.asks("elicitation/create");
    editor.reply(
        &asked,
        json!({"action": "accept", "content": {"trust": "yes"}}),
    );
    let ready = editor.answer(call).expect("it opens");
    editor.call("session/close", json!({"sessionId": ready["sessionId"]}));
    editor.quit();
}

/// The menus have what the session has, and set it.
#[test]
fn the_menus_show_and_set_what_the_session_has() {
    let home = Home::new();
    let mock = Mock::start(vec![calls("touch one"), says("Done.")]);
    let mut editor = Editor::start(&home, &mock, json!({}));
    let ready = editor.call("session/new", json!({"cwd": home.path(), "mcpServers": []}));
    let id = ready["sessionId"].as_str().expect("an ID").to_owned();
    let menu = |options: &Value, id: &str| {
        let menus = options.as_array().expect("menus").iter();
        let mut found = menus.filter(|menu| menu["id"] == id);
        found
            .next()
            .cloned()
            .unwrap_or_else(|| panic!("no {id} in {options:#}"))
    };
    let options = &ready["configOptions"];
    assert_eq!(menu(options, "mode")["currentValue"], "auto", "{options:#}");
    let model = menu(options, "model")["currentValue"].clone();
    assert!(model.as_str().expect("a name").contains('/'), "{options:#}");
    let set = json!({"sessionId": id, "configId": "mode", "value": "manual"});
    let set = editor.call("session/set_config_option", set);
    assert_eq!(
        menu(&set["configOptions"], "mode")["currentValue"],
        "manual"
    );
    let wrong = json!({"sessionId": id, "configId": "mode", "value": "whatever"});
    let wrong = editor.refused("session/set_config_option", wrong);
    assert_eq!(wrong["code"], -32602, "{wrong}");
    let prompt = editor.send(&id, "make it");
    let (asked, _) = editor.asks("session/request_permission");
    choose(&mut editor, &asked, "once");
    assert_eq!(editor.stopped(prompt), "end_turn");
    editor.call("session/close", json!({"sessionId": id}));
    editor.quit();
}

/// Commands that print answer in the chat. Those that need a screen are not offered, and say
/// so when they are typed all the same.
#[test]
fn slash_commands_that_print_work_and_those_with_a_screen_are_not_offered() {
    let home = Home::new();
    let mock = Mock::start(Vec::new());
    let mut editor = Editor::start(&home, &mock, forms());
    let id = editor.open(home.path());
    let names = editor.update("the commands", |update| {
        let commands = update["availableCommands"].as_array()?;
        let names = commands.iter().map(|command| command["name"].to_string());
        Some(names.collect::<Vec<_>>())
    });
    assert!(names.contains(&"\"compact\"".to_owned()), "{names:?}");
    assert!(names.contains(&"\"effort\"".to_owned()), "{names:?}");
    // One that is new has to be put where it belongs.
    let offered = names.iter().map(|name| name.trim_matches('"'));
    let offered: BTreeSet<&str> = offered
        .filter(|name| !name.starts_with("fixture-"))
        .collect();
    let wanted = [
        "compact",
        "critic",
        "effort",
        "goal",
        "plan",
        "reload",
        "rename",
        "update",
        "workflows",
    ];
    assert_eq!(offered, BTreeSet::from(wanted));
    for elsewhere in ["/cost", "/quit", "/goal"] {
        let sent = editor.send(&id, elsewhere);
        assert_eq!(editor.stopped(sent), "end_turn");
        let said = text(&editor.updates());
        assert!(said.contains("doesn't work in an editor"), "{said}");
    }
    let effort = editor.send(&id, "/effort");
    assert_eq!(editor.stopped(effort), "end_turn");
    let said = text(&editor.updates());
    assert!(said.to_lowercase().contains("reasoning"), "{said}");
    let config = editor.send(&id, "/config");
    assert_eq!(editor.stopped(config), "end_turn");
    let said = text(&editor.updates());
    assert!(said.contains("doesn't work in an editor"), "{said}");
    let compact = editor.send(&id, "/compact");
    assert_eq!(editor.stopped(compact), "end_turn");
    assert!(!text(&editor.updates()).is_empty());
    assert_eq!(mock.received(), 0);
    editor.call("session/close", json!({"sessionId": id}));
    editor.quit();
}

/// What a turn changed comes as one entry with the lines, before the prompt is answered, also
/// when the next turn has started by then.
#[test]
fn what_a_turn_changed_is_shown_as_diffs() {
    let home = Home::new();
    let project = home.path().join("project");
    std::fs::create_dir(&project).expect("a folder");
    std::fs::write(project.join("list.txt"), "one\ntwo\nthree\n").expect("a file");
    for args in [
        vec!["init", "-q"],
        vec!["add", "."],
        vec![
            "-c",
            "user.name=a",
            "-c",
            "user.email=a@b.c",
            "commit",
            "-qm",
            "all",
        ],
    ] {
        servo_agent_e2e::common::agents::git(&project, &args);
    }
    let mock = Mock::start(vec![
        calls("sed -i.bak s/two/2/ list.txt && rm list.txt.bak && echo new > more.txt"),
        says("Changed."),
        calls("echo again > last.txt"),
        says("Changed again."),
    ]);
    let mut editor = Editor::start(&home, &mock, forms());
    let call = editor.begin("session/new", json!({"cwd": project, "mcpServers": []}));
    let (asked, form) = editor.asks("elicitation/create");
    let message = form["message"].as_str().expect("text");
    assert!(message.contains("no configuration"), "{message}");
    editor.reply(&asked, trusting());
    let ready = editor.answer(call).expect("it opens");
    let id = ready["sessionId"].as_str().expect("an ID").to_owned();
    let first = editor.send(&id, "change it");
    let second = editor.send(&id, "and again");
    assert_eq!(editor.stopped(first), "end_turn");
    assert_eq!(editor.stopped(second), "end_turn");
    let changes: Vec<Value> = calls_in(&editor.updates())
        .into_iter()
        .filter(|call| call["kind"] == "edit")
        .collect();
    assert_eq!(changes.len(), 2, "{changes:#?}");
    assert_eq!(changes[0]["title"], "Changed 2 files");
    let diffs = changes[0]["content"].as_array().expect("diffs");
    let list = diffs
        .iter()
        .find(|diff| {
            diff["path"]
                .as_str()
                .is_some_and(|path| path.ends_with("list.txt"))
        })
        .expect("the list changed");
    assert_eq!(list["oldText"], "one\ntwo\nthree\n");
    assert_eq!(list["newText"], "one\n2\nthree\n");
    assert_eq!(changes[1]["title"], "Changed 1 file");
    editor.call("session/close", json!({"sessionId": id}));
    editor.quit();
}

/// An editor that knows the extension gets a terminal that only shows the output.
#[test]
fn output_goes_to_a_terminal_that_the_editor_only_shows() {
    let home = Home::new();
    let command = "echo first; sleep 0.3; echo second; exit 3";
    let mock = Mock::start(vec![calls(command), says("It failed.")]);
    let can = json!({"_meta": {"terminal_output": true}});
    let mut editor = Editor::start(&home, &mock, can);
    let id = editor.open(home.path());
    let prompt = editor.send(&id, "run it");
    assert_eq!(editor.stopped(prompt), "end_turn");
    let updates = editor.updates();
    let printed: String = updates
        .iter()
        .filter_map(|update| update["_meta"]["terminal_output"]["data"].as_str())
        .collect();
    assert!(printed.starts_with("first\nsecond\n"), "{printed:?}");
    assert_eq!(printed.matches("first").count(), 1, "{printed:?}");
    let ended = updates
        .iter()
        .find_map(|update| update["_meta"].get("terminal_exit"));
    assert_eq!(ended.expect("it ended")["exit_code"], 3);
    editor.call("session/close", json!({"sessionId": id}));
    editor.quit();
}

/// Without a provider the editor is told so in the way that the protocol has for it, and can
/// offer the setup.
#[test]
fn without_a_provider_the_editor_is_told_to_set_one_up() {
    let home = Home::new();
    let mock = Mock::start(Vec::new());
    let can = json!({"auth": {"terminal": true}});
    let mut editor = Editor::of(&home, &mock, can, |command| {
        command
            .env_remove("SERVO_MODEL")
            .env_remove("SERVO_BASE_URL");
    });
    let error = editor.refused("session/new", json!({"cwd": home.path(), "mcpServers": []}));
    assert_eq!(error["code"], -32000, "{error}");
    editor.quit();
}

/// Images go with the message, and a file's text is there under its name.
#[test]
fn a_message_has_its_images_and_files() {
    let home = Home::new();
    let mock = Mock::start(vec![says("I see.")]);
    let mut editor = Editor::start(&home, &mock, forms());
    let id = editor.open(home.path());
    let pixel = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
    let prompt = json!([
        {"type": "text", "text": "Look at "},
        {"type": "resource_link", "name": "a", "uri": "file:///tmp/a%20b.txt"},
        {"type": "resource", "resource": {"uri": "file:///tmp/c.txt", "text": "its text"}},
        {"type": "image", "mimeType": "image/png", "data": pixel},
    ]);
    let prompt = editor.begin("session/prompt", json!({"sessionId": id, "prompt": prompt}));
    assert_eq!(editor.stopped(prompt), "end_turn");
    let sent = mock.requests()[0].to_string();
    assert!(sent.contains("Look at /tmp/a b.txt"), "{sent}");
    assert!(
        sent.contains("its text") && sent.contains("image_url"),
        "{sent}"
    );
    editor.call("session/close", json!({"sessionId": id}));
    editor.quit();
}

/// What is not JSON-RPC ends it, and what the protocol does not have is refused.
#[test]
fn what_cannot_be_understood_is_refused() {
    let home = Home::new();
    let mock = Mock::start(Vec::new());
    let mut editor = Editor::start(&home, &mock, json!({}));
    let unknown = editor.refused("session/dance", json!({}));
    assert_eq!(unknown["code"], -32601, "{unknown}");
    let wrong = editor.refused("session/new", json!({}));
    assert_eq!(wrong["code"], -32602, "{wrong}");
    let missing = json!({"sessionId": "01JR0000000000000000000000", "cwd": home.path()});
    let missing = editor.refused("session/load", missing);
    assert_eq!(missing["code"], -32002, "{missing}");
    editor.write(&json!("not a message"));
    let input = editor.input.as_mut().expect("it is open");
    writeln!(input, "this is not JSON").expect("it is written");
    assert_eq!(editor.exits(), 2);

    let ran = harness::command_for("servo-fixture", home.path(), &mock.base_url())
        .env("SERVO_BASH", "1")
        .arg("acp")
        .output()
        .expect("it runs");
    assert_eq!(ran.status.code(), Some(2), "{ran:?}");
    let said = String::from_utf8_lossy(&ran.stderr);
    assert!(said.contains("servo acp is not available"), "{said}");
}

fn fixture_server(name: &str) -> Value {
    let program = harness::binary(harness::MCP_FIXTURE);
    let env = json!([{"name": "FIXTURE_TOKEN", "value": "hunter2-hunter2"}]);
    json!({"name": name, "command": program, "args": [], "env": env})
}

/// The servers of an editor are commands of the session: in one that is new, and in place of
/// those before in one that runs. Their secrets are in nothing that is kept.
#[test]
fn servers_of_the_editor_are_commands_of_the_session() {
    let home = Home::new();
    let mock = Mock::start(vec![
        calls("mcp-my-server echo --text 'It is hunter2-hunter2.'"),
        says("One."),
        calls("mcp-other echo --text two; mcp-my-server echo --text three"),
        says("Two."),
    ]);
    let mut editor = Editor::start(&home, &mock, forms());
    let far = json!({
        "type": "http", "name": "Far", "url": "https://far.example/mcp?key=hunter2-hunter2",
        "headers": [{"name": "Authorization", "value": "Bearer hunter3-hunter3"}],
    });
    let near = json!({"type": "http", "name": "near", "url": "http://10.0.0.1/", "headers": []});
    let servers = json!([fixture_server("My Server"), far, near]);
    let new = json!({"cwd": home.path(), "mcpServers": servers});
    let ready = editor.call("session/new", new);
    let id = ready["sessionId"].as_str().expect("an ID").to_owned();
    let said = |editor: &Editor| {
        editor.update("the servers", |update| {
            let text = update["content"]["text"].as_str()?;
            text.contains("MCP servers").then(|| text.to_owned())
        })
    };
    let told = said(&editor);
    assert!(told.contains("`mcp-my-server`: `/"), "{told}");
    assert!(told.contains("`mcp-far`: `https://far.example`"), "{told}");
    assert!(told.contains("`near` is left out"), "{told}");
    assert!(!told.contains("hunter"), "{told}");
    let prompt = editor.send(&id, "use it");
    assert_eq!(editor.stopped(prompt), "end_turn");
    let heard = mock.requests()[1].to_string();
    assert!(heard.contains("It is [redacted"), "{heard}");
    let output = calls_in(&editor.updates())[0]["content"].to_string();
    assert!(output.contains("[redacted"), "{output}");

    // Another editor brings others.
    let mut other = Editor::start(&home, &mock, forms());
    let resume = json!({
        "sessionId": id, "cwd": home.path(), "mcpServers": [fixture_server("other")],
    });
    other.call("session/resume", resume);
    let told = said(&other);
    assert!(
        told.contains("mcp-other") && !told.contains("my-server"),
        "{told}"
    );
    let prompt = other.send(&id, "use the other");
    assert_eq!(other.stopped(prompt), "end_turn");
    let heard = mock.requests()[3].to_string();
    assert!(
        heard.contains("two") && heard.contains("mcp-my-server: "),
        "{heard}"
    );
    other.call("session/close", json!({"sessionId": id}));
    editor.call("session/close", json!({"sessionId": id}));
    eventually("it ended", || home.hosts().is_empty());
    editor.quit();
    other.quit();
    assert_nowhere(&home.servo(), "hunter3-hunter3");
}

/// Fail when a file below `folder` has `secret`.
fn assert_nowhere(folder: &Path, secret: &str) {
    for entry in std::fs::read_dir(folder).expect("a folder") {
        let entry = entry.expect("an entry");
        let kind = entry.file_type().expect("a kind");
        if kind.is_dir() {
            assert_nowhere(&entry.path(), secret);
        } else if kind.is_file() {
            let read = std::fs::read(entry.path()).expect("a file");
            let found = read
                .windows(secret.len())
                .any(|part| part == secret.as_bytes());
            assert!(!found, "{} has it", entry.path().display());
        }
    }
}

/// What the project's own settings name for the editor starts only once the owner approved it.
#[test]
fn a_server_that_the_project_names_needs_an_approval() {
    let home = Home::new();
    let mock = Mock::start(vec![calls("mcp-tool echo --text approved"), says("Done.")]);
    let project = project(&home);
    let program = harness::binary(harness::MCP_FIXTURE);
    let settings = json!({"context_servers": {"Tool": {
        "command": program, "env": {"FIXTURE_TOKEN": "hunter2-hunter2"},
    }}});
    std::fs::create_dir(project.join(".zed")).expect("a folder");
    let file = project.join(".zed/settings.json");
    std::fs::write(file, format!("// Ours.\n{settings}")).expect("the settings");
    let servo = |args: &[&str]| {
        let ran = harness::command_for("servo-fixture", &project, &mock.base_url())
            .env("HOME", home.path())
            .args(args)
            .output()
            .expect("it runs");
        assert!(ran.status.success(), "{ran:?}");
    };
    servo(&["trust", "grant"]);
    let mut editor = Editor::start(&home, &mock, json!({}));
    let new = json!({"cwd": project, "mcpServers": [fixture_server("Tool")]});
    let said = |editor: &Editor, wanted: &str| {
        editor.update("the server", |update| {
            let text = update["content"]["text"].as_str()?;
            text.contains(wanted).then_some(())
        });
    };
    let off = editor.call("session/new", new.clone());
    said(&editor, "servo mcp approve tool");
    editor.call("session/close", json!({"sessionId": off["sessionId"]}));
    servo(&["mcp", "approve", "tool"]);
    let on = editor.call("session/new", new);
    said(&editor, "`mcp-tool`: ");
    let id = on["sessionId"].as_str().expect("an ID").to_owned();
    let prompt = editor.send(&id, "use it");
    assert_eq!(editor.stopped(prompt), "end_turn");
    let heard = mock.requests()[1].to_string();
    assert!(
        heard.contains("approved") && !heard.contains("not found"),
        "{heard}"
    );
    editor.call("session/close", json!({"sessionId": id}));
    editor.quit();
}

/// A long conversation comes in order when it is loaded, and what is too old for it is named.
#[test]
fn the_last_of_a_long_conversation_is_loaded() {
    const TURNS: usize = 400;
    let home = Home::new();
    let replies = (0..TURNS).map(|at| says(&format!("Reply {at}."))).collect();
    let mock = Mock::start(replies);
    let mut editor = Editor::start(&home, &mock, json!({}));
    let id = editor.open(home.path());
    for at in 0..TURNS {
        let prompt = editor.send(&id, &format!("Message {at}."));
        assert_eq!(editor.stopped(prompt), "end_turn");
    }
    editor.updates();
    let load = json!({"sessionId": id, "cwd": home.path(), "mcpServers": []});
    editor.call("session/load", load);
    let mut said: Vec<String> = editor
        .updates()
        .iter()
        .filter_map(|update| Some(update["content"]["text"].as_str()?.to_owned()))
        .collect();
    let wanted: Vec<String> = (0..TURNS)
        .flat_map(|at| [format!("Message {at}."), format!("Reply {at}.")])
        .collect();
    assert!(said.remove(0).contains("servo session resume"));
    assert!(said.len() > 600, "{}", said.len());
    assert_eq!(said, wanted[wanted.len() - said.len()..]);
    editor.call("session/close", json!({"sessionId": id}));
    editor.quit();
}
