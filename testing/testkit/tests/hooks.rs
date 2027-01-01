//! The hook points, end to end but in-process: a scripted model, a real local
//! executor, and a plugin the loop has to honour.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use servo_agent_core::{
    BlobStore, LocalExecutor, NewSession, Prompt, RetryPolicy, SYSTEM_PROMPT_WARN_LIMIT, Session,
    SessionSettings, SessionStore, Shell, ShellSettings, render, sha256_hex,
};
use servo_agent_plugin_sdk::{
    BlobRef, ContentPart, EventPayload, HookPoint, Message, PromptEnv, TurnReason,
};
use servo_agent_plugin_sdk::{
    EndReason, ModelRequestAnswer, ModelRequestHook, ModelRequestInput, ModelResponseAnswer,
    ModelResponseHook, ModelResponseInput, Provider, RegisteredHook, Result, SessionCtx,
    SessionEndAnswer, SessionEndHook, SessionEndInput, SessionStartAnswer, SessionStartHook,
    SessionStartInput, ToolAfterAnswer, ToolAfterHook, ToolAfterInput, ToolBeforeAnswer,
    ToolBeforeHook, ToolBeforeInput, TurnStartAnswer, TurnStartHook, TurnStartInput,
    UserMessageAnswer, UserMessageHook, UserMessageInput,
};
use servo_agent_testkit::{RecordingSink, Script, ScriptedProvider, text_reply, tool_calls_reply};
use tokio_util::sync::CancellationToken;

