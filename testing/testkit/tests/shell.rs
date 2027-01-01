//! A command a person asks a live session to run, outside any turn.
//!
//! The frontend talks to nothing but the handle: it asks for the command, watches
//! its output arrive, and the model reads what it did at its next turn. That the
//! command runs beside the turns in the task that owns the session, and that a
//! turn waits for it, is the part these tests are for.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt as _;
use servo_agent_core::{
    ChildHost, ChildRequest, Children, Closer, CurrentSession, Emitter, EventSink, FANOUT_CAPACITY,
    Fanout, Hosting, LocalExecutor, Prompt, RetryPolicy, SYSTEM_PROMPT_WARN_LIMIT, Session,
    SessionSettings, SharedContext, Shell, ShellSettings, StoredLog, render,
};
use servo_agent_plugin_sdk::{
    ContextEdit, EditContextPolicy, EndReason, Error, Event, EventPayload, Message, PromptEnv,
    Result, SessionHandle, StreamItem, TransientPayload, TurnReason,
};
use servo_agent_testkit::{DyingSink, RecordingSink, Script, ScriptedProvider, text_reply};

/// A host that builds no children: these sessions only run commands.
struct NoChildren;

#[async_trait]
impl ChildHost for NoChildren {
    async fn build(self: Arc<Self>, _request: ChildRequest<'_>) -> Result<Session> {
        Err(Error::Other("these sessions start no children".to_owned()))
    }
}

fn tempdir(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "servo-shell-{name}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("a temporary directory");
    path
}

fn settings(cwd: &Path) -> SessionSettings {
    SessionSettings {
        session_id: "sess_shell".into(),
        parent_id: None,
        depth: 0,
        automation: None,
        purpose: None,
        handed_off_from: None,
        source: None,
        cwd: cwd.display().to_string(),
        model: "test-model".to_owned(),
        provider: "test".to_owned(),
        api: "chat_completions".to_owned(),
        executor: "none".to_owned(),
        servo_version: "0.0.0".to_owned(),
        plugins: Vec::new(),
        params: BTreeMap::new().into_iter().collect(),
        reasoning: servo_agent_core::ReasoningProfile::default(),
        reasoning_effort: None,
        providers: None,
        retry: RetryPolicy::immediate(),
        blobs: None,
        dispatcher: None,
        hooks: Vec::new(),
        hook_timeouts: BTreeMap::new(),
        session_dir: None,
    }
}

fn prompt(cwd: &Path) -> Prompt {
    futures::FutureExt::now_or_never(render(
        &PromptEnv::new("linux", "x86_64", cwd.display().to_string()),
        &servo_agent_plugin_sdk::Contributions::default(),
        &[],
        SYSTEM_PROMPT_WARN_LIMIT,
    ))
    .expect("a prompt with nothing to wait for renders at once")
}

/// A session started through the actor, with the sink it writes through.
struct Rig {
    session: Arc<dyn SessionHandle>,
    closer: Closer,
    sink: Arc<RecordingSink>,
    /// Everything a frontend subscribed from the start saw, transient events too.
    seen: Arc<Mutex<Vec<Event>>>,
    provider: Arc<ScriptedProvider>,
    dir: PathBuf,
}

