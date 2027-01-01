//! The loop, end to end but in-process: a scripted model, a real local executor,
//! and the event log between them.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use servo_agent_core::{
    BashConfig, BlobStore, Emitter, LocalExecutor, NewSession, Prompt, ResumeFindings, RetryPolicy,
    SYSTEM_PROMPT_WARN_LIMIT, Session, SessionSettings, SessionStore, Shell, ShellSettings,
    StoredLog, fold, render, response,
};
use servo_agent_plugin_sdk::{Error, Provider};
use servo_agent_plugin_sdk::{
    EventPayload, FinishReason, Message, ModelDelta, PromptEnv, TurnReason, Usage,
};
use servo_agent_plugin_sdk::{ReasoningDelta, TextDelta};
use servo_agent_testkit::{
    DyingSink, FullSink, RecordingSink, Script, ScriptedProvider, text_reply, tool_calls_reply,
};
use tokio_util::sync::CancellationToken;

fn settings(cwd: &Path) -> SessionSettings {
    SessionSettings {
        session_id: "sess_1".into(),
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

fn open(cwd: &Path, provider: Arc<dyn Provider>, sink: &Arc<RecordingSink>) -> Session {
    Session::start(
        settings(cwd),
        prompt(cwd),
        provider,
        shell(cwd),
        sink.emitter(),
    )
}

#[tokio::test]
async fn a_turn_runs_the_call_and_asks_the_model_again() {
    let dir = tempdir();
    let sink = RecordingSink::new();
    let arguments = serde_json::json!({
        "command": "printf hello",
        "description": "Print a greeting",
        "dir": dir.display().to_string(),
    })
    .to_string();
    let provider = ScriptedProvider::new([
        Script::Deltas(tool_calls_reply(&[("call_1", "bash", &arguments)])),
        Script::Deltas(text_reply("done")),
    ]);
    let mut session = open(&dir, provider.clone(), &sink);

    let turn = session
        .send("say hello", &CancellationToken::new())
        .await
        .expect("a turn");

    assert_eq!(turn.reason, TurnReason::Completed);
    assert_eq!(
        sink.types(),
        [
            "session.created",
            "user.message",
            "turn.started",
            "model.request",
            "model.response",
            "tool.started",
            "tool.finished",
            "model.request",
            "model.response",
            "turn.finished",
        ]
    );

    let tool = sink
        .payloads()
        .into_iter()
        .find_map(|payload| match payload {
            EventPayload::ToolFinished {
                outcome:
                    servo_agent_plugin_sdk::protocol::ExecOutcome {
                        exit_code,
                        output_inline,
                        ..
                    },
                ..
            } => Some((exit_code, output_inline)),
            _ => None,
        })
        .expect("the call finished");
    assert_eq!(tool, (Some(0), "hello".to_owned()));

    // The second request carries the tool result: header plus output, exactly as
    // the fold renders it.
    let requests = provider.requests();
    assert_eq!(requests.len(), 2);
    let last = requests.last().expect("two requests");
    assert_eq!(last.messages.len(), 3);
    let result = last.messages[2].text();
    assert!(result.starts_with("exit=0"), "{result}");
    assert!(result.contains("hello"), "{result}");

    let snapshot = fold(sink.committed());
    assert_eq!(snapshot.messages.len(), 4);
    assert_eq!(snapshot.last_assistant_text().as_deref(), Some("done"));
}

#[tokio::test]
async fn several_calls_in_one_reply_run_in_order_and_each_gets_one_result() {
    let dir = tempdir();
    let sink = RecordingSink::new();
    let first = serde_json::json!({
        "command": "printf one",
        "description": "Print one",
        "timeout": 999_999,
    })
    .to_string();
    let second = serde_json::json!({
        "command": "printf two",
        "description": "Print two",
    })
    .to_string();
    let provider = ScriptedProvider::new([
        Script::Deltas(tool_calls_reply(&[
            ("call_1", "bash", &first),
            ("call_2", "bash", &second),
        ])),
        Script::Deltas(text_reply("done")),
    ]);
    let mut session = open(&dir, provider.clone(), &sink);

    let turn = session
        .send("do two things", &CancellationToken::new())
        .await
        .expect("a turn");

    assert_eq!(turn.reason, TurnReason::Completed);
    let payloads = sink.payloads();
    let started: Vec<u64> = payloads
        .iter()
        .filter_map(|payload| match payload {
            EventPayload::ToolStarted { timeout_s, .. } => Some(*timeout_s),
            _ => None,
        })
        .collect();
    // The log records the budget each call actually got, not the one it asked for.
    assert_eq!(
        started,
        [BashConfig::default().max_timeout_s, 120],
        "an over-long timeout is clamped, an omitted one is the default"
    );

    let finished: Vec<String> = payloads
        .into_iter()
        .filter_map(|payload| match payload {
            EventPayload::ToolFinished {
                call_id,
                outcome: servo_agent_plugin_sdk::protocol::ExecOutcome { output_inline, .. },
                ..
            } => Some(format!("{call_id}:{output_inline}")),
            _ => None,
        })
        .collect();
    assert_eq!(finished, ["call_1:one", "call_2:two"], "in the order given");

    // The next request is one assistant turn with two calls and two results,
    // which is what makes the conversation valid.
    let requests = provider.requests();
    let last = requests.last().expect("two requests");
    assert_eq!(last.messages.len(), 4);
    let snapshot = fold(sink.committed());
    assert_eq!(snapshot.messages.len(), 5);

    let live: Vec<String> = session.messages().iter().map(Message::text).collect();
    let folded: Vec<String> = snapshot.messages.iter().map(Message::text).collect();
    assert_eq!(live, folded, "the fold and the live transcript must agree");
}

#[tokio::test]
async fn a_truncated_reply_with_calls_runs_them_without_a_warning() {
    let dir = tempdir();
    let sink = RecordingSink::new();
    let arguments = serde_json::json!({
        "command": "printf hi",
        "description": "Print",
    })
    .to_string();
    let mut deltas = tool_calls_reply(&[("call_1", "bash", &arguments)]);
    deltas.pop();
    deltas.push(ModelDelta::Finish {
        finish_reason: FinishReason::new(FinishReason::LENGTH),
        usage: Usage::default(),
    });
    let provider =
        ScriptedProvider::new([Script::Deltas(deltas), Script::Deltas(text_reply("done"))]);
    let mut session = open(&dir, provider, &sink);

    let turn = session
        .send("run it", &CancellationToken::new())
        .await
        .expect("a turn");

    assert_eq!(turn.reason, TurnReason::Completed);
    let types = sink.types();
    assert!(
        !types.contains(&"session.warning".to_owned()),
        "a reply that asks for its work is not truncated, got {types:?}"
    );
    assert_eq!(
        types.iter().filter(|kind| *kind == "tool.finished").count(),
        1
    );
}

#[tokio::test]
async fn a_command_killed_by_a_signal_reaches_the_model_as_a_failure() {
    let dir = tempdir();
    let sink = RecordingSink::new();
    let arguments = serde_json::json!({
        "command": "kill -TERM $$",
        "description": "Kill the shell",
    })
    .to_string();
    let provider = ScriptedProvider::new([
        Script::Deltas(tool_calls_reply(&[("call_1", "bash", &arguments)])),
        Script::Deltas(text_reply("it died")),
    ]);
    let mut session = open(&dir, provider.clone(), &sink);

    session
        .send("kill it", &CancellationToken::new())
        .await
        .expect("a turn");

    let result = provider.requests().last().expect("two requests").messages[2].text();
    assert!(result.starts_with("exit=143"), "{result}");
    assert!(
        sink.payloads().iter().any(|payload| matches!(
            payload,
            EventPayload::ToolFinished {
                outcome: servo_agent_plugin_sdk::protocol::ExecOutcome {
                    exit_code: None,
                    signal: Some(15),
                    ..
                },
                ..
            }
        )),
        "the log keeps the signal"
    );
}

#[tokio::test]
async fn a_reply_with_no_calls_ends_the_turn() {
    let dir = tempdir();
    let sink = RecordingSink::new();
    let provider = ScriptedProvider::always(Script::Deltas(text_reply("nothing to do")));
    let mut session = open(&dir, provider.clone(), &sink);

    let turn = session
        .send("hi", &CancellationToken::new())
        .await
        .expect("a turn");

    assert_eq!(turn.reason, TurnReason::Completed);
    assert_eq!(provider.attempts(), 1);
    assert_eq!(
        sink.types(),
        [
            "session.created",
            "user.message",
            "turn.started",
            "model.request",
            "model.response",
            "turn.finished",
        ]
    );
}

#[tokio::test]
async fn a_truncated_reply_warns_on_its_way_out() {
    let dir = tempdir();
    let sink = RecordingSink::new();
    let truncated = vec![
        ModelDelta::Text(TextDelta::new("half a")),
        ModelDelta::Finish {
            finish_reason: FinishReason::new(FinishReason::LENGTH),
            usage: Usage::default(),
        },
    ];
    let provider = ScriptedProvider::always(Script::Deltas(truncated));
    let mut session = open(&dir, provider, &sink);

    let turn = session
        .send("write an essay", &CancellationToken::new())
        .await
        .expect("a turn");

    assert_eq!(turn.reason, TurnReason::Completed);
    let types = sink.types();
    assert!(
        types.contains(&"session.warning".to_owned()),
        "expected a warning, got {types:?}"
    );
}

#[tokio::test]
async fn a_retryable_failure_is_retried_and_reported() {
    let dir = tempdir();
    let sink = RecordingSink::new();
    let provider = ScriptedProvider::new([
        Script::Fail(Error::Connect("connection refused".to_owned())),
        Script::Deltas(text_reply("second time lucky")),
    ]);
    let mut session = open(&dir, provider.clone(), &sink);

    let turn = session
        .send("hi", &CancellationToken::new())
        .await
        .expect("a turn");

    assert_eq!(turn.reason, TurnReason::Completed);
    assert_eq!(provider.attempts(), 2);
    assert_eq!(
        sink.types(),
        [
            "session.created",
            "user.message",
            "turn.started",
            "model.request",
            "model.retry",
            "model.request",
            "model.response",
            "turn.finished",
        ]
    );
    let attempts: Vec<u32> = sink
        .payloads()
        .into_iter()
        .filter_map(|payload| match payload {
            EventPayload::ModelRequest { attempt, .. } => Some(attempt),
            _ => None,
        })
        .collect();
    assert_eq!(attempts, [1, 2]);
}

#[tokio::test]
async fn a_permanent_failure_ends_the_turn_with_an_error() {
    let dir = tempdir();
    let sink = RecordingSink::new();
    let provider = ScriptedProvider::new([Script::Fail(Error::Decode(
        "the body was not JSON".to_owned(),
    ))]);
    let mut session = open(&dir, provider.clone(), &sink);

    let error = session
        .send("hi", &CancellationToken::new())
        .await
        .expect_err("a decode failure is permanent");

    assert!(matches!(error, Error::Decode(_)));
    assert_eq!(provider.attempts(), 1);
    assert_eq!(
        sink.types(),
        [
            "session.created",
            "user.message",
            "turn.started",
            "model.request",
            "model.unfinished",
            "model.error",
            "turn.finished",
        ]
    );
}

#[tokio::test]
async fn a_call_that_will_not_parse_becomes_its_own_result() {
    let dir = tempdir();
    let sink = RecordingSink::new();
    let provider = ScriptedProvider::new([
        Script::Deltas(tool_calls_reply(&[("call_1", "bash", "{not json")])),
        Script::Deltas(text_reply("I will retry")),
    ]);
    let mut session = open(&dir, provider.clone(), &sink);

    session
        .send("run it", &CancellationToken::new())
        .await
        .expect("a turn");

    let result = {
        let requests = provider.requests();
        requests
            .last()
            .expect("two requests")
            .messages
            .last()
            .expect("a tool result")
            .text()
    };
    assert!(
        result.starts_with("invalid arguments: "),
        "unexpected result {result}"
    );
    assert_eq!(provider.attempts(), 2);
}

/// Nothing of what a person said is recorded, because nobody has read the provider's key
/// yet and it can be in there. What the harness says is, because nobody would say it again.
#[tokio::test]
async fn a_turn_cancelled_before_it_starts_records_only_what_the_harness_said() {
    let dir = tempdir();
    let sink = RecordingSink::new();
    let provider = ScriptedProvider::new([Script::Deltas(tool_calls_reply(&[(
        "call_1",
        "bash",
        r#"{"command":"printf hi","description":"Print"}"#,
    )]))]);
    let mut session = open(&dir, provider.clone(), &sink);
    let cancel = CancellationToken::new();
    cancel.cancel();

    let turn = session.send("go", &cancel).await.expect("a turn");

    assert_eq!(turn.reason, TurnReason::Interrupted);
    assert_eq!(provider.attempts(), 0);
    assert_eq!(
        sink.types(),
        ["session.created", "turn.started", "turn.finished"]
    );

    let turn = session.send_developer("a job ended", None, &cancel).await;

    assert_eq!(turn.expect("a turn").reason, TurnReason::Interrupted);
    assert_eq!(provider.attempts(), 0);
    assert_eq!(
        sink.types()[3..],
        ["developer.message", "turn.started", "turn.finished"]
    );
}

#[tokio::test]
async fn cancelling_between_the_reply_and_its_calls_leaves_a_valid_transcript() {
    let dir = tempdir();
    let sink = RecordingSink::new();
    let cancel = CancellationToken::new();
    let provider = ScriptedProvider::new([Script::DeltasThenCancel(
        tool_calls_reply(&[(
            "call_1",
            "bash",
            r#"{"command":"printf hi","description":"Print"}"#,
        )]),
        cancel.clone(),
    )]);
    let mut session = open(&dir, provider, &sink);

    let turn = session.send("go", &cancel).await.expect("a turn");

    assert_eq!(turn.reason, TurnReason::Interrupted);
    assert_eq!(
        sink.types(),
        [
            "session.created",
            "user.message",
            "turn.started",
            "model.request",
            "model.response",
            "tool.finished",
            "turn.finished",
        ]
    );
    // Every call the assistant announced has exactly one result, so the next
    // provider request would still be a valid conversation.
    let snapshot = fold(sink.committed());
    let tool = snapshot
        .messages
        .iter()
        .find(|message| matches!(message, Message::Tool { .. }))
        .expect("one synthesized tool result");
    assert_eq!(tool.text(), "interrupted by user");
}

/// A reply that breaks off keeps the text that arrived: a resume has to show what
/// the model said, and a turn that recorded nothing would say it said nothing.
#[tokio::test]
async fn a_reply_that_breaks_off_keeps_the_text_it_had() {
    let dir = tempdir();
    let sink = RecordingSink::new();
    let provider = ScriptedProvider::new([Script::DeltasThenFail(
        vec![ModelDelta::Text(TextDelta::new("half a thought"))],
        // What a streamed provider reports once a delta has been handed out:
        // a retry would repeat the text, so this is not retryable.
        Error::Other("the reply broke off: the connection dropped".to_owned()),
    )]);
    let mut session = open(&dir, provider, &sink);

    let error = session
        .send("say hello", &CancellationToken::new())
        .await
        .expect_err("the reply broke off");

    assert!(format!("{error}").contains("broke off"), "{error:?}");
    assert_eq!(
        sink.types(),
        [
            "session.created",
            "user.message",
            "turn.started",
            "model.request",
            "model.unfinished",
            "model.error",
            "model.response",
            "turn.finished",
        ]
    );
    assert_eq!(
        sink.payloads()
            .into_iter()
            .find_map(|payload| match payload {
                EventPayload::TurnFinished { reason, .. } => Some(reason),
                _ => None,
            }),
        Some(TurnReason::Error)
    );
    // The text is in the transcript, so a resume shows it, and the turn carries
    // no tool call it could not have answered.
    let snapshot = fold(sink.committed());
    let said = snapshot
        .messages
        .iter()
        .find(|message| matches!(message, Message::Assistant { .. }))
        .expect("the text that arrived is recorded");
    assert_eq!(said.text(), "half a thought");
    // A reply that broke off did not stop, so the record does not say it did: the
    // only thing it ended with is the failure.
    assert_eq!(
        sink.payloads()
            .into_iter()
            .find_map(|payload| match payload {
                EventPayload::ModelResponse { finish_reason, .. } => Some(finish_reason),
                _ => None,
            }),
        Some(FinishReason::new(FinishReason::ERROR))
    );
    assert!(
        sink.types().iter().all(|kind| kind != "tool.finished"),
        "an unfinished call is not run"
    );
}

fn tempdir() -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "servo-loop-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::create_dir_all(&path).expect("a temporary directory");
    path
}

/// A log that cannot be written ends the turn before the model is asked: a
/// request built on top of a hole in the record would resume wrong.
#[tokio::test]
async fn a_failing_log_stops_the_turn_before_the_model_is_asked() {
    let dir = tempdir();
    let provider = ScriptedProvider::always(Script::Deltas(text_reply("done")));
    let mut session = Session::start(
        settings(&dir),
        prompt(&dir),
        provider.clone(),
        shell(&dir),
        FullSink::emitter(),
    );

    let error = session
        .send("say hello", &CancellationToken::new())
        .await
        .expect_err("a session that cannot record its turn does not run one");

    assert!(matches!(error, Error::Other(_)), "{error:?}");
    assert!(
        provider.requests().is_empty(),
        "the model must not be asked when the log is gone"
    );
}

/// A log that works for the start of a turn and dies partway through stops the
/// turn too: the next request would be built on a record that lost the tool it
/// answered, and a resume would replay that hole.
#[tokio::test]
async fn a_log_that_dies_mid_turn_stops_before_the_next_request() {
    let dir = tempdir();
    let arguments = serde_json::json!({
        "command": "printf hello",
        "description": "Print a greeting",
        "dir": dir.display().to_string(),
    })
    .to_string();
    let provider = ScriptedProvider::new([
        Script::Deltas(tool_calls_reply(&[("call_1", "bash", &arguments)])),
        Script::Deltas(text_reply("done")),
    ]);
    let sink = DyingSink::when(|payload| matches!(payload, EventPayload::ToolFinished { .. }));
    let mut session = Session::start(
        settings(&dir),
        prompt(&dir),
        provider.clone(),
        shell(&dir),
        sink.emitter(),
    );

    let error = session
        .send("say hello", &CancellationToken::new())
        .await
        .expect_err("a turn whose result cannot be recorded does not continue");

    assert!(matches!(error, Error::Other(_)), "{error:?}");
    assert!(
        error.to_string().contains("could not be written"),
        "{error}"
    );
    assert_eq!(
        provider.requests().len(),
        1,
        "the turn stops before the second request, which would sit on a lost tool result"
    );
    assert_eq!(
        sink.types().last().map(String::as_str),
        Some("tool.started"),
        "the failure lands between the call and its result"
    );
}

/// A command whose start cannot be recorded is not run: it would change the
/// workspace with nothing in the log to say it did.
#[tokio::test]
async fn a_log_that_dies_on_tool_started_does_not_run_the_command() {
    let dir = tempdir();
    let marker = dir.join("ran");
    let _ = std::fs::remove_file(&marker);
    let arguments = serde_json::json!({
        "command": "printf ran > ran",
        "description": "Leave a marker",
        "dir": dir.display().to_string(),
    })
    .to_string();
    let provider = ScriptedProvider::new([
        Script::Deltas(tool_calls_reply(&[("call_1", "bash", &arguments)])),
        Script::Deltas(text_reply("done")),
    ]);
    let sink = DyingSink::when(|payload| matches!(payload, EventPayload::ToolStarted { .. }));
    let mut session = Session::start(
        settings(&dir),
        prompt(&dir),
        provider.clone(),
        shell(&dir),
        sink.emitter(),
    );

    let error = session
        .send("say hello", &CancellationToken::new())
        .await
        .expect_err("a call whose start cannot be recorded does not run");

    assert!(matches!(error, Error::Other(_)), "{error:?}");
    assert!(
        !marker.exists(),
        "the command must not run without its start in the log"
    );
    assert_eq!(
        provider.attempts(),
        1,
        "the turn stops after the first reply"
    );
}

/// A request the log could not take never reaches the network.
#[tokio::test]
async fn a_log_that_dies_on_model_request_does_not_ask_the_model() {
    let dir = tempdir();
    let provider = ScriptedProvider::always(Script::Deltas(text_reply("done")));
    let sink = DyingSink::when(|payload| matches!(payload, EventPayload::ModelRequest { .. }));
    let mut session = Session::start(
        settings(&dir),
        prompt(&dir),
        provider.clone(),
        shell(&dir),
        sink.emitter(),
    );

    let error = session
        .send("say hello", &CancellationToken::new())
        .await
        .expect_err("a request that cannot be recorded is not sent");

    assert!(matches!(error, Error::Other(_)), "{error:?}");
    assert_eq!(provider.attempts(), 0, "the request never reaches send");
    assert_eq!(
        sink.types().last().map(String::as_str),
        Some("turn.started"),
        "nothing is attempted after the hole"
    );
}

/// A reply whose finish cannot be recorded is a failure, not a completed turn.
#[tokio::test]
async fn a_log_that_dies_on_turn_finished_reports_the_storage_error() {
    let dir = tempdir();
    let provider = ScriptedProvider::always(Script::Deltas(text_reply("done")));
    let sink = DyingSink::when(|payload| matches!(payload, EventPayload::TurnFinished { .. }));
    let mut session = Session::start(
        settings(&dir),
        prompt(&dir),
        provider.clone(),
        shell(&dir),
        sink.emitter(),
    );

    let error = session
        .send("say hello", &CancellationToken::new())
        .await
        .expect_err("a turn it could not close is not a success");

    assert!(matches!(error, Error::Other(_)), "{error:?}");
    assert!(
        error.to_string().contains("could not be written"),
        "{error}"
    );
    assert_eq!(
        sink.types().last().map(String::as_str),
        Some("model.response"),
        "the failed turn.finished is the last attempt"
    );
}

/// A resume that only changes the provider records that change: the model in the
/// log is not the one the next run has to keep using.
#[tokio::test]
async fn a_provider_only_override_is_recorded_on_resume() {
    let dir = tempdir();
    let first = RecordingSink::new();
    let provider = ScriptedProvider::always(Script::Deltas(text_reply("done")));
    let mut session = Session::start(
        settings(&dir),
        prompt(&dir),
        provider,
        shell(&dir),
        first.emitter(),
    );
    session
        .send("hi", &CancellationToken::new())
        .await
        .expect("a turn");
    drop(session);

    let mut resumed = settings(&dir);
    resumed.provider = "other".to_owned();
    let second = RecordingSink::new();
    let shell = shell(&dir);
    let reconciled = shell.reconcile();
    let left_behind = reconciled.reaped;
    let _session = Session::resume(
        resumed,
        prompt(&dir),
        ScriptedProvider::always(Script::Deltas(text_reply("done"))),
        shell,
        second.emitter(),
        &StoredLog {
            events: first.committed(),
            dropped_bytes: 0,
        },
        ResumeFindings {
            left_behind,
            unsettled: !reconciled.failed.is_empty(),
            ..ResumeFindings::default()
        },
    );

    let recorded = second
        .payloads()
        .into_iter()
        .find_map(|payload| match payload {
            EventPayload::SessionResumed {
                model, provider, ..
            } => Some((model, provider)),
            _ => None,
        })
        .expect("the resume is recorded");
    assert_eq!(recorded, (None, Some("other".to_owned())));
}

/// Schema v4 records the reply's hash, not a second copy of bytes the event
/// already carries; reading it back verifies the inline blocks against it.
#[tokio::test]
async fn a_model_response_records_a_hash_not_a_blob() {
    let dir = tempdir();
    let store = SessionStore::at(dir.join("home"));
    let open = Arc::new(
        store
            .create(NewSession {
                cwd: dir.display().to_string(),
                model: "test-model".to_owned(),
                provider: "test".to_owned(),
                api: "chat_completions".to_owned(),
                servo_version: "0.0.0".to_owned(),
            })
            .expect("a new session"),
    );
    let sink = RecordingSink::new();
    let blobs: Arc<dyn BlobStore> = open.clone();
    let mut session = Session::start(
        SessionSettings {
            blobs: Some(blobs),
            ..settings(&dir)
        },
        prompt(&dir),
        ScriptedProvider::always(Script::Deltas(text_reply("stored"))),
        shell(&dir),
        Emitter::new(open.sink(sink.clone())),
    );
    session
        .send("say it", &CancellationToken::new())
        .await
        .expect("a turn");
    drop(session);

    let (reply_blob, reply_sha256, text) = sink
        .payloads()
        .into_iter()
        .find_map(|payload| match payload {
            EventPayload::ModelResponse {
                reply_blob,
                reply_sha256,
                blocks,
                interrupted: false,
                ..
            } => Some((
                reply_blob,
                reply_sha256,
                Message::assistant_blocks(blocks).text(),
            )),
            _ => None,
        })
        .expect("a recorded response");
    assert_eq!(text, "stored");
    assert!(
        reply_blob.is_none(),
        "schema v4 does not store a reply blob"
    );
    assert!(reply_sha256.is_some(), "schema v4 records the reply hash");

    let id = open.meta().id.clone();
    let seq = store
        .committed(&id)
        .expect("events")
        .into_iter()
        .find_map(|event| {
            matches!(event.payload, EventPayload::ModelResponse { .. })
                .then_some(event.seq())
                .flatten()
        })
        .expect("a recorded response event");
    let read = response(&store, &id, seq).expect("the hash verifies the inline reply");
    assert_eq!(read.text, "stored");
}

/// The hash covers Servo's parsed reply, not the wire: the inline blocks keep
/// the reasoning alongside the text and finish reason.
#[tokio::test]
async fn a_model_response_hash_covers_reasoning_and_the_effective_finish() {
    let dir = tempdir();
    let store = SessionStore::at(dir.join("home"));
    let open = Arc::new(
        store
            .create(NewSession {
                cwd: dir.display().to_string(),
                model: "test-model".to_owned(),
                provider: "test".to_owned(),
                api: "chat_completions".to_owned(),
                servo_version: "0.0.0".to_owned(),
            })
            .expect("a new session"),
    );
    let sink = RecordingSink::new();
    let blobs: Arc<dyn BlobStore> = open.clone();
    let reply = vec![
        ModelDelta::Reasoning(ReasoningDelta::new("think first")),
        ModelDelta::Text(TextDelta::new("answer")),
        ModelDelta::Finish {
            finish_reason: FinishReason::new(FinishReason::STOP),
            usage: Usage::new(3, 5, None, None),
        },
    ];
    let mut session = Session::start(
        SessionSettings {
            blobs: Some(blobs),
            ..settings(&dir)
        },
        prompt(&dir),
        ScriptedProvider::always(Script::Deltas(reply)),
        shell(&dir),
        Emitter::new(open.sink(sink.clone())),
    );
    session
        .send("think", &CancellationToken::new())
        .await
        .expect("a turn");
    drop(session);

    let reply_blob = sink
        .payloads()
        .into_iter()
        .find_map(|payload| match payload {
            EventPayload::ModelResponse {
                reply_blob,
                reply_sha256,
                ..
            } => Some((reply_blob, reply_sha256)),
            _ => None,
        })
        .expect("a recorded response");
    assert!(reply_blob.0.is_none());
    assert!(reply_blob.1.is_some());

    let id = open.meta().id.clone();
    let seq = store
        .committed(&id)
        .expect("events")
        .into_iter()
        .find_map(|event| {
            matches!(event.payload, EventPayload::ModelResponse { .. })
                .then_some(event.seq())
                .flatten()
        })
        .expect("a recorded response event");
    let read = response(&store, &id, seq).expect("the hash verifies the inline reply");
    assert_eq!(read.reasoning.as_deref(), Some("think first"));
    assert_eq!(read.text, "answer");
    assert_eq!(read.finish_reason, FinishReason::new(FinishReason::STOP));
    assert_eq!(read.usage.input_tokens, 3);
}

/// A resume where the log says the command started and nothing outlived the
/// process to say what became of it: the note has to reach the transcript and the
/// next request, or the resumed model runs the command a second time.
#[tokio::test]
async fn a_resume_says_what_became_of_a_started_command() {
    let dir = tempdir();
    let first = RecordingSink::new();
    let provider = ScriptedProvider::new([
        Script::Deltas(tool_calls_reply(&[(
            "call_1",
            "bash",
            r#"{"command":"printf hi","description":"Print"}"#,
        )])),
        Script::Deltas(text_reply("done")),
    ]);
    let mut session = Session::start(
        settings(&dir),
        prompt(&dir),
        provider,
        shell(&dir),
        first.emitter(),
    );
    session
        .send("go", &CancellationToken::new())
        .await
        .expect("a turn");
    drop(session);

    // The log as a killed process left it: up to the `tool.started` it never
    // answered. The shell has no guard directory, so no record outlived it either.
    let mut events = first.committed();
    let cut = events
        .iter()
        .position(|event| matches!(event.payload, EventPayload::ToolStarted { .. }))
        .expect("the command started");
    events.truncate(cut + 1);

    let resumed_provider = ScriptedProvider::always(Script::Deltas(text_reply("carry on")));
    let second = RecordingSink::new();
    let mut resumed = Session::resume(
        settings(&dir),
        prompt(&dir),
        resumed_provider.clone(),
        shell(&dir),
        second.emitter(),
        &StoredLog {
            events,
            dropped_bytes: 0,
        },
        ResumeFindings::default(),
    );

    let note = resumed
        .messages()
        .iter()
        .find_map(|message| match message {
            Message::Tool { .. } => Some(message.text()),
            _ => None,
        })
        .expect("the interrupted call has a result");
    assert!(note.starts_with("interrupted by user"), "{note}");
    assert!(note.contains("outcome is unknown"), "{note}");

    resumed
        .send("carry on", &CancellationToken::new())
        .await
        .expect("a turn after resuming");
    let sent = &resumed_provider.requests()[0].messages;
    let tool_text = sent
        .iter()
        .find_map(|message| match message {
            Message::Tool { .. } => Some(message.text()),
            _ => None,
        })
        .expect("the note is in the request, not just the log");
    assert!(tool_text.contains("outcome is unknown"), "{tool_text}");
}
