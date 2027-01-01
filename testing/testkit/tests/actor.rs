//! A session behind a handle, driven in a task of its own.
//!
//! The frontend talks to nothing but the handle: it sends turns, subscribes to
//! what happens, and asks for the log back. That the session is a `Session` owned
//! by another task, and that a call waits while the turn before it runs, is the
//! part these tests are for.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::FutureExt as _;
use futures::stream::StreamExt as _;
use servo_agent_core::{
    BlobStore, Children, Emitter, EventSink, FANOUT_CAPACITY, Fanout, LocalExecutor, Prompt,
    RetryPolicy, SYSTEM_PROMPT_WARN_LIMIT, Session, SessionSettings, Shell, ShellSettings, fold,
    render,
};
use servo_agent_plugin_sdk::{
    Attachment, BoxStream, ContentPart, Delivery, EndReason, Error, Input, Message, ModelDelta,
    ModelRequest, Provider, QueueId, RegisteredHook, SessionCtx, SessionHandle, SessionRef,
    StreamItem, TextDelta, UserMessageAnswer, UserMessageHook, UserMessageInput, WatchFrom,
    WireRequest,
};
use servo_agent_plugin_sdk::{EventPayload, PromptEnv, TransientPayload, TurnReason};
use servo_agent_testkit::{
    FakeSession, MemoryBlobs, RecordingSink, Script, ScriptedProvider, text_reply,
};

fn settings(cwd: &Path) -> SessionSettings {
    SessionSettings {
        session_id: "sess_actor".into(),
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
        params: serde_json::Map::new(),
        reasoning: servo_agent_core::ReasoningProfile::default(),
        reasoning_effort: None,
        providers: None,
        retry: RetryPolicy::immediate(),
        blobs: None,
        dispatcher: None,
        hooks: Vec::new(),
        hook_timeouts: std::collections::BTreeMap::new(),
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
struct Driven {
    session: Arc<dyn SessionHandle>,
    closer: servo_agent_core::Closer,
    sink: Arc<RecordingSink>,
    /// What the loop asked the model, in order.
    provider: Arc<ScriptedProvider>,
    _dir: PathBuf,
}

/// What a session is given beyond its model.
#[derive(Default)]
struct Setup {
    blobs: Option<Arc<dyn BlobStore>>,
    policy: Option<Arc<dyn servo_agent_plugin_sdk::ContextPolicy>>,
    reasoning: servo_agent_core::ReasoningProfile,
    hooks: Vec<RegisteredHook>,
    providers: Option<Arc<dyn servo_agent_core::Providers>>,
}

impl Driven {
    async fn open(answers: impl IntoIterator<Item = &'static str>) -> Self {
        Self::scripted(
            answers
                .into_iter()
                .map(|text| Script::Deltas(text_reply(text)))
                .collect::<Vec<_>>(),
        )
        .await
    }

    async fn scripted(script: Vec<Script>) -> Self {
        Self::stored(script, None).await
    }

    async fn stored(script: Vec<Script>, blobs: Option<Arc<dyn BlobStore>>) -> Self {
        Self::stored_with(script, blobs, None).await
    }

    async fn stored_with(
        script: Vec<Script>,
        blobs: Option<Arc<dyn BlobStore>>,
        policy: Option<Arc<dyn servo_agent_plugin_sdk::ContextPolicy>>,
    ) -> Self {
        Self::configured(script, blobs, policy, Default::default()).await
    }

    async fn configured(
        script: Vec<Script>,
        blobs: Option<Arc<dyn BlobStore>>,
        policy: Option<Arc<dyn servo_agent_plugin_sdk::ContextPolicy>>,
        reasoning: servo_agent_core::ReasoningProfile,
    ) -> Self {
        let setup = Setup {
            blobs,
            policy,
            reasoning,
            ..Setup::default()
        };
        Self::set_up(ScriptedProvider::new(script), setup).await
    }

    /// A session whose messages from a person are read by `hook` first.
    async fn screened(script: Vec<Script>, hook: &Arc<Screen>) -> Self {
        let hook = RegisteredHook::user_message("screen", Arc::clone(hook) as Arc<_>);
        let setup = Setup {
            hooks: vec![hook],
            ..Setup::default()
        };
        Self::set_up(ScriptedProvider::new(script), setup).await
    }

    async fn set_up(provider: Arc<ScriptedProvider>, setup: Setup) -> Self {
        let asked = Arc::clone(&provider) as Arc<dyn Provider>;
        Self::assembled(provider, asked, setup).await
    }

    /// A session whose model is `asked`.
    async fn through(asked: Arc<dyn Provider>) -> Self {
        Self::assembled(ScriptedProvider::new([]), asked, Setup::default()).await
    }

    async fn assembled(
        provider: Arc<ScriptedProvider>,
        asked: Arc<dyn Provider>,
        setup: Setup,
    ) -> Self {
        let dir = tempdir();
        let cwd = dir.clone();
        let sink = RecordingSink::new();
        // The log writes first and the broadcast second, as in a real session: the
        // recorder stands in for the store.
        let log: Arc<dyn EventSink> = Arc::clone(&sink) as Arc<dyn EventSink>;
        let fanout = Fanout::new(
            log,
            Arc::new(servo_agent_core::DiscardEvents),
            FANOUT_CAPACITY,
            Vec::new(),
        );
        let mut settings = settings(&cwd);
        settings.blobs = setup.blobs;
        settings.reasoning = setup.reasoning;
        settings.hooks = setup.hooks;
        settings.providers = setup.providers;
        let session = Session::start(
            settings,
            prompt(&cwd),
            asked,
            Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(cwd)),
            Emitter::with_clock(Arc::clone(&fanout) as Arc<dyn EventSink>, || {
                "1970-01-01T00:00:00.000Z".to_owned()
            }),
        );
        let session = match setup.policy {
            Some(policy) => session.with_context_policy(policy),
            None => session,
        };
        let hosted = Arc::new(FakeSession::new(servo_agent_core::fold));
        let started = servo_agent_core::start(session, hosted.clone(), Children::new(), fanout);
        assert_eq!(
            started.session.id(),
            hosted.id(),
            "the handle names the session the way the hosted one does"
        );
        Self {
            session: started.session,
            closer: started.closer,
            sink,
            provider,
            _dir: dir,
        }
    }

    async fn close(self) {
        self.closer
            .close(EndReason::Completed)
            .await
            .expect("the session ends");
    }
}

/// A hook that holds one message, and lets the others by.
struct Screen {
    holds: &'static str,
    held: tokio::sync::Notify,
    go: tokio::sync::Notify,
}

impl Screen {
    fn holding(text: &'static str) -> Arc<Self> {
        Arc::new(Self {
            holds: text,
            held: tokio::sync::Notify::new(),
            go: tokio::sync::Notify::new(),
        })
    }
}

#[async_trait::async_trait]
impl UserMessageHook for Screen {
    async fn call(
        &self,
        input: UserMessageInput,
        _: &SessionCtx,
    ) -> servo_agent_plugin_sdk::Result<UserMessageAnswer> {
        if input.input == self.holds {
            self.held.notify_one();
            self.go.notified().await;
        }
        Ok(UserMessageAnswer::unchanged())
    }
}

fn tempdir() -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "servo-actor-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::create_dir_all(&path).expect("a temporary directory");
    path
}