impl Rig {
    async fn open(name: &str, script: Vec<Script>) -> Self {
        let dir = tempdir(name);
        let provider = ScriptedProvider::new(script);
        let sink = RecordingSink::new();
        let (fanout, emitter) = wiring(&sink, Vec::new());
        let session = Session::start(
            settings(&dir),
            prompt(&dir),
            provider.clone(),
            Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&dir)),
            emitter.clone(),
        );
        Self::drive(session, (fanout, emitter), sink, provider, dir)
    }

    /// Take over an opened session, and the context its commands read and edit.
    fn drive(
        mut session: Session,
        (fanout, emitter): (Arc<Fanout>, Emitter),
        sink: Arc<RecordingSink>,
        provider: Arc<ScriptedProvider>,
        dir: PathBuf,
    ) -> Self {
        let shared = SharedContext::default();
        session.share_context(&shared);
        session.set_context_policy(Arc::new(EditContextPolicy));
        let hosted = CurrentSession::handle(
            Hosting::new("sess_shell".into(), 0, &dir).with_context(shared),
            Arc::new(NoChildren),
            emitter,
            Children::new(),
        );
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut stream = fanout.subscribe(None);
        let watcher = Arc::clone(&seen);
        tokio::spawn(async move {
            while let Some(item) = stream.next().await {
                if let StreamItem::Event { event, .. } = item {
                    watcher.lock().expect("the events").push(*event);
                }
            }
        });
        let started = servo_agent_core::start(session, hosted, Children::new(), fanout);
        Self {
            session: started.session,
            closer: started.closer,
            sink,
            seen,
            provider,
            dir,
        }
    }

    async fn close(self) {
        self.closer
            .close(EndReason::Completed)
            .await
            .expect("the session ends");
        std::fs::remove_dir_all(&self.dir).ok();
    }

    /// Wait for a payload the session has not shown yet, or fail the test.
    async fn seen(&self, wanted: impl Fn(&EventPayload) -> bool) {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if self.live().iter().any(&wanted) {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("the session got there: {:?}", self.live()));
    }

    /// What a subscriber saw, in order: the log's records and the live output.
    fn live(&self) -> Vec<EventPayload> {
        self.seen
            .lock()
            .expect("the events")
            .iter()
            .map(|event| event.payload.clone())
            .collect()
    }

    async fn finished(&self) {
        self.seen(|payload| matches!(payload, EventPayload::ShellFinished { .. }))
            .await;
    }

    /// The types of everything the session wrote, in order.
    fn committed_types(&self) -> Vec<String> {
        self.sink
            .committed()
            .iter()
            .map(servo_agent_testkit::event_type)
            .collect()
    }

    fn results(&self) -> Vec<EventPayload> {
        self.sink
            .payloads()
            .into_iter()
            .filter(|payload| matches!(payload, EventPayload::ShellFinished { .. }))
            .collect()
    }
}

fn clock() -> String {
    "1970-01-01T00:00:00.000Z".to_owned()
}

/// The fanout a session writes through, which keeps what the log holds and
/// broadcasts the rest, and the emitter on it that the session and its hosted
/// handle share.
fn wiring<S: EventSink + 'static>(sink: &Arc<S>, history: Vec<Event>) -> (Arc<Fanout>, Emitter) {
    let fanout = Fanout::new(
        Arc::clone(sink) as Arc<dyn EventSink>,
        Arc::new(servo_agent_core::DiscardEvents),
        FANOUT_CAPACITY,
        history,
    );
    let emitter = Emitter::with_clock(Arc::clone(&fanout) as Arc<dyn EventSink>, clock);
    (fanout, emitter)
}

