//! Agents that a program builds with the SDK, on the real `servo`.

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use schemars::JsonSchema;
use serde::Deserialize;
use servo_agent_e2e::common::agents::{never, runs, says};
use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::scenario::Reply;
use servo_agent_sdk::agent::{
    Agent, AgentLoop, Call, Decision, Error, Event, Limits, Question, Reply as Says, Tool,
};

/// How long anything may take before it counts as stuck.
const PATIENCE: Duration = Duration::from_secs(30);

/// A folder of a test's own, with a `servo` that reaches nothing outside this machine.
struct Place(tempfile::TempDir);

impl Place {
    fn new() -> Self {
        use std::os::unix::fs::PermissionsExt;
        let place = Self(tempfile::tempdir().expect("a folder"));
        let script = format!(
            "#!/bin/sh\nSERVO_MODELS_DEV_URL= exec '{}' \"$@\"\n",
            harness::binary("servo").display()
        );
        let servo = place.servo();
        std::fs::write(&servo, script).expect("written");
        std::fs::set_permissions(&servo, PermissionsExt::from_mode(0o755)).expect("set");
        place
    }

    fn path(&self) -> &Path {
        self.0.path()
    }

    fn servo(&self) -> PathBuf {
        self.path().join("servo")
    }

    fn agent(&self, mock: &Mock) -> Agent {
        Agent::new("mock/scenario")
            .instructions("You answer for a shop.")
            .servo(self.servo())
            .api_key("key-of-the-shop")
            .setting("providers.mock.base_url", mock.base_url())
    }
}

#[derive(Deserialize, JsonSchema)]
struct FindOrder {
    /// The number of the order.
    id: u32,
}