#[tokio::test]
async fn a_turn_sent_through_the_handle_runs_and_reports_its_text() {
    let driven = Driven::open(["hello there"]).await;
    let turn = driven
        .session
        .send(Input::new("say hello"))
        .await
        .expect("the turn starts");
    let outcome = driven.session.wait_idle().await.expect("the turn ends");
    assert_eq!(outcome.turn_id, turn, "the outcome names the turn it sent");
    assert_eq!(outcome.reason, TurnReason::Completed);
    assert!(
        outcome.text.contains("hello there"),
        "the outcome carries the reply: {}",
        outcome.text
    );
    driven.close().await;
}

#[tokio::test]
async fn the_snapshot_folds_what_the_session_committed() {
    let driven = Driven::open(["an answer"]).await;
    driven
        .session
        .send(Input::new("a question"))
        .await
        .expect("the turn starts");
    driven.session.wait_idle().await.expect("the turn ends");
    let snapshot = driven.session.snapshot().await.expect("the log is folded");
    assert_eq!(snapshot.turns.len(), 1, "one turn ran");
    assert_eq!(
        snapshot.messages.len(),
        2,
        "the question and the answer: {:?}",
        snapshot.messages
    );
    assert_eq!(
        snapshot.session.as_ref().map(|info| info.model.as_str()),
        Some("test-model"),
        "the snapshot is the opened session's, not a default"
    );
    driven.close().await;
}

#[tokio::test]
async fn a_subscriber_that_arrives_late_is_replayed_what_it_missed() {
    let driven = Driven::open(["an answer"]).await;
    driven
        .session
        .send(Input::new("a question"))
        .await
        .expect("the turn starts");
    driven.session.wait_idle().await.expect("the turn ends");
    let committed = driven.sink.committed();
    assert!(!committed.is_empty(), "the turn wrote something");

    let replay = driven.session.subscribe(Some(0)).await.expect("a stream");
    let items = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        replay.take(committed.len()).collect::<Vec<_>>(),
    )
    .await
    .expect("the replay is already there");
    assert_eq!(
        items.len(),
        committed.len(),
        "every committed event is replayed once"
    );
}

#[tokio::test]
async fn a_second_turn_queues_behind_the_one_that_is_running() {
    // The first reply is held, so the second call is made while a turn is in
    // flight rather than after it has already finished.
    let gate = Arc::new(tokio::sync::Notify::new());
    let driven = Driven::scripted(vec![
        Script::Gated(text_reply("first"), Arc::clone(&gate)),
        Script::Deltas(text_reply("second")),
    ])
    .await;
    let first = driven
        .session
        .send(Input::new("one"))
        .await
        .expect("the first starts");
    let second = tokio::time::timeout(
        Duration::from_secs(5),
        driven.session.send(Input::new("two")),
    )
    .await
    .expect("the second call returns without waiting for the turn ahead of it")
    .expect("the second starts");
    assert_ne!(first, second, "each call gets a turn of its own");
    assert!(
        !driven
            .sink
            .types()
            .iter()
            .any(|kind| kind == "turn.finished"),
        "the first turn is still running when the second call returns"
    );
    gate.notify_one();
    let outcome = driven.session.wait_idle().await.expect("both end");
    assert!(
        outcome.text.contains("second"),
        "the turn that ended last is the one reported: {}",
        outcome.text
    );
    let snapshot = driven.session.snapshot().await.expect("the log is folded");
    assert_eq!(
        snapshot
            .turns
            .iter()
            .map(|turn| turn.turn_id.clone())
            .collect::<Vec<_>>(),
        vec![first, second],
        "both turns ran, in the order they were sent"
    );
    driven.close().await;
}

#[tokio::test]
async fn interrupting_an_idle_session_is_not_an_error() {
    let driven = Driven::open(["unused"]).await;
    driven
        .session
        .interrupt()
        .await
        .expect("a cancel button pressed on an idle session");
    assert!(
        matches!(driven.session.wait_idle().await, Err(Error::Invalid(_))),
        "no turn has ended, so there is none to report"
    );
    driven.close().await;
}

#[tokio::test]
async fn a_turn_nobody_is_left_to_read_is_stopped_instead_of_run_to_the_end() {
    // A command that outlives the test if the turn is not cancelled.
    let driven = Driven::scripted(vec![Script::Deltas(servo_agent_testkit::tool_call_reply(
        "call_1",
        "bash",
        &serde_json::json!({"command": "sleep 60", "description": "A command"}).to_string(),
    ))])
    .await;
    let Driven {
        session,
        closer,
        sink,
        provider: _,
        _dir,
    } = driven;
    let ended = Arc::clone(&sink);
    let sender = Arc::clone(&session);
    sender
        .send(Input::new("for as long as you like"))
        .await
        .expect("the turn starts");
    drop(sender);
    wait_for(&sink, |payload| {
        matches!(payload, EventPayload::ToolStarted { .. })
    })
    .await;

    // Nothing holds a handle any more, so nobody can read the answer or ask for
    // the session to end: the turn is stopped rather than run for no one.
    drop(session);
    drop(closer);
    wait_for(&ended, |payload| {
        matches!(payload, EventPayload::TurnFinished { .. })
    })
    .await;
    assert!(
        ended.payloads().iter().any(|payload| matches!(
            payload,
            EventPayload::TurnFinished { reason, .. } if *reason != TurnReason::Completed
        )),
        "the turn was stopped where it stood, not run to the end"
    );
}