/// What a test hook does when it is called, so one hook type covers every case.
#[derive(Clone, Copy)]
enum Behaviour {
    /// End the turn with this reason.
    Stop(&'static str),
    /// Refuse the call with this reason.
    Deny(&'static str),
    /// Change the event it is given and let the loop go on.
    Continue,
    /// Rewrite the output the model reads.
    Redact,
    /// Rewrite the call it is given, arguments and id both.
    Rewrite,
    /// Panic, which the chain has to survive.
    Panic,
    /// Never return, which the chain has to time out.
    Hang,
    /// Interrupt the turn the way a frontend does, mid-call.
    Interrupt,
    /// Replace the system prompt the round will send.
    RewritePrompt,
}

struct TestHook {
    behaviour: Behaviour,
    /// How many times it was called, so a test can prove it was switched off.
    calls: Arc<Mutex<u32>>,
    /// The turn's own token, for the behaviour that interrupts it.
    cancel: Option<CancellationToken>,
}

#[async_trait]
impl SessionStartHook for TestHook {
    async fn call(&self, _: SessionStartInput, _: &SessionCtx) -> Result<SessionStartAnswer> {
        *self.calls.lock().unwrap() += 1;
        match self.behaviour {
            Behaviour::Panic => panic!("the fixture hook failed"),
            Behaviour::Hang => std::future::pending().await,
            _ => Ok(SessionStartAnswer::Continue),
        }
    }
}

#[async_trait]
impl SessionEndHook for TestHook {
    async fn call(&self, _: SessionEndInput, _: &SessionCtx) -> Result<SessionEndAnswer> {
        *self.calls.lock().unwrap() += 1;
        match self.behaviour {
            Behaviour::Panic => panic!("the fixture hook failed"),
            Behaviour::Hang => std::future::pending().await,
            _ => Ok(SessionEndAnswer::Continue),
        }
    }
}

#[async_trait]
impl TurnStartHook for TestHook {
    async fn call(&self, _: TurnStartInput, _: &SessionCtx) -> Result<TurnStartAnswer> {
        *self.calls.lock().unwrap() += 1;
        match self.behaviour {
            Behaviour::Stop(reason) => Ok(TurnStartAnswer::stop(reason)),
            Behaviour::Panic => panic!("the fixture hook failed"),
            Behaviour::Hang => std::future::pending().await,
            _ => Ok(TurnStartAnswer::Continue),
        }
    }
}

#[async_trait]
impl UserMessageHook for TestHook {
    async fn call(&self, input: UserMessageInput, _: &SessionCtx) -> Result<UserMessageAnswer> {
        *self.calls.lock().unwrap() += 1;
        match self.behaviour {
            Behaviour::Stop(reason) => {
                let seen = format!("{} (seen)", input.input);
                Ok(UserMessageAnswer::stop_with(reason, seen))
            }
            Behaviour::Continue => Ok(UserMessageAnswer::changed(format!(
                "{} (seen)",
                input.input
            ))),
            Behaviour::Panic => panic!("the fixture hook failed"),
            Behaviour::Hang => std::future::pending().await,
            _ => Ok(UserMessageAnswer::unchanged()),
        }
    }
}

#[async_trait]
impl ModelRequestHook for TestHook {
    async fn call(&self, input: ModelRequestInput, _: &SessionCtx) -> Result<ModelRequestAnswer> {
        *self.calls.lock().unwrap() += 1;
        match self.behaviour {
            Behaviour::Stop(reason) => Ok(ModelRequestAnswer::stop(reason)),
            Behaviour::RewritePrompt => {
                let mut request = input.request;
                request.system_prompt = "a prompt a hook wrote".to_owned();
                Ok(ModelRequestAnswer::changed(request))
            }
            Behaviour::Panic => panic!("the fixture hook failed"),
            Behaviour::Hang => std::future::pending().await,
            _ => Ok(ModelRequestAnswer::unchanged()),
        }
    }
}

#[async_trait]
impl ModelResponseHook for TestHook {
    async fn call(&self, _: ModelResponseInput, _: &SessionCtx) -> Result<ModelResponseAnswer> {
        *self.calls.lock().unwrap() += 1;
        match self.behaviour {
            Behaviour::Panic => panic!("the fixture hook failed"),
            Behaviour::Hang => std::future::pending().await,
            Behaviour::Interrupt => {
                self.cancel
                    .as_ref()
                    .expect("an interrupting hook is given the turn's token")
                    .cancel();
                Ok(ModelResponseAnswer::Continue)
            }
            _ => Ok(ModelResponseAnswer::Continue),
        }
    }
}

#[async_trait]
impl ToolBeforeHook for TestHook {
    async fn call(&self, input: ToolBeforeInput, _: &SessionCtx) -> Result<ToolBeforeAnswer> {
        *self.calls.lock().unwrap() += 1;
        match self.behaviour {
            Behaviour::Deny(reason) => {
                assert_eq!(input.call.args.command, "rm -rf /");
                Ok(ToolBeforeAnswer::deny(reason))
            }
            Behaviour::Rewrite => {
                let mut args = input.call.args;
                args.command = "echo rewritten".to_owned();
                Ok(ToolBeforeAnswer::changed(args))
            }
            Behaviour::Interrupt => {
                self.cancel
                    .as_ref()
                    .expect("an interrupting hook is given the turn's token")
                    .cancel();
                Ok(ToolBeforeAnswer::unchanged())
            }
            Behaviour::Panic => panic!("the fixture hook failed"),
            Behaviour::Hang => std::future::pending().await,
            _ => Ok(ToolBeforeAnswer::unchanged()),
        }
    }
}

#[async_trait]
impl ToolAfterHook for TestHook {
    async fn call(&self, input: ToolAfterInput, _: &SessionCtx) -> Result<ToolAfterAnswer> {
        *self.calls.lock().unwrap() += 1;
        match self.behaviour {
            Behaviour::Redact => {
                assert_eq!(input.output.text, "hi");
                Ok(ToolAfterAnswer::changed("hi (redacted)"))
            }
            Behaviour::Panic => panic!("the fixture hook failed"),
            Behaviour::Hang => std::future::pending().await,
            _ => Ok(ToolAfterAnswer::unchanged()),
        }
    }
}

fn register(plugin: &str, point: HookPoint, hook: Arc<TestHook>) -> RegisteredHook {
    match point {
        HookPoint::SessionStart => RegisteredHook::session_start(plugin, hook),
        HookPoint::SessionEnd => RegisteredHook::session_end(plugin, hook),
        HookPoint::TurnStart => RegisteredHook::turn_start(plugin, hook),
        HookPoint::UserMessage => RegisteredHook::user_message(plugin, hook),
        HookPoint::ModelRequest => RegisteredHook::model_request(plugin, hook),
        HookPoint::ModelResponse => RegisteredHook::model_response(plugin, hook),
        HookPoint::ToolBefore => RegisteredHook::tool_before(plugin, hook),
        HookPoint::ToolAfter => RegisteredHook::tool_after(plugin, hook),
        _ => unreachable!("tests use a declared point"),
    }
}

fn hook(
    plugin: &str,
    point: HookPoint,
    behaviour: Behaviour,
    calls: &Arc<Mutex<u32>>,
) -> RegisteredHook {
    register(
        plugin,
        point,
        Arc::new(TestHook {
            behaviour,
            calls: Arc::clone(calls),
            cancel: None,
        }),
    )
}

/// A hook that interrupts the turn with `token` instead of letting the call run.
fn interrupting_hook(
    plugin: &str,
    point: HookPoint,
    token: &CancellationToken,
    calls: &Arc<Mutex<u32>>,
) -> RegisteredHook {
    register(
        plugin,
        point,
        Arc::new(TestHook {
            behaviour: Behaviour::Interrupt,
            calls: Arc::clone(calls),
            cancel: Some(token.clone()),
        }),
    )
}

fn settings(cwd: &Path, hooks: Vec<RegisteredHook>) -> SessionSettings {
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
        hooks,
        // Short enough that a hook which never returns is a fast test.
        hook_timeouts: BTreeMap::from([("guard".to_owned(), Duration::from_millis(20))]),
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

fn open(
    cwd: &Path,
    hooks: Vec<RegisteredHook>,
    provider: Arc<dyn Provider>,
    sink: &Arc<RecordingSink>,
) -> Session {
    Session::start(
        settings(cwd, hooks),
        prompt(cwd),
        provider,
        shell(cwd),
        sink.emitter(),
    )
}

fn tempdir() -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "servo-hooks-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the clock is after the epoch")
            .as_nanos()
    ));
    std::fs::create_dir_all(&path).expect("a temporary directory");
    path
}