/// Who writes to the agent.
struct Customer(&'static str);

async fn soon<T>(what: &str, work: impl Future<Output = T>) -> T {
    let done = tokio::time::timeout(PATIENCE, work).await;
    done.unwrap_or_else(|_| panic!("it takes too long: {what}"))
}

/// What the model read last, at request `at`.
fn read_at(mock: &Mock, at: usize) -> String {
    let request = &mock.requests()[at];
    let messages = request["messages"].as_array().expect("messages");
    messages.last().expect("one").to_string()
}

fn failing(status: u16) -> Reply {
    Reply {
        status: Some(status),
        ..says("")
    }
}

#[tokio::test]
async fn a_tool_runs_here_with_the_customer_of_its_session() {
    let place = Place::new();
    let mock = Mock::start(vec![
        runs("find-order --id 7"),
        runs("find-order --id many"),
        runs("shop close"),
        says("It is on its way."),
        says("You are welcome."),
    ]);
    let agent = place
        .agent(&mock)
        .tool(Tool::new(
            "find-order",
            "Find one order.",
            |args: FindOrder, call: Call| async move {
                let customer = call.context::<Customer>().expect("a customer");
                Ok::<_, String>(serde_json::json!({"order": args.id, "of": customer.0}))
            },
        ))
        .tool(
            Tool::group("shop", "Run the shop.")
                .subtool("open", "Open it.", |(): ()| async {
                    Ok::<_, String>("open")
                })
                .subtool("close", "Close it.", |(): ()| async {
                    Err::<(), _>("it is noon")
                }),
        );
    let session = soon("a session", agent.session_with(Customer("Ada"))).await;
    let session = session.expect("it opens");
    let mut run = session.start("Where is it?").await.expect("it starts");
    let mut commands = Vec::new();
    while let Some(event) = soon("an event", run.next()).await {
        match event {
            Event::Command { line, .. } => commands.push(line),
            Event::Output { exit_code, .. } => commands.push(format!("{exit_code:?}")),
            _ => {}
        }
    }
    assert_eq!(
        run.answer().await.expect("an answer").text,
        "It is on its way."
    );
    assert_eq!(
        commands,
        [
            "find-order --id 7",
            "Some(0)",
            "find-order --id many",
            "Some(2)",
            "shop close",
            "Some(1)"
        ]
    );
    assert!(
        read_at(&mock, 1).contains(r#"{\\\"order\\\":7,\\\"of\\\":\\\"Ada\\\"}"#)
            || read_at(&mock, 1).contains("Ada")
    );
    assert!(read_at(&mock, 2).contains("--id"), "{}", read_at(&mock, 2));
    assert!(read_at(&mock, 3).contains("it is noon"));

    let again = soon("an answer", session.ask("Thanks")).await;
    assert_eq!(again.expect("an answer").text, "You are welcome.");
}

#[tokio::test]
async fn each_kind_has_the_commands_on_its_list_and_no_other() {
    let place = Place::new();
    let mock = Mock::start(vec![says("one"), says("two"), says("three")]);
    std::fs::create_dir_all(place.path().join("skills/returns")).expect("made");
    let skill = "---\nname: returns\ndescription: How to return a bike\n---\nBring it.\n";
    std::fs::write(place.path().join("skills/returns/SKILL.md"), skill).expect("written");

    let full = place
        .agent(&mock)
        .skills(place.path().join("skills"))
        .on_question(|_| async { Says::declined() });
    let plain = place.agent(&mock);
    let bare = AgentLoop::new("mock/scenario")
        .instructions("You talk.")
        .servo(place.servo())
        .api_key("key")
        .setting("providers.mock.base_url", mock.base_url());
    let _ = soon("an answer", full.ask("hi")).await.expect("an answer");
    let _ = soon("an answer", plain.ask("hi")).await.expect("an answer");
    let _ = soon("an answer", bare.ask("hi")).await.expect("an answer");
    let listed = |at: usize| {
        let request = &mock.requests()[at];
        let system = request["messages"][0]["content"]
            .as_str()
            .expect("a prompt");
        let names = system.lines().filter_map(|line| {
            let line = line.strip_prefix("- ")?;
            line.split([' ', ':'])
                .next()
                .map(|name| name.trim_matches(['`', '*']).to_owned())
        });
        names.collect::<Vec<_>>()
    };
    assert_eq!(listed(0), ["ask-user", "read", "skill", "returns"]);
    assert_eq!(listed(1), ["read"]);
    assert_eq!(listed(2), [""; 0]);
}

#[derive(Debug, PartialEq, Deserialize, JsonSchema)]
struct Mood {
    /// Whether they are happy.
    happy: bool,
    score: Option<u8>,
}

#[tokio::test]
async fn an_answer_has_the_shape_that_was_asked_for_in_a_session_that_goes_on() {
    let place = Place::new();
    let mock = Mock::start(vec![
        says("Hello."),
        says(r#"{"happy": true, "score": null}"#),
        says("no JSON"),
        says("Bye."),
    ]);
    let agent = place.agent(&mock).setting(
        "providers.mock.capabilities.request_params",
        serde_json::json!(["response_format"]),
    );
    let session = soon("a session", agent.session()).await.expect("it opens");
    session.ask("hi").await.expect("an answer");
    let mood = session.ask_for::<Mood>("how are they?").await;
    let wanted = Mood {
        happy: true,
        score: None,
    };
    assert_eq!(mood.expect("a mood"), wanted);
    let error = session
        .ask_for::<Mood>("and now?")
        .await
        .expect_err("prose");
    assert!(
        matches!(&error, Error::Misfit { answer, .. } if answer == "no JSON"),
        "{error}"
    );
    session.ask("bye").await.expect("an answer");
    let requests = mock.requests();
    let format = |at: usize| requests[at].get("response_format").is_some();
    assert_eq!([0, 1, 2, 3].map(format), [false, true, true, false]);
}

#[tokio::test]
async fn what_ends_a_run_early_is_said() {
    let place = Place::new();
    let mut replies: Vec<Reply> = (0..3).map(|_| runs("go")).collect();
    replies.extend([failing(400), never()]);
    let mock = Mock::start(replies);
    let agent = place
        .agent(&mock)
        .limits(Limits::new().requests(3))
        .tool(Tool::new("go", "Go.", |(): ()| async {
            Ok::<_, String>(())
        }));
    let session = soon("a session", agent.session()).await.expect("it opens");
    let error = soon("an end", session.ask("go on"))
        .await
        .expect_err("a limit");
    assert!(matches!(error, Error::Limit(_)), "{error:?}");
    let error = soon("an end", session.ask("again"))
        .await
        .expect_err("a failure");
    assert!(matches!(error, Error::Failed(_)), "{error:?}");
    let run = session.start("once more").await.expect("it starts");
    tokio::time::sleep(Duration::from_millis(200)).await;
    run.interrupt();
    let error = soon("an end", run.answer())
        .await
        .expect_err("an interrupt");
    assert_eq!(error, Error::Interrupted);
}

#[tokio::test]
async fn an_interrupt_and_a_dropped_run_stop_the_function() {
    let place = Place::new();
    let mock = Mock::start(vec![runs("wait"), runs("wait"), says("done")]);
    let (begun, stopped) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let counts = (Arc::clone(&begun), Arc::clone(&stopped));
    let agent = place
        .agent(&mock)
        .tool(Tool::new("wait", "Wait.", move |(): (), call: Call| {
            let (begun, stopped) = (Arc::clone(&counts.0), Arc::clone(&counts.1));
            async move {
                begun.fetch_add(1, Ordering::SeqCst);
                call.cancelled().await;
                stopped.fetch_add(1, Ordering::SeqCst);
                Ok::<_, String>(())
            }
        }));
    let session = soon("a session", agent.session()).await.expect("it opens");
    let until = |count: Arc<AtomicUsize>, wanted: usize| async move {
        let reached = async {
            while count.load(Ordering::SeqCst) < wanted {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        soon("the function", reached).await;
    };
    let run = session.start("wait").await.expect("it starts");
    until(Arc::clone(&begun), 1).await;
    session.interrupt().await.expect("it is there");
    assert_eq!(soon("an end", run.answer()).await, Err(Error::Interrupted));
    until(Arc::clone(&stopped), 1).await;

    let run = session.start("wait").await.expect("it starts");
    until(Arc::clone(&begun), 2).await;
    drop(run);
    let answer = soon("an answer", session.ask("and now?")).await;
    assert_eq!(answer.expect("an answer").text, "done");
    until(stopped, 2).await;
}

#[tokio::test]
async fn the_program_decides_what_a_tool_that_asks_may_do_and_answers_questions() {
    let place = Place::new();
    let mock = Mock::start(vec![
        runs("refund --id 1"),
        runs("refund --id 2"),
        runs("ask-user --choice red --choice blue 'Which one?'"),
        says("done"),
        runs("refund --id 1"),
        says("no"),
    ]);
    let ran = Arc::new(AtomicUsize::new(0));
    let refund = {
        let ran = Arc::clone(&ran);
        Tool::new("refund", "Give money back.", move |args: FindOrder| {
            ran.fetch_add(1, Ordering::SeqCst);
            async move { Ok::<_, String>(args.id) }
        })
        .ask()
    };
    let silent = place.agent(&mock).tool(refund);
    let agent = silent
        .clone()
        .on_permission(|asked| async move {
            match asked.about.join("\n").contains("id: 1") {
                true => Decision::Allow,
                false => Decision::deny("only the first"),
            }
        })
        .on_question(|asked: Question| async move {
            assert_eq!(asked.text, "Which one?");
            Says::choices(asked.choices.into_iter().skip(1))
        });
    let session = soon("a session", agent.session()).await.expect("it opens");
    soon("an answer", session.ask("both"))
        .await
        .expect("an answer");
    assert_eq!(ran.load(Ordering::SeqCst), 1);
    assert!(
        read_at(&mock, 2).contains("only the first"),
        "{}",
        read_at(&mock, 2)
    );
    assert!(read_at(&mock, 3).contains("blue"), "{}", read_at(&mock, 3));

    // Nobody is there to allow it.
    soon("an answer", silent.ask("one"))
        .await
        .expect("an answer");
    assert_eq!(ran.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_session_in_a_kept_home_goes_on_in_another_program() {
    let place = Place::new();
    let mock = Mock::start(vec![says("one"), says("two")]);
    let agent = || place.agent(&mock).home(place.path().join("home"));
    let first = agent();
    let session = soon("a session", first.session()).await.expect("it opens");
    session.ask("remember this").await.expect("an answer");
    let id = session.id().clone();
    drop((session, first));
    let second = agent();
    let session = soon("a session", second.resume(&id))
        .await
        .expect("it opens");
    session.ask("and this").await.expect("an answer");
    assert!(mock.requests()[1].to_string().contains("remember this"));
}

#[tokio::test]
async fn a_function_that_panics_ends_only_its_call() {
    let place = Place::new();
    let mock = Mock::start(vec![runs("bad"), says("sorry")]);
    let was_there = Arc::new(AtomicBool::new(false));
    let seen = Arc::clone(&was_there);
    let agent = place
        .agent(&mock)
        .tool(Tool::new("bad", "Bad.", move |(): ()| {
            seen.store(true, Ordering::SeqCst);
            async move {
                assert!(
                    std::env::var_os("NO_SUCH_VARIABLE").is_some(),
                    "secret detail"
                );
                Ok::<_, String>(())
            }
        }));
    let answer = soon("an answer", agent.ask("try"))
        .await
        .expect("an answer");
    assert_eq!(answer.text, "sorry");
    assert!(was_there.load(Ordering::SeqCst));
    assert!(!read_at(&mock, 1).contains("secret detail"));
    assert!(read_at(&mock, 1).contains("exit=1"));
}