/// Wait for a payload the recording has not seen yet, or fail the test.
async fn wait_for(sink: &RecordingSink, wanted: impl Fn(&EventPayload) -> bool) {
    let deadline = std::time::Duration::from_secs(5);
    tokio::time::timeout(deadline, async {
        loop {
            if sink.payloads().iter().any(&wanted) {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("the session got there: {:?}", sink.payloads()));
}

/// Where a reply's raw bytes go, refusing every write.
#[derive(Debug)]
struct NoRoom;

impl BlobStore for NoRoom {
    fn write(
        &self,
        _bytes: &[u8],
    ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::BlobRef> {
        Err(Error::Other("no room on the disk".to_owned()))
    }

    fn read(
        &self,
        _blob: &servo_agent_plugin_sdk::BlobRef,
    ) -> servo_agent_plugin_sdk::Result<Vec<u8>> {
        Err(Error::Other("no room on the disk".to_owned()))
    }
}

struct OpaquePolicy;

impl servo_agent_plugin_sdk::ContextPolicy for OpaquePolicy {
    fn id(&self) -> &str {
        "opaque"
    }

    fn view(
        &self,
        snapshot: &servo_agent_plugin_sdk::SessionSnapshot,
    ) -> Vec<servo_agent_plugin_sdk::Message> {
        snapshot.messages.clone()
    }
}

/// A turn can fail without a model failure to name it: here the policy is not
/// replayable, so the messages the model would see are stored in a blob first,
/// and the store cannot take it. The reason goes into the log, so the frontend
/// says what went wrong instead of only exiting with a code.
#[tokio::test]
async fn a_turn_that_failed_without_a_model_error_says_why() {
    let driven = Driven::stored_with(
        vec![Script::Deltas(text_reply("an answer"))],
        Some(Arc::new(NoRoom)),
        Some(Arc::new(OpaquePolicy)),
    )
    .await;
    if driven.session.send(Input::new("a question")).await.is_ok() {
        let outcome = driven.session.wait_idle().await.expect("the turn ends");
        assert_eq!(outcome.reason, TurnReason::Error, "the turn failed");
    }
    let payloads = driven.sink.payloads();
    assert!(
        payloads.iter().any(|payload| matches!(
            payload,
            EventPayload::TurnFinished { reason, .. } if *reason == TurnReason::Error
        )),
        "the turn ended on the failure: {payloads:?}"
    );
    assert!(
        payloads.iter().any(
            |payload| matches!(payload, EventPayload::Warning { message, .. }
                if message.contains("no room on the disk"))
        ),
        "the failure is in the log and not only in the exit code: {payloads:?}"
    );
    driven.close().await;
}

#[tokio::test]
async fn a_closed_session_takes_no_more_turns() {
    let driven = Driven::open(["unused"]).await;
    let session = Arc::clone(&driven.session);
    driven.close().await;
    assert!(
        session.send(Input::new("too late")).await.is_err(),
        "the session is gone, and saying so is the handle's job"
    );
}

#[tokio::test]
async fn the_handle_reports_the_log_the_recorder_saw() {
    let driven = Driven::open(["an answer"]).await;
    driven
        .session
        .send(Input::new("a question"))
        .await
        .expect("the turn starts");
    driven.session.wait_idle().await.expect("the turn ends");
    let snapshot = driven.session.snapshot().await.expect("the log is folded");
    assert_eq!(
        fold(driven.sink.committed()).messages,
        snapshot.messages,
        "the handle reports the log and not a second reading of it"
    );
    driven.close().await;
}

/// A watcher is dragging a scrollback it may never read again. Waiting on a
/// broadcast the finished session can no longer send to would leave it hanging,
/// so its stream ends when the session does.
#[tokio::test]
async fn a_subscription_ends_when_the_session_is_closed() {
    let driven = Driven::open(["unused"]).await;
    let mut live = driven
        .session
        .subscribe(None)
        .await
        .expect("a live-only stream");
    driven.close().await;
    let next = tokio::time::timeout(std::time::Duration::from_secs(5), live.next())
        .await
        .expect("the stream ends rather than waiting on a session that is gone");
    assert!(next.is_none(), "a closed session has nothing more to say");
}

/// The close reason travels back to whoever asked for the close, so a frontend
/// that is waiting to shut down learns the teardown finished.
#[tokio::test]
async fn closing_reports_the_reason_it_was_given() {
    let driven = Driven::open(["unused"]).await;
    let session = Arc::clone(&driven.session);
    driven
        .closer
        .close(EndReason::Interrupted)
        .await
        .expect("the session ends");
    assert!(
        matches!(session.wait_idle().await, Err(Error::Other(_))),
        "the session is over, so it has no turn to hand back"
    );
}

/// A `bash` call for a scripted reply to ask for.
fn call(command: &str) -> Vec<servo_agent_plugin_sdk::ModelDelta> {
    servo_agent_testkit::tool_call_reply(
        "call_1",
        "bash",
        &serde_json::json!({"command": command, "description": "A command"}).to_string(),
    )
}

/// Every `user.message` the log holds: its text and whether it was steered in.
fn said(sink: &RecordingSink) -> Vec<(String, bool)> {
    sink.payloads()
        .into_iter()
        .filter_map(|payload| match payload {
            EventPayload::UserMessage {
                content, steered, ..
            } => match &content[..] {
                [servo_agent_plugin_sdk::ContentPart::Text { text }] => {
                    Some((text.clone(), steered))
                }
                other => panic!("one text part: {other:?}"),
            },
            _ => None,
        })
        .collect()
}

/// How each turn the log holds ended, in order.
fn endings(sink: &RecordingSink) -> Vec<TurnReason> {
    sink.payloads()
        .into_iter()
        .filter_map(|payload| match payload {
            EventPayload::TurnFinished { reason, .. } => Some(reason),
            _ => None,
        })
        .collect()
}

fn started_a_command(payload: &EventPayload) -> bool {
    matches!(payload, EventPayload::ToolStarted { .. })
}

/// Words steered into a running turn reach the model on its next request without
/// the turn restarting: one turn, the call's result, then the steered message.
#[tokio::test]
async fn input_steered_during_a_tool_round_reaches_the_model_inside_the_same_turn() {
    let gate = Arc::new(tokio::sync::Notify::new());
    let driven = Driven::scripted(vec![
        Script::Gated(call("true"), Arc::clone(&gate)),
        Script::Deltas(text_reply("done")),
    ])
    .await;
    let first = driven
        .session
        .send(Input::new("build it"))
        .await
        .expect("the turn starts");
    let asked = |payload: &EventPayload| matches!(payload, EventPayload::ModelRequest { .. });
    wait_for(&driven.sink, asked).await;

    let delivery = driven
        .session
        .steer(Input::new("use the v2 api"))
        .await
        .expect("the session takes it");
    assert_eq!(delivery, Delivery::Steered(first.clone()));
    gate.notify_one();
    let outcome = driven.session.wait_idle().await.expect("the turn ends");

    assert_eq!(outcome.turn_id, first, "it never became a turn of its own");
    assert_eq!(outcome.reason, TurnReason::Completed);
    assert_eq!(outcome.text, "done");
    assert_eq!(
        driven.sink.types(),
        [
            "session.created",
            "user.message",
            "turn.started",
            "model.request",
            "message.queued",
            "model.response",
            "tool.started",
            "tool.finished",
            "user.message",
            "model.request",
            "model.response",
            "turn.finished",
        ]
    );
    assert_eq!(
        said(&driven.sink),
        [
            ("build it".to_owned(), false),
            ("use the v2 api".to_owned(), true)
        ]
    );
    let requests = driven.provider.requests();
    assert_eq!(requests.len(), 2);
    let [
        servo_agent_plugin_sdk::Message::User { .. },
        servo_agent_plugin_sdk::Message::Assistant { .. },
        servo_agent_plugin_sdk::Message::Tool { .. },
        servo_agent_plugin_sdk::Message::User { content, .. },
    ] = &requests[1].messages[..]
    else {
        panic!("the second request: {:?}", requests[1].messages);
    };
    assert_eq!(
        content,
        &[servo_agent_plugin_sdk::ContentPart::Text {
            text: "use the v2 api".to_owned()
        }]
    );
    let snapshot = driven.session.snapshot().await.expect("the log is folded");
    assert_eq!(
        snapshot.messages.len(),
        5,
        "the steered message is part of the transcript a resume would rebuild"
    );
    driven.close().await;
}

/// A reply with no calls would have ended the turn. Input accepted before it was
/// decided is read first, so the turn goes on and answers it instead of finishing
/// with words the model never saw.
#[tokio::test]
async fn input_steered_while_the_last_reply_is_written_keeps_the_turn_going() {
    let gate = Arc::new(tokio::sync::Notify::new());
    let driven = Driven::scripted(vec![
        Script::Gated(text_reply("first"), Arc::clone(&gate)),
        Script::Deltas(text_reply("second")),
    ])
    .await;
    let first = driven
        .session
        .send(Input::new("hello"))
        .await
        .expect("it starts");

    let delivery = driven
        .session
        .steer(Input::new("and also this"))
        .await
        .expect("the session takes it");
    assert_eq!(delivery, Delivery::Steered(first));
    gate.notify_one();
    let outcome = driven.session.wait_idle().await.expect("the turn ends");

    assert_eq!(outcome.text, "second", "the steered words were answered");
    assert_eq!(driven.provider.attempts(), 2);
    assert_eq!(endings(&driven.sink), [TurnReason::Completed]);
    assert_eq!(
        driven
            .sink
            .types()
            .iter()
            .filter(|kind| *kind == "turn.started")
            .count(),
        1
    );
    driven.close().await;
}

/// With no turn running there is nothing to steer, so the input is a turn of its
/// own and the answer says so.
#[tokio::test]
async fn steering_an_idle_session_runs_the_input_as_a_turn_of_its_own() {
    let driven = Driven::open(["ok"]).await;

    let delivery = driven
        .session
        .steer(Input::new("hello"))
        .await
        .expect("the session takes it");
    let Delivery::Queued(turn) = delivery else {
        panic!("an idle session has no turn to steer: {delivery:?}");
    };
    let outcome = driven.session.wait_idle().await.expect("the turn ends");

    assert_eq!(outcome.turn_id, turn);
    assert_eq!(outcome.text, "ok");
    assert_eq!(
        said(&driven.sink),
        [("hello".to_owned(), false)],
        "a message that opens a turn is not marked steered"
    );
    driven.close().await;
}

/// A turn that ends before it reads what was steered into it does not lose the
/// words: they run next, as a turn of their own.
#[tokio::test]
async fn input_steered_into_a_turn_that_is_interrupted_runs_as_the_next_turn() {
    let driven = Driven::scripted(vec![
        Script::Deltas(call("sleep 60")),
        Script::Deltas(text_reply("handled")),
    ])
    .await;
    let first = driven
        .session
        .send(Input::new("start"))
        .await
        .expect("it starts");
    wait_for(&driven.sink, started_a_command).await;

    let delivery = driven
        .session
        .steer(Input::new("redo it"))
        .await
        .expect("the session takes it");
    assert_eq!(delivery, Delivery::Steered(first.clone()));
    driven.session.interrupt().await.expect("the turn is cut");
    let outcome = driven
        .session
        .wait_idle()
        .await
        .expect("the requeued turn ends");

    assert_ne!(outcome.turn_id, first, "the words became the next turn");
    assert_eq!(outcome.text, "handled");
    assert_eq!(
        endings(&driven.sink),
        [TurnReason::Interrupted, TurnReason::Completed]
    );
    assert_eq!(
        said(&driven.sink),
        [("start".to_owned(), false), ("redo it".to_owned(), false)],
        "committed when it ran as a turn, not before"
    );
    let notices: Vec<_> = driven
        .sink
        .events()
        .into_iter()
        .filter_map(|event| match event.payload {
            EventPayload::Transient(TransientPayload::SteeringRequeued { from_turn, turn_id }) => {
                Some((from_turn, turn_id))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        notices,
        [(first, outcome.turn_id.clone())],
        "a watcher is told where the unread steering went before the next turn starts"
    );
    driven.close().await;
}

/// The requeued words were typed while the turn was running, so they run before
/// a turn that was queued behind it, and the turns keep the order they were
/// typed in apart from that.
#[tokio::test]
async fn requeued_steering_runs_ahead_of_turns_queued_after_it() {
    let driven = Driven::scripted(vec![
        Script::Deltas(call("sleep 60")),
        Script::Deltas(text_reply("steered answer")),
        Script::Deltas(text_reply("queued answer")),
    ])
    .await;
    driven
        .session
        .send(Input::new("one"))
        .await
        .expect("it starts");
    wait_for(&driven.sink, started_a_command).await;
    let queued = driven
        .session
        .send(Input::new("two"))
        .await
        .expect("it queues");
    let delivery = driven
        .session
        .steer(Input::new("steered"))
        .await
        .expect("the session takes it");
    assert!(matches!(delivery, Delivery::Steered(_)), "{delivery:?}");

    driven.session.interrupt().await.expect("the turn is cut");
    let outcome = driven.session.wait_idle().await.expect("every turn ends");

    assert_eq!(outcome.turn_id, queued, "the queued turn ran last");
    assert_eq!(outcome.text, "queued answer");
    assert_eq!(
        said(&driven.sink),
        [
            ("one".to_owned(), false),
            ("steered".to_owned(), false),
            ("two".to_owned(), false)
        ]
    );
    driven.close().await;
}

/// Closing the session takes the unread words with it, and nobody waiting on the
/// session is left waiting for a turn that will never run.
#[tokio::test]
async fn closing_with_steered_input_unread_drops_it_and_releases_waiters() {
    let driven = Driven::scripted(vec![Script::Deltas(call("sleep 60"))]).await;
    driven
        .session
        .send(Input::new("start"))
        .await
        .expect("it starts");
    wait_for(&driven.sink, started_a_command).await;
    driven
        .session
        .steer(Input::new("too late"))
        .await
        .expect("the session takes it");

    driven
        .closer
        .close(EndReason::Completed)
        .await
        .expect("the session ends");

    assert!(
        matches!(
            tokio::time::timeout(Duration::from_secs(5), driven.session.wait_idle())
                .await
                .expect("a waiter is told rather than left waiting"),
            Err(Error::Other(_))
        ),
        "the session is over"
    );
    assert_eq!(driven.provider.attempts(), 1, "the unread words never ran");
    assert_eq!(said(&driven.sink), [("start".to_owned(), false)]);
}

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nnot really a picture";

fn picture() -> Attachment {
    Attachment::new("shot.png", PNG.to_vec())
}

fn with_picture(text: &str) -> Input {
    Input::new(text).with_attachments(vec![picture()])
}

/// The content of every user message, with whether it was steered.
fn contents(sink: &RecordingSink) -> Vec<(Vec<ContentPart>, bool)> {
    sink.payloads()
        .into_iter()
        .filter_map(|payload| match payload {
            EventPayload::UserMessage {
                content, steered, ..
            } => Some((content, steered)),
            _ => None,
        })
        .collect()
}

fn text_part(text: &str) -> ContentPart {
    ContentPart::Text {
        text: text.to_owned(),
    }
}

fn picture_part() -> ContentPart {
    let blob = MemoryBlobs::default().write(PNG).expect("memory has room");
    ContentPart::Image {
        media_type: "image/png".to_owned(),
        blob,
        name: Some("shot.png".to_owned()),
    }
}

/// A session with a blob store and one turn held open on a command, and the gate
/// that lets it go on.
async fn held_turn(
    reasoning: servo_agent_core::ReasoningProfile,
) -> (Driven, Arc<tokio::sync::Notify>) {
    let gate = Arc::new(tokio::sync::Notify::new());
    let driven = Driven::configured(
        vec![
            Script::Gated(call("true"), Arc::clone(&gate)),
            Script::Deltas(text_reply("done")),
        ],
        Some(Arc::new(MemoryBlobs::default())),
        None,
        reasoning,
    )
    .await;
    driven
        .session
        .send(Input::new("build it"))
        .await
        .expect("the turn starts");
    (driven, gate)
}

#[tokio::test]
async fn a_file_steered_into_a_running_turn_is_recorded_and_sent() {
    let (driven, gate) = held_turn(Default::default()).await;

    let delivery = driven
        .session
        .steer(with_picture("like this"))
        .await
        .expect("the session takes it");
    assert!(matches!(delivery, Delivery::Steered(_)), "{delivery:?}");
    gate.notify_one();
    driven.session.wait_idle().await.expect("the turn ends");

    let cited = vec![picture_part(), text_part("like this")];
    assert_eq!(
        contents(&driven.sink),
        [(vec![text_part("build it")], false), (cited.clone(), true)]
    );
    let requests = driven.provider.requests();
    assert!(
        matches!(
            requests[1].messages.last(),
            Some(Message::User { content, .. }) if *content == cited
        ),
        "the model reads the file on its next request: {:?}",
        requests[1].messages
    );
    driven.close().await;
}

#[tokio::test]
async fn a_refused_file_is_an_error_and_the_running_turn_never_reads_the_input() {
    let (driven, gate) = held_turn(Default::default()).await;

    let refused = driven
        .session
        .steer(Input::new("like this").with_attachments(vec![
            picture(),
            Attachment::new("notes.txt", b"just words".to_vec()),
        ]))
        .await;
    assert!(matches!(refused, Err(Error::Invalid(_))), "{refused:?}");
    gate.notify_one();
    driven.session.wait_idle().await.expect("the turn ends");

    assert_eq!(
        contents(&driven.sink),
        [(vec![text_part("build it")], false)],
        "nothing of the refused input was delivered"
    );
    driven.close().await;
}

#[tokio::test]
async fn a_file_the_model_does_not_take_is_refused_before_it_is_delivered() {
    let text_only = servo_agent_core::ReasoningProfile {
        parts: Some(Default::default()),
        ..Default::default()
    };
    let (driven, gate) = held_turn(text_only).await;

    let refused = driven.session.steer(with_picture("like this")).await;
    assert!(
        matches!(&refused, Err(Error::Invalid(why)) if why.contains("image")),
        "{refused:?}"
    );
    gate.notify_one();
    driven.session.wait_idle().await.expect("the turn ends");

    assert_eq!(contents(&driven.sink).len(), 1);
    driven.close().await;
}

#[tokio::test]
async fn a_file_steered_at_a_session_that_cannot_keep_it_is_refused() {
    let driven = Driven::open(["ok"]).await;

    let refused = driven.session.steer(with_picture("look")).await;
    assert!(
        matches!(&refused, Err(Error::Invalid(why)) if why.contains("blob store")),
        "{refused:?}"
    );

    assert!(
        driven.sink.types().is_empty(),
        "no turn ran: {:?}",
        driven.sink.types()
    );
    assert_eq!(driven.provider.attempts(), 0);
    driven.close().await;
}

#[tokio::test]
async fn a_file_steered_into_an_interrupted_turn_runs_with_the_next_turn() {
    let driven = Driven::stored(
        vec![
            Script::Deltas(call("sleep 60")),
            Script::Deltas(text_reply("handled")),
        ],
        Some(Arc::new(MemoryBlobs::default())),
    )
    .await;
    driven
        .session
        .send(Input::new("start"))
        .await
        .expect("it starts");
    wait_for(&driven.sink, started_a_command).await;
    driven
        .session
        .steer(with_picture("redo it"))
        .await
        .expect("the session takes it");

    driven.session.interrupt().await.expect("the turn is cut");
    driven
        .session
        .wait_idle()
        .await
        .expect("the requeued turn ends");

    assert_eq!(
        contents(&driven.sink).last(),
        Some(&(vec![picture_part(), text_part("redo it")], false))
    );
    driven.close().await;
}

/// The text of each message the session lists as waiting, with `>` on a steered one.
async fn waiting(session: &Arc<dyn SessionHandle>) -> Vec<String> {
    let watched = session
        .watch(WatchFrom::Newest(10))
        .await
        .expect("a frontend's handle can be watched");
    watched
        .moment
        .queue
        .iter()
        .map(|waits| format!("{}{}", if waits.steering { ">" } else { "" }, waits.text))
        .collect()
}

async fn named(session: &Arc<dyn SessionHandle>, text: &str) -> QueueId {
    let watched = session
        .watch(WatchFrom::Newest(10))
        .await
        .expect("a frontend's handle can be watched");
    watched
        .moment
        .queue
        .iter()
        .find(|waits| waits.text == text)
        .unwrap_or_else(|| panic!("{text} is listed: {:?}", watched.moment.queue))
        .id
        .clone()
}

/// A message is either run or taken back, and one that was taken back never reaches
/// the model.
#[tokio::test]
async fn a_queued_message_can_be_taken_back_before_its_turn() {
    let gate = Arc::new(tokio::sync::Notify::new());
    let driven = Driven::stored(
        vec![
            Script::Gated(text_reply("first"), Arc::clone(&gate)),
            Script::Deltas(text_reply("third")),
        ],
        Some(Arc::new(MemoryBlobs::default())),
    )
    .await;
    let file = Attachment::new("a.png", b"\x89PNG\r\n\x1a\n".to_vec());
    let edited = Input::new("two").with_attachments(vec![file]);
    for input in [Input::new("one"), edited.clone(), Input::new("three")] {
        driven.session.send(input).await.expect("it is taken");
    }
    assert_eq!(waiting(&driven.session).await, ["two", "three"]);

    let id = named(&driven.session, "two").await;
    let taken = driven.session.take_queued(&id).await.expect("it waits");
    assert_eq!(taken, edited, "as it was sent, its file included");
    assert_eq!(waiting(&driven.session).await, ["three"]);

    gate.notify_one();
    let outcome = driven.session.wait_idle().await.expect("the turns end");
    assert_eq!(outcome.text, "third");
    let texts: Vec<String> = said(&driven.sink)
        .into_iter()
        .map(|(text, _)| text)
        .collect();
    assert_eq!(texts, ["one", "three"]);
    assert!(waiting(&driven.session).await.is_empty());
    driven.close().await;
}

#[tokio::test]
async fn a_message_that_was_read_cannot_be_taken_back() {
    let gate = Arc::new(tokio::sync::Notify::new());
    let driven = Driven::scripted(vec![
        Script::Gated(text_reply("first"), Arc::clone(&gate)),
        Script::Deltas(text_reply("second")),
    ])
    .await;
    for text in ["one", "two"] {
        driven.session.send(Input::new(text)).await.expect("taken");
    }
    let id = named(&driven.session, "two").await;
    gate.notify_one();
    driven.session.wait_idle().await.expect("the turns end");
    for id in [id, QueueId::new("queue_99")] {
        let refused = driven.session.take_queued(&id).await.expect_err("it ran");
        assert!(matches!(refused, Error::Invalid(_)), "{refused}");
    }
    driven.close().await;
}

/// Nothing has to be handed over from the task that owns the session, so an asker that
/// goes away has either not asked yet or has the message.
#[tokio::test]
async fn a_message_is_taken_back_at_once_and_never_on_its_way() {
    let gate = Arc::new(tokio::sync::Notify::new());
    let driven = Driven::scripted(vec![
        Script::Gated(text_reply("first"), Arc::clone(&gate)),
        Script::Deltas(text_reply("last")),
    ])
    .await;
    driven.session.send(Input::new("go")).await.expect("starts");
    let steered = driven.session.steer(Input::new("now")).await;
    assert!(matches!(steered, Ok(Delivery::Steered(_))), "{steered:?}");
    for text in ["two", "three"] {
        driven.session.send(Input::new(text)).await.expect("queued");
    }
    for text in ["now", "two"] {
        let id = named(&driven.session, text).await;
        let taken = driven.session.take_queued(&id).now_or_never();
        let taken = taken.expect("it waits for nobody").expect("unread");
        assert_eq!(taken.text, text);
    }
    assert_eq!(waiting(&driven.session).await, ["three"]);

    gate.notify_one();
    driven.session.wait_idle().await.expect("the turns end");
    assert_eq!(
        said(&driven.sink),
        [("go".to_owned(), false), ("three".to_owned(), false)]
    );
    driven.close().await;
}

/// What the list shows is what can be taken back, also while the session is getting
/// ready to read it.
#[tokio::test]
async fn a_message_leaves_the_list_as_its_turn_comes_up() {
    let gate = Arc::new(tokio::sync::Notify::new());
    let screen = Screen::holding("two");
    let driven = Driven::screened(
        vec![
            Script::Gated(text_reply("first"), Arc::clone(&gate)),
            Script::Deltas(text_reply("second")),
        ],
        &screen,
    )
    .await;
    for text in ["one", "two"] {
        driven.session.send(Input::new(text)).await.expect("taken");
    }
    let id = named(&driven.session, "two").await;
    gate.notify_one();
    screen.held.notified().await;

    let listed = waiting(&driven.session).await;
    let taken = driven.session.take_queued(&id).await;
    assert!(matches!(taken, Err(Error::Invalid(_))), "{taken:?}");
    assert!(
        listed.is_empty(),
        "it is listed and was refused: {listed:?}"
    );

    screen.go.notify_one();
    let outcome = driven.session.wait_idle().await.expect("the turns end");
    assert_eq!(outcome.text, "second");
    driven.close().await;
}

/// Steered words a hook is still reading are listed, so they can be taken back. The
/// turn went on only to read them, so it is over.
#[tokio::test]
async fn a_steered_message_can_be_taken_back_while_a_hook_reads_it() {
    let gate = Arc::new(tokio::sync::Notify::new());
    let screen = Screen::holding("drop this");
    let driven = Driven::screened(
        vec![Script::Gated(text_reply("answer"), Arc::clone(&gate))],
        &screen,
    )
    .await;
    driven.session.send(Input::new("go")).await.expect("starts");
    let steered = driven.session.steer(Input::new("drop this")).await;
    assert!(matches!(steered, Ok(Delivery::Steered(_))), "{steered:?}");
    gate.notify_one();
    screen.held.notified().await;

    let id = named(&driven.session, "drop this").await;
    let taken = driven.session.take_queued(&id).await.expect("it is listed");
    assert_eq!(taken.text, "drop this");
    screen.go.notify_one();

    let outcome = driven.session.wait_idle().await.expect("the turn ends");
    assert_eq!(outcome.reason, TurnReason::Completed);
    assert_eq!(outcome.text, "answer");
    assert_eq!(driven.provider.attempts(), 1, "there was nothing to answer");
    assert_eq!(said(&driven.sink), [("go".to_owned(), false)]);
    driven.close().await;
}

/// A sender that is told its message is queued has let go of it, so what would stop
/// the message is found before that.
#[tokio::test]
async fn a_file_queued_at_a_session_that_cannot_keep_it_is_refused() {
    let gate = Arc::new(tokio::sync::Notify::new());
    let driven = Driven::scripted(vec![Script::Gated(text_reply("ok"), Arc::clone(&gate))]).await;
    driven.session.send(Input::new("go")).await.expect("starts");

    let refused = driven.session.send(with_picture("look")).await;
    assert!(
        matches!(&refused, Err(Error::Invalid(why)) if why.contains("blob store")),
        "{refused:?}"
    );

    assert!(waiting(&driven.session).await.is_empty());
    gate.notify_one();
    driven.session.wait_idle().await.expect("the turn ends");
    assert_eq!(said(&driven.sink), [("go".to_owned(), false)]);
    driven.close().await;
}

#[tokio::test]
async fn a_file_the_model_does_not_take_is_refused_before_it_is_queued() {
    let text_only = servo_agent_core::ReasoningProfile {
        parts: Some(Default::default()),
        ..Default::default()
    };
    let (driven, gate) = held_turn(text_only).await;

    let refused = driven.session.send(with_picture("look")).await;
    assert!(
        matches!(&refused, Err(Error::Invalid(why)) if why.contains("image")),
        "{refused:?}"
    );
    gate.notify_one();
    driven.session.wait_idle().await.expect("the turn ends");
    assert_eq!(contents(&driven.sink).len(), 1);
    driven.close().await;
}

/// A store that takes nothing until the test lets it.
#[derive(Debug)]
struct Slow(Mutex<std::sync::mpsc::Receiver<()>>);

impl BlobStore for Slow {
    fn write(
        &self,
        bytes: &[u8],
    ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::BlobRef> {
        let _ = self.0.lock().unwrap().recv();
        MemoryBlobs::default().write(bytes)
    }

    fn read(&self, _: &servo_agent_plugin_sdk::BlobRef) -> servo_agent_plugin_sdk::Result<Vec<u8>> {
        Err(Error::Other("nothing was kept".to_owned()))
    }
}

/// A surface that sends and then waits for idle is waiting for that turn, also while
/// the session is still putting its file away. One that lets go of the send has none.
#[tokio::test]
async fn a_message_counts_from_the_moment_it_is_sent() {
    let (go, wait) = std::sync::mpsc::channel();
    let driven = Driven::stored(Vec::new(), Some(Arc::new(Slow(Mutex::new(wait))))).await;
    let mut sending = driven.session.send(with_picture("look"));
    assert!(sending.as_mut().now_or_never().is_none());
    assert!(driven.session.activity().busy);
    drop(sending);
    assert!(!driven.session.activity().busy, "nothing was sent");
    go.send(()).expect("the store waits");
    driven.close().await;
}

/// Every model is the one the session has, and takes no file.
#[derive(Debug)]
struct Blind(Arc<ScriptedProvider>);

impl servo_agent_core::Providers for Blind {
    fn resolve(
        &self,
        model: &str,
    ) -> servo_agent_plugin_sdk::Result<(
        Arc<dyn Provider>,
        servo_agent_core::ModelChoice,
        servo_agent_core::ReasoningProfile,
    )> {
        let choice = servo_agent_core::ModelChoice {
            provider: "test".to_owned(),
            model: model.to_owned(),
            api: "chat_completions".to_owned(),
        };
        let blind = servo_agent_core::ReasoningProfile {
            parts: Some(Default::default()),
            ..Default::default()
        };
        Ok((Arc::clone(&self.0) as Arc<dyn Provider>, choice, blind))
    }
}

/// A model that was switched to while the message waited does not lose it: the file is
/// in the log, and the model is told of it in words.
#[tokio::test]
async fn a_queued_file_outlives_a_switch_to_a_model_that_does_not_take_it() {
    let gate = Arc::new(tokio::sync::Notify::new());
    let provider = ScriptedProvider::new(vec![
        Script::Gated(text_reply("first"), Arc::clone(&gate)),
        Script::Deltas(text_reply("second")),
    ]);
    let setup = Setup {
        blobs: Some(Arc::new(MemoryBlobs::default())),
        providers: Some(Arc::new(Blind(Arc::clone(&provider)))),
        ..Setup::default()
    };
    let driven = Driven::set_up(Arc::clone(&provider), setup).await;
    driven.session.send(Input::new("go")).await.expect("starts");
    driven
        .session
        .send(with_picture("look"))
        .await
        .expect("this model takes it");
    let switch = driven.session.set_model("blind");
    let (switched, ()) = tokio::join!(switch, async {
        tokio::task::yield_now().await;
        gate.notify_one();
    });
    switched.expect("it switches once the turn has ended");
    let outcome = driven.session.wait_idle().await.expect("the turns end");
    assert_eq!(
        (outcome.reason, outcome.text.as_str()),
        (TurnReason::Completed, "second")
    );
    assert_eq!(
        contents(&driven.sink).last(),
        Some(&(vec![picture_part(), text_part("look")], false))
    );
    let asked = format!("{:?}", provider.requests()[1].messages);
    assert!(asked.contains("omitted"), "{asked}");
    driven.close().await;
}

/// Words steered into a turn wait in its inbox, where they can still be taken back.
#[tokio::test]
async fn a_steered_message_is_listed_until_the_turn_reads_it() {
    let gate = Arc::new(tokio::sync::Notify::new());
    let driven = Driven::scripted(vec![
        Script::Gated(call("true"), Arc::clone(&gate)),
        Script::Deltas(text_reply("done")),
    ])
    .await;
    let first = driven.session.send(Input::new("go")).await.expect("starts");
    for text in ["drop this", "keep this"] {
        let delivery = driven.session.steer(Input::new(text)).await.expect("taken");
        assert_eq!(delivery, Delivery::Steered(first.clone()));
    }
    driven
        .session
        .send(Input::new("later"))
        .await
        .expect("queued");
    assert_eq!(
        waiting(&driven.session).await,
        [">drop this", ">keep this", "later"]
    );
    let id = named(&driven.session, "drop this").await;
    let taken = driven.session.take_queued(&id).await.expect("unread");
    assert_eq!(taken.text, "drop this");
    let id = named(&driven.session, "later").await;
    driven.session.take_queued(&id).await.expect("unread");

    gate.notify_one();
    let outcome = driven.session.wait_idle().await.expect("the turn ends");
    assert_eq!(outcome.turn_id, first, "taking back `later` left one turn");
    assert_eq!(
        said(&driven.sink),
        [("go".to_owned(), false), ("keep this".to_owned(), true)]
    );
    assert!(waiting(&driven.session).await.is_empty());
    driven.close().await;
}

/// An interrupted turn never reads what was steered into it, so the list shows it as
/// the next turn, and it keeps its name.
#[tokio::test]
async fn a_steered_message_the_turn_never_read_stays_listed_as_a_turn() {
    let gate = Arc::new(tokio::sync::Notify::new());
    let driven = Driven::scripted(vec![
        Script::Gated(text_reply("never"), Arc::new(tokio::sync::Notify::new())),
        Script::Gated(text_reply("answered"), Arc::clone(&gate)),
    ])
    .await;
    driven.session.send(Input::new("go")).await.expect("starts");
    driven
        .session
        .steer(Input::new("next"))
        .await
        .expect("taken");
    let mut events = driven.session.subscribe(None).await.expect("live");
    // A turn stopped before it asked leaves the first script for the turn after it.
    while driven.provider.attempts() == 0 {
        tokio::task::yield_now().await;
    }
    driven.session.interrupt().await.expect("it stops");
    let mut lists = Vec::new();
    while let Some(StreamItem::Event { event, .. }) = events.next().await {
        match event.payload {
            EventPayload::Transient(TransientPayload::QueueChanged { queue, .. }) => {
                lists.push(queue)
            }
            EventPayload::TurnStarted { .. } => break,
            _ => {}
        }
    }
    let [requeued, read] = &lists[..] else {
        panic!("it moved, and then its turn came up: {lists:?}");
    };
    assert!(read.is_empty());
    assert!(!requeued[0].steering, "it is a turn of its own now");
    assert_eq!(requeued[0].id, QueueId::new("queue_1"));
    gate.notify_one();
    driven.session.wait_idle().await.expect("the turn ends");
    driven.close().await;
}

/// A frontend that joins in the middle of a reply is given what it missed of it.
#[tokio::test]
async fn joining_in_the_middle_of_a_reply_gives_the_reply_so_far() {
    let (pieces, stream) = futures::channel::mpsc::unbounded();
    let driven = Driven::through(Arc::new(Fed(Mutex::new(Some(stream))))).await;
    driven.session.send(Input::new("go")).await.expect("starts");
    let mut events = driven.session.subscribe(None).await.expect("live");
    for text in ["one ", "two "] {
        pieces
            .unbounded_send(Ok(ModelDelta::Text(TextDelta::new(text))))
            .expect("the model is asked");
        next_piece(&mut events).await;
    }

    let mut watched = driven
        .session
        .watch(WatchFrom::Newest(10))
        .await
        .expect("live");
    assert!(driven.session.activity().busy);
    let [so_far] = &watched.moment.live[..] else {
        panic!("the pieces are joined: {:?}", watched.moment.live);
    };
    assert!(
        matches!(
            &so_far.payload,
            EventPayload::Transient(TransientPayload::ModelDelta { text: Some(text), .. })
                if text == "one two "
        ),
        "{so_far:?}"
    );
    for piece in text_reply("three") {
        pieces.unbounded_send(Ok(piece)).expect("the model goes on");
    }
    drop(pieces);
    let next = watched.events.next().await.expect("the next piece");
    assert!(
        matches!(
            &next,
            StreamItem::Event { event, .. } if matches!(
                &event.payload,
                EventPayload::Transient(TransientPayload::ModelDelta { text: Some(text), .. })
                    if text == "three"
            )
        ),
        "only what came after: {next:?}"
    );
    let outcome = driven.session.wait_idle().await.expect("the turn ends");
    let activity = driven.session.activity();
    assert!(!activity.busy);
    assert_eq!(activity.last.as_deref(), Some(&outcome));
    let again = driven.session.activity().last;
    assert!(
        Arc::ptr_eq(&activity.last.unwrap(), &again.unwrap()),
        "asking again copies no text"
    );
    let settled = driven
        .session
        .watch(WatchFrom::Newest(10))
        .await
        .expect("live");
    assert!(
        settled.moment.live.is_empty(),
        "the reply is in the log now"
    );
    let session = Arc::clone(&driven.session);
    driven.close().await;
    assert!(session.activity().ended);
}

/// Read on until a piece of the reply arrives.
async fn next_piece(events: &mut servo_agent_plugin_sdk::EventStream) {
    while let Some(StreamItem::Event { event, .. }) = events.next().await {
        if matches!(
            event.payload,
            EventPayload::Transient(TransientPayload::ModelDelta { .. })
        ) {
            return;
        }
    }
    panic!("the stream ended before the piece");
}

/// A provider whose reply arrives as the test feeds it.
struct Fed(Mutex<Option<futures::channel::mpsc::UnboundedReceiver<Result<ModelDelta, Error>>>>);

#[async_trait::async_trait]
impl Provider for Fed {
    fn id(&self) -> &str {
        "fed"
    }

    fn encode(&self, _: &ModelRequest) -> Result<WireRequest, Error> {
        Ok(WireRequest::new(Vec::new()))
    }

    fn encoder_version(&self) -> u32 {
        1
    }

    async fn send(
        &self,
        _: WireRequest,
        _: tokio_util::sync::CancellationToken,
    ) -> Result<BoxStream<'static, Result<ModelDelta, Error>>, Error> {
        let stream = self.0.lock().expect("one reader").take();
        Ok(stream.expect("the model is asked once").boxed())
    }
}
