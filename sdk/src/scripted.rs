//! Agents whose `servo` a test plays: it answers every call, and does what its script says once a
//! message is there.

use std::collections::VecDeque;
use std::time::Duration;

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use servo_agent_protocol::connection::{Sent, Spent};
use servo_agent_protocol::rpc::{Need, OpenedSession, Opening, Welcome};
use servo_agent_protocol::{
    AnswerResult, AssistantBlock, FinishReason, Moment, PermissionCause, SpendingEntry,
    SpendingReport, StopKind, StoppedBy,
};
use tokio::io::AsyncWriteExt as _;
use tokio::sync::{Notify, mpsc};

use super::*;

/// What the `servo` of a test does next.
enum Step {
    Says(Value),
    /// Wait until the program said this method, or `""` for an answer of its own.
    Hears(&'static str),
}

/// What a `servo` was told, line by line.
type Told = Arc<std::sync::Mutex<Vec<Value>>>;

/// `agent` with a `servo` that plays one of `scripts` for each message.
fn played(mut agent: Agent, scripts: Vec<Vec<Step>>) -> (Agent, Told) {
    let (mut says, output) = tokio::io::duplex(1 << 20);
    let (out, mut hears) = mpsc::unbounded_channel::<String>();
    let told = Told::default();
    let (program, notes) = (
        Program::connected(output, out, None, None),
        Arc::clone(&told),
    );
    agent.0.running = Arc::new(Mutex::new(Some(program)));
    tokio::spawn(async move {
        let mut scripts = VecDeque::from(scripts);
        let mut steps = VecDeque::new();
        while let Some(line) = hears.recv().await {
            let said: Value = serde_json::from_str(&line).expect("JSON");
            let method = said["method"].as_str().unwrap_or_default().to_owned();
            notes.lock().expect("unlocked").push(said.clone());
            let mut lines = Vec::new();
            if !method.is_empty() {
                let result = result_of(&method);
                lines.push(json!({"jsonrpc": "2.0", "id": said["id"], "result": result}));
            }
            if method == "session.send" {
                steps.extend(scripts.pop_front().expect("a script"));
            }
            if matches!(steps.front(), Some(Step::Hears(wanted)) if *wanted == method) {
                steps.pop_front();
            }
            while let Some(Step::Says(_)) = steps.front() {
                if let Some(Step::Says(line)) = steps.pop_front() {
                    lines.push(line);
                }
            }
            for line in lines {
                let line = format!("{line}\n");
                // Nobody reads any more once the test is over.
                let _ = says.write_all(line.as_bytes()).await;
            }
        }
    });
    (agent, told)
}

fn result_of(method: &str) -> Value {
    match method {
        "sessions.open" => {
            let opened = OpenedSession::new("1", SessionId::new("s1"));
            json!(Opening::Opened(opened))
        }
        "session.open" => json!(Moment::default()),
        "session.send" => json!(Sent::new("t1".into())),
        "session.spending" => {
            let mut entry = SpendingEntry::new(SessionId::new("s1"), "mock/one").with_requests(3);
            entry.usage.output_tokens = 5;
            let mut report = SpendingReport::default();
            report.entries = vec![entry];
            json!(Spent::new(Some(report)))
        }
        _ => json!({}),
    }
}

fn event(mut payload: Value) -> Step {
    payload["seq"] = json!(1);
    payload["ts"] = json!("2027-01-01T00:00:00Z");
    let item = json!({"type": "event", "event": payload});
    let read: servo_agent_protocol::StreamItem =
        serde_json::from_value(item.clone()).expect("an event");
    drop(read);
    within("session.event", None, &item)
}

fn within(method: &str, id: Option<u64>, params: &Value) -> Step {
    let mut said = json!({
        "jsonrpc": "2.0",
        "method": method,
        "params": {"handle": "1", "params": params},
    });
    if let Some(id) = id {
        said["id"] = json!(id);
    }
    Step::Says(said)
}

fn runs(call: u64, command: &str, arguments: &Value) -> Step {
    let asked = json!({"call": call, "command": command, "arguments": arguments});
    within("session.command.run", Some(call), &asked)
}

fn replies(text: &str) -> Step {
    event(json!({
        "type": "model.response",
        "req_id": "r1",
        "msg_id": "m1",
        "blocks": [AssistantBlock::text(text)],
        "finish_reason": FinishReason::STOP,
        "usage": {"input_tokens": 1, "output_tokens": 1},
        "latency_ms": 1,
        "interrupted": false,
    }))
}

fn ends(reason: &str, by: Option<StoppedBy>, result: Option<AnswerResult>) -> Step {
    event(json!({
        "type": "run.ended",
        "reason": reason,
        "stopped_by": by,
        "result": result,
    }))
}

fn done() -> Step {
    ends("completed", None, None)
}

fn shop() -> Agent {
    Agent::new("shop")
        .model("mock/one")
        .instructions("You help.")
        .api_key("secret")
}

async fn soon<T>(work: impl IntoFuture<Output = T>) -> T {
    let done = tokio::time::timeout(Duration::from_secs(20), work).await;
    done.expect("it takes too long")
}

/// The answers that the program gave, without what asked for them.
fn answers(told: &Told) -> Vec<Value> {
    let told = told.lock().expect("unlocked");
    let answers = told.iter().filter(|said| said.get("method").is_none());
    answers.cloned().collect()
}

/// The last answer to a question of the session.
fn answer_to_a_question(told: &Told) -> Value {
    let told = told.lock().expect("unlocked");
    let said = told.iter().rfind(|said| said["method"] == "session.answer");
    said.expect("an answer")["params"]["params"].clone()
}

#[derive(Debug, PartialEq, Deserialize, JsonSchema)]
struct Mood {
    happy: bool,
}

#[tokio::test]
async fn a_run_says_what_happens_and_then_its_answer() {
    let delta = |text: Option<&str>, reasoning: Option<&str>| {
        event(json!({"type": "model.delta", "req_id": "r1", "text": text, "reasoning": reasoning}))
    };
    let finished = json!({
        "type": "tool.finished", "call_id": "c1", "exit_code": 3, "timed_out": false,
        "interrupted": false, "duration_ms": 1, "output_inline": "a file", "output_bytes": 6,
        "output_lines": 1, "binary": false, "shell_reset": false,
    });
    let retry = json!({
        "type": "model.retry", "req_id": "r1", "attempt": 1, "error_kind": "rate_limit",
        "retry_in_ms": 1,
    });
    let started = json!({
        "type": "tool.started", "call_id": "c1", "description": "look", "command": "ls",
        "timeout_s": 9,
    });
    let script = vec![
        delta(None, Some("hm")),
        delta(Some("He"), None),
        event(retry),
        event(started),
        event(finished),
        replies("Hello."),
        done(),
    ];
    let (agent, told) = played(shop(), vec![script]);
    let mut run = soon(agent.stream("hi")).await.expect("it starts");
    let mut events = Vec::new();
    while let Some(event) = soon(run.next()).await {
        events.push(event);
    }
    assert_eq!(
        events,
        [
            Event::Thinking("hm".to_owned()),
            Event::Text("He".to_owned()),
            Event::Again,
            Event::Command {
                line: "ls".to_owned(),
                about: "look".to_owned()
            },
            Event::Output {
                text: "a file".to_owned(),
                exit_code: Some(3)
            },
        ]
    );
    let answer = soon(run.result()).await.expect("an answer");
    assert_eq!(answer.to_string(), "Hello.");
    let opened = told.lock().expect("unlocked")[0].clone();
    assert_eq!(opened["params"]["agent"]["model"], "mock/one");
}

#[tokio::test]
async fn why_there_is_no_answer_is_an_error_of_its_kind() {
    let error = json!({
        "type": "model.error", "req_id": "r1", "error_kind": "auth", "message": "no such key",
    });
    let limit = StopKind::new(StopKind::LIMIT);
    let stopped = |kind: Option<StopKind>| {
        let mut by = StoppedBy::new("budgeting".to_owned(), "3 requests".to_owned());
        by.kind = kind;
        Some(by)
    };
    let scripts = vec![
        vec![ends("error", stopped(Some(limit)), None)],
        vec![ends("error", stopped(None), None)],
        vec![ends("interrupted", None, None)],
        vec![event(error), ends("error", None, None)],
        vec![ends("error", None, None)],
    ];
    let (agent, _) = played(shop(), scripts);
    let session = soon(agent.session()).await.expect("it opens");
    assert_eq!(session.id().as_str(), "s1");
    for wanted in [
        Error::Limit("3 requests".to_owned()),
        Error::Failed("3 requests".to_owned()),
        Error::Interrupted,
        Error::Failed("no such key".to_owned()),
        Error::Failed("the model gave no answer".to_owned()),
    ] {
        let ended = soon(session.run("go")).await;
        assert_eq!(ended.expect_err("no answer"), wanted);
    }
    soon(session.interrupt()).await.expect("it is there");
    soon(session.close()).await.expect("it ends");
}

#[tokio::test]
async fn an_answer_in_a_shape_is_read_or_refused_with_why() {
    let fits = AnswerResult::fits(json!({"happy": true}));
    let other = AnswerResult::fits(json!({"happy": "very"}));
    let bad = AnswerResult::misfit(vec![AnswerError::new("", "no object")], "so so");
    let scripts = [Some(fits), Some(other), Some(bad), None]
        .into_iter()
        .map(|result| vec![replies("a mood"), ends("completed", None, result)]);
    let (agent, told) = played(shop(), scripts.collect());
    let session = soon(agent.session()).await.expect("it opens");
    let mood = soon(session.run_as::<Mood>("how?")).await;
    assert_eq!(mood.expect("a mood").output, Mood { happy: true });
    for wanted in ["a mood", "so so"] {
        let error = soon(session.run_as::<Mood>("how?")).await;
        let error = error.expect_err("it does not fit");
        assert!(
            matches!(&error, Error::Misfit { answer, errors } if answer == wanted && errors.len() == 1),
            "{error:?}"
        );
    }
    let unchecked = soon(session.run_as::<Mood>("how?")).await;
    assert!(matches!(unchecked, Err(Error::Failed(_))));
    let told = told.lock().expect("unlocked");
    let sent = told.iter().find(|said| said["method"] == "session.send");
    let schema = &sent.expect("a message")["params"]["params"]["terms"]["output_schema"];
    assert_eq!(schema["required"], json!(["happy"]));
}

#[tokio::test]
async fn tools_run_here_with_the_context_and_stop_when_they_are_cancelled() {
    let waits = Arc::new(Notify::new());
    let stopped = Arc::clone(&waits);
    let agent = shop()
        .tool(Tool::new(
            "whose",
            "Say who.",
            |(): (), call: Call| async move { call.context::<u32>().map(|id| *id).ok_or("nobody") },
        ))
        .tool(Tool::new("hold", "Wait.", move |(): (), call: Call| {
            let stopped = Arc::clone(&stopped);
            async move {
                call.cancelled().await;
                stopped.notify_one();
                Ok::<_, String>("stopped")
            }
        }));
    let script = vec![
        runs(1, "whose", &json!({})),
        Step::Hears(""),
        runs(2, "hold", &json!({})),
        within("session.command.cancel", None, &json!({"call": 2})),
        Step::Hears(""),
        replies("ok"),
        done(),
    ];
    let (agent, told) = played(agent, vec![script]);
    let session = soon(agent.session().context(7_u32))
        .await
        .expect("it opens");
    soon(session.run("go")).await.expect("an answer");
    soon(waits.notified()).await;
    let answers = answers(&told);
    assert_eq!(answers[0]["result"]["text"], "7");
    assert_eq!(answers[1]["id"], 2);
}

fn asks_permission() -> Step {
    event(json!({
        "type": "permission.requested",
        "permission_id": "p1",
        "line": "refund --id 7",
        "items": [{
            "kind": "command",
            "verdict": "ask",
            "cause": PermissionCause::start("Run it?", vec!["id: 7".to_owned()]),
        }],
    }))
}

fn asks_question(question: &str, steps: &Value) -> Step {
    event(json!({
        "type": "question.requested",
        "question_id": "q1",
        "call_id": "c1",
        "question": question,
        "choices": ["red", "blue"],
        "steps": steps,
    }))
}

#[tokio::test]
async fn whoever_has_a_handler_is_asked_and_everything_else_is_refused() {
    let hears = || Step::Hears("session.answer");
    let script = |asks: Step| vec![asks, hears(), replies("ok"), done()];
    let grant = json!({
        "type": "grant.requested", "grant_id": "g1",
        "request": {"type": "listen", "ports": [80], "command": "serve"},
    });
    let steps = json!([
        {"title": "a", "question": "first?", "choices": ["red", "blue"]},
        {"title": "b", "question": "second?"},
    ]);
    let all = || {
        vec![
            script(asks_permission()),
            script(asks_question("color?", &json!([]))),
            script(asks_question("", &steps)),
            script(event(grant.clone())),
        ]
    };
    let handled = shop()
        .on_permission(|asked| async move {
            assert_eq!(asked.about, ["id: 7"]);
            assert_eq!(asked.context::<u32>().as_deref(), Some(&7));
            assert!(format!("{asked:?}").contains("refund"));
            match asked.line.contains('7') {
                true => Decision::deny("not seven"),
                false => Decision::Allow,
            }
        })
        .on_question(|asked| async move {
            assert_eq!(asked.context::<u32>().as_deref(), Some(&7));
            assert!(format!("{asked:?}").contains('?'));
            match asked.text.as_str() {
                "second?" => Reply::declined(),
                _ => Reply::text("red"),
            }
        });
    for (agent, wanted) in [
        (handled, ["not seven", "red", "red", "deny"]),
        (shop(), ["deny", "unavailable", "unavailable", "deny"]),
    ] {
        let (agent, told) = played(agent, all());
        let session = soon(agent.session().context(7_u32))
            .await
            .expect("it opens");
        for wanted in wanted {
            soon(session.run("go")).await.expect("an answer");
            let answer = answer_to_a_question(&told).to_string();
            assert!(answer.contains(wanted), "{wanted}: {answer}");
        }
    }
}

#[tokio::test]
async fn a_handler_is_dropped_with_its_question_and_one_that_panics_says_no() {
    struct Gone(Arc<Notify>);
    impl Drop for Gone {
        fn drop(&mut self) {
            self.0.notify_one();
        }
    }
    let gone = Arc::new(Notify::new());
    let notes = Arc::clone(&gone);
    let began = Arc::new(Notify::new());
    let begins = Arc::clone(&began);
    let agent = shop()
        .on_question(move |_| {
            let guard = Gone(Arc::clone(&notes));
            begins.notify_one();
            async move {
                let _guard = guard;
                std::future::pending().await
            }
        })
        .on_permission(|_| async { panic!("as it may") });
    let resolved = json!({
        "type": "question.resolved", "question_id": "q1", "outcome": "cancelled",
    });
    let scripts = vec![
        vec![
            asks_question("color?", &json!([])),
            Step::Hears("session.interrupt"),
            event(resolved),
            replies("ok"),
            done(),
        ],
        vec![
            asks_permission(),
            Step::Hears("session.answer"),
            replies("ok"),
            done(),
        ],
    ];
    let (agent, told) = played(agent, scripts);
    let session = soon(agent.session()).await.expect("it opens");
    let run = soon(session.stream("go")).await.expect("it starts");
    soon(began.notified()).await;
    // Here it only tells the script to go on.
    run.interrupt();
    soon(run.result()).await.expect("an answer");
    soon(gone.notified()).await;
    soon(session.run("go")).await.expect("an answer");
    assert!(answer_to_a_question(&told).to_string().contains("deny"));
}

#[tokio::test]
async fn a_run_that_is_dropped_is_interrupted_and_the_next_waits_for_its_end() {
    let scripts = vec![
        vec![
            Step::Hears("session.interrupt"),
            ends("interrupted", None, None),
        ],
        vec![replies("second"), done()],
    ];
    let (agent, told) = played(shop(), scripts);
    let session = soon(agent.session()).await.expect("it opens");
    drop(soon(session.stream("one")).await.expect("it starts"));
    let answer = soon(session.run("two")).await.expect("an answer");
    assert_eq!(answer.output, "second");
    let told = told.lock().expect("unlocked");
    let count = |method: &str| told.iter().filter(|it| it["method"] == method).count();
    assert_eq!((count("session.send"), count("session.interrupt")), (2, 1));
}

#[tokio::test]
async fn a_session_that_ends_by_itself_says_why() {
    let ended = json!({
        "jsonrpc": "2.0",
        "method": "sessions.ended",
        "params": {
            "handle": "1",
            "how": "crashed",
            "problem": {"message": "the host is gone", "hint": ""},
        },
    });
    let (agent, _) = played(shop(), vec![vec![Step::Says(ended)]]);
    let session = soon(agent.session()).await.expect("it opens");
    let error = soon(session.run("go")).await.expect_err("it is gone");
    assert!(
        matches!(&error, Error::Gone(why) if why.contains("the host is gone")),
        "{error:?}"
    );
    assert!(matches!(soon(session.run("go")).await, Err(Error::Gone(_))));
}

#[tokio::test]
async fn hooks_answer_what_servo_asks_and_know_how_a_run_ended() {
    let ended = Arc::new(std::sync::Mutex::new(Vec::new()));
    let notes = Arc::clone(&ended);
    let hooks = Hooks::new()
        .tool_before(|at| async move {
            assert!(at.subagent && at.context::<u32>().is_some(), "{at:?}");
            match at.line.as_str() {
                "ls" => Before::Continue,
                "cat" => Before::change("cat -n"),
                _ => Before::deny("not that"),
            }
        })
        .tool_after(|at| async move {
            assert_eq!((at.line.as_str(), at.exit_code), ("ls", Some(0)));
            (at.text != "fine").then(|| "gone".to_owned())
        })
        .model_before(|at| async move {
            match at.messages {
                1 => Ok(()),
                2 => Err("enough".to_owned()),
                _ => panic!("as it may"),
            }
        })
        .run_end(move |at| {
            notes.lock().expect("unlocked").push((at.output, at.usage));
            async {}
        });
    assert!(format!("{hooks:?}").contains("run_end: true"));
    let asks = |call: u64, at: Value| {
        let asked = json!({"call": call, "subagent": true, "at": at});
        let asks = within("session.hook.run", Some(call), &asked);
        [asks, Step::Hears("")]
    };
    let before = |line: &str| json!({"point": "tool_before", "line": line, "about": ""});
    let after =
        |text: &str| json!({"point": "tool_after", "line": "ls", "text": text, "exit_code": 0});
    let model =
        |messages: u64| json!({"point": "model_before", "model": "a/b", "messages": messages});
    let all = [
        before("ls"),
        before("cat"),
        before("rm"),
        after("fine"),
        after("secret"),
        model(1),
        model(2),
        model(3),
    ];
    let mut script: Vec<Step> = (1..)
        .zip(all)
        .flat_map(|(call, at)| asks(call, at))
        .collect();
    script.extend([replies("ok"), done()]);
    let scripts = vec![script, vec![ends("interrupted", None, None)]];
    let (agent, told) = played(shop().hooks(hooks), scripts);
    let session = soon(agent.session().context(7_u32))
        .await
        .expect("it opens");
    let result = soon(session.run("go")).await.expect("an answer");
    assert_eq!((result.usage.requests, result.usage.output_tokens), (3, 5));
    assert_eq!(result.session.as_str(), "s1");
    soon(session.run("go"))
        .await
        .expect_err("it is interrupted");

    let answers = answers(&told);
    let said: Vec<String> = answers.iter().map(|it| it["result"].to_string()).collect();
    let wanted = [
        "continue", "cat -n", "not that", "continue", "gone", "continue", "enough", "null",
    ];
    for (said, wanted) in said.iter().zip(wanted) {
        assert!(said.contains(wanted), "{wanted}: {said}");
    }
    assert!(answers[7]["error"].is_object());
    let ended = ended.lock().expect("unlocked");
    assert_eq!(ended[0], (Ok("ok".to_owned()), result.usage));
    assert_eq!(
        ended[1],
        (
            Err(Error::Interrupted),
            Usage {
                cost_micros: Some(0),
                ..Usage::default()
            }
        )
    );
}

#[tokio::test]
async fn a_hook_that_is_cancelled_stops_and_a_resumed_session_counts_from_where_it_was() {
    let hooks = Hooks::new().tool_before(|_| std::future::pending());
    let asked = json!({"call": 1, "at": {"point": "tool_before", "line": "ls", "about": ""}});
    let script = vec![
        within("session.hook.run", Some(1), &asked),
        within("session.command.cancel", None, &json!({"call": 1})),
        Step::Hears(""),
        replies("ok"),
        done(),
    ];
    let (agent, told) = played(shop().hooks(hooks), vec![script]);
    let session = soon(agent.resume(&SessionId::new("s1")))
        .await
        .expect("it opens");
    let result = soon(session.run("go")).await.expect("an answer");
    assert_eq!(result.usage.requests, 0);
    assert!(answers(&told)[0]["error"].is_object());
}

/// A program that greets as `servo rpc` does, and then only listens.
fn greeting(folder: &std::path::Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let servo = folder.join("servo");
    let welcome = json!(Welcome::new(error::VERSION, folder.to_owned()));
    let need = json!(Opening::Needs(Need::Provider));
    let script = format!(
        "#!/bin/sh\nread -r _\necho '{{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{welcome}}}'\n\
         read -r _\necho '{{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{need}}}'\ncat >/dev/null\n"
    );
    std::fs::write(&servo, script).expect("written");
    std::fs::set_permissions(&servo, PermissionsExt::from_mode(0o755)).expect("set");
    servo
}

#[tokio::test]
async fn a_program_is_started_once_and_says_what_it_needs() {
    let folder = tempfile::tempdir().expect("a folder");
    let agent = shop().servo(greeting(folder.path()));
    let error = soon(agent.session()).await.expect_err("it needs a key");
    assert!(
        matches!(
            &error,
            Error::Refused {
                code: ErrorCode::NotAvailable,
                ..
            }
        ),
        "{error:?}"
    );
    let first = soon(agent.0.program()).await.expect("it runs");
    let again = soon(agent.clone().0.program()).await.expect("it runs");
    assert!(Arc::ptr_eq(&first, &again));
    assert!(!first.keeps(), "without a home nothing is kept");
}

#[test]
fn every_error_reads_as_a_sentence() {
    let refused = |hint: &str| Error::Refused {
        code: ErrorCode::Other,
        problem: "it is full".to_owned(),
        hint: hint.to_owned(),
    };
    let wrong = Error::WrongServo {
        found: "0.1.0".to_owned(),
        wanted: "0.2".to_owned(),
    };
    let misfit = Error::Misfit {
        answer: String::new(),
        errors: vec![AnswerError::new("/a", "is no number")],
    };
    for (error, wanted) in [
        (Error::Invalid("x".to_owned()), "cannot be built: x"),
        (Error::NoServo("x".to_owned()), "cargo install servo-agent"),
        (
            wrong,
            "needs servo 0.2, and the one that was found is 0.1.0",
        ),
        (refused(""), "it is full"),
        (refused("close one"), "it is full (close one)"),
        (Error::Limit("x".to_owned()), "the run was stopped: x"),
        (Error::Failed("x".to_owned()), "the run failed: x"),
        (Error::Interrupted, "interrupted"),
        (misfit, "is no number"),
        (Error::Gone("x".to_owned()), "the session is over: x"),
    ] {
        let said = error.to_string();
        assert!(said.contains(wanted), "{said}");
    }
}