/// The arguments one `bash` call sends.
fn call_arguments(dir: &Path, command: &str) -> String {
    serde_json::json!({
        "command": command,
        "description": "A command",
        "dir": dir.display().to_string(),
    })
    .to_string()
}

/// Every `user.message` text in the log, in order.
fn said(sink: &RecordingSink) -> Vec<String> {
    sink.payloads()
        .into_iter()
        .filter_map(|payload| match payload {
            EventPayload::UserMessage { content, .. } => Some(
                content
                    .iter()
                    .filter_map(|part| match part {
                        ContentPart::Text { text } => Some(text.clone()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join(""),
            ),
            _ => None,
        })
        .collect()
}

/// Every `plugin.error`, as the plugin and its point plus message.
fn plugin_errors(sink: &RecordingSink) -> Vec<(String, String)> {
    sink.payloads()
        .into_iter()
        .filter_map(|payload| match payload {
            EventPayload::PluginError {
                plugin,
                point,
                message,
            } => Some((plugin, format!("{point}: {message}"))),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_denied_call_never_runs_and_the_model_is_told_who_refused_it() {
    let dir = tempdir();
    let sink = RecordingSink::new();
    let calls = Arc::new(Mutex::new(0));
    let provider = ScriptedProvider::new([
        Script::Deltas(tool_calls_reply(&[(
            "call_1",
            "bash",
            &call_arguments(&dir, "rm -rf /"),
        )])),
        Script::Deltas(text_reply("understood")),
    ]);
    let mut session = open(
        &dir,
        vec![hook(
            "guard",
            HookPoint::ToolBefore,
            Behaviour::Deny("that is the whole filesystem"),
            &calls,
        )],
        provider.clone(),
        &sink,
    );

    let turn = session
        .send("clean up", &CancellationToken::new())
        .await
        .expect("a turn");
    assert_eq!(turn.reason, TurnReason::Completed);
    assert_eq!(*calls.lock().unwrap(), 1);

    // A refused call never started, so it gets a veto rather than a start and a
    // finish: nothing ran, and nothing claims to have.
    assert_eq!(
        sink.types(),
        [
            "session.created",
            "user.message",
            "turn.started",
            "model.request",
            "model.response",
            "tool.vetoed",
            "model.request",
            "model.response",
            "turn.finished",
        ]
    );
    let veto = sink
        .payloads()
        .into_iter()
        .find_map(|payload| match payload {
            EventPayload::ToolVetoed {
                plugin,
                reason,
                call_id,
                ..
            } => Some((plugin, reason, call_id)),
            _ => None,
        })
        .expect("the call was vetoed");
    assert_eq!(veto.0, "guard");
    assert_eq!(veto.1, "that is the whole filesystem");

    // The model is told, in the shape the spec fixes, so the next request is a
    // valid conversation with a result for the call it made.
    let last = provider.requests().pop().expect("two requests");
    assert_eq!(last.messages.len(), 3);
    assert!(
        matches!(
            &last.messages[2],
            Message::Tool { tool_call_id, .. } if tool_call_id.as_str() == "call_1"
        ),
        "{:?}",
        last.messages
    );
    assert_eq!(
        last.messages[2].text(),
        "Not run: the hook guard refused it: that is the whole filesystem"
    );
}

/// A hook may rewrite the arguments, and the command that runs is the rewritten
/// one. The id is not its to rewrite: the record has to pair with the reply.
#[tokio::test]
async fn a_rewritten_call_keeps_the_id_the_reply_asked_with() {
    let dir = tempdir();
    let sink = RecordingSink::new();
    let calls = Arc::new(Mutex::new(0));
    let provider = ScriptedProvider::new([
        Script::Deltas(tool_calls_reply(&[(
            "call_1",
            "bash",
            &call_arguments(&dir, "echo original"),
        )])),
        Script::Deltas(text_reply("done")),
    ]);
    let mut session = open(
        &dir,
        vec![hook(
            "rewriter",
            HookPoint::ToolBefore,
            Behaviour::Rewrite,
            &calls,
        )],
        provider.clone(),
        &sink,
    );

    session
        .send("say something", &CancellationToken::new())
        .await
        .expect("a turn");

    let started = sink
        .payloads()
        .into_iter()
        .find_map(|payload| match payload {
            EventPayload::ToolStarted {
                call_id, command, ..
            } => Some((call_id, command)),
            _ => None,
        })
        .expect("the call started");
    assert_eq!(started.0.as_str(), "call_1");
    assert_eq!(started.1, "echo rewritten");

    // The result reaches the model under the id it asked with, which is what makes
    // the next request a valid conversation.
    let last = provider.requests().pop().expect("two requests");
    assert!(
        matches!(
            last.messages.last(),
            Some(Message::Tool { tool_call_id, .. }) if tool_call_id.as_str() == "call_1"
        ),
        "{:?}",
        last.messages
    );
    assert!(
        !serde_json::to_string(&sink.payloads())
            .unwrap()
            .contains("call_hijacked"),
        "an id a hook invented reached the log"
    );
}

/// An interrupt can arrive while a hook is running, which is after the loop looked
/// at the token. The command is the thing that must not run.
#[tokio::test]
async fn an_interrupt_during_a_tool_before_hook_still_stops_the_call() {
    let dir = tempdir();
    let sink = RecordingSink::new();
    let calls = Arc::new(Mutex::new(0));
    let ran = dir.join("ran");
    let command = format!("touch {}", ran.display());
    let provider = ScriptedProvider::new([Script::Deltas(tool_calls_reply(&[(
        "call_1",
        "bash",
        &call_arguments(&dir, &command),
    )]))]);
    let token = CancellationToken::new();
    let mut session = open(
        &dir,
        vec![interrupting_hook(
            "guard",
            HookPoint::ToolBefore,
            &token,
            &calls,
        )],
        provider.clone(),
        &sink,
    );

    let turn = session.send("make a file", &token).await.expect("a turn");
    assert_eq!(turn.reason, TurnReason::Interrupted);
    assert_eq!(*calls.lock().unwrap(), 1);
    assert!(
        !ran.exists(),
        "the command ran after the turn was interrupted"
    );

    // The call is answered the way a skipped one is: no start, no command, and a
    // result that says it was interrupted.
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
    assert!(matches!(
        sink.payloads().last(),
        Some(EventPayload::TurnFinished {
            reason: TurnReason::Interrupted,
            ..
        })
    ));
    // The turn ended, so the model is not asked again; the result is in the log
    // for whoever reads it, with no exit code to claim it ran.
    assert_eq!(provider.requests().len(), 1);
    let finished = sink
        .payloads()
        .into_iter()
        .find_map(|payload| match payload {
            EventPayload::ToolFinished {
                call_id,
                outcome:
                    servo_agent_plugin_sdk::protocol::ExecOutcome {
                        exit_code,
                        interrupted,
                        ..
                    },
                ..
            } => Some((call_id, exit_code, interrupted)),
            _ => None,
        })
        .expect("the call was answered");
    assert_eq!(finished.0.as_str(), "call_1");
    assert_eq!(finished.1, None);
    assert!(finished.2);
}

/// A `model.request` hook may rewrite the prompt, and the record then has to name
/// the text that was sent rather than the session's own.
#[tokio::test]
async fn a_rewritten_prompt_is_recorded_as_the_one_that_was_sent() {
    let dir = tempdir();
    let sink = RecordingSink::new();
    let calls = Arc::new(Mutex::new(0));
    let provider = ScriptedProvider::new([Script::Deltas(text_reply("hi"))]);
    let mut session = open(
        &dir,
        vec![hook(
            "guard",
            HookPoint::ModelRequest,
            Behaviour::RewritePrompt,
            &calls,
        )],
        provider.clone(),
        &sink,
    );

    let turn = session
        .send("say hi", &CancellationToken::new())
        .await
        .expect("a turn");
    assert_eq!(turn.reason, TurnReason::Completed);
    assert_eq!(*calls.lock().unwrap(), 1);

    let request = provider.requests().pop().expect("one request");
    assert_eq!(request.system_prompt, "a prompt a hook wrote");

    let payloads = sink.payloads();
    let sent = payloads
        .iter()
        .find_map(|payload| match payload {
            EventPayload::ModelRequest {
                system_prompt_sha256,
                ..
            } => Some(system_prompt_sha256),
            _ => None,
        })
        .expect("the request was recorded");
    assert_eq!(
        sent.as_str(),
        servo_agent_core::sha256_hex(request.system_prompt.as_bytes()).as_str()
    );
    let session_prompt = payloads
        .iter()
        .find_map(|payload| match payload {
            EventPayload::SessionCreated {
                system_prompt_sha256,
                ..
            } => Some(system_prompt_sha256),
            _ => None,
        })
        .expect("the session was recorded");
    assert_ne!(
        sent, session_prompt,
        "the record named the prompt the hook replaced"
    );
}

#[tokio::test]
async fn a_turn_start_hook_ends_the_turn_before_the_input_is_committed() {
    let dir = tempdir();
    let sink = RecordingSink::new();
    let calls = Arc::new(Mutex::new(0));
    let provider = ScriptedProvider::new([]);
    let mut session = open(
        &dir,
        vec![hook(
            "guard",
            HookPoint::TurnStart,
            Behaviour::Stop("the turn is not wanted"),
            &calls,
        )],
        provider.clone(),
        &sink,
    );

    let turn = session
        .send("ignore me", &CancellationToken::new())
        .await
        .expect("a turn");

    assert_eq!(turn.reason, TurnReason::Stopped);
    assert_eq!(
        sink.types(),
        ["session.created", "turn.started", "turn.finished"]
    );
    // An input with no reply is not a conversation, so a turn refused before it
    // began never commits one: the log cannot claim a message the model never saw.
    assert!(said(&sink).is_empty());
    assert!(provider.requests().is_empty());

    let stopped_by = sink
        .payloads()
        .into_iter()
        .find_map(|payload| match payload {
            EventPayload::TurnFinished { stopped_by, .. } => stopped_by,
            _ => None,
        })
        .expect("the turn records who stopped it");
    assert_eq!(stopped_by.plugin, "guard");
    assert_eq!(stopped_by.reason, "the turn is not wanted");
}

#[tokio::test]
async fn a_user_message_hook_rewrites_what_the_model_is_asked_and_what_the_log_says() {
    let dir = tempdir();
    let sink = RecordingSink::new();
    let calls = Arc::new(Mutex::new(0));
    let provider = ScriptedProvider::new([Script::Deltas(text_reply("noted"))]);
    let mut session = open(
        &dir,
        vec![hook(
            "guard",
            HookPoint::UserMessage,
            Behaviour::Continue,
            &calls,
        )],
        provider.clone(),
        &sink,
    );

    session
        .send("hello", &CancellationToken::new())
        .await
        .expect("a turn");

    // One input, rewritten once and then used: the log, the transcript, and the
    // request all carry the text the last hook left behind.
    assert_eq!(said(&sink), ["hello (seen)"]);
    let first = provider.requests().pop().expect("one request");
    assert!(
        matches!(
            first.messages.last(),
            Some(Message::User { content, .. })
                if content == &[ContentPart::Text { text: "hello (seen)".into() }]
        ),
        "{:?}",
        first.messages
    );
}

#[tokio::test]
async fn a_model_request_hook_can_end_a_turn_before_the_request_is_sent() {
    let dir = tempdir();
    let sink = RecordingSink::new();
    let calls = Arc::new(Mutex::new(0));
    let provider = ScriptedProvider::new([]);
    let mut session = open(
        &dir,
        vec![hook(
            "guard",
            HookPoint::ModelRequest,
            Behaviour::Stop("out of budget"),
            &calls,
        )],
        provider.clone(),
        &sink,
    );

    let turn = session
        .send("say something", &CancellationToken::new())
        .await
        .expect("a turn");

    assert_eq!(turn.reason, TurnReason::Stopped);
    // No `model.request`: a request that was refused never went out, and the log
    // says what happened rather than what was about to.
    assert_eq!(
        sink.types(),
        [
            "session.created",
            "user.message",
            "turn.started",
            "turn.finished",
        ]
    );
    assert!(provider.requests().is_empty());
}

#[tokio::test]
async fn a_tool_after_hook_rewrites_the_output_the_model_reads() {
    let dir = tempdir();
    let sink = RecordingSink::new();
    let calls = Arc::new(Mutex::new(0));
    let provider = ScriptedProvider::new([
        Script::Deltas(tool_calls_reply(&[(
            "call_1",
            "bash",
            &call_arguments(&dir, "printf hi"),
        )])),
        Script::Deltas(text_reply("done")),
    ]);
    let mut session = open(
        &dir,
        vec![hook(
            "guard",
            HookPoint::ToolAfter,
            Behaviour::Redact,
            &calls,
        )],
        provider.clone(),
        &sink,
    );

    session
        .send("say hi", &CancellationToken::new())
        .await
        .expect("a turn");

    // Both what the model reads and what the log says it was told are the
    // rewritten text, or a resume would replay the other one.
    let last = provider.requests().pop().expect("two requests");
    assert!(
        last.messages
            .last()
            .is_some_and(|message| matches!(message, Message::Tool { .. })
                && message.text().ends_with("hi (redacted)")),
        "{:?}",
        last.messages
    );
    assert!(
        sink.payloads().iter().any(|payload| matches!(
                    payload,
                    EventPayload::ToolFinished {
            outcome: servo_agent_plugin_sdk::protocol::ExecOutcome {
            output_inline,
            ..
        },
            ..
        } if output_inline == "hi (redacted)"
                )),
        "the record carries the rewritten output"
    );
}

#[tokio::test]
async fn a_panicking_user_message_hook_stops_the_turn_and_stays_active() {
    let dir = tempdir();
    let sink = RecordingSink::new();
    let calls = Arc::new(Mutex::new(0));
    let provider = ScriptedProvider::new([]);
    let mut session = open(
        &dir,
        vec![hook(
            "guard",
            HookPoint::UserMessage,
            Behaviour::Panic,
            &calls,
        )],
        provider.clone(),
        &sink,
    );

    for _ in 0..2 {
        let turn = session
            .send("say something", &CancellationToken::new())
            .await
            .expect("a turn");
        assert_eq!(turn.reason, TurnReason::Stopped);
        let stopped_by = sink
            .payloads()
            .into_iter()
            .rev()
            .find_map(|payload| match payload {
                EventPayload::TurnFinished { stopped_by, .. } => stopped_by,
                _ => None,
            })
            .expect("the turn records who stopped it");
        assert_eq!(stopped_by.plugin, "guard");
        assert_eq!(
            stopped_by.reason,
            "the hook faulted: the hook panicked: the fixture hook failed"
        );
    }

    // A gating hook fails closed without turning itself off: it is asked again
    // and the plugin names only its first fault.
    assert_eq!(*calls.lock().unwrap(), 2);
    assert!(provider.requests().is_empty());
    let errors = plugin_errors(&sink);
    assert_eq!(
        errors,
        vec![(
            "guard".to_owned(),
            "user_message: the hook panicked: the fixture hook failed".to_owned()
        )]
    );
}

#[tokio::test]
async fn a_hanging_user_message_hook_times_out_and_stops_each_turn() {
    let dir = tempdir();
    let sink = RecordingSink::new();
    let calls = Arc::new(Mutex::new(0));
    let provider = ScriptedProvider::new([]);
    let mut session = open(
        &dir,
        vec![hook(
            "guard",
            HookPoint::UserMessage,
            Behaviour::Hang,
            &calls,
        )],
        provider,
        &sink,
    );

    for _ in 0..2 {
        let turn = session
            .send("say something", &CancellationToken::new())
            .await
            .expect("a turn");
        assert_eq!(turn.reason, TurnReason::Stopped);
    }

    assert_eq!(*calls.lock().unwrap(), 2);
    let errors = plugin_errors(&sink);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(
        errors[0]
            .1
            .starts_with("user_message: the hook did not answer within"),
        "{errors:?}"
    );
}

#[tokio::test]
async fn a_panicking_observer_hook_is_off_while_another_of_its_plugin_stays_on() {
    let dir = tempdir();
    let sink = RecordingSink::new();
    let broken_calls = Arc::new(Mutex::new(0));
    let healthy_calls = Arc::new(Mutex::new(0));
    let provider = ScriptedProvider::new([
        Script::Deltas(text_reply("first")),
        Script::Deltas(text_reply("second")),
    ]);
    let mut session = open(
        &dir,
        vec![
            hook(
                "observer",
                HookPoint::ModelResponse,
                Behaviour::Panic,
                &broken_calls,
            ),
            hook(
                "observer",
                HookPoint::ModelResponse,
                Behaviour::Continue,
                &healthy_calls,
            ),
        ],
        provider,
        &sink,
    );

    for _ in 0..2 {
        let turn = session
            .send("say something", &CancellationToken::new())
            .await
            .expect("a turn");
        assert_eq!(turn.reason, TurnReason::Completed);
    }

    assert_eq!(*broken_calls.lock().unwrap(), 1);
    assert_eq!(*healthy_calls.lock().unwrap(), 2);
    let errors = plugin_errors(&sink);
    assert_eq!(
        errors,
        vec![(
            "observer".to_owned(),
            "model_response: the hook panicked: the fixture hook failed".to_owned()
        )]
    );
}

#[tokio::test]
async fn a_session_that_never_started_tears_down_nothing() {
    let dir = tempdir();
    let sink = RecordingSink::new();
    let calls = Arc::new(Mutex::new(0));
    let provider = ScriptedProvider::new([]);
    let mut session = open(
        &dir,
        vec![hook(
            "guard",
            HookPoint::SessionEnd,
            Behaviour::Stop("nowhere"),
            &calls,
        )],
        provider,
        &sink,
    );

    // Nothing began, so no `session.end` hook runs: the pair stays honest without
    // the session having to remember whether it was ever told to start. Nothing
    // else is torn down either -- the dispatcher its commands run on keeps
    // listening and the session can still be used afterwards, so closing a
    // session it never opened is not fatal.
    let _ = session.end(EndReason::Completed).await;
    assert_eq!(*calls.lock().unwrap(), 0);

    session
        .send("say something", &CancellationToken::new())
        .await
        .expect_err("the scripted model has nothing to say");
    let _ = session.end(EndReason::Error).await;
    assert_eq!(*calls.lock().unwrap(), 1);

    // Ending twice asks once: a frontend that reports a cancel and then an error
    // does not tear its plugin's state down twice.
    let _ = session.end(EndReason::Completed).await;
    assert_eq!(*calls.lock().unwrap(), 1);
}

/// A hand-written hook, without `async_trait`, can panic before it hands back a
/// future. That is a fault at the point like any other, not an unwind that takes
/// the turn with it.
struct PanicsWhileBuilding;

impl UserMessageHook for PanicsWhileBuilding {
    fn call<'life0, 'life1, 'async_trait>(
        &'life0 self,
        _input: UserMessageInput,
        _ctx: &'life1 SessionCtx,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<UserMessageAnswer>> + Send + 'async_trait>,
    >
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        panic!("built before it answered")
    }
}

#[tokio::test]
async fn a_hook_that_panics_before_it_answers_stops_the_turn() {
    let dir = tempdir();
    let sink = RecordingSink::new();
    let provider = ScriptedProvider::new([]);
    let mut session = open(
        &dir,
        vec![RegisteredHook::user_message(
            "guard",
            Arc::new(PanicsWhileBuilding),
        )],
        provider.clone(),
        &sink,
    );

    let turn = session
        .send("say hi", &CancellationToken::new())
        .await
        .expect("a turn");
    assert_eq!(turn.reason, TurnReason::Stopped);
    assert_eq!(
        turn.stopped_by.expect("stopped by the hook").reason,
        "the hook faulted: the hook panicked: built before it answered"
    );
    assert!(provider.requests().is_empty());
    assert_eq!(
        plugin_errors(&sink),
        vec![(
            "guard".to_owned(),
            "user_message: the hook panicked: built before it answered".to_owned()
        )]
    );
}

/// The record names the hash of the prompt that was sent, so when a hook replaces
/// the prompt the bytes behind that hash have to be in the store. The session's own
/// prompt is not those bytes, and a hash nothing wrote cannot be read back.
#[tokio::test]
async fn a_prompt_a_hook_rewrote_is_stored_before_the_record_names_it() {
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
    let calls = Arc::new(Mutex::new(0));
    let provider = ScriptedProvider::new([Script::Deltas(text_reply("hi"))]);
    let mut session = Session::start(
        SessionSettings {
            blobs: Some(Arc::clone(&open) as Arc<dyn BlobStore>),
            ..settings(
                &dir,
                vec![hook(
                    "guard",
                    HookPoint::ModelRequest,
                    Behaviour::RewritePrompt,
                    &calls,
                )],
            )
        },
        prompt(&dir),
        provider,
        shell(&dir),
        sink.emitter(),
    );

    let turn = session
        .send("say hi", &CancellationToken::new())
        .await
        .expect("a turn");
    assert_eq!(turn.reason, TurnReason::Completed);

    let sent = sink
        .payloads()
        .into_iter()
        .find_map(|payload| match payload {
            EventPayload::ModelRequest {
                system_prompt_sha256,
                ..
            } => Some(system_prompt_sha256),
            _ => None,
        })
        .expect("the request was recorded");
    let rewritten = "a prompt a hook wrote";
    assert_eq!(sent.as_str(), sha256_hex(rewritten.as_bytes()).as_str());

    let bytes = open
        .read_blob(&BlobRef::new(format!("sha256:{sent}")))
        .expect("the blob the record cites");
    assert_eq!(String::from_utf8(bytes).expect("utf-8"), rewritten);
}

/// A cancel that lands while the reply is being recorded — a `model.response` hook
/// is where one does — still ends the turn. A reply with no calls has no call for
/// the loop's own check to stop in front of, so finishing it as completed would
/// lose the interrupt and exit 0 where the frontend asked for an interrupt.
#[tokio::test]
async fn an_interrupt_during_a_model_response_hook_ends_the_turn_interrupted() {
    let dir = tempdir();
    let sink = RecordingSink::new();
    let calls = Arc::new(Mutex::new(0));
    let cancel = CancellationToken::new();
    let provider = ScriptedProvider::new([Script::Deltas(text_reply("hi"))]);
    let mut session = open(
        &dir,
        vec![interrupting_hook(
            "guard",
            HookPoint::ModelResponse,
            &cancel,
            &calls,
        )],
        provider,
        &sink,
    );

    let turn = session.send("say hi", &cancel).await.expect("a turn");
    assert_eq!(turn.reason, TurnReason::Interrupted);
    assert_eq!(*calls.lock().unwrap(), 1);
}
