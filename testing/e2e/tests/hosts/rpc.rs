//! `servo rpc`: an app with sessions open, which this process stands in for.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::io::{BufRead as _, BufReader, Write as _};
use std::process::{Child, ChildStdin};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};

use serde_json::{Value, json};
use servo_agent_core::host::HostState;
use servo_agent_e2e::common::agents::to;

use super::moving::Moving;
use super::terminal::Terminal;
use super::*;

/// An app with a `servo rpc` of its own.
struct App {
    process: Child,
    input: Option<ChildStdin>,
    output: Receiver<String>,
    /// What came and nobody has asked for yet.
    kept: RefCell<VecDeque<Value>>,
    pieces: RefCell<BTreeMap<u64, String>>,
    last: Cell<u64>,
}

impl App {
    fn bare(home: &Home, mock: &Mock) -> Self {
        Self::of(home, mock, |_| {})
    }

    fn of(home: &Home, mock: &Mock, with: impl FnOnce(&mut Command)) -> Self {
        let mut command = harness::command_for("servo-fixture", home.path(), &mock.base_url());
        with(&mut command);
        let mut process = command
            .env("FIXTURE_COPIES", "1")
            .current_dir(home.path())
            .arg("rpc")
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
        Self {
            input: process.stdin.take(),
            process,
            output: told,
            kept: RefCell::default(),
            pieces: RefCell::default(),
            last: Cell::new(0),
        }
    }

    /// One that has said hello.
    fn start(home: &Home, mock: &Mock) -> Self {
        let mut app = Self::bare(home, mock);
        app.greet();
        app
    }

    fn greet(&mut self) {
        let client = json!({"name": "test", "version": "0"});
        let welcome = self.call("hello", json!({"protocol": 1, "client": client}));
        assert_eq!(welcome["protocol"], 1, "{welcome}");
    }

    fn write(&mut self, line: &str) {
        let input = self.input.as_mut().expect("it is open");
        writeln!(input, "{line}").expect("it is written");
    }

    /// Call `method` without waiting, and give back the number of the call.
    fn begin(&mut self, method: &str, params: Value) -> u64 {
        let id = self.last.get() + 1;
        self.last.set(id);
        let call = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        self.write(&call.to_string());
        id
    }

    /// The next message for which `wanted` has something to say. The others are kept.
    fn next<T>(&self, what: &str, wanted: impl Fn(&Value) -> Option<T>) -> T {
        let mut kept = self.kept.borrow_mut();
        if let Some(at) = kept.iter().position(|said| wanted(said).is_some()) {
            let said = kept.remove(at).expect("it is there");
            return wanted(&said).expect("as before");
        }
        let give_up = Instant::now() + PATIENCE;
        loop {
            let left = give_up.saturating_duration_since(Instant::now());
            let line = match self.output.recv_timeout(left) {
                Ok(line) => line,
                Err(RecvTimeoutError::Timeout) => panic!("never said: {what}; {kept:?}"),
                Err(RecvTimeoutError::Disconnected) => panic!("over before {what}; {kept:?}"),
            };
            let Some(said) = self.whole(&line) else {
                continue;
            };
            match wanted(&said) {
                Some(found) => return found,
                None => kept.push_back(said),
            }
        }
    }