#[tokio::test]
async fn a_persons_command_runs_through_the_handle_and_the_model_reads_it_next() {
    let rig = Rig::open("golden", vec![Script::Deltas(text_reply("noted"))]).await;

    let shell_id = rig
        .session
        .run_shell("printf 'hi\\n'")
        .await
        .expect("the command starts");
    assert!(shell_id.as_str().starts_with("shell_"), "{shell_id}");
    rig.finished().await;

    // The log holds its start and its end; the output went to the stream only.
    assert_eq!(
        rig.committed_types(),
        ["session.created", "shell.started", "shell.finished"]
    );
    let types: Vec<String> = rig
        .live()
        .iter()
        .map(|payload| {
            serde_json::to_value(payload).unwrap()["type"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    let at = |kind: &str| types.iter().position(|seen| seen == kind);
    assert!(
        at("shell.started") < at("shell.output") && at("shell.output") < at("shell.finished"),
        "{types:?}"
    );

    let turn = rig
        .session
        .send(servo_agent_plugin_sdk::Input::new("what did that print?"))
        .await
        .expect("a turn");
    let outcome = rig.session.wait_idle().await.expect("the turn ends");
    assert_eq!(
        (outcome.turn_id, outcome.reason),
        (turn, TurnReason::Completed)
    );

    // The next request carries it, ahead of the question, as a message the person said.
    let request = &rig.provider.requests()[0];
    assert_eq!(request.messages.len(), 2, "{:?}", request.messages);
    assert!(
        request.messages[0]
            .text()
            .starts_with("<shell command=\"printf 'hi\\n'\">\nexit=0 "),
        "{:?}",
        request.messages[0]
    );
    assert!(request.messages[0].text().ends_with("s\nhi\n</shell>"));
    assert_eq!(request.messages[1], Message::user("what did that print?"));
    let snapshot = rig.session.snapshot().await.expect("the log folds");
    assert_eq!(
        snapshot.messages[..2],
        request.messages[..],
        "the fold reads what the live request carried"
    );
    // The request cites the command's message by the id its record carries, which
    // is what lets a replay of the request find the transcript it was built from.
    let (count, hash) = rig
        .sink
        .payloads()
        .into_iter()
        .find_map(|payload| match payload {
            EventPayload::ModelRequest {
                message_count,
                message_ids_hash,
                ..
            } => Some((message_count, message_ids_hash)),
            _ => None,
        })
        .expect("a request was made");
    let ids: Vec<_> = snapshot.ids.iter().flatten().cloned().collect();
    assert_eq!(count, 2);
    assert_eq!(
        hash,
        servo_agent_plugin_sdk::message_ids_hash(ids[..2].iter())
    );
    rig.close().await;
}

#[tokio::test]
async fn a_turn_sent_while_a_command_runs_waits_for_it() {
    let rig = Rig::open("queue", vec![Script::Deltas(text_reply("noted"))]).await;
    rig.session
        .run_shell("sleep 0.5; echo late")
        .await
        .expect("the command starts");

    let turn = tokio::time::timeout(
        Duration::from_secs(5),
        rig.session.send(servo_agent_plugin_sdk::Input::new("go")),
    )
    .await
    .expect("a send is queued, not held for the command")
    .expect("a turn");
    assert!(
        !rig.committed_types().contains(&"turn.started".to_owned()),
        "the turn has not begun while the command holds the session"
    );
    let outcome = rig.session.wait_idle().await.expect("the turn ends");
    assert_eq!(outcome.turn_id, turn);

    let types = rig.committed_types();
    let at = |kind: &str| types.iter().position(|seen| seen == kind).expect(kind);
    assert!(at("shell.finished") < at("turn.started"), "{types:?}");
    assert!(
        rig.provider.requests()[0].messages[0]
            .text()
            .contains("late"),
        "the turn that waited reads what the command printed"
    );
    rig.close().await;
}

/// A turn owns the session while it runs, so the command is refused rather than
/// committed between the model's call and its result.
#[tokio::test]
async fn a_command_is_refused_while_a_turn_runs() {
    let gate = Arc::new(tokio::sync::Notify::new());
    let rig = Rig::open(
        "refused",
        vec![Script::Gated(text_reply("slow"), Arc::clone(&gate))],
    )
    .await;
    rig.session
        .send(servo_agent_plugin_sdk::Input::new("one"))
        .await
        .expect("a turn");

    let refused = rig
        .session
        .run_shell("echo no")
        .await
        .expect_err("a turn is running");
    assert!(
        matches!(&refused, Error::Invalid(message) if message.contains("the session is busy")),
        "{refused:?}"
    );
    gate.notify_one();
    rig.session.wait_idle().await.expect("the turn ends");
    assert!(rig.results().is_empty(), "nothing was recorded or run");
    rig.close().await;
}

#[tokio::test]
async fn a_second_command_is_refused_while_one_runs_and_allowed_after() {
    let rig = Rig::open("second", Vec::new()).await;
    let first = rig.session.run_shell("sleep 30").await.expect("a command");

    let refused = rig
        .session
        .run_shell("echo no")
        .await
        .expect_err("one is running");
    assert!(matches!(refused, Error::Invalid(_)), "{refused:?}");

    rig.session.interrupt().await.expect("an interrupt");
    rig.finished().await;
    let second = rig
        .session
        .run_shell("echo yes")
        .await
        .expect("the session is free again");
    assert_ne!(first, second);
    rig.close().await;
}

/// An interrupt reaches the process group through the handle, the way it does for
/// a model's command, and the result says a person stopped it.
#[tokio::test]
async fn an_interrupt_stops_the_command_and_the_session_is_idle_again() {
    let rig = Rig::open("interrupt", Vec::new()).await;
    rig.session
        .run_shell("echo begun; sleep 30")
        .await
        .expect("the command starts");
    rig.seen(|payload| {
        matches!(payload, EventPayload::Transient(TransientPayload::ShellOutput { data, .. }) if data.contains("begun"))
    })
    .await;

    rig.session.interrupt().await.expect("an interrupt");
    rig.finished().await;

    let results = rig.results();
    let [
        EventPayload::ShellFinished {
            outcome:
                servo_agent_plugin_sdk::protocol::ExecOutcome {
                    interrupted,
                    timed_out,
                    duration_ms,
                    output_inline,
                    ..
                },
            ..
        },
    ] = results.as_slice()
    else {
        panic!("one result: {results:?}");
    };
    assert!(*interrupted && !timed_out);
    assert!(
        *duration_ms < 10_000,
        "stopped, not waited out: {duration_ms}"
    );
    assert_eq!(output_inline, "begun\n");
    // `interrupt` answers an idle session too, and the session takes another.
    rig.session
        .run_shell("echo again")
        .await
        .expect("idle again");
    rig.close().await;
}

/// A surface that asks whether the session is busy is told so while a command
/// runs: a model switch or a reload would otherwise land under it.
#[tokio::test]
async fn the_session_is_busy_until_the_command_ends() {
    let rig = Rig::open("busy", Vec::new()).await;
    rig.session
        .run_shell("sleep 0.5")
        .await
        .expect("the command starts");

    assert!(
        tokio::time::timeout(Duration::from_millis(100), rig.session.wait_idle())
            .await
            .is_err(),
        "`wait_idle` is pending while the command runs"
    );
    let reload = rig.session.reload().await.expect_err("not while it runs");
    assert!(reload.to_string().contains("busy"), "{reload}");

    rig.finished().await;
    // Idle again; no turn has ended, so there is none to report.
    let outcome = tokio::time::timeout(Duration::from_secs(5), rig.session.wait_idle())
        .await
        .expect("idle once the command ends");
    assert!(matches!(outcome, Err(Error::Invalid(_))), "{outcome:?}");
    rig.close().await;
}

/// Ending the session stops the command it is running, and the log says so.
#[tokio::test]
async fn closing_the_session_stops_a_running_command() {
    let rig = Rig::open("close", Vec::new()).await;
    rig.session
        .run_shell("sleep 30")
        .await
        .expect("the command starts");
    rig.seen(|payload| matches!(payload, EventPayload::ShellStarted { .. }))
        .await;

    tokio::time::timeout(
        Duration::from_secs(10),
        rig.closer.close(EndReason::Interrupted),
    )
    .await
    .expect("the close does not wait out the command")
    .expect("the session ends");

    assert!(matches!(
        rig.results().as_slice(),
        [EventPayload::ShellFinished {
            outcome: servo_agent_plugin_sdk::protocol::ExecOutcome {
                interrupted: true,
                ..
            },
            ..
        }]
    ));
    std::fs::remove_dir_all(&rig.dir).ok();
}

/// The model's view of the command is an edit away from gone, like any message of
/// the person's, and a resume shows the model what the live session did.
#[tokio::test]
async fn an_edit_can_drop_a_commands_message_and_a_resume_agrees() {
    let rig = Rig::open(
        "edit",
        vec![
            Script::Deltas(text_reply("one")),
            Script::Deltas(text_reply("two")),
            Script::Deltas(text_reply("three")),
        ],
    )
    .await;
    rig.session
        .run_shell("echo hello")
        .await
        .expect("a command");
    rig.finished().await;

    let context = rig.session.context().await.expect("the context");
    let msg_id = rig
        .sink
        .payloads()
        .into_iter()
        .find_map(|payload| match payload {
            EventPayload::ShellFinished { msg_id, .. } => Some(msg_id),
            _ => None,
        })
        .expect("the result");
    assert!(
        context
            .entries
            .iter()
            .any(|entry| entry.id == msg_id && entry.role == "user"),
        "an edit can name the command's message: {:?}",
        context.entries
    );

    rig.session
        .send(servo_agent_plugin_sdk::Input::new("first"))
        .await
        .expect("a turn");
    rig.session.wait_idle().await.expect("done");
    assert!(
        rig.provider.requests()[0].messages[0]
            .text()
            .contains("echo hello"),
        "the model reads it until it is dropped"
    );

    rig.session
        .edit_context(ContextEdit::drop_messages(vec![msg_id]))
        .await
        .expect("the edit is accepted");
    rig.session
        .send(servo_agent_plugin_sdk::Input::new("second"))
        .await
        .expect("a turn");
    rig.session.wait_idle().await.expect("done");
    // What a new process would find on disk before the third question is asked.
    let log = rig.sink.committed();
    rig.session
        .send(servo_agent_plugin_sdk::Input::new("third"))
        .await
        .expect("a turn");
    rig.session.wait_idle().await.expect("done");
    let live = rig.provider.requests().last().unwrap().messages.clone();
    assert!(
        live.iter()
            .all(|message| !message.text().contains("echo hello")),
        "{live:?}"
    );

    // A new process opens the stored log and asks the same thing.
    let resumed_provider = ScriptedProvider::always(Script::Deltas(text_reply("three")));
    let sink = RecordingSink::new();
    let mut resumed = Session::resume(
        settings(&rig.dir),
        prompt(&rig.dir),
        resumed_provider.clone(),
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&rig.dir)),
        sink.emitter(),
        &StoredLog {
            events: log,
            dropped_bytes: 0,
        },
        servo_agent_core::ResumeFindings::default(),
    );
    resumed.set_context_policy(Arc::new(EditContextPolicy));
    resumed
        .send("third", &tokio_util::sync::CancellationToken::new())
        .await
        .expect("the resumed turn");
    assert_eq!(
        resumed_provider.requests().last().unwrap().messages,
        live,
        "the resumed request is the live one"
    );
    rig.close().await;
}

/// The process died with a command running: the resume closes it, the model is
/// told what became of it, and no id a later record takes is one already used.
#[tokio::test]
async fn a_command_the_process_died_in_is_closed_at_the_resume_and_numbering_goes_on() {
    let first = Rig::open("died", Vec::new()).await;
    let started = first
        .session
        .run_shell("sleep 30")
        .await
        .expect("a command");
    first
        .seen(|payload| matches!(payload, EventPayload::ShellStarted { .. }))
        .await;
    let log: Vec<_> = first.sink.committed();
    first.session.interrupt().await.expect("tidy up");
    first.finished().await;

    // What the next run finds: the log as it stood when the process died.
    let provider = ScriptedProvider::new([Script::Deltas(text_reply("welcome back"))]);
    let sink = RecordingSink::new();
    let wired = wiring(&sink, log.clone());
    let dir = first.dir.clone();
    let shell = Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&dir));
    let reconciled = shell.reconcile();
    let resumed = Session::resume(
        settings(&dir),
        prompt(&dir),
        provider.clone(),
        shell,
        wired.1.clone(),
        &StoredLog {
            events: log,
            dropped_bytes: 0,
        },
        servo_agent_core::ResumeFindings {
            left_behind: reconciled.reaped,
            unsettled: !reconciled.failed.is_empty(),
            descendants: Vec::new(),
            background: None,
        },
    );
    let rig = Rig::drive(resumed, wired, Arc::clone(&sink), provider, dir);

    let written = sink.committed();
    let EventPayload::ShellFinished {
        shell_id,
        msg_id,
        outcome:
            servo_agent_plugin_sdk::protocol::ExecOutcome {
                interrupted,
                output_inline,
                ..
            },
        ..
    } = &written[0].payload
    else {
        panic!("the resume closes the command first: {written:?}");
    };
    assert_eq!(shell_id, &started);
    assert!(interrupted);
    assert!(
        output_inline.contains("servo was killed"),
        "{output_inline}"
    );

    rig.session
        .send(servo_agent_plugin_sdk::Input::new("carry on"))
        .await
        .expect("a turn");
    rig.session.wait_idle().await.expect("done");
    let messages = &rig.provider.requests()[0].messages;
    assert_eq!(messages.len(), 2, "{messages:?}");
    assert!(
        messages[0]
            .text()
            .starts_with("<shell command=\"sleep 30\">\ninterrupted by user\nservo was killed"),
        "{:?}",
        messages[0]
    );

    // A command run now is numbered above everything the log already used.
    let next = rig
        .session
        .run_shell("echo after")
        .await
        .expect("a command");
    let number = |id: &str| id.rsplit('_').next().unwrap().parse::<u64>().unwrap();
    assert!(
        number(next.as_str()) > number(msg_id.as_str()),
        "{next} follows {msg_id}"
    );
    rig.finished().await;
    let ids: Vec<String> = sink
        .committed()
        .iter()
        .filter_map(|event| match &event.payload {
            EventPayload::ShellFinished { msg_id, .. } => Some(msg_id.to_string()),
            EventPayload::UserMessage { msg_id, .. } => Some(msg_id.to_string()),
            _ => None,
        })
        .collect();
    let unique: std::collections::BTreeSet<_> = ids.iter().collect();
    assert_eq!(unique.len(), ids.len(), "no message id is reused: {ids:?}");
    rig.close().await;
}

