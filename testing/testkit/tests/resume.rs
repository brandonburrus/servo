//! Resuming a stored session: the log as found on disk is what the next turn is
//! built from, including the turn a dead process left unfinished.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use servo_agent_core::{
    Children, DiscardEvents, Emitter, EventSink, FANOUT_CAPACITY, Fanout, LocalExecutor,
    NewSession, Prompt, ResumeFindings, RetryPolicy, SYSTEM_PROMPT_WARN_LIMIT, Session,
    SessionSettings, SessionStore, Shell, ShellSettings, StoredLog, fold, render,
};
use servo_agent_plugin_sdk::{
    CallId, Delivery, EndReason, Event, EventPayload, Message, PromptEnv, TurnReason,
};
use servo_agent_testkit::{
    FakeSession, RecordingSink, Script, ScriptedProvider, text_reply, tool_calls_reply,
};
use tokio_util::sync::CancellationToken;

fn tempdir(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "servo-resume-{name}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("a temporary directory");
    path
}

fn settings(cwd: &Path, model: &str) -> SessionSettings {
    SessionSettings {
        session_id: "sess_1".into(),
        parent_id: None,
        depth: 0,
        automation: None,
        purpose: None,
        handed_off_from: None,
        source: None,
        cwd: cwd.display().to_string(),
        model: model.to_owned(),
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

fn shell(cwd: &Path) -> Shell {
    Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(cwd))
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

fn listing_call(cwd: &Path) -> String {
    serde_json::json!({
        "command": "printf hello",
        "description": "Print a greeting",
        "dir": cwd.display().to_string(),
    })
    .to_string()
}

/// The log as a killed process would leave it: everything up to and including the
/// last event of `until`.
fn sliced(events: &[Event], until: fn(&EventPayload) -> bool) -> Vec<Event> {
    let end = events
        .iter()
        .position(|event| until(&event.payload))
        .expect("the event to cut at");
    events[..=end].to_vec()
}

fn is_tool_started(payload: &EventPayload) -> bool {
    matches!(payload, EventPayload::ToolStarted { .. })
}

#[tokio::test]
async fn a_turn_cut_mid_command_resumes_with_the_call_marked_interrupted() {
    let dir = tempdir("interrupted");
    let cwd = dir.clone();
    let arguments = listing_call(&dir);

    // A turn that got as far as starting the command, and no further.
    let provider = ScriptedProvider::new([
        Script::Deltas(tool_calls_reply(&[("call_1", "bash", &arguments)])),
        Script::Deltas(text_reply("done")),
    ]);
    let first = RecordingSink::new();
    let mut session = Session::start(
        settings(&cwd, "test-model"),
        prompt(&cwd),
        provider.clone(),
        shell(&cwd),
        first.emitter(),
    );
    session
        .send("say hello", &CancellationToken::new())
        .await
        .expect("a turn");

    let log = sliced(&first.committed(), is_tool_started);
    let recovered = StoredLog {
        events: log.clone(),
        dropped_bytes: 17,
    };
    drop(session);

    // What the next run sees: the same log, and a model that answers in text.
    let resumed_provider = ScriptedProvider::always(Script::Deltas(text_reply("resumed")));
    let second = RecordingSink::new();
    let shell = shell(&cwd);
    let reconciled = shell.reconcile();
    let left_behind = reconciled.reaped;
    let mut resumed = Session::resume(
        settings(&cwd, "test-model"),
        prompt(&cwd),
        resumed_provider.clone(),
        shell,
        second.emitter(),
        &recovered,
        ResumeFindings {
            left_behind,
            unsettled: !reconciled.failed.is_empty(),
            ..ResumeFindings::default()
        },
    );

    // The transcript the dead turn had already produced is back, with the call it
    // never answered closed as an interrupt. The call had started and no verdict
    // answered for it, so it also says its outcome is unknown: silence would read
    // as "it never ran" and invite the same command a second time.
    let messages = resumed.messages();
    assert_eq!(messages.len(), 3, "{messages:?}");
    assert_eq!(messages[0], Message::user("say hello"));
    assert_eq!(messages[1].tool_calls().len(), 1);
    let Message::Tool { tool_call_id, .. } = &messages[2] else {
        panic!(
            "the unanswered call is closed with a result: {:?}",
            messages[2]
        );
    };
    assert_eq!(tool_call_id, &CallId::from("call_1"));
    let content = messages[2].text();
    assert!(content.starts_with("interrupted by user"), "{content}");
    assert!(content.contains("outcome is unknown"), "{content}");

    // The repair went into the log, numbered after it, and the resume is recorded.
    let written = second.committed();
    assert_eq!(
        written[0].seq(),
        Some(log.len() as u64 + 1),
        "numbering continues after the log"
    );
    assert!(matches!(
        written[0].payload,
        EventPayload::ToolFinished {
            outcome: servo_agent_plugin_sdk::protocol::ExecOutcome {
                interrupted: true,
                ..
            },
            ..
        }
    ));
    assert!(matches!(
        written[1].payload,
        EventPayload::TurnFinished {
            reason: TurnReason::Interrupted,
            ..
        }
    ));
    match &written[2].payload {
        EventPayload::SessionResumed {
            recovered_events,
            dropped_bytes,
            model,
            provider,
            ..
        } => {
            assert_eq!(*recovered_events, log.len() as u64 + 2);
            assert_eq!(*dropped_bytes, 17);
            assert_eq!(model, &None, "the model did not change");
            assert_eq!(provider, &None);
        }
        other => panic!("expected session.resumed, got {other:?}"),
    }

    // And the next turn is a conversation the provider will accept: one result
    // for every call the assistant announced.
    resumed
        .send("go on", &CancellationToken::new())
        .await
        .expect("a turn after resuming");
    let request = resumed_provider.requests();
    let sent = &request[0].messages;
    let calls: Vec<_> = sent
        .iter()
        .filter_map(|message| match message {
            Message::Assistant { .. } => Some(message.tool_calls().into_iter()),
            _ => None,
        })
        .flatten()
        .collect();
    let results: Vec<_> = sent
        .iter()
        .filter_map(|message| match message {
            Message::Tool { tool_call_id, .. } => Some(tool_call_id),
            _ => None,
        })
        .collect();
    assert_eq!(calls.len(), results.len());
    assert_eq!(results, [&"call_1".into()]);
}

#[tokio::test]
async fn a_stored_session_resumes_where_the_log_stopped() {
    let dir = tempdir("stored");
    let cwd = dir.clone();
    let store = SessionStore::at(dir.join("home"));
    let arguments = listing_call(&dir);

    let provider = ScriptedProvider::new([
        Script::Deltas(tool_calls_reply(&[("call_1", "bash", &arguments)])),
        Script::Deltas(text_reply("done")),
    ]);
    let open = Arc::new(
        store
            .create(NewSession {
                cwd: cwd.display().to_string(),
                model: "test-model".to_owned(),
                provider: "test".to_owned(),
                api: "chat_completions".to_owned(),
                servo_version: "0.0.0".to_owned(),
            })
            .expect("a new session"),
    );
    let id = open.meta().id;
    let forward = RecordingSink::new();
    let mut session = Session::start(
        settings(&cwd, "test-model"),
        prompt(&cwd),
        provider,
        shell(&cwd),
        Emitter::new(open.sink(forward.clone())),
    );
    session
        .send("say hello", &CancellationToken::new())
        .await
        .expect("a turn");
    let written = forward.committed().len();
    let transcript = session.messages();
    drop(session);
    drop(open);

    // A new process opens the same directory and continues.
    let open = Arc::new(store.open(&id).expect("the stored session"));
    assert_eq!(open.events().len(), written, "the log survived the close");
    let provider = ScriptedProvider::always(Script::Deltas(text_reply("again")));
    let shell = shell(&cwd);
    let reconciled = shell.reconcile();
    let left_behind = reconciled.reaped;
    let mut resumed = Session::resume(
        settings(&cwd, "test-model"),
        prompt(&cwd),
        provider.clone(),
        shell,
        Emitter::new(open.sink(Arc::new(DiscardEvents))),
        &open.log(),
        ResumeFindings {
            left_behind,
            unsettled: !reconciled.failed.is_empty(),
            ..ResumeFindings::default()
        },
    );
    assert_eq!(resumed.messages(), transcript, "the transcript came back");
    resumed
        .send("and again", &CancellationToken::new())
        .await
        .expect("a turn after resuming");
    let after = resumed.messages();
    drop(resumed);
    drop(open);

    // The folded log agrees with the live transcript, which is what makes a resume
    // safe to repeat.
    let open = Arc::new(store.open(&id).expect("the stored session"));
    let log = open.events();
    let snapshot = fold(log.iter().cloned());
    assert_eq!(snapshot.messages, after);
    assert_eq!(
        snapshot.turns.last().and_then(|turn| turn.reason),
        Some(TurnReason::Completed)
    );
    // A clean turn needed no repair: the only thing the resume added is the record
    // of it.
    let added: Vec<_> = log[written..]
        .iter()
        .map(servo_agent_testkit::event_type)
        .collect();
    assert_eq!(
        added,
        [
            "session.resumed",
            "user.message",
            "turn.started",
            "model.request",
            "model.response",
            "turn.finished",
        ]
    );
    // The turn it just ran is finished, so there is nothing in flight.
    assert_eq!(
        open.meta().status,
        servo_agent_plugin_sdk::SessionStatus::Idle
    );
    assert_eq!(open.meta().title.as_deref(), Some("say hello"));
}

#[tokio::test]
async fn a_resume_over_a_clean_log_asks_the_model_for_nothing_extra() {
    let dir = tempdir("clean");
    let sink = RecordingSink::new();
    let events = {
        let provider = ScriptedProvider::always(Script::Deltas(text_reply("hi")));
        let mut session = Session::start(
            settings(&dir, "test-model"),
            prompt(&dir),
            provider,
            shell(&dir),
            sink.emitter(),
        );
        session
            .send("hello", &CancellationToken::new())
            .await
            .expect("a turn");
        sink.committed()
    };

    let provider = ScriptedProvider::always(Script::Deltas(text_reply("hi again")));
    let resumed_sink = RecordingSink::new();
    let shell = shell(&dir);
    let reconciled = shell.reconcile();
    let left_behind = reconciled.reaped;
    let resumed = Session::resume(
        settings(&dir, "other-model"),
        prompt(&dir),
        provider,
        shell,
        resumed_sink.emitter(),
        &StoredLog::from_slice(&events),
        ResumeFindings {
            left_behind,
            unsettled: !reconciled.failed.is_empty(),
            ..ResumeFindings::default()
        },
    );

    // The model changed, so the resume records which one this run uses.
    let written = resumed_sink.committed();
    assert_eq!(written.len(), 1, "a finished turn needs no repair");
    match &written[0].payload {
        EventPayload::SessionResumed { model, .. } => {
            assert_eq!(model.as_deref(), Some("other-model"));
        }
        other => panic!("expected session.resumed, got {other:?}"),
    }
    assert_eq!(resumed.messages(), fold(events.clone()).messages);
}

/// A resume that starts a turn, and a second that starts another, must not reissue
/// an id the log already used: `turn_2` twice would make the log ambiguous.
#[tokio::test]
async fn a_resumed_session_does_not_reissue_an_id() {
    let dir = tempdir("ids");
    let sink = RecordingSink::new();
    let events = {
        let provider = ScriptedProvider::always(Script::Deltas(text_reply("one")));
        let mut session = Session::start(
            settings(&dir, "test-model"),
            prompt(&dir),
            provider,
            shell(&dir),
            sink.emitter(),
        );
        session
            .send("first", &CancellationToken::new())
            .await
            .expect("a turn");
        sink.committed()
    };

    let provider = ScriptedProvider::always(Script::Deltas(text_reply("two")));
    let resumed_sink = RecordingSink::new();
    let shell = shell(&dir);
    let reconciled = shell.reconcile();
    let left_behind = reconciled.reaped;
    let mut resumed = Session::resume(
        settings(&dir, "test-model"),
        prompt(&dir),
        provider,
        shell,
        resumed_sink.emitter(),
        &StoredLog::from_slice(&events),
        ResumeFindings {
            left_behind,
            unsettled: !reconciled.failed.is_empty(),
            ..ResumeFindings::default()
        },
    );
    resumed
        .send("second", &CancellationToken::new())
        .await
        .expect("a turn");

    let mut turns: Vec<String> = events
        .iter()
        .chain(resumed_sink.committed().iter())
        .filter_map(|event| match &event.payload {
            EventPayload::TurnStarted { turn_id } => Some(turn_id.to_string()),
            _ => None,
        })
        .collect();
    let count = turns.len();
    turns.sort();
    turns.dedup();
    assert_eq!(turns.len(), count, "turn ids are unique: {turns:?}");
}

/// Words steered into a turn are in the log where the model read them, so a
/// session resumed from that log reads the same conversation, and the next
/// request carries it ahead of whatever the person says next.
#[tokio::test]
async fn a_resumed_session_reads_steered_input_where_the_live_turn_did() {
    let dir = tempdir("steered");
    let cwd = dir.clone();
    let store = SessionStore::at(dir.join("home"));
    let gate = Arc::new(tokio::sync::Notify::new());
    let provider = ScriptedProvider::new([
        Script::Gated(text_reply("first"), Arc::clone(&gate)),
        Script::Deltas(text_reply("second")),
    ]);
    let open = Arc::new(
        store
            .create(NewSession {
                cwd: cwd.display().to_string(),
                model: "test-model".to_owned(),
                provider: "test".to_owned(),
                api: "chat_completions".to_owned(),
                servo_version: "0.0.0".to_owned(),
            })
            .expect("a new session"),
    );
    let id = open.meta().id;
    let fanout = Fanout::new(
        open.append_only(),
        Arc::new(DiscardEvents),
        FANOUT_CAPACITY,
        Vec::new(),
    );
    let session = Session::start(
        settings(&cwd, "test-model"),
        prompt(&cwd),
        provider.clone(),
        shell(&cwd),
        Emitter::new(Arc::clone(&fanout) as Arc<dyn EventSink>),
    );
    let started = servo_agent_core::start(
        session,
        Arc::new(FakeSession::new(servo_agent_core::fold)),
        Children::new(),
        fanout,
    );

    let first = started
        .session
        .send(servo_agent_plugin_sdk::Input::new("hello"))
        .await
        .expect("it starts");
    let delivery = started
        .session
        .steer(servo_agent_plugin_sdk::Input::new("use the v2 api"))
        .await
        .expect("the session takes it");
    assert_eq!(delivery, Delivery::Steered(first));
    gate.notify_one();
    started.session.wait_idle().await.expect("the turn ends");
    // What the model read on the round that carried the steered words.
    let live = provider.requests()[1].messages.clone();
    started
        .closer
        .close(EndReason::Completed)
        .await
        .expect("the session ends");
    drop(started);
    drop(open);

    let open = Arc::new(store.open(&id).expect("the stored session"));
    let log = open.events();
    assert!(
        log.iter().any(|event| matches!(
            &event.payload,
            EventPayload::UserMessage { steered: true, .. }
        )),
        "the log says which message was steered in"
    );
    let provider = ScriptedProvider::always(Script::Deltas(text_reply("third")));
    let shell = shell(&cwd);
    let reconciled = shell.reconcile();
    let mut resumed = Session::resume(
        settings(&cwd, "test-model"),
        prompt(&cwd),
        provider.clone(),
        shell,
        Emitter::new(open.sink(Arc::new(DiscardEvents))),
        &open.log(),
        ResumeFindings {
            left_behind: reconciled.reaped,
            unsettled: !reconciled.failed.is_empty(),
            ..ResumeFindings::default()
        },
    );

    let transcript = resumed.messages();
    assert_eq!(
        &transcript[..live.len()],
        &live[..],
        "the resumed conversation opens with exactly what the model read when it was steered"
    );
    assert_eq!(
        transcript,
        fold(log.iter().cloned()).messages,
        "and it is what the folded log says"
    );
    resumed
        .send("and again", &CancellationToken::new())
        .await
        .expect("a turn after resuming");
    let asked = provider.requests();
    assert_eq!(
        &asked[0].messages[..transcript.len()],
        &transcript[..],
        "the next request carries the steered words ahead of the new input"
    );
    assert_eq!(asked[0].messages.len(), transcript.len() + 1);
}

#[tokio::test]
async fn a_fork_resumes_on_the_transcript_up_to_its_turn() {
    let dir = tempdir("fork");
    let cwd = dir.clone();
    let store = SessionStore::at(dir.join("home"));
    let arguments = listing_call(&dir);

    // Two turns on a stored session: the first runs a command, the second does not.
    let provider = ScriptedProvider::new([
        Script::Deltas(tool_calls_reply(&[("call_1", "bash", &arguments)])),
        Script::Deltas(text_reply("done")),
        Script::Deltas(text_reply("second answer")),
    ]);
    let open = Arc::new(
        store
            .create(NewSession {
                cwd: cwd.display().to_string(),
                model: "test-model".to_owned(),
                provider: "test".to_owned(),
                api: "chat_completions".to_owned(),
                servo_version: "0.0.0".to_owned(),
            })
            .expect("a new session"),
    );
    let source = open.meta().id;
    open.write_blob(prompt(&cwd).text().as_bytes())
        .expect("the prompt is stored");
    let mut settings_with_blobs = settings(&cwd, "test-model");
    settings_with_blobs.blobs = Some(Arc::clone(&open) as Arc<dyn servo_agent_core::BlobStore>);
    let mut session = Session::start(
        settings_with_blobs,
        prompt(&cwd),
        provider,
        shell(&cwd),
        Emitter::new(open.sink(Arc::new(DiscardEvents))),
    );
    session
        .send("say hello", &CancellationToken::new())
        .await
        .expect("the first turn");
    let after_first = session.messages();
    session
        .send("second question", &CancellationToken::new())
        .await
        .expect("the second turn");
    drop(session);
    drop(open);
    let source_log = std::fs::read(store.dir(&source).expect("dir").join("events.jsonl"))
        .expect("the source log");

    let forked = store.fork(&source, Some(1)).expect("a fork at turn 1");
    assert_eq!(
        std::fs::read(store.dir(&source).expect("dir").join("events.jsonl"))
            .expect("the source log"),
        source_log,
        "forking wrote nothing to the source"
    );

    // The fork opens on its own and continues from the end of turn 1.
    let open = Arc::new(store.open(&forked.id).expect("the fork"));
    let kept = open.events().len();
    let provider = ScriptedProvider::always(Script::Deltas(text_reply("branched")));
    let shell = shell(&cwd);
    let reconciled = shell.reconcile();
    let mut resumed = Session::resume(
        settings(&cwd, "test-model"),
        prompt(&cwd),
        provider.clone(),
        shell,
        Emitter::new(open.sink(Arc::new(DiscardEvents))),
        &open.log(),
        ResumeFindings {
            left_behind: reconciled.reaped,
            unsettled: !reconciled.failed.is_empty(),
            ..ResumeFindings::default()
        },
    );
    assert_eq!(resumed.messages(), after_first, "the transcript of turn 1");
    resumed
        .send("another way", &CancellationToken::new())
        .await
        .expect("a turn on the fork");
    let sent = &provider.requests()[0].messages;
    assert_eq!(sent.len(), after_first.len() + 1);
    assert_eq!(&sent[..after_first.len()], after_first.as_slice());
    assert!(
        !sent.contains(&Message::user("second question")),
        "the turn after the fork point is not the fork's"
    );
    drop(resumed);
    drop(open);

    // The fork's log numbers on from what it kept, and mints no id it already
    // holds, so a context edit naming a message still names one message.
    let log = store.committed(&forked.id).expect("the fork's log");
    let seqs: Vec<u64> = log.iter().filter_map(|event| event.seq()).collect();
    assert_eq!(seqs, (1..=log.len() as u64).collect::<Vec<_>>());
    let mut ids: Vec<String> = log
        .iter()
        .filter_map(|event| match &event.payload {
            EventPayload::UserMessage { msg_id, .. } => Some(msg_id.to_string()),
            EventPayload::ModelResponse { msg_id, .. } => Some(msg_id.to_string()),
            _ => None,
        })
        .collect();
    let count = ids.len();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), count, "no message id was minted twice");
    assert!(log.len() > kept);
    assert!(matches!(
        log[kept].payload,
        EventPayload::SessionResumed { .. }
    ));
}
