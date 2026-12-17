//! A session behind a handle, driven in a task of its own.
//!
//! The frontend talks to nothing but the handle: it sends turns, subscribes to
//! what happens, and asks for the log back. That the session is a `Session` owned
//! by another task, and that a call waits while the turn before it runs, is the
//! part these tests are for.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures::stream::StreamExt as _;
use servo_agent_core::{
    BlobStore, Children, Emitter, EventSink, FANOUT_CAPACITY, Fanout, LocalExecutor, Prompt,
    RetryPolicy, SYSTEM_PROMPT_WARN_LIMIT, Session, SessionSettings, Shell, ShellSettings, fold,
    render,
};
use servo_agent_sdk::{EndReason, Error, SessionHandle};
use servo_agent_sdk::{EventPayload, PromptEnv, TurnReason};
use servo_agent_testkit::{FakeSession, RecordingSink, Script, ScriptedProvider, text_reply};

fn settings(cwd: &Path) -> SessionSettings {
    SessionSettings {
        session_id: "sess_actor".into(),
        parent_id: None,
        depth: 0,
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
    }
}

fn prompt(cwd: &Path) -> Prompt {
    render(
        &PromptEnv::new("linux", "x86_64", cwd.display().to_string(), "2026-12-09"),
        &servo_agent_sdk::Contributions::default(),
        &[],
        SYSTEM_PROMPT_WARN_LIMIT,
    )
}

/// A session started through the actor, with the sink it writes through.
struct Driven {
    session: Arc<dyn SessionHandle>,
    closer: servo_agent_core::Closer,
    sink: Arc<RecordingSink>,
    _dir: PathBuf,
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
        let dir = tempdir();
        let cwd = dir.clone();
        let sink = RecordingSink::new();
        let provider = ScriptedProvider::new(script);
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
        settings.blobs = blobs;
        let session = Session::start(
            settings,
            prompt(&cwd),
            provider,
            Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(cwd)),
            Emitter::with_clock(Arc::clone(&fanout) as Arc<dyn EventSink>, || {
                "1970-01-01T00:00:00.000Z".to_owned()
            }),
        );
        let hosted = Arc::new(FakeSession::new());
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
        .send("say hello")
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
        .send("a question")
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
        .send("a question")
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
    let first = driven.session.send("one").await.expect("the first starts");
    let second = tokio::time::timeout(Duration::from_secs(5), driven.session.send("two"))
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
        _dir,
    } = driven;
    let ended = Arc::clone(&sink);
    let sender = Arc::clone(&session);
    sender
        .send("for as long as you like")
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
    fn write(&self, _bytes: &[u8]) -> servo_agent_sdk::Result<servo_agent_sdk::BlobRef> {
        Err(Error::Other("no room on the disk".to_owned()))
    }
}

/// A turn can fail without a model failure to name it: here the reply came back
/// and its raw bytes could not be stored. The reason goes into the log, so the
/// frontend says what went wrong instead of only exiting with a code.
#[tokio::test]
async fn a_turn_that_failed_without_a_model_error_says_why() {
    let driven = Driven::stored(
        vec![Script::Deltas(text_reply("an answer"))],
        Some(Arc::new(NoRoom)),
    )
    .await;
    if driven.session.send("a question").await.is_ok() {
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
        session.send("too late").await.is_err(),
        "the session is gone, and saying so is the handle's job"
    );
}

#[tokio::test]
async fn the_handle_reports_the_log_the_recorder_saw() {
    let driven = Driven::open(["an answer"]).await;
    driven
        .session
        .send("a question")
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