    /// What `line` says, unless it is one more piece of a long message.
    fn whole(&self, line: &str) -> Option<Value> {
        let said: Value = serde_json::from_str(line).expect("JSON");
        if said["method"] != "piece" {
            return Some(said);
        }
        let piece = &said["params"];
        let id = piece["id"].as_u64().expect("a number");
        let mut pieces = self.pieces.borrow_mut();
        let message = pieces.entry(id).or_default();
        message.push_str(piece["data"].as_str().expect("text"));
        let last = piece["last"] == true;
        last.then(|| pieces.remove(&id).expect("it is there"))
            .map(|message| serde_json::from_str(&message).expect("JSON"))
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

    /// Call the session that is open as `handle`.
    fn ask(&mut self, handle: &str, method: &str, params: Value) -> Value {
        self.call(&format!("session.{method}"), within(handle, params))
    }

    fn told(&self, method: &str) -> Value {
        self.next(method, |said| {
            (said["method"] == method).then(|| said["params"].clone())
        })
    }

    /// Wait until the session behind `handle` has committed an event of `kind` that has `text`.
    fn event(&self, handle: &str, kind: &str, text: &str) {
        self.next(&format!("{kind} with {text}"), |said| {
            let event = &said["params"]["params"];
            let is_it = said["method"] == "session.event" && said["params"]["handle"] == handle;
            let whole = event.to_string();
            (is_it && whole.contains(&format!("\"{kind}\"")) && whole.contains(text)).then_some(())
        });
    }

    fn open(&mut self, params: Value) -> (String, String) {
        let opening = self.call("sessions.open", params);
        let opened = &opening["opened"];
        let text = |name: &str| opened[name].as_str().map(str::to_owned);
        let named = text("handle").zip(text("id"));
        named.unwrap_or_else(|| panic!("it is not open: {opening}"))
    }

    /// Open the session `id`, or a new one here, and read it from its beginning on.
    fn join(&mut self, home: &Home, id: Option<&str>) -> (String, String) {
        let (handle, id) = self.open(match id {
            Some(id) => json!({"id": id}),
            None => json!({"new": {"cwd": home.path()}}),
        });
        self.ask(&handle, "open", json!({}));
        (handle, id)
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

    /// Go on purpose, which leaves every session.
    fn bye(mut self) {
        self.write(&json!({"jsonrpc": "2.0", "method": "bye"}).to_string());
        self.input.take();
        assert_eq!(self.exits(), 0);
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

fn within(handle: &str, params: Value) -> Value {
    json!({"handle": handle, "params": params})
}

/// From an empty home to a session that was listed, watched, left, opened again, and ended.
#[test]
fn an_app_opens_drives_leaves_and_ends_a_session() {
    let home = Home::new();
    let mock = Mock::start(vec![says("The first answer."), says("The second answer.")]);
    let mut app = App::start(&home, &mock);
    let listed = app.call("sessions.list", json!({}));
    assert_eq!(listed, json!({"sessions": [], "more": false}));
    let running = app.call("sessions.watch", json!({}));
    assert_eq!(running, json!({"sessions": []}));

    let (handle, id) = app.join(&home, None);
    assert_eq!(home.host().session.as_str(), id);
    eventually("somebody shows it", || home.host().surfaces == 1);
    app.ask(&handle, "send", json!({"text": "say something"}));
    app.event(&handle, "model.response", "The first answer.");
    let changed = app.told("sessions.changed");
    assert_eq!(changed["changed"][0]["id"], id.as_str(), "{changed}");
    assert_eq!(changed["removed"], json!([]));
    eventually("it is idle", || home.host().state == HostState::Idle);
    let listed = app.call("sessions.list", json!({"cwd": home.path()}));
    let row = &listed["sessions"][0];
    assert_eq!(row["id"], id.as_str(), "{listed}");
    assert_eq!(row["title"], "say something");
    assert_eq!(row["running"]["state"], "idle", "{listed}");

    assert_eq!(
        app.call("sessions.close", json!({"handle": handle})),
        json!({})
    );
    let error = app.refused("session.send", within(&handle, json!({"text": "again"})));
    assert_eq!(error["data"]["code"], "not_open", "{error}");
    eventually("nobody shows it", || home.host().surfaces == 0);

    let (again, same) = app.join(&home, Some(&id));
    assert_ne!(again, handle, "a handle is given once");
    assert_eq!(same, id);
    app.ask(&again, "send", json!({"text": "and again"}));
    app.event(&again, "model.response", "The second answer.");
    app.call("sessions.stop", json!({"id": id}));
    let ended = app.told("sessions.ended");
    assert_eq!(ended, json!({"handle": again, "how": "ended"}));
    app.next("that it runs no longer", |said| {
        (said["params"]["removed"] == json!([id])).then_some(())
    });
    let missing = app.refused("sessions.open", json!({"id": "01JR0000000000000000000000"}));
    assert_eq!(missing["data"]["code"], "not_found", "{missing}");
    app.bye();
    // The process of a session lives a moment longer than its record.
    eventually("nothing is left", || home.nothing_runs());
}

/// An app that draws only what it is told shows what the log says, and what another process
/// reads there.
#[test]
fn an_app_is_given_the_conversation_as_blocks() {
    let home = Home::new();
    let mock = Mock::start(vec![calls("echo hello"), says("The first answer.")]);
    let mut app = App::start(&home, &mock);
    let (handle, id) = app.open(json!({"new": {"cwd": home.path()}}));
    let early = app.refused("session.view.history", within(&handle, json!({})));
    assert_eq!(early["data"]["code"], "invalid", "{early}");
    let empty = app.ask(&handle, "view.open", json!({}));
    assert_eq!(empty["blocks"], json!([]), "{empty}");
    app.ask(&handle, "send", json!({"text": "say something"}));

    let mut shown = BTreeMap::new();
    while !shown
        .values()
        .any(|block: &Value| block["kind"] == "turn_end")
    {
        let (method, change) = app.next("a change", |said| {
            let method = said["method"].as_str()?.strip_prefix("session.view.")?;
            Some((method.to_owned(), said["params"]["params"].clone()))
        });
        let order = |change: &Value| {
            let id = change["id"].as_str().expect("an ID");
            let (seq, place) = id.split_once('.').expect("two numbers");
            let number = |text: &str| text.parse::<u64>().expect("a number");
            (number(seq), number(place))
        };
        match &*method {
            "block" => drop(shown.insert(order(&change), change)),
            "removed" => drop(shown.remove(&order(&change))),
            "text" => {
                let block = shown.get_mut(&order(&change)).expect("it was told of");
                let part = match change["part"].as_str().expect("a part") {
                    "output" => &mut block["output"]["end"],
                    part => &mut block[part],
                };
                let longer = part.as_str().expect("text").to_owned();
                *part = (longer + change["add"].as_str().expect("text")).into();
            }
            _ => {}
        }
    }
    let shown = Value::from_iter(shown.into_values());
    let blocks = shown.as_array().expect("blocks").iter();
    // This folder is no checkout, which a warning says.
    let blocks: Vec<_> = blocks.filter(|block| block["kind"] != "warning").collect();
    let kinds: Vec<_> = blocks.iter().map(|block| &block["kind"]).collect();
    assert_eq!(kinds, ["user", "command", "reply", "turn_end"], "{shown}");
    let command = blocks[1];
    assert_eq!(command["output"]["end"], "hello\n", "{shown}");
    assert_eq!(blocks[2]["markdown"], "The first answer.");

    let page = app.ask(&handle, "view.history", json!({"limit": 1000}));
    assert_eq!(page["blocks"], shown);
    app.call("sessions.stop", json!({"id": id}));
    let stored = app.call("sessions.read", json!({"id": id}));
    assert_eq!(stored["blocks"], shown);
    let around = json!({"id": id, "around": command["id"], "limit": 1});
    let around = app.call("sessions.read", around);
    assert_eq!(around["blocks"], json!([command]));
    app.bye();
}

/// Nothing is answered before the greeting, and nothing after one of another protocol.
#[test]
fn an_app_checks_a_glob_answers_in_words_and_tries_a_failed_turn_again() {
    let home = Home::new();
    let config = r#"{"permissions": {"mode": "manual"}}"#;
    std::fs::write(home.servo().join("config.json"), config).expect("a config");
    let refuses = Reply {
        status: Some(401),
        ..Reply::default()
    };
    let mock = Mock::start(vec![
        calls("touch once"),
        calls("ask-user -c Lint -c Tests 'Which check?'"),
        refuses,
        says("Went on."),
    ]);
    let mut app = App::start(&home, &mock);
    let (handle, id) = app.open(json!({"new": {"cwd": home.path()}}));
    app.ask(&handle, "view.open", json!({}));
    app.ask(&handle, "send", json!({"text": "change it"}));
    let block = |app: &App, kind: &str| {
        app.next(kind, |said| {
            let block = &said["params"]["params"];
            let is_it = said["method"] == "session.view.block" && block["kind"] == kind;
            is_it.then(|| block.clone())
        })
    };

    let asked = block(&app, "permission")["permission_id"].clone();
    let mut check = |glob: &str| {
        let params = json!({"permission_id": asked, "item": 0, "glob": glob});
        app.ask(&handle, "permission.covers", params)
    };
    assert_eq!(check("touch *"), json!({"covers": true}));
    assert_eq!(check("touch twice"), json!({"covers": false}));
    let empty = check(" ");
    assert!(empty["problem"].is_string(), "{empty}");
    app.ask(
        &handle,
        "answer",
        json!({"permission_id": asked, "answer": "once"}),
    );

    let question = block(&app, "question");
    assert_eq!(question["own_words"], true, "{question}");
    let reply = json!({"answered_choices": {"choices": [], "context": "neither"}});
    let answer = json!({"question_id": question["question_id"], "reply": reply});
    app.ask(&handle, "answer", answer);

    let failure = block(&app, "failure");
    assert_eq!(failure["cause"], "invalid_key", "{failure}");
    assert!(failure["provider"].is_string() && failure["model"].is_string());
    let heard = mock.requests()[2].to_string();
    assert!(heard.contains("In the user's own words:"), "{heard}");
    block(&app, "turn_end");
    app.call("sessions.stop", json!({"id": id}));

    let (again, _) = app.join(&home, Some(&id));
    app.ask(&again, "turn.retry", json!({}));
    app.event(&again, "model.response", "Went on.");
    let sent = mock.requests()[3].to_string();
    assert_eq!(sent.matches("change it").count(), 1, "{sent}");
    app.event(&again, "turn.finished", "completed");
    let error = app.refused("session.turn.retry", within(&again, json!({})));
    assert_eq!(error["data"]["code"], "not_available", "{error}");
    app.bye();
    home.stop_all();
}

/// An app is given all questions of a call in one block, and answers them in one reply.
#[test]
fn an_app_answers_several_questions_and_one_that_waits() {
    let several = "ask-user -t Storage -c Postgres -r SQLite 'Which database?' \
                   --and -t Migration -c Now -c Later 'When do old rows move?' \
                   --and -t Naming 'What is the table called?'";
    let later = "ask-user --later -t Naming -c rows -c lines 'What is the table called?'";
    let home = Home::new();
    let replies = vec![calls(several), calls(later), says("On."), says("Done.")];
    let mock = Mock::start(replies);
    let mut app = App::start(&home, &mock);
    let (handle, _) = app.open(json!({"new": {"cwd": home.path()}}));
    app.ask(&handle, "view.open", json!({}));
    app.ask(&handle, "send", json!({"text": "design it"}));
    let block = |app: &App, kind: &str| {
        app.next(kind, |said| {
            let block = &said["params"]["params"];
            let is_it = said["method"] == "session.view.block" && block["kind"] == kind;
            is_it.then(|| block.clone())
        })
    };
    let asked = block(&app, "question");
    assert_eq!(asked["steps"][0]["title"], "Storage", "{asked}");
    assert_eq!(asked["steps"][0]["recommended"], 1, "{asked}");
    let id = &asked["question_id"];
    let one = json!({"answered_choices": {"choices": ["SQLite"]}});
    let steps = json!({"answered_steps": [one, null, {"answered": "rows"}]});
    app.ask(
        &handle,
        "answer",
        json!({"question_id": id, "reply": steps}),
    );
    let waits = app.next("a question that waits", |said| {
        let block = &said["params"]["params"];
        (block["kind"] == "question" && block["later"] == true).then(|| block.clone())
    });
    let told = mock.requests()[1].to_string();
    let answers = r"[Storage]\nSQLite\n\n[Migration]\n(not answered)\n\n[Naming]\nrows";
    assert!(told.contains(answers), "{told}");

    block(&app, "turn_end");
    let reply = json!({"answered_choices": {"choices": ["lines"]}});
    let id = &waits["question_id"];
    app.ask(
        &handle,
        "answer",
        json!({"question_id": id, "reply": reply}),
    );
    block(&app, "turn_end");
    let told = mock.requests()[3].to_string();
    assert!(told.contains("lines"), "{told}");
    app.bye();
    home.stop_all();
}

#[test]
fn an_app_reads_all_that_a_command_printed() {
    let home = Home::new();
    let prints = "seq 1 20000; printf 'the \\033[1mend\\033[0m'";
    let mock = Mock::start(vec![calls(prints), says("That was long.")]);
    let mut app = App::start(&home, &mock);
    let (handle, id) = app.open(json!({"new": {"cwd": home.path()}}));
    app.ask(&handle, "view.open", json!({}));
    let message = json!({"text": "count", "send_id": "mine-1"});
    let sent = app.ask(&handle, "send", message.clone());
    assert_eq!(app.ask(&handle, "send", message), sent, "it is sent once");
    app.next("the end of the turn", |said| {
        (said["params"]["params"]["kind"] == "turn_end").then_some(())
    });
    let page = app.ask(&handle, "view.history", json!({}));
    let blocks = page["blocks"].as_array().expect("blocks");
    let of = |kind: &str| -> Vec<&Value> {
        blocks
            .iter()
            .filter(|block| block["kind"] == kind)
            .collect()
    };
    assert_eq!(of("user").len(), 1, "{page}");
    assert_eq!(of("user")[0]["queue_id"], "mine-1", "{page}");
    let output = &of("command")[0]["output"];
    assert_eq!(output["more"], true, "{output}");

    let (mut all, mut offset, mut parts) = (String::new(), json!(0), 0);
    while !offset.is_null() {
        let asked = json!({"seq": output["saved"], "offset": offset, "limit": 50_000});
        let part = app.ask(&handle, "output.read", asked);
        assert_eq!(part["bytes"], output["bytes"], "{output}");
        all.push_str(part["text"].as_str().expect("text"));
        offset = part["next"].clone();
        parts += 1;
    }
    let numbers: String = (1..=20_000).map(|n| format!("{n}\n")).collect();
    assert!(all == numbers + "the end", "{} bytes", all.len());
    assert_eq!(parts, 3);
    let none = app.refused("session.output.read", within(&handle, json!({"seq": 1})));
    assert_eq!(none["data"]["code"], "invalid", "{none}");
    app.call("sessions.stop", json!({"id": id}));
    app.bye();
}

/// The app shows it beside the command, in a session that runs and in one it only looks at.
#[test]
fn an_app_reads_what_a_command_changed_with_and_without_the_session() {
    let home = Home::new();
    let repo = home.path().join("repo");
    std::fs::create_dir(&repo).expect("a folder");
    servo_agent_e2e::common::agents::git(&repo, &["init", "--quiet"]);
    let mock = Mock::start(vec![
        calls("printf 'one\\ntwo\\n' > new.txt"),
        says("Done."),
    ]);
    let mut app = App::start(&home, &mock);
    let new = json!({"cwd": repo});
    let asked = app.call("sessions.open", json!({"new": new}));
    let trust = json!({"accept": true, "digest": asked["needs"]["digest"]});
    let (handle, id) = app.open(json!({"new": new, "answers": {"trust": trust}}));
    app.ask(&handle, "view.open", json!({}));
    app.ask(&handle, "send", json!({"text": "write it"}));
    let call = app.next("the end of the command", |said| {
        let block = &said["params"]["params"];
        let is_over = block["kind"] == "command" && block["state"] == "done";
        is_over.then(|| block["call_id"].clone())
    });
    // At once, when the files are still being kept.
    let found = app.ask(
        &handle,
        "changes.commands",
        json!({"calls": [&call, "gone"]}),
    );
    let set = &found["sets"][0];
    assert_eq!(found["sets"].as_array().map(Vec::len), Some(1), "{found}");
    assert_eq!(set["view"], json!({"kind": "command", "call": &call}));
    assert_eq!(set["files"][0]["path"], "new.txt", "{found}");
    assert_eq!(set["files"][0]["counts"]["added"], 2, "{found}");
    let lines = app.ask(&handle, "changes.file", json!({"set": set}));
    app.next("the end of the turn", |said| {
        (said["params"]["params"]["kind"] == "turn_end").then_some(())
    });
    app.call("sessions.stop", json!({"id": id}));

    let stored = app.call("sessions.changes", json!({"id": id, "calls": [&call]}));
    assert_eq!(stored, found);
    let file = json!({"id": id, "file": &set["files"][0]});
    assert_eq!(app.call("sessions.file_changes", file), lines);
    assert_eq!(lines["hunks"][0]["lines"][1]["text"], "two", "{lines}");
    app.bye();
}

/// The log of an agent is not the session's, so the same number is another event there.
#[test]
fn an_app_reads_all_that_a_command_of_an_agent_printed() {
    let home = Home::new();
    let mock = Mock::start(vec![
        to("lead it", calls("agent start 'count for me'")),
        to("count for me", calls("seq 1 20000")),
        Reply {
            delay_ms: 2_000,
            ..to("count for me", says("counted"))
        },
        to("lead it", says("it is on its way")),
        to("lead it", says("all is counted")),
    ]);
    let mut app = App::start(&home, &mock);
    let (handle, id) = app.open(json!({"new": {"cwd": home.path()}}));
    app.ask(&handle, "view.open", json!({}));
    app.ask(&handle, "send", json!({"text": "lead it"}));
    let agents = |said: &Value| said["params"]["params"]["agents"]["list"][0]["state"].clone();
    app.next("the agent", |said| {
        (agents(said) == "running").then_some(())
    });

    app.ask(&handle, "view.open", json!({"agent": "1"}));
    // It can have ended before the agent was opened.
    let mut output = Value::Null;
    eventually("its command has ended", || {
        let page = app.ask(&handle, "view.history", json!({"agent": "1"}));
        let blocks = page["blocks"].as_array().expect("blocks");
        let saved = |it: &&Value| it["output"]["saved"].is_u64();
        output = blocks
            .iter()
            .find(saved)
            .map_or(Value::Null, |it| it["output"].clone());
        !output.is_null()
    });
    let numbers: String = (1..=20_000).map(|n| format!("{n}\n")).collect();
    let read_all = |app: &mut App| {
        let (mut all, mut offset) = (String::new(), json!(0));
        while !offset.is_null() {
            let asked = json!({"agent": "1", "seq": output["saved"], "offset": offset});
            let part = app.ask(&handle, "output.read", asked);
            all.push_str(part["text"].as_str().expect("text"));
            offset = part["next"].clone();
        }
        all
    };
    assert!(read_all(&mut app) == numbers, "while it works");
    app.next("its end", |said| {
        (said["method"] == "session.agent.closed").then_some(())
    });
    assert!(read_all(&mut app) == numbers, "after it ended");
    app.call("sessions.stop", json!({"id": id}));
    app.bye();
}

#[test]
fn an_app_says_hello_first_and_speaks_the_same_protocol() {
    let home = Home::new();
    let mock = Mock::start(Vec::new());
    let mut app = App::bare(&home, &mock);
    let early = app.refused("sessions.list", json!({}));
    assert_eq!(early["code"], -32010, "{early}");
    let client = json!({"name": "test", "version": "0"});
    let welcome = app.call("hello", json!({"protocol": 8, "client": client}));
    assert_eq!(welcome["protocol"], 1);
    assert_eq!(welcome["home"], json!(home.servo()));
    let late = app.refused("sessions.list", json!({}));
    assert_eq!(late["code"], -32010, "{late}");

    let mut other = App::start(&home, &mock);
    let twice = other.refused("hello", json!({"protocol": 1, "client": client}));
    assert_eq!(twice["code"], -32010, "{twice}");
    let unknown = other.refused("sessions.dance", json!({}));
    assert_eq!(unknown["code"], -32601, "{unknown}");
    let wrong = other.refused("sessions.close", json!({}));
    assert_eq!(wrong["code"], -32602, "{wrong}");
    other.write("this is not JSON");
    assert_eq!(other.exits(), 2);
}

#[test]
fn an_agent_cannot_start_it() {
    let home = Home::new();
    let mock = Mock::start(Vec::new());
    let ran = harness::command_for("servo-fixture", home.path(), &mock.base_url())
        .env("SERVO_BASH", "1")
        .arg("rpc")
        .output()
        .expect("it runs");
    assert_eq!(ran.status.code(), Some(2), "{ran:?}");
    let said = String::from_utf8_lossy(&ran.stderr);
    assert!(said.contains("servo rpc is not available"), "{said}");
}

/// What the app was doing in a turn goes on when it says goodbye, and ends as the config says
/// when it is only gone, however it went.
#[test]
fn an_app_that_goes_leaves_its_sessions_and_one_that_is_lost_loses_them() {
    enum Goes {
        Bye,
        Closed,
        Killed,
    }
    for (goes, stays) in [
        (Goes::Bye, true),
        (Goes::Closed, false),
        (Goes::Killed, false),
    ] {
        let home = Home::new();
        let config = json!({"session": {"on_disconnect": "stop"}});
        std::fs::write(home.servo().join("config.json"), config.to_string()).expect("a config");
        let (reply, last) = slowly();
        let mock = Mock::start(vec![reply]);
        let mut app = App::start(&home, &mock);
        let (handle, id) = app.join(&home, None);
        app.ask(&handle, "send", json!({"text": "say much"}));
        eventually("it is at work", || home.host().state == HostState::Working);
        let host = home.host();
        match goes {
            Goes::Bye => app.bye(),
            Goes::Closed => {
                app.input.take();
                assert_eq!(app.exits(), 0);
            }
            Goes::Killed => app.process.kill().expect("it is killed"),
        }
        match stays {
            true => eventually("it is done", || home.host().state == HostState::Idle),
            false => eventually("it ended", || !runs(host.pid)),
        }
        let log = home.servo().join("sessions").join(&id).join("events.jsonl");
        let log = std::fs::read_to_string(log).expect("a log");
        assert_eq!(log.contains(&last), stays, "{log}");
        home.stop_all();
    }
}

/// Two apps and a terminal have one session, and each sees what the others send.
#[test]
fn two_apps_and_a_terminal_share_a_session() {
    let home = Home::new();
    let mock = Mock::start(vec![says("The first answer."), says("The second answer.")]);
    let mut one = App::start(&home, &mock);
    let mut other = App::start(&home, &mock);
    let (first, id) = one.join(&home, None);
    one.ask(&first, "send", json!({"text": "from the one"}));
    one.event(&first, "model.response", "The first answer.");
    let (second, _) = other.join(&home, Some(&id));
    let program = harness::binary("servo-fixture");
    let args = ["session", "resume", &id];
    let mut terminal = Terminal::of(&program, home.path(), &mock, &args, |_| {});
    terminal.wait_for("The first answer.");
    terminal.wait_until_ready();
    eventually("all three are counted", || home.host().surfaces == 3);

    terminal.type_at("from the terminal\r");
    one.event(&first, "user.message", "from the terminal");
    other.event(&second, "model.response", "The second answer.");
    // A look at it from a notification counts for nobody.
    let (look, _) = other.open(json!({"id": id, "as": "preview"}));
    other.ask(&look, "open", json!({}));
    assert_eq!(home.host().surfaces, 3);
    terminal.wait_until_idle();
    terminal.type_at("/quit\r");
    assert_eq!(terminal.wait_for_exit(), 0, "{}", terminal.last_words());
    one.bye();
    eventually("one is left", || home.host().surfaces == 1);
    other.bye();
    home.stop_all();
}

/// A host that is killed is told of, with the calls that waited for it.
#[test]
fn a_host_that_crashes_is_told_of() {
    let home = Home::new();
    let mock = Mock::start(vec![calls("sleep 60")]);
    let mut app = App::start(&home, &mock);
    let (handle, id) = app.join(&home, None);
    let shell = json!({"command": "sleep 60"});
    app.ask(&handle, "shell", shell);
    signal(home.host().pid, "KILL");
    let ended = app.told("sessions.ended");
    assert_eq!(ended, json!({"handle": handle, "how": "crashed"}));
    let error = app.refused("session.interrupt", within(&handle, json!({})));
    assert_eq!(error["data"]["code"], "not_open", "{error}");
    let (_, again) = app.open(json!({"id": id}));
    assert_eq!(again, id);
    app.bye();
    home.stop_all();
}

/// A project that brings config is asked about, once more when it changes meanwhile, and
/// opens as the owner replied.
#[test]
fn a_project_is_asked_about_before_its_session_opens() {
    let home = Home::new();
    let mock = Mock::start(Vec::new());
    let project = home.path().join("project");
    std::fs::create_dir_all(project.join(".git")).expect("a repository");
    let config = |command: &str| {
        let hooks = json!({"hooks": {"handlers": [
            {"event": "session_start", "type": "command", "command": command}
        ]}});
        std::fs::write(project.join(".servo.json"), hooks.to_string()).expect("a config");
    };
    config("/bin/true");
    let mut app = App::start(&home, &mock);
    let new = json!({"cwd": project});
    let asked = app.call("sessions.open", json!({"new": new}));
    let need = &asked["needs"];
    assert_eq!(need["kind"], "trust", "{asked}");
    let root = project.canonicalize().expect("a folder");
    assert_eq!(need["root"], json!(root), "{asked}");
    assert_eq!(need["files"], json!([".servo.json"]), "{asked}");
    assert!(need["keys"].to_string().contains("hooks"), "{asked}");
    assert_eq!(need["opens_without"], false);
    assert!(home.hosts().is_empty(), "nothing is started for a question");

    let reply = |accept: bool, need: &Value| {
        let trust = json!({"accept": accept, "digest": need["digest"]});
        json!({"new": new, "answers": {"trust": trust}})
    };
    config("/bin/ls");
    let again = app.call("sessions.open", reply(true, need));
    let changed = &again["needs"];
    assert_ne!(changed["digest"], need["digest"], "{again}");
    let declined = app.refused("sessions.open", reply(false, changed));
    assert!(declined.to_string().contains("not trusted"), "{declined}");
    let opened = app.call("sessions.open", reply(true, changed));
    assert_eq!(opened["opened"]["handle"], "s1", "{opened}");
    let (second, _) = app.open(json!({"new": new}));
    assert_eq!(second, "s2", "it is asked once");
    app.bye();
    home.stop_all();
}

/// Declining opens the session without the project's config when the owner's own says so.
#[test]
fn a_project_that_is_declined_can_open_without_its_config() {
    let home = Home::new();
    let mock = Mock::start(Vec::new());
    let config = json!({"trust": {"deny_behavior": "no_config"}});
    std::fs::write(home.servo().join("config.json"), config.to_string()).expect("a config");
    let project = home.path().join("project");
    std::fs::create_dir_all(project.join(".git")).expect("a repository");
    let theirs = json!({"model": {"default": "openai/other"}});
    std::fs::write(project.join(".servo.json"), theirs.to_string()).expect("a config");
    let mut app = App::start(&home, &mock);
    let new = json!({"cwd": project});
    let asked = app.call("sessions.open", json!({"new": new}));
    assert_eq!(asked["needs"]["opens_without"], true, "{asked}");
    let trust = json!({"accept": false, "digest": asked["needs"]["digest"]});
    let opened = app.call(
        "sessions.open",
        json!({"new": new, "answers": {"trust": trust}}),
    );
    let warnings = opened["opened"]["warnings"].to_string();
    assert!(warnings.contains("is not trusted"), "{opened}");
    app.bye();
    home.stop_all();
}

/// A session that a run has is not taken from it.
#[test]
fn a_session_of_another_process_is_not_opened() {
    let home = Home::new();
    let mock = Mock::start(vec![calls("sleep 60")]);
    let mut run = harness::command_for("servo-fixture", home.path(), &mock.base_url())
        .current_dir(home.path())
        .args(["run", "wait"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("it starts");
    let mut app = App::start(&home, &mock);
    let id = loop {
        let listed = app.call("sessions.list", json!({}));
        if let Some(id) = listed["sessions"][0]["id"].as_str() {
            break id.to_owned();
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let opening = app.call("sessions.open", json!({"id": id}));
    assert_eq!(
        opening,
        json!({"needs": {"kind": "locked", "pid": run.id()}})
    );
    signal(run.id(), "KILL");
    run.wait().expect("it ended");
    app.bye();
}

/// A machine that has no model yet is told apart from any other failure.
#[test]
fn without_a_model_the_app_is_told_to_set_one_up() {
    let home = Home::new();
    let mock = Mock::start(Vec::new());
    let mut app = App::of(&home, &mock, |command| {
        command
            .env_remove("SERVO_MODEL")
            .env_remove("SERVO_BASE_URL");
    });
    app.greet();
    let opening = app.call("sessions.open", json!({"new": {"cwd": home.path()}}));
    assert_eq!(opening, json!({"needs": {"kind": "provider"}}));
    app.bye();
}

/// The first message takes the session to a worktree. The handle stays, whoever sent it, and
/// a call that was under way is answered.
#[test]
fn a_session_that_moves_keeps_its_handle() {
    let moving = Moving::new();
    let mock = Mock::start(vec![says("The first answer."), says("The second answer.")]);
    let mut app = App::start(&moving.home, &mock);
    let mut other = App::start(&moving.home, &mock);
    let new = json!({"cwd": moving.project});
    let asked = app.call("sessions.open", json!({"new": new}));
    let trust = json!({"accept": true, "digest": asked["needs"]["digest"]});
    let (handle, id) = app.open(json!({"new": new, "answers": {"trust": trust}}));
    app.ask(&handle, "open", json!({}));
    let (theirs, _) = other.join(&moving.home, Some(&id));

    moving.mark("hold");
    let placed = app.begin("session.place", within(&handle, json!({})));
    eventually("the hook is asked", || moving.is_marked("asked"));
    let meanwhile = app.begin("session.changes.views", within(&handle, json!({})));
    app.answer(meanwhile).expect("the old one answers");
    moving.clear("hold");
    let settled = app.answer(placed).expect("it is settled");
    let now = settled["moved"]["session_id"].clone();
    assert!(now.is_string(), "{settled}");
    for (app, handle) in [(&app, &handle), (&other, &theirs)] {
        let moved = app.told("sessions.moved");
        assert_eq!(moved["handle"], handle.as_str(), "{moved}");
        assert_eq!(moved["id"], now, "{moved}");
        let cwd = moved["cwd"].as_str().expect("a folder");
        assert!(cwd.contains("/worktrees/project/"), "{moved}");
    }
    app.ask(&handle, "open", json!({}));
    app.ask(&handle, "send", json!({"text": "from the one"}));
    app.event(&handle, "model.response", "The first answer.");
    other.ask(&theirs, "open", json!({}));
    other.ask(&theirs, "send", json!({"text": "from the other"}));
    app.event(&handle, "model.response", "The second answer.");
    let host = moving.host_after_it();
    assert_eq!(json!(host.session), now);
    eventually("both are counted", || moving.home.host().surfaces == 2);
    assert_eq!(moving.worktrees(), 1);
    app.bye();
    other.bye();
    moving.home.stop_all();
}

/// A chat needs no answer about trust, reads nothing from its folder, and goes on in a project
/// under the same ID.
#[test]
fn a_chat_has_a_folder_of_its_own_and_can_become_a_project() {
    let home = Home::new();
    std::fs::write(home.servo().join("AGENTS.md"), "Always read: the own file.").expect("written");
    let writes = "echo hello > note.txt; echo 'Never read: in it.' > AGENTS.md; pwd";
    let mock = Mock::start(vec![
        calls(writes),
        says("The first answer."),
        says("The second answer."),
        says("The third answer."),
    ]);
    let mut app = App::start(&home, &mock);
    let both = json!({"new": {"chat": true, "cwd": home.path()}});
    let error = app.refused("sessions.open", both);
    assert_eq!(error["data"]["code"], "invalid", "{error}");
    let (handle, id) = app.open(json!({"new": {"chat": true}}));
    app.ask(&handle, "open", json!({}));
    app.ask(&handle, "send", json!({"text": "say something"}));
    app.event(&handle, "model.response", "The first answer.");
    app.event(&handle, "turn.finished", "completed");
    let folder = home.servo().join("app/chats").join(&id);
    let folder = folder.canonicalize().expect("it is there");
    let shown = mock.requests()[1].to_string();
    assert!(shown.contains(folder.to_str().expect("UTF-8")), "{shown}");
    let note = std::fs::read_to_string(folder.join("note.txt"));
    assert_eq!(note.expect("a file"), "hello\n");

    // Its folder is trusted no more now that a command wrote there.
    app.call("sessions.stop", json!({"id": id}));
    app.told("sessions.ended");
    let (handle, _) = app.join(&home, Some(&id));
    app.ask(&handle, "send", json!({"text": "and again"}));
    app.event(&handle, "model.response", "The second answer.");
    app.event(&handle, "turn.finished", "completed");
    let first = &mock.requests()[2]["messages"][0];
    assert!(!first.to_string().contains("Never read"), "{first}");
    assert!(first.to_string().contains("Always read"), "{first}");
    let row = |app: &mut App, id: &str| {
        let listed = app.call("sessions.list", json!({}));
        let rows = listed["sessions"].as_array().expect("rows").clone();
        let mut rows = rows.into_iter().filter(|row| row["id"] == id);
        rows.next().unwrap_or_else(|| panic!("{listed}"))
    };
    let listed = row(&mut app, &id);
    assert_eq!(
        (&listed["chat"], &listed["source"]),
        (&json!(true), &json!("app"))
    );
    let places = app.call("workspaces.list", json!({}));
    assert_eq!(places["workspaces"], json!([]), "a chat is in no project");

    let forked = app.call("sessions.fork", json!({"id": id}));
    let fork = forked["id"].as_str();
    let fork = fork.unwrap_or_else(|| panic!("{forked}")).to_owned();
    let copy = folder.with_file_name(&fork);
    assert!(copy.join("note.txt").is_file());
    let listed = row(&mut app, &fork);
    assert_eq!(
        (&listed["chat"], &listed["cwd"]),
        (&json!(true), &json!(copy))
    );
    let agreed = app.call("sessions.deletion", json!({"id": fork}));
    app.call("sessions.delete", json!({"agreed": agreed}));
    assert!(!copy.exists(), "its files go with it");

    let mut make = |path: std::path::PathBuf| {
        let asked = json!({"id": id, "path": path, "name": "Notes", "git": true});
        app.begin("sessions.make_project", asked)
    };
    let project = home.path().join("notes");
    let refused = [make(home.servo().join("notes")), make(home.servo())];
    let made = make(project.clone());
    let codes = refused.map(|call| {
        let error = app.answer(call).expect_err("it is refused");
        error["data"]["code"].clone()
    });
    assert_eq!(codes, ["denied", "exists"]);
    app.answer(made).expect("it is made");
    let project = project.canonicalize().expect("it is there");
    let moved = app.told("sessions.moved");
    let expected = json!({"handle": handle, "id": id, "cwd": project});
    assert_eq!(moved, expected);
    assert!(project.join("note.txt").is_file() && project.join(".git").is_dir());
    assert!(!folder.exists());
    app.ask(&handle, "open", json!({}));
    app.ask(&handle, "send", json!({"text": "go on"}));
    app.event(&handle, "model.response", "The third answer.");
    let last = mock.requests()[3].to_string();
    assert!(
        last.contains("Never read: in it."),
        "a project has a say: {last}"
    );
    let listed = row(&mut app, &id);
    assert_eq!(
        (&listed["chat"], &listed["cwd"]),
        (&Value::Null, &json!(project))
    );
    let places = app.call("workspaces.list", json!({}));
    let place = &places["workspaces"][0];
    assert_eq!(
        (&place["name"], &place["trusted"]),
        (&json!("Notes"), &json!(true))
    );
    app.bye();
    home.stop_all();
}

/// What an app says of money and of lines reaches the session and the model.
#[test]
fn an_app_sets_a_budget_and_sends_lines_of_a_file() {
    let home = Home::new();
    std::fs::write(home.path().join("limit.rs"), "one\ntwo\nthree\n").expect("written");
    let mock = Mock::start(vec![says("The first answer.")]);
    let mut app = App::start(&home, &mock);
    let (handle, id) = app.join(&home, None);
    let none = within(&handle, json!({"cost": -1.0}));
    let error = app.refused("session.budget.set", none);
    assert_eq!(error["data"]["code"], "invalid", "{error}");
    let lines = json!([{"path": "limit.rs", "first": 2, "last": 3, "text": "two\nthree"}]);
    app.ask(&handle, "send", json!({"text": "why?", "excerpts": lines}));
    app.event(&handle, "model.response", "The first answer.");
    let heard = mock.requests()[0].to_string();
    assert!(
        heard.contains("limit.rs") && heard.contains("two\\nthree"),
        "{heard}"
    );
    app.call("sessions.stop", json!({"id": id}));
    app.bye();
}

/// 16 calls wait and the 17th is refused, but an interrupt after it is not.
#[test]
fn the_calls_that_wait_have_a_limit_that_an_interrupt_does_not() {
    let home = Home::new();
    let mock = Mock::start(Vec::new());
    let mut app = App::start(&home, &mock);
    let (handle, _) = app.join(&home, None);
    signal(home.host().pid, "STOP");
    let models = |app: &mut App| app.begin("session.changes.views", within(&handle, json!({})));
    let waiting: Vec<u64> = (0..16).map(|_| models(&mut app)).collect();
    let more = models(&mut app);
    let error = app.answer(more).expect_err("one too many");
    assert_eq!(error["data"]["code"], "too_many", "{error}");
    let interrupt = app.begin("session.interrupt", within(&handle, json!({})));
    signal(home.host().pid, "CONT");
    for id in waiting.into_iter().chain([interrupt]) {
        let _ = app.answer(id);
    }
    for (method, instead) in [("leave", "sessions.close"), ("stop", "sessions.stop")] {
        let error = app.refused(&format!("session.{method}"), within(&handle, json!({})));
        assert!(error.to_string().contains(instead), "{error}");
    }
    app.bye();
}

/// A message longer than a line goes in pieces, both ways, and a longer line is refused.
#[test]
fn a_long_message_goes_in_pieces() {
    let home = Home::new();
    let mock = Mock::start(Vec::new());
    let mut app = App::start(&home, &mock);
    let (handle, _) = app.join(&home, None);
    let long = format!("{}the end", "word ".repeat(600_000));
    let id = 1_000;
    let params = within(&handle, json!({"text": long}));
    let call = json!({"jsonrpc": "2.0", "id": id, "method": "session.send", "params": params});
    let call = call.to_string();
    let count = call.len().div_ceil(200_000);
    for (at, piece) in call.as_bytes().chunks(200_000).enumerate() {
        let data = std::str::from_utf8(piece).expect("ASCII");
        let piece = json!({"id": 1, "data": data, "last": at + 1 == count});
        app.write(&json!({"jsonrpc": "2.0", "method": "piece", "params": piece}).to_string());
    }
    app.answer(id).expect("it is taken");
    app.event(&handle, "user.message", "the end");
    app.write(&"x".repeat(1024 * 1024 + 1));
    assert_eq!(app.exits(), 2);
    home.stop_all();
}
