//! A session in one process, driven from another over its connection.
//!
//! The host is the fixture binary: the real manager, plugins, sandbox, and store, with
//! a surface that serves a socket instead of drawing. This process is the client.

#![cfg(unix)]

use std::io::{BufRead as _, BufReader, Read as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::time::Duration;

use servo_agent_core::connection::{Client, Connected, FromHost, HostSaid};
use servo_agent_e2e::common::agents::Workspace;
use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::scenario::{Reply, ToolCall};
use servo_agent_plugin_sdk::protocol::connection::{
    Answer, Apply, ClientKind, Data, HandoffTo, Hello, Interrupt, Leave, Open, Phase, ReadData,
    Reload, RunSlash, SendInput, Set, State, Stop, StopHandoff, WriteHandoff,
};
use servo_agent_plugin_sdk::{
    AskResult, ConfigApplied, EmptyResult, Error, Event, EventPayload, Moment, PickResult,
    QuestionId, QuestionReply, StreamItem, TransientPayload, TurnReason,
};

/// How long anything here may take. A cold start under load is most of it.
const PATIENCE: Duration = Duration::from_secs(40);

/// A session's host, in a process of its own.
struct Host {
    process: Child,
    socket: PathBuf,
}

impl Host {
    fn start(scratch: &Path, mock: &Mock, args: &[&str]) -> Self {
        // In a folder of its own, which the host makes private. A scratch directory can be
        // open to others, and a host refuses such a place.
        let socket = scratch.join("run/c.sock");
        let mut process = harness::command_for("servo-fixture", scratch, &mock.base_url())
            .args(args)
            .env("FIXTURE_CONNECTION", &socket)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the fixture starts");
        let mut listening = String::new();
        BufReader::new(process.stdout.take().expect("it is piped"))
            .read_line(&mut listening)
            .expect("it says when it listens");
        if listening.is_empty() {
            let mut problem = String::new();
            let mut stderr = process.stderr.take().expect("it is piped");
            stderr.read_to_string(&mut problem).expect("it says why");
            panic!("the host did not start: {problem}");
        }
        Self { process, socket }
    }

    async fn join(&self) -> Surface {
        let hello = Hello::new(ClientKind::Surface, "test");
        let connected = Client::connect(&self.socket, hello).await;
        let Connected::Ready {
            client, from_host, ..
        } = connected.expect("the host is there")
        else {
            panic!("both are built from this tree");
        };
        let mut surface = Surface {
            client,
            from_host,
            state: State::default(),
            seen: Vec::new(),
        };
        surface.until(|told| told.state.session.is_some()).await;
        surface
    }

    /// Wait for the process to end by itself, and say with what.
    fn ended(mut self) -> Option<i32> {
        let given_up = std::time::Instant::now() + PATIENCE;
        loop {
            if let Some(status) = self.process.try_wait().expect("it is our child") {
                return status.code();
            }
            assert!(std::time::Instant::now() < given_up, "the host goes on");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

struct Surface {
    client: Client,
    from_host: FromHost,
    state: State,
    /// Every event it was given.
    seen: Vec<Event>,
}

impl Surface {
    async fn open(&mut self, open: Open) -> Moment {
        let moment = self.client.call(open).await.expect("it opens");
        self.seen.extend(moment.page.events.iter().cloned());
        moment
    }

    async fn send(&self, text: &str) {
        self.client
            .call(SendInput::new(text))
            .await
            .expect("the message is taken");
    }

    /// Read what the host says until `wanted`, answering what it asks with nothing.
    /// `false` is the end of the connection.
    async fn until(&mut self, wanted: impl Fn(&Self) -> bool) -> bool {
        let read = async {
            while !wanted(self) {
                match self.from_host.next().await {
                    Some(HostSaid::State(change)) => self.state.merge(*change),
                    Some(HostSaid::Event(StreamItem::Event { event, .. })) => {
                        self.seen.push(*event);
                    }
                    Some(HostSaid::Ask(_, answering)) => answering.answer(&AskResult::new("")),
                    Some(HostSaid::Pick(_, answering)) => {
                        answering.answer(&PickResult::new(None));
                    }
                    Some(HostSaid::Page(_, answering)) => answering.answer(&EmptyResult::new()),
                    Some(_) => {}
                    None => return false,
                }
            }
            true
        };
        tokio::time::timeout(PATIENCE, read)
            .await
            .expect("the host goes on")
    }

    async fn turns(&mut self, count: usize) {
        let finished = |told: &Self| {
            let ends = |event: &&Event| matches!(event.payload, EventPayload::TurnFinished { .. });
            told.seen.iter().filter(ends).count() == count
        };
        assert!(self.until(finished).await, "the connection was lost");
    }

    fn phase(&self) -> Option<Phase> {
        self.state.activity.as_ref().map(|told| told.phase)
    }

    fn seqs(&self) -> Vec<u64> {
        self.seen.iter().filter_map(Event::seq).collect()
    }
}

fn says(text: &str) -> Reply {
    Reply {
        text: Some(text.to_owned()),
        ..Reply::default()
    }
}

fn runs(command: &str) -> Reply {
    Reply {
        tool_calls: vec![ToolCall {
            name: "bash".to_owned(),
            arguments: serde_json::json!({
                "command": command,
                "description": "What the test asks for",
            }),
        }],
        ..Reply::default()
    }
}

/// The `seq` of every record in the one session's log.
fn logged(scratch: &Path) -> Vec<u64> {
    let sessions = std::fs::read_dir(scratch.join(".servo/sessions")).expect("the store");
    let log = sessions
        .filter_map(Result::ok)
        .map(|entry| entry.path().join("events.jsonl"))
        .find(|path| path.is_file())
        .expect("one session");
    std::fs::read_to_string(log)
        .expect("the log")
        .lines()
        .map(|line| {
            let record: serde_json::Value = serde_json::from_str(line).expect("a record");
            record["seq"].as_u64().expect("it is numbered")
        })
        .collect()
}

#[tokio::test]
async fn a_session_goes_on_while_its_clients_come_and_go() {
    let scratch = tempfile::tempdir().expect("a scratch directory");
    let mock = Mock::start(vec![says("hello yourself"), says("still here")]);
    let host = Host::start(scratch.path(), &mock, &[]);

    let mut first = host.join().await;
    assert_eq!(first.open(Open::default()).await, Moment::default());
    let model = first.state.model.clone().expect("it is told");
    assert_eq!(model.name, "mock/scenario");
    first.send("hello").await;
    first.turns(1).await;
    let asked = first
        .seen
        .iter()
        .find(|event| matches!(event.payload, EventPayload::ModelRequest { .. }))
        .and_then(Event::seq)
        .expect("the model was asked");
    let read = first.client.call(ReadData::Request { seq: asked }).await;
    let Ok(Data::Request { request }) = read else {
        panic!("the request is in the log: {read:?}");
    };
    assert!(request.verified, "{:?}", request.reason);
    assert!(request.body.expect("it is whole").contains("hello"));
    let read = first.client.call(ReadData::Request { seq: 1 }).await;
    assert!(matches!(read, Err(Error::Invalid(_))), "{read:?}");
    first
        .client
        .call(Set::Name("Greeting".to_owned()))
        .await
        .expect("it can be named");
    let named = |told: &Surface| {
        let session = told.state.session.as_ref();
        session.and_then(|told| told.title.as_deref()) == Some("Greeting")
    };
    assert!(first.until(named).await);

    // Gone without a word, as a killed terminal is.
    let Surface { seen, .. } = first;
    let position = seen.iter().filter_map(Event::seq).max().expect("some");
    let mut back = host.join().await;
    back.seen = seen;
    let moment = back.open(Open::default().with_after(Some(position))).await;
    assert_eq!(moment.position, *logged(scratch.path()).last().unwrap());
    back.send("anybody?").await;
    back.turns(2).await;
    assert_eq!(back.seqs(), logged(scratch.path()), "no gap, nothing twice");

    // The host holds the log for as long as it lives, whoever is connected.
    let id = back.state.session.as_ref().expect("told").id.to_string();
    let intruder = harness::command(scratch.path(), &mock.base_url())
        .args(["run", &format!("--resume={id}"), "me too"])
        .stdin(Stdio::null())
        .output()
        .expect("servo runs");
    assert_eq!(intruder.status.code(), Some(2), "{intruder:?}");
    let refused = String::from_utf8_lossy(&intruder.stderr);
    assert!(
        refused.contains("is open in another servo process"),
        "{refused}"
    );

    let socket = host.socket.clone();
    back.client.call(Stop::default()).await.expect("it stops");
    assert!(back.until(|told| told.phase() == Some(Phase::Ended)).await);
    assert!(!back.until(|_| false).await, "and the connection closes");
    assert_eq!(host.ended(), Some(0));
    assert!(!socket.exists(), "nothing is left behind");
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
}

#[tokio::test]
async fn a_client_that_joins_in_the_middle_of_a_command_sees_its_output() {
    let scratch = tempfile::tempdir().expect("a scratch directory");
    let mock = Mock::start(vec![runs("printf 'so far'; sleep 60")]);
    let host = Host::start(scratch.path(), &mock, &[]);
    let mut first = host.join().await;
    first.open(Open::default()).await;
    first.send("go").await;
    let wrote = |told: &Surface| {
        told.seen.iter().any(|event| {
            matches!(
                &event.payload,
                EventPayload::Transient(TransientPayload::ToolOutput { .. })
            )
        })
    };
    assert!(first.until(wrote).await);

    let mut late = host.join().await;
    assert_eq!(late.phase(), Some(Phase::Working));
    let moment = late.open(Open::default()).await;
    let so_far = moment.live.iter().find_map(|event| match &event.payload {
        EventPayload::Transient(TransientPayload::ToolOutput { data, .. }) => Some(data.as_str()),
        _ => None,
    });
    assert_eq!(so_far, Some("so far"));
    late.client
        .call(Interrupt::default())
        .await
        .expect("it stops");
    for surface in [&mut first, &mut late] {
        surface.turns(1).await;
        let Some(EventPayload::TurnFinished { reason, .. }) = surface
            .seen
            .iter()
            .rev()
            .map(|event| &event.payload)
            .find(|payload| matches!(payload, EventPayload::TurnFinished { .. }))
        else {
            panic!("the turn ended");
        };
        assert_eq!(*reason, TurnReason::Interrupted);
    }
}

/// A surface in another process is told why a plugin ended the turn, in its events and in
/// the state, and never a credential the plugin quoted.
#[tokio::test(flavor = "multi_thread")]
async fn a_secret_in_a_plugins_stop_reason_does_not_cross_the_connection() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![says("never asked")]);
    let host = Host::start(scratch.path(), &mock, &[]);
    let mut surface = host.join().await;
    surface.open(Open::default()).await;

    surface.send("fixture-quote").await;
    surface.turns(1).await;
    let moment = surface.open(Open::default()).await;

    let events = serde_json::to_string(&surface.seen).expect("they serialize");
    assert!(events.contains("the request holds "), "{events}");
    assert!(!events.contains("scenario-key"), "{events}");
    let moment = format!("{moment:?} {:?}", surface.state);
    assert!(!moment.contains("scenario-key"), "{moment}");
}

/// The first question somebody asked, among `events`.
fn question(events: &[Event]) -> Option<QuestionId> {
    events.iter().find_map(|event| match &event.payload {
        EventPayload::QuestionRequested { question_id, .. } => Some(question_id.clone()),
        _ => None,
    })
}

#[tokio::test]
async fn the_first_answer_to_a_question_counts_and_every_client_hears_it() {
    let scratch = tempfile::tempdir().expect("a scratch directory");
    let mock = Mock::start(vec![runs("ask-user 'Which color?'"), says("green it is")]);
    let host = Host::start(scratch.path(), &mock, &[]);
    let mut one = host.join().await;
    one.open(Open::default()).await;
    one.send("paint it").await;
    assert!(one.until(|told| question(&told.seen).is_some()).await);

    // One that comes later is told what waits.
    let mut two = host.join().await;
    let moment = two.open(Open::default()).await;
    let asked = question(&moment.waiting).expect("it waits for anyone");
    assert_eq!(question(&one.seen), Some(asked.clone()));
    let answer = |text: &str| Answer::Question {
        question_id: asked.clone(),
        reply: QuestionReply::Answered(text.to_owned()),
    };
    let first = two.client.call(answer("green")).await;
    first.expect("nobody was quicker");
    let second = one.client.call(answer("crimson")).await;
    assert!(matches!(second, Err(Error::Invalid(_))), "{second:?}");
    for surface in [&mut one, &mut two] {
        surface.turns(1).await;
        let resolved = surface.seen.iter().any(|event| {
            matches!(&event.payload, EventPayload::QuestionResolved { question_id, .. }
                if *question_id == asked)
        });
        assert!(resolved, "each hears that it was answered");
    }
    let told = mock.requests()[1].to_string();
    assert!(
        told.contains("green") && !told.contains("crimson"),
        "{told}"
    );
    assert!(two.open(Open::default()).await.waiting.is_empty());
}

/// An app gets the message that hands the session on, and can stop one that is being written.
#[tokio::test]
async fn a_handoff_is_written_and_stopped_over_the_connection() {
    let scratch = tempfile::tempdir().expect("a scratch directory");
    let slow = Reply {
        delay_ms: 60_000,
        ..says("too late")
    };
    let mock = Mock::start(vec![says("one"), says("Finish the page."), slow]);
    let host = Host::start(scratch.path(), &mock, &[]);
    let mut surface = host.join().await;
    surface.open(Open::default()).await;
    surface.send("start").await;
    surface.turns(1).await;
    // The end of a turn is told a moment before the session is at rest.
    let rests = |told: &Surface| told.phase() == Some(Phase::Idle);
    assert!(surface.until(rests).await);
    let write = || WriteHandoff::new("the page", HandoffTo::NewSession);
    let draft = surface.client.call(write()).await.expect("it is written");
    assert_eq!(
        (draft.text.as_str(), draft.cut_off),
        ("Finish the page.", false)
    );

    let client = surface.client.clone();
    let writing = tokio::spawn(async move { client.call(write()).await });
    tokio::time::timeout(PATIENCE, async {
        while mock.received() < 3 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the model is asked again");
    let stopped = surface.client.call(StopHandoff::new()).await;
    stopped.expect("it is stopped");
    let refused = writing.await.expect("it ends").expect_err("no draft");
    assert!(refused.to_string().contains("stopped"), "{refused}");
}

/// Every slash command a plugin contributes runs in the host and comes to an end, with
/// a client that backs out of whatever it asks.
#[tokio::test]
async fn every_slash_command_of_the_build_ends_over_the_connection() {
    let scratch = tempfile::tempdir().expect("a scratch directory");
    let skill = scratch.path().join(".servo/skills/greet");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(
        skill.join("SKILL.md"),
        "---\nname: greet\ndescription: Greets\n---\nSay hello.\n",
    )
    .unwrap();
    let mock = Mock::start((0..8).map(|_| says("fine")).collect());
    let host = Host::start(scratch.path(), &mock, &[]);
    let mut surface = host.join().await;
    surface.open(Open::default()).await;
    surface.send("start").await;
    surface.turns(1).await;
    let commands: Vec<String> = surface
        .state
        .commands
        .iter()
        .flatten()
        .map(|command| command.doc.name.clone())
        .collect();
    for expected in [
        "btw",
        "compact",
        "config",
        "effort",
        "fork",
        "greet",
        "inspect",
        "jobs",
        "mcp",
        "model",
        "permissions",
        "plugin",
        "reload",
        "rename",
        "sandbox",
        "undo",
        "worktree",
    ] {
        assert!(commands.iter().any(|name| name == expected), "{commands:?}");
    }
    for name in commands {
        let client = surface.client.clone();
        let args = if name == "btw" { "why?" } else { "" };
        let run = RunSlash::new(&name, args);
        let mut ending = tokio::spawn(async move { client.call(run).await });
        let mut turns = 0;
        let ended = tokio::time::timeout(PATIENCE, async {
            loop {
                tokio::select! {
                    // Everything the host said before the answer is here before it.
                    biased;
                    host_said = surface.from_host.next() => match host_said {
                        Some(HostSaid::Submit(_)) => turns += 1,
                        Some(HostSaid::Switch(_, answering)) => {
                            answering.refuse(&Error::Other("not here".to_owned()));
                        }
                        // A question of its own waits for its answer in the log.
                        Some(HostSaid::Event(StreamItem::Event { event, .. })) => {
                            if let EventPayload::QuestionRequested { question_id, .. } = &event.payload {
                                let no = Answer::Question {
                                    question_id: question_id.clone(),
                                    reply: QuestionReply::Declined,
                                };
                                let client = surface.client.clone();
                                tokio::spawn(async move { client.call(no).await });
                            }
                        }
                        // What it shows is not looked at, and dropping what it asks backs
                        // out of it.
                        Some(_) => {}
                        None => panic!("/{name} took the host with it"),
                    },
                    ended = &mut ending => return ended.expect("the call is made"),
                }
            }
        })
        .await
        .unwrap_or_else(|_| panic!("/{name} never ended"));
        match ended {
            Ok(_) => {}
            // A refusal is an ending too, and says why.
            Err(Error::Invalid(why) | Error::Other(why)) => {
                assert!(
                    !why.is_empty() && !why.contains("panicked"),
                    "/{name}: {why}"
                );
            }
            Err(other) => panic!("/{name}: {other}"),
        }
        if name == "greet" {
            assert_eq!(turns, 1, "a skill asks for its turn");
        }
    }
    surface
        .client
        .call(Leave::default())
        .await
        .expect("still there");
}

/// A reload changes the session for everybody, whether or not the client that asked
/// for it is still there.
#[tokio::test]
async fn a_reload_reaches_every_client_after_the_one_that_asked_has_left() {
    let scratch = tempfile::tempdir().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    let host = Host::start(scratch.path(), &mock, &[]);
    let mut stays = host.join().await;
    let knows = |told: &Surface| {
        let mut commands = told.state.commands.iter().flatten();
        commands.any(|command| command.doc.name == "greet")
    };
    assert!(!knows(&stays));
    let skill = scratch.path().join(".servo/skills/greet");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(
        skill.join("SKILL.md"),
        "---\nname: greet\ndescription: Greets\n---\nSay hello.\n",
    )
    .unwrap();
    let leaves = host.join().await;
    let mut reload = Box::pin(leaves.client.call(Reload::default()));
    // Polled once, the call is on its way. What is sent is written before it closes.
    assert!(futures::poll!(reload.as_mut()).is_pending());
    drop(reload);
    drop(leaves);
    assert!(stays.until(knows).await);
}

/// A change made while a turn runs waits for the end of it, all but what it says about
/// permissions, which holds the next command of that turn.
#[tokio::test]
async fn a_changed_config_applies_when_the_turn_ends_and_its_permissions_at_once() {
    let scratch = tempfile::tempdir().expect("a scratch directory");
    let mock = Mock::start(vec![
        runs("touch began; until test -e go; do sleep 0.02; done"),
        runs("mkdir made"),
        says("done"),
    ]);
    let host = Host::start(scratch.path(), &mock, &[]);
    let mut surface = host.join().await;
    surface.open(Open::default()).await;
    let knows = |told: &Surface| {
        let mut commands = told.state.commands.iter().flatten();
        commands.any(|command| command.doc.name == "greet")
    };
    let reloads = |told: &Surface| {
        let reloaded =
            |event: &&Event| matches!(event.payload, EventPayload::SessionReloaded { .. });
        told.seen.iter().filter(reloaded).count()
    };
    surface.send("start").await;
    let given_up = std::time::Instant::now() + PATIENCE;
    while !scratch.path().join("began").exists() {
        assert!(
            std::time::Instant::now() < given_up,
            "the command never ran"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let config = scratch.path().join(".servo/config.json");
    std::fs::create_dir_all(scratch.path().join(".servo")).unwrap();
    std::fs::write(&config, "{ nonsense").unwrap();
    let refused = surface.client.call(Apply::default()).await;
    assert!(refused.is_err(), "{refused:?}");

    let changed = serde_json::json!({ "permissions": { "commands": { "mkdir *": "deny" } } });
    std::fs::write(&config, changed.to_string()).unwrap();
    let skill = scratch.path().join(".servo/skills/greet");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(
        skill.join("SKILL.md"),
        "---\nname: greet\ndescription: Greets\n---\nSay hello.\n",
    )
    .unwrap();
    for _ in 0..2 {
        let applied = surface.client.call(Apply::default()).await;
        assert!(
            matches!(applied, Ok(ConfigApplied::AfterTurn)),
            "{applied:?}"
        );
    }
    assert!(!knows(&surface));
    std::fs::write(scratch.path().join("go"), "").unwrap();
    surface.turns(1).await;
    assert!(!scratch.path().join("made").exists(), "it was let through");
    assert!(surface.until(knows).await);
    assert!(surface.until(|told| reloads(told) > 0).await);

    let applied = surface.client.call(Apply::default()).await;
    assert!(matches!(applied, Ok(ConfigApplied::Now(_))), "{applied:?}");
    assert!(surface.until(|told| reloads(told) > 1).await);
    assert_eq!(reloads(&surface), 2, "two changes in a turn are one reload");
}

#[tokio::test]
async fn a_client_of_a_host_that_is_killed_is_not_told_the_session_ended() {
    let scratch = tempfile::tempdir().expect("a scratch directory");
    let mock = Mock::start(vec![says("hello"), says("back again")]);
    let mut host = Host::start(scratch.path(), &mock, &[]);
    let mut surface = host.join().await;
    surface.open(Open::default()).await;
    surface.send("hi").await;
    surface.turns(1).await;
    host.process.kill().expect("it is our child");
    assert!(!surface.until(|_| false).await, "the connection is lost");
    assert_ne!(surface.phase(), Some(Phase::Ended));
    drop(host);

    // The session is an ordinary stored one, which a new host opens again.
    let host = Host::start(scratch.path(), &mock, &["session", "resume"]);
    let mut back = host.join().await;
    let moment = back.open(Open::default()).await;
    assert_eq!(moment.page.events[0].seq(), Some(1), "its history is there");
    back.send("and now?").await;
    back.turns(2).await;
    assert_eq!(back.seqs(), logged(scratch.path()));
}

/// Named so that the native sandbox job runs it, as the surface's own test is.
#[tokio::test]
async fn an_approved_rerun_is_granted_over_the_connection_only_by_its_own_name() {
    if !harness::has_sandbox() {
        return;
    }
    use servo_agent_plugin_sdk::{ApprovalDecision, ApprovalId};

    struct Outside(PathBuf);
    impl Drop for Outside {
        fn drop(&mut self) {
            std::fs::remove_file(&self.0).ok();
        }
    }
    // Outside the workspace and the temporary directories, so refused at first.
    let target =
        Outside(harness::outside().join(format!("servo-e2e-connection-{}", std::process::id())));
    let scratch = tempfile::tempdir().expect("a scratch directory");
    let command = format!("echo ok > {}", target.0.display());
    let mock = Mock::start(vec![runs(&command), says("done")]);
    let host = Host::start(scratch.path(), &mock, &[]);
    let mut surface = host.join().await;
    surface.open(Open::default()).await;
    surface.send("write it").await;
    let asked = |events: &[Event]| {
        events.iter().find_map(|event| match &event.payload {
            EventPayload::ApprovalRequested { approval_id, .. } => Some(approval_id.clone()),
            _ => None,
        })
    };
    assert!(surface.until(|told| asked(&told.seen).is_some()).await);
    let approval = asked(&surface.seen).expect("just seen");
    let decide = |approval_id: ApprovalId, decision| Answer::Approval {
        approval_id,
        decision,
    };
    let stranger = decide(ApprovalId::new("apr_99"), ApprovalDecision::AllowOnce);
    let refused = surface.client.call(stranger).await;
    assert!(matches!(refused, Err(Error::Invalid(_))), "{refused:?}");
    assert!(!target.0.exists(), "nothing was granted");
    let granted = decide(approval.clone(), ApprovalDecision::AllowOnce);
    surface
        .client
        .call(granted.clone())
        .await
        .expect("it is pending");
    surface.turns(1).await;
    assert_eq!(std::fs::read_to_string(&target.0).expect("written"), "ok\n");
    let again = surface.client.call(granted).await;
    assert!(matches!(again, Err(Error::Invalid(_))), "{again:?}");
}

/// What is allowed from another process runs as one allowed at the terminal does: in the
/// sandbox, with the entry in the owner's config.
#[tokio::test]
async fn a_sandboxed_command_runs_once_another_process_has_allowed_it() {
    if !harness::has_sandbox() {
        return;
    }
    use servo_agent_plugin_sdk::{
        ApprovalDecision, ApprovalId, PermissionAnswer, PermissionDecision, PermissionId,
        PermissionPattern,
    };

    // Outside the workspace and the temporary directories, so the sandbox refuses it.
    let outside = harness::outside().join(format!("servo-e2e-permission-{}", std::process::id()));
    let scratch = tempfile::tempdir().expect("a scratch directory");
    let config = scratch.path().join(".servo/config.json");
    std::fs::create_dir_all(config.parent().unwrap()).unwrap();
    let asks = serde_json::json!({
        "sandbox": {"mode": harness::SANDBOX}, "permissions": {"mode": "manual"},
    });
    std::fs::write(&config, asks.to_string()).unwrap();
    let mock = Mock::start(vec![
        runs("touch made"),
        runs(&format!("touch {}", outside.display())),
        says("done"),
    ]);
    let host = Host::start(scratch.path(), &mock, &[]);
    let mut surface = host.join().await;
    surface.open(Open::default()).await;
    surface.send("make it").await;
    let asked = |events: &[Event]| -> Vec<(PermissionId, String)> {
        let line = |event: &Event| match &event.payload {
            EventPayload::PermissionRequested {
                permission_id,
                line,
                ..
            } => Some((permission_id.clone(), line.clone())),
            _ => None,
        };
        events.iter().filter_map(line).collect()
    };
    assert!(surface.until(|told| !asked(&told.seen).is_empty()).await);
    let (permission_id, line) = asked(&surface.seen).remove(0);
    assert_eq!(line, "touch made");
    assert!(!scratch.path().join("made").exists(), "it waits");
    let always = |glob: &str| Answer::Permission {
        permission_id: permission_id.clone(),
        answer: PermissionAnswer::Always(vec![PermissionPattern::command(glob)]),
    };
    let refused = surface.client.call(always("  ")).await;
    assert!(matches!(refused, Err(Error::Invalid(_))), "{refused:?}");
    let taken = surface.client.call(always("touch")).await;
    taken.expect("it is pending");

    // The next one is covered, so nobody is asked, and the sandbox still holds it.
    let escapes = |events: &[Event]| {
        let approval = |event: &Event| match &event.payload {
            EventPayload::ApprovalRequested { approval_id, .. } => Some(approval_id.clone()),
            _ => None,
        };
        events.iter().find_map(approval)
    };
    assert!(surface.until(|told| escapes(&told.seen).is_some()).await);
    let approval_id: ApprovalId = escapes(&surface.seen).unwrap();
    let decision = ApprovalDecision::Deny;
    let denied = Answer::Approval {
        approval_id,
        decision,
    };
    surface.client.call(denied).await.expect("it is pending");
    surface.turns(1).await;
    assert!(scratch.path().join("made").exists(), "the first one ran");
    assert!(!outside.exists(), "the second one did not get out");
    assert_eq!(asked(&surface.seen).len(), 1);
    let decided = surface.seen.iter().find_map(|event| match event.payload {
        EventPayload::PermissionResolved { answer, .. } => Some(answer),
        _ => None,
    });
    assert_eq!(decided, Some(PermissionDecision::Always));
    let kept: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&config).unwrap()).unwrap();
    assert_eq!(kept["permissions"]["commands"]["touch"], "allow", "{kept}");
}

#[test]
fn a_server_on_this_machine_is_reached_without_the_proxy() {
    let mock = Mock::start(vec![says("answered")]);
    let work = Workspace::new();
    work.configure(&serde_json::json!({
        "sandbox": {"mode": "none"},
        "session": {"auto_title": false},
    }));

    // Nothing listens where the proxy is said to be.
    let ran = work
        .command(&mock)
        .env("HTTP_PROXY", "http://127.0.0.1:9")
        .env("ALL_PROXY", "http://127.0.0.1:9")
        .args(["run", "hello"])
        .output()
        .expect("servo runs");

    assert_eq!(ran.status.code(), Some(0), "{ran:?}");
    assert_eq!(mock.received(), 1);
}