/// A log that took the start and then died takes the result with it, and nothing is
/// broadcast that the log did not take first, so no event would tell a frontend the
/// command is over. The session ends instead, which its stream says.
#[tokio::test]
async fn a_log_that_dies_after_the_command_started_ends_the_session() {
    let dir = tempdir("dying");
    let provider = ScriptedProvider::new(Vec::new());
    let dying = DyingSink::when(|payload| matches!(payload, EventPayload::ShellFinished { .. }));
    let wired = wiring(&dying, Vec::new());
    let session = Session::start(
        settings(&dir),
        prompt(&dir),
        provider.clone(),
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&dir)),
        wired.1.clone(),
    );
    let rig = Rig::drive(session, wired, RecordingSink::new(), provider, dir);

    let mut stream = rig.session.subscribe(None).await.expect("a stream");
    rig.session
        .run_shell("echo hi")
        .await
        .expect("the start was logged, so the command starts");
    tokio::time::timeout(Duration::from_secs(10), async {
        while stream.next().await.is_some() {}
    })
    .await
    .expect("the stream ends with the session");
    assert_eq!(dying.types(), ["session.created", "shell.started"]);
}

/// The handle a frontend drives answers with the prompt its session published,
/// which it reads for itself: the handle a command holds has no such call.
#[tokio::test]
async fn a_started_session_reports_the_prompt_it_published() {
    let rig = Rig::open("published-prompt", Vec::new()).await;

    let report = rig
        .session
        .system_prompt()
        .await
        .expect("the session published its prompt");

    assert_eq!(report.text, prompt(&rig.dir).text());
    rig.close().await;
}
