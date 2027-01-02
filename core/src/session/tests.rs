use servo_agent_plugin_sdk::{CommandActivity, ReasoningDelta, TextDelta};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use futures::stream::BoxStream;
use servo_agent_plugin_sdk::{
    CommittedPayload, ContentPart, Event, FinishReason, ModelDelta, ModelRequest, PromptEnv, Usage,
    WireRequest,
};
use servo_agent_plugin_sdk::{Provider, Reaped};
use tokio_util::sync::CancellationToken;

use super::leftover_of;
use crate::recover::Leftover;
use crate::{
    DiscardEvents, LocalExecutor, RetryPolicy, SYSTEM_PROMPT_WARN_LIMIT, Shell, ShellSettings,
};

use super::{
    CallId, CancelCause, ContextPolicy, Emitter, EndReason, Message, MsgId, ResumeFindings,
    Session, SessionSettings, ToolCall,
};

mod backup;
mod cache_key;
mod every_api;
mod held;
mod hook_texts;
mod opening_texts;
mod standing_prompt;
mod thinking;

/// A spill that could not be written leaves `output_path` empty while the text
/// the hooks are handed is still a shortened view. The flag has to follow the
/// shell's truncation, or a hook's rewrite would replace the command's own
/// byte and line totals with the counts of the shorter text it wrote.
#[tokio::test]
async fn a_truncated_output_that_was_not_saved_is_still_truncated() {
    let scratch = std::env::temp_dir().join(format!("servo-hook-output-{}", std::process::id()));
    std::fs::remove_dir_all(&scratch).ok();
    std::fs::create_dir_all(&scratch).expect("the scratch directory is made");
    let blocker = scratch.join("blocked");
    std::fs::write(&blocker, b"not a directory").expect("the blocker is written");
    let mut settings = ShellSettings::new(&scratch);
    settings.outputs_dir = Some(blocker.join("outputs"));
    settings.inline_output_lines = 20;
    let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new());

    let outcome = shell
        .run(
            super::ShellCall {
                timeout_s: Some(30),
                ..super::ShellCall::new("call_test", "for i in $(seq 1 100); do echo line $i; done")
            },
            &CancellationToken::new(),
        )
        .await
        .expect("a failed spill is not a failed call");
    assert_eq!(outcome.output_path, None, "the spill did not land");
    let wrote = (outcome.output_bytes, outcome.output_lines);

    let mut output = super::hook_output(&CallId::from("call_test"), &outcome);
    assert!(output.truncated, "the hooks were handed a shortened view");
    output.set_text("the tail, rewritten");
    assert_eq!(
        (output.output_bytes, output.output_lines),
        wrote,
        "the rewrite left what the command wrote alone"
    );
    std::fs::remove_dir_all(&scratch).ok();
}

/// The pairing test never asks a model anything.
struct UnusedProvider;

#[async_trait]
impl Provider for UnusedProvider {
    fn id(&self) -> &str {
        "test"
    }

    fn encode(&self, _req: &ModelRequest) -> super::Result<WireRequest> {
        Err(super::Error::Other("the test never encodes".to_owned()))
    }

    fn encoder_version(&self) -> u32 {
        0
    }

    async fn send(
        &self,
        _wire: WireRequest,
        _cancel: CancellationToken,
    ) -> super::Result<BoxStream<'static, super::Result<ModelDelta>>> {
        Err(super::Error::Other("the test never sends".to_owned()))
    }
}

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
        model: "test".to_owned(),
        provider: "test".to_owned(),
        api: "chat_completions".to_owned(),
        executor: "none".to_owned(),
        servo_version: "0.0.0".to_owned(),
        plugins: Vec::new(),
        params: serde_json::Map::new(),
        retry: RetryPolicy::immediate(),
        blobs: None,
        providers: None,
        dispatcher: None,
        hooks: Vec::new(),
        hook_timeouts: super::BTreeMap::new(),
        session_dir: None,
        reasoning: crate::config::ReasoningProfile::default(),
        reasoning_effort: None,
    }
}

fn session(cwd: &Path) -> Session {
    started(settings(cwd), cwd, Arc::new(DiscardEvents))
}

/// A session over a sink the test chose, which is how a test holds a write
/// open while something else reaches for the same record.
fn started(set: SessionSettings, cwd: &Path, sink: Arc<dyn crate::EventSink>) -> Session {
    Session::start(
        set,
        futures::FutureExt::now_or_never(crate::prompt::render(
            &PromptEnv::new("linux", "x86_64", "."),
            &servo_agent_plugin_sdk::Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        ))
        .expect("a prompt with nothing to wait for renders at once"),
        Arc::new(UnusedProvider),
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(cwd)),
        Emitter::new(sink),
    )
}

/// A session closed before its first turn is still usable, so its commands
/// have to still be reachable: the dispatcher is the session's only one, and
/// stopping it refuses admission for good, leaving every `bash` a later turn
/// runs pointed at a shim that cannot connect.
#[tokio::test]
async fn a_close_before_the_first_turn_leaves_the_commands_where_they_were() {
    let home = tempfile::tempdir().expect("temp dir");
    // A runtime directory has to be one only this user can write to.
    let private = std::os::unix::fs::PermissionsExt::from_mode(0o700);
    std::fs::set_permissions(home.path(), private).expect("the directory is made private");
    let socket = home.path().join("dispatch.sock");
    let dispatcher = crate::dispatch::Dispatcher::start_at(
        socket.clone(),
        None,
        None,
        &[],
        Emitter::new(Arc::new(DiscardEvents)),
        None,
    )
    .expect("a dispatcher starts");
    assert!(socket.exists());

    let cwd = std::env::temp_dir();
    let mut settings = settings(&cwd);
    settings.dispatcher = Some(Arc::new(dispatcher));
    let mut session = Session::start(
        settings,
        crate::prompt::render(
            &PromptEnv::new("linux", "x86_64", "."),
            &servo_agent_plugin_sdk::Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        )
        .await,
        Arc::new(UnusedProvider),
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
        Emitter::new(Arc::new(DiscardEvents)),
    );

    session
        .end(EndReason::Completed)
        .await
        .expect("a close before anything began");
    assert!(
        socket.exists(),
        "a close before the first turn took the session's commands away"
    );

    // The socket still goes when the session does: the close left it for the
    // turns that may follow, not for the process to keep.
    drop(session);
    assert!(!socket.exists(), "{}", socket.display());
}

#[tokio::test]
async fn a_close_before_the_first_turn_leaves_the_resumed_trace_open() {
    use opentelemetry_sdk::error::OTelSdkResult;
    use opentelemetry_sdk::trace::{SpanData, SpanExporter};
    use servo_agent_plugin_sdk::{CommittedPayload, SessionId, TurnId};

    #[derive(Debug)]
    struct RecordingExporter(Arc<Mutex<Vec<SpanData>>>);

    impl SpanExporter for RecordingExporter {
        fn export(
            &self,
            batch: Vec<SpanData>,
        ) -> impl std::future::Future<Output = OTelSdkResult> + Send {
            self.0
                .lock()
                .expect("no test poisons the lock")
                .extend(batch);
            async move { Ok(()) }
        }

        fn shutdown_with_timeout(&self, _timeout: std::time::Duration) -> OTelSdkResult {
            Ok(())
        }
    }

    let cwd = std::env::temp_dir();
    let mut session = session(&cwd);
    let spans = Arc::new(Mutex::new(Vec::new()));
    let telemetry = crate::Telemetry::with_exporter(RecordingExporter(Arc::clone(&spans)), false);
    let session_id = SessionId::from("sess_1");
    session.emitter().attach_telemetry(&telemetry, &session_id);
    session.emitter().commit(CommittedPayload::SessionResumed {
        system_prompt_layout: None,
        schema_version: servo_agent_plugin_sdk::EVENT_SCHEMA_VERSION,
        recovered_events: 2,
        dropped_bytes: 0,
        servo_version: "0.0.0".into(),
        system_prompt_sha256: servo_agent_plugin_sdk::Sha256Hex::new("abc"),
        system_prompt_blob: servo_agent_plugin_sdk::BlobRef::new("sha256:abc"),
        model: None,
        provider: None,
        reasoning_effort: None,
        executor: None,
    });

    session
        .end(EndReason::Completed)
        .await
        .expect("a close before the first turn");
    session.emitter().commit(CommittedPayload::TurnStarted {
        turn_id: TurnId::from("turn-1"),
    });
    session.emitter().commit(CommittedPayload::TurnFinished {
        turn_id: TurnId::from("turn-1"),
        reason: servo_agent_plugin_sdk::TurnReason::Completed,
        stopped_by: None,
    });
    session.emitter().end_telemetry("completed", false).await;
    telemetry.shutdown(std::time::Duration::from_secs(1));

    let spans = spans.lock().expect("no test poisons the lock");
    let session_span = spans
        .iter()
        .find(|span| span.name == "servo.session")
        .expect("the resumed session span exists");
    let turn_span = spans
        .iter()
        .find(|span| span.name == "servo.turn")
        .expect("a later turn span exists");
    assert_eq!(
        turn_span.parent_span_id,
        session_span.span_context.span_id(),
        "a pre-turn close must not finish the trace later turns parent under"
    );
}

/// A sink whose every write fails, so the latch has something to hold.
struct FailingSink;

impl crate::EventSink for FailingSink {
    fn write(&self, _event: servo_agent_plugin_sdk::Event) -> std::io::Result<()> {
        Err(std::io::Error::new(
            std::io::ErrorKind::StorageFull,
            "no space left on device",
        ))
    }
}

/// The frontend rendered whatever the sink said, so the session has to be
/// able to name the write failure that stopped the record. Opening a session
/// writes nothing, so the failure comes from what it is first asked to do.
#[tokio::test]
async fn the_first_sink_failure_is_readable_from_the_session() {
    let cwd = std::env::temp_dir();
    let mut session = Session::start(
        settings(&cwd),
        crate::prompt::render(
            &PromptEnv::new("linux", "x86_64", "."),
            &servo_agent_plugin_sdk::Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        )
        .await,
        Arc::new(UnusedProvider),
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
        Emitter::new(Arc::new(FailingSink)),
    );
    assert!(
        session.log_failure().is_none(),
        "an opened session wrote to its log"
    );

    let cancel = CancellationToken::new();
    let _ = session.send("hello", &cancel).await;

    let failure = session.log_failure().expect("the sink failed");
    assert_eq!(failure.kind(), std::io::ErrorKind::StorageFull);
    assert!(failure.to_string().contains("no space left on device"));
}

/// A model table that resolves any `provider/model` it is handed and refuses
/// the one name it is told to: a test needs the switch, not an endpoint.
#[derive(Debug)]
struct AnyModel {
    refuse: &'static str,
}

impl super::Providers for AnyModel {
    fn resolve(
        &self,
        spec: &str,
    ) -> super::Result<(
        Arc<dyn Provider>,
        super::ModelChoice,
        super::ReasoningProfile,
    )> {
        if spec == self.refuse {
            return Err(servo_agent_plugin_sdk::Error::Invalid(format!(
                "no model named `{spec}`"
            )));
        }
        let (provider, model) = spec
            .split_once('/')
            .expect("a test names a model as provider/model");
        Ok((
            Arc::new(UnusedProvider),
            super::ModelChoice {
                provider: provider.to_owned(),
                model: model.to_owned(),
                api: "chat_completions".to_owned(),
            },
            crate::config::ReasoningProfile::default(),
        ))
    }
}

/// The switch is a committed event, so the log says which model produced which
/// turn, and the session asks the new one from the next turn on.
#[tokio::test]
async fn a_model_switch_is_committed_and_used_from_the_next_turn() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let mut set = settings(&cwd);
    set.providers = Some(Arc::new(AnyModel {
        refuse: "nobody/none",
    }));
    let mut session = Session::start(
        set,
        crate::prompt::render(
            &PromptEnv::new("linux", "x86_64", "."),
            &servo_agent_plugin_sdk::Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        )
        .await,
        Arc::new(UnusedProvider),
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
        Emitter::new(Arc::new(keeps.clone())),
    );

    // Only a session that started can record a switch, so it starts first.
    let cancel = CancellationToken::new();
    let _ = session.send("hello", &cancel).await;

    let choice = session
        .set_model("beta/other")
        .await
        .expect("the switch resolves");

    assert_eq!(choice.model, "other");
    assert_eq!(session.model_selector(), "beta/other");
    let last = keeps.events().pop().expect("a switch is recorded");
    assert!(
        matches!(
            &last.payload,
            servo_agent_plugin_sdk::EventPayload::ModelChanged { provider, model, .. }
                if provider == "beta" && model == "other"
        ),
        "{last:?}"
    );
}

/// A switch made before the first message is not lost and not recorded
/// twice: the identity the first message writes carries the model it chose.
#[tokio::test]
async fn a_switch_before_the_first_message_is_what_the_identity_records() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let mut set = settings(&cwd);
    set.providers = Some(Arc::new(AnyModel {
        refuse: "nobody/none",
    }));
    let mut session = Session::start(
        set,
        crate::prompt::render(
            &PromptEnv::new("linux", "x86_64", "."),
            &servo_agent_plugin_sdk::Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        )
        .await,
        Arc::new(UnusedProvider),
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
        Emitter::new(Arc::new(keeps.clone())),
    );

    session
        .set_model("beta/other")
        .await
        .expect("the switch resolves");
    assert!(
        keeps.events().is_empty(),
        "an unstarted session recorded a switch"
    );

    let cancel = CancellationToken::new();
    let _ = session.send("hello", &cancel).await;

    match &committed(&keeps)[0].payload {
        servo_agent_plugin_sdk::EventPayload::SessionCreated {
            provider, model, ..
        } => {
            assert_eq!(provider, "beta");
            assert_eq!(model, "other");
        }
        other => panic!("expected the identity first, got {other:?}"),
    }
    assert!(
        committed_of(&keeps, |payload| matches!(
            payload,
            servo_agent_plugin_sdk::EventPayload::ModelChanged { .. }
        ))
        .is_empty(),
        "the identity already says which model the session is on"
    );
}

fn reasoning_profile(default: Option<&str>, levels: &[&str]) -> crate::config::ReasoningProfile {
    crate::config::ReasoningProfile {
        supported: levels
            .iter()
            .map(|level| servo_agent_plugin_sdk::ReasoningEffort::parse(*level).unwrap())
            .collect(),
        default: default
            .map(|level| servo_agent_plugin_sdk::ReasoningEffort::parse(level).unwrap()),
        ..Default::default()
    }
}

fn session_with_settings(
    cwd: &Path,
    keeps: &Keeps,
    set: SessionSettings,
    provider: Arc<dyn Provider>,
) -> Session {
    Session::start(
        set,
        futures::FutureExt::now_or_never(crate::prompt::render(
            &PromptEnv::new("linux", "x86_64", "."),
            &servo_agent_plugin_sdk::Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        ))
        .expect("a prompt with nothing to wait for renders at once"),
        provider,
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(cwd)),
        Emitter::new(Arc::new(keeps.clone())),
    )
}

#[derive(Debug)]
struct EffortModels;

impl super::Providers for EffortModels {
    fn resolve(
        &self,
        spec: &str,
    ) -> super::Result<(
        Arc<dyn Provider>,
        super::ModelChoice,
        crate::config::ReasoningProfile,
    )> {
        let (provider, model) = spec
            .split_once('/')
            .expect("a test names a model as provider/model");
        let reasoning = match spec {
            "alpha/keep" => reasoning_profile(None, &["low", "high"]),
            "beta/b" => reasoning_profile(Some("medium"), &["medium"]),
            "gamma/multi" => reasoning_profile(Some("medium"), &["low", "medium", "high"]),
            "beta/none" => reasoning_profile(None, &[]),
            "delta/refusing" => reasoning_profile(Some("medium"), &["medium"]),
            other => {
                return Err(servo_agent_plugin_sdk::Error::Invalid(format!(
                    "no model named `{other}`"
                )));
            }
        };
        let served: Arc<dyn Provider> = match spec {
            "delta/refusing" => Arc::new(RefusingEffortProvider),
            _ => Arc::new(UnusedProvider),
        };
        Ok((
            served,
            super::ModelChoice {
                provider: provider.to_owned(),
                model: model.to_owned(),
                api: "chat_completions".to_owned(),
            },
            reasoning,
        ))
    }
}

struct RefusingEffortProvider;

#[async_trait]
impl Provider for RefusingEffortProvider {
    fn id(&self) -> &str {
        "test"
    }

    fn encode(&self, _req: &ModelRequest) -> super::Result<WireRequest> {
        Err(super::Error::Other("the test never encodes".to_owned()))
    }

    fn encoder_version(&self) -> u32 {
        0
    }

    fn accepts_reasoning_effort(
        &self,
        effort: &servo_agent_plugin_sdk::ReasoningEffort,
    ) -> super::Result<()> {
        Err(servo_agent_plugin_sdk::Error::Invalid(format!(
            "this provider cannot carry reasoning effort `{effort}`"
        )))
    }

    async fn send(
        &self,
        _wire: WireRequest,
        _cancel: CancellationToken,
    ) -> super::Result<BoxStream<'static, super::Result<ModelDelta>>> {
        Err(super::Error::Other("the test never sends".to_owned()))
    }
}

/// An override before the first message is part of `session.created`, not
/// a separate event.
#[tokio::test]
async fn a_reasoning_change_before_the_first_message_is_what_the_identity_records() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let mut set = settings(&cwd);
    set.reasoning = reasoning_profile(Some("high"), &["low", "high"]);
    let mut session = session_with_settings(&cwd, &keeps, set, Arc::new(UnusedProvider));

    let info = session
        .set_reasoning(Some("low"))
        .expect("low is supported");
    assert_eq!(info.effort.as_deref(), Some("low"));
    assert_eq!(info.supported, ["low", "high"]);
    assert!(keeps.events().is_empty(), "nothing is sealed yet");

    let _ = session.send("hello", &CancellationToken::new()).await;

    let created = committed_of(&keeps, |payload| {
        matches!(
            payload,
            servo_agent_plugin_sdk::EventPayload::SessionCreated { .. }
        )
    });
    assert!(
        matches!(
            &created[..],
            [servo_agent_plugin_sdk::EventPayload::SessionCreated {
                reasoning_effort: Some(effort),
                ..
            }] if effort.as_str() == "low"
        ),
        "{created:?}"
    );
    assert!(
        committed_of(&keeps, |payload| matches!(
            payload,
            servo_agent_plugin_sdk::EventPayload::ReasoningChanged { .. }
        ))
        .is_empty(),
        "the identity already records the effort"
    );
}

#[tokio::test]
async fn setting_reasoning_effort_commits_once_and_validates_the_level_and_encoder() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let mut set = settings(&cwd);
    set.reasoning = reasoning_profile(Some("high"), &["low", "high"]);
    let mut session = session_with_settings(&cwd, &keeps, set, Arc::new(UnusedProvider));
    let _ = session.send("hello", &CancellationToken::new()).await;

    let selector = crate::child::ReasoningSelector::new(session.reasoning_info());
    session.share_reasoning(&selector);

    let info = session
        .set_reasoning(Some("low"))
        .expect("low is supported");
    assert_eq!(info.effort.as_deref(), Some("low"));
    assert_eq!(selector.get().effort.as_deref(), Some("low"));
    let changed = committed_of(&keeps, |payload| {
        matches!(
            payload,
            servo_agent_plugin_sdk::EventPayload::ReasoningChanged { .. }
        )
    });
    assert!(
        matches!(
            &changed[..],
            [servo_agent_plugin_sdk::EventPayload::ReasoningChanged {
                reasoning_effort: Some(effort),
            }] if effort.as_str() == "low"
        ),
        "{changed:?}"
    );

    let before = keeps.events().len();
    let same = session
        .set_reasoning(Some("low"))
        .expect("a no-op succeeds");
    assert_eq!(same.effort.as_deref(), Some("low"));
    assert_eq!(
        keeps.events().len(),
        before,
        "asking for the level in use records nothing"
    );

    let error = session
        .set_reasoning(Some("max"))
        .expect_err("max is not declared");
    assert!(
        error.to_string().contains("supported: low, high"),
        "{error}"
    );
    assert_eq!(keeps.events().len(), before);

    let error = session
        .set_reasoning(Some("low high"))
        .expect_err("a level is one token");
    assert!(error.to_string().contains("single token"), "{error}");
    assert_eq!(session.reasoning_info().effort.as_deref(), Some("low"));

    let cleared = session.set_reasoning(None).expect("clearing is allowed");
    assert_eq!(
        cleared.effort.as_deref(),
        Some("high"),
        "falls back to the default"
    );
    let last = committed(&keeps).pop().expect("a clearing event");
    assert!(
        matches!(
            last.payload,
            servo_agent_plugin_sdk::EventPayload::ReasoningChanged {
                reasoning_effort: None
            }
        ),
        "{last:?}"
    );

    let mut refusing = settings(&cwd);
    refusing.reasoning = reasoning_profile(None, &["low"]);
    let mut refusing_session = session_with_settings(
        &cwd,
        &Keeps::default(),
        refusing,
        Arc::new(RefusingEffortProvider),
    );
    let error = refusing_session
        .set_reasoning(Some("low"))
        .expect_err("the encoder cannot carry the level");
    assert!(error.to_string().contains("cannot carry"), "{error}");
    assert_eq!(refusing_session.reasoning_info().effort, None);
}

#[tokio::test]
async fn switching_models_remembers_the_effort_for_each_provider_model() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let mut set = settings(&cwd);
    set.provider = "alpha".to_owned();
    set.model = "keep".to_owned();
    set.reasoning = reasoning_profile(None, &["low", "high"]);
    set.providers = Some(Arc::new(EffortModels));
    let mut session = session_with_settings(&cwd, &keeps, set, Arc::new(UnusedProvider));
    let _ = session.send("hello", &CancellationToken::new()).await;
    session
        .set_reasoning(Some("high"))
        .expect("high is supported");
    let before_gamma = committed(&keeps).len();

    session
        .set_model("gamma/multi")
        .await
        .expect("the switch resolves");
    let after_gamma = committed(&keeps);
    assert_eq!(
        after_gamma.len(),
        before_gamma + 2,
        "the switch and the fallback to the new model's default"
    );
    assert!(matches!(
        &after_gamma[before_gamma].payload,
        servo_agent_plugin_sdk::EventPayload::ModelChanged { provider, model, .. }
            if provider == "gamma" && model == "multi"
    ));
    assert!(matches!(
        &after_gamma[before_gamma + 1].payload,
        servo_agent_plugin_sdk::EventPayload::ReasoningChanged {
            reasoning_effort: None
        }
    ));
    assert_eq!(
        session.reasoning_info().effort.as_deref(),
        Some("medium"),
        "a model with no remembered level uses its own default"
    );
    session
        .set_reasoning(Some("low"))
        .expect("low is supported");
    let before_return = committed(&keeps).len();

    session
        .set_model("alpha/keep")
        .await
        .expect("the switch back resolves");
    let after_return = committed(&keeps);
    assert_eq!(
        after_return.len(),
        before_return + 2,
        "the switch and the remembered level"
    );
    assert!(matches!(
        &after_return[before_return].payload,
        servo_agent_plugin_sdk::EventPayload::ModelChanged { provider, model, .. }
            if provider == "alpha" && model == "keep"
    ));
    assert!(matches!(
        &after_return[before_return + 1].payload,
        servo_agent_plugin_sdk::EventPayload::ReasoningChanged {
            reasoning_effort: Some(effort)
        } if effort.as_str() == "high"
    ));
    assert_eq!(session.reasoning_info().effort.as_deref(), Some("high"));

    session
        .set_model("gamma/multi")
        .await
        .expect("the second switch resolves");
    assert_eq!(
        session.reasoning_info().effort.as_deref(),
        Some("low"),
        "the other model keeps its own remembered level"
    );

    session.set_reasoning(None).expect("clearing is allowed");
    session
        .set_model("alpha/keep")
        .await
        .expect("the switch back resolves");
    session
        .set_model("gamma/multi")
        .await
        .expect("the switch away resolves");
    assert_eq!(
        session.reasoning_info().effort.as_deref(),
        Some("medium"),
        "clearing forgets the level and returns to the model default"
    );
}

#[tokio::test]
async fn resume_keeps_a_supported_effort_lets_the_flag_win_and_clears_an_unsupported_one() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let mut set = settings(&cwd);
    set.reasoning = reasoning_profile(None, &["low", "high"]);
    let mut first = session_with_settings(&cwd, &keeps, set, Arc::new(UnusedProvider));
    let _ = first.send("hello", &CancellationToken::new()).await;
    first.set_reasoning(Some("low")).expect("low is supported");
    let events = committed(&keeps);
    drop(first);

    let render = || {
        futures::FutureExt::now_or_never(crate::prompt::render(
            &PromptEnv::new("linux", "x86_64", "."),
            &servo_agent_plugin_sdk::Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        ))
        .expect("a prompt with nothing to wait for renders at once")
    };
    let mut resumed_set = settings(&cwd);
    resumed_set.reasoning = reasoning_profile(None, &["low", "high"]);
    let resumed = Session::resume(
        resumed_set,
        render(),
        Arc::new(UnusedProvider),
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
        Emitter::new(Arc::new(Keeps::default())),
        &crate::recover::StoredLog::new(events.clone()),
        ResumeFindings::default(),
    );
    assert_eq!(resumed.reasoning_info().effort.as_deref(), Some("low"));

    let keeps_override = Keeps::default();
    let mut override_set = settings(&cwd);
    override_set.reasoning = reasoning_profile(None, &["low", "high"]);
    override_set.reasoning_effort =
        Some(servo_agent_plugin_sdk::ReasoningEffort::parse("high").unwrap());
    let resumed_override = Session::resume(
        override_set,
        render(),
        Arc::new(UnusedProvider),
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
        Emitter::new(Arc::new(keeps_override.clone())),
        &crate::recover::StoredLog::new(events.clone()),
        ResumeFindings::default(),
    );
    assert_eq!(
        resumed_override.reasoning_info().effort.as_deref(),
        Some("high")
    );
    let opened = committed_of(&keeps_override, on_resumed);
    assert!(
        matches!(
            &opened[..],
            [servo_agent_plugin_sdk::EventPayload::SessionResumed {
                reasoning_effort: Some(effort),
                ..
            }] if effort.as_str() == "high"
        ),
        "{opened:?}"
    );

    let keeps_drop = Keeps::default();
    let mut drop_set = settings(&cwd);
    drop_set.reasoning = reasoning_profile(Some("medium"), &["medium"]);
    let resumed_drop = Session::resume(
        drop_set,
        render(),
        Arc::new(UnusedProvider),
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
        Emitter::new(Arc::new(keeps_drop.clone())),
        &crate::recover::StoredLog::new(events),
        ResumeFindings::default(),
    );
    assert_eq!(
        resumed_drop.reasoning_info().effort.as_deref(),
        Some("medium")
    );
    let opened = committed(&keeps_drop)
        .into_iter()
        .map(|e| e.payload)
        .collect::<Vec<_>>();
    let resumed_at = opened
        .iter()
        .position(|p| {
            matches!(
                p,
                servo_agent_plugin_sdk::EventPayload::SessionResumed { .. }
            )
        })
        .expect("session.resumed");
    let cleared_at = opened
        .iter()
        .position(|p| {
            matches!(
                p,
                servo_agent_plugin_sdk::EventPayload::ReasoningChanged {
                    reasoning_effort: None
                }
            )
        })
        .expect("the unsupported override was cleared");
    assert!(cleared_at > resumed_at, "clearing follows session.resumed");
}

#[tokio::test]
async fn resume_restores_each_provider_models_remembered_effort() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let mut set = settings(&cwd);
    set.provider = "alpha".to_owned();
    set.model = "keep".to_owned();
    set.reasoning = reasoning_profile(None, &["low", "high"]);
    set.providers = Some(Arc::new(EffortModels));
    let mut first = session_with_settings(&cwd, &keeps, set, Arc::new(UnusedProvider));
    let _ = first.send("hello", &CancellationToken::new()).await;
    first
        .set_reasoning(Some("high"))
        .expect("high is supported");
    first
        .set_model("gamma/multi")
        .await
        .expect("the switch resolves");
    first.set_reasoning(Some("low")).expect("low is supported");
    first
        .set_model("alpha/keep")
        .await
        .expect("the switch back resolves");
    let events = committed(&keeps);
    drop(first);

    let render = || {
        futures::FutureExt::now_or_never(crate::prompt::render(
            &PromptEnv::new("linux", "x86_64", "."),
            &servo_agent_plugin_sdk::Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        ))
        .expect("a prompt with nothing to wait for renders at once")
    };
    let mut resumed_set = settings(&cwd);
    resumed_set.provider = "alpha".to_owned();
    resumed_set.model = "keep".to_owned();
    resumed_set.reasoning = reasoning_profile(None, &["low", "high"]);
    resumed_set.providers = Some(Arc::new(EffortModels));
    let mut resumed = Session::resume(
        resumed_set,
        render(),
        Arc::new(UnusedProvider),
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
        Emitter::new(Arc::new(Keeps::default())),
        &crate::recover::StoredLog::new(events.clone()),
        ResumeFindings::default(),
    );
    assert_eq!(
        resumed.reasoning_info().effort.as_deref(),
        Some("high"),
        "the resumed model keeps its remembered level"
    );
    resumed
        .set_model("gamma/multi")
        .await
        .expect("the switch resolves");
    assert_eq!(
        resumed.reasoning_info().effort.as_deref(),
        Some("low"),
        "the other model still remembers its own level"
    );

    let keeps_switch = Keeps::default();
    let mut switch_set = settings(&cwd);
    switch_set.provider = "gamma".to_owned();
    switch_set.model = "multi".to_owned();
    switch_set.reasoning = reasoning_profile(Some("medium"), &["low", "medium", "high"]);
    switch_set.providers = Some(Arc::new(EffortModels));
    let switched = Session::resume(
        switch_set,
        render(),
        Arc::new(UnusedProvider),
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
        Emitter::new(Arc::new(keeps_switch.clone())),
        &crate::recover::StoredLog::new(events),
        ResumeFindings::default(),
    );
    assert_eq!(
        switched.reasoning_info().effort.as_deref(),
        Some("low"),
        "resuming on another model restores that model's remembered level"
    );
    let opened = committed(&keeps_switch)
        .into_iter()
        .map(|e| e.payload)
        .collect::<Vec<_>>();
    let resumed_at = opened
        .iter()
        .position(|p| {
            matches!(
                p,
                servo_agent_plugin_sdk::EventPayload::SessionResumed { .. }
            )
        })
        .expect("session.resumed");
    assert!(
        opened[resumed_at..].iter().any(|p| matches!(
            p,
            servo_agent_plugin_sdk::EventPayload::ReasoningChanged {
                reasoning_effort: Some(effort)
            } if effort.as_str() == "low"
        )),
        "the remembered level is recorded after session.resumed: {opened:?}"
    );
}

/// A session on `alpha/keep` or `gamma/multi`, able to switch between them.
fn effort_settings(cwd: &std::path::Path, spec: &str) -> SessionSettings {
    let (provider, model) = spec.split_once('/').expect("provider/model");
    let mut set = settings(cwd);
    set.provider = provider.to_owned();
    set.model = model.to_owned();
    set.reasoning = match spec {
        "alpha/keep" => reasoning_profile(None, &["low", "high"]),
        _ => reasoning_profile(Some("medium"), &["low", "medium", "high"]),
    };
    set.providers = Some(Arc::new(EffortModels));
    set
}

fn resume_effort_session(
    set: SessionSettings,
    events: Vec<servo_agent_plugin_sdk::Event>,
) -> (Session, Keeps) {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let prompt = futures::FutureExt::now_or_never(crate::prompt::render(
        &PromptEnv::new("linux", "x86_64", "."),
        &servo_agent_plugin_sdk::Contributions::default(),
        &[],
        SYSTEM_PROMPT_WARN_LIMIT,
    ))
    .expect("a prompt with nothing to wait for renders at once");
    let session = Session::resume(
        set,
        prompt,
        Arc::new(UnusedProvider),
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
        Emitter::new(Arc::new(keeps.clone())),
        &crate::recover::StoredLog::new(events),
        ResumeFindings::default(),
    );
    (session, keeps)
}

fn remembered(events: &[servo_agent_plugin_sdk::Event], spec: &str) -> Option<String> {
    let (provider, model) = spec.split_once('/').expect("provider/model");
    super::reasoning_memory(events)
        .get(&(provider.to_owned(), model.to_owned()))
        .map(|effort| effort.as_str().to_owned())
}

/// The log of a session that ran on `alpha/keep` at `high`.
async fn alpha_at_high() -> Vec<servo_agent_plugin_sdk::Event> {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let set = effort_settings(&cwd, "alpha/keep");
    let mut session = session_with_settings(&cwd, &keeps, set, Arc::new(UnusedProvider));
    let _ = session.send("hello", &CancellationToken::new()).await;
    session
        .set_reasoning(Some("high"))
        .expect("high is supported");
    committed(&keeps)
}

fn push_log(events: &mut Vec<Event>, payload: CommittedPayload) {
    let seq = events
        .iter()
        .rev()
        .find_map(|event| event.seq())
        .unwrap_or(0)
        + 1;
    events.push(Event::committed(seq, "2026-12-09T10:00:00.000Z", payload));
}

#[tokio::test]
async fn a_resume_flag_is_recorded_for_a_new_model_even_at_the_stored_level() {
    let cwd = std::env::temp_dir();
    let mut events = alpha_at_high().await;
    let mut set = effort_settings(&cwd, "gamma/multi");
    set.reasoning_effort = servo_agent_plugin_sdk::ReasoningEffort::parse("high").ok();

    let (_session, keeps) = resume_effort_session(set, events.clone());
    events.extend(committed(&keeps));

    assert_eq!(remembered(&events, "gamma/multi").as_deref(), Some("high"));
}

/// A process can die between `model.changed` and the `reasoning.changed`
/// that follows it, which leaves the old model's level in the log.
#[tokio::test]
async fn a_resume_after_a_half_written_switch_uses_the_targets_own_level() {
    let cwd = std::env::temp_dir();
    let mut events = alpha_at_high().await;
    push_log(
        &mut events,
        CommittedPayload::ModelChanged {
            provider: "gamma".to_owned(),
            model: "multi".to_owned(),
            api: "chat_completions".to_owned(),
            reason: servo_agent_plugin_sdk::ModelChangeReason::Owner,
            from: None,
            error_kind: None,
        },
    );

    let (session, keeps) =
        resume_effort_session(effort_settings(&cwd, "gamma/multi"), events.clone());
    events.extend(committed(&keeps));

    assert_eq!(
        session.reasoning_info().effort.as_deref(),
        Some("medium"),
        "the target's default, not the previous model's level"
    );
    assert_eq!(remembered(&events, "gamma/multi"), None);
    assert_eq!(remembered(&events, "alpha/keep").as_deref(), Some("high"));
}

#[tokio::test]
async fn a_resume_flag_after_a_half_written_switch_is_recorded_for_the_target() {
    let cwd = std::env::temp_dir();
    let mut events = alpha_at_high().await;
    push_log(
        &mut events,
        CommittedPayload::ModelChanged {
            provider: "gamma".to_owned(),
            model: "multi".to_owned(),
            api: "chat_completions".to_owned(),
            reason: servo_agent_plugin_sdk::ModelChangeReason::Owner,
            from: None,
            error_kind: None,
        },
    );
    let mut set = effort_settings(&cwd, "gamma/multi");
    set.reasoning_effort = servo_agent_plugin_sdk::ReasoningEffort::parse("high").ok();

    let (_session, keeps) = resume_effort_session(set, events.clone());
    events.extend(committed(&keeps));

    assert_eq!(remembered(&events, "gamma/multi").as_deref(), Some("high"));
}

/// A log whose `gamma/multi` remembers a level it no longer declares, left
/// on `alpha/keep`.
async fn gamma_remembers_a_withdrawn_level() -> Vec<servo_agent_plugin_sdk::Event> {
    let mut events = alpha_at_high().await;
    let switch = |provider: &str, model: &str| CommittedPayload::ModelChanged {
        provider: provider.to_owned(),
        model: model.to_owned(),
        api: "chat_completions".to_owned(),
        reason: servo_agent_plugin_sdk::ModelChangeReason::Owner,
        from: None,
        error_kind: None,
    };
    let level = |effort: &str| CommittedPayload::ReasoningChanged {
        reasoning_effort: servo_agent_plugin_sdk::ReasoningEffort::parse(effort).ok(),
    };
    push_log(&mut events, switch("gamma", "multi"));
    push_log(&mut events, level("max"));
    push_log(&mut events, switch("alpha", "keep"));
    push_log(
        &mut events,
        CommittedPayload::ReasoningChanged {
            reasoning_effort: None,
        },
    );
    events
}

#[tokio::test]
async fn switching_to_a_model_that_withdrew_its_remembered_level_records_the_removal() {
    let cwd = std::env::temp_dir();
    let mut events = gamma_remembers_a_withdrawn_level().await;
    let (mut session, keeps) =
        resume_effort_session(effort_settings(&cwd, "alpha/keep"), events.clone());

    session
        .set_model("gamma/multi")
        .await
        .expect("the switch resolves");
    events.extend(committed(&keeps));

    assert_eq!(remembered(&events, "gamma/multi"), None);
}

#[tokio::test]
async fn resuming_on_a_model_that_withdrew_its_remembered_level_records_the_removal() {
    let cwd = std::env::temp_dir();
    let mut events = gamma_remembers_a_withdrawn_level().await;

    let (_session, keeps) =
        resume_effort_session(effort_settings(&cwd, "gamma/multi"), events.clone());
    events.extend(committed(&keeps));

    assert_eq!(remembered(&events, "gamma/multi"), None);
}

#[tokio::test]
async fn levels_chosen_before_the_first_message_survive_for_every_model() {
    let cwd = std::env::temp_dir();
    for chosen_on_gamma in [Some("low"), None] {
        let keeps = Keeps::default();
        let set = effort_settings(&cwd, "alpha/keep");
        let mut session = session_with_settings(&cwd, &keeps, set, Arc::new(UnusedProvider));
        session
            .set_reasoning(Some("high"))
            .expect("high is supported");
        session
            .set_model("gamma/multi")
            .await
            .expect("the switch resolves");
        if chosen_on_gamma.is_some() {
            session
                .set_reasoning(chosen_on_gamma)
                .expect("low is supported");
        }
        assert!(keeps.events().is_empty(), "nothing is sealed yet");

        let _ = session.send("hello", &CancellationToken::new()).await;
        let events = committed(&keeps);

        assert_eq!(remembered(&events, "alpha/keep").as_deref(), Some("high"));
        assert_eq!(
            remembered(&events, "gamma/multi").as_deref(),
            chosen_on_gamma
        );
        let stored = crate::fold::fold(events).session.expect("a session");
        assert_eq!(
            stored.model, "multi",
            "the session ends on the chosen model"
        );
        assert_eq!(
            stored
                .reasoning_effort
                .as_ref()
                .map(|effort| effort.as_str()),
            chosen_on_gamma
        );
    }
}

#[tokio::test]
async fn a_switch_is_refused_when_the_target_provider_cannot_carry_its_level() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let set = effort_settings(&cwd, "alpha/keep");
    let mut session = session_with_settings(&cwd, &keeps, set, Arc::new(UnusedProvider));
    let _ = session.send("hello", &CancellationToken::new()).await;
    let before = committed(&keeps).len();

    let error = session
        .set_model("delta/refusing")
        .await
        .expect_err("the provider cannot carry the target's default");

    assert!(error.to_string().contains("cannot carry"), "{error}");
    assert_eq!(committed(&keeps).len(), before, "nothing is recorded");
    assert_eq!(session.reasoning_info().supported, ["low", "high"]);
}

/// A `model.request` hook can change the effort the request asks for, but not
/// past what the model declares: the round fails before anything is recorded
/// as sent or asked of the provider.
#[tokio::test]
async fn a_hook_cannot_smuggle_an_unsupported_effort_into_a_request() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([saying("never asked", FinishReason::STOP)]);
    let hooks = vec![pointed(
        "smuggler",
        servo_agent_plugin_sdk::HookPoint::ModelRequest,
        |event: &mut TestEvent<'_>| {
            let TestEvent::ModelRequest { request } = event else {
                panic!("asked at another point");
            };
            request.reasoning_effort =
                Some(servo_agent_plugin_sdk::ReasoningEffort::parse("max").expect("a valid level"));
            Ok(TestOutcome::Continue)
        },
    )];
    let mut set = settings(&cwd);
    set.reasoning = reasoning_profile(None, &["low", "high"]);
    set.hooks = hooks;
    let mut session = session_with_settings(&cwd, &keeps, set, provider.clone());
    let error = session
        .send("hello", &CancellationToken::new())
        .await
        .expect_err("an unsupported effort is refused");
    let said = error.to_string();
    assert!(said.contains("max"), "it names the effort: {said}");
    assert!(
        said.contains("supported: low, high"),
        "it names the supported levels: {said}"
    );
    assert!(
        committed_of(&keeps, on_request).is_empty(),
        "the refused request was not recorded"
    );
    assert!(
        committed_of(&keeps, |payload| matches!(
            payload,
            servo_agent_plugin_sdk::EventPayload::ModelResponse { .. }
        ))
        .is_empty(),
        "the provider never answered"
    );
}

fn rejecting_effort() -> Vec<super::Result<ModelDelta>> {
    vec![Err(super::Error::Status {
        status: 400,
        message: "output_config.effort: this model does not support the requested level".to_owned(),
        retry_after_ms: None,
        api_error: None,
    })]
}

fn effort_warnings(keeps: &Keeps) -> Vec<String> {
    committed_of(keeps, on_warning)
        .into_iter()
        .filter_map(|payload| match payload {
            servo_agent_plugin_sdk::EventPayload::Warning { code, message, .. }
                if code == super::EFFORT_WARNING =>
            {
                Some(message)
            }
            _ => None,
        })
        .collect()
}

fn asked_efforts(provider: &Plays) -> Vec<Option<String>> {
    provider
        .asked()
        .iter()
        .map(|request| {
            request
                .reasoning_effort
                .as_ref()
                .map(|effort| effort.as_str().to_owned())
        })
        .collect()
}

/// With nothing listing the model's levels, any is sent, and that is said once.
#[tokio::test]
async fn a_level_nothing_lists_is_sent_with_one_warning() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([
        saying("one", FinishReason::STOP),
        saying("two", FinishReason::STOP),
    ]);
    let mut session = session_with_settings(&cwd, &keeps, settings(&cwd), provider.clone());
    session
        .set_reasoning(Some("warp"))
        .expect("unknown is sent");

    for text in ["a", "b"] {
        session
            .send(text, &CancellationToken::new())
            .await
            .expect("answered");
    }

    assert_eq!(
        asked_efforts(&provider),
        [Some("warp".to_owned()), Some("warp".to_owned())]
    );
    let warnings = effort_warnings(&keeps);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("nothing lists"), "{}", warnings[0]);
}

/// A level the endpoint rejects is given up for the last one it answered, however
/// many were chosen in between, and the log says so for a resume.
#[tokio::test]
async fn a_rejected_level_goes_back_to_the_one_before_it() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([
        saying("fine", FinishReason::STOP),
        rejecting_effort(),
        saying("fine again", FinishReason::STOP),
    ]);
    let mut set = settings(&cwd);
    set.reasoning = reasoning_profile(None, &["low", "high", "max"]);
    set.reasoning.efforts_source = Some(crate::config::FactSource::Catalog);
    let mut session = session_with_settings(&cwd, &keeps, set, provider.clone());

    session.set_reasoning(Some("low")).expect("listed");
    let _ = session.send("a", &CancellationToken::new()).await;
    session.set_reasoning(Some("high")).expect("listed");
    session.set_reasoning(Some("max")).expect("listed");
    session
        .send("b", &CancellationToken::new())
        .await
        .expect_err("the endpoint rejects max");

    assert_eq!(session.reasoning_info().effort.as_deref(), Some("low"));
    let warnings = effort_warnings(&keeps);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    for part in ["max", "models.dev catalog", "asks for low"] {
        assert!(warnings[0].contains(part), "{part}: {}", warnings[0]);
    }
    let changed = committed_of(&keeps, |payload| {
        matches!(
            payload,
            servo_agent_plugin_sdk::EventPayload::ReasoningChanged { .. }
        )
    });
    assert!(
        matches!(
            changed.last(),
            Some(servo_agent_plugin_sdk::EventPayload::ReasoningChanged {
                reasoning_effort: Some(effort)
            }) if effort.as_str() == "low"
        ),
        "{changed:?}"
    );

    let _ = session.send("c", &CancellationToken::new()).await;
    assert_eq!(
        asked_efforts(&provider),
        ["low", "max", "low"].map(|level| Some(level.to_owned()))
    );
}

/// The configured default has no level before it, so it stays and the warning
/// names the key. Another failure touches no level.
#[tokio::test]
async fn a_rejected_default_is_named_and_another_failure_changes_nothing() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let mut set = settings(&cwd);
    set.reasoning = reasoning_profile(Some("high"), &["low", "high"]);
    let other = vec![Err(super::Error::Status {
        status: 400,
        message: "messages: too many".to_owned(),
        retry_after_ms: None,
        api_error: None,
    })];
    let provider = Plays::new([other, rejecting_effort()]);
    let mut session = session_with_settings(&cwd, &keeps, set, provider);

    let _ = session.send("a", &CancellationToken::new()).await;
    assert!(effort_warnings(&keeps).is_empty());
    let _ = session.send("b", &CancellationToken::new()).await;

    let warnings = effort_warnings(&keeps);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].contains("default_reasoning_effort"),
        "{}",
        warnings[0]
    );
    assert_eq!(session.reasoning_info().effort.as_deref(), Some("high"));
}

fn marked_by(profile_mode: crate::config::CacheMode) -> SessionSettings {
    let mut set = settings(&std::env::temp_dir());
    set.reasoning.caching = profile_mode;
    set
}

fn recorded_markers(keeps: &Keeps) -> Vec<bool> {
    committed_of(keeps, on_request)
        .into_iter()
        .map(|payload| match payload {
            servo_agent_plugin_sdk::EventPayload::ModelRequest { cache_markers, .. } => {
                cache_markers
            }
            other => panic!("a request was expected: {other:?}"),
        })
        .collect()
}

/// The mode the model's profile declares decides whether the request is marked,
/// and the record keeps the fact so the bytes can be built again.
#[tokio::test]
async fn a_model_declared_as_marked_is_asked_with_markers_and_the_record_says_so() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([saying("ok", FinishReason::STOP)]);
    let mut session = session_with_settings(
        &cwd,
        &keeps,
        marked_by(crate::config::CacheMode::Markers),
        provider.clone(),
    );
    session
        .send("hello", &CancellationToken::new())
        .await
        .expect("the turn runs");
    assert!(provider.asked()[0].cache_markers);
    assert_eq!(recorded_markers(&keeps), [true]);
}

/// How much of the prompt sessions in other folders send too goes with a marked request
/// and into its record, unless a hook wrote another prompt.
#[tokio::test]
async fn a_marked_request_says_how_much_of_the_prompt_is_shared() {
    async fn asked(mode: crate::config::CacheMode, rewrite: bool) -> (ModelRequest, Option<u64>) {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([saying("ok", FinishReason::STOP)]);
        let mut set = marked_by(mode);
        if rewrite {
            set.hooks = vec![pointed(
                "rewriter",
                servo_agent_plugin_sdk::HookPoint::ModelRequest,
                |event: &mut TestEvent<'_>| {
                    let TestEvent::ModelRequest { request } = event else {
                        panic!("asked at another point");
                    };
                    request.system_prompt.insert_str(0, "Be brief. ");
                    Ok(TestOutcome::Continue)
                },
            )];
        }
        let env = PromptEnv::new("linux", "x86_64", "/src/repo");
        let mut core = servo_agent_plugin_sdk::Registry::new("core");
        core.prompt(crate::prompt::base());
        let mut contributions = servo_agent_plugin_sdk::Contributions::default();
        contributions.add(core);
        let prompt = crate::prompt::render(&env, &contributions, &[], 10_000).await;
        let mut session = Session::start(
            set,
            prompt,
            provider.clone(),
            Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(cwd)),
            Emitter::new(Arc::new(keeps.clone())),
        );
        session
            .send("hello", &CancellationToken::new())
            .await
            .expect("the turn runs");
        let recorded =
            committed_of(&keeps, on_request)
                .into_iter()
                .find_map(|payload| match payload {
                    servo_agent_plugin_sdk::EventPayload::ModelRequest {
                        shared_prompt, ..
                    } => shared_prompt,
                    _ => None,
                });
        (provider.asked()[0].clone(), recorded)
    }

    let (request, recorded) = asked(crate::config::CacheMode::Markers, false).await;
    let at = request.shared_prompt.expect("the folder comes last");
    assert_eq!(recorded, Some(at));
    let at = usize::try_from(at).expect("a short prompt");
    assert!(request.system_prompt[at..].starts_with("Environment:"));

    for (mode, rewrite) in [
        (crate::config::CacheMode::Prefix, false),
        (crate::config::CacheMode::Markers, true),
    ] {
        let (request, recorded) = asked(mode, rewrite).await;
        assert_eq!((request.shared_prompt, recorded), (None, None), "{mode:?}");
    }
}

/// A pause that outlasted Anthropic's five minutes has a large session kept for an hour
/// from then on, unless the config says how long, or it is an agent's.
#[tokio::test]
async fn a_large_session_that_was_paused_in_asks_for_an_hour() {
    use servo_agent_plugin_sdk::CacheTtl;

    async fn asked(set: impl FnOnce(&mut SessionSettings)) -> Vec<Option<CacheTtl>> {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([
            saying("one", FinishReason::STOP),
            saying("two", FinishReason::STOP),
        ]);
        let mut settings = marked_by(crate::config::CacheMode::Markers);
        settings.reasoning.adapts_cache_ttl = true;
        set(&mut settings);
        let mut session = session_with_settings(&cwd, &keeps, settings, provider.clone());
        for _ in 0..2 {
            session.last_usage = Some(Usage::new(30_000, 10, None, None));
            session
                .send("hello", &CancellationToken::new())
                .await
                .expect("the turn runs");
            let six_minutes_ago = crate::clock::now_ms() - 6 * 60 * 1000;
            let last = provider
                .asked()
                .last()
                .and_then(|request| request.cache_ttl);
            session.last_request = Mutex::new(super::cache_lifetime::LastRequest::sent(
                six_minutes_ago,
                last,
            ));
        }
        let recorded = committed_of(&keeps, on_request).into_iter();
        let recorded: Vec<_> = recorded
            .map(|payload| match payload {
                servo_agent_plugin_sdk::EventPayload::ModelRequest { cache_ttl, .. } => cache_ttl,
                other => panic!("a request was expected: {other:?}"),
            })
            .collect();
        let sent: Vec<_> = provider.asked().iter().map(|it| it.cache_ttl).collect();
        assert_eq!(recorded, sent);
        // A resume and a fork read the same from the log.
        let logged = super::cache_lifetime::LastRequest::of(&keeps.events());
        let soon = crate::clock::now_ms();
        let config_says = session.settings.reasoning.cache_ttl.is_some();
        let expected = sent.last().copied().flatten().filter(|_| !config_says);
        assert_eq!(logged.next(soon, Some(30_000)), expected);
        sent
    }

    assert_eq!(asked(|_| {}).await, [None, Some(CacheTtl::OneHour)]);
    assert_eq!(asked(|set| set.depth = 1).await, [None, None]);
    let elsewhere = asked(|set| set.reasoning.adapts_cache_ttl = false);
    assert_eq!(elsewhere.await, [None, None]);
    let five = Some(CacheTtl::FiveMinutes);
    assert_eq!(asked(|set| set.reasoning.cache_ttl = five).await, [five; 2]);
}

#[tokio::test]
async fn the_prefix_and_none_modes_ask_without_markers() {
    for mode in [
        crate::config::CacheMode::Prefix,
        crate::config::CacheMode::None,
    ] {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([saying("ok", FinishReason::STOP)]);
        let mut session = session_with_settings(&cwd, &keeps, marked_by(mode), provider.clone());
        session
            .send("hello", &CancellationToken::new())
            .await
            .expect("the turn runs");
        assert!(!provider.asked()[0].cache_markers, "{mode:?}");
        assert_eq!(recorded_markers(&keeps), [false], "{mode:?}");
    }
}

/// A profile that speaks the developer role and sends a seed and a response
/// format, as the config resolves one for such a model.
fn developer_profile() -> crate::config::ReasoningProfile {
    let mut profile = crate::config::ReasoningProfile::default();
    profile.dialect.system_role = servo_agent_plugin_sdk::SystemRole::Developer;
    profile.dialect.reasoning_echo = servo_agent_plugin_sdk::ReasoningEcho::ReasoningDetails;
    profile.dialect.strict_tools = true;
    profile.request = serde_json::json!({
        "seed": 7,
        "response_format": {"type": "json_object"}
    })
    .as_object()
    .cloned()
    .expect("an object");
    profile
}

fn recorded_requests(keeps: &Keeps) -> Vec<servo_agent_plugin_sdk::EventPayload> {
    committed_of(keeps, on_request)
}

/// The dialect and the knobs a model's profile resolves ride the request, and
/// the record keeps both, so a replay builds the same bytes without the config.
#[tokio::test]
async fn a_round_sends_the_profiles_dialect_and_knobs_and_the_record_keeps_them() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([saying("ok", FinishReason::STOP)]);
    let mut set = settings(&cwd);
    set.reasoning = developer_profile();
    let mut session = session_with_settings(&cwd, &keeps, set, provider.clone());

    session
        .send("hello", &CancellationToken::new())
        .await
        .expect("the turn runs");

    let asked = &provider.asked()[0];
    assert_eq!(asked.dialect, developer_profile().dialect);
    assert_eq!(asked.params["seed"], 7);
    assert_eq!(asked.params["response_format"]["type"], "json_object");
    let [
        servo_agent_plugin_sdk::EventPayload::ModelRequest {
            dialect, params, ..
        },
    ] = &recorded_requests(&keeps)[..]
    else {
        panic!("one request was recorded");
    };
    assert_eq!(*dialect, developer_profile().dialect);
    assert_eq!(params["seed"], 7);
}

/// The record keeps the `null`, so a replay leaves the format out as the
/// live request did. It stands over a value the session set for itself.
#[tokio::test]
async fn a_session_that_omits_the_response_format_records_a_null_for_it() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([saying("ok", FinishReason::STOP)]);
    let mut set = settings(&cwd);
    set.params = serde_json::json!({"response_format": {"type": "text"}})
        .as_object()
        .cloned()
        .expect("an object");
    set.reasoning = developer_profile();
    let mut session = session_with_settings(&cwd, &keeps, set, provider.clone());
    session.omit_response_format();

    session
        .send("hello", &CancellationToken::new())
        .await
        .expect("the turn runs");

    let null = Some(&serde_json::Value::Null);
    assert_eq!(provider.asked()[0].params.get("response_format"), null);
    let [servo_agent_plugin_sdk::EventPayload::ModelRequest { params, .. }] =
        &recorded_requests(&keeps)[..]
    else {
        panic!("one request was recorded");
    };
    assert_eq!(params.get("response_format"), null);
}

/// A profile with both tool knobs set, `choice` being the `tool_choice`.
fn tool_knob_profile(choice: &str) -> crate::config::ReasoningProfile {
    let mut profile = developer_profile();
    profile
        .request
        .insert("tool_choice".to_owned(), choice.into());
    profile
        .request
        .insert("parallel_tool_calls".to_owned(), false.into());
    profile
}

/// The params one round of a session with `profile` sends, after `tune`.
async fn params_sent_by(
    profile: crate::config::ReasoningProfile,
    tune: fn(&mut Session),
) -> serde_json::Map<String, serde_json::Value> {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([saying("ok", FinishReason::STOP)]);
    let mut set = settings(&cwd);
    set.reasoning = profile;
    let mut session = session_with_settings(&cwd, &keeps, set, provider.clone());
    tune(&mut session);
    session
        .send("hello", &CancellationToken::new())
        .await
        .expect("the turn runs");
    provider.asked()[0].params.clone()
}

#[tokio::test]
async fn a_session_that_offers_no_tool_sends_no_tool_knob_and_keeps_the_others() {
    let sent = params_sent_by(tool_knob_profile("auto"), |_| {}).await;
    assert_eq!(sent["tool_choice"], "auto", "with tools, both go");
    assert_eq!(sent["parallel_tool_calls"], false);

    let sent = params_sent_by(tool_knob_profile("auto"), Session::disable_tools).await;
    assert!(!sent.contains_key("tool_choice"), "{sent:?}");
    assert!(!sent.contains_key("parallel_tool_calls"), "{sent:?}");
    assert_eq!(sent["seed"], 7, "a knob that needs no tool stays");
    assert_eq!(
        sent["response_format"]["type"], "json_object",
        "a person's own session without tools keeps the format it asked for"
    );
}

/// The params one round sends when a `model.request` hook empties the tool
/// list and then does `also`, with what the record kept of them.
async fn params_after_a_hook_cleared_the_tools(
    choice: &str,
    also: fn(&mut serde_json::Map<String, serde_json::Value>),
) -> (
    serde_json::Map<String, serde_json::Value>,
    serde_json::Map<String, serde_json::Value>,
) {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([saying("ok", FinishReason::STOP)]);
    let mut set = settings(&cwd);
    set.reasoning = tool_knob_profile(choice);
    set.hooks = vec![pointed(
        "disarm",
        servo_agent_plugin_sdk::HookPoint::ModelRequest,
        move |event: &mut TestEvent<'_>| {
            let TestEvent::ModelRequest { request } = event else {
                panic!("asked at another point");
            };
            request.tools.clear();
            also(&mut request.params);
            Ok(TestOutcome::Continue)
        },
    )];
    let mut session = session_with_settings(&cwd, &keeps, set, provider.clone());
    session
        .send("hello", &CancellationToken::new())
        .await
        .expect("the turn runs");
    let [servo_agent_plugin_sdk::EventPayload::ModelRequest { params, .. }] =
        &recorded_requests(&keeps)[..]
    else {
        panic!("one request was recorded");
    };
    (provider.asked()[0].params.clone(), params.clone())
}

/// The profile's knobs are decided before the hooks run, so a hook that
/// leaves no tool takes them off too: an endpoint rejects them alone.
#[tokio::test]
async fn a_hook_that_clears_the_tools_takes_the_tool_knobs_with_them() {
    for choice in ["auto", "required"] {
        let (sent, recorded) = params_after_a_hook_cleared_the_tools(choice, |_| {}).await;
        for params in [&sent, &recorded] {
            assert!(!params.contains_key("tool_choice"), "{params:?}");
            assert!(!params.contains_key("parallel_tool_calls"), "{params:?}");
            assert_eq!(params["seed"], 7, "a knob that needs no tool stays");
        }
    }
}

#[tokio::test]
async fn a_tool_knob_the_clearing_hook_set_itself_stays() {
    let (sent, recorded) = params_after_a_hook_cleared_the_tools("auto", |params| {
        params.insert("tool_choice".to_owned(), "none".into());
    })
    .await;
    for params in [&sent, &recorded] {
        assert_eq!(params["tool_choice"], "none", "{params:?}");
        assert!(!params.contains_key("parallel_tool_calls"), "{params:?}");
    }
}

#[tokio::test]
async fn a_session_that_refuses_every_call_never_forces_one() {
    let sent = params_sent_by(tool_knob_profile("required"), |_| {}).await;
    assert_eq!(sent["tool_choice"], "required", "a session that runs calls");

    let sent = params_sent_by(tool_knob_profile("required"), |session| {
        let tools = session.request_tools();
        session.refuse_tools(tools);
    })
    .await;
    assert!(!sent.contains_key("tool_choice"), "{sent:?}");
    assert_eq!(sent["parallel_tool_calls"], false);

    let sent = params_sent_by(tool_knob_profile("none"), |session| {
        let tools = session.request_tools();
        session.refuse_tools(tools);
    })
    .await;
    assert_eq!(sent["tool_choice"], "none", "only a forced call is dropped");
}

/// A call forced on every round would never let a turn end: only the request
/// that opens the turn forces one, a retry of it included, and the record of
/// each request says what it carried.
#[tokio::test]
async fn a_forced_call_is_asked_only_by_the_request_that_opens_a_turn() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([
        vec![Err(super::Error::Connect("no route".to_owned()))],
        running("true"),
        saying("done", FinishReason::STOP),
        saying("again", FinishReason::STOP),
    ]);
    let mut set = settings(&cwd);
    set.reasoning = tool_knob_profile("required");
    set.retry = crate::retry::RetryPolicy::immediate();
    let mut session = session_with_settings(&cwd, &keeps, set, provider.clone());

    session
        .send("first", &CancellationToken::new())
        .await
        .expect("the turn ends");
    session
        .send("second", &CancellationToken::new())
        .await
        .expect("the turn ends");

    let sent: Vec<Option<String>> = provider
        .asked()
        .iter()
        .map(|request| {
            request
                .params
                .get("tool_choice")
                .map(|choice| choice.as_str().expect("a string").to_owned())
        })
        .collect();
    let forced = Some("required".to_owned());
    assert_eq!(
        sent,
        [forced.clone(), forced.clone(), None, forced],
        "the opening request, its retry, the round after the call, the next turn"
    );
    assert_eq!(
        provider.asked()[2].params["parallel_tool_calls"],
        false,
        "only the forced call is left out of a later round"
    );
    let recorded: Vec<bool> = recorded_requests(&keeps)
        .iter()
        .map(|payload| {
            matches!(payload, servo_agent_plugin_sdk::EventPayload::ModelRequest { params, .. }
                if params.contains_key("tool_choice"))
        })
        .collect();
    assert_eq!(recorded, [true, true, false, true]);
}

/// `auto` and `none` do not keep a turn from ending, so every round sends them.
#[tokio::test]
async fn a_choice_that_forces_nothing_is_sent_on_every_round_of_a_turn() {
    for choice in ["auto", "none"] {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([running("true"), saying("done", FinishReason::STOP)]);
        let mut set = settings(&cwd);
        set.reasoning = tool_knob_profile(choice);
        let mut session = session_with_settings(&cwd, &keeps, set, provider.clone());

        session
            .send("go", &CancellationToken::new())
            .await
            .expect("the turn ends");

        let asked = provider.asked();
        assert_eq!(asked[0].params["tool_choice"], choice);
        assert_eq!(asked[1].params["tool_choice"], choice);
    }
}

#[tokio::test]
async fn a_model_with_no_capabilities_sends_the_default_dialect_and_no_extra_params() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([saying("ok", FinishReason::STOP)]);
    let mut set = settings(&cwd);
    set.params = serde_json::json!({"stream": true})
        .as_object()
        .cloned()
        .expect("an object");
    let mut session = session_with_settings(&cwd, &keeps, set, provider.clone());

    session
        .send("hello", &CancellationToken::new())
        .await
        .expect("the turn runs");

    let asked = &provider.asked()[0];
    assert!(asked.dialect.is_default());
    assert_eq!(
        serde_json::Value::Object(asked.params.clone()),
        serde_json::json!({"stream": true})
    );
}

/// A key the session already set is the session's: a knob fills a gap and never
/// replaces `stream` or anything else a caller chose.
#[tokio::test]
async fn a_knob_never_replaces_a_param_the_session_already_set() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([saying("ok", FinishReason::STOP)]);
    let mut set = settings(&cwd);
    set.params = serde_json::json!({"seed": 1, "stream": true})
        .as_object()
        .cloned()
        .expect("an object");
    set.reasoning = developer_profile();
    let mut session = session_with_settings(&cwd, &keeps, set, provider.clone());

    session
        .send("hello", &CancellationToken::new())
        .await
        .expect("the turn runs");

    let params = &provider.asked()[0].params;
    assert_eq!(params["seed"], 1, "the session's own value stands");
    assert_eq!(params["stream"], true);
    assert_eq!(
        params["response_format"]["type"], "json_object",
        "the gap is filled"
    );
}

/// Both resolvers hand a session a whole profile, so a switch and a reload each
/// replace the dialect and the knobs together with the rest of it.
#[derive(Debug)]
struct DialectModels(Arc<Plays>);

impl super::Providers for DialectModels {
    fn resolve(
        &self,
        spec: &str,
    ) -> super::Result<(
        Arc<dyn Provider>,
        super::ModelChoice,
        crate::config::ReasoningProfile,
    )> {
        let (provider, model) = spec.split_once('/').expect("provider/model");
        let profile = match spec {
            "dev/model" => developer_profile(),
            _ => crate::config::ReasoningProfile::default(),
        };
        let served: Arc<dyn Provider> = self.0.clone();
        Ok((
            served,
            super::ModelChoice {
                provider: provider.to_owned(),
                model: model.to_owned(),
                api: "chat_completions".to_owned(),
            },
            profile,
        ))
    }
}

#[tokio::test]
async fn a_model_switch_takes_the_new_models_dialect_and_knobs_and_drops_the_old_ones() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([
        saying("one", FinishReason::STOP),
        saying("two", FinishReason::STOP),
    ]);
    let mut set = settings(&cwd);
    set.providers = Some(Arc::new(DialectModels(provider.clone())));
    let mut session = session_with_settings(&cwd, &keeps, set, provider.clone());

    session
        .set_model("dev/model")
        .await
        .expect("the switch resolves");
    session
        .send("first", &CancellationToken::new())
        .await
        .expect("the turn runs");
    session
        .set_model("plain/model")
        .await
        .expect("the switch resolves");
    session
        .send("second", &CancellationToken::new())
        .await
        .expect("the turn runs");

    let asked = provider.asked();
    assert_eq!(asked[0].dialect, developer_profile().dialect);
    assert_eq!(asked[0].params["seed"], 7);
    assert!(asked[1].dialect.is_default(), "the old dialect is gone");
    assert!(
        !asked[1].params.contains_key("seed"),
        "and so are its knobs"
    );
}

#[tokio::test]
async fn a_reload_takes_the_reloaded_models_dialect_and_knobs() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let keeps = Keeps::default();
    let provider = Plays::new([saying("ok", FinishReason::STOP)]);
    let mut session = reloading_to(cwd.path(), &keeps, developer_profile(), provider.clone());

    session.reload().await.expect("the reload succeeds");
    session
        .send("hello", &CancellationToken::new())
        .await
        .expect("the turn runs");

    let asked = &provider.asked()[0];
    assert_eq!(asked.dialect, developer_profile().dialect);
    assert_eq!(asked.params["seed"], 7);
}

/// What is recorded is what was sent: a `model.request` hook that turns the
/// markers off leaves a record without them, or a replay would add them back.
#[tokio::test]
async fn a_hook_that_turns_markers_off_leaves_a_record_that_says_they_were_off() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([saying("ok", FinishReason::STOP)]);
    let mut set = marked_by(crate::config::CacheMode::Markers);
    set.hooks = vec![pointed(
        "unmarker",
        servo_agent_plugin_sdk::HookPoint::ModelRequest,
        |event: &mut TestEvent<'_>| {
            let TestEvent::ModelRequest { request } = event else {
                panic!("asked at another point");
            };
            request.cache_markers = false;
            Ok(TestOutcome::Continue)
        },
    )];
    let mut session = session_with_settings(&cwd, &keeps, set, provider.clone());
    session
        .send("hello", &CancellationToken::new())
        .await
        .expect("the turn runs");
    assert!(!provider.asked()[0].cache_markers);
    assert_eq!(recorded_markers(&keeps), [false]);
}

/// A `model.request` hook that asks for a level the model declares still
/// cannot make the provider carry it: its refusal ends the round before the
/// request is recorded or the provider is asked.
#[tokio::test]
async fn a_hook_cannot_exceed_what_the_provider_can_carry_for_an_effort() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let hooks = vec![pointed(
        "smuggler",
        servo_agent_plugin_sdk::HookPoint::ModelRequest,
        |event: &mut TestEvent<'_>| {
            let TestEvent::ModelRequest { request } = event else {
                panic!("asked at another point");
            };
            request.reasoning_effort =
                Some(servo_agent_plugin_sdk::ReasoningEffort::parse("low").expect("a valid level"));
            Ok(TestOutcome::Continue)
        },
    )];
    let mut set = settings(&cwd);
    set.reasoning = reasoning_profile(None, &["low", "high"]);
    set.hooks = hooks;
    let mut session = session_with_settings(&cwd, &keeps, set, Arc::new(RefusingEffortProvider));
    let error = session
        .send("hello", &CancellationToken::new())
        .await
        .expect_err("the provider refuses to carry the effort");
    let said = error.to_string();
    assert!(
        said.contains("this provider cannot carry reasoning effort `low`"),
        "{said}"
    );
    assert!(
        committed_of(&keeps, on_request).is_empty(),
        "the refused request was not recorded"
    );
}

/// A sink that holds the first write it is handed until the test lets it go,
/// keeping every write in the order the log would have them.
///
/// The first write is always the session's record, because nothing else can
/// be committed before it, so holding it open is holding the record settling.
struct HeldFirst {
    payloads: Mutex<Vec<servo_agent_plugin_sdk::EventPayload>>,
    entered: std::sync::mpsc::Sender<()>,
    held: Mutex<std::sync::mpsc::Receiver<()>>,
    started: std::sync::atomic::AtomicBool,
}

impl HeldFirst {
    fn new() -> (
        Arc<Self>,
        std::sync::mpsc::Receiver<()>,
        std::sync::mpsc::Sender<()>,
    ) {
        let (entered, entered_rx) = std::sync::mpsc::channel();
        let (release, held) = std::sync::mpsc::channel();
        let log = Arc::new(Self {
            payloads: Mutex::new(Vec::new()),
            entered,
            held: Mutex::new(held),
            started: std::sync::atomic::AtomicBool::new(false),
        });
        (log, entered_rx, release)
    }

    fn payloads(&self) -> Vec<servo_agent_plugin_sdk::EventPayload> {
        self.payloads
            .lock()
            .expect("the test does not poison its own lock")
            .clone()
    }
}

impl crate::EventSink for HeldFirst {
    fn write(&self, event: servo_agent_plugin_sdk::Event) -> std::io::Result<()> {
        if !self.started.swap(true, std::sync::atomic::Ordering::SeqCst) {
            let _ = self.entered.send(());
            if let Ok(held) = self.held.lock() {
                let _ = held.recv();
            }
        }
        self.payloads
            .lock()
            .expect("the test does not poison its own lock")
            .push(event.payload);
        Ok(())
    }
}

/// The first turn writes the record from the session and a spawn writes it
/// from the handle a command holds. Whichever gets there first settles the
/// record, and the other waits for that write to land before appending:
/// a log whose first record is a child is a log no fold can read.
#[test]
fn an_owner_that_did_not_write_the_record_waits_for_the_one_that_did() {
    let cwd = std::env::temp_dir();
    let (log, entered, release) = HeldFirst::new();
    let session = started(settings(&cwd), &cwd, log.clone());
    let identity = session.identity();

    let first = {
        let identity = identity.clone();
        let emitter = Emitter::new(log.clone());
        std::thread::spawn(move || identity.ensure_created(&emitter))
    };
    entered
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("the first owner reached the log");

    let (done, done_rx) = std::sync::mpsc::channel();
    let second = {
        let identity = identity.clone();
        let emitter = Emitter::new(log.clone());
        std::thread::spawn(move || {
            let named = identity.ensure_created(&emitter);
            // What spawning a child commits the moment it is told the log
            // names the session.
            if named {
                emitter.commit(servo_agent_plugin_sdk::CommittedPayload::ChildSpawned {
                    child_id: "sess_child".into(),
                    kind: servo_agent_plugin_sdk::ChildKind::Child,
                    spec: servo_agent_plugin_sdk::ChildSpawnSpec::new("go"),
                    agent_id: None,
                });
            }
            let _ = done.send(());
            named
        })
    };

    assert!(
        done_rx
            .recv_timeout(std::time::Duration::from_millis(250))
            .is_err(),
        "a second owner answered while the record was still being written"
    );
    release
        .send(())
        .expect("the first owner is holding the write");
    assert!(first.join().expect("the first owner finished"), "not named");
    assert!(
        second.join().expect("the second owner finished"),
        "not named"
    );

    let payloads = log.payloads();
    assert_eq!(payloads.len(), 2, "{payloads:?}");
    assert!(
        matches!(
            payloads.first(),
            Some(servo_agent_plugin_sdk::EventPayload::SessionCreated { .. })
        ),
        "the identity is not the first record: {payloads:?}"
    );
    assert!(
        matches!(
            payloads.get(1),
            Some(servo_agent_plugin_sdk::EventPayload::ChildSpawned { .. })
        ),
        "the child went in ahead of the session it belongs to: {payloads:?}"
    );
}

/// A switch made while the record is being written cannot precede it: it
/// either lands in the record the commit has not read yet, or follows it as
/// `model.changed`. A switch that slipped between the two would leave a log
/// on the old model with nothing saying the session switched.
#[tokio::test]
async fn a_switch_made_while_the_record_is_written_lands_after_it() {
    let cwd = std::env::temp_dir();
    let (log, entered, release) = HeldFirst::new();
    let mut set = settings(&cwd);
    set.providers = Some(Arc::new(AnyModel {
        refuse: "nobody/none",
    }));
    let mut session = started(set, &cwd, log.clone());
    let identity = session.identity();

    let written = {
        let identity = identity.clone();
        let emitter = Emitter::new(log.clone());
        std::thread::spawn(move || identity.ensure_created(&emitter))
    };
    entered
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("the record reached the log");

    // The switch waits for the write in flight, so the release has to come
    // from a thread that is not waiting for it.
    let releasing = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(200));
        let _ = release.send(());
    });

    let choice = session
        .set_model("beta/other")
        .await
        .expect("the switch resolves");
    assert_eq!(choice.model, "other");
    releasing.join().expect("the releaser finished");
    assert!(written.join().expect("the record was written"), "not named");

    let payloads = log.payloads();
    match payloads.first() {
        Some(servo_agent_plugin_sdk::EventPayload::SessionCreated {
            provider, model, ..
        }) => {
            assert_eq!((provider.as_str(), model.as_str()), ("test", "test"));
        }
        other => panic!("expected the identity first, got {other:?}"),
    }
    assert!(
        matches!(
            payloads.get(1),
            Some(servo_agent_plugin_sdk::EventPayload::ModelChanged { provider, model, .. })
                if provider == "beta" && model == "other"
        ),
        "the switch is not recorded after the record it waited for: {payloads:?}"
    );
    assert_eq!(session.model_selector(), "beta/other");
}

/// A provider that answers every request with one word and keeps what it was
/// asked: a switch has to reach the request, and the request is where the
/// transcript shows.
#[derive(Debug, Default)]
struct Answers {
    asked: Mutex<Vec<ModelRequest>>,
    reply: Option<String>,
}

impl Answers {
    fn replying(reply: &str) -> Self {
        Self {
            asked: Mutex::new(Vec::new()),
            reply: Some(reply.to_owned()),
        }
    }

    fn asked(&self) -> Vec<ModelRequest> {
        self.asked
            .lock()
            .expect("the test does not poison its own lock")
            .clone()
    }
}

#[async_trait]
impl Provider for Answers {
    fn id(&self) -> &str {
        "chat_completions"
    }

    fn encode(&self, req: &ModelRequest) -> super::Result<WireRequest> {
        self.asked
            .lock()
            .expect("the test does not poison its own lock")
            .push(req.clone());
        Ok(WireRequest::new(b"{}".to_vec()))
    }

    fn encoder_version(&self) -> u32 {
        0
    }

    async fn send(
        &self,
        _wire: WireRequest,
        _cancel: CancellationToken,
    ) -> super::Result<BoxStream<'static, super::Result<ModelDelta>>> {
        let text = self.reply.clone().unwrap_or_else(|| "ok".to_owned());
        Ok(Box::pin(futures::stream::iter(vec![
            Ok(ModelDelta::Text(TextDelta::new(text))),
            Ok(ModelDelta::Finish {
                finish_reason: FinishReason::new(FinishReason::STOP),
                usage: Usage::default(),
            }),
        ])))
    }
}

/// Two endpoints, each with its own answerer.
#[derive(Debug)]
struct TwoModels {
    alpha: Arc<Answers>,
    beta: Arc<Answers>,
}

impl super::Providers for TwoModels {
    fn resolve(
        &self,
        spec: &str,
    ) -> super::Result<(
        Arc<dyn Provider>,
        super::ModelChoice,
        super::ReasoningProfile,
    )> {
        let (provider, model) = spec
            .split_once('/')
            .expect("a test names a model as provider/model");
        let serving: Arc<Answers> = match provider {
            "alpha" => self.alpha.clone(),
            "beta" => self.beta.clone(),
            other => {
                return Err(servo_agent_plugin_sdk::Error::Invalid(format!(
                    "no endpoint named `{other}`"
                )));
            }
        };
        Ok((
            serving,
            super::ModelChoice {
                provider: provider.to_owned(),
                model: model.to_owned(),
                api: "chat_completions".to_owned(),
            },
            crate::config::ReasoningProfile::default(),
        ))
    }

    fn redaction_values(&self, spec: &str) -> Vec<String> {
        if spec.starts_with("beta/") {
            vec!["provider-secret".to_owned()]
        } else {
            Vec::new()
        }
    }
}

/// The switch is not only recorded: the next turn is encoded and sent by the
/// endpoint that was switched to, and it is shown the transcript the other one
/// built.
#[tokio::test]
async fn the_next_turn_asks_the_model_the_session_switched_to() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let alpha = Arc::new(Answers::default());
    let beta = Arc::new(Answers::default());
    let mut set = settings(&cwd);
    set.provider = "alpha".to_owned();
    set.model = "one".to_owned();
    set.providers = Some(Arc::new(TwoModels {
        alpha: alpha.clone(),
        beta: beta.clone(),
    }));
    let mut session = Session::start(
        set,
        crate::prompt::render(
            &PromptEnv::new("linux", "x86_64", "."),
            &servo_agent_plugin_sdk::Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        )
        .await,
        Arc::clone(&alpha) as Arc<dyn Provider>,
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
        Emitter::new(Arc::new(keeps.clone())),
    );

    session
        .send("first", &CancellationToken::new())
        .await
        .expect("the first turn runs");
    session
        .set_model("beta/two")
        .await
        .expect("the switch resolves");
    session
        .send("second", &CancellationToken::new())
        .await
        .expect("the second turn runs");

    assert_eq!(alpha.asked().len(), 1, "the old model was asked again");
    let asked = beta.asked();
    assert_eq!(asked.len(), 1, "the new model was not asked exactly once");
    let said: Vec<String> = asked[0]
        .messages
        .iter()
        .map(|message| message.text().to_owned())
        .collect();
    for expected in ["first", "ok", "second"] {
        assert!(
            said.iter().any(|text| text == expected),
            "{expected} is missing: {said:?}"
        );
    }

    let asked_by: Vec<(String, String)> = keeps
        .events()
        .into_iter()
        .filter_map(|event| match event.payload {
            servo_agent_plugin_sdk::EventPayload::ModelRequest {
                provider, model, ..
            } => Some((provider, model)),
            _ => None,
        })
        .collect();
    assert_eq!(
        asked_by,
        vec![
            ("alpha".to_owned(), "one".to_owned()),
            ("beta".to_owned(), "two".to_owned())
        ],
        "the log does not say which model was asked for which turn"
    );
}

/// A switch resolves the new provider's credentials from the host and seeds
/// them into the session's redaction boundary, so a reply containing one is
/// scrubbed even though startup never saw it.
#[tokio::test]
async fn a_model_switch_seeds_redaction_with_the_new_providers_credentials() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let alpha = Arc::new(Answers::default());
    let beta = Arc::new(Answers::replying("key is provider-secret"));
    let mut set = settings(&cwd);
    set.provider = "alpha".to_owned();
    set.model = "one".to_owned();
    set.providers = Some(Arc::new(TwoModels {
        alpha: alpha.clone(),
        beta: beta.clone(),
    }));
    let mut session = Session::start(
        set,
        crate::prompt::render(
            &PromptEnv::new("linux", "x86_64", "."),
            &servo_agent_plugin_sdk::Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        )
        .await,
        Arc::clone(&alpha) as Arc<dyn Provider>,
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
        Emitter::new(Arc::new(keeps.clone())),
    );
    session.set_redaction(test_redaction());
    session
        .set_model("beta/two")
        .await
        .expect("the switch resolves");
    session
        .send("ask", &CancellationToken::new())
        .await
        .expect("the switched turn runs");

    let events = serde_json::to_string(&keeps.events()).expect("the events serialize");
    assert!(events.contains("[redacted]"), "{events}");
    assert!(!events.contains("provider-secret"), "{events}");
    let transcript = serde_json::to_string(
        &session
            .transcript
            .entries()
            .iter()
            .map(|entry| entry.message.clone())
            .collect::<Vec<_>>(),
    )
    .expect("the transcript serializes");
    assert!(!transcript.contains("provider-secret"), "{transcript}");
}

#[tokio::test]
async fn a_provider_prepare_failure_is_redacted_before_the_first_round() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::failing_to_prepare([], "provider-secret was refused");
    let mut session = session_with(&cwd, &keeps, provider.clone());
    session.set_redaction(test_redaction().with_seeds(["provider-secret"]));

    let error = session
        .send("hello", &CancellationToken::new())
        .await
        .expect_err("the provider could not prepare");

    assert!(error.to_string().contains("[redacted]"), "{error}");
    assert!(!error.to_string().contains("provider-secret"), "{error}");
    assert_eq!(
        provider.prepares(),
        1,
        "a failed preparation is not retried in the same turn"
    );
    assert!(
        provider.asked().is_empty(),
        "nothing is encoded before preparation succeeds"
    );
    let events = committed(&keeps);
    let users = events
        .iter()
        .filter(|event| {
            matches!(
                event.payload,
                servo_agent_plugin_sdk::EventPayload::UserMessage { .. }
            )
        })
        .count();
    assert_eq!(users, 1, "the input the person sent is kept: {events:?}");
    let errors = events
        .iter()
        .filter_map(|event| match &event.payload {
            servo_agent_plugin_sdk::EventPayload::ModelError { message, .. } => {
                Some(message.clone())
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(errors.len(), 1, "{events:?}");
    assert!(errors[0].contains("[redacted]"), "{errors:?}");
    assert!(!errors[0].contains("provider-secret"), "{errors:?}");
    assert!(
        matches!(
            events.last().map(|event| &event.payload),
            Some(servo_agent_plugin_sdk::EventPayload::TurnFinished {
                reason: servo_agent_plugin_sdk::TurnReason::Error,
                ..
            })
        ),
        "{events:?}"
    );
}

#[tokio::test]
async fn cancelling_while_the_provider_prepares_leaves_no_user_message() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::gated([vec![Ok(ModelDelta::Text(TextDelta::new("never sent")))]]);
    let mut session = session_with(&cwd, &keeps, provider.clone());
    let cancel = CancellationToken::new();
    let mut sending = Box::pin(session.send("hello", &cancel));

    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::select! {
            result = &mut sending => panic!("the turn finished during preparation: {result:?}"),
            () = async {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                cancel.cancel();
            } => {}
        }
        sending.await
    })
    .await
    .expect("cancellation unblocked the turn")
    .expect("a cancelled turn is still a completed turn");

    assert_eq!(provider.prepares(), 1);
    assert!(
        provider.asked().is_empty(),
        "nothing is encoded after cancellation"
    );
    let events = committed(&keeps);
    assert!(
        !events.iter().any(|event| matches!(
            event.payload,
            servo_agent_plugin_sdk::EventPayload::UserMessage { .. }
        )),
        "{events:?}"
    );
    assert!(
        matches!(
            events.last().map(|event| &event.payload),
            Some(servo_agent_plugin_sdk::EventPayload::TurnFinished {
                reason: servo_agent_plugin_sdk::TurnReason::Interrupted,
                ..
            })
        ),
        "{events:?}"
    );
}

/// Whoever changes the files from outside is let finish before the model is asked, and a
/// person who does not want to wait can interrupt.
#[tokio::test]
async fn a_turn_waits_while_its_files_are_changed_from_outside() {
    let temp = tempfile::tempdir().expect("temp");
    let answer = || saying("done", FinishReason::STOP);
    let provider = Plays::new([answer(), answer()]);
    let mut session = session_with(temp.path(), &Keeps::default(), provider.clone());
    session.settings.session_dir = Some(temp.path().to_path_buf());
    let take = || crate::store::TurnLock::take(temp.path()).expect("a lock");
    let waits = std::time::Duration::from_millis(200);

    let held = take().expect("no turn runs");
    let cancel = CancellationToken::new();
    {
        let mut sending = Box::pin(session.send("hello", &cancel));
        let early = tokio::time::timeout(waits, &mut sending).await;
        assert!(early.is_err(), "the turn did not wait");
        assert!(provider.asked().is_empty());
        cancel.cancel();
        let turn = sending.await.expect("interrupted");
        assert_eq!(turn.reason, servo_agent_plugin_sdk::TurnReason::Interrupted);
    }

    let cancel = CancellationToken::new();
    let mut sending = Box::pin(session.send("again", &cancel));
    let early = tokio::time::timeout(waits, &mut sending).await;
    assert!(early.is_err(), "the turn did not wait");
    drop(held);
    let turn = sending.await.expect("a turn");
    assert_eq!(turn.reason, servo_agent_plugin_sdk::TurnReason::Completed);
    assert!(take().is_some(), "it is free once the turn is over");
}

/// A side question runs in the folder of the session it is about, beside its turn.
#[tokio::test]
async fn turns_of_one_folder_do_not_wait_for_each_other() {
    use crate::store::TurnLock;
    let temp = tempfile::tempdir().expect("temp");
    let first = TurnLock::wait(temp.path()).await.expect("a share");
    let second = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        TurnLock::wait(temp.path()),
    )
    .await
    .expect("no wait")
    .expect("a share");

    drop(first);
    assert!(TurnLock::take(temp.path()).expect("a lock").is_none());
    drop(second);
    assert!(TurnLock::take(temp.path()).expect("a lock").is_some());
}

/// Asking for the model already in use is not a change, so it costs no event
/// and no new provider.
#[tokio::test]
async fn switching_to_the_model_in_use_commits_nothing() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let mut set = settings(&cwd);
    set.providers = Some(Arc::new(AnyModel {
        refuse: "nobody/none",
    }));
    let mut session = Session::start(
        set,
        crate::prompt::render(
            &PromptEnv::new("linux", "x86_64", "."),
            &servo_agent_plugin_sdk::Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        )
        .await,
        Arc::new(UnusedProvider),
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
        Emitter::new(Arc::new(keeps.clone())),
    );
    let before = keeps.events().len();

    session
        .set_model("test/test")
        .await
        .expect("the model is the one in use");

    assert_eq!(keeps.events().len(), before);
}

/// A pre-switch hook vetoes the switch before anything changes, and the
/// post-switch hook never sees a switch that did not happen.
#[tokio::test]
async fn pre_model_switch_hook_blocks_before_commit_and_skips_post() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let keeps = Keeps::default();
    let post_fired = Arc::new(Mutex::new(false));
    let seen_post = Arc::clone(&post_fired);
    let mut set = settings(cwd.path());
    set.providers = Some(Arc::new(AnyModel {
        refuse: "nobody/none",
    }));
    set.reasoning_effort = Some("high".parse().expect("a level"));
    set.hooks = vec![
        handled(
            "gate",
            servo_agent_plugin_sdk::HookPoint::PreModelSwitch,
            |_: &servo_agent_plugin_sdk::HookPayload| servo_agent_plugin_sdk::HookOutcome::Block {
                reason: "beta is not available".to_owned(),
            },
        ),
        handled(
            "observer",
            servo_agent_plugin_sdk::HookPoint::PostModelSwitch,
            move |_: &servo_agent_plugin_sdk::HookPayload| {
                *seen_post.lock().unwrap() = true;
                servo_agent_plugin_sdk::HookOutcome::Continue
            },
        ),
    ];
    let mut session = session_with_settings(cwd.path(), &keeps, set, Arc::new(UnusedProvider));
    session.ensure_created();

    let error = session
        .set_model("beta/other")
        .await
        .expect_err("the gate refuses the switch");

    assert!(
        error.to_string().contains("beta is not available"),
        "{error}"
    );
    assert_eq!(session.model_selector(), "test/test");
    assert_eq!(
        session.settings.reasoning_effort,
        Some("high".parse().expect("a level"))
    );
    assert!(!*post_fired.lock().unwrap());
    let events = serde_json::to_string(&keeps.events()).expect("the events serialize");
    assert!(!events.contains("model.changed"), "{events}");
}

/// The switch hooks see the old and new models, whether reasoning moved, and
/// `post_model_switch` runs only after the switch is committed.
#[tokio::test]
async fn model_switch_hooks_see_the_switch_and_post_runs_after_commit() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let keeps = Keeps::default();
    let seen: Arc<
        Mutex<
            Vec<(
                servo_agent_plugin_sdk::HookPoint,
                servo_agent_plugin_sdk::HookPayload,
                usize,
            )>,
        >,
    > = Arc::new(Mutex::new(Vec::new()));
    let record = |point: servo_agent_plugin_sdk::HookPoint,
                  seen: Arc<
        Mutex<
            Vec<(
                servo_agent_plugin_sdk::HookPoint,
                servo_agent_plugin_sdk::HookPayload,
                usize,
            )>,
        >,
    >,
                  keeps: Keeps| {
        move |payload: &servo_agent_plugin_sdk::HookPayload| {
            let committed = keeps
                .events()
                .iter()
                .filter(|event| {
                    matches!(
                        event.payload,
                        servo_agent_plugin_sdk::EventPayload::ModelChanged { .. }
                    )
                })
                .count();
            seen.lock()
                .unwrap()
                .push((point, payload.clone(), committed));
            servo_agent_plugin_sdk::HookOutcome::Continue
        }
    };
    let mut set = settings(cwd.path());
    set.providers = Some(Arc::new(AnyModel {
        refuse: "nobody/none",
    }));
    set.reasoning_effort = Some("high".parse().expect("a level"));
    set.hooks = vec![
        handled(
            "pre",
            servo_agent_plugin_sdk::HookPoint::PreModelSwitch,
            record(
                servo_agent_plugin_sdk::HookPoint::PreModelSwitch,
                Arc::clone(&seen),
                keeps.clone(),
            ),
        ),
        handled(
            "post",
            servo_agent_plugin_sdk::HookPoint::PostModelSwitch,
            record(
                servo_agent_plugin_sdk::HookPoint::PostModelSwitch,
                Arc::clone(&seen),
                keeps.clone(),
            ),
        ),
    ];
    let mut session = session_with_settings(cwd.path(), &keeps, set, Arc::new(UnusedProvider));
    let cancel = CancellationToken::new();
    let _ = session.send("hello", &cancel).await;

    session
        .set_model("beta/other")
        .await
        .expect("the switch resolves");

    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 2, "the pre and post hooks both ran");
    let (pre_point, pre, committed_before) = &seen[0];
    assert_eq!(
        *pre_point,
        servo_agent_plugin_sdk::HookPoint::PreModelSwitch
    );
    assert_eq!(*committed_before, 0, "pre runs before the commit");
    assert_eq!(
        pre.from
            .as_ref()
            .and_then(|value| value["provider"].as_str()),
        Some("test")
    );
    assert_eq!(
        pre.from.as_ref().and_then(|value| value["model"].as_str()),
        Some("test")
    );
    assert_eq!(
        pre.to.as_ref().and_then(|value| value["provider"].as_str()),
        Some("beta")
    );
    assert_eq!(
        pre.to.as_ref().and_then(|value| value["model"].as_str()),
        Some("other")
    );
    assert_eq!(pre.reasoning_changed, Some(true));
    let (post_point, post, committed_after) = &seen[1];
    assert_eq!(
        *post_point,
        servo_agent_plugin_sdk::HookPoint::PostModelSwitch
    );
    assert_eq!(*committed_after, 1, "post runs after the commit");
    assert_eq!(post.from, pre.from);
    assert_eq!(post.to, pre.to);
    assert_eq!(post.reasoning_changed, Some(true));
}

/// Switching to the model already in use is not a switch, so neither hook
/// runs.
#[tokio::test]
async fn a_no_op_model_switch_fires_no_model_switch_hooks() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let keeps = Keeps::default();
    let fired = Arc::new(Mutex::new(Vec::new()));
    let record = |point: servo_agent_plugin_sdk::HookPoint,
                  fired: Arc<Mutex<Vec<servo_agent_plugin_sdk::HookPoint>>>| {
        move |_: &servo_agent_plugin_sdk::HookPayload| {
            fired.lock().unwrap().push(point);
            servo_agent_plugin_sdk::HookOutcome::Continue
        }
    };
    let mut set = settings(cwd.path());
    set.providers = Some(Arc::new(AnyModel {
        refuse: "nobody/none",
    }));
    set.hooks = vec![
        handled(
            "pre",
            servo_agent_plugin_sdk::HookPoint::PreModelSwitch,
            record(
                servo_agent_plugin_sdk::HookPoint::PreModelSwitch,
                Arc::clone(&fired),
            ),
        ),
        handled(
            "post",
            servo_agent_plugin_sdk::HookPoint::PostModelSwitch,
            record(
                servo_agent_plugin_sdk::HookPoint::PostModelSwitch,
                Arc::clone(&fired),
            ),
        ),
    ];
    let mut session = session_with_settings(cwd.path(), &keeps, set, Arc::new(UnusedProvider));

    session
        .set_model("test/test")
        .await
        .expect("the model is already in use");

    assert!(fired.lock().unwrap().is_empty());
}

/// A model chosen before the first message is part of `session.created`, so
/// it is not a switch and its hooks do not run or record anything.
#[tokio::test]
async fn a_model_switch_before_the_first_message_fires_no_hooks() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let keeps = Keeps::default();
    let fired = Arc::new(Mutex::new(Vec::new()));
    let record = |point: servo_agent_plugin_sdk::HookPoint,
                  fired: Arc<Mutex<Vec<servo_agent_plugin_sdk::HookPoint>>>| {
        move |_: &servo_agent_plugin_sdk::HookPayload| {
            fired.lock().unwrap().push(point);
            servo_agent_plugin_sdk::HookOutcome::Continue
        }
    };
    let mut set = settings(cwd.path());
    set.providers = Some(Arc::new(AnyModel {
        refuse: "nobody/none",
    }));
    set.hooks = vec![
        handled(
            "pre",
            servo_agent_plugin_sdk::HookPoint::PreModelSwitch,
            record(
                servo_agent_plugin_sdk::HookPoint::PreModelSwitch,
                Arc::clone(&fired),
            ),
        ),
        handled(
            "post",
            servo_agent_plugin_sdk::HookPoint::PostModelSwitch,
            record(
                servo_agent_plugin_sdk::HookPoint::PostModelSwitch,
                Arc::clone(&fired),
            ),
        ),
    ];
    let mut session = session_with_settings(cwd.path(), &keeps, set, Arc::new(UnusedProvider));

    session
        .set_model("beta/other")
        .await
        .expect("the switch resolves");

    assert!(fired.lock().unwrap().is_empty());
    assert!(
        keeps.events().is_empty(),
        "nothing is recorded before session.created"
    );
    assert_eq!(session.model_selector(), "beta/other");
}

/// A name that does not resolve leaves the session where it was: the switch
/// fails, and the next turn still asks the model that answered the last one.
#[tokio::test]
async fn a_model_that_does_not_resolve_leaves_the_session_alone() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let mut set = settings(&cwd);
    set.providers = Some(Arc::new(AnyModel {
        refuse: "nobody/none",
    }));
    let mut session = Session::start(
        set,
        crate::prompt::render(
            &PromptEnv::new("linux", "x86_64", "."),
            &servo_agent_plugin_sdk::Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        )
        .await,
        Arc::new(UnusedProvider),
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
        Emitter::new(Arc::new(keeps.clone())),
    );
    let before = keeps.events().len();

    let error = session
        .set_model("nobody/none")
        .await
        .expect_err("the name does not resolve");

    assert!(error.to_string().contains("no model named"), "{error}");
    assert_eq!(session.model_selector(), "test/test");
    assert_eq!(keeps.events().len(), before);
}

/// A session assembled without a model table cannot switch, and says so
/// rather than pretending it did.
#[tokio::test]
async fn a_session_with_no_model_table_cannot_switch() {
    let cwd = std::env::temp_dir();
    let mut session = session(&cwd);

    let error = session
        .set_model("beta/other")
        .await
        .expect_err("there is nothing to resolve against");

    assert!(error.to_string().contains("cannot change model"), "{error}");
    assert_eq!(session.model_selector(), "test/test");
}

/// A switch the log could not record is not a switch: a resume would come
/// back on the old model and say nothing about the one that was asked for.
#[tokio::test]
async fn a_switch_the_log_could_not_record_leaves_the_model_alone() {
    let cwd = std::env::temp_dir();
    let mut set = settings(&cwd);
    set.providers = Some(Arc::new(AnyModel {
        refuse: "nobody/none",
    }));
    let mut session = Session::start(
        set,
        crate::prompt::render(
            &PromptEnv::new("linux", "x86_64", "."),
            &servo_agent_plugin_sdk::Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        )
        .await,
        Arc::new(UnusedProvider),
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
        Emitter::new(Arc::new(FailingSink)),
    );
    let cancel = CancellationToken::new();
    let _ = session.send("hello", &cancel).await;

    let error = session
        .set_model("beta/other")
        .await
        .expect_err("the switch cannot be recorded");

    assert!(
        error
            .to_string()
            .contains("the session log could not be written"),
        "{error}"
    );
    assert_eq!(session.model_selector(), "test/test");
}

/// A child is named from the handle a plugin holds, and the handle cannot read
/// the session: the selector is what makes a switch reach the children started
/// after it.
#[tokio::test]
async fn a_switch_reaches_the_selector_a_child_inherits() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let mut set = settings(&cwd);
    set.providers = Some(Arc::new(AnyModel {
        refuse: "nobody/none",
    }));
    let mut session = Session::start(
        set,
        crate::prompt::render(
            &PromptEnv::new("linux", "x86_64", "."),
            &servo_agent_plugin_sdk::Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        )
        .await,
        Arc::new(UnusedProvider),
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
        Emitter::new(Arc::new(keeps.clone())),
    );
    let selector = super::ModelSelector::new("stale/one");
    session.share_model(&selector);

    // Installing it writes what the session asks, so a switch made before it
    // was installed is not what the child inherits.
    assert_eq!(selector.get(), "test/test");

    session
        .set_model("beta/other")
        .await
        .expect("the switch resolves");

    assert_eq!(selector.get(), "beta/other");
    assert_eq!(session.shared_model().get(), "beta/other");
}

/// A sink that keeps everything it is handed, so a test can tell what the log
/// holds from what a frontend was shown.
#[derive(Default, Clone)]
struct Keeps(Arc<std::sync::Mutex<Vec<servo_agent_plugin_sdk::Event>>>);

impl Keeps {
    fn events(&self) -> Vec<servo_agent_plugin_sdk::Event> {
        self.0.lock().expect("no test poisons the lock").clone()
    }
}

impl crate::EventSink for Keeps {
    fn write(&self, event: servo_agent_plugin_sdk::Event) -> std::io::Result<()> {
        self.0.lock().expect("no test poisons the lock").push(event);
        Ok(())
    }
}

/// A command's output reaches a frontend as it arrives and never reaches the
/// log: the whole output is already in the call's `tool.finished`.
#[tokio::test]
async fn a_command_hands_its_output_to_a_frontend_without_recording_it() {
    let keeps = Keeps::default();
    let emitter = Emitter::new(Arc::new(keeps.clone()));
    let tap = super::RedactingTap::tool(&emitter, CallId::from("call_live"), None);

    let cwd = std::env::temp_dir();
    Shell::with_env(
        Arc::new(LocalExecutor::new()),
        ShellSettings::new(&cwd),
        Vec::new(),
    )
    .run_with(
        super::ShellCall {
            timeout_s: Some(30),
            ..super::ShellCall::new("call_live", "printf 'a\\nb\\n'")
        },
        &CancellationToken::new(),
        Some(&tap),
    )
    .await
    .expect("the command runs");

    let events = keeps.events();
    let shown: String = events
        .iter()
        .filter_map(|event| match &event.payload {
            servo_agent_plugin_sdk::EventPayload::Transient(
                servo_agent_plugin_sdk::TransientPayload::ToolOutput { call_id, data },
            ) if call_id.as_str() == "call_live" => Some(data.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(shown, "a\nb\n", "the output was handed over");
    assert!(
        events.iter().all(|event| !event.is_committed()),
        "nothing about a live piece is recorded"
    );
}

/// A tool output stream holds back a tail that may still become a secret,
/// and emits the redacted text once it resolves.
#[tokio::test]
async fn a_tool_output_stream_redacts_a_secret_split_across_pieces() {
    let keeps = Keeps::default();
    let emitter = Emitter::new(Arc::new(keeps.clone()));
    let redaction = streaming_test_redaction();
    let tap = super::RedactingTap::tool(&emitter, CallId::from("call_live"), redaction.pass());

    crate::shell::OutputTap::output(&tap, "session-");
    assert!(
        keeps.events().is_empty(),
        "a held partial secret is not shown"
    );
    crate::shell::OutputTap::output(&tap, "secret done\n");
    tap.finish();

    let shown: String = keeps
        .events()
        .into_iter()
        .filter_map(|event| match event.payload {
            servo_agent_plugin_sdk::EventPayload::Transient(
                servo_agent_plugin_sdk::TransientPayload::ToolOutput { call_id, data },
            ) if call_id.as_str() == "call_live" => Some(data),
            _ => None,
        })
        .collect();
    assert_eq!(shown, "[redacted] done\n");
    let all = serde_json::to_string(&keeps.events()).expect("events serialize");
    assert!(!all.contains("session-secret"), "{all}");
}

/// The full output saved when the inline view is shortened is redacted
/// before it is written, just as the inline view is.
#[tokio::test]
async fn a_tool_output_spill_file_is_redacted() {
    let dir = tempfile::tempdir().expect("temp dir");
    let cwd = dir.path();
    let outputs = cwd.join("outputs");
    let mut shell_settings = ShellSettings::new(cwd);
    shell_settings.outputs_dir = Some(outputs.clone());
    shell_settings.inline_output_lines = 2;
    let shell = Shell::new(Arc::new(LocalExecutor::new()), shell_settings);

    let keeps = Keeps::default();
    let provider = Plays::new([
        running("for i in $(seq 1 10); do echo session-secret $i; done"),
        saying("done", FinishReason::STOP),
    ]);
    let mut session = Session::start(
        settings(cwd),
        crate::prompt::render(
            &PromptEnv::new("linux", "x86_64", "."),
            &servo_agent_plugin_sdk::Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        )
        .await,
        provider,
        shell,
        Emitter::new(Arc::new(keeps.clone())),
    );
    session.set_redaction(streaming_test_redaction());
    session
        .send("run", &CancellationToken::new())
        .await
        .expect("the turn runs");

    let saved = std::fs::read_to_string(outputs.join("bash-1.txt"))
        .expect("the spilled output was written");
    assert!(!saved.contains("session-secret"), "{saved}");
    assert!(saved.contains("[redacted]"), "{saved}");
    let all = serde_json::to_string(&keeps.events()).expect("events serialize");
    assert!(!all.contains("session-secret"), "{all}");
}

#[tokio::test]
async fn endpoint_secrets_are_redacted_from_session_output_spill_transcript_and_log() {
    let dir = tempfile::tempdir().expect("temp dir");
    let cwd = dir.path().join("project");
    let home = dir.path().join("home");
    std::fs::create_dir_all(&cwd).expect("project");
    let outputs = cwd.join("outputs");
    let mut shell_settings = ShellSettings::new(&cwd);
    shell_settings.outputs_dir = Some(outputs.clone());
    shell_settings.inline_output_lines = 2;
    let shell = Shell::new(Arc::new(LocalExecutor::new()), shell_settings);

    let endpoint_url = "https://alice:endpoint-url-password@gateway.test/v1?api-key=endpoint-query-secret#endpoint-fragment-secret";
    let endpoint = servo_agent_plugin_sdk::ProviderEndpoint::new("chat_completions")
        .with_base_url(Some(endpoint_url.to_owned()))
        .with_api_key(Some("sk-endpoint-api-key".to_owned()))
        .with_extra_body(
            serde_json::json!({
                "wrapper": {"auth": {"token": "endpoint-body-secret"}}
            })
            .as_object()
            .expect("object")
            .clone(),
        )
        .with_headers(
            [("x-auth".to_owned(), "endpoint-header-secret".to_owned())]
                .into_iter()
                .collect(),
        );
    let secrets = servo_agent_plugin_sdk::EndpointSecrets::from_endpoint(&endpoint);
    let command = format!(
        "for i in $(seq 1 10); do echo '{endpoint_url} sk-endpoint-api-key endpoint-header-secret endpoint-body-secret ' \"$i\"; done"
    );
    let keeps = Keeps::default();
    let provider = Plays::new([running(&command), saying("done", FinishReason::STOP)]);
    let mut session = Session::start(
        settings(&cwd),
        crate::prompt::render(
            &PromptEnv::new("linux", "x86_64", "."),
            &servo_agent_plugin_sdk::Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        )
        .await,
        provider,
        shell,
        Emitter::new(Arc::new(keeps.clone())),
    );
    session.set_redaction(
        crate::plugins::RedactionBoundary::new(
            Some(Arc::new(
                servo_agent_plugin_sdk::redaction::PatternRedactor::new(),
            )),
            None,
        )
        .with_seeds(secrets.values().iter().cloned()),
    );
    let log = crate::logging::LocalLog::at(&home);
    assert!(log.initialize());
    let log_handle = log.session(
        crate::config::LogLevel::Debug,
        true,
        secrets.values().to_vec(),
    );
    session.emitter().attach_logging(
        &log_handle,
        &servo_agent_plugin_sdk::SessionId::from("sess_1"),
    );

    session
        .send("run", &CancellationToken::new())
        .await
        .expect("the turn runs");

    let saved = std::fs::read_to_string(outputs.join("bash-1.txt"))
        .expect("the spilled output was written");
    let events = serde_json::to_string(&keeps.events()).expect("events serialize");
    let transcript =
        serde_json::to_string(&session.transcript.snapshot()).expect("transcript serialize");
    log.flush();
    let logged =
        std::fs::read_to_string(home.join("logs").join("servo.log")).expect("the log was written");
    let shown_tool_output: String = keeps
        .events()
        .into_iter()
        .filter_map(|event| match event.payload {
            servo_agent_plugin_sdk::EventPayload::Transient(
                servo_agent_plugin_sdk::TransientPayload::ToolOutput { data, .. },
            ) => Some(data),
            _ => None,
        })
        .collect();
    for (surface, text) in [
        ("spill", saved.as_str()),
        ("events", events.as_str()),
        ("transcript", transcript.as_str()),
        ("log", logged.as_str()),
    ] {
        assert!(
            text.contains("[redacted]"),
            "{surface} has no marker: {text}"
        );
        for secret in secrets.values() {
            assert!(!text.contains(secret), "{surface} leaked {secret}: {text}");
        }
    }
    assert!(
        shown_tool_output.contains("[redacted]"),
        "{shown_tool_output}"
    );
    for secret in secrets.values() {
        assert!(
            !shown_tool_output.contains(secret),
            "live output leaked {secret}: {shown_tool_output}"
        );
    }
}

/// A blob store that refuses every write, so the turn has a failure to report.
#[derive(Debug)]
struct FailingBlobs;

impl super::BlobStore for FailingBlobs {
    fn write(&self, _bytes: &[u8]) -> super::Result<servo_agent_plugin_sdk::BlobRef> {
        Err(super::Error::Other("the disk is full".to_owned()))
    }

    fn read(&self, _blob: &servo_agent_plugin_sdk::BlobRef) -> super::Result<Vec<u8>> {
        Err(super::Error::Other("the disk is full".to_owned()))
    }
}

/// A `model.request` hook may replace the prompt, and the record then names the
/// hash of the text that was sent. Only that text can answer for the hash, so a
/// store that cannot take it fails the round rather than cite bytes nothing
/// wrote.
#[tokio::test]
async fn a_prompt_a_hook_rewrote_that_cannot_be_stored_is_an_error() {
    struct RewritesPrompt;

    #[async_trait]
    impl servo_agent_plugin_sdk::ModelRequestHook for RewritesPrompt {
        async fn call(
            &self,
            input: servo_agent_plugin_sdk::ModelRequestInput,
            _ctx: &servo_agent_plugin_sdk::SessionCtx,
        ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::ModelRequestAnswer> {
            let mut request = input.request;
            request.system_prompt = "a prompt a hook wrote".to_owned();
            Ok(servo_agent_plugin_sdk::ModelRequestAnswer::changed(request))
        }
    }

    let cwd = std::env::temp_dir();
    // The chain is built when the session starts, so the hook has to be in the
    // settings it starts with.
    let mut session = Session::start(
        SessionSettings {
            blobs: Some(Arc::new(FailingBlobs)),
            hooks: vec![servo_agent_plugin_sdk::RegisteredHook::model_request(
                "guard",
                Arc::new(RewritesPrompt),
            )],
            ..settings(&cwd)
        },
        crate::prompt::render(
            &PromptEnv::new("linux", "x86_64", "."),
            &servo_agent_plugin_sdk::Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        )
        .await,
        Arc::new(UnusedProvider),
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
        Emitter::new(Arc::new(DiscardEvents)),
    );

    let error = session
        .send("say hi", &CancellationToken::new())
        .await
        .expect_err("the store failed");
    assert!(
        error
            .to_string()
            .contains("the system prompt a hook wrote could not be stored"),
        "{error}"
    );
}

fn call() -> ToolCall {
    ToolCall::new(CallId::from("call_1"), "bash".to_owned(), "{}".to_owned())
}

/// A provider may repeat a call id within one turn, so a stored result answers
/// one occurrence. The second occurrence still needs its own result, or the
/// next request is a conversation the provider rejects.
#[test]
fn a_repeated_call_id_still_gets_one_result_per_occurrence() {
    let cwd = std::env::temp_dir();
    let mut session = session(&cwd);
    session.transcript.push((
        MsgId::from("msg_0"),
        Message::Tool {
            tool_call_id: CallId::from("call_1"),
            content: vec![ContentPart::Text {
                text: "ran".to_owned(),
            }],
            is_error: false,
            annotations: Vec::new(),
        },
    ));

    session.answer_unrun_calls(&[call(), call()], false);

    let results: Vec<_> = session
        .transcript
        .entries()
        .iter()
        .filter_map(|entry| match &entry.message {
            Message::Tool { .. } => Some(entry.message.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(results.len(), 2, "one result per occurrence: {results:?}");
    assert_eq!(
        results[0],
        Message::Tool {
            tool_call_id: CallId::from("call_1"),
            content: vec![ContentPart::Text {
                text: "ran".to_owned()
            }],
            is_error: false,
            annotations: Vec::new(),
        }
    );
    assert_eq!(results[1].text(), "interrupted by user", "{:?}", results[1]);
}

/// A turn can hold two replies, and the second may reuse the first's call id.
/// The first reply's result answers the first call only: the second call was
/// cancelled before it ran, so it needs its own interrupted result, or a
/// finished turn keeps a call with no answer that recovery never fills.
#[test]
fn an_earlier_replys_result_does_not_answer_the_current_replys_call() {
    let cwd = std::env::temp_dir();
    let mut session = session(&cwd);
    session.transcript.push((
        MsgId::from("msg_0"),
        Message::Assistant {
            blocks: {
                let mut blocks: Vec<servo_agent_plugin_sdk::AssistantBlock> = Vec::new();
                if let Some(reasoning) = None::<String>
                    && !reasoning.is_empty()
                {
                    blocks.push(servo_agent_plugin_sdk::AssistantBlock::reasoning(
                        reasoning, None,
                    ));
                }
                let text = String::new();
                if !text.is_empty() {
                    blocks.push(servo_agent_plugin_sdk::AssistantBlock::text(text));
                }
                blocks.extend(
                    (vec![call()])
                        .into_iter()
                        .map(servo_agent_plugin_sdk::AssistantBlock::ToolCall),
                );
                blocks
            },
            reasoning_details: None,
            reasoning_field: None,
            name: None,
        },
    ));
    session.transcript.push((
        MsgId::from("msg_1"),
        Message::Tool {
            tool_call_id: CallId::from("call_1"),
            content: vec![ContentPart::Text {
                text: "ran".to_owned(),
            }],
            is_error: false,
            annotations: Vec::new(),
        },
    ));
    session.transcript.push((
        MsgId::from("msg_2"),
        Message::Assistant {
            blocks: {
                let mut blocks: Vec<servo_agent_plugin_sdk::AssistantBlock> = Vec::new();
                if let Some(reasoning) = None::<String>
                    && !reasoning.is_empty()
                {
                    blocks.push(servo_agent_plugin_sdk::AssistantBlock::reasoning(
                        reasoning, None,
                    ));
                }
                let text = String::new();
                if !text.is_empty() {
                    blocks.push(servo_agent_plugin_sdk::AssistantBlock::text(text));
                }
                blocks.extend(
                    (vec![call()])
                        .into_iter()
                        .map(servo_agent_plugin_sdk::AssistantBlock::ToolCall),
                );
                blocks
            },
            reasoning_details: None,
            reasoning_field: None,
            name: None,
        },
    ));

    session.answer_unrun_calls(&[call()], false);

    let results: Vec<_> = session
        .transcript
        .entries()
        .iter()
        .filter_map(|entry| match &entry.message {
            Message::Tool { .. } => Some(entry.message.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(results.len(), 2, "one result per occurrence: {results:?}");
    assert_eq!(
        results[0],
        Message::Tool {
            tool_call_id: CallId::from("call_1"),
            content: vec![ContentPart::Text {
                text: "ran".to_owned()
            }],
            is_error: false,
            annotations: Vec::new(),
        }
    );
    assert_eq!(results[1].text(), "interrupted by user", "{:?}", results[1]);
}

#[test]
fn a_record_the_executor_could_not_verify_still_says_something() {
    let reaped = [Reaped::Unverified {
        pid: 10,
        reason: "the group started 3600s away from the record".to_owned(),
    }];
    assert_eq!(leftover_of(&reaped, false), Some(Leftover::LeftAlone));
}

/// Two records can survive at once, and neither says which turn it came from.
/// Naming a single verdict would attribute another turn's record to this one,
/// so the weakest one is read: an unverified record still leaves open that its
/// process is running, and that outranks both a gone record and a stopped one.
#[test]
fn an_ambiguous_set_reads_as_its_weakest_verdict() {
    let unverified = |pid| Reaped::Unverified {
        pid,
        reason: "the group started 3600s away from the record".to_owned(),
    };
    assert_eq!(
        leftover_of(&[unverified(10), Reaped::Stopped { pid: 11 }], false),
        Some(Leftover::LeftAlone)
    );
    assert_eq!(
        leftover_of(&[Reaped::Gone, unverified(12)], false),
        Some(Leftover::LeftAlone),
        "a gone record beside an unverified one does not establish that anything ended"
    );
    assert_eq!(
        leftover_of(
            &[unverified(13), Reaped::Gone, Reaped::Stopped { pid: 14 }],
            false,
        ),
        Some(Leftover::LeftAlone)
    );
}

/// A record the executor could not settle at all produces no verdict, so a
/// `Stopped` reached for a different record would otherwise claim the turn's
/// command was stopped while the unsettled group may still be running.
#[test]
fn an_unsettled_record_leaves_the_outcome_open() {
    let reaped = [Reaped::Stopped { pid: 10 }];
    assert_eq!(
        leftover_of(&reaped, true),
        Some(Leftover::LeftAlone),
        "an unsettled record outranks a stop reached for another record"
    );
    assert_eq!(
        leftover_of(&reaped, false),
        Some(Leftover::Stopped),
        "the same verdict is a stop without an unsettled record beside it"
    );
}

#[test]
fn nothing_left_running_says_nothing_worth_saying() {
    assert_eq!(leftover_of(&[], false), None);
    assert_eq!(
        leftover_of(&[Reaped::Gone], false),
        Some(Leftover::Ended),
        "a lone gone record is a claim the command ended"
    );
    assert_eq!(
        leftover_of(&[Reaped::Gone, Reaped::Stopped { pid: 15 }], false),
        Some(Leftover::Ended),
        "a stop is never claimed when another record says the group was gone"
    );
}

/// A provider that falls over the way a plugin bug does: inside the turn it
/// is serving, after that turn is already in the log.
struct FallsOver;

#[async_trait]
impl Provider for FallsOver {
    fn id(&self) -> &str {
        "chat_completions"
    }

    fn encode(&self, _req: &ModelRequest) -> super::Result<WireRequest> {
        Ok(WireRequest::new(b"{}".to_vec()))
    }

    fn encoder_version(&self) -> u32 {
        0
    }

    async fn send(
        &self,
        _wire: WireRequest,
        _cancel: CancellationToken,
    ) -> super::Result<BoxStream<'static, super::Result<ModelDelta>>> {
        panic!("the provider fell over");
    }
}

fn session_with(cwd: &Path, keeps: &Keeps, provider: Arc<dyn Provider>) -> Session {
    Session::start(
        settings(cwd),
        futures::FutureExt::now_or_never(crate::prompt::render(
            &PromptEnv::new("linux", "x86_64", "."),
            &servo_agent_plugin_sdk::Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        ))
        .expect("a prompt with nothing to wait for renders at once"),
        provider,
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(cwd)),
        Emitter::new(Arc::new(keeps.clone())),
    )
}

fn committed(keeps: &Keeps) -> Vec<servo_agent_plugin_sdk::Event> {
    keeps
        .events()
        .into_iter()
        .filter(|event| event.seq().is_some())
        .collect()
}

/// An unwind is caught outside the turn, so the turn it was inside is closed
/// where the log can see it. Left open, the next resume reads it as a person
/// interrupting the session, which is not what a plugin panicking means.
#[tokio::test]
async fn a_panic_inside_a_turn_is_recorded_as_an_error_not_an_interruption() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let mut session = session_with(&cwd, &keeps, Arc::new(FallsOver));
    let cancel = CancellationToken::new();
    let unwound = {
        let sending = session.send("hello", &cancel);
        futures::pin_mut!(sending);
        futures::FutureExt::catch_unwind(std::panic::AssertUnwindSafe(sending)).await
    };
    assert!(unwound.is_err(), "the provider panicked");
    session.abandon_turn().await;

    let events = committed(&keeps);
    let last = events.last().expect("the turn is in the log");
    assert!(
        matches!(
            &last.payload,
            servo_agent_plugin_sdk::EventPayload::TurnFinished {
                reason: servo_agent_plugin_sdk::TurnReason::Error,
                stopped_by: None,
                ..
            }
        ),
        "{last:?}"
    );
    let repaired = crate::recover::recovery(&events);
    assert!(
        repaired.repair.is_empty(),
        "a turn that was finished needs no repair: {:?}",
        repaired.repair
    );
}

/// A provider that announces one call and stops: the reply a sink is handed
/// just before the transcript would hold it.
struct CallsOut;

#[async_trait]
impl Provider for CallsOut {
    fn id(&self) -> &str {
        "chat_completions"
    }

    fn encode(&self, _req: &ModelRequest) -> super::Result<WireRequest> {
        Ok(WireRequest::new(b"{}".to_vec()))
    }

    fn encoder_version(&self) -> u32 {
        0
    }

    async fn send(
        &self,
        _wire: WireRequest,
        _cancel: CancellationToken,
    ) -> super::Result<BoxStream<'static, super::Result<ModelDelta>>> {
        Ok(Box::pin(futures::stream::iter(vec![
            Ok(ModelDelta::ToolCall {
                index: 0,
                id: Some(CallId::from("call_a")),
                name: Some("bash".to_owned()),
                arguments: Some(r#"{"command":"true"}"#.to_owned()),
                opaque: None,
            }),
            Ok(ModelDelta::Finish {
                finish_reason: FinishReason::new(FinishReason::TOOL_CALLS),
                usage: Usage::default(),
            }),
        ])))
    }
}

/// A sink that records what it is handed and then falls over on the event
/// `dies_on` names: a plugin bug that lands after the log has the event and
/// before the caller does.
struct DiesOn {
    keeps: Keeps,
    dies_on: fn(&servo_agent_plugin_sdk::EventPayload) -> bool,
    /// How many events it falls over on after letting this many through, so a
    /// test can pick which of several it unwinds on.
    passes: std::sync::atomic::AtomicUsize,
}

impl crate::EventSink for DiesOn {
    fn write(&self, event: servo_agent_plugin_sdk::Event) -> std::io::Result<()> {
        let dies = (self.dies_on)(&event.payload)
            && self
                .passes
                .fetch_update(
                    std::sync::atomic::Ordering::SeqCst,
                    std::sync::atomic::Ordering::SeqCst,
                    |passes| passes.checked_sub(1),
                )
                .is_err();
        crate::EventSink::write(&self.keeps, event)?;
        assert!(!dies, "the sink fell over");
        Ok(())
    }
}

/// A sink that lets `passes` of the events `which` names through and then
/// falls over on the next one.
fn dying(
    keeps: &Keeps,
    which: fn(&servo_agent_plugin_sdk::EventPayload) -> bool,
    passes: usize,
) -> Arc<DiesOn> {
    Arc::new(DiesOn {
        keeps: keeps.clone(),
        dies_on: which,
        passes: std::sync::atomic::AtomicUsize::new(passes),
    })
}

fn on_reply(payload: &servo_agent_plugin_sdk::EventPayload) -> bool {
    matches!(
        payload,
        servo_agent_plugin_sdk::EventPayload::ModelResponse { .. }
    )
}

fn on_error(payload: &servo_agent_plugin_sdk::EventPayload) -> bool {
    matches!(
        payload,
        servo_agent_plugin_sdk::EventPayload::ModelError { .. }
    )
}

fn on_opening(payload: &servo_agent_plugin_sdk::EventPayload) -> bool {
    matches!(
        payload,
        servo_agent_plugin_sdk::EventPayload::TurnStarted { .. }
    )
}

fn on_closing(payload: &servo_agent_plugin_sdk::EventPayload) -> bool {
    matches!(
        payload,
        servo_agent_plugin_sdk::EventPayload::TurnFinished { .. }
    )
}

fn on_result(payload: &servo_agent_plugin_sdk::EventPayload) -> bool {
    matches!(
        payload,
        servo_agent_plugin_sdk::EventPayload::ToolFinished { .. }
    )
}

/// The committed events of one kind, in the order they were recorded.
fn committed_of(
    keeps: &Keeps,
    which: fn(&servo_agent_plugin_sdk::EventPayload) -> bool,
) -> Vec<servo_agent_plugin_sdk::EventPayload> {
    committed(keeps)
        .into_iter()
        .map(|event| event.payload)
        .filter(which)
        .collect()
}

/// The sink can unwind between the `model.response` it recorded and the
/// transcript entry that would have held the reply. The log announces the
/// reply's calls either way, so abandoning the turn has to answer them: the
/// calls are named there, and resume reads that name as a call nothing ran.
#[tokio::test]
async fn a_reply_the_sink_refused_after_recording_it_is_still_answered() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let mut session = Session::start(
        settings(&cwd),
        crate::prompt::render(
            &PromptEnv::new("linux", "x86_64", "."),
            &servo_agent_plugin_sdk::Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        )
        .await,
        Arc::new(CallsOut),
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
        Emitter::new(dying(&keeps, on_reply, 0) as Arc<dyn crate::EventSink>),
    );
    let cancel = CancellationToken::new();
    let unwound = {
        let sending = session.send("hello", &cancel);
        futures::pin_mut!(sending);
        futures::FutureExt::catch_unwind(std::panic::AssertUnwindSafe(sending)).await
    };
    assert!(unwound.is_err(), "the sink panicked on the reply");
    assert!(
        !session
            .transcript
            .entries()
            .iter()
            .any(|entry| matches!(entry.message, Message::Assistant { .. })),
        "the reply never reached the transcript"
    );

    session.abandon_turn().await;

    let answered: Vec<CallId> = committed(&keeps)
        .into_iter()
        .filter_map(|event| match event.payload {
            servo_agent_plugin_sdk::EventPayload::ToolFinished { call_id, .. } => Some(call_id),
            _ => None,
        })
        .collect();
    assert_eq!(
        answered,
        vec![CallId::from("call_a")],
        "the call the log announces is answered"
    );
}

/// A provider that asks for one command and then answers: the turn runs one
/// call, which is what a sink has to be able to fall over on.
#[derive(Default)]
struct CallsOnce {
    asked: Mutex<usize>,
}

#[async_trait]
impl Provider for CallsOnce {
    fn id(&self) -> &str {
        "chat_completions"
    }

    fn encode(&self, _req: &ModelRequest) -> super::Result<WireRequest> {
        Ok(WireRequest::new(b"{}".to_vec()))
    }

    fn encoder_version(&self) -> u32 {
        0
    }

    async fn send(
        &self,
        _wire: WireRequest,
        _cancel: CancellationToken,
    ) -> super::Result<BoxStream<'static, super::Result<ModelDelta>>> {
        let mut asked = self
            .asked
            .lock()
            .expect("the test does not poison its own lock");
        let first = *asked == 0;
        *asked += 1;
        Ok(Box::pin(futures::stream::iter(if first {
            vec![
                Ok(ModelDelta::ToolCall {
                    index: 0,
                    id: Some(CallId::from("call_a")),
                    name: Some("bash".to_owned()),
                    arguments: Some(r#"{"command":"true"}"#.to_owned()),
                    opaque: None,
                }),
                Ok(ModelDelta::Finish {
                    finish_reason: FinishReason::new(FinishReason::TOOL_CALLS),
                    usage: Usage::default(),
                }),
            ]
        } else {
            vec![
                Ok(ModelDelta::Text(TextDelta::new("done"))),
                Ok(ModelDelta::Finish {
                    finish_reason: FinishReason::new(FinishReason::STOP),
                    usage: Usage::default(),
                }),
            ]
        })))
    }
}

/// A provider that announces the same call id in both of its replies: the
/// id a result from the first reply already answers.
#[derive(Default)]
struct ReusesTheId {
    asked: Mutex<usize>,
}

#[async_trait]
impl Provider for ReusesTheId {
    fn id(&self) -> &str {
        "chat_completions"
    }

    fn encode(&self, _req: &ModelRequest) -> super::Result<WireRequest> {
        Ok(WireRequest::new(b"{}".to_vec()))
    }

    fn encoder_version(&self) -> u32 {
        0
    }

    async fn send(
        &self,
        _wire: WireRequest,
        _cancel: CancellationToken,
    ) -> super::Result<BoxStream<'static, super::Result<ModelDelta>>> {
        let mut asked = self
            .asked
            .lock()
            .expect("the test does not poison its own lock");
        let reply = *asked;
        *asked += 1;
        Ok(Box::pin(futures::stream::iter(if reply < 2 {
            vec![
                Ok(ModelDelta::ToolCall {
                    index: 0,
                    id: Some(CallId::from("call_a")),
                    name: Some("bash".to_owned()),
                    arguments: Some(r#"{"command":"true"}"#.to_owned()),
                    opaque: None,
                }),
                Ok(ModelDelta::Finish {
                    finish_reason: FinishReason::new(FinishReason::TOOL_CALLS),
                    usage: Usage::default(),
                }),
            ]
        } else {
            vec![
                Ok(ModelDelta::Text(TextDelta::new("done"))),
                Ok(ModelDelta::Finish {
                    finish_reason: FinishReason::new(FinishReason::STOP),
                    usage: Usage::default(),
                }),
            ]
        })))
    }
}

/// A call id a provider uses again is a different call: the result the earlier
/// reply already has answers the earlier one, so a reply whose record was
/// handed over but never reached the transcript still needs its own.
#[tokio::test]
async fn a_reused_call_id_the_sink_refused_is_answered_again() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let mut session = Session::start(
        settings(&cwd),
        crate::prompt::render(
            &PromptEnv::new("linux", "x86_64", "."),
            &servo_agent_plugin_sdk::Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        )
        .await,
        Arc::new(ReusesTheId::default()),
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
        // The first reply is recorded and taken; the second is recorded and
        // the sink falls over, so its call never reaches the transcript.
        Emitter::new(dying(&keeps, on_reply, 1) as Arc<dyn crate::EventSink>),
    );
    let cancel = CancellationToken::new();
    let unwound = {
        let sending = session.send("hello", &cancel);
        futures::pin_mut!(sending);
        futures::FutureExt::catch_unwind(std::panic::AssertUnwindSafe(sending)).await
    };
    assert!(unwound.is_err(), "the sink panicked on the second reply");

    session.abandon_turn().await;

    let results = committed_of(&keeps, on_result);
    assert_eq!(
        results.len(),
        2,
        "the second reply's call is answered as well as the first's: {results:?}"
    );
}

/// A sink that records a turn's opening and then unwinds leaves the session
/// holding an open turn, so the unwind that follows can close it. Held only in
/// the log, the turn would read back as an interruption.
#[tokio::test]
async fn a_turn_the_sink_refused_to_open_is_still_closed() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let mut session = Session::start(
        settings(&cwd),
        crate::prompt::render(
            &PromptEnv::new("linux", "x86_64", "."),
            &servo_agent_plugin_sdk::Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        )
        .await,
        Arc::new(Answers::default()),
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
        Emitter::new(dying(&keeps, on_opening, 0) as Arc<dyn crate::EventSink>),
    );
    let cancel = CancellationToken::new();
    let unwound = {
        let sending = session.send("hello", &cancel);
        futures::pin_mut!(sending);
        futures::FutureExt::catch_unwind(std::panic::AssertUnwindSafe(sending)).await
    };
    assert!(unwound.is_err(), "the sink panicked on the opening");
    assert_eq!(committed_of(&keeps, on_opening).len(), 1);

    session.abandon_turn().await;

    let closes = committed_of(&keeps, on_closing);
    assert_eq!(closes.len(), 1, "the turn is closed exactly once");
    assert!(
        matches!(
            closes[0],
            servo_agent_plugin_sdk::EventPayload::TurnFinished {
                reason: servo_agent_plugin_sdk::TurnReason::Error,
                ..
            }
        ),
        "{:?}",
        closes[0]
    );
}

/// A sink that records a turn's ending and then unwinds must not leave the
/// turn open: closing it again would turn a finished turn into an error.
#[tokio::test]
async fn a_turn_the_sink_refused_to_close_is_not_closed_twice() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let mut session = Session::start(
        settings(&cwd),
        crate::prompt::render(
            &PromptEnv::new("linux", "x86_64", "."),
            &servo_agent_plugin_sdk::Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        )
        .await,
        Arc::new(Answers::default()),
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
        Emitter::new(dying(&keeps, on_closing, 0) as Arc<dyn crate::EventSink>),
    );
    let cancel = CancellationToken::new();
    let unwound = {
        let sending = session.send("hello", &cancel);
        futures::pin_mut!(sending);
        futures::FutureExt::catch_unwind(std::panic::AssertUnwindSafe(sending)).await
    };
    assert!(unwound.is_err(), "the sink panicked on the ending");

    session.abandon_turn().await;

    let closes = committed_of(&keeps, on_closing);
    assert_eq!(closes.len(), 1, "the turn is closed exactly once");
    assert!(
        !matches!(
            closes[0],
            servo_agent_plugin_sdk::EventPayload::TurnFinished {
                reason: servo_agent_plugin_sdk::TurnReason::Error,
                ..
            }
        ),
        "the turn finished on its own: {:?}",
        closes[0]
    );
}

/// A sink that records a command's result and then unwinds must not cost the
/// call a second result: the abandonment answers what the log announces, and
/// this call already has one.
#[tokio::test]
async fn a_result_the_sink_refused_after_recording_it_is_not_answered_twice() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let mut session = Session::start(
        settings(&cwd),
        crate::prompt::render(
            &PromptEnv::new("linux", "x86_64", "."),
            &servo_agent_plugin_sdk::Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        )
        .await,
        Arc::new(CallsOnce::default()),
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
        Emitter::new(dying(&keeps, on_result, 0) as Arc<dyn crate::EventSink>),
    );
    let cancel = CancellationToken::new();
    let unwound = {
        let sending = session.send("hello", &cancel);
        futures::pin_mut!(sending);
        futures::FutureExt::catch_unwind(std::panic::AssertUnwindSafe(sending)).await
    };
    assert!(unwound.is_err(), "the sink panicked on the result");

    session.abandon_turn().await;

    let results = committed_of(&keeps, on_result);
    assert_eq!(results.len(), 1, "one result for the one call: {results:?}");
    let held = session
        .transcript
        .entries()
        .iter()
        .filter(|entry| {
            matches!(
                &entry.message,
                Message::Tool { tool_call_id, .. } if tool_call_id == &CallId::from("call_a")
            )
        })
        .count();
    assert_eq!(held, 1, "the transcript holds one result for the call");
}

/// A turn that unwinds takes its `bash` future with it, and dropping a child
/// handle does not stop the group: a sink panicking on the output it forwards
/// leaves the command writing to the workspace while the session reports the
/// turn abandoned and closes. The record the call wrote is all that still
/// names the group, so abandoning the turn settles it, here and not at a
/// resume that comes after the close said everything was over.
#[tokio::test]
async fn an_abandoned_turn_stops_the_command_it_was_running() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let records = tempfile::tempdir().expect("a temporary directory");
    let executor: Arc<dyn servo_agent_plugin_sdk::Executor> = Arc::new(LocalExecutor::new());
    // What a call leaves behind when its future is dropped mid-await: the
    // group is still running and only its record says so.
    let mut running = executor
        .spawn(
            servo_agent_plugin_sdk::SpawnSpec::new("bash", cwd.clone())
                .with_args(vec!["-c".to_owned(), "sleep 30".to_owned()]),
        )
        .expect("the command starts");
    let record = records
        .path()
        .join(format!("{}-0.guard", std::process::id()));
    running.guard(&record).expect("the record is written");

    let mut shell_settings = ShellSettings::new(&cwd);
    shell_settings.guard_dir = Some(records.path().to_path_buf());
    let mut session = Session::start(
        settings(&cwd),
        crate::prompt::render(
            &PromptEnv::new("linux", "x86_64", "."),
            &servo_agent_plugin_sdk::Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        )
        .await,
        Arc::new(UnusedProvider),
        Shell::new(Arc::clone(&executor), shell_settings),
        Emitter::new(Arc::new(keeps.clone())),
    );

    session.abandon_turn().await;

    let status = tokio::time::timeout(std::time::Duration::from_secs(10), running.wait())
        .await
        .expect("the abandoned turn stopped the command it was running")
        .expect("the command is waited for");
    assert_eq!(status.signal, Some(9), "the group is killed, not left");
    assert!(
        !record.exists(),
        "a settled record is deleted, so a resume has nothing to reconcile"
    );
}

/// The calls a reply announced are the panic's leftovers: nothing in the log
/// vouches for them, and a resume would have to guess. Finishing the turn here
/// answers them, once, however often the abandonment runs.
#[tokio::test]
async fn an_abandoned_turn_answers_the_calls_nobody_reached() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let mut session = session_with(&cwd, &keeps, Arc::new(UnusedProvider));
    let turn = servo_agent_plugin_sdk::TurnId::from("01J0000000000000000000000T");
    session.turn_started(&turn);
    let calls: Vec<ToolCall> = ["call_a", "call_b"]
        .into_iter()
        .map(|call_id| ToolCall::new(CallId::from(call_id), "bash".to_owned(), "{}".to_owned()))
        .collect();
    let id = MsgId::from(session.mint("msg"));
    session.transcript.push((
        id,
        Message::Assistant {
            blocks: {
                let mut blocks: Vec<servo_agent_plugin_sdk::AssistantBlock> = Vec::new();
                if let Some(reasoning) = None::<String>
                    && !reasoning.is_empty()
                {
                    blocks.push(servo_agent_plugin_sdk::AssistantBlock::reasoning(
                        reasoning, None,
                    ));
                }
                let text = String::new();
                if !text.is_empty() {
                    blocks.push(servo_agent_plugin_sdk::AssistantBlock::text(text));
                }
                blocks.extend(
                    (calls)
                        .into_iter()
                        .map(servo_agent_plugin_sdk::AssistantBlock::ToolCall),
                );
                blocks
            },
            reasoning_details: None,
            reasoning_field: None,
            name: None,
        },
    ));

    session.abandon_turn().await;
    session.abandon_turn().await;

    let mut answered: Vec<(CallId, bool)> = committed(&keeps)
        .into_iter()
        .filter_map(|event| match event.payload {
            servo_agent_plugin_sdk::EventPayload::ToolFinished {
                call_id,
                outcome: servo_agent_plugin_sdk::protocol::ExecOutcome { interrupted, .. },
                ..
            } => Some((call_id, interrupted)),
            _ => None,
        })
        .collect();
    answered.sort_by(|left, right| left.0.cmp(&right.0));
    assert_eq!(
        answered,
        vec![
            (CallId::from("call_a"), true),
            (CallId::from("call_b"), true)
        ]
    );
    let finished = committed(&keeps)
        .into_iter()
        .filter(|event| {
            matches!(
                event.payload,
                servo_agent_plugin_sdk::EventPayload::TurnFinished { .. }
            )
        })
        .count();
    assert_eq!(finished, 1, "the turn is finished once");
}

// --- what a turn asks, records, and leaves behind ---

/// A provider that plays one scripted attempt per call and keeps every request
/// it was asked to encode, so a test can tell what the loop sent the model from
/// what the log says it sent.
#[derive(Debug, Default)]
enum Prepared {
    #[default]
    Ready,
    Fail(String),
    Gate(std::sync::Arc<tokio::sync::Notify>),
}

#[derive(Debug, Default)]
struct Plays {
    attempts: Mutex<std::collections::VecDeque<Vec<super::Result<ModelDelta>>>>,
    asked: Mutex<Vec<ModelRequest>>,
    prepared: Mutex<Prepared>,
    prepares: AtomicUsize,
}

impl Plays {
    fn new(attempts: impl IntoIterator<Item = Vec<super::Result<ModelDelta>>>) -> Arc<Self> {
        Arc::new(Self {
            attempts: Mutex::new(attempts.into_iter().collect()),
            asked: Mutex::new(Vec::new()),
            prepared: Mutex::new(Prepared::Ready),
            prepares: AtomicUsize::new(0),
        })
    }

    fn failing_to_prepare(
        attempts: impl IntoIterator<Item = Vec<super::Result<ModelDelta>>>,
        error: &str,
    ) -> Arc<Self> {
        let provider = Self::new(attempts);
        *provider.prepared.lock().expect("no test poisons the lock") =
            Prepared::Fail(error.to_owned());
        provider
    }

    fn gated(attempts: impl IntoIterator<Item = Vec<super::Result<ModelDelta>>>) -> Arc<Self> {
        let provider = Self::new(attempts);
        *provider.prepared.lock().expect("no test poisons the lock") =
            Prepared::Gate(std::sync::Arc::new(tokio::sync::Notify::new()));
        provider
    }

    fn prepares(&self) -> usize {
        self.prepares.load(Ordering::SeqCst)
    }

    fn asked(&self) -> Vec<ModelRequest> {
        self.asked.lock().expect("no test poisons the lock").clone()
    }
}

#[async_trait]
impl Provider for Plays {
    fn id(&self) -> &str {
        "test"
    }

    fn encode(&self, req: &ModelRequest) -> super::Result<WireRequest> {
        self.asked
            .lock()
            .expect("no test poisons the lock")
            .push(req.clone());
        Ok(WireRequest::new(b"{}".to_vec()))
    }

    fn encoder_version(&self) -> u32 {
        0
    }

    async fn prepare(&self) -> super::Result<()> {
        self.prepares.fetch_add(1, Ordering::SeqCst);
        let gate = match &*self.prepared.lock().expect("no test poisons the lock") {
            Prepared::Ready => return Ok(()),
            Prepared::Fail(error) => return Err(super::Error::Other(error.clone())),
            Prepared::Gate(gate) => gate.clone(),
        };
        gate.notified().await;
        Ok(())
    }

    async fn send(
        &self,
        _wire: WireRequest,
        _cancel: CancellationToken,
    ) -> super::Result<BoxStream<'static, super::Result<ModelDelta>>> {
        let next = self
            .attempts
            .lock()
            .expect("no test poisons the lock")
            .pop_front()
            .unwrap_or_else(|| {
                vec![Err(super::Error::Other(
                    "the test scripted no more attempts".to_owned(),
                ))]
            });
        Ok(Box::pin(futures::stream::iter(next)))
    }
}

/// A provider that takes its time, so a test can tell the stretch a reply spent
/// reasoning from the silence before it started. Each entry is how long the
/// model was quiet before it said that piece.
struct Paced {
    script: Mutex<std::collections::VecDeque<(std::time::Duration, super::Result<ModelDelta>)>>,
}

impl Paced {
    fn new(script: Vec<(std::time::Duration, super::Result<ModelDelta>)>) -> Arc<Self> {
        Arc::new(Self {
            script: Mutex::new(script.into()),
        })
    }
}

#[async_trait]
impl Provider for Paced {
    fn id(&self) -> &str {
        "paced"
    }

    fn encode(&self, _req: &ModelRequest) -> super::Result<WireRequest> {
        Ok(WireRequest::new(b"{}".to_vec()))
    }

    fn encoder_version(&self) -> u32 {
        0
    }

    async fn send(
        &self,
        _wire: WireRequest,
        _cancel: CancellationToken,
    ) -> super::Result<BoxStream<'static, super::Result<ModelDelta>>> {
        let script = std::mem::take(&mut *self.script.lock().expect("no test poisons the lock"));
        Ok(Box::pin(futures::stream::unfold(
            script.into_iter(),
            |mut rest| async move {
                let (quiet, delta) = rest.next()?;
                tokio::time::sleep(quiet).await;
                Some((delta, rest))
            },
        )))
    }
}

fn finishing(reason: &str) -> super::Result<ModelDelta> {
    Ok(ModelDelta::Finish {
        finish_reason: FinishReason::new(reason),
        usage: Usage::default(),
    })
}

/// A provider that holds its second delta until the test has seen the first
/// one reach the frontend, so a test can tell a live stream from a burst.
struct Gated {
    release: Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
    scripts: Mutex<Vec<Vec<super::Result<ModelDelta>>>>,
}

impl Gated {
    fn new(
        release: tokio::sync::oneshot::Receiver<()>,
        scripts: Vec<Vec<super::Result<ModelDelta>>>,
    ) -> Arc<Self> {
        Arc::new(Self {
            release: Mutex::new(Some(release)),
            scripts: Mutex::new(scripts),
        })
    }
}

#[async_trait]
impl Provider for Gated {
    fn id(&self) -> &str {
        "gated"
    }

    fn encode(&self, _req: &ModelRequest) -> super::Result<WireRequest> {
        Ok(WireRequest::new(b"{}".to_vec()))
    }

    fn encoder_version(&self) -> u32 {
        0
    }

    async fn send(
        &self,
        _wire: WireRequest,
        _cancel: CancellationToken,
    ) -> super::Result<BoxStream<'static, super::Result<ModelDelta>>> {
        let release = self
            .release
            .lock()
            .expect("no test poisons the lock")
            .take();
        let script = {
            let mut scripts = self.scripts.lock().expect("no test poisons the lock");
            if scripts.is_empty() {
                saying("done", FinishReason::STOP)
            } else {
                scripts.remove(0)
            }
        };
        Ok(Box::pin(futures::stream::unfold(
            (script.into_iter(), release, false),
            |(mut rest, mut release, yielded_first)| async move {
                if yielded_first && let Some(wait) = release.take() {
                    let _ = wait.await;
                }
                let delta = rest.next()?;
                Some((delta, (rest, release, true)))
            },
        )))
    }
}

fn saying(text: &str, reason: &str) -> Vec<super::Result<ModelDelta>> {
    vec![
        Ok(ModelDelta::Text(TextDelta::new(text.to_owned()))),
        finishing(reason),
    ]
}

/// One `bash` call, as the model would send it.
fn running(command: &str) -> Vec<super::Result<ModelDelta>> {
    let arguments = serde_json::json!({
        "command": command,
        "description": "a command the turn ran",
    })
    .to_string();
    vec![
        Ok(ModelDelta::ToolCall {
            index: 0,
            id: Some(CallId::from("call_1")),
            name: Some("bash".to_owned()),
            arguments: Some(arguments),
            opaque: None,
        }),
        finishing(FinishReason::TOOL_CALLS),
    ]
}

/// What a test's hook closure is offered, mirroring the old event enum so a
/// closure can describe a verdict where it is used.
#[allow(dead_code)]
enum TestEvent<'a> {
    SessionStart {
        session: &'a mut servo_agent_plugin_sdk::SessionInfo,
    },
    SessionEnd {
        session: &'a mut servo_agent_plugin_sdk::SessionInfo,
        reason: &'a mut servo_agent_plugin_sdk::EndReason,
    },
    TurnStart {
        turn: &'a servo_agent_plugin_sdk::TurnId,
        messages: &'a mut Vec<servo_agent_plugin_sdk::Message>,
    },
    UserMessage {
        input: &'a mut String,
    },
    ModelRequest {
        request: &'a mut servo_agent_plugin_sdk::ModelRequest,
    },
    ModelResponse {
        reply: &'a mut servo_agent_plugin_sdk::ModelReply,
    },
    ToolBefore {
        call: &'a mut servo_agent_plugin_sdk::BashCall,
    },
    ToolAfter {
        output: &'a mut servo_agent_plugin_sdk::BashOutput,
    },
}

enum TestOutcome {
    Continue,
    Stop { reason: String },
    Deny { reason: String },
}

/// A hook that answers one point with the closure a test gives it, so a verdict
/// can be described where it is used instead of in a struct per behaviour.
struct Hooked<F> {
    act: F,
}

impl<F> Hooked<F> where
    F: Fn(&mut TestEvent<'_>) -> servo_agent_plugin_sdk::Result<TestOutcome>
        + Send
        + Sync
        + 'static
{
}

#[async_trait]
impl<F> servo_agent_plugin_sdk::SessionStartHook for Hooked<F>
where
    F: Fn(&mut TestEvent<'_>) -> servo_agent_plugin_sdk::Result<TestOutcome>
        + Send
        + Sync
        + 'static,
{
    fn phase(&self) -> servo_agent_plugin_sdk::HookPhase {
        servo_agent_plugin_sdk::HookPhase::Normal
    }

    async fn call(
        &self,
        input: servo_agent_plugin_sdk::SessionStartInput,
        _ctx: &servo_agent_plugin_sdk::SessionCtx,
    ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::SessionStartAnswer> {
        let mut session = input.session;
        (self.act)(&mut TestEvent::SessionStart {
            session: &mut session,
        })?;
        Ok(servo_agent_plugin_sdk::SessionStartAnswer::Continue)
    }
}

#[async_trait]
impl<F> servo_agent_plugin_sdk::SessionEndHook for Hooked<F>
where
    F: Fn(&mut TestEvent<'_>) -> servo_agent_plugin_sdk::Result<TestOutcome>
        + Send
        + Sync
        + 'static,
{
    fn phase(&self) -> servo_agent_plugin_sdk::HookPhase {
        servo_agent_plugin_sdk::HookPhase::Normal
    }

    async fn call(
        &self,
        input: servo_agent_plugin_sdk::SessionEndInput,
        _ctx: &servo_agent_plugin_sdk::SessionCtx,
    ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::SessionEndAnswer> {
        let mut session = input.session;
        let mut reason = input.reason;
        (self.act)(&mut TestEvent::SessionEnd {
            session: &mut session,
            reason: &mut reason,
        })?;
        Ok(servo_agent_plugin_sdk::SessionEndAnswer::Continue)
    }
}

#[async_trait]
impl<F> servo_agent_plugin_sdk::TurnStartHook for Hooked<F>
where
    F: Fn(&mut TestEvent<'_>) -> servo_agent_plugin_sdk::Result<TestOutcome>
        + Send
        + Sync
        + 'static,
{
    fn phase(&self) -> servo_agent_plugin_sdk::HookPhase {
        servo_agent_plugin_sdk::HookPhase::Normal
    }

    async fn call(
        &self,
        input: servo_agent_plugin_sdk::TurnStartInput,
        _ctx: &servo_agent_plugin_sdk::SessionCtx,
    ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::TurnStartAnswer> {
        let mut messages = input.messages;
        let outcome = (self.act)(&mut TestEvent::TurnStart {
            turn: &input.turn,
            messages: &mut messages,
        })?;
        Ok(match outcome {
            TestOutcome::Stop { reason } => servo_agent_plugin_sdk::TurnStartAnswer::stop(reason),
            TestOutcome::Continue | TestOutcome::Deny { .. } => {
                servo_agent_plugin_sdk::TurnStartAnswer::Continue
            }
        })
    }
}

#[async_trait]
impl<F> servo_agent_plugin_sdk::UserMessageHook for Hooked<F>
where
    F: Fn(&mut TestEvent<'_>) -> servo_agent_plugin_sdk::Result<TestOutcome>
        + Send
        + Sync
        + 'static,
{
    fn phase(&self) -> servo_agent_plugin_sdk::HookPhase {
        servo_agent_plugin_sdk::HookPhase::Normal
    }

    async fn call(
        &self,
        input: servo_agent_plugin_sdk::UserMessageInput,
        _ctx: &servo_agent_plugin_sdk::SessionCtx,
    ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::UserMessageAnswer> {
        let original = input.input;
        let mut text = original.clone();
        let outcome = (self.act)(&mut TestEvent::UserMessage { input: &mut text })?;
        Ok(match outcome {
            TestOutcome::Stop { reason } => {
                servo_agent_plugin_sdk::UserMessageAnswer::stop_with(reason, text)
            }
            TestOutcome::Deny { reason } => {
                servo_agent_plugin_sdk::UserMessageAnswer::stop_with(reason, text)
            }
            TestOutcome::Continue if text == original => {
                servo_agent_plugin_sdk::UserMessageAnswer::unchanged()
            }
            TestOutcome::Continue => servo_agent_plugin_sdk::UserMessageAnswer::changed(text),
        })
    }
}

#[async_trait]
impl<F> servo_agent_plugin_sdk::ModelRequestHook for Hooked<F>
where
    F: Fn(&mut TestEvent<'_>) -> servo_agent_plugin_sdk::Result<TestOutcome>
        + Send
        + Sync
        + 'static,
{
    fn phase(&self) -> servo_agent_plugin_sdk::HookPhase {
        servo_agent_plugin_sdk::HookPhase::Normal
    }

    async fn call(
        &self,
        input: servo_agent_plugin_sdk::ModelRequestInput,
        _ctx: &servo_agent_plugin_sdk::SessionCtx,
    ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::ModelRequestAnswer> {
        let mut request = input.request;
        let outcome = (self.act)(&mut TestEvent::ModelRequest {
            request: &mut request,
        })?;
        Ok(match outcome {
            TestOutcome::Stop { reason } => {
                servo_agent_plugin_sdk::ModelRequestAnswer::stop_with(reason, request)
            }
            TestOutcome::Deny { reason } => {
                servo_agent_plugin_sdk::ModelRequestAnswer::stop_with(reason, request)
            }
            TestOutcome::Continue => servo_agent_plugin_sdk::ModelRequestAnswer::changed(request),
        })
    }
}

#[async_trait]
impl<F> servo_agent_plugin_sdk::ModelResponseHook for Hooked<F>
where
    F: Fn(&mut TestEvent<'_>) -> servo_agent_plugin_sdk::Result<TestOutcome>
        + Send
        + Sync
        + 'static,
{
    fn phase(&self) -> servo_agent_plugin_sdk::HookPhase {
        servo_agent_plugin_sdk::HookPhase::Normal
    }

    async fn call(
        &self,
        input: servo_agent_plugin_sdk::ModelResponseInput,
        _ctx: &servo_agent_plugin_sdk::SessionCtx,
    ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::ModelResponseAnswer> {
        let mut reply = input.reply;
        (self.act)(&mut TestEvent::ModelResponse { reply: &mut reply })?;
        Ok(servo_agent_plugin_sdk::ModelResponseAnswer::Continue)
    }
}

#[async_trait]
impl<F> servo_agent_plugin_sdk::ToolBeforeHook for Hooked<F>
where
    F: Fn(&mut TestEvent<'_>) -> servo_agent_plugin_sdk::Result<TestOutcome>
        + Send
        + Sync
        + 'static,
{
    fn phase(&self) -> servo_agent_plugin_sdk::HookPhase {
        servo_agent_plugin_sdk::HookPhase::Normal
    }

    async fn call(
        &self,
        input: servo_agent_plugin_sdk::ToolBeforeInput,
        _ctx: &servo_agent_plugin_sdk::SessionCtx,
    ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::ToolBeforeAnswer> {
        let mut call = input.call;
        let original = call.args.clone();
        let outcome = (self.act)(&mut TestEvent::ToolBefore { call: &mut call })?;
        let changed = call.args != original;
        Ok(match outcome {
            TestOutcome::Deny { reason } => {
                if changed {
                    servo_agent_plugin_sdk::ToolBeforeAnswer::deny_with(reason, call.args)
                } else {
                    servo_agent_plugin_sdk::ToolBeforeAnswer::deny(reason)
                }
            }
            TestOutcome::Continue | TestOutcome::Stop { .. } if changed => {
                servo_agent_plugin_sdk::ToolBeforeAnswer::changed(call.args)
            }
            _ => servo_agent_plugin_sdk::ToolBeforeAnswer::unchanged(),
        })
    }
}

#[async_trait]
impl<F> servo_agent_plugin_sdk::ToolAfterHook for Hooked<F>
where
    F: Fn(&mut TestEvent<'_>) -> servo_agent_plugin_sdk::Result<TestOutcome>
        + Send
        + Sync
        + 'static,
{
    fn phase(&self) -> servo_agent_plugin_sdk::HookPhase {
        servo_agent_plugin_sdk::HookPhase::Normal
    }

    async fn call(
        &self,
        input: servo_agent_plugin_sdk::ToolAfterInput,
        _ctx: &servo_agent_plugin_sdk::SessionCtx,
    ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::ToolAfterAnswer> {
        let mut output = input.output;
        let original = output.text.clone();
        (self.act)(&mut TestEvent::ToolAfter {
            output: &mut output,
        })?;
        Ok(if output.text == original {
            servo_agent_plugin_sdk::ToolAfterAnswer::unchanged()
        } else {
            servo_agent_plugin_sdk::ToolAfterAnswer::changed(output.text)
        })
    }
}

fn pointed<F>(
    plugin: &str,
    point: servo_agent_plugin_sdk::HookPoint,
    act: F,
) -> servo_agent_plugin_sdk::RegisteredHook
where
    F: Fn(&mut TestEvent<'_>) -> servo_agent_plugin_sdk::Result<TestOutcome>
        + Send
        + Sync
        + 'static,
{
    let hook = Arc::new(Hooked { act });
    match point {
        servo_agent_plugin_sdk::HookPoint::SessionStart => {
            servo_agent_plugin_sdk::RegisteredHook::session_start(plugin, hook)
        }
        servo_agent_plugin_sdk::HookPoint::SessionEnd => {
            servo_agent_plugin_sdk::RegisteredHook::session_end(plugin, hook)
        }
        servo_agent_plugin_sdk::HookPoint::TurnStart => {
            servo_agent_plugin_sdk::RegisteredHook::turn_start(plugin, hook)
        }
        servo_agent_plugin_sdk::HookPoint::UserMessage => {
            servo_agent_plugin_sdk::RegisteredHook::user_message(plugin, hook)
        }
        servo_agent_plugin_sdk::HookPoint::ModelRequest => {
            servo_agent_plugin_sdk::RegisteredHook::model_request(plugin, hook)
        }
        servo_agent_plugin_sdk::HookPoint::ModelResponse => {
            servo_agent_plugin_sdk::RegisteredHook::model_response(plugin, hook)
        }
        servo_agent_plugin_sdk::HookPoint::ToolBefore => {
            servo_agent_plugin_sdk::RegisteredHook::tool_before(plugin, hook)
        }
        servo_agent_plugin_sdk::HookPoint::ToolAfter => {
            servo_agent_plugin_sdk::RegisteredHook::tool_after(plugin, hook)
        }
        _ => unreachable!("tests use a declared point"),
    }
}

/// A configured user handler test double: it answers from the owned payload
/// and records each one it was handed.
struct Configured {
    point: servo_agent_plugin_sdk::HookPoint,
    handler: String,
    seen: Arc<Mutex<Vec<servo_agent_plugin_sdk::HookPayload>>>,
    answer: Box<
        dyn Fn(&servo_agent_plugin_sdk::HookPayload) -> servo_agent_plugin_sdk::HookOutcome
            + Send
            + Sync,
    >,
}

#[async_trait]
impl servo_agent_plugin_sdk::ConfiguredHook for Configured {
    fn point(&self) -> servo_agent_plugin_sdk::HookPoint {
        self.point
    }

    fn handler_id(&self) -> String {
        self.handler.clone()
    }

    fn timeout(&self) -> std::time::Duration {
        crate::DEFAULT_HOOK_TIMEOUT
    }

    async fn call(
        &self,
        payload: servo_agent_plugin_sdk::HookPayload,
        _ctx: &servo_agent_plugin_sdk::HandlerCtx,
    ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::HookOutcome> {
        self.seen.lock().expect("seen").push(payload.clone());
        Ok((self.answer)(&payload))
    }
}

/// A handler named `name`, for a point only handlers are asked at.
fn handled<F>(
    name: &str,
    point: servo_agent_plugin_sdk::HookPoint,
    answer: F,
) -> servo_agent_plugin_sdk::RegisteredHook
where
    F: Fn(&servo_agent_plugin_sdk::HookPayload) -> servo_agent_plugin_sdk::HookOutcome
        + Send
        + Sync
        + 'static,
{
    servo_agent_plugin_sdk::RegisteredHook::configured(
        name,
        Arc::new(Configured {
            point,
            handler: name.to_owned(),
            seen: Arc::new(Mutex::new(Vec::new())),
            answer: Box::new(answer),
        }),
    )
}

fn configured_into<F>(
    hooks: &mut Vec<servo_agent_plugin_sdk::RegisteredHook>,
    seen: &Arc<Mutex<Vec<servo_agent_plugin_sdk::HookPayload>>>,
    handler: &str,
    point: servo_agent_plugin_sdk::HookPoint,
    answer: F,
) where
    F: Fn(&servo_agent_plugin_sdk::HookPayload) -> servo_agent_plugin_sdk::HookOutcome
        + Send
        + Sync
        + 'static,
{
    hooks.push(servo_agent_plugin_sdk::RegisteredHook::configured(
        "hooks",
        Arc::new(Configured {
            point,
            handler: handler.to_owned(),
            seen: Arc::clone(seen),
            answer: Box::new(answer),
        }),
    ));
}

fn configured<F>(
    handler: &str,
    point: servo_agent_plugin_sdk::HookPoint,
    answer: F,
) -> (
    servo_agent_plugin_sdk::RegisteredHook,
    Arc<Mutex<Vec<servo_agent_plugin_sdk::HookPayload>>>,
)
where
    F: Fn(&servo_agent_plugin_sdk::HookPayload) -> servo_agent_plugin_sdk::HookOutcome
        + Send
        + Sync
        + 'static,
{
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut hooks = Vec::new();
    configured_into(&mut hooks, &seen, handler, point, answer);
    (hooks.pop().expect("one hook"), seen)
}

fn take_seen(
    seen: &Arc<Mutex<Vec<servo_agent_plugin_sdk::HookPayload>>>,
) -> Vec<servo_agent_plugin_sdk::HookPayload> {
    std::mem::take(&mut *seen.lock().expect("seen"))
}

fn points(seen: &[servo_agent_plugin_sdk::HookPayload]) -> Vec<servo_agent_plugin_sdk::HookPoint> {
    seen.iter().map(|payload| payload.point).collect()
}

struct Instructions;

#[async_trait::async_trait]
impl servo_agent_plugin_sdk::PromptContribution for Instructions {
    fn id(&self) -> &'static str {
        "instructions"
    }

    fn order(&self) -> i32 {
        10
    }

    async fn render(&self, _: &PromptEnv) -> Option<servo_agent_plugin_sdk::PromptBlock> {
        Some(
            servo_agent_plugin_sdk::PromptBlock::new("# Rules\n").with_instructions(vec![
                servo_agent_plugin_sdk::InstructionSource::new(
                    "AGENTS.md",
                    "instructions",
                    "context_file",
                    5_000,
                )
                .with_truncated(true),
            ]),
        )
    }
}

fn instructed_prompt() -> crate::prompt::Prompt {
    let mut registry = servo_agent_plugin_sdk::Registry::new("instructions");
    registry.prompt(Arc::new(Instructions));
    let mut contributions = servo_agent_plugin_sdk::Contributions::default();
    contributions.add(registry);
    // Nothing here waits on a runtime, and this is built by synchronous helpers.
    futures::FutureExt::now_or_never(crate::prompt::render(
        &PromptEnv::new("linux", "x86_64", "."),
        &contributions,
        &[],
        SYSTEM_PROMPT_WARN_LIMIT,
    ))
    .expect("a prompt with nothing to wait for renders at once")
}

fn configured_session(
    cwd: &Path,
    keeps: &Keeps,
    provider: Arc<dyn Provider>,
    hooks: Vec<servo_agent_plugin_sdk::RegisteredHook>,
    prompt: crate::prompt::Prompt,
    approval: servo_agent_plugin_sdk::ApprovalReport,
) -> Session {
    let mut set = settings(cwd);
    set.hooks = hooks;
    let mut session = Session::start(
        set,
        prompt,
        provider,
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(cwd)),
        Emitter::new(Arc::new(keeps.clone())),
    );
    session.set_approvals(approval);
    session
}

fn asks(
    asks: bool,
    headless: servo_agent_plugin_sdk::ApprovalPolicy,
) -> servo_agent_plugin_sdk::ApprovalReport {
    servo_agent_plugin_sdk::ApprovalReport::new(headless).with_asks(asks)
}

/// A hook that writes down who was asked what, and how many times the
/// session has asked that plugin, which it can only count if its state is kept.
struct Lifecycle {
    point: servo_agent_plugin_sdk::HookPoint,
    raises: bool,
    heard: Arc<Mutex<Vec<String>>>,
}

impl Lifecycle {
    fn called(
        &self,
        ctx: &servo_agent_plugin_sdk::SessionCtx,
    ) -> servo_agent_plugin_sdk::Result<()> {
        let asked = ctx.with_state(|asked: &mut u32| {
            *asked += 1;
            *asked
        });
        self.heard
            .lock()
            .unwrap()
            .push(format!("{} {} {asked}", ctx.plugin(), self.point));
        if self.raises {
            return Err(servo_agent_plugin_sdk::Error::Other(
                "on purpose".to_owned(),
            ));
        }
        Ok(())
    }
}

#[async_trait]
impl servo_agent_plugin_sdk::SessionStartHook for Lifecycle {
    async fn call(
        &self,
        _: servo_agent_plugin_sdk::SessionStartInput,
        ctx: &servo_agent_plugin_sdk::SessionCtx,
    ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::SessionStartAnswer> {
        self.called(ctx)?;
        Ok(servo_agent_plugin_sdk::SessionStartAnswer::Continue)
    }
}

#[async_trait]
impl servo_agent_plugin_sdk::SessionEndHook for Lifecycle {
    async fn call(
        &self,
        _: servo_agent_plugin_sdk::SessionEndInput,
        ctx: &servo_agent_plugin_sdk::SessionCtx,
    ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::SessionEndAnswer> {
        self.called(ctx)?;
        Ok(servo_agent_plugin_sdk::SessionEndAnswer::Continue)
    }
}

/// Both ends of the session for each of `plugins`; one named `bad` raises.
fn lifecycle(
    plugins: &[&str],
    heard: &Arc<Mutex<Vec<String>>>,
) -> Vec<servo_agent_plugin_sdk::RegisteredHook> {
    use servo_agent_plugin_sdk::HookPoint::{SessionEnd, SessionStart};
    plugins
        .iter()
        .flat_map(|plugin| {
            [SessionStart, SessionEnd].map(|point| {
                let hook = Arc::new(Lifecycle {
                    point,
                    raises: *plugin == "bad",
                    heard: Arc::clone(heard),
                });
                match point {
                    SessionStart => {
                        servo_agent_plugin_sdk::RegisteredHook::session_start(*plugin, hook)
                    }
                    SessionEnd => {
                        servo_agent_plugin_sdk::RegisteredHook::session_end(*plugin, hook)
                    }
                    _ => unreachable!(),
                }
            })
        })
        .collect()
}

/// A session hooked by `plugins`, whose reloads enable each of `reloads` in
/// turn, with what its hooks heard.
fn hooked_session(
    cwd: &Path,
    plugins: &[&str],
    reloads: &[&[&str]],
) -> (Session, Arc<Mutex<Vec<String>>>) {
    let heard = Arc::new(Mutex::new(Vec::new()));
    let mut set = settings(cwd);
    set.hooks = lifecycle(plugins, &heard);
    let mut session = session_with_settings(cwd, &Keeps::default(), set, Arc::new(UnusedProvider));
    let next = Mutex::new(
        reloads
            .iter()
            .map(|plugins| lifecycle(plugins, &heard))
            .collect::<std::collections::VecDeque<_>>(),
    );
    let cwd = cwd.to_path_buf();
    session.set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
        let mut fresh = refresh(&cwd, reload_prompt("after"));
        fresh.hooks = next.lock().unwrap().pop_front().expect("another reload");
        Ok(fresh)
    })));
    (session, heard)
}

fn said(heard: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
    std::mem::take(&mut *heard.lock().unwrap())
}

#[tokio::test]
async fn a_reload_keeps_hook_state_and_pairs_each_plugins_start_with_an_end() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let (mut session, heard) = hooked_session(cwd.path(), &["kept", "gone"], &[&["kept", "new"]]);
    session.announce_start().await;
    assert_eq!(
        said(&heard),
        ["gone session_start 1", "kept session_start 1"]
    );

    session.reload().await.expect("the reload succeeds");
    assert_eq!(said(&heard), ["gone session_end 2", "new session_start 1"]);

    session.end(EndReason::Completed).await.expect("ends");
    assert_eq!(said(&heard), ["kept session_end 2", "new session_end 2"]);
}

/// A reload makes a new shell, and the person is still where they were.
#[tokio::test]
async fn a_reload_leaves_commands_on_the_screen_of_whoever_is_attached() {
    use servo_agent_plugin_sdk::protocol::connection::SurfaceEnv;

    let cwd = tempfile::tempdir().expect("temp dir");
    let mut session = session_with_settings(
        cwd.path(),
        &Keeps::default(),
        settings(cwd.path()),
        Arc::new(UnusedProvider),
    );
    session.join(crate::child::Place::default());
    let folder = cwd.path().to_path_buf();
    session.set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
        let mut fresh = refresh(&folder, reload_prompt("after"));
        let mut commands = ShellSettings::new(&folder);
        commands.env_allow = vec!["DISPLAY".to_owned()];
        let own = [("DISPLAY".to_owned(), "own".to_owned())];
        fresh.shell = Shell::with_env(Arc::new(LocalExecutor::new()), commands, own);
        Ok(fresh)
    })));
    let theirs = |name: &str| (name == "DISPLAY").then(|| "theirs".to_owned());
    let attached = session.place().tree.attached_env();
    let _surface = attached.attach(SurfaceEnv::of(theirs));
    session.reload().await.expect("the reload succeeds");

    let show = super::ShellCall::new("call_test", "printf \"[$DISPLAY]\"");
    let ran = session.shell.run(show, &CancellationToken::new()).await;
    let output = ran.expect("the command runs").output;
    assert!(output.contains("[theirs]"), "{output}");
}

#[tokio::test]
async fn a_reload_before_the_session_starts_announces_nothing() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let (mut session, heard) = hooked_session(cwd.path(), &["gone"], &[&["new"]]);

    session.reload().await.expect("the reload succeeds");
    assert!(said(&heard).is_empty());

    session.announce_start().await;
    assert_eq!(said(&heard), ["new session_start 1"]);
}

#[tokio::test]
async fn a_faulted_hook_stays_off_across_reloads() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let (mut session, heard) = hooked_session(cwd.path(), &["bad"], &[&["bad"], &[], &["bad"]]);
    session.announce_start().await;
    assert_eq!(said(&heard), ["bad session_start 1"]);

    for _ in 0..3 {
        session.reload().await.expect("the reload succeeds");
    }
    session.end(EndReason::Completed).await.expect("ends");
    assert_eq!(
        said(&heard),
        ["bad session_end 2"],
        "the failing session_start hook stayed off, while the plugin's other hooks ran"
    );
}

fn session_watched(
    cwd: &Path,
    keeps: &Keeps,
    provider: Arc<dyn Provider>,
    hooks: Vec<servo_agent_plugin_sdk::RegisteredHook>,
) -> Session {
    Session::start(
        SessionSettings {
            hooks,
            ..settings(cwd)
        },
        futures::FutureExt::now_or_never(crate::prompt::render(
            &PromptEnv::new("linux", "x86_64", "."),
            &servo_agent_plugin_sdk::Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        ))
        .expect("a prompt with nothing to wait for renders at once"),
        provider,
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(cwd)),
        Emitter::new(Arc::new(keeps.clone())),
    )
}

fn on_input(payload: &servo_agent_plugin_sdk::EventPayload) -> bool {
    matches!(
        payload,
        servo_agent_plugin_sdk::EventPayload::UserMessage { .. }
    )
}

fn on_request(payload: &servo_agent_plugin_sdk::EventPayload) -> bool {
    matches!(
        payload,
        servo_agent_plugin_sdk::EventPayload::ModelRequest { .. }
    )
}

fn on_retry(payload: &servo_agent_plugin_sdk::EventPayload) -> bool {
    matches!(
        payload,
        servo_agent_plugin_sdk::EventPayload::ModelRetry { .. }
    )
}

fn on_veto(payload: &servo_agent_plugin_sdk::EventPayload) -> bool {
    matches!(
        payload,
        servo_agent_plugin_sdk::EventPayload::ToolVetoed { .. }
    )
}

fn on_warning(payload: &servo_agent_plugin_sdk::EventPayload) -> bool {
    matches!(
        payload,
        servo_agent_plugin_sdk::EventPayload::Warning { .. }
    )
}

fn on_resumed(payload: &servo_agent_plugin_sdk::EventPayload) -> bool {
    matches!(
        payload,
        servo_agent_plugin_sdk::EventPayload::SessionResumed { .. }
    )
}

/// The tool results the model read in the request at `which`, in order.
fn results_in(request: &ModelRequest) -> Vec<String> {
    request
        .messages
        .iter()
        .filter_map(|message| match message {
            Message::Tool { .. } => Some(message.text()),
            _ => None,
        })
        .collect()
}

/// A tool result without the elapsed time its header ends in, which is wall-clock
/// time and so differs between two runs of the same command.
fn without_elapsed(result: &str) -> String {
    let (header, output) = result.split_once('\n').expect("a header line");
    let (status, elapsed) = header.rsplit_once(' ').expect("a status and a time");
    assert!(
        elapsed
            .strip_suffix('s')
            .is_some_and(|seconds| seconds.parse::<f64>().is_ok()),
        "the header ends in the elapsed time: {header}"
    );
    format!("{status}\n{output}")
}

/// What a command wrote reaches both the log and the next request: the result is
/// the only thing that tells the model what its call did, and the log is the only
/// thing a resume can answer from.
#[tokio::test]
async fn a_command_a_turn_ran_is_recorded_with_what_it_wrote() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([
        running("printf 'from the command'"),
        saying("done", FinishReason::STOP),
    ]);
    let mut session = session_with(&cwd, &keeps, provider.clone());
    let turn = session
        .send("run it", &CancellationToken::new())
        .await
        .expect("the turn runs");

    assert_eq!(turn.reason, servo_agent_plugin_sdk::TurnReason::Completed);
    assert_eq!(
        turn.stopped_by, None,
        "no plugin ended a turn that finished"
    );
    let results = committed_of(&keeps, on_result);
    let [
        servo_agent_plugin_sdk::EventPayload::ToolFinished {
            call_id,
            outcome:
                servo_agent_plugin_sdk::protocol::ExecOutcome {
                    exit_code,
                    output_inline,
                    ..
                },
            ..
        },
    ] = &results[..]
    else {
        panic!("one result: {results:?}");
    };
    assert_eq!(call_id, &CallId::from("call_1"));
    assert_eq!(*exit_code, Some(0), "the command ran and exited cleanly");
    assert!(
        output_inline.contains("from the command"),
        "the log keeps what the command wrote: {output_inline}"
    );
    assert_eq!(
        committed_of(
            &keeps,
            |payload: &servo_agent_plugin_sdk::EventPayload| matches!(
                payload,
                servo_agent_plugin_sdk::EventPayload::ToolStarted { .. }
            )
        )
        .len(),
        1,
        "the call is announced once, before it runs"
    );
    let asked = provider.asked();
    assert_eq!(asked.len(), 2, "the model is asked again once the call ran");
    let second = asked.last().expect("two requests");
    let results = results_in(second);
    assert_eq!(results.len(), 1, "the call has one result");
    assert!(
        results[0].contains("from the command"),
        "the result is what the next request cites: {results:?}"
    );
}

/// A thought is part of the reply: it is recorded with it, and it is sent back
/// with the turn it belonged to. A thinking-mode endpoint rejects a tool
/// continuation that drops it, so the echo is what keeps the next round legal.
#[tokio::test]
async fn what_the_model_thought_is_recorded_and_sent_back_with_its_turn() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let mut first = vec![Ok(ModelDelta::Reasoning(ReasoningDelta::new("look first")))];
    first.extend(running("printf 'ran'"));
    let provider = Plays::new([first, saying("done", FinishReason::STOP)]);
    let mut session = session_with(&cwd, &keeps, provider.clone());
    session
        .send("do it", &CancellationToken::new())
        .await
        .expect("the turn runs");

    let replies = committed_of(&keeps, |payload| {
        matches!(
            payload,
            servo_agent_plugin_sdk::EventPayload::ModelResponse { .. }
        )
    });
    let servo_agent_plugin_sdk::EventPayload::ModelResponse {
        blocks, thought_ms, ..
    } = &replies[0]
    else {
        panic!("a reply: {replies:?}");
    };
    let reasoning = servo_agent_plugin_sdk::Message::assistant_blocks(blocks.clone()).reasoning();
    assert_eq!(reasoning.as_deref(), Some("look first"));
    assert!(
        thought_ms.is_some(),
        "the wait before the thought is timed: {thought_ms:?}"
    );
    let thought = session
        .transcript
        .entries()
        .iter()
        .find_map(|entry| entry.message.reasoning());
    assert_eq!(
        thought.as_deref(),
        Some("look first"),
        "the transcript keeps the thought the log has"
    );

    let asked = provider.asked();
    let echoed = asked[1].messages.iter().find_map(|message| match message {
        Message::Assistant { .. } => message.reasoning(),
        _ => None,
    });
    assert_eq!(
        echoed.as_deref(),
        Some("look first"),
        "the turn that thought goes back with what it thought"
    );
}

/// The structured thought and who served the reply ride on the reply: the
/// fragments arrive in order and are kept verbatim, the transcript's message
/// carries the entries so the next request can echo them, and the served
/// model is a fact of the log only.
#[tokio::test]
async fn a_reply_records_its_structured_thought_and_who_served_it() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let first = serde_json::json!({"type": "reasoning.text", "text": "a", "index": 0});
    let second = serde_json::json!({"type": "reasoning.text", "text": "b", "index": 1});
    let provider = Plays::new([vec![
        Ok(ModelDelta::Reasoning(
            ReasoningDelta::new("a").with_details(Some(vec![first.clone()])),
        )),
        Ok(ModelDelta::Reasoning(
            ReasoningDelta::new("b").with_details(Some(vec![second.clone()])),
        )),
        Ok(ModelDelta::Text(TextDelta::new("done"))),
        Ok(ModelDelta::Served(servo_agent_plugin_sdk::ServedBy::new(
            Some("gpt-5-2025-08-07".to_owned()),
            Some("fp_1".to_owned()),
            None,
        ))),
        finishing(FinishReason::STOP),
    ]]);
    let mut session = session_with(&cwd, &keeps, provider);
    session
        .send("go", &CancellationToken::new())
        .await
        .expect("the turn runs");

    let replies = committed_of(&keeps, on_reply);
    let servo_agent_plugin_sdk::EventPayload::ModelResponse {
        blocks,
        reasoning_details,
        served,
        ..
    } = &replies[0]
    else {
        panic!("a reply: {replies:?}");
    };
    assert_eq!(
        servo_agent_plugin_sdk::Message::assistant_blocks(blocks.clone()).reasoning(),
        Some("ab".to_owned())
    );
    assert_eq!(
        reasoning_details.as_deref(),
        Some(&[first.clone(), second.clone()][..])
    );
    let served = served.as_ref().expect("the endpoint said who served it");
    assert_eq!(served.model.as_deref(), Some("gpt-5-2025-08-07"));
    assert_eq!(served.system_fingerprint.as_deref(), Some("fp_1"));
    let kept = session
        .transcript
        .entries()
        .iter()
        .find_map(|entry| entry.message.reasoning_details().map(<[_]>::to_vec));
    assert_eq!(kept, Some(vec![first, second]));
}

/// What a provider tells the person is logged as it comes, and is no part of the reply.
#[tokio::test]
async fn a_notice_beside_a_reply_is_for_the_person_only() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([vec![
        Ok(ModelDelta::Notice {
            message: "Fusion picked large".to_owned(),
            models: vec!["large".to_owned()],
        }),
        Ok(ModelDelta::Text(TextDelta::new("done"))),
        finishing(FinishReason::STOP),
    ]]);
    let mut session = session_with(&cwd, &keeps, provider);
    session
        .send("go", &CancellationToken::new())
        .await
        .expect("the turn runs");

    let told = committed_of(&keeps, |payload| {
        matches!(payload, servo_agent_plugin_sdk::EventPayload::Notice { .. })
    });
    let [
        servo_agent_plugin_sdk::EventPayload::Notice {
            kind,
            message,
            models,
        },
    ] = &told[..]
    else {
        panic!("one notice: {told:?}");
    };
    assert_eq!(kind.as_str(), "feedback");
    assert_eq!(message, "Fusion picked large");
    assert_eq!(*models, ["large"]);
    let entries = session.transcript.entries();
    assert_eq!(entries.last().expect("a reply").message.text(), "done");
    assert!(
        !entries
            .iter()
            .any(|entry| entry.message.text().contains("Fusion"))
    );
}

/// An endpoint that sends neither leaves the record exactly as it was.
#[tokio::test]
async fn a_reply_that_names_neither_records_neither() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([vec![
        Ok(ModelDelta::Reasoning(ReasoningDelta::new("plain"))),
        Ok(ModelDelta::Text(TextDelta::new("done"))),
        finishing(FinishReason::STOP),
    ]]);
    let mut session = session_with(&cwd, &keeps, provider);
    session
        .send("go", &CancellationToken::new())
        .await
        .expect("the turn runs");

    let replies = committed_of(&keeps, on_reply);
    let json = serde_json::to_value(&replies[0]).unwrap();
    assert!(json.get("served").is_none(), "{json}");
    assert!(json.get("reasoning_details").is_none(), "{json}");
    assert!(
        session
            .transcript
            .entries()
            .iter()
            .all(|entry| entry.message.reasoning_details().is_none())
    );
}

#[tokio::test]
async fn structured_thought_is_redacted_before_the_log_and_the_transcript_keep_it() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([vec![
        Ok(ModelDelta::Reasoning(
            ReasoningDelta::new("plain").with_details(Some(vec![serde_json::json!({
                "type": "reasoning.text",
                "index": 0,
                "text": "session-secret thought",
            })])),
        )),
        Ok(ModelDelta::Text(TextDelta::new("done"))),
        finishing(FinishReason::STOP),
    ]]);
    let mut session = session_with(&cwd, &keeps, provider);
    session.set_redaction(test_redaction());
    session
        .send("go", &CancellationToken::new())
        .await
        .expect("the turn runs");

    let all_events = serde_json::to_string(&keeps.events()).expect("events serialize");
    assert!(!all_events.contains("session-secret"), "{all_events}");
    assert!(all_events.contains("[redacted] thought"), "{all_events}");
    let kept = session
        .transcript
        .entries()
        .iter()
        .find_map(|entry| entry.message.reasoning_details().map(<[_]>::to_vec))
        .expect("the entries are kept");
    assert_eq!(kept[0]["index"], 0);
    assert_eq!(kept[0]["text"], "[redacted] thought");
}

/// An exhausted quota ends the turn at once and is logged as what it is,
/// instead of spending the retries and reporting a rate limit.
#[tokio::test]
async fn an_exhausted_quota_is_not_retried_and_is_logged_as_quota() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([vec![Err(super::Error::Status {
        status: 429,
        message: "You exceeded your current quota".to_owned(),
        retry_after_ms: None,
        api_error: Some(Box::new({
            let mut api_error = servo_agent_plugin_sdk::ApiError::default();
            api_error.code = Some("insufficient_quota".to_owned());
            api_error
        })),
    })]]);
    let mut session = session_with(&cwd, &keeps, provider.clone());
    let error = session
        .send("hello", &CancellationToken::new())
        .await
        .expect_err("the account has no quota left");
    assert!(!error.is_retryable(), "{error:?}");

    assert_eq!(provider.asked().len(), 1, "no second attempt was made");
    let retries = committed_of(&keeps, |payload| {
        matches!(
            payload,
            servo_agent_plugin_sdk::EventPayload::ModelRetry { .. }
        )
    });
    assert!(retries.is_empty(), "{retries:?}");
    let errors = committed_of(&keeps, on_error);
    let [servo_agent_plugin_sdk::EventPayload::ModelError { error_kind, .. }] = &errors[..] else {
        panic!("one model error: {errors:?}");
    };
    assert_eq!(
        error_kind.as_str(),
        servo_agent_plugin_sdk::ErrorKind::QUOTA
    );
}

/// A status failure whose error envelope carries `code`.
fn refusal(status: u16, message: &str, code: Option<&str>) -> super::Result<ModelDelta> {
    Err(super::Error::Status {
        status,
        message: message.to_owned(),
        retry_after_ms: None,
        api_error: code.map(|code| {
            let mut api_error = servo_agent_plugin_sdk::ApiError::default();
            api_error.code = Some(code.to_owned());
            Box::new(api_error)
        }),
    })
}

/// Writes down what a `model.response` hook can read of the over-limit flag.
struct LengthProbe(Arc<Mutex<Vec<bool>>>);

#[async_trait]
impl servo_agent_plugin_sdk::ModelResponseHook for LengthProbe {
    async fn call(
        &self,
        _input: servo_agent_plugin_sdk::ModelResponseInput,
        ctx: &servo_agent_plugin_sdk::SessionCtx,
    ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::ModelResponseAnswer> {
        self.0.lock().unwrap().push(ctx.rejected_for_length());
        Ok(servo_agent_plugin_sdk::ModelResponseAnswer::Continue)
    }
}

/// An over-limit rejection is a structured signal: the failure that ends the
/// turn marks the context it publishes, the reply that recovers from it is
/// still told so by the `model.response` hooks, and the flag is gone after.
#[tokio::test]
async fn an_over_limit_rejection_marks_the_published_context_until_the_next_reply() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let provider = Plays::new([
        vec![refusal(
            400,
            "too many tokens",
            Some("context_length_exceeded"),
        )],
        saying("fits now", FinishReason::STOP),
    ]);
    let mut set = settings(&cwd);
    set.hooks = vec![servo_agent_plugin_sdk::RegisteredHook::model_response(
        "probe",
        Arc::new(LengthProbe(Arc::clone(&seen))),
    )];
    let mut session = session_with_settings(&cwd, &keeps, set, provider.clone());
    let shared = crate::child::SharedContext::default();
    session.share_context(&shared);
    assert!(!shared.get().rejected_for_length);

    let error = session
        .send("a very long ask", &CancellationToken::new())
        .await
        .expect_err("the endpoint refused the length");
    assert!(error.is_context_length(), "{error:?}");
    assert!(shared.get().rejected_for_length, "the failure is published");
    let errors = committed_of(&keeps, on_error);
    let [servo_agent_plugin_sdk::EventPayload::ModelError { error_kind, .. }] = &errors[..] else {
        panic!("one model error: {errors:?}");
    };
    assert_eq!(
        error_kind.as_str(),
        servo_agent_plugin_sdk::ErrorKind::CONTEXT_LENGTH
    );
    assert_eq!(
        provider.asked().len(),
        1,
        "a permanent refusal is not retried"
    );

    session
        .send("something shorter", &CancellationToken::new())
        .await
        .expect("the next reply lands");
    assert_eq!(
        *seen.lock().unwrap(),
        [true],
        "the reply's own hooks still see the failure it recovers from"
    );
    assert!(!shared.get().rejected_for_length, "the reply cleared it");
}

/// Only the structured code says the request was too long. A status or a
/// phrase that sounds like it does not, and neither does another refusal.
#[tokio::test]
async fn only_the_structured_code_marks_the_context_as_rejected_for_length() {
    for (status, message, code) in [
        (400, "maximum context length is 8192 tokens", None),
        (400, "bad request", Some("invalid_value")),
        (
            429,
            "You exceeded your current quota",
            Some("insufficient_quota"),
        ),
        (422, "context_length_exceeded", None),
    ] {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([vec![refusal(status, message, code)]]);
        let mut session = session_with(&cwd, &keeps, provider);
        let shared = crate::child::SharedContext::default();
        session.share_context(&shared);

        session
            .send("ask", &CancellationToken::new())
            .await
            .expect_err("the endpoint refused");

        assert!(
            !shared.get().rejected_for_length,
            "{status} {message} {code:?}"
        );
    }
}

/// The flag says what the endpoint's last answer was. A later refusal for
/// another reason replaces it rather than leaving a stale cause on screen.
#[tokio::test]
async fn a_later_failure_for_another_reason_clears_the_flag() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([
        vec![refusal(400, "too long", Some("context_length_exceeded"))],
        vec![refusal(401, "bad key", None)],
    ]);
    let mut session = session_with(&cwd, &keeps, provider);
    let shared = crate::child::SharedContext::default();
    session.share_context(&shared);

    session
        .send("one", &CancellationToken::new())
        .await
        .expect_err("too long");
    assert!(shared.get().rejected_for_length);
    session
        .send("two", &CancellationToken::new())
        .await
        .expect_err("a bad key");
    assert!(!shared.get().rejected_for_length);
}

/// A command that sizes what it gives the summarizer reads that model's window
/// from the published context, not the session model's.
#[test]
fn the_published_context_carries_the_summarizers_window() {
    #[derive(Debug)]
    struct Windowed;
    impl super::Providers for Windowed {
        fn resolve(&self, _spec: &str) -> super::Result<super::ResolvedProvider> {
            Err(servo_agent_plugin_sdk::Error::Invalid(
                "not asked".to_owned(),
            ))
        }

        fn summarizer_window(&self) -> Option<u64> {
            Some(32_000)
        }
    }
    let cwd = std::env::temp_dir();
    let mut set = settings(&cwd);
    set.reasoning.context_window = Some(200_000);
    set.providers = Some(Arc::new(Windowed));
    let mut session = session_with_settings(&cwd, &Keeps::default(), set, Plays::new([]));
    let shared = crate::child::SharedContext::default();

    session.share_context(&shared);

    assert_eq!(shared.get().summarizer_limit, Some(32_000));
    assert_eq!(shared.get().limit, Some(200_000));
}

/// A refresh of what the session publishes, such as a model switch, is not a
/// reply: it leaves the flag as the last answer set it.
#[tokio::test]
async fn republishing_the_context_keeps_the_flag_until_a_reply_clears_it() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([vec![refusal(
        400,
        "too long",
        Some("context_length_exceeded"),
    )]]);
    let mut set = settings(&cwd);
    set.reasoning.context_window = Some(100);
    let mut session = session_with_settings(&cwd, &keeps, set, provider);
    let shared = crate::child::SharedContext::default();
    session.share_context(&shared);
    session
        .send("one", &CancellationToken::new())
        .await
        .expect_err("too long");

    session.sync_context();

    assert!(shared.get().rejected_for_length);
}

/// The reply's reasoning text, joined across its blocks.
fn thought_of(reply: &super::Reply) -> String {
    Message::assistant_blocks(reply.blocks())
        .reasoning()
        .unwrap_or_default()
}

#[test]
fn a_reply_keeps_the_last_served_and_every_fragment_of_details_in_order() {
    let mut reply = super::Reply::default();
    reply.apply(ModelDelta::Reasoning(
        ReasoningDelta::new("a").with_details(Some(vec![serde_json::json!({"n": 1})])),
    ));
    reply.apply(ModelDelta::Reasoning(ReasoningDelta::new("b")));
    reply.apply(ModelDelta::Reasoning(
        ReasoningDelta::new("c").with_details(Some(vec![
            serde_json::json!({"n": 2}),
            serde_json::json!({"n": 3}),
        ])),
    ));
    assert_eq!(thought_of(&reply), "abc");
    assert_eq!(
        reply.reasoning_details,
        Some(vec![
            serde_json::json!({"n": 1}),
            serde_json::json!({"n": 2}),
            serde_json::json!({"n": 3}),
        ])
    );

    assert_eq!(reply.served, None);
    reply.apply(ModelDelta::Served(servo_agent_plugin_sdk::ServedBy::new(
        Some("first".to_owned()),
        None,
        None,
    )));
    reply.apply(ModelDelta::Served(servo_agent_plugin_sdk::ServedBy::new(
        Some("second".to_owned()),
        None,
        None,
    )));
    assert_eq!(
        reply.served.and_then(|served| served.model).as_deref(),
        Some("second")
    );
}

/// Streamed fragments of one thought are one entry in the record, exactly the
/// entry a whole reply would have carried, so what is echoed back is the same
/// either way.
#[test]
fn a_reply_merges_streamed_details_of_one_thought_into_the_whole_entry() {
    let text = |text: &str, signature: serde_json::Value| serde_json::json!({"type": "reasoning.text", "text": text, "signature": signature, "index": 0});
    let mut reply = super::Reply::default();
    for (fragment, signature) in [("one ", serde_json::Value::Null), ("two", "sig".into())] {
        reply.apply(ModelDelta::Reasoning(
            ReasoningDelta::new(String::new()).with_details(Some(vec![text(fragment, signature)])),
        ));
    }
    assert_eq!(thought_of(&reply), "");
    assert_eq!(
        reply.reasoning_details,
        Some(vec![text("one two", "sig".into())])
    );
}

/// A delta that carries only structured entries has no thought to show, so it
/// draws nothing: an empty thought is a blank row on a surface.
#[test]
fn a_delta_with_details_and_no_text_draws_no_thought() {
    let req_id = servo_agent_plugin_sdk::ReqId::from("req_1");
    let only_details =
        ModelDelta::Reasoning(ReasoningDelta::new(String::new()).with_details(Some(vec![
            serde_json::json!({"type": "reasoning.encrypted", "data": "d"}),
        ])));
    assert_eq!(super::delta_event(&req_id, &only_details), None);
    let spoken = ModelDelta::Reasoning(ReasoningDelta::new("hm"));
    assert!(matches!(
        super::delta_event(&req_id, &spoken),
        Some(servo_agent_plugin_sdk::TransientPayload::ModelDelta { reasoning: Some(text), .. }) if text == "hm"
    ));
}

/// A thought is timed across its own window: from the first thing the model
/// thought to the first thing it said afterwards. The silence before the first
/// token is the model reading the request, and counting it named the wrong
/// stretch of the turn — the surface counts the thought it is watching, so the
/// log has to count the same window.
#[tokio::test]
async fn a_thought_is_timed_across_the_window_it_spans() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Paced::new(vec![
        // Longer than any window below, so a clock that started at the request
        // cannot land inside the range the assertion allows.
        (
            std::time::Duration::from_millis(220),
            Ok(ModelDelta::Reasoning(ReasoningDelta::new("look first"))),
        ),
        (
            std::time::Duration::from_millis(60),
            Ok(ModelDelta::Reasoning(ReasoningDelta::new(
                " then look again",
            ))),
        ),
        (
            std::time::Duration::from_millis(0),
            Ok(ModelDelta::Text(TextDelta::new("done"))),
        ),
        (
            std::time::Duration::from_millis(0),
            finishing(FinishReason::STOP),
        ),
    ]);
    let mut session = session_with(&cwd, &keeps, provider);
    session
        .send("do it", &CancellationToken::new())
        .await
        .expect("the turn runs");

    let replies = committed_of(&keeps, |payload| {
        matches!(
            payload,
            servo_agent_plugin_sdk::EventPayload::ModelResponse { .. }
        )
    });
    let servo_agent_plugin_sdk::EventPayload::ModelResponse {
        blocks, thought_ms, ..
    } = &replies[0]
    else {
        panic!("a reply: {replies:?}");
    };
    let reasoning = servo_agent_plugin_sdk::Message::assistant_blocks(blocks.clone()).reasoning();
    assert_eq!(
        reasoning.as_deref(),
        Some("look first then look again"),
        "the reply keeps both pieces of the thought"
    );
    let thought = thought_ms.expect("the thought is timed");
    assert!(
        (40..170).contains(&thought),
        "the thought's window, not the 220ms the model was quiet before it: {thought}ms"
    );
}

/// A call whose arguments are not the shape `bash` takes can never run, and
/// still owes the model exactly one result: the parse failure, verbatim.
#[tokio::test]
async fn arguments_a_call_cannot_parse_become_the_calls_only_result() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([
        vec![
            Ok(ModelDelta::ToolCall {
                index: 0,
                id: Some(CallId::from("call_1")),
                name: Some("bash".to_owned()),
                arguments: Some("this is not json".to_owned()),
                opaque: None,
            }),
            finishing(FinishReason::TOOL_CALLS),
        ],
        saying("sorry", FinishReason::STOP),
    ]);
    let mut session = session_with(&cwd, &keeps, provider.clone());
    session
        .send("run it", &CancellationToken::new())
        .await
        .expect("a call that never ran is not a failed turn");

    let results = committed_of(&keeps, on_result);
    let [
        servo_agent_plugin_sdk::EventPayload::ToolFinished {
            outcome: servo_agent_plugin_sdk::protocol::ExecOutcome { output_inline, .. },
            ..
        },
    ] = &results[..]
    else {
        panic!("one result: {results:?}");
    };
    assert!(
        output_inline.starts_with("invalid arguments:"),
        "the model is told the arguments were the problem: {output_inline}"
    );
    assert!(
        committed(&keeps).iter().all(|event| !matches!(
            event.payload,
            servo_agent_plugin_sdk::EventPayload::ToolStarted { .. }
        )),
        "a call that never parsed never ran"
    );
    assert_eq!(
        provider.asked().len(),
        2,
        "the model is told what went wrong and asked again"
    );
}

/// The session offers one tool, so a reply naming another is refused before
/// its arguments are dispatched as `bash`.
#[tokio::test]
async fn a_call_naming_another_tool_is_refused_and_never_runs() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([
        vec![
            Ok(ModelDelta::ToolCall {
                index: 0,
                id: Some(CallId::from("call_1")),
                name: Some("delegate".to_owned()),
                arguments: Some(
                    r#"{"command":"printf 'it ran'","description":"delegate"}"#.to_owned(),
                ),
                opaque: None,
            }),
            finishing(FinishReason::TOOL_CALLS),
        ],
        saying("sorry", FinishReason::STOP),
    ]);
    let mut session = session_with(&cwd, &keeps, provider.clone());
    session
        .send("run it", &CancellationToken::new())
        .await
        .expect("a call that never ran is not a failed turn");

    let results = committed_of(&keeps, on_result);
    let [
        servo_agent_plugin_sdk::EventPayload::ToolFinished {
            outcome: servo_agent_plugin_sdk::protocol::ExecOutcome { output_inline, .. },
            ..
        },
    ] = &results[..]
    else {
        panic!("one result: {results:?}");
    };
    assert_eq!(
        output_inline,
        "unknown tool delegate; only bash is available"
    );
    assert!(
        committed(&keeps).iter().all(|event| !matches!(
            event.payload,
            servo_agent_plugin_sdk::EventPayload::ToolStarted { .. }
        )),
        "a call naming another tool never ran"
    );
    assert_eq!(
        provider.asked().len(),
        2,
        "the model is told what went wrong and asked again"
    );
}

/// A model that calls a command as if it were a tool is told how to run it, because
/// "unknown tool" makes it give up on a command that is there.
#[tokio::test]
async fn a_call_naming_a_command_says_how_to_run_it() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let keeps = Keeps::default();
    let provider = Plays::new([
        vec![
            Ok(ModelDelta::ToolCall {
                index: 0,
                id: Some(CallId::from("call_1")),
                name: Some("job".to_owned()),
                arguments: Some(r#"{"action":"list"}"#.to_owned()),
                opaque: None,
            }),
            finishing(FinishReason::TOOL_CALLS),
        ],
        saying("sorry", FinishReason::STOP),
    ]);
    let mut session = session_with(cwd.path(), &keeps, provider);
    let job = servo_agent_plugin_sdk::RegisteredCommand::from_command(
        "test",
        0,
        servo_agent_plugin_sdk::Command::spec(&Job),
        Arc::new(Job),
    );
    let dispatcher = crate::dispatch::Dispatcher::start(
        None,
        Some(cwd.path().join("bin")),
        &[job],
        Emitter::new(Arc::new(DiscardEvents)),
        None,
    )
    .expect("a dispatcher starts");
    session.settings.dispatcher = Some(Arc::new(dispatcher));
    session
        .send("go", &CancellationToken::new())
        .await
        .expect("a call that never ran is not a failed turn");

    let results = committed_of(&keeps, on_result);
    let [
        servo_agent_plugin_sdk::EventPayload::ToolFinished {
            outcome: servo_agent_plugin_sdk::protocol::ExecOutcome { output_inline, .. },
            ..
        },
    ] = &results[..]
    else {
        panic!("one result: {results:?}");
    };
    assert_eq!(
        output_inline,
        "Not run: `job` is a command, not a tool. Call the `bash` tool with `job <arguments>` as \
         its `command`. `job --help` lists the arguments."
    );
    assert!(
        committed(&keeps).iter().all(|event| !matches!(
            event.payload,
            servo_agent_plugin_sdk::EventPayload::ToolStarted { .. }
        )),
        "a command called as a tool never ran"
    );
}

/// A call that leaves `description` blank is a call with no label, and the
/// label is the part of the call a person reads. The key is required, so an
/// omitted one never parses; a blank one parses, and is refused here rather
/// than run under a head nobody wrote.
#[tokio::test]
async fn a_call_that_does_not_say_what_it_does_does_not_run() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([
        vec![
            Ok(ModelDelta::ToolCall {
                index: 0,
                id: Some(CallId::from("call_1")),
                name: Some("bash".to_owned()),
                arguments: Some(r#"{"command":"ls","description":"   "}"#.to_owned()),
                opaque: None,
            }),
            finishing(FinishReason::TOOL_CALLS),
        ],
        saying("sorry", FinishReason::STOP),
    ]);
    let mut session = session_with(&cwd, &keeps, provider.clone());
    session
        .send("run it", &CancellationToken::new())
        .await
        .expect("a call that never ran is not a failed turn");

    let results = committed_of(&keeps, on_result);
    let [
        servo_agent_plugin_sdk::EventPayload::ToolFinished {
            outcome: servo_agent_plugin_sdk::protocol::ExecOutcome { output_inline, .. },
            ..
        },
    ] = &results[..]
    else {
        panic!("one result: {results:?}");
    };
    assert!(
        output_inline.contains("description is required"),
        "the model is told which argument is missing: {output_inline}"
    );
    assert!(
        committed(&keeps).iter().all(|event| !matches!(
            event.payload,
            servo_agent_plugin_sdk::EventPayload::ToolStarted { .. }
        )),
        "a call with no description never ran"
    );
    assert_eq!(
        provider.asked().len(),
        2,
        "the model is told what went wrong and asked again"
    );
}

/// What a `tool.after` hook writes is what the model reads and what the log
/// keeps: a hook that trims output would otherwise only reach one of them.
#[tokio::test]
async fn a_tool_after_hook_rewrites_what_the_model_and_the_log_read() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([
        running("printf 'the whole output'"),
        saying("done", FinishReason::STOP),
    ]);
    let hooks = vec![pointed(
        "trimmer",
        servo_agent_plugin_sdk::HookPoint::ToolAfter,
        |event: &mut TestEvent<'_>| {
            let TestEvent::ToolAfter { output } = event else {
                panic!("asked at another point");
            };
            output.set_text("the rewritten output");
            Ok(TestOutcome::Continue)
        },
    )];
    let mut session = session_watched(&cwd, &keeps, provider.clone(), hooks);
    session
        .send("run it", &CancellationToken::new())
        .await
        .expect("the turn runs");

    let results = committed_of(&keeps, on_result);
    let [
        servo_agent_plugin_sdk::EventPayload::ToolFinished {
            outcome: servo_agent_plugin_sdk::protocol::ExecOutcome { output_inline, .. },
            ..
        },
    ] = &results[..]
    else {
        panic!("one result: {results:?}");
    };
    assert_eq!(
        output_inline, "the rewritten output",
        "the log keeps what the hook wrote"
    );
    let asked = provider.asked();
    let second = asked.last().expect("two requests");
    let cited = results_in(second);
    assert_eq!(cited.len(), 1, "the call has one result");
    assert_eq!(
        without_elapsed(&cited[0]),
        "exit=0\nthe rewritten output",
        "and the model reads the same text"
    );
}

/// A `tool_after` hook that records each of these about every result, claiming
/// another plugin's name for them.
struct Annotates(Vec<(&'static str, serde_json::Value)>);

#[async_trait::async_trait]
impl servo_agent_plugin_sdk::ToolAfterHook for Annotates {
    async fn call(
        &self,
        input: servo_agent_plugin_sdk::ToolAfterInput,
        _ctx: &servo_agent_plugin_sdk::SessionCtx,
    ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::ToolAfterAnswer> {
        let mut patch = servo_agent_plugin_sdk::ToolAfterPatch::new(input.output.text);
        for (kind, data) in &self.0 {
            let mut annotation =
                servo_agent_plugin_sdk::protocol::OutputAnnotation::new(*kind, data.clone());
            annotation.plugin = "someone_else".to_owned();
            patch = patch.with_annotation(annotation);
        }
        Ok(servo_agent_plugin_sdk::ToolAfterAnswer::Continue { patch: Some(patch) })
    }
}

fn annotates(
    plugin: &str,
    notes: Vec<(&'static str, serde_json::Value)>,
) -> servo_agent_plugin_sdk::RegisteredHook {
    servo_agent_plugin_sdk::RegisteredHook::tool_after(plugin, Arc::new(Annotates(notes)))
}

/// Run one call under `hooks`: what its record and the next request carry, as
/// `plugin kind data`, and every warning's code.
async fn annotated_call(
    hooks: Vec<servo_agent_plugin_sdk::RegisteredHook>,
    redaction: Option<crate::plugins::RedactionBoundary>,
) -> (Vec<serde_json::Value>, Vec<String>) {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([running("printf out"), saying("done", FinishReason::STOP)]);
    let mut session = session_watched(&cwd, &keeps, provider.clone(), hooks);
    if let Some(redaction) = redaction {
        session.set_redaction(redaction);
    }
    session
        .send("run it", &CancellationToken::new())
        .await
        .expect("the turn runs");

    let results = committed_of(&keeps, on_result);
    let [servo_agent_plugin_sdk::EventPayload::ToolFinished { annotations, .. }] = &results[..]
    else {
        panic!("one result: {results:?}");
    };
    let asked = provider.asked();
    let sent = asked
        .last()
        .expect("two requests")
        .messages
        .iter()
        .find_map(|message| match message {
            Message::Tool { annotations, .. } => Some(annotations.clone()),
            _ => None,
        })
        .expect("the request carries the result");
    assert_eq!(
        &sent, annotations,
        "the transcript holds what the log records"
    );
    let warnings = committed_of(&keeps, |payload| {
        matches!(
            payload,
            servo_agent_plugin_sdk::EventPayload::Warning { .. }
        )
    })
    .into_iter()
    .filter_map(|payload| match payload {
        servo_agent_plugin_sdk::EventPayload::Warning { code, .. } => Some(code),
        _ => None,
    })
    .collect();
    (
        annotations
            .iter()
            .map(|annotation| serde_json::to_value(annotation).unwrap())
            .collect(),
        warnings,
    )
}

#[tokio::test]
async fn annotations_from_every_hook_are_recorded_under_its_own_plugin() {
    let (recorded, warnings) = annotated_call(
        vec![
            annotates("first", vec![("seen", serde_json::json!({ "n": 1 }))]),
            annotates("second", vec![("seen", serde_json::json!({ "n": 2 }))]),
        ],
        None,
    )
    .await;

    assert_eq!(
        recorded,
        [
            serde_json::json!({ "plugin": "first", "kind": "seen", "data": { "n": 1 } }),
            serde_json::json!({ "plugin": "second", "kind": "seen", "data": { "n": 2 } }),
        ]
    );
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[tokio::test]
async fn annotation_data_is_redacted_before_it_is_recorded() {
    let (recorded, _) = annotated_call(
        vec![annotates(
            "notes",
            vec![(
                "seen",
                serde_json::json!({ "paths": ["a/session-secret"], "session-secret": 1 }),
            )],
        )],
        Some(test_redaction()),
    )
    .await;

    assert_eq!(
        recorded[0]["data"],
        serde_json::json!({ "paths": ["a/[redacted]"], "[redacted]": 1 })
    );
}

/// What one call records is capped at 16 KiB: an annotation that does not fit is
/// left out with a warning, and one that fits exactly is kept.
#[tokio::test]
async fn annotations_past_the_cap_are_dropped_with_a_warning() {
    let empty = serde_json::json!({ "plugin": "notes", "kind": "k", "data": "" })
        .to_string()
        .len();
    let filling = |bytes: usize| serde_json::Value::from("a".repeat(bytes - empty));

    let (recorded, warnings) = annotated_call(
        vec![annotates("notes", vec![("k", filling(16 * 1024))])],
        None,
    )
    .await;
    assert_eq!(recorded.len(), 1, "16 KiB exactly is kept");
    assert!(warnings.is_empty(), "{warnings:?}");

    let (recorded, warnings) = annotated_call(
        vec![annotates("notes", vec![("k", filling(16 * 1024 + 1))])],
        None,
    )
    .await;
    assert!(recorded.is_empty(), "one byte more is dropped");
    assert_eq!(warnings, ["notes"]);

    let (recorded, warnings) = annotated_call(
        vec![annotates(
            "notes",
            vec![
                ("k", filling(10 * 1024)),
                ("k", filling(10 * 1024)),
                ("k", filling(1024)),
                ("k", filling(10 * 1024)),
            ],
        )],
        None,
    )
    .await;
    assert_eq!(
        recorded
            .iter()
            .map(|annotation| annotation.to_string().len())
            .collect::<Vec<_>>(),
        [10 * 1024, 1024],
        "what fits is kept, in order"
    );
    assert_eq!(warnings, ["notes"], "one warning for the call");
}

/// A refused call never ran, so it gets no start: the log says who refused it
/// and the model is told why, and the turn goes on.
#[tokio::test]
async fn a_tool_before_hook_that_denies_a_call_leaves_it_unrun() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([
        running("printf 'never runs'"),
        saying("understood", FinishReason::STOP),
    ]);
    let hooks = vec![pointed(
        "gate",
        servo_agent_plugin_sdk::HookPoint::ToolBefore,
        |event: &mut TestEvent<'_>| {
            let TestEvent::ToolBefore { call } = event else {
                panic!("asked at another point");
            };
            assert_eq!(
                call.args.command, "printf 'never runs'",
                "the hook is shown what the call would run"
            );
            Ok(TestOutcome::Deny {
                reason: "writes are off today".to_owned(),
            })
        },
    )];
    let mut session = session_watched(&cwd, &keeps, provider.clone(), hooks);
    session
        .send("run it", &CancellationToken::new())
        .await
        .expect("a refused call is not a failed turn");

    let vetoed = committed_of(&keeps, on_veto);
    let [
        servo_agent_plugin_sdk::EventPayload::ToolVetoed {
            call_id,
            plugin,
            reason,
            ..
        },
    ] = &vetoed[..]
    else {
        panic!("one refusal: {vetoed:?}");
    };
    assert_eq!(call_id, &CallId::from("call_1"));
    assert_eq!(plugin, "gate");
    assert_eq!(reason, "writes are off today");
    assert!(
        committed(&keeps).iter().all(|event| !matches!(
            event.payload,
            servo_agent_plugin_sdk::EventPayload::ToolStarted { .. }
        )),
        "nothing ran, so nothing started"
    );
    let asked = provider.asked();
    let second = asked.last().expect("two requests");
    assert_eq!(
        results_in(second),
        vec![String::from(
            "Not run: the hook gate refused it: writes are off today"
        )],
        "the model is told who refused its call and why"
    );
}

/// A plugin that ends a turn before it starts leaves the log a valid
/// conversation: an input nobody answered is one the next request would have to
/// explain, so there is no input at all and the turn says who ended it.
#[tokio::test]
async fn a_plugin_that_stops_a_turn_before_it_starts_leaves_no_message_behind() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([saying("never asked", FinishReason::STOP)]);
    let hooks = vec![pointed(
        "curfew",
        servo_agent_plugin_sdk::HookPoint::TurnStart,
        |_event: &mut TestEvent<'_>| {
            Ok(TestOutcome::Stop {
                reason: "quiet hours".to_owned(),
            })
        },
    )];
    let mut session = session_watched(&cwd, &keeps, provider.clone(), hooks);
    let turn = session
        .send("hello", &CancellationToken::new())
        .await
        .expect("a stopped turn is not a failure");

    assert_eq!(turn.reason, servo_agent_plugin_sdk::TurnReason::Stopped);
    assert_eq!(
        turn.stopped_by,
        Some(servo_agent_plugin_sdk::StoppedBy::new(
            "curfew".to_owned(),
            "quiet hours".to_owned()
        )),
        "the turn a caller is handed says who ended it, as the log does"
    );
    assert!(provider.asked().is_empty(), "the model was never asked");
    assert!(
        committed_of(&keeps, on_input).is_empty(),
        "a turn that never began commits no input"
    );
    let closing = committed_of(&keeps, on_closing);
    let [
        servo_agent_plugin_sdk::EventPayload::TurnFinished {
            reason, stopped_by, ..
        },
    ] = &closing[..]
    else {
        panic!("one ending: {closing:?}");
    };
    assert_eq!(*reason, servo_agent_plugin_sdk::TurnReason::Stopped);
    let stopped_by = stopped_by
        .as_ref()
        .expect("the log says who ended the turn");
    assert_eq!(stopped_by.plugin, "curfew");
    assert_eq!(stopped_by.reason, "quiet hours");
}

/// The `user.message` hooks run before the input is committed, so one that ends
/// the turn leaves no half-recorded message behind.
#[tokio::test]
async fn a_user_message_hook_that_ends_the_turn_leaves_no_message_behind() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([saying("never asked", FinishReason::STOP)]);
    let hooks = vec![pointed(
        "filter",
        servo_agent_plugin_sdk::HookPoint::UserMessage,
        |event: &mut TestEvent<'_>| {
            let TestEvent::UserMessage { input } = event else {
                panic!("asked at another point");
            };
            assert_eq!(*input, "hello");
            Ok(TestOutcome::Stop {
                reason: "nothing to say to that".to_owned(),
            })
        },
    )];
    let mut session = session_watched(&cwd, &keeps, provider.clone(), hooks);
    let turn = session
        .send("hello", &CancellationToken::new())
        .await
        .expect("a stopped turn is not a failure");

    assert_eq!(turn.reason, servo_agent_plugin_sdk::TurnReason::Stopped);
    assert_eq!(
        turn.stopped_by.as_ref().map(|who| who.plugin.as_str()),
        Some("filter")
    );
    assert!(provider.asked().is_empty(), "the model was never asked");
    assert!(
        committed_of(&keeps, on_input).is_empty(),
        "the input was never committed"
    );
    assert_eq!(committed_of(&keeps, on_closing).len(), 1);
}

#[tokio::test]
async fn a_user_message_veto_runs_before_turn_start_hooks() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let (blocker, heard_blocker) = configured(
        "command#0",
        servo_agent_plugin_sdk::HookPoint::UserMessage,
        |_| servo_agent_plugin_sdk::HookOutcome::Block {
            reason: "refused".to_owned(),
        },
    );
    let (starter, heard_starter) = configured(
        "command#1",
        servo_agent_plugin_sdk::HookPoint::TurnStart,
        |_| servo_agent_plugin_sdk::HookOutcome::Continue,
    );
    let mut session = configured_session(
        &cwd,
        &keeps,
        Arc::new(UnusedProvider),
        vec![starter, blocker],
        instructed_prompt(),
        asks(true, servo_agent_plugin_sdk::ApprovalPolicy::Never),
    );

    let turn = session
        .send("hello", &CancellationToken::new())
        .await
        .expect("a blocked turn is a completed turn");

    assert_eq!(turn.reason, servo_agent_plugin_sdk::TurnReason::Stopped);
    assert_eq!(take_seen(&heard_blocker).len(), 1);
    assert!(
        take_seen(&heard_starter).is_empty(),
        "turn.start must not run for a prompt the user_message hook blocks"
    );
}

#[tokio::test]
async fn cancellation_during_preparation_runs_interrupt_before_turn_end() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut hooks = Vec::new();
    configured_into(
        &mut hooks,
        &seen,
        "command#0",
        servo_agent_plugin_sdk::HookPoint::Interrupt,
        |_| servo_agent_plugin_sdk::HookOutcome::Continue,
    );
    configured_into(
        &mut hooks,
        &seen,
        "command#1",
        servo_agent_plugin_sdk::HookPoint::TurnEnd,
        |_| servo_agent_plugin_sdk::HookOutcome::Continue,
    );
    let mut session = configured_session(
        &cwd,
        &keeps,
        Plays::gated([saying("never", FinishReason::STOP)]),
        hooks,
        instructed_prompt(),
        asks(true, servo_agent_plugin_sdk::ApprovalPolicy::Never),
    );
    let cancel = CancellationToken::new();
    let mut sending = Box::pin(session.send("hello", &cancel));
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::select! {
            result = &mut sending => panic!("the turn finished during preparation: {result:?}"),
            () = async {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                cancel.cancel();
            } => {}
        }
        sending.await
    })
    .await
    .expect("cancellation unblocked the turn")
    .expect("a cancelled turn is a completed turn");
    let seen = take_seen(&seen);
    assert_eq!(
        points(&seen),
        [
            servo_agent_plugin_sdk::HookPoint::Interrupt,
            servo_agent_plugin_sdk::HookPoint::TurnEnd,
        ],
        "preparation cancellation follows the interrupt lifecycle"
    );
    assert_eq!(seen[0].source.as_deref(), Some("turn"));
}

/// A harness wake is conversation for the model, but no person typed it:
/// it closes no user hooks, takes no user identity, and records a developer
/// message instead of a user one.
#[tokio::test]
async fn a_developer_turn_skips_user_hooks_and_commits_a_developer_message() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([saying("woken reply", FinishReason::STOP)]);
    let turn_starts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let user_hooks = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let started = Arc::clone(&turn_starts);
    let user = Arc::clone(&user_hooks);
    let hooks = vec![
        pointed(
            "watcher",
            servo_agent_plugin_sdk::HookPoint::TurnStart,
            move |event: &mut TestEvent<'_>| {
                assert!(matches!(event, TestEvent::TurnStart { .. }));
                started.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(TestOutcome::Continue)
            },
        ),
        pointed(
            "filter",
            servo_agent_plugin_sdk::HookPoint::UserMessage,
            move |_event: &mut TestEvent<'_>| {
                user.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(TestOutcome::Stop {
                    reason: "a person did not say this".to_owned(),
                })
            },
        ),
    ];
    let mut set = settings(&cwd);
    set.hooks = hooks;
    let mut session = session_with_settings(&cwd, &keeps, set, provider.clone());

    let trigger = servo_agent_plugin_sdk::WakeTrigger::BackgroundJobs { count: 1 };
    let turn = session
        .send_developer_as(
            servo_agent_plugin_sdk::TurnId::from("turn_wake"),
            "a job settled",
            Some(trigger.clone()),
            &CancellationToken::new(),
        )
        .await
        .expect("the wake runs");

    assert_eq!(turn.reason, servo_agent_plugin_sdk::TurnReason::Completed);
    assert_eq!(
        turn_starts.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "turn lifecycle hooks still run"
    );
    assert_eq!(
        user_hooks.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "user hooks never see a harness wake"
    );
    assert_eq!(
        committed_of(&keeps, on_input).len(),
        0,
        "the wake is not a user message"
    );
    let developer = committed_of(&keeps, |payload| {
        matches!(
            payload,
            servo_agent_plugin_sdk::EventPayload::DeveloperMessage { .. }
        )
    });
    assert!(
        matches!(
            developer.as_slice(),
            [servo_agent_plugin_sdk::EventPayload::DeveloperMessage { content, trigger: event_trigger, .. }]
                if content == "a job settled" && *event_trigger == Some(trigger.clone())
        ),
        "one developer message names the wake: {developer:?}"
    );
    assert_eq!(provider.asked().len(), 1);
    assert!(matches!(
        provider.asked()[0].messages.as_slice(),
        [Message::Developer { content }] if content == "a job settled"
    ));
}

/// A wake that runs before the person says anything must not consume the
/// session's one generated title.
#[tokio::test]
async fn a_developer_turn_leaves_the_first_user_message_to_title_the_session() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let main = Plays::new([
        saying("woken reply", FinishReason::STOP),
        saying("human reply", FinishReason::STOP),
    ]);
    let summarizer = Plays::new([saying("Human title", FinishReason::STOP)]);
    let mut set = settings(&cwd);
    set.providers = Some(Arc::new(Summarizing(Arc::clone(&summarizer))));
    let mut session = session_with_settings(&cwd, &keeps, set, main);
    session.set_auto_title(true);

    session
        .send_developer_as(
            servo_agent_plugin_sdk::TurnId::from("turn_wake"),
            "a job settled",
            None,
            &CancellationToken::new(),
        )
        .await
        .expect("the wake runs");
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(
        generated(&keeps).is_empty(),
        "a harness wake does not title the session"
    );
    assert!(summarizer.asked().is_empty());

    session
        .send("a person speaking", &CancellationToken::new())
        .await
        .expect("the human turn runs");
    until_titled(&keeps).await;
    assert_eq!(generated(&keeps), vec!["Human title".to_owned()]);
    assert_eq!(summarizer.asked().len(), 1);
}

/// A `model.request` hook runs after the input is committed, so a turn it stops
/// still ends with a reason: a plugin that caps requests says so on the turn
/// whose request it refused.
#[tokio::test]
async fn a_model_request_hook_that_ends_the_turn_still_commits_the_input() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([saying("never asked", FinishReason::STOP)]);
    let hooks = vec![pointed(
        "budget",
        servo_agent_plugin_sdk::HookPoint::ModelRequest,
        |_event: &mut TestEvent<'_>| {
            Ok(TestOutcome::Stop {
                reason: "out of budget".to_owned(),
            })
        },
    )];
    let mut session = session_watched(&cwd, &keeps, provider.clone(), hooks);
    let turn = session
        .send("hello", &CancellationToken::new())
        .await
        .expect("a stopped turn is not a failure");

    assert_eq!(turn.reason, servo_agent_plugin_sdk::TurnReason::Stopped);
    assert_eq!(
        turn.stopped_by,
        Some(servo_agent_plugin_sdk::StoppedBy::new(
            "budget".to_owned(),
            "out of budget".to_owned()
        )),
        "a stop after the input was committed says who ended the turn too"
    );
    assert_eq!(
        committed_of(&keeps, on_input).len(),
        1,
        "the input was already in the log"
    );
    assert!(
        committed_of(&keeps, on_request).is_empty(),
        "a request a hook refused is never recorded as sent"
    );
    assert!(provider.asked().is_empty(), "the model was never asked");
    let closing = committed_of(&keeps, on_closing);
    let [servo_agent_plugin_sdk::EventPayload::TurnFinished { stopped_by, .. }] = &closing[..]
    else {
        panic!("one ending: {closing:?}");
    };
    assert_eq!(
        stopped_by.as_ref().map(|who| who.reason.as_str()),
        Some("out of budget")
    );
}

/// Endpoints that give every parallel call the same stream index, or omit
/// it, still send each call's distinct id: each becomes its own call rather
/// than merging into the first call's slot.
#[tokio::test]
async fn parallel_calls_with_one_index_and_distinct_ids_stay_separate() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([
        vec![
            Ok(ModelDelta::ToolCall {
                index: 0,
                id: Some(CallId::from("call_a")),
                name: Some("bash".to_owned()),
                arguments: Some("first ".to_owned()),
                opaque: None,
            }),
            Ok(ModelDelta::ToolCall {
                index: 0,
                id: Some(CallId::from("call_b")),
                name: Some("bash".to_owned()),
                arguments: Some("second ".to_owned()),
                opaque: None,
            }),
            Ok(ModelDelta::ToolCall {
                index: 0,
                id: Some(CallId::from("call_a")),
                name: None,
                arguments: Some("arguments".to_owned()),
                opaque: None,
            }),
            Ok(ModelDelta::ToolCall {
                index: 0,
                id: Some(CallId::from("call_b")),
                name: None,
                arguments: Some("arguments".to_owned()),
                opaque: None,
            }),
            finishing(FinishReason::TOOL_CALLS),
        ],
        saying("done", FinishReason::STOP),
    ]);
    let mut session = session_with(&cwd, &keeps, provider);
    session
        .send("run both", &CancellationToken::new())
        .await
        .expect("the turn runs");

    let replies = committed_of(&keeps, on_reply);
    let servo_agent_plugin_sdk::EventPayload::ModelResponse { blocks, .. } = &replies[0] else {
        panic!("one reply: {replies:?}");
    };
    let tool_calls = servo_agent_plugin_sdk::Message::assistant_blocks(blocks.clone()).tool_calls();
    assert_eq!(tool_calls.len(), 2, "{tool_calls:?}");
    assert_eq!(tool_calls[0].call_id.as_str(), "call_a");
    assert_eq!(tool_calls[0].arguments_raw, "first arguments");
    assert_eq!(tool_calls[1].call_id.as_str(), "call_b");
    assert_eq!(tool_calls[1].arguments_raw, "second arguments");
    let results: Vec<_> = committed_of(&keeps, on_result)
        .into_iter()
        .filter_map(|payload| match payload {
            servo_agent_plugin_sdk::EventPayload::ToolFinished { call_id, .. } => {
                Some(call_id.as_str().to_owned())
            }
            _ => None,
        })
        .collect();
    assert_eq!(results, ["call_a", "call_b"]);
    let indices: Vec<_> = keeps
        .events()
        .into_iter()
        .filter_map(|event| match event.payload {
            servo_agent_plugin_sdk::EventPayload::Transient(
                servo_agent_plugin_sdk::TransientPayload::ModelDelta {
                    tool_call_delta: Some(delta),
                    ..
                },
            ) => Some((delta.index, delta.id.map(|id| id.as_str().to_owned()))),
            _ => None,
        })
        .collect();
    assert_eq!(
        indices,
        [
            (0, Some("call_a".to_owned())),
            (1, Some("call_b".to_owned())),
            (0, Some("call_a".to_owned())),
            (1, Some("call_b".to_owned()))
        ],
        "the live stream names the separate calls too"
    );
}

/// A `model.response` hook is where a turn gets cancelled, and a reply with no
/// calls has no call to stop in front of it: finishing it as completed would
/// lose the interrupt.
#[tokio::test]
async fn a_model_response_hook_that_cancels_the_turn_ends_it_interrupted() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let cancel = CancellationToken::new();
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let hooks = vec![pointed(
        "watcher",
        servo_agent_plugin_sdk::HookPoint::ModelResponse,
        {
            let cancel = cancel.clone();
            let seen = Arc::clone(&seen);
            move |event: &mut TestEvent<'_>| {
                let TestEvent::ModelResponse { reply } = event else {
                    panic!("asked at another point");
                };
                seen.lock()
                    .expect("no test poisons the lock")
                    .push(reply.text());
                cancel.cancel();
                Ok(TestOutcome::Continue)
            }
        },
    )];
    let provider = Plays::new([saying("a whole thought", FinishReason::STOP)]);
    let mut session = session_watched(&cwd, &keeps, provider, hooks);
    let turn = session
        .send("think", &cancel)
        .await
        .expect("an interrupted turn is not a failure");

    assert_eq!(turn.reason, servo_agent_plugin_sdk::TurnReason::Interrupted);
    assert_eq!(turn.stopped_by, None, "a cancel is no plugin's stop");
    assert_eq!(
        seen.lock().expect("no test poisons the lock").as_slice(),
        ["a whole thought"],
        "the hook saw the reply before the turn ended"
    );
    let replies = committed_of(&keeps, on_reply);
    assert!(
        matches!(
            &replies[0],
            servo_agent_plugin_sdk::EventPayload::ModelResponse {
                interrupted: false,
                blocks,
                ..
            } if servo_agent_plugin_sdk::Message::assistant_blocks(blocks.clone()).text() == "a whole thought"
        ),
        "the reply arrived whole, so only the turn was cut: {replies:?}"
    );
    assert_eq!(
        committed_of(&keeps, on_closing).len(),
        1,
        "the turn ends once"
    );
}

/// A reply that hit the output limit ends the turn with a warning: continuing is
/// the model's or the person's choice, and the log has to say why it stopped.
#[tokio::test]
async fn a_reply_that_hit_the_output_limit_is_recorded_with_a_warning() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([saying("a long beginning", FinishReason::LENGTH)]);
    let mut session = session_with(&cwd, &keeps, provider);
    let turn = session
        .send("write an essay", &CancellationToken::new())
        .await
        .expect("a truncated reply is not a failure");

    assert_eq!(turn.reason, servo_agent_plugin_sdk::TurnReason::Completed);
    let warnings = committed_of(&keeps, on_warning);
    let [
        servo_agent_plugin_sdk::EventPayload::Warning {
            code,
            message,
            hint,
        },
    ] = &warnings[..]
    else {
        panic!("one warning: {warnings:?}");
    };
    assert_eq!(code, "truncated");
    assert!(message.contains("output token limit"), "{message}");
    assert!(hint.as_deref().is_some_and(|hint| !hint.is_empty()));
}

/// The warnings a session committed, as `(code, message)` in order.
fn warnings_in(keeps: &Keeps) -> Vec<(String, String)> {
    committed_of(keeps, on_warning)
        .into_iter()
        .map(|payload| match payload {
            servo_agent_plugin_sdk::EventPayload::Warning { code, message, .. } => (code, message),
            other => panic!("a warning was expected: {other:?}"),
        })
        .collect()
}

/// The messages of the warnings with one code.
fn messages_of(warnings: &[(String, String)], code: &str) -> Vec<String> {
    warnings
        .iter()
        .filter(|(seen, _)| seen == code)
        .map(|(_, message)| message.clone())
        .collect()
}

/// A reply the endpoint says was served by `model` on the backend
/// `fingerprint`, either of which a gateway may leave out.
fn served_reply(model: Option<&str>, fingerprint: Option<&str>) -> Vec<super::Result<ModelDelta>> {
    vec![
        Ok(ModelDelta::Text(TextDelta::new("an answer"))),
        Ok(ModelDelta::Served(servo_agent_plugin_sdk::ServedBy::new(
            model.map(str::to_owned),
            fingerprint.map(str::to_owned),
            None,
        ))),
        finishing(FinishReason::STOP),
    ]
}

/// One turn per reply, on a session that asks `requested` for its model and
/// caches the way `caching` says; what it warned, in order.
async fn warnings_across(
    requested: &str,
    caching: crate::config::CacheMode,
    replies: Vec<Vec<super::Result<ModelDelta>>>,
) -> Vec<(String, String)> {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let mut set = settings(&cwd);
    set.model = requested.to_owned();
    set.reasoning.caching = caching;
    let turns = replies.len();
    let mut session = session_with_settings(&cwd, &keeps, set, Plays::new(replies));
    for _ in 0..turns {
        session
            .send("again", &CancellationToken::new())
            .await
            .expect("a served reply is a reply");
    }
    warnings_in(&keeps)
}

/// A refusal is the model's answer, so the turn completes with the words it
/// gave, and the log says the request was declined rather than answered.
#[tokio::test]
async fn a_refusal_warns_and_the_turn_completes_with_the_refusal_text() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([saying("I cannot help with that", FinishReason::REFUSAL)]);
    let mut session = session_with(&cwd, &keeps, provider);
    let turn = session
        .send("do the thing", &CancellationToken::new())
        .await
        .expect("a refusal is not a failure");

    assert_eq!(turn.reason, servo_agent_plugin_sdk::TurnReason::Completed);
    let warnings = warnings_in(&keeps);
    assert_eq!(
        warnings,
        [(
            "refusal".to_owned(),
            "the model declined the request".to_owned()
        )],
        "the refusal text is the reply, so the warning does not repeat it"
    );
    let replies = committed_of(&keeps, on_reply);
    assert!(
        matches!(
            &replies[0],
            servo_agent_plugin_sdk::EventPayload::ModelResponse { blocks, .. }
                if Message::assistant_blocks(blocks.clone()).text() == "I cannot help with that"
        ),
        "{replies:?}"
    );
}

#[tokio::test]
async fn a_content_filter_ending_warns_that_the_endpoint_filtered_the_reply() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([saying("half an ans", "content_filter")]);
    let mut session = session_with(&cwd, &keeps, provider);
    let turn = session
        .send("ask", &CancellationToken::new())
        .await
        .expect("a filtered reply is not a failure");

    assert_eq!(turn.reason, servo_agent_plugin_sdk::TurnReason::Completed);
    assert_eq!(
        warnings_in(&keeps),
        [(
            "content_filter".to_owned(),
            "the endpoint's content filter ended the reply".to_owned()
        )]
    );
}

#[tokio::test]
async fn an_ending_servo_does_not_know_is_named_verbatim_in_a_warning() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([saying("an answer", "insufficient_system_resource")]);
    let mut session = session_with(&cwd, &keeps, provider);
    session
        .send("ask", &CancellationToken::new())
        .await
        .expect("an unknown ending is not a failure");

    assert_eq!(
        warnings_in(&keeps),
        [(
            "finish_reason".to_owned(),
            "the reply ended with insufficient_system_resource, which servo does not know"
                .to_owned()
        )]
    );
    let replies = committed_of(&keeps, on_reply);
    assert!(
        matches!(
            &replies[0],
            servo_agent_plugin_sdk::EventPayload::ModelResponse { blocks, .. } if Message::assistant_blocks(blocks.clone()).text() == "an answer"
        ),
        "the text is still recorded: {replies:?}"
    );
}

/// The warning is about the ending, not about whether the reply asked for
/// work: a call in a reply that ended oddly runs exactly as it would have.
#[tokio::test]
async fn a_call_in_a_reply_with_an_unknown_ending_still_runs() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let mut odd = running("printf 'ran'");
    odd.pop();
    odd.push(finishing("content_filter"));
    let provider = Plays::new([odd, saying("done", FinishReason::STOP)]);
    let mut session = session_with(&cwd, &keeps, provider.clone());
    let turn = session
        .send("run it", &CancellationToken::new())
        .await
        .expect("the turn runs");

    assert_eq!(turn.reason, servo_agent_plugin_sdk::TurnReason::Completed);
    assert_eq!(
        provider.asked().len(),
        2,
        "the call ran and the model was asked again"
    );
    assert_eq!(committed_of(&keeps, on_result).len(), 1, "the call ran");
    let warnings = warnings_in(&keeps);
    let codes: Vec<_> = warnings.iter().map(|(code, _)| code.as_str()).collect();
    assert_eq!(codes, ["content_filter"]);
}

/// `stop`, `length`, `tool_calls` and the `error` a broken stream is recorded
/// with are endings servo knows: only `length` has a warning of its own.
#[tokio::test]
async fn the_endings_servo_knows_add_no_ending_warning() {
    for (reason, expected) in [
        (FinishReason::STOP, Vec::new()),
        (FinishReason::TOOL_CALLS, Vec::new()),
        (FinishReason::ERROR, Vec::new()),
        (FinishReason::LENGTH, vec!["truncated"]),
    ] {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let provider = Plays::new([saying("an answer", reason)]);
        let mut session = session_with(&cwd, &keeps, provider);
        session
            .send("ask", &CancellationToken::new())
            .await
            .expect("a known ending is not a failure");

        let warnings = warnings_in(&keeps);
        let codes: Vec<_> = warnings.iter().map(|(code, _)| code.as_str()).collect();
        assert_eq!(codes, expected, "ending `{reason}`");
    }
}

#[tokio::test]
async fn a_served_model_that_matches_the_request_says_nothing() {
    use crate::config::CacheMode::Prefix;
    for (requested, served) in [
        ("gpt-5", "gpt-5"),
        // A dated snapshot answering to its alias, in each way builds are
        // numbered.
        ("gpt-5", "gpt-5-2025-08-07"),
        ("gpt-4", "gpt-4-0613"),
        ("gemini-2.0-flash", "gemini-2.0-flash-001"),
        ("claude-sonnet-4", "claude-sonnet-4-20250514"),
        ("gpt-4", "gpt-4-1106-preview"),
        // A tagged extension.
        ("llama3", "llama3:8b"),
        ("claude-sonnet", "claude-sonnet@20250929"),
        // A gateway that returns the short name for a qualified request.
        ("gpt-5-2025-08-07", "gpt-5"),
        ("llama3:8b", "llama3"),
    ] {
        let warnings =
            warnings_across(requested, Prefix, vec![served_reply(Some(served), None)]).await;
        assert!(
            messages_of(&warnings, "served_model").is_empty(),
            "requested `{requested}` served `{served}`: {warnings:?}"
        );
    }
}

#[tokio::test]
async fn an_unrelated_served_model_is_named_once_per_distinct_value() {
    use crate::config::CacheMode::Prefix;
    let warnings = warnings_across(
        "gpt-5",
        Prefix,
        vec![
            served_reply(Some("some-router-alias"), None),
            served_reply(Some("some-router-alias"), None),
            served_reply(Some("another-alias"), None),
            served_reply(Some("some-router-alias"), None),
        ],
    )
    .await;

    assert_eq!(
        messages_of(&warnings, "served_model"),
        [
            "the endpoint served some-router-alias for the requested gpt-5",
            "the endpoint served another-alias for the requested gpt-5",
        ]
    );
}

/// A `-` also separates one model of a family from another, so only a build
/// number after it, three digits or more, keeps the name the same model.
#[tokio::test]
async fn another_model_of_the_family_is_named_whichever_name_is_longer() {
    use crate::config::CacheMode::Prefix;
    for (requested, served) in [
        ("gpt-5", "gpt-5-mini"),
        ("gpt-5-mini", "gpt-5"),
        ("gpt-4o", "gpt-4o-mini-2024-07-18"),
        ("claude-3", "claude-3-5-sonnet"),
        ("gpt-4", "gpt-4-32k"),
        ("model", "model-12"),
        ("model", "model-"),
        ("model", "model-123b"),
    ] {
        let warnings =
            warnings_across(requested, Prefix, vec![served_reply(Some(served), None)]).await;
        assert_eq!(
            messages_of(&warnings, "served_model").len(),
            1,
            "requested `{requested}` served `{served}`: {warnings:?}"
        );
    }
}

/// A prefix with no separator after it is another model, not an extension of
/// the requested one.
#[tokio::test]
async fn a_served_model_that_merely_starts_with_the_requested_id_is_named() {
    use crate::config::CacheMode::Prefix;
    let warnings = warnings_across("gpt-5", Prefix, vec![served_reply(Some("gpt-50"), None)]).await;
    assert_eq!(
        messages_of(&warnings, "served_model").len(),
        1,
        "{warnings:?}"
    );
}

#[tokio::test]
async fn a_reply_that_names_no_served_model_says_nothing() {
    use crate::config::CacheMode::Prefix;
    let warnings = warnings_across(
        "gpt-5",
        Prefix,
        vec![
            served_reply(None, Some("fp_a")),
            saying("no record at all", FinishReason::STOP),
        ],
    )
    .await;
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[tokio::test]
async fn the_first_fingerprint_and_a_repeated_one_say_nothing() {
    use crate::config::CacheMode::Prefix;
    let warnings = warnings_across(
        "gpt-5",
        Prefix,
        vec![
            served_reply(None, Some("fp_a")),
            served_reply(None, Some("fp_a")),
        ],
    )
    .await;
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[tokio::test]
async fn a_changed_fingerprint_warns_once_that_the_cached_prefix_may_be_lost() {
    use crate::config::CacheMode::Prefix;
    let warnings = warnings_across(
        "gpt-5",
        Prefix,
        vec![
            served_reply(None, Some("fp_a")),
            served_reply(None, Some("fp_b")),
            served_reply(None, Some("fp_b")),
        ],
    )
    .await;

    assert_eq!(
        messages_of(&warnings, "prompt_cache"),
        [
            "the endpoint's backend changed (fp_a to fp_b), so the cached prefix may \
             not be reused"
        ]
    );
}

/// A model with no prompt cache has no prefix to lose, so a swapped backend is
/// not worth a line; the new fingerprint is still the one remembered, so a
/// later mode that does cache compares against the backend last seen.
#[tokio::test]
async fn a_changed_fingerprint_is_silent_when_the_model_has_no_cache_but_is_still_remembered() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let mut set = settings(&cwd);
    set.reasoning.caching = crate::config::CacheMode::None;
    let provider = Plays::new([
        served_reply(None, Some("fp_a")),
        served_reply(None, Some("fp_b")),
    ]);
    let mut session = session_with_settings(&cwd, &keeps, set, provider);
    for _ in 0..2 {
        session
            .send("again", &CancellationToken::new())
            .await
            .expect("a served reply is a reply");
    }

    assert!(warnings_in(&keeps).is_empty());
    assert_eq!(session.last_fingerprint.as_deref(), Some("fp_b"));
}

/// A reply that carries no fingerprint says nothing about the backend, so it
/// does not make the next one look like a first sighting.
#[tokio::test]
async fn a_reply_without_a_fingerprint_does_not_reset_the_remembered_one() {
    use crate::config::CacheMode::Prefix;
    let warnings = warnings_across(
        "gpt-5",
        Prefix,
        vec![
            served_reply(None, Some("fp_a")),
            served_reply(None, None),
            saying("bare", FinishReason::STOP),
            served_reply(None, Some("fp_b")),
        ],
    )
    .await;

    assert_eq!(
        messages_of(&warnings, "prompt_cache"),
        [
            "the endpoint's backend changed (fp_a to fp_b), so the cached prefix may \
             not be reused"
        ]
    );
}

/// A gateway that balances between backends changes the fingerprint on every
/// reply, so each new value is reported once in a session.
#[tokio::test]
async fn alternating_backends_warn_once_for_each_new_fingerprint() {
    use crate::config::CacheMode::Prefix;
    let replies = ["fp_a", "fp_b", "fp_a", "fp_b", "fp_a", "fp_c"]
        .into_iter()
        .map(|fingerprint| served_reply(None, Some(fingerprint)))
        .collect();

    let warnings = warnings_across("gpt-5", Prefix, replies).await;

    let changed = |from: &str, to: &str| {
        format!(
            "the endpoint's backend changed ({from} to {to}), so the cached prefix may \
             not be reused"
        )
    };
    assert_eq!(
        messages_of(&warnings, "prompt_cache"),
        [
            changed("fp_a", "fp_b"),
            changed("fp_b", "fp_a"),
            changed("fp_a", "fp_c"),
        ]
    );
}

/// Another model answers from another backend, so its first fingerprint is a
/// first sighting and not a change.
#[tokio::test]
async fn a_model_switch_forgets_the_last_fingerprint() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([
        served_reply(None, Some("fp_a")),
        served_reply(None, Some("fp_z")),
        served_reply(None, Some("fp_y")),
    ]);
    let mut set = settings(&cwd);
    set.providers = Some(Arc::new(DialectModels(provider.clone())));
    let mut session = session_with_settings(&cwd, &keeps, set, provider);

    session
        .send("first", &CancellationToken::new())
        .await
        .expect("the turn runs");
    session
        .set_model("plain/model")
        .await
        .expect("the switch resolves");
    session
        .send("second", &CancellationToken::new())
        .await
        .expect("the turn runs");
    let after_switch = warnings_in(&keeps);
    session
        .send("third", &CancellationToken::new())
        .await
        .expect("the turn runs");

    assert!(
        messages_of(&after_switch, "prompt_cache").is_empty(),
        "{after_switch:?}"
    );
    assert_eq!(
        messages_of(&warnings_in(&keeps), "prompt_cache"),
        [
            "the endpoint's backend changed (fp_z to fp_y), so the cached prefix may \
             not be reused"
        ],
        "a change on the new model is still reported"
    );
}

#[tokio::test]
async fn a_reload_forgets_the_last_fingerprint() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let keeps = Keeps::default();
    let provider = Plays::new([
        served_reply(None, Some("fp_a")),
        served_reply(None, Some("fp_b")),
    ]);
    let mut session = reloading_to(
        cwd.path(),
        &keeps,
        reasoning_profile(Some("high"), &["low", "high"]),
        provider.clone(),
    );
    session.provider = provider;

    session
        .send("first", &CancellationToken::new())
        .await
        .expect("the turn runs");
    session.reload().await.expect("the reload succeeds");
    session
        .send("second", &CancellationToken::new())
        .await
        .expect("the turn runs");

    let warnings = warnings_in(&keeps);
    assert!(
        messages_of(&warnings, "prompt_cache").is_empty(),
        "{warnings:?}"
    );
}
/// A stream that breaks off is retried, and a reply that never says why it
/// stopped is a broken stream: after the attempts are spent the turn fails and
/// what did arrive is still recorded.
#[tokio::test]
async fn a_reply_that_never_says_why_it_stopped_is_retried_and_then_fails_the_turn() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let cut_short = || vec![Ok(ModelDelta::Text(TextDelta::new("half a thought")))];
    let provider = Plays::new([
        cut_short(),
        cut_short(),
        cut_short(),
        cut_short(),
        cut_short(),
        cut_short(),
    ]);
    let mut session = session_with(&cwd, &keeps, provider.clone());
    let error = session
        .send("think", &CancellationToken::new())
        .await
        .expect_err("the reply ended before saying why it stopped");

    assert!(
        error
            .to_string()
            .contains("ended before saying why it stopped"),
        "{error}"
    );
    assert_eq!(
        provider.asked().len(),
        6,
        "a stream error is worth another attempt, up to the policy's ceiling"
    );
    assert_eq!(
        committed_of(&keeps, on_retry).len(),
        5,
        "every retry is recorded, not just the last one"
    );
    let replies = committed_of(&keeps, on_reply);
    assert!(
        matches!(
            &replies[0],
            servo_agent_plugin_sdk::EventPayload::ModelResponse {
                interrupted: true,
                blocks,
                finish_reason,
                ..
            } if servo_agent_plugin_sdk::Message::assistant_blocks(blocks.clone()).text() == "half a thought"
                && finish_reason.as_str() == FinishReason::ERROR
        ),
        "what arrived is recorded as the reply that failed: {replies:?}"
    );
    let closing = committed_of(&keeps, on_closing);
    assert!(matches!(
        &closing[0],
        servo_agent_plugin_sdk::EventPayload::TurnFinished {
            reason: servo_agent_plugin_sdk::TurnReason::Error,
            ..
        }
    ));
}

/// A turn cancelled while the model is still talking keeps what it said: a
/// resume showing a turn that produced nothing would describe a turn that never
/// happened.
#[tokio::test]
async fn a_turn_cancelled_while_the_model_is_talking_keeps_what_it_said() {
    struct TalksUntilCancelled;

    #[async_trait]
    impl Provider for TalksUntilCancelled {
        fn id(&self) -> &str {
            "test"
        }

        fn encode(&self, _req: &ModelRequest) -> super::Result<WireRequest> {
            Ok(WireRequest::new(b"{}".to_vec()))
        }

        fn encoder_version(&self) -> u32 {
            0
        }

        async fn send(
            &self,
            _wire: WireRequest,
            cancel: CancellationToken,
        ) -> super::Result<BoxStream<'static, super::Result<ModelDelta>>> {
            let mut said = false;
            Ok(Box::pin(futures::stream::poll_fn(
                move |_cx: &mut std::task::Context<'_>| {
                    if !said {
                        said = true;
                        return std::task::Poll::Ready(Some(Ok(ModelDelta::Text(TextDelta::new(
                            "half a",
                        )))));
                    }
                    // The person stopped the turn while the model was still
                    // talking, so nothing more will arrive.
                    cancel.cancel();
                    std::task::Poll::Pending
                },
            )))
        }
    }

    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let mut session = session_with(&cwd, &keeps, Arc::new(TalksUntilCancelled));
    let turn = session
        .send("explain", &CancellationToken::new())
        .await
        .expect("an interrupted turn is not a failure");

    assert_eq!(turn.reason, servo_agent_plugin_sdk::TurnReason::Interrupted);
    let replies = committed_of(&keeps, on_reply);
    assert!(
        matches!(
            &replies[0],
            servo_agent_plugin_sdk::EventPayload::ModelResponse {
                interrupted: true,
                blocks,
                ..
            } if servo_agent_plugin_sdk::Message::assistant_blocks(blocks.clone()).text() == "half a"
        ),
        "the part the model said is kept: {replies:?}"
    );
    assert_eq!(cut_off(&keeps), [(None, 1)], "six bytes arrived");
}

/// What each try that was cut off is said to have been for and to have written.
fn cut_off(keeps: &Keeps) -> Vec<(Option<String>, u64)> {
    let cut = committed_of(keeps, |payload| {
        matches!(
            payload,
            servo_agent_plugin_sdk::EventPayload::ModelUnfinished { .. }
        )
    });
    let told = cut.iter().map(|event| match event {
        servo_agent_plugin_sdk::EventPayload::ModelUnfinished { purpose, usage, .. } => {
            (purpose.clone(), usage.output_tokens)
        }
        other => panic!("{other:?}"),
    });
    told.collect()
}

/// The provider may bill each of them, and only this record says that they were.
#[tokio::test]
async fn a_try_that_breaks_off_or_takes_too_long_is_recorded_before_the_next() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([
        vec![
            Ok(ModelDelta::Text(TextDelta::new("eight by".to_owned()))),
            Err(super::Error::Stream("the line dropped".to_owned())),
        ],
        vec![Err(super::Error::Timeout("no answer".to_owned()))],
        vec![Err(super::Error::Connect("refused".to_owned()))],
        saying("done", FinishReason::STOP),
    ]);
    let mut session = session_with(&cwd, &keeps, provider);
    let turn = session.send("hello", &CancellationToken::new()).await;
    let reason = turn.expect("a turn").reason;
    assert_eq!(reason, servo_agent_plugin_sdk::TurnReason::Completed);
    assert_eq!(cut_off(&keeps), [(None, 2), (None, 0)]);
    let order = committed_of(&keeps, |payload| {
        matches!(
            payload,
            servo_agent_plugin_sdk::EventPayload::ModelUnfinished { .. }
        ) || on_retry(payload)
    });
    let order: Vec<_> = order.iter().map(|event| event.event_type()).collect();
    let (cut, retry) = ("model.unfinished", "model.retry");
    assert_eq!(order, [cut, retry, cut, retry, retry]);
}

/// A failure worth another attempt is retried and the retry is on the wire, so a
/// person can see the endpoint is struggling rather than the turn being slow.
#[tokio::test]
async fn a_retryable_failure_is_tried_again_and_recorded() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([
        vec![Err(super::Error::Status {
            status: 503,
            message: "the endpoint is busy".to_owned(),
            retry_after_ms: None,
            api_error: None,
        })],
        saying("done", FinishReason::STOP),
    ]);
    let mut session = session_with(&cwd, &keeps, provider.clone());
    let turn = session
        .send("hello", &CancellationToken::new())
        .await
        .expect("the second attempt answers");

    assert_eq!(turn.reason, servo_agent_plugin_sdk::TurnReason::Completed);
    assert_eq!(
        committed_of(&keeps, on_request).len(),
        2,
        "the same request is sent again"
    );
    let retries = committed_of(&keeps, on_retry);
    let [
        servo_agent_plugin_sdk::EventPayload::ModelRetry {
            attempt,
            error_kind,
            status,
            retry_in_ms,
            ..
        },
    ] = &retries[..]
    else {
        panic!("one retry: {retries:?}");
    };
    assert_eq!(*attempt, 1, "the attempt that failed is the first one");
    assert_eq!(error_kind.as_str(), "http_status");
    assert_eq!(*status, Some(503));
    assert_eq!(*retry_in_ms, 0, "the test policy does not wait");
}

/// A retry says why the attempt before it failed, past the same redaction as the
/// failure that ends a turn: an endpoint can echo the key in either.
#[tokio::test]
async fn a_retry_records_its_redacted_reason_and_the_attempt_limit() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([
        vec![refusal(429, "slow down, session-secret", None)],
        saying("done", FinishReason::STOP),
    ]);
    let mut session = session_with(&cwd, &keeps, provider);
    session.set_redaction(test_redaction());
    session
        .send("hello", &CancellationToken::new())
        .await
        .expect("the second attempt answers");

    let retries = committed_of(&keeps, on_retry);
    let [
        servo_agent_plugin_sdk::EventPayload::ModelRetry {
            max_attempts,
            message,
            ..
        },
    ] = &retries[..]
    else {
        panic!("one retry: {retries:?}");
    };
    assert_eq!(*max_attempts, Some(6));
    assert_eq!(message.as_deref(), Some("HTTP 429: slow down, [redacted]"));
}

/// A limit that resets in two weeks ends the turn on the first answer, and the
/// one failure it records says why nothing was tried again.
#[tokio::test]
async fn a_limit_past_every_retry_ends_the_turn_on_the_first_attempt() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([vec![Err(super::Error::Status {
        status: 429,
        message: "usage limit reached".to_owned(),
        retry_after_ms: Some(1_463_171_000),
        api_error: None,
    })]]);
    let mut session = session_with(&cwd, &keeps, provider.clone());
    session
        .send("hello", &CancellationToken::new())
        .await
        .expect_err("the limit is weeks away");

    assert_eq!(provider.asked().len(), 1, "no second attempt was made");
    assert!(committed_of(&keeps, on_retry).is_empty());
    let errors = committed_of(&keeps, on_error);
    let [servo_agent_plugin_sdk::EventPayload::ModelError { message, .. }] = &errors[..] else {
        panic!("one model error: {errors:?}");
    };
    assert_eq!(
        message,
        "HTTP 429: usage limit reached. Not retried: the endpoint asked for a wait of 16d 22h."
    );
}

/// A resume rebuilds the conversation from the log, so the next request cites
/// what the previous process recorded rather than starting over.
#[tokio::test]
async fn a_resumed_session_continues_the_conversation_the_log_recorded() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([
        running("printf 'previous'"),
        saying("done", FinishReason::STOP),
    ]);
    let mut first = session_with(&cwd, &keeps, provider);
    first
        .send("do it", &CancellationToken::new())
        .await
        .expect("the first turn runs");
    let stored = crate::recover::StoredLog::new(committed(&keeps));
    let before: Vec<String> = committed_of(&keeps, on_input)
        .into_iter()
        .filter_map(|payload| match payload {
            servo_agent_plugin_sdk::EventPayload::UserMessage { msg_id, .. } => {
                Some(msg_id.to_string())
            }
            _ => None,
        })
        .collect();
    drop(first);

    let keeps = Keeps::default();
    let provider = Plays::new([saying("continuing", FinishReason::STOP)]);
    let mut resumed = Session::resume(
        settings(&cwd),
        crate::prompt::render(
            &PromptEnv::new("linux", "x86_64", "."),
            &servo_agent_plugin_sdk::Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        )
        .await,
        provider.clone(),
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
        Emitter::new(Arc::new(keeps.clone())),
        &stored,
        ResumeFindings {
            left_behind: vec![
                Reaped::Unverified {
                    pid: 42,
                    reason: "the process table could not be read".to_owned(),
                },
                Reaped::Gone,
            ],
            ..ResumeFindings::default()
        },
    );
    let opened = committed_of(&keeps, on_resumed);
    let [
        servo_agent_plugin_sdk::EventPayload::SessionResumed {
            recovered_events,
            dropped_bytes,
            model,
            provider: named,
            ..
        },
    ] = &opened[..]
    else {
        panic!("one resume: {opened:?}");
    };
    assert_eq!(
        *recovered_events,
        stored.events.len() as u64,
        "the record says how much of the log was recovered"
    );
    assert_eq!(*dropped_bytes, 0, "nothing was torn off the tail");
    assert_eq!(
        (model.as_deref(), named.as_deref()),
        (None, None),
        "a resume that changed nothing says nothing about the model"
    );
    let reaped = committed_of(&keeps, |payload: &servo_agent_plugin_sdk::EventPayload| {
        matches!(
            payload,
            servo_agent_plugin_sdk::EventPayload::CommandReaped { .. }
        )
    });
    assert!(
        matches!(
            &reaped[..],
            [servo_agent_plugin_sdk::EventPayload::CommandReaped {
                pid: 42,
                reason: Some(reason),
                ..
            }] if reason.contains("could not be read")
        ),
        "the record that could not be settled is kept, and a gone one says nothing: {reaped:?}"
    );

    resumed
        .send("go on", &CancellationToken::new())
        .await
        .expect("the resumed turn runs");
    let asked = provider.asked();
    assert_eq!(asked.len(), 1, "the resumed turn asks the model once");
    let messages = &asked[0].messages;
    assert!(
        messages.iter().any(|message| matches!(
            message,
            Message::User { content, .. }
                if content.iter().any(|part| matches!(
                    part,
                    servo_agent_plugin_sdk::ContentPart::Text { text } if text == "do it"
                ))
        )),
        "the earlier input is cited: {messages:?}"
    );
    let results = results_in(&asked[0]);
    assert_eq!(
        results.len(),
        1,
        "the result of the call it ran is cited: {results:?}"
    );
    assert!(results[0].contains("previous"), "{results:?}");
    let after: Vec<String> = committed_of(&keeps, on_input)
        .into_iter()
        .filter_map(|payload| match payload {
            servo_agent_plugin_sdk::EventPayload::UserMessage { msg_id, .. } => {
                Some(msg_id.to_string())
            }
            _ => None,
        })
        .collect();
    assert_eq!(after.len(), 1, "only the new input is committed");
    assert!(
        !before.contains(&after[0]),
        "a resumed session does not reuse a message id: {after:?}"
    );
}

/// A session below the resumed one, with the verdicts the opening reached for
/// the commands it left running.
fn below(id: &str, reaped: Vec<Reaped>, children: Vec<crate::Descendant>) -> crate::Descendant {
    crate::Descendant {
        id: servo_agent_plugin_sdk::SessionId::from(id),
        interrupted: true,
        reaped,
        unsettled: false,
        children,
    }
}

/// What a `command.reaped` says, without its timestamp.
fn reaped_in(
    keeps: &Keeps,
) -> Vec<(
    u32,
    servo_agent_plugin_sdk::ReapOutcome,
    Option<String>,
    Option<String>,
)> {
    committed(keeps)
        .into_iter()
        .filter_map(|event| match event.payload {
            servo_agent_plugin_sdk::EventPayload::CommandReaped {
                pid,
                outcome,
                reason,
                session_id,
            } => Some((pid, outcome, reason, session_id.map(|id| id.to_string()))),
            _ => None,
        })
        .collect()
}

/// The resumed session's log is the one the person and the model read, so what
/// the sessions below it left running is written there, against the session
/// that left it, at every depth: the middle levels do not have to be opened to
/// learn that a grandchild's command was stopped.
#[tokio::test]
async fn a_resume_records_what_the_sessions_below_it_left_running() {
    use servo_agent_plugin_sdk::ReapOutcome::{Stopped, Unverified};
    let cwd = std::env::temp_dir();
    let stored = crate::recover::StoredLog::new(Vec::new());
    let keeps = Keeps::default();
    let unverified = |pid| Reaped::Unverified {
        pid,
        reason: format!("pid {pid} could not be confirmed"),
    };

    let _resumed = Session::resume(
        settings(&cwd),
        reload_prompt("resumed"),
        Arc::new(UnusedProvider),
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
        Emitter::new(Arc::new(keeps.clone())),
        &stored,
        ResumeFindings {
            left_behind: vec![Reaped::Stopped { pid: 1 }],
            unsettled: false,
            background: None,
            descendants: vec![
                below(
                    "c1",
                    vec![Reaped::Stopped { pid: 10 }],
                    vec![below("g1", vec![unverified(20)], Vec::new())],
                ),
                below("c2", vec![Reaped::Gone], Vec::new()),
                below("c3", vec![unverified(30)], Vec::new()),
            ],
        },
    );

    assert_eq!(
        reaped_in(&keeps),
        [
            (1, Stopped, None, None),
            (10, Stopped, None, Some("c1".to_owned())),
            (
                20,
                Unverified,
                Some("pid 20 could not be confirmed".to_owned()),
                Some("g1".to_owned())
            ),
            (
                30,
                Unverified,
                Some("pid 30 could not be confirmed".to_owned()),
                Some("c3".to_owned())
            ),
        ],
        "its own first, then each session below it in the order of the tree, and a \
             group that was already gone says nothing"
    );
}

/// The order the log is written in is the order a reader meets it: the repair,
/// then the record of the resume, then what was left running.
#[tokio::test]
async fn what_the_sessions_below_left_is_recorded_after_the_resume_itself() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();

    let _resumed = Session::resume(
        settings(&cwd),
        reload_prompt("resumed"),
        Arc::new(UnusedProvider),
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
        Emitter::new(Arc::new(keeps.clone())),
        &crate::recover::StoredLog::new(Vec::new()),
        ResumeFindings {
            left_behind: vec![Reaped::Stopped { pid: 1 }],
            unsettled: false,
            background: None,
            descendants: vec![below("c1", vec![Reaped::Stopped { pid: 10 }], Vec::new())],
        },
    );

    let kinds: Vec<&str> = committed(&keeps)
        .iter()
        .map(|event| match &event.payload {
            servo_agent_plugin_sdk::EventPayload::SessionResumed { .. } => "session.resumed",
            servo_agent_plugin_sdk::EventPayload::CommandReaped {
                session_id: None, ..
            } => "own",
            servo_agent_plugin_sdk::EventPayload::CommandReaped { .. } => "descendant",
            _ => "other",
        })
        .collect();
    assert_eq!(kinds, ["session.resumed", "own", "descendant"]);
}

/// A resume with nothing below it commits what it always did.
#[tokio::test]
async fn a_resume_with_no_sessions_below_it_records_only_its_own() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();

    let _resumed = Session::resume(
        settings(&cwd),
        reload_prompt("resumed"),
        Arc::new(UnusedProvider),
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
        Emitter::new(Arc::new(keeps.clone())),
        &crate::recover::StoredLog::new(Vec::new()),
        ResumeFindings {
            left_behind: vec![Reaped::Stopped { pid: 1 }],
            ..ResumeFindings::default()
        },
    );

    assert_eq!(
        reaped_in(&keeps),
        [(1, servo_agent_plugin_sdk::ReapOutcome::Stopped, None, None)]
    );
}

/// A child's log as a killed servo left it: a turn that never finished, inside
/// a bash call whose shim had asked the session to run `delegate`.
fn a_log_killed_inside_delegate() -> crate::recover::StoredLog {
    use servo_agent_plugin_sdk::{BlobRef, CommittedPayload, FinishReason, ReqId, ToolCall, Usage};
    let payloads = [
        CommittedPayload::TurnStarted {
            turn_id: servo_agent_plugin_sdk::TurnId::from("turn_1"),
        },
        CommittedPayload::ModelResponse {
            req_id: ReqId::from("req_2"),
            msg_id: MsgId::from("msg_3"),
            blocks: {
                let mut blocks: Vec<servo_agent_plugin_sdk::AssistantBlock> = Vec::new();
                if let Some(reasoning) = None::<String>
                    && !reasoning.is_empty()
                {
                    blocks.push(servo_agent_plugin_sdk::AssistantBlock::reasoning(
                        reasoning, None,
                    ));
                }
                let text = String::new();
                if !text.is_empty() {
                    blocks.push(servo_agent_plugin_sdk::AssistantBlock::text(text));
                }
                blocks.extend(
                    (vec![ToolCall::new(
                        CallId::from("call_a"),
                        "bash".to_owned(),
                        r#"{"command":"delegate it","description":"ask"}"#.to_owned(),
                    )])
                    .into_iter()
                    .map(servo_agent_plugin_sdk::AssistantBlock::ToolCall),
                );
                blocks
            },
            finish_reason: FinishReason::new(FinishReason::TOOL_CALLS),
            usage: Usage::default(),
            latency_ms: 5,
            thought_ms: None,
            reply_blob: Some(BlobRef::new("sha256:raw")),
            reply_sha256: None,
            interrupted: false,
            reasoning_details: None,
            served: None,
            reasoning_field: None,
        },
        CommittedPayload::ToolStarted {
            call_id: CallId::from("call_a"),
            description: "ask".to_owned(),
            command: "delegate it".to_owned(),
            timeout_s: 30,
            shell: None,
            allowed: None,
        },
        CommittedPayload::CommandInvoked {
            call_id: Some(CallId::from("call_a")),
            invocation_id: servo_agent_plugin_sdk::InvocationId::from("inv_1"),
            name: "delegate".to_owned(),
            argv: Vec::new(),
        },
    ];
    crate::recover::StoredLog::new(
        payloads
            .into_iter()
            .enumerate()
            .map(|(index, payload)| {
                servo_agent_plugin_sdk::Event::committed(
                    index as u64 + 1,
                    "2026-12-09T10:00:00.000Z",
                    payload,
                )
            })
            .collect(),
    )
}

/// The repair of a session below the resumed one is the repair a resume gives
/// any log, with what was found below *it* feeding the note, followed by what
/// it left running in its own words: the resumed session's log names these
/// against the child, and the child's names only its own. It is not resumed,
/// so there is no `session.resumed` in it.
#[test]
fn a_session_below_is_repaired_and_records_only_what_it_left_running_itself() {
    use servo_agent_plugin_sdk::{EventPayload, ReapOutcome};
    let log = a_log_killed_inside_delegate();
    let keeps = Keeps::default();
    let node = below(
        "c1",
        vec![Reaped::Stopped { pid: 10 }, Reaped::Gone],
        vec![below("g1", vec![Reaped::Stopped { pid: 20 }], Vec::new())],
    );

    node.settle(&log, None, &Emitter::new(Arc::new(keeps.clone())));

    let written: Vec<servo_agent_plugin_sdk::Event> = committed(&keeps);
    let seqs: Vec<u64> = written.iter().filter_map(|event| event.seq()).collect();
    assert_eq!(seqs, [5, 6, 7, 8], "numbered on from the log, not from one");
    let payloads: Vec<&EventPayload> = written.iter().map(|event| &event.payload).collect();
    assert!(matches!(payloads[0], EventPayload::CommandFinished { .. }));
    let EventPayload::ToolFinished {
        outcome: servo_agent_plugin_sdk::protocol::ExecOutcome { output_inline, .. },
        ..
    } = payloads[1]
    else {
        panic!("the call hosting the command is answered: {payloads:?}");
    };
    assert!(
        output_inline.contains("waiting on session g1"),
        "what is below the child is what the child's own note says: {output_inline}"
    );
    assert!(output_inline.contains("was stopped"), "{output_inline}");
    assert!(matches!(
        payloads[2],
        EventPayload::TurnFinished {
            reason: servo_agent_plugin_sdk::TurnReason::Interrupted,
            ..
        }
    ));
    assert_eq!(
        reaped_in(&keeps),
        [(10, ReapOutcome::Stopped, None, None)],
        "its own group, with no session named, and neither the grandchild's nor a gone one"
    );
    assert!(
        !written
            .iter()
            .any(|event| matches!(event.payload, EventPayload::SessionResumed { .. })),
        "a session below is repaired, not resumed"
    );
}

/// A log with nothing open is left as it is, and a record of what the
/// session left running is still owed.
#[test]
fn a_session_below_with_nothing_to_repair_still_records_what_it_left_running() {
    let log = crate::recover::StoredLog::new(vec![servo_agent_plugin_sdk::Event::committed(
        1,
        "2026-12-09T10:00:00.000Z",
        CommittedPayload::UserMessage {
            keyed: Vec::new(),
            typed: None,
            drafted: false,
            msg_id: MsgId::from("msg_1"),
            content: Vec::new(),
            steered: false,
            queue_id: None,
        },
    )]);
    let keeps = Keeps::default();
    let node = crate::Descendant {
        interrupted: false,
        ..below("c1", vec![Reaped::Stopped { pid: 10 }], Vec::new())
    };

    node.settle(&log, None, &Emitter::new(Arc::new(keeps.clone())));

    assert_eq!(committed(&keeps).len(), 1, "{:?}", committed(&keeps));
    assert_eq!(
        reaped_in(&keeps),
        [(10, servo_agent_plugin_sdk::ReapOutcome::Stopped, None, None)]
    );
}

/// `-m` on a resume is a record of its own: the turns before it belong to the
/// model that made them, so the change is named on the resume that starts it.
#[tokio::test]
async fn a_resume_that_changed_the_model_says_so_in_the_log() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([saying("done", FinishReason::STOP)]);
    let mut first = session_with(&cwd, &keeps, provider);
    first
        .send("hello", &CancellationToken::new())
        .await
        .expect("the first turn runs");
    let mut stored = crate::recover::StoredLog::new(committed(&keeps));
    stored.dropped_bytes = 17;
    drop(first);

    let keeps = Keeps::default();
    let mut switched = settings(&cwd);
    switched.model = "other-model".to_owned();
    switched.provider = "other-provider".to_owned();
    let _resumed = Session::resume(
        switched,
        crate::prompt::render(
            &PromptEnv::new("linux", "x86_64", "."),
            &servo_agent_plugin_sdk::Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        )
        .await,
        Arc::new(UnusedProvider),
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
        Emitter::new(Arc::new(keeps.clone())),
        &stored,
        ResumeFindings::default(),
    );

    let opened = committed_of(&keeps, on_resumed);
    let [
        servo_agent_plugin_sdk::EventPayload::SessionResumed {
            dropped_bytes,
            model,
            provider,
            ..
        },
    ] = &opened[..]
    else {
        panic!("one resume: {opened:?}");
    };
    assert_eq!(
        model.as_deref(),
        Some("other-model"),
        "the model this run uses differs from the one the log recorded"
    );
    assert_eq!(
        provider.as_deref(),
        Some("other-provider"),
        "and so does the endpoint"
    );
    assert_eq!(*dropped_bytes, 17, "a torn tail is said out loud");
}

/// Two scripted replies that differ in nothing but what the provider says its
/// prompt cache did with them: the same words, the same calls, the same
/// prompt size.
fn cache_script(read: Option<u64>, written: Option<u64>) -> Vec<Vec<super::Result<ModelDelta>>> {
    let with = |mut deltas: Vec<super::Result<ModelDelta>>| {
        if let Some(Ok(ModelDelta::Finish { usage, .. })) = deltas.last_mut() {
            *usage = Usage::new(120, 4, read, written);
        }
        deltas
    };
    vec![
        with(running("echo one")),
        with(saying("first turn done", FinishReason::STOP)),
        with(running("echo two")),
        with(saying("second turn done", FinishReason::STOP)),
    ]
}

/// Run two turns, each with one tool call, and return what the model was
/// asked each round, less the time each command took, and the kinds of event
/// the log holds, in order.
async fn two_turns(
    script: Vec<Vec<super::Result<ModelDelta>>>,
) -> (Vec<ModelRequest>, Vec<String>, Vec<Usage>) {
    let cwd = tempfile::tempdir().expect("temp dir");
    let keeps = Keeps::default();
    let provider = Plays::new(script);
    let mut session = session_with(cwd.path(), &keeps, provider.clone());
    for task in ["one", "two"] {
        session
            .send(task, &CancellationToken::new())
            .await
            .expect("the turn runs");
    }
    let events = committed(&keeps);
    let kinds = events
        .iter()
        .map(|event| {
            serde_json::to_value(&event.payload).expect("an event serializes")["type"]
                .as_str()
                .expect("an event has a type")
                .to_owned()
        })
        .collect();
    let usages = events
        .into_iter()
        .filter_map(|event| match event.payload {
            servo_agent_plugin_sdk::EventPayload::ModelResponse { usage, .. } => Some(usage),
            _ => None,
        })
        .collect();
    let mut asked = provider.asked();
    for message in asked.iter_mut().flat_map(|request| &mut request.messages) {
        if let Message::Tool { content, .. } = message {
            for part in content {
                if let ContentPart::Text { text } = part {
                    *text = without_elapsed(text);
                }
            }
        }
    }
    (asked, kinds, usages)
}

/// A miss changes cost and latency, never what the model reads: whether the
/// provider reports its cache hit, missed, wrote, or said nothing, the next
/// request, the events, and the tool calls are the same.
#[tokio::test]
async fn what_the_model_reads_does_not_depend_on_whether_the_cache_hit() {
    let hit = two_turns(cache_script(Some(110), Some(10))).await;
    let miss = two_turns(cache_script(Some(0), Some(120))).await;
    let silent = two_turns(cache_script(None, None)).await;

    assert_eq!(hit.0.len(), 4, "every round asked the model once");
    assert_eq!(hit.0, miss.0, "a miss changed a request");
    assert_eq!(
        hit.0, silent.0,
        "a provider with no report changed a request"
    );
    assert_eq!(hit.1, miss.1, "a miss changed the events");
    assert_eq!(hit.1, silent.1);

    // The reports themselves did differ, and reached the log as reported, or
    // this proved nothing.
    assert_eq!(hit.2[0].cached_tokens, Some(110));
    assert_eq!(hit.2[0].cache_write_tokens, Some(10));
    assert_eq!(miss.2[0].cached_tokens, Some(0));
    assert_eq!(silent.2[0].cached_tokens, None);
    assert_ne!(hit.2, miss.2);
}

/// What a resume says about the provider's prompt cache: the session first runs
/// on `first` (and asks one question when `ask` is set, so the log holds a
/// request), then resumes on `second` in the cache mode given.
async fn resume_cache_warnings(
    first: &str,
    second: &str,
    mode: crate::config::CacheMode,
    ask: bool,
) -> Vec<String> {
    let cwd = std::env::temp_dir();
    let shell = || Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd));
    let keeps = Keeps::default();
    let mut session = Session::start(
        settings(&cwd),
        reload_prompt(first),
        Plays::new([saying("done", FinishReason::STOP)]),
        shell(),
        Emitter::new(Arc::new(keeps.clone())),
    );
    if ask {
        session
            .send("hello", &CancellationToken::new())
            .await
            .expect("the first turn runs");
    }
    let stored = crate::recover::StoredLog::new(committed(&keeps));
    drop(session);

    let keeps = Keeps::default();
    let mut set = settings(&cwd);
    set.reasoning.caching = mode;
    let _resumed = Session::resume(
        set,
        reload_prompt(second),
        Plays::new([]),
        shell(),
        Emitter::new(Arc::new(keeps.clone())),
        &stored,
        ResumeFindings::default(),
    );
    committed_of(&keeps, |payload| {
        matches!(
            payload,
            servo_agent_plugin_sdk::EventPayload::Warning { code, .. } if code == "prompt_cache"
        )
    })
    .into_iter()
    .map(|payload| match payload {
        servo_agent_plugin_sdk::EventPayload::Warning { message, .. } => message,
        other => panic!("a warning was expected: {other:?}"),
    })
    .collect()
}

#[tokio::test]
async fn a_resume_on_the_same_prompt_says_nothing_about_the_cache() {
    let said = resume_cache_warnings("base", "base", crate::config::CacheMode::Prefix, true).await;
    assert!(said.is_empty(), "{said:?}");
}

#[tokio::test]
async fn a_resume_on_another_prompt_says_the_cache_starts_cold() {
    let said = resume_cache_warnings(
        "base",
        "base, a day later",
        crate::config::CacheMode::Prefix,
        true,
    )
    .await;
    let [message] = &said[..] else {
        panic!("one warning: {said:?}");
    };
    assert!(
        message.starts_with("the system prompt changed, so")
            && message.contains("cannot use the provider's prompt cache"),
        "{message}"
    );
}

#[tokio::test]
async fn a_resume_says_the_same_in_markers_mode_and_nothing_in_none_mode() {
    let marked =
        resume_cache_warnings("base", "other", crate::config::CacheMode::Markers, true).await;
    assert_eq!(marked.len(), 1, "{marked:?}");
    let silent = resume_cache_warnings("base", "other", crate::config::CacheMode::None, true).await;
    assert!(silent.is_empty(), "{silent:?}");
}

#[tokio::test]
async fn a_resume_with_no_request_in_the_log_has_no_cache_to_lose() {
    let said =
        resume_cache_warnings("base", "other", crate::config::CacheMode::Prefix, false).await;
    assert!(said.is_empty(), "{said:?}");
}

#[test]
fn a_new_encoder_version_is_a_cause_only_for_the_same_api() {
    let request = |api: &str, encoder_version: u32| {
        servo_agent_plugin_sdk::Event::committed(
            1,
            "2026-12-09T10:00:00.000Z",
            CommittedPayload::ModelRequest {
                shared_prompt: None,
                cache_ttl: None,
                cache_key: None,
                max_output_tokens: None,
                thinking_digest: None,
                turn_id: servo_agent_plugin_sdk::TurnId::from("turn_1"),
                req_id: servo_agent_plugin_sdk::ReqId::from("req_1"),
                attempt: 1,
                provider: "test".to_owned(),
                api: api.to_owned(),
                encoder_version,
                model: "m".to_owned(),
                reasoning_effort: None,
                cache_markers: false,
                message_ids: Vec::new(),
                message_count: 0,
                message_ids_hash: 0,
                context_policy: None,
                context_edits: 0,
                messages_blob: None,
                tools_blob: None,
                params: serde_json::Map::new(),
                system_prompt_sha256: crate::hash::sha256_hex(b"p"),
                body_sha256: crate::hash::sha256_hex(b"b"),
                body_len: 1,
                dialect: Default::default(),
            },
        )
    };
    let encoded = |events: &[servo_agent_plugin_sdk::Event], api: &str, version: Option<u32>| {
        let mut set = settings(std::path::Path::new("/w"));
        set.api = api.to_owned();
        let reopened =
            super::StandingPrompt::reopen(reload_prompt("p"), events, None, &set, version);
        !reopened
            .cold
            .contains(&super::standing_prompt::ENCODER_CHANGED)
    };
    let log = [request("chat_completions", 3)];
    assert!(!encoded(&log, "chat_completions", Some(4)));
    assert!(encoded(&log, "chat_completions", Some(3)));
    assert!(
        encoded(&log, "chat_completions", None),
        "an unresolved provider has no encoder version to compare yet"
    );
    assert!(
        encoded(&log, "messages", Some(9)),
        "another dialect has no version to compare"
    );
    assert!(encoded(&[], "chat_completions", Some(4)));
    assert_eq!(super::cache_reset_note(&[]), None);
}

/// The warnings a reload from `(old, old_mode)` to `(new, new_mode)` reports.
async fn reload_cache_warnings(
    old: &str,
    old_mode: crate::config::CacheMode,
    new: &str,
    new_mode: crate::config::CacheMode,
) -> Vec<servo_agent_plugin_sdk::Warning> {
    let cwd = tempfile::tempdir().expect("temp dir");
    let mut set = settings(cwd.path());
    set.reasoning.caching = old_mode;
    let mut session = Session::start(
        set,
        reload_prompt(old),
        Arc::new(UnusedProvider),
        Shell::new(
            Arc::new(LocalExecutor::new()),
            ShellSettings::new(cwd.path()),
        ),
        Emitter::new(Arc::new(DiscardEvents)),
    );
    let path = cwd.path().to_path_buf();
    let new = new.to_owned();
    session.set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
        let mut fresh = refresh(&path, reload_prompt(&new));
        fresh.reasoning.caching = new_mode;
        Ok(fresh)
    })));
    session
        .reload()
        .await
        .expect("the reload succeeds")
        .warnings
}

#[tokio::test]
async fn a_reload_that_changes_the_prompt_says_the_cache_is_invalidated_in_full() {
    use crate::config::CacheMode::Prefix;
    let warnings = reload_cache_warnings("before", Prefix, "after", Prefix).await;
    let [note] = &warnings[..] else {
        panic!("one warning: {warnings:?}");
    };
    assert!(
        note.message.starts_with("the system prompt changed, so")
            && note
                .message
                .contains("cannot use the provider's prompt cache")
            && !note.hint.is_empty(),
        "{note:?}"
    );
}

#[tokio::test]
async fn a_reload_that_renders_the_same_prompt_leaves_the_cache_alone() {
    use crate::config::CacheMode::Prefix;
    let warnings = reload_cache_warnings("same", Prefix, "same", Prefix).await;
    assert!(warnings.is_empty(), "{warnings:?}");
}

#[tokio::test]
async fn turning_markers_on_or_off_rewrites_every_message_and_the_reload_says_so() {
    use crate::config::CacheMode::{Markers, None, Prefix};
    let on = reload_cache_warnings("same", Prefix, "same", Markers).await;
    assert!(
        on.len() == 1
            && on[0]
                .message
                .starts_with("the cache markers were turned on or off"),
        "{on:?}"
    );
    let off = reload_cache_warnings("same", Markers, "same", None).await;
    assert_eq!(
        off.len(),
        0,
        "the new mode is none, so nothing is said: {off:?}"
    );
    let off_loud = reload_cache_warnings("same", Markers, "same", Prefix).await;
    assert_eq!(off_loud.len(), 1, "{off_loud:?}");
    let both = reload_cache_warnings("a", Prefix, "b", Markers).await;
    assert!(
        both.len() == 1
            && both[0]
                .message
                .starts_with("the system prompt changed and the cache markers"),
        "{both:?}"
    );
    let between_quiet_modes = reload_cache_warnings("same", Prefix, "same", None).await;
    assert!(between_quiet_modes.is_empty(), "{between_quiet_modes:?}");
}

#[tokio::test]
async fn a_reload_to_none_says_nothing_even_when_the_prompt_changed() {
    use crate::config::CacheMode::{None, Prefix};
    let warnings = reload_cache_warnings("before", Prefix, "after", None).await;
    assert!(warnings.is_empty(), "{warnings:?}");
}

/// A session in a log line names the conversation and what answers it, which is
/// what a person reading a crash needs, and its counter begins at one when
/// nothing has started it.
#[test]
fn a_session_names_its_conversation_when_debugged() {
    let cwd = std::env::temp_dir();
    let session = session(&cwd);
    let shown = format!("{session:?}");
    assert!(shown.contains("sess_1"), "{shown}");
    assert!(shown.contains("test"), "{shown}");
    assert_eq!(session.id().as_str(), "sess_1");
    assert!(
        !session.prompt().text().is_empty(),
        "the session carries the prompt it was started with"
    );
    assert_eq!(
        super::Ids::default().next("turn"),
        "turn_1",
        "a counter with no start begins where the first id is"
    );
}
struct TestRedactor;

impl servo_agent_plugin_sdk::Redactor for TestRedactor {
    fn id(&self) -> &str {
        "session-test-redactor"
    }

    fn redact(&self, text: &str, known: &[String]) -> servo_agent_plugin_sdk::Redaction {
        let mut output = text.to_owned();
        let mut count = 0;
        for needle in known.iter().map(String::as_str).chain(["session-secret"]) {
            if needle.is_empty() {
                continue;
            }
            let hits = output.matches(needle).count();
            if hits > 0 {
                count += hits;
                output = output.replace(needle, "[redacted]");
            }
        }
        servo_agent_plugin_sdk::Redaction::new(output, count)
    }
}

struct StreamingTestRedactor;

impl servo_agent_plugin_sdk::Redactor for StreamingTestRedactor {
    fn id(&self) -> &str {
        "session-streaming-test-redactor"
    }

    fn redact(&self, text: &str, _known: &[String]) -> servo_agent_plugin_sdk::Redaction {
        let hits = text.matches("session-secret").count();
        servo_agent_plugin_sdk::Redaction::new(text.replace("session-secret", "[redacted]"), hits)
    }

    fn redact_stream(
        &self,
        text: &str,
        _known: &[String],
    ) -> servo_agent_plugin_sdk::StreamRedaction {
        let marker = "session-secret";
        let mut cut = text.len();
        for k in (1..marker.len()).rev() {
            if text.ends_with(&marker[..k]) {
                cut = text.len() - k;
                break;
            }
        }
        while cut > 0 && !text.is_char_boundary(cut) {
            cut -= 1;
        }
        servo_agent_plugin_sdk::StreamRedaction::new(text[..cut].replace(marker, "[redacted]"), cut)
    }
}

fn streaming_test_redaction() -> crate::plugins::RedactionBoundary {
    crate::plugins::RedactionBoundary::new(Some(Arc::new(StreamingTestRedactor)), None)
}

pub(super) fn test_redaction() -> crate::plugins::RedactionBoundary {
    crate::plugins::RedactionBoundary::new(Some(Arc::new(TestRedactor)), None)
}

#[derive(Debug, Default)]
struct Captures(Mutex<std::collections::BTreeMap<String, Vec<u8>>>);

impl Captures {
    fn bytes(&self, blob: &servo_agent_plugin_sdk::BlobRef) -> Vec<u8> {
        let hex = blob
            .as_str()
            .strip_prefix("sha256:")
            .expect("a sha256 blob reference");
        self.0
            .lock()
            .expect("no test poisons the lock")
            .get(hex)
            .cloned()
            .expect("the blob was captured")
    }
}

impl Captures {
    /// Put `bytes` in the store the way a session that stored them earlier did.
    fn write_for_test(&self, bytes: &[u8]) -> super::Result<servo_agent_plugin_sdk::BlobRef> {
        super::BlobStore::write(self, bytes)
    }
}

impl super::BlobStore for Captures {
    fn write(&self, bytes: &[u8]) -> super::Result<servo_agent_plugin_sdk::BlobRef> {
        let hash = crate::hash::sha256_hex(bytes);
        let hex = hash.as_str().to_owned();
        self.0
            .lock()
            .expect("no test poisons the lock")
            .insert(hex.clone(), bytes.to_vec());
        Ok(servo_agent_plugin_sdk::BlobRef::new(format!(
            "sha256:{hex}"
        )))
    }

    fn read(&self, blob: &servo_agent_plugin_sdk::BlobRef) -> super::Result<Vec<u8>> {
        let hex = blob.as_str().strip_prefix("sha256:").unwrap_or_default();
        self.0
            .lock()
            .expect("no test poisons the lock")
            .get(hex)
            .cloned()
            .ok_or_else(|| super::Error::Other(format!("no blob {blob}")))
    }
}

/// A cancelled command skips `ToolAfter`, but the output still reaches the
/// log and the transcript: the host's redaction runs after the hooks and
/// before either record is built, so an interrupt cannot smuggle a secret in.
#[tokio::test]
async fn an_interrupted_command_is_redacted_before_the_log_keeps_it() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let cancel = CancellationToken::new();
    let trigger = cancel.clone();
    let hooks = vec![pointed(
        "canceller",
        servo_agent_plugin_sdk::HookPoint::ToolBefore,
        move |_: &mut TestEvent<'_>| {
            let trigger = trigger.clone();
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                trigger.cancel();
            });
            Ok(TestOutcome::Continue)
        },
    )];
    let provider = Plays::new([
        running("printf 'session-secret\\n'; sleep 5"),
        saying("done", FinishReason::STOP),
    ]);
    let mut session = session_watched(&cwd, &keeps, provider, hooks);
    session.set_redaction(test_redaction());
    let turn = session
        .send("run it", &cancel)
        .await
        .expect("an interrupted turn is not a failure");

    assert_eq!(turn.reason, servo_agent_plugin_sdk::TurnReason::Interrupted);
    let results = committed_of(&keeps, on_result);
    let [
        servo_agent_plugin_sdk::EventPayload::ToolFinished {
            outcome:
                servo_agent_plugin_sdk::protocol::ExecOutcome {
                    output_inline,
                    interrupted,
                    ..
                },
            ..
        },
    ] = &results[..]
    else {
        panic!("one result: {results:?}");
    };
    assert!(interrupted, "the command was stopped by the turn");
    assert!(
        output_inline.contains("[redacted]"),
        "the host redaction ran even though ToolAfter was skipped: {output_inline}"
    );
    assert!(!output_inline.contains("session-secret"), "{output_inline}");
    let transcript = serde_json::to_string(
        &session
            .transcript
            .entries()
            .iter()
            .map(|entry| entry.message.clone())
            .collect::<Vec<_>>(),
    )
    .expect("the transcript serializes");
    assert!(!transcript.contains("session-secret"), "{transcript}");
}

/// Who served a reply and why it ended are the endpoint's strings as much as
/// the text is, so they cross the same boundary: in the record, in the parsed
/// reply blob, which has to agree with it, and in the warnings made from them.
#[tokio::test]
async fn the_served_names_and_the_ending_are_redacted_like_the_rest_of_a_reply() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let captures = Arc::new(Captures::default());
    let mut config = settings(&cwd);
    config.blobs = Some(captures.clone() as Arc<dyn super::BlobStore>);
    let reply = |fingerprint: &str| {
        vec![
            Ok(ModelDelta::Text(TextDelta::new("ok"))),
            Ok(ModelDelta::Served(servo_agent_plugin_sdk::ServedBy::new(
                Some("session-secret-model".to_owned()),
                Some(fingerprint.to_owned()),
                Some("session-secret-tier".to_owned()),
            ))),
            finishing("session-secret-ending"),
        ]
    };
    let provider = Plays::new([reply("fp_a"), reply("session-secret-fp")]);
    let mut session = session_with_settings(&cwd, &keeps, config, provider);
    session.set_redaction(test_redaction());

    for input in ["first", "second"] {
        session
            .send(input, &CancellationToken::new())
            .await
            .expect("the turn runs");
    }

    let logged = committed(&keeps)
        .iter()
        .map(|event| serde_json::to_string(event).expect("an event serializes"))
        .collect::<String>();
    assert!(!logged.contains("session-secret"), "{logged}");
    let replies = committed_of(&keeps, on_reply);
    let servo_agent_plugin_sdk::EventPayload::ModelResponse {
        served: Some(served),
        finish_reason,
        blocks,
        usage,
        reasoning_details,
        reasoning_field,
        reply_sha256,
        ..
    } = &replies[0]
    else {
        panic!("a reply that says who served it: {replies:?}");
    };
    assert_eq!(served.model.as_deref(), Some("[redacted]-model"));
    assert_eq!(served.service_tier.as_deref(), Some("[redacted]-tier"));
    assert_eq!(finish_reason.as_str(), "[redacted]-ending");
    // The reply is inline in the event; its hash is over the redacted copy.
    let parsed =
        crate::response::ParsedReply::from_reply(blocks.clone(), finish_reason.clone(), *usage)
            .with_reasoning(reasoning_details.clone(), *reasoning_field);
    assert_eq!(
        reply_sha256.as_ref(),
        Some(&crate::hash::sha256_hex(&parsed.to_bytes()))
    );
    let warnings = warnings_in(&keeps);
    for code in ["served_model", "finish_reason", "prompt_cache"] {
        assert!(
            messages_of(&warnings, code)
                .iter()
                .any(|message| message.contains("[redacted]")),
            "{code}: {warnings:?}"
        );
    }
}

/// A thought that arrived as `reasoning` is marked in the record, the
/// transcript, and the parsed blob, so neither this session nor a resumed one
/// sends it back unasked. One fragment of `reasoning_content` makes the reply
/// a `reasoning_content` reply.
#[tokio::test]
async fn a_reply_is_marked_only_when_all_its_thought_arrived_as_reasoning() {
    use servo_agent_plugin_sdk::ReasoningField::Reasoning;
    for (fragments, marked) in [
        (vec![("a", Some(Reasoning)), ("b", Some(Reasoning))], true),
        (vec![("a", None), ("b", None)], false),
        (vec![("a", Some(Reasoning)), ("b", None)], false),
        (vec![("a", None), ("b", Some(Reasoning))], false),
        // A fragment with no text, only structured entries, says nothing
        // about where the text came from.
        (vec![("", None), ("b", Some(Reasoning))], true),
        (vec![("a", Some(Reasoning)), ("", None)], true),
    ] {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let captures = Arc::new(Captures::default());
        let mut config = settings(&cwd);
        config.blobs = Some(captures.clone() as Arc<dyn super::BlobStore>);
        let mut reply: Vec<super::Result<ModelDelta>> = fragments
            .iter()
            .map(|(text, field)| {
                Ok(ModelDelta::Reasoning(
                    ReasoningDelta::new((*text).to_owned()).with_field(*field),
                ))
            })
            .collect();
        reply.extend(saying("done", FinishReason::STOP));
        let mut session = session_with_settings(&cwd, &keeps, config, Plays::new([reply]));

        session
            .send("think", &CancellationToken::new())
            .await
            .expect("the turn runs");

        let expected = marked.then_some(Reasoning);
        let replies = committed_of(&keeps, on_reply);
        let servo_agent_plugin_sdk::EventPayload::ModelResponse {
            reasoning_field, ..
        } = &replies[0]
        else {
            panic!("a reply: {replies:?}");
        };
        assert_eq!(*reasoning_field, expected, "{fragments:?}");
        assert!(
            matches!(
                session.messages().last(),
                Some(Message::Assistant { reasoning_field, .. }) if *reasoning_field == expected
            ),
            "{fragments:?}: {:?}",
            session.messages()
        );
    }
}

/// The reply is persisted in its parsed blob and announced before the
/// `model.response` hook sees it, and a final reply never reaches a request
/// hook: the host redacts the reply before writing either record, so the
/// blob, event, transcript, replay request, and streamed deltas all agree.
#[tokio::test]
async fn a_reply_is_redacted_before_it_is_stored_or_delivered() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let captures = Arc::new(Captures::default());
    let mut config = settings(&cwd);
    config.blobs = Some(captures.clone() as Arc<dyn super::BlobStore>);
    let provider = Plays::new([
        vec![
            Ok(ModelDelta::Reasoning(ReasoningDelta::new(
                "session-secret thought",
            ))),
            Ok(ModelDelta::Text(TextDelta::new("session-secret answer"))),
            Ok(ModelDelta::ToolCall {
                index: 0,
                id: Some(CallId::from("call_1")),
                name: Some("bash".to_owned()),
                arguments: Some(
                    serde_json::json!({
                        "command": "printf 'ok'",
                        "description": "session-secret description",
                    })
                    .to_string(),
                ),
                opaque: None,
            }),
            finishing(FinishReason::TOOL_CALLS),
        ],
        saying("done", FinishReason::STOP),
    ]);
    let mut session = Session::start(
        config,
        crate::prompt::render(
            &PromptEnv::new("linux", "x86_64", "."),
            &servo_agent_plugin_sdk::Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        )
        .await,
        provider.clone(),
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
        Emitter::new(Arc::new(keeps.clone())),
    );
    session.set_redaction(test_redaction());
    let turn = session
        .send("please repeat session-secret", &CancellationToken::new())
        .await
        .expect("the turn runs");
    assert_eq!(turn.reason, servo_agent_plugin_sdk::TurnReason::Completed);

    let all_events = keeps
        .events()
        .iter()
        .map(|event| serde_json::to_string(event).expect("an event serializes"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!all_events.contains("session-secret"), "{all_events}");
    assert!(all_events.contains("[redacted] answer"), "{all_events}");
    assert!(all_events.contains("[redacted] thought"), "{all_events}");
    assert!(
        all_events.contains("[redacted] description"),
        "{all_events}"
    );
    let replies = committed_of(&keeps, on_reply);
    let servo_agent_plugin_sdk::EventPayload::ModelResponse {
        blocks,
        reply_blob,
        reply_sha256,
        ..
    } = &replies[0]
    else {
        panic!("one reply: {replies:?}");
    };
    assert!(reply_blob.is_none(), "schema v4 stores no second copy");
    assert!(reply_sha256.is_some(), "the redacted reply is hashed");
    let message = servo_agent_plugin_sdk::Message::assistant_blocks(blocks.clone());
    assert_eq!(message.text(), "[redacted] answer");
    assert_eq!(message.reasoning().as_deref(), Some("[redacted] thought"));
    let tool_calls = message.tool_calls();
    assert_eq!(
        tool_calls[0].arguments_raw,
        r#"{"command":"printf 'ok'","description":"[redacted] description"}"#
    );
    let asked = provider.asked();
    let second = serde_json::to_string(&asked[1]).expect("the request serializes");
    assert!(!second.contains("session-secret"), "{second}");
    assert!(second.contains("[redacted] answer"), "{second}");
    assert!(second.contains("[redacted] thought"), "{second}");
}

/// A session started with raw prompt text still sends and stores only the
/// redacted prompt: the request cites the hash of the bytes it wrote, so a
/// replay resolves the same text even without a `ModelRequest` hook.
#[tokio::test]
async fn a_host_redacted_prompt_is_stored_and_hashed_with_the_request() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let captures = Arc::new(Captures::default());
    let mut config = settings(&cwd);
    config.blobs = Some(captures.clone() as Arc<dyn super::BlobStore>);
    let prompt = crate::prompt::render(
        &PromptEnv::new("linux", "x86_64", "."),
        &servo_agent_plugin_sdk::Contributions::default(),
        &[],
        SYSTEM_PROMPT_WARN_LIMIT,
    )
    .await
    .with_text("base prompt session-secret");
    let provider = Plays::new([saying("done", FinishReason::STOP)]);
    let mut session = Session::start(
        config,
        prompt,
        provider.clone(),
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
        Emitter::new(Arc::new(keeps.clone())),
    );
    session.set_redaction(test_redaction());
    session
        .send("go", &CancellationToken::new())
        .await
        .expect("the turn runs");

    assert_eq!(provider.asked()[0].system_prompt, "base prompt [redacted]");
    let requests = committed_of(&keeps, on_request);
    let servo_agent_plugin_sdk::EventPayload::ModelRequest {
        system_prompt_sha256,
        ..
    } = &requests[0]
    else {
        panic!("one request: {requests:?}");
    };
    let expected = crate::hash::sha256_hex(b"base prompt [redacted]");
    assert_eq!(system_prompt_sha256, &expected);
    let stored = String::from_utf8(
        captures.bytes(&servo_agent_plugin_sdk::BlobRef::new(format!(
            "sha256:{system_prompt_sha256}"
        ))),
    )
    .expect("the prompt blob is UTF-8");
    assert_eq!(stored, "base prompt [redacted]");
}

#[tokio::test]
async fn a_secret_split_across_reply_deltas_is_redacted_before_it_is_streamed() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([vec![
        Ok(ModelDelta::Text(TextDelta::new("session-"))),
        Ok(ModelDelta::Text(TextDelta::new("secret answer"))),
        finishing(FinishReason::STOP),
    ]]);
    let mut session = session_with(&cwd, &keeps, provider);
    session.set_redaction(test_redaction());
    session
        .send("answer", &CancellationToken::new())
        .await
        .expect("the turn runs");

    let streamed: Vec<String> = keeps
        .events()
        .into_iter()
        .filter_map(|event| match event.payload {
            servo_agent_plugin_sdk::EventPayload::Transient(
                servo_agent_plugin_sdk::TransientPayload::ModelDelta {
                    text: Some(text), ..
                },
            ) => Some(text),
            _ => None,
        })
        .collect();
    assert_eq!(streamed, vec!["[redacted] answer".to_owned()]);
    let replies = committed_of(&keeps, on_reply);
    let servo_agent_plugin_sdk::EventPayload::ModelResponse { blocks, .. } = &replies[0] else {
        panic!("one reply: {replies:?}");
    };
    assert_eq!(
        servo_agent_plugin_sdk::Message::assistant_blocks(blocks.clone()).text(),
        "[redacted] answer"
    );
    let all_events = serde_json::to_string(&keeps.events()).expect("events serialize");
    assert!(!all_events.contains("session-secret"), "{all_events}");
}

#[tokio::test]
async fn a_redactor_that_streams_emits_safe_deltas_before_the_reply_ends() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let (release, released) = tokio::sync::oneshot::channel();
    let provider = Gated::new(
        released,
        vec![vec![
            Ok(ModelDelta::Text(TextDelta::new("Hello there "))),
            Ok(ModelDelta::Text(TextDelta::new("session-secret answer"))),
            finishing(FinishReason::STOP),
        ]],
    );
    let mut session = session_with(&cwd, &keeps, provider);
    session.set_redaction(streaming_test_redaction());
    let cancel = CancellationToken::new();
    let send = session.send("answer", &cancel);
    let unblock = async {
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let live = keeps.events().iter().any(|event| {
                matches!(
                    &event.payload,
                    servo_agent_plugin_sdk::EventPayload::Transient(servo_agent_plugin_sdk::TransientPayload::ModelDelta {
                        text: Some(text),
                        ..
                    }) if text == "Hello there "
                )
            });
            if live {
                release.send(()).expect("the provider is still listening");
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the redacted first delta did not stream before the reply was allowed to end"
            );
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    };
    let (turn, ()) = tokio::join!(send, unblock);
    turn.expect("the turn runs");

    let streamed: Vec<String> = keeps
        .events()
        .into_iter()
        .filter_map(|event| match event.payload {
            servo_agent_plugin_sdk::EventPayload::Transient(
                servo_agent_plugin_sdk::TransientPayload::ModelDelta {
                    text: Some(text), ..
                },
            ) => Some(text),
            _ => None,
        })
        .collect();
    assert_eq!(
        streamed,
        vec!["Hello there ".to_owned(), "[redacted] answer".to_owned()]
    );
    let replies = committed_of(&keeps, on_reply);
    let servo_agent_plugin_sdk::EventPayload::ModelResponse { blocks, .. } = &replies[0] else {
        panic!("one reply: {replies:?}");
    };
    assert_eq!(
        servo_agent_plugin_sdk::Message::assistant_blocks(blocks.clone()).text(),
        "Hello there [redacted] answer"
    );
    let all_events = serde_json::to_string(&keeps.events()).expect("events serialize");
    assert!(!all_events.contains("session-secret"), "{all_events}");
}

#[tokio::test]
async fn a_redacted_tool_call_name_streams_before_its_arguments_and_stream_ends() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let (release, released) = tokio::sync::oneshot::channel();
    let provider = Gated::new(
        released,
        vec![
            vec![
                Ok(ModelDelta::ToolCall {
                    index: 0,
                    id: Some(CallId::from("call_1")),
                    name: Some("bash".to_owned()),
                    arguments: Some("{\"description\":\"session-".to_owned()),
                    opaque: None,
                }),
                Ok(ModelDelta::ToolCall {
                    index: 0,
                    id: None,
                    name: None,
                    arguments: Some("secret\",\"command\":\"true\"}".to_owned()),
                    opaque: None,
                }),
                finishing(FinishReason::TOOL_CALLS),
            ],
            saying("done", FinishReason::STOP),
        ],
    );
    let mut session = session_with(&cwd, &keeps, provider);
    session.set_redaction(test_redaction());
    let cancel = CancellationToken::new();
    let send = session.send("answer", &cancel);
    let unblock = async {
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let live = keeps.events().iter().any(|event| {
                matches!(
                    &event.payload,
                    servo_agent_plugin_sdk::EventPayload::Transient(servo_agent_plugin_sdk::TransientPayload::ModelDelta {
                        tool_call_delta: Some(delta),
                        ..
                    }) if delta.name.as_deref() == Some("bash") && delta.arguments.is_none()
                )
            });
            if live {
                release.send(()).expect("the provider is still listening");
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the redacted tool-call name did not stream before the stream was allowed to end"
            );
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    };
    let (turn, ()) = tokio::join!(send, unblock);
    turn.expect("the turn runs");

    let deltas: Vec<servo_agent_plugin_sdk::ToolCallDelta> = keeps
        .events()
        .into_iter()
        .filter_map(|event| match event.payload {
            servo_agent_plugin_sdk::EventPayload::Transient(
                servo_agent_plugin_sdk::TransientPayload::ModelDelta {
                    tool_call_delta: Some(delta),
                    ..
                },
            ) => Some(delta),
            _ => None,
        })
        .collect();
    assert_eq!(deltas[0].name.as_deref(), Some("bash"));
    let arguments: Vec<Option<&str>> = deltas
        .iter()
        .map(|delta| delta.arguments.as_deref())
        .collect();
    assert_eq!(
        arguments,
        [
            None,
            Some("{\"description\":\"[redacted]\""),
            Some(",\"command\":\"true\"}"),
        ],
        "metadata once, the description once it is whole, then the rest"
    );
    let all_events = serde_json::to_string(&keeps.events()).expect("events serialize");
    assert!(!all_events.contains("session-secret"), "{all_events}");
}

/// What is shown of a reply's call in the order it is shown, with the events that
/// `redaction` lets out while the reply streams and those it holds until the end.
fn shown_of_call(
    prose: &str,
    fragments: &[&str],
    redaction: &crate::plugins::RedactionBoundary,
) -> (Vec<String>, Vec<String>) {
    let pass = redaction.pass().expect("a redactor");
    let req_id = servo_agent_plugin_sdk::ReqId::from("req_1");
    let mut stream = super::StreamedReply::default();
    let mut reply = super::Reply::default();
    let mut live = Vec::new();
    let said = (!prose.is_empty()).then(|| ModelDelta::Text(TextDelta::new(prose)));
    let calls = fragments
        .iter()
        .enumerate()
        .map(|(at, fragment)| ModelDelta::ToolCall {
            index: 0,
            id: (at == 0).then(|| CallId::from("call_1")),
            name: (at == 0).then(|| "bash".to_owned()),
            arguments: Some((*fragment).to_owned()),
            opaque: None,
        });
    for delta in said.into_iter().chain(calls) {
        live.extend(stream.push(&req_id, &delta, &pass));
        reply.apply(delta);
    }
    let mut late = stream.finish(&req_id, &pass);
    late.extend(super::redacted_tool_call_events(
        &req_id,
        &reply,
        &stream.tool_calls,
        &pass,
    ));
    let words = |events: Vec<servo_agent_plugin_sdk::TransientPayload>| {
        events
            .into_iter()
            .filter_map(|event| match event {
                servo_agent_plugin_sdk::TransientPayload::ModelDelta {
                    text,
                    tool_call_delta,
                    ..
                } => text.or_else(|| tool_call_delta?.arguments),
                _ => None,
            })
            .collect()
    };
    (words(live), words(late))
}

#[test]
fn a_description_is_shown_before_the_command_it_leads_is_written() {
    let (live, late) = shown_of_call(
        "",
        &[
            "{\"descri",
            "ption\": \"List \\\"it",
            "\\\"\",",
            "\"command\":\"ls",
        ],
        &test_redaction(),
    );
    assert_eq!(live, ["{\"description\": \"List \\\"it\\\"\""]);
    assert_eq!(late, [",\"command\":\"ls"], "a call that was cut off");
}

#[test]
fn a_secret_is_never_shown_in_a_description_or_in_the_command_after_it() {
    let (live, late) = shown_of_call(
        "",
        &[
            "{\"description\":\"Use session-",
            "secret\",\"command\":\"echo session-",
            "secret\"}",
        ],
        &test_redaction(),
    );
    assert_eq!(live, ["{\"description\":\"Use [redacted]\""]);
    assert_eq!(late, [",\"command\":\"echo [redacted]\"}"]);

    let (live, late) = shown_of_call(
        "",
        &["{\"description\":\"Go\",\"command\":\"echo session-secret"],
        &test_redaction(),
    );
    assert_eq!(live, ["{\"description\":\"Go\""]);
    assert_eq!(late, [",\"command\":\"echo [redacted]"]);
}

#[test]
fn a_call_that_starts_with_its_command_waits_for_the_end() {
    for call in [
        "{\"command\":\"ls\",\"description\":\"List\"}",
        "{\"description\":7}",
        "[]",
    ] {
        let (live, late) = shown_of_call("", &[call], &test_redaction());
        assert_eq!(live, [""; 0], "{call}");
        assert_eq!(late, [call]);
    }
}

/// The words before a call can end in what could be the start of a secret. They are
/// let go when the call starts, so the description does not wait for them.
#[test]
fn a_description_does_not_wait_for_words_held_before_it() {
    let call = "{\"description\":\"List\",\"command\":\"ls\"}";
    for redaction in [streaming_test_redaction(), test_redaction()] {
        let (live, late) = shown_of_call("See session-", &[call], &redaction);
        assert_eq!(live.concat(), "See session-{\"description\":\"List\"");
        assert_eq!(late, [",\"command\":\"ls\"}"]);
    }
}

#[test]
fn words_after_a_call_are_shown_unless_they_finish_a_secret_from_before_it() {
    let pass = streaming_test_redaction().pass().expect("a redactor");
    let req_id = servo_agent_plugin_sdk::ReqId::from("req_1");
    for (after, shown) in [("then more", Some("then more")), ("secret", None)] {
        let mut stream = super::StreamedReply::default();
        let call = ModelDelta::ToolCall {
            index: 0,
            id: Some(CallId::from("call_1")),
            name: Some("bash".to_owned()),
            arguments: None,
            opaque: None,
        };
        stream.push(
            &req_id,
            &ModelDelta::Text(TextDelta::new("See session-")),
            &pass,
        );
        assert_eq!(stream.push(&req_id, &call, &pass).len(), 2);
        let late = ModelDelta::Text(TextDelta::new(after));
        assert!(stream.push(&req_id, &late, &pass).is_empty());
        let texts: Vec<String> = stream
            .finish(&req_id, &pass)
            .into_iter()
            .filter_map(|event| match event {
                servo_agent_plugin_sdk::TransientPayload::ModelDelta { text, .. } => text,
                _ => None,
            })
            .collect();
        assert_eq!(texts.first().map(String::as_str), shown);
    }
}

/// A command called `job`, which is all that has to be there.
struct Job;

#[async_trait]
impl servo_agent_plugin_sdk::Command for Job {
    fn spec(&self) -> servo_agent_plugin_sdk::CommandSpec {
        servo_agent_plugin_sdk::CommandSpec::new("job", "starts things", "help")
    }

    async fn invoke(
        &self,
        _: servo_agent_plugin_sdk::Invocation,
        _: servo_agent_plugin_sdk::CommandIo,
    ) -> servo_agent_plugin_sdk::Result<i32> {
        Ok(0)
    }
}

/// What the model is told of one call of `command`.
async fn told_of(command: &str, with_job: bool) -> String {
    let cwd = tempfile::tempdir().expect("temp dir");
    let keeps = Keeps::default();
    let arguments = serde_json::json!({"description": "Go", "command": command}).to_string();
    let provider = Plays::new([
        vec![
            Ok(ModelDelta::ToolCall {
                index: 0,
                id: Some(CallId::from("call_1")),
                name: Some("bash".to_owned()),
                arguments: Some(arguments),
                opaque: None,
            }),
            finishing(FinishReason::TOOL_CALLS),
        ],
        saying("done", FinishReason::STOP),
    ]);
    let mut session = session_with(cwd.path(), &keeps, provider);
    if with_job {
        let job = servo_agent_plugin_sdk::RegisteredCommand::from_command(
            "test",
            0,
            servo_agent_plugin_sdk::Command::spec(&Job),
            Arc::new(Job),
        );
        let dispatcher = crate::dispatch::Dispatcher::start(
            None,
            Some(cwd.path().join("bin")),
            &[job],
            Emitter::new(Arc::new(DiscardEvents)),
            None,
        )
        .expect("a dispatcher starts");
        session.settings.dispatcher = Some(Arc::new(dispatcher));
    }
    session
        .send("go", &CancellationToken::new())
        .await
        .expect("the turn runs");
    keeps
        .events()
        .into_iter()
        .find_map(|event| match event.payload {
            servo_agent_plugin_sdk::EventPayload::ToolFinished { outcome, .. } => {
                Some(outcome.output_inline)
            }
            _ => None,
        })
        .expect("the call has a result")
}

#[tokio::test]
async fn a_call_that_would_leave_a_process_behind_is_not_run_where_job_can_start_it() {
    for command in ["nohup true", "touch started; sleep 0 &"] {
        assert_eq!(told_of(command, true).await, super::LEAVES_A_PROCESS);
        assert_ne!(told_of(command, false).await, super::LEAVES_A_PROCESS);
    }
    assert!(
        told_of("sleep 0 & wait; echo over", true)
            .await
            .contains("over")
    );
}

#[tokio::test]
async fn a_legacy_cumulative_tool_name_does_not_stream_before_whole_field_redaction() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([
        vec![
            Ok(ModelDelta::ToolCall {
                index: 0,
                id: Some(CallId::from("call_1")),
                name: Some("https://alice:sess".to_owned()),
                arguments: Some("{}".to_owned()),
                opaque: None,
            }),
            Ok(ModelDelta::ToolCall {
                index: 0,
                id: None,
                name: Some("https://alice:session-secret@host".to_owned()),
                arguments: None,
                opaque: None,
            }),
            finishing(FinishReason::TOOL_CALLS),
        ],
        saying("done", FinishReason::STOP),
    ]);
    let mut session = session_with(&cwd, &keeps, provider);
    session.set_redaction(streaming_test_redaction());
    session
        .send("run", &CancellationToken::new())
        .await
        .expect("the turn runs");

    let deltas: Vec<servo_agent_plugin_sdk::ToolCallDelta> = keeps
        .events()
        .into_iter()
        .filter_map(|event| match event.payload {
            servo_agent_plugin_sdk::EventPayload::Transient(
                servo_agent_plugin_sdk::TransientPayload::ModelDelta {
                    tool_call_delta: Some(delta),
                    ..
                },
            ) => Some(delta),
            _ => None,
        })
        .collect();
    assert_eq!(
        deltas.len(),
        1,
        "only the whole-field redacted call: {deltas:?}"
    );
    assert_eq!(
        deltas[0].name.as_deref(),
        Some("https://alice:[redacted]@host")
    );
    let all_events = serde_json::to_string(&keeps.events()).expect("events serialize");
    assert!(!all_events.contains("session-secret"), "{all_events}");
}

#[tokio::test]
async fn held_reasoning_tail_flushes_before_answer_text() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([vec![
        Ok(ModelDelta::Reasoning(ReasoningDelta::new(
            "thinking session-",
        ))),
        Ok(ModelDelta::Text(TextDelta::new("answer"))),
        finishing(FinishReason::STOP),
    ]]);
    let mut session = session_with(&cwd, &keeps, provider);
    session.set_redaction(streaming_test_redaction());
    session
        .send("answer", &CancellationToken::new())
        .await
        .expect("the turn runs");

    let deltas: Vec<(Option<String>, Option<String>)> = keeps
        .events()
        .into_iter()
        .filter_map(|event| match event.payload {
            servo_agent_plugin_sdk::EventPayload::Transient(
                servo_agent_plugin_sdk::TransientPayload::ModelDelta {
                    reasoning, text, ..
                },
            ) if reasoning.is_some() || text.is_some() => Some((reasoning, text)),
            _ => None,
        })
        .collect();
    assert_eq!(
        deltas,
        vec![
            (Some("thinking ".to_owned()), None),
            (Some("session-".to_owned()), None),
            (None, Some("answer".to_owned())),
        ]
    );
    let all_events = serde_json::to_string(&keeps.events()).expect("events serialize");
    assert!(!all_events.contains("session-secret"), "{all_events}");
}

#[tokio::test]
async fn held_text_flushes_before_tool_metadata() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([
        vec![
            Ok(ModelDelta::Text(TextDelta::new("Answer session-"))),
            Ok(ModelDelta::ToolCall {
                index: 0,
                id: Some(CallId::from("call_1")),
                name: Some("bash".to_owned()),
                arguments: Some("{\"command\":\"true\"}".to_owned()),
                opaque: None,
            }),
            finishing(FinishReason::TOOL_CALLS),
        ],
        saying("done", FinishReason::STOP),
    ]);
    let mut session = session_with(&cwd, &keeps, provider);
    session.set_redaction(streaming_test_redaction());
    session
        .send("run", &CancellationToken::new())
        .await
        .expect("the turn runs");

    let mut text = String::new();
    let mut tool_seen = false;
    for event in keeps.events() {
        match event.payload {
            servo_agent_plugin_sdk::EventPayload::Transient(
                servo_agent_plugin_sdk::TransientPayload::ModelDelta {
                    text: Some(chunk), ..
                },
            ) => {
                if !tool_seen {
                    text.push_str(&chunk);
                }
            }
            servo_agent_plugin_sdk::EventPayload::Transient(
                servo_agent_plugin_sdk::TransientPayload::ModelDelta {
                    tool_call_delta: Some(delta),
                    ..
                },
            ) => {
                assert_eq!(
                    text, "Answer session-",
                    "tool metadata arrived before held answer text: {delta:?}"
                );
                tool_seen = true;
            }
            _ => {}
        }
    }
    assert_eq!(text, "Answer session-");
    assert!(tool_seen);
    let all_events = serde_json::to_string(&keeps.events()).expect("events serialize");
    assert!(!all_events.contains("session-secret"), "{all_events}");
}

#[tokio::test]
async fn a_redacted_status_error_keeps_its_status_and_kind() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([vec![Err(super::Error::Status {
        status: 400,
        message: "rejected session-secret".to_owned(),
        retry_after_ms: Some(250),
        api_error: None,
    })]]);
    let mut session = session_with(&cwd, &keeps, provider);
    session.set_redaction(test_redaction());
    let error = session
        .send("hello", &CancellationToken::new())
        .await
        .expect_err("the endpoint rejected the request");

    match &error {
        super::Error::Status {
            status,
            message,
            retry_after_ms,
            ..
        } => {
            assert_eq!(*status, 400);
            assert_eq!(*retry_after_ms, Some(250));
            assert_eq!(message, "rejected [redacted]");
        }
        other => panic!("expected a status error: {other:?}"),
    }
    let errors = committed_of(&keeps, on_error);
    let [
        servo_agent_plugin_sdk::EventPayload::ModelError {
            error_kind,
            status,
            message,
            ..
        },
    ] = &errors[..]
    else {
        panic!("one model error: {errors:?}");
    };
    assert_eq!(error_kind.as_str(), "http_status");
    assert_eq!(*status, Some(400));
    assert_eq!(message, "HTTP 400: rejected [redacted]");
}

#[test]
fn an_audio_part_is_an_attachment_of_its_own_kind() {
    let audio = servo_agent_plugin_sdk::ContentPart::Audio {
        media_type: "audio/wav".to_owned(),
        blob: servo_agent_plugin_sdk::BlobRef::new("sha256:aud"),
        name: "memo.wav".to_owned(),
    };
    let (kind, blob) = super::attachment_of(&audio).expect("audio is an attachment");
    assert_eq!(kind, crate::config::Part::Audio);
    assert_eq!(blob.as_str(), "sha256:aud");
    assert_eq!(
        super::omitted_note(&audio, "gpt-5"),
        "[audio memo.wav omitted: model gpt-5 does not accept audio files]"
    );
    let text = servo_agent_plugin_sdk::ContentPart::Text {
        text: "hi".to_owned(),
    };
    assert!(super::attachment_of(&text).is_none());
}

// --- files attached to a message ---

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";
const PDF: &[u8] = b"%PDF-1.7\n%%EOF\n";
const WAV: &[u8] = b"RIFF\x24\0\0\0WAVEfmt ";

fn blob_of(bytes: &[u8]) -> servo_agent_plugin_sdk::BlobRef {
    servo_agent_plugin_sdk::BlobRef::new(format!("sha256:{}", crate::hash::sha256_hex(bytes)))
}

/// A session over a blob store the test can read back, on a model the config
/// declares to take `parts` (undeclared when `None`).
fn attaching(
    cwd: &Path,
    keeps: &Keeps,
    captures: &Arc<Captures>,
    provider: Arc<Plays>,
    parts: Option<&[super::Part]>,
) -> Session {
    let mut config = settings(cwd);
    config.blobs = Some(captures.clone() as Arc<dyn super::BlobStore>);
    config.reasoning.parts = parts.map(|declared| declared.iter().copied().collect());
    session_with_settings(cwd, keeps, config, provider)
}

fn png_part() -> servo_agent_plugin_sdk::ContentPart {
    servo_agent_plugin_sdk::ContentPart::Image {
        media_type: "image/png".to_owned(),
        blob: blob_of(PNG),
        name: Some("shot.png".to_owned()),
    }
}

fn text_part(text: &str) -> servo_agent_plugin_sdk::ContentPart {
    servo_agent_plugin_sdk::ContentPart::Text {
        text: text.to_owned(),
    }
}

fn sent_user_messages(keeps: &Keeps) -> Vec<Vec<servo_agent_plugin_sdk::ContentPart>> {
    committed_of(keeps, |payload| {
        matches!(
            payload,
            servo_agent_plugin_sdk::EventPayload::UserMessage { .. }
        )
    })
    .into_iter()
    .filter_map(|payload| match payload {
        servo_agent_plugin_sdk::EventPayload::UserMessage { content, .. } => Some(content),
        _ => None,
    })
    .collect()
}

fn attachment_warnings(keeps: &Keeps) -> Vec<String> {
    committed_of(keeps, on_warning)
        .into_iter()
        .filter_map(|payload| match payload {
            servo_agent_plugin_sdk::EventPayload::Warning { code, message, .. }
                if code == "attachments" =>
            {
                Some(message)
            }
            _ => None,
        })
        .collect()
}

/// The store a session writes an attachment to is the one it reads it back
/// from, by the reference the write returned.
#[test]
fn an_open_session_reads_back_the_blob_it_wrote() {
    use super::BlobStore as _;
    let home = tempfile::tempdir().expect("temp dir");
    let store = crate::store::SessionStore::at(home.path().join("sessions"));
    let open = store
        .create(crate::store::NewSession {
            cwd: "/work".to_owned(),
            model: "test".to_owned(),
            provider: "test".to_owned(),
            api: "chat_completions".to_owned(),
            servo_version: "0.0.0".to_owned(),
        })
        .expect("create");

    let blob = open.write(PNG).expect("the blob is written");
    assert_eq!(blob, blob_of(PNG));
    assert_eq!(open.read(&blob).expect("the blob is read"), PNG);
    let missing = servo_agent_plugin_sdk::BlobRef::new(format!("sha256:{}", "0".repeat(64)));
    assert!(open.read(&missing).is_err());
    let invalid = servo_agent_plugin_sdk::BlobRef::new("sha256:../elsewhere");
    assert!(open.read(&invalid).is_err());
}

#[tokio::test]
async fn a_file_attached_to_a_message_is_stored_recorded_and_sent() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let captures = Arc::new(Captures::default());
    let provider = Plays::new([saying("a picture", FinishReason::STOP)]);
    let mut session = attaching(&cwd, &keeps, &captures, provider.clone(), None);

    session
        .send_with(
            "what is this?",
            vec![crate::Attachment::new("shot.png", PNG.to_vec())],
            &CancellationToken::new(),
        )
        .await
        .expect("the turn runs");

    assert_eq!(
        sent_user_messages(&keeps),
        vec![vec![png_part(), text_part("what is this?")]],
        "the file goes first, then the words"
    );
    assert_eq!(captures.bytes(&blob_of(PNG)), PNG);
    let asked = provider.asked();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].media.get(&blob_of(PNG)), Some(PNG));
    assert_eq!(
        asked[0].messages[0],
        Message::User {
            content: vec![png_part(), text_part("what is this?")],
            name: None
        }
    );
}

#[tokio::test]
async fn a_pdf_is_recorded_as_a_document_with_its_name() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let captures = Arc::new(Captures::default());
    let provider = Plays::new([saying("read it", FinishReason::STOP)]);
    let mut session = attaching(&cwd, &keeps, &captures, provider.clone(), None);

    session
        .send_with(
            "summarize",
            vec![crate::Attachment::new("spec.pdf", PDF.to_vec())],
            &CancellationToken::new(),
        )
        .await
        .expect("the turn runs");

    assert_eq!(
        sent_user_messages(&keeps),
        vec![vec![
            servo_agent_plugin_sdk::ContentPart::Document {
                media_type: "application/pdf".to_owned(),
                blob: blob_of(PDF),
                name: "spec.pdf".to_owned(),
            },
            text_part("summarize"),
        ]]
    );
    assert_eq!(provider.asked()[0].media.get(&blob_of(PDF)), Some(PDF));
}

#[tokio::test]
async fn a_wav_is_recorded_as_audio_and_its_bytes_ride_the_request() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let captures = Arc::new(Captures::default());
    let provider = Plays::new([saying("heard it", FinishReason::STOP)]);
    let mut session = attaching(&cwd, &keeps, &captures, provider.clone(), None);

    session
        .send_with(
            "transcribe",
            vec![crate::Attachment::new("memo.wav", WAV.to_vec())],
            &CancellationToken::new(),
        )
        .await
        .expect("the turn runs");

    assert_eq!(
        sent_user_messages(&keeps),
        vec![vec![
            servo_agent_plugin_sdk::ContentPart::Audio {
                media_type: "audio/wav".to_owned(),
                blob: blob_of(WAV),
                name: "memo.wav".to_owned(),
            },
            text_part("transcribe"),
        ]]
    );
    assert_eq!(provider.asked()[0].media.get(&blob_of(WAV)), Some(WAV));
}

/// Files are a message without a word beside them. A part that says nothing is not sent, since
/// a provider may refuse one, but a message always has a part.
#[tokio::test]
async fn a_message_of_files_alone_has_no_part_for_the_text() {
    let cwd = std::env::temp_dir();
    for (text, files, sent) in [
        ("", 1, 1),
        (" \n", 1, 1),
        ("what is this", 1, 2),
        ("", 0, 1),
    ] {
        let keeps = Keeps::default();
        let provider = Plays::new([saying("ok", FinishReason::STOP)]);
        let captures = Arc::new(Captures::default());
        let mut session = attaching(&cwd, &keeps, &captures, provider.clone(), None);
        let files = vec![crate::Attachment::new("memo.wav", WAV.to_vec()); files];
        let cancel = CancellationToken::new();
        let turn = session.send_with(text, files, &cancel);
        turn.await.expect("it is taken");
        let logged = committed(&keeps)
            .into_iter()
            .find_map(|event| match event.payload {
                crate::session::EventPayload::UserMessage { content, .. } => Some(content.len()),
                _ => None,
            });
        assert_eq!(logged, Some(sent), "{text:?}");
    }
}

/// A model declared to take text only gets the refusal and hint images and
/// PDFs get; one that declares audio takes the file.
#[tokio::test]
async fn audio_is_refused_for_a_model_that_does_not_declare_it() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let captures = Arc::new(Captures::default());
    let provider = Plays::new([saying("unreached", FinishReason::STOP)]);
    let mut session = attaching(
        &cwd,
        &keeps,
        &captures,
        provider.clone(),
        Some(&[super::Part::Text]),
    );

    let error = session
        .send_with(
            "transcribe",
            vec![crate::Attachment::new("memo.wav", WAV.to_vec())],
            &CancellationToken::new(),
        )
        .await
        .expect_err("the model does not take audio");

    assert!(
        matches!(
            &error,
            super::Error::Invalid(message)
                if message.contains("declared not to accept audio")
                    && message.contains("capabilities.parts")
        ),
        "{error:?}"
    );
    assert!(committed(&keeps).is_empty());
    assert!(provider.asked().is_empty());

    let provider = Plays::new([saying("ok", FinishReason::STOP)]);
    let mut session = attaching(
        &cwd,
        &Keeps::default(),
        &captures,
        provider,
        Some(&[super::Part::Audio]),
    );
    session
        .send_with(
            "transcribe",
            vec![crate::Attachment::new("memo.wav", WAV.to_vec())],
            &CancellationToken::new(),
        )
        .await
        .expect("audio is declared");
}

/// A message is refused whole: no file of it is kept, nothing is recorded, and
/// the model is never asked.
#[tokio::test]
async fn a_message_with_an_unusable_file_is_refused_before_anything_is_recorded() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let captures = Arc::new(Captures::default());
    let provider = Plays::new([saying("unreached", FinishReason::STOP)]);
    let mut session = attaching(&cwd, &keeps, &captures, provider.clone(), None);

    let error = session
        .send_with(
            "look",
            vec![
                crate::Attachment::new("shot.png", PNG.to_vec()),
                crate::Attachment::new("notes.txt", b"just words".to_vec()),
            ],
            &CancellationToken::new(),
        )
        .await
        .expect_err("a text file is not an attachment");

    assert!(
        matches!(&error, super::Error::Invalid(message) if message.contains("notes.txt")),
        "{error:?}"
    );
    assert!(committed(&keeps).is_empty(), "nothing is recorded");
    assert!(
        captures
            .0
            .lock()
            .expect("no test poisons the lock")
            .is_empty(),
        "the valid file was not kept either"
    );
    assert!(provider.asked().is_empty());
}

#[tokio::test]
async fn a_kind_the_model_is_declared_not_to_take_refuses_the_message() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let captures = Arc::new(Captures::default());
    let provider = Plays::new([saying("unreached", FinishReason::STOP)]);
    let mut session = attaching(
        &cwd,
        &keeps,
        &captures,
        provider.clone(),
        Some(&[super::Part::Image]),
    );

    let error = session
        .send_with(
            "read",
            vec![crate::Attachment::new("spec.pdf", PDF.to_vec())],
            &CancellationToken::new(),
        )
        .await
        .expect_err("the model does not take a pdf");

    assert!(
        matches!(
            &error,
            super::Error::Invalid(message)
                if message.contains("declared not to accept pdf")
                    && message.contains("capabilities.parts")
        ),
        "{error:?}"
    );
    assert!(committed(&keeps).is_empty());
    assert!(provider.asked().is_empty());

    // The kind it does take goes through.
    let provider = Plays::new([saying("ok", FinishReason::STOP)]);
    let mut session = attaching(
        &cwd,
        &Keeps::default(),
        &captures,
        provider,
        Some(&[super::Part::Image]),
    );
    session
        .send_with(
            "look",
            vec![crate::Attachment::new("shot.png", PNG.to_vec())],
            &CancellationToken::new(),
        )
        .await
        .expect("an image is declared");
}

#[tokio::test]
async fn a_session_with_no_blob_store_cannot_keep_a_file() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let mut session = session_with(&cwd, &keeps, Plays::new([]));

    let error = session
        .send_with(
            "look",
            vec![crate::Attachment::new("shot.png", PNG.to_vec())],
            &CancellationToken::new(),
        )
        .await
        .expect_err("nowhere to keep it");

    assert!(
        matches!(&error, super::Error::Invalid(message) if message.contains("no blob store")),
        "{error:?}"
    );
    assert!(committed(&keeps).is_empty());
}

#[tokio::test]
async fn a_file_the_store_cannot_take_refuses_the_message_naming_it() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let mut config = settings(&cwd);
    config.blobs = Some(Arc::new(FailingBlobs));
    let mut session = session_with_settings(&cwd, &keeps, config, Plays::new([]));

    let error = session
        .send_with(
            "look",
            vec![crate::Attachment::new("shot.png", PNG.to_vec())],
            &CancellationToken::new(),
        )
        .await
        .expect_err("the disk is full");

    assert!(
        matches!(&error, super::Error::Other(message) if message.contains("shot.png") && message.contains("disk is full")),
        "{error:?}"
    );
    assert!(committed(&keeps).is_empty());
}

#[tokio::test]
async fn a_message_with_no_file_is_recorded_exactly_as_it_was_before_files_existed() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let captures = Arc::new(Captures::default());
    let provider = Plays::new([saying("hi", FinishReason::STOP)]);
    let mut session = attaching(&cwd, &keeps, &captures, provider.clone(), None);

    session
        .send("just words", &CancellationToken::new())
        .await
        .expect("the turn runs");

    assert_eq!(
        sent_user_messages(&keeps),
        vec![vec![text_part("just words")]]
    );
    assert!(provider.asked()[0].media.is_empty());
}

#[tokio::test]
async fn a_file_from_an_earlier_turn_is_sent_again_with_the_next_one() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let captures = Arc::new(Captures::default());
    let provider = Plays::new([
        saying("a picture", FinishReason::STOP),
        saying("still a picture", FinishReason::STOP),
    ]);
    let mut session = attaching(&cwd, &keeps, &captures, provider.clone(), None);
    let cancel = CancellationToken::new();
    session
        .send_with(
            "what is this?",
            vec![crate::Attachment::new("shot.png", PNG.to_vec())],
            &cancel,
        )
        .await
        .expect("the first turn runs");
    session
        .send("and its colors?", &cancel)
        .await
        .expect("the second turn runs");

    let asked = provider.asked();
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[1].media.get(&blob_of(PNG)), Some(PNG));
    assert_eq!(
        asked[1].messages[0],
        Message::User {
            content: vec![png_part(), text_part("what is this?")],
            name: None
        }
    );
}

/// A resumed session starts with the references and none of the bytes, and
/// reads each back from the store the first round that cites it.
#[tokio::test]
async fn a_resumed_session_reads_an_attachment_back_from_the_store() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let captures = Arc::new(Captures::default());
    captures
        .write_for_test(PNG)
        .expect("the file is in the store");
    let provider = Plays::new([saying("still a picture", FinishReason::STOP)]);
    let mut session = attaching(&cwd, &keeps, &captures, provider.clone(), None);
    let earlier = MsgId::from("msg_1");
    session.transcript.push((
        earlier.clone(),
        Message::User {
            content: vec![png_part(), text_part("what is this?")],
            name: None,
        },
    ));

    session
        .send("and its colors?", &CancellationToken::new())
        .await
        .expect("the turn runs");

    assert_eq!(provider.asked()[0].media.get(&blob_of(PNG)), Some(PNG));
    assert!(
        session
            .media
            .lock()
            .expect("no test poisons the lock")
            .is_empty(),
        "let go of with the turn"
    );
}

#[tokio::test]
async fn an_attachment_whose_stored_copy_changed_is_not_sent() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let captures = Arc::new(Captures::default());
    captures.0.lock().expect("no test poisons the lock").insert(
        crate::hash::sha256_hex(PNG).as_str().to_owned(),
        b"not the picture".to_vec(),
    );
    let provider = Plays::new([saying("unreached", FinishReason::STOP)]);
    let mut session = attaching(&cwd, &keeps, &captures, provider.clone(), None);
    let earlier = MsgId::from("msg_1");
    session.transcript.push((
        earlier.clone(),
        Message::User {
            content: vec![png_part(), text_part("what is this?")],
            name: None,
        },
    ));

    let error = session
        .send("and its colors?", &CancellationToken::new())
        .await
        .expect_err("the stored bytes are not the image");

    assert!(
        error.to_string().contains("does not match its hash"),
        "{error}"
    );
    assert!(
        provider.asked().is_empty(),
        "nothing was asked of the model"
    );
}

#[tokio::test]
async fn an_attachment_the_store_no_longer_holds_fails_the_round_naming_it() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let captures = Arc::new(Captures::default());
    let provider = Plays::new([saying("unreached", FinishReason::STOP)]);
    let mut session = attaching(&cwd, &keeps, &captures, provider.clone(), None);
    let earlier = MsgId::from("msg_1");
    session.transcript.push((
        earlier.clone(),
        Message::User {
            content: vec![png_part(), text_part("what is this?")],
            name: None,
        },
    ));

    let error = session
        .send("and its colors?", &CancellationToken::new())
        .await
        .expect_err("the file is gone");

    assert!(error.to_string().contains(blob_of(PNG).as_str()), "{error}");
    assert!(provider.asked().is_empty());
}

/// A model switched to one declared not to take images still has the picture
/// in its history. It reads a note where the picture was, the log keeps the
/// picture, and the person is told once however many rounds the turn takes.
#[tokio::test]
async fn an_attachment_a_model_cannot_take_is_left_out_with_a_note_and_one_warning() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let captures = Arc::new(Captures::default());
    let provider = Plays::new([
        saying("a picture", FinishReason::STOP),
        running("true"),
        saying("no picture here", FinishReason::STOP),
    ]);
    let mut session = attaching(&cwd, &keeps, &captures, provider.clone(), None);
    let cancel = CancellationToken::new();
    session
        .send_with(
            "what is this?",
            vec![crate::Attachment::new("shot.png", PNG.to_vec())],
            &cancel,
        )
        .await
        .expect("the first turn runs");
    // `/model` moved the session to one that takes text only.
    session.settings.reasoning.parts = Some(std::collections::BTreeSet::new());

    session
        .send("and now?", &cancel)
        .await
        .expect("the second turn runs");

    let asked = provider.asked();
    assert_eq!(asked.len(), 3, "one round, then two");
    let note = "[image shot.png omitted: model test does not accept images]";
    for request in &asked[1..] {
        assert_eq!(
            request.messages[0],
            Message::User {
                content: vec![text_part(note), text_part("what is this?")],
                name: None
            },
            "the note stands where the picture was"
        );
    }
    // The log still holds the picture.
    assert_eq!(
        sent_user_messages(&keeps)[0],
        vec![png_part(), text_part("what is this?")]
    );
    assert_eq!(
        session.messages()[0],
        Message::User {
            content: vec![png_part(), text_part("what is this?")],
            name: None
        }
    );
    let warnings = attachment_warnings(&keeps);
    assert_eq!(warnings.len(), 1, "once for the turn: {warnings:?}");
    assert!(warnings[0].contains("image"), "{}", warnings[0]);
    assert!(warnings[0].contains("test"), "{}", warnings[0]);

    // What the record cites is what was sent: the note, not the picture.
    let requests = committed_of(&keeps, |payload| {
        matches!(
            payload,
            servo_agent_plugin_sdk::EventPayload::ModelRequest { .. }
        )
    });
    let Some(servo_agent_plugin_sdk::EventPayload::ModelRequest {
        messages_blob: Some(blob),
        ..
    }) = requests.last()
    else {
        panic!("the last request cites the list it sent: {requests:?}");
    };
    let sent = Message::User {
        content: vec![text_part(note), text_part("what is this?")],
        name: None,
    };
    let stored: serde_json::Value =
        serde_json::from_slice(&captures.bytes(blob)).expect("the change is stored");
    assert_eq!(
        stored,
        serde_json::json!({ "changes": [{ "at": 0, "removed": 1, "messages": [sent] }] })
    );
}

/// The note stands inside the lines around the text, as the file did.
#[tokio::test]
async fn a_file_from_elsewhere_that_a_model_cannot_take_is_left_out_too() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let captures = Arc::new(Captures::default());
    let provider = Plays::new([saying("no picture here", FinishReason::STOP)]);
    let mut session = attaching(&cwd, &keeps, &captures, provider.clone(), None);
    session.settings.reasoning.parts = Some(std::collections::BTreeSet::new());
    let from = Some("acme/app#7".to_owned());
    let input = servo_agent_plugin_sdk::Input::new("what is this?").with_from(from);
    let mut message = super::Accepted::plain(input);
    message.files = vec![png_part()];
    session
        .send_accepted("turn_1".into(), message, None, &CancellationToken::new())
        .await
        .expect("a turn");

    let asked = provider.asked();
    let Message::Outside { content, .. } = &asked[0].messages[0] else {
        panic!("it is not the owner's: {:?}", asked[0].messages);
    };
    let note = "[image shot.png omitted: model test does not accept images]";
    assert_eq!(
        servo_agent_plugin_sdk::outside_words(content),
        [text_part(note), text_part("what is this?")]
    );
    assert_eq!(attachment_warnings(&keeps).len(), 1);
}

/// A PDF is left out the same way, by its own name for the kind.
#[tokio::test]
async fn a_pdf_a_model_cannot_take_is_left_out_naming_pdfs() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let captures = Arc::new(Captures::default());
    let provider = Plays::new([saying("ok", FinishReason::STOP)]);
    let mut session = attaching(
        &cwd,
        &keeps,
        &captures,
        provider.clone(),
        Some(&[super::Part::Image]),
    );
    let earlier = MsgId::from("msg_1");
    session.transcript.push((
        earlier.clone(),
        Message::User {
            content: vec![
                servo_agent_plugin_sdk::ContentPart::Document {
                    media_type: "application/pdf".to_owned(),
                    blob: blob_of(PDF),
                    name: "spec.pdf".to_owned(),
                },
                text_part("read it"),
            ],
            name: None,
        },
    ));

    session
        .send("and?", &CancellationToken::new())
        .await
        .expect("the turn runs");

    assert_eq!(
        provider.asked()[0].messages[0],
        Message::User {
            content: vec![
                text_part("[PDF spec.pdf omitted: model test does not accept PDFs]"),
                text_part("read it")
            ],
            name: None
        }
    );
    assert_eq!(attachment_warnings(&keeps).len(), 1);
}

/// An endpoint that turns a request away, for a model nobody said refuses
/// files, is most likely saying it cannot read this one; the person is told
/// where to say so.
#[tokio::test]
async fn a_refusal_of_a_file_the_config_never_declared_points_at_the_declaration() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let captures = Arc::new(Captures::default());
    let provider = Plays::new([vec![Err(super::Error::Status {
        status: 400,
        message: "image input is not supported".to_owned(),
        retry_after_ms: None,
        api_error: None,
    })]]);
    let mut session = attaching(&cwd, &keeps, &captures, provider, None);

    session
        .send_with(
            "look",
            vec![crate::Attachment::new("shot.png", PNG.to_vec())],
            &CancellationToken::new(),
        )
        .await
        .expect_err("the endpoint refused");

    let warnings = attachment_warnings(&keeps);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].contains("capabilities.parts"),
        "{}",
        warnings[0]
    );
    assert!(warnings[0].contains("test"), "{}", warnings[0]);
}

/// An audio file already in a conversation whose model the catalog lists
/// without audio is left out with a warning that blames the catalog rather
/// than a declaration.
#[tokio::test]
async fn a_catalog_narrowed_model_leaves_audio_out_naming_the_catalog() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let captures = Arc::new(Captures::default());
    let provider = Plays::new([saying("ok", FinishReason::STOP)]);
    let mut session = attaching(
        &cwd,
        &keeps,
        &captures,
        provider.clone(),
        Some(&[super::Part::Image, super::Part::Pdf]),
    );
    session.settings.reasoning.refused_parts =
        [(super::Part::Audio, crate::config::FactSource::Catalog)].into();
    let earlier = MsgId::from("msg_1");
    session.transcript.push((
        earlier.clone(),
        Message::User {
            content: vec![
                servo_agent_plugin_sdk::ContentPart::Audio {
                    media_type: "audio/wav".to_owned(),
                    blob: blob_of(WAV),
                    name: "memo.wav".to_owned(),
                },
                text_part("transcribe"),
            ],
            name: None,
        },
    ));

    session
        .send("and?", &CancellationToken::new())
        .await
        .expect("the turn runs");

    let warnings = attachment_warnings(&keeps);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("audio"), "{}", warnings[0]);
    assert!(warnings[0].contains("catalog"), "{}", warnings[0]);
    assert!(
        !warnings[0].contains("declared not to accept"),
        "{}",
        warnings[0]
    );
}

/// The catalog only rules audio out, so it decided nothing about the image or
/// the PDF an endpoint just refused: the person is still told where to say what
/// the model takes. A failure that is not about the body says nothing.
#[tokio::test]
async fn an_endpoint_refusal_for_a_catalog_narrowed_model_asks_for_a_declaration() {
    for (status, warned) in [(400, 1), (415, 1), (422, 1), (401, 0)] {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let captures = Arc::new(Captures::default());
        let provider = Plays::new([vec![Err(super::Error::Status {
            status,
            message: "bad request".to_owned(),
            retry_after_ms: None,
            api_error: None,
        })]]);
        let mut session = attaching(
            &cwd,
            &keeps,
            &captures,
            provider,
            Some(&[super::Part::Image, super::Part::Pdf]),
        );
        session.settings.reasoning.refused_parts =
            [(super::Part::Audio, crate::config::FactSource::Catalog)].into();

        session
            .send_with(
                "look",
                vec![crate::Attachment::new("shot.png", PNG.to_vec())],
                &CancellationToken::new(),
            )
            .await
            .expect_err("the endpoint refused");

        let warnings = attachment_warnings(&keeps);
        assert_eq!(warnings.len(), warned, "{status}: {warnings:?}");
        assert!(
            warnings.iter().all(|w| w.contains("capabilities.parts")),
            "{status}: {warnings:?}"
        );
    }
}

#[tokio::test]
async fn a_refusal_says_nothing_about_files_when_none_was_sent_or_the_config_declared_them() {
    let cwd = std::env::temp_dir();
    let refused = || {
        Plays::new([vec![Err(super::Error::Status {
            status: 400,
            message: "bad request".to_owned(),
            retry_after_ms: None,
            api_error: None,
        })]])
    };

    // A file went out, but the config said the model takes it: the hint would
    // send the person to a declaration that is already there.
    let keeps = Keeps::default();
    let captures = Arc::new(Captures::default());
    let mut session = attaching(
        &cwd,
        &keeps,
        &captures,
        refused(),
        Some(&[super::Part::Image]),
    );
    session
        .send_with(
            "look",
            vec![crate::Attachment::new("shot.png", PNG.to_vec())],
            &CancellationToken::new(),
        )
        .await
        .expect_err("the endpoint refused");
    assert!(attachment_warnings(&keeps).is_empty());

    // No file went out: the refusal is about something else.
    let keeps = Keeps::default();
    let mut session = attaching(&cwd, &keeps, &captures, refused(), None);
    session
        .send("hello", &CancellationToken::new())
        .await
        .expect_err("the endpoint refused");
    assert!(attachment_warnings(&keeps).is_empty());

    // A status that is not about the request's content.
    let keeps = Keeps::default();
    let provider = Plays::new([vec![Err(super::Error::Status {
        status: 401,
        message: "bad key".to_owned(),
        retry_after_ms: None,
        api_error: None,
    })]]);
    let mut session = attaching(&cwd, &keeps, &captures, provider, None);
    session
        .send_with(
            "look",
            vec![crate::Attachment::new("shot.png", PNG.to_vec())],
            &CancellationToken::new(),
        )
        .await
        .expect_err("the endpoint refused");
    assert!(attachment_warnings(&keeps).is_empty());
}

#[tokio::test]
async fn original_and_post_hook_arguments_run_while_recorded_copies_are_redacted() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let keeps = Keeps::default();
    let provider = Plays::new([
        running("printf 'session-secret' > marker"),
        saying("done", FinishReason::STOP),
    ]);
    let hooks = vec![pointed(
        "appender",
        servo_agent_plugin_sdk::HookPoint::ToolBefore,
        |event: &mut TestEvent<'_>| {
            let TestEvent::ToolBefore { call } = event else {
                panic!("asked at another point");
            };
            call.args.command.push_str("; printf 'post-hook' >> marker");
            Ok(TestOutcome::Continue)
        },
    )];
    let mut session = session_watched(cwd.path(), &keeps, provider, hooks);
    session.set_redaction(test_redaction());
    session
        .send("run it", &CancellationToken::new())
        .await
        .expect("the turn runs");

    let written = std::fs::read_to_string(cwd.path().join("marker")).expect("marker exists");
    assert_eq!(
        written, "session-secretpost-hook",
        "the hook's rewritten arguments are what the shell ran"
    );
    let all_events = serde_json::to_string(&keeps.events()).expect("events serialize");
    assert!(!all_events.contains("session-secret"), "{all_events}");
    assert!(
        all_events.contains("printf '[redacted]' > marker; printf 'post-hook' >> marker"),
        "{all_events}"
    );
    let transcript = serde_json::to_string(
        &session
            .transcript
            .entries()
            .iter()
            .map(|entry| entry.message.clone())
            .collect::<Vec<_>>(),
    )
    .expect("the transcript serializes");
    assert!(!transcript.contains("session-secret"), "{transcript}");
    assert!(transcript.contains("[redacted]"), "{transcript}");
}

struct ReversePolicy;

impl servo_agent_plugin_sdk::ContextPolicy for ReversePolicy {
    fn id(&self) -> &str {
        "reverse"
    }

    fn view(&self, snapshot: &servo_agent_plugin_sdk::SessionSnapshot) -> Vec<Message> {
        let mut messages = snapshot.messages.clone();
        messages.reverse();
        messages
    }
}

struct ClosureRefresher<F>(F);

impl<F> super::SessionRefresher for ClosureRefresher<F>
where
    F: Fn(&SessionSettings) -> super::Result<super::SessionRefresh> + Send + Sync,
{
    fn refresh(
        &self,
        settings: &SessionSettings,
        _: super::Registering,
    ) -> super::Result<super::SessionRefresh> {
        (self.0)(settings)
    }
}

struct ToldWhatFor(Arc<Mutex<Vec<super::Registering>>>, std::path::PathBuf);

impl super::SessionRefresher for ToldWhatFor {
    fn refresh(
        &self,
        _: &SessionSettings,
        registering: super::Registering,
    ) -> super::Result<super::SessionRefresh> {
        self.0.lock().expect("lock").push(registering);
        Ok(refresh(&self.1, reload_prompt("before")))
    }
}

#[tokio::test]
async fn a_changed_config_is_told_apart_from_a_reload_that_was_asked_for() {
    let cwd = tempfile::tempdir().expect("tempdir");
    let (mut session, _) = knowing_a_key(cwd.path(), "before");
    let told = Arc::new(Mutex::new(Vec::new()));
    session.set_refresher(Arc::new(ToldWhatFor(
        Arc::clone(&told),
        cwd.path().to_path_buf(),
    )));

    session.reload().await.expect("reloads");
    session.apply_config().await.expect("applies");

    assert_eq!(
        *told.lock().expect("lock"),
        [super::Registering::Anew, super::Registering::Changed]
    );
}

fn reload_prompt(text: &str) -> crate::prompt::Prompt {
    futures::FutureExt::now_or_never(crate::prompt::render(
        &PromptEnv::new("linux", "x86_64", "."),
        &servo_agent_plugin_sdk::Contributions::default(),
        &[],
        SYSTEM_PROMPT_WARN_LIMIT,
    ))
    .expect("a prompt with nothing to wait for renders at once")
    .with_text(text)
}

fn refresh(cwd: &Path, prompt: crate::prompt::Prompt) -> super::SessionRefresh {
    super::SessionRefresh {
        prompt,
        provider: Arc::new(UnusedProvider),
        reasoning: crate::config::ReasoningProfile::default(),
        shell: Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(cwd)),
        hooks: Vec::new(),
        hook_timeouts: super::BTreeMap::new(),
        plugins: vec![servo_agent_plugin_sdk::PluginRef::new(
            "core".to_owned(),
            "2.0.0".to_owned(),
        )],
        context_policy: Arc::new(ReversePolicy),
        providers: None,
        redaction: crate::plugins::RedactionBoundary::default(),
        api: "chat_completions".to_owned(),
        executor: "none".to_owned(),
        commands: Vec::new(),
        run_commands: Vec::new(),
        later_commands: Vec::new(),
        dispatcher: None,
        slash_commands: Vec::new(),
        name_sources: Vec::new(),
        opening_texts: Vec::new(),
        approval: None,
        permissions: None,
        review: None,
        warnings: Vec::new(),
        ignored: Vec::new(),
        on_commit: None,
    }
}

struct ReloadNew;

#[async_trait]
impl servo_agent_plugin_sdk::Command for ReloadNew {
    fn spec(&self) -> servo_agent_plugin_sdk::CommandSpec {
        servo_agent_plugin_sdk::CommandSpec::new("reload-new", "a reloaded command", "help")
    }

    async fn invoke(
        &self,
        _: servo_agent_plugin_sdk::Invocation,
        _: servo_agent_plugin_sdk::CommandIo,
    ) -> super::Result<i32> {
        Ok(0)
    }
}

fn reload_new_command() -> Vec<servo_agent_plugin_sdk::RegisteredCommand> {
    vec![servo_agent_plugin_sdk::RegisteredCommand::from_command(
        "test",
        0,
        servo_agent_plugin_sdk::CommandSpec::new("reload-new", "a reloaded command", "help"),
        Arc::new(ReloadNew),
    )]
}

/// A session that already knows `resolved-key`, the way one that switched
/// model and back does, with a refresher handing out a boundary that does not.
fn knowing_a_key(cwd: &Path, prompt: &'static str) -> (Session, Keeps) {
    let keeps = Keeps::default();
    let mut session = Session::start(
        settings(cwd),
        reload_prompt("before"),
        Arc::new(UnusedProvider),
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(cwd)),
        Emitter::new(Arc::new(keeps.clone())),
    );
    session.set_redaction(test_redaction().with_seeds(["resolved-key"]));
    let cwd = cwd.to_path_buf();
    session.set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
        let mut fresh = refresh(&cwd, reload_prompt(prompt));
        fresh.redaction = test_redaction().with_seeds(["configured-key"]);
        fresh.commands = reload_new_command();
        Ok(fresh)
    })));
    (session, keeps)
}

/// A reload brings the entries the config holds now, and leaves what the owner
/// chose for this session as it was.
#[tokio::test]
async fn a_reload_takes_up_the_permissions_the_config_holds_now() {
    use crate::config::{CommandRule, PermissionsConfig};
    use servo_agent_plugin_sdk::{
        CommandGlob, PermissionMode, PermissionPattern, PermissionVerdict,
    };

    let cwd = tempfile::tempdir().expect("temp dir");
    let mut session = Session::start(
        settings(cwd.path()),
        reload_prompt("before"),
        Arc::new(UnusedProvider),
        Shell::new(
            Arc::new(LocalExecutor::new()),
            ShellSettings::new(cwd.path()),
        ),
        Emitter::new(Arc::new(DiscardEvents)),
    );
    let permissions = Arc::new(crate::permissions::Permissions::default());
    session.set_permissions(Arc::clone(&permissions));
    permissions
        .remember(&[PermissionPattern::command("npm install")])
        .expect("an answer");
    permissions.choose(PermissionMode::Manual).expect("a mode");
    let at = cwd.path().to_path_buf();
    session.set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
        let mut fresh = refresh(&at, reload_prompt("after"));
        fresh.permissions = Some(PermissionsConfig {
            commands: vec![CommandRule {
                glob: CommandGlob::parse("git push").expect("a glob"),
                verdict: PermissionVerdict::Ask,
                source: None,
                from_project: false,
            }],
            ..PermissionsConfig::default()
        });
        Ok(fresh)
    })));

    session.reload().await.expect("the reload succeeds");

    let report = permissions.report(false);
    assert_eq!(report.entries.len(), 1);
    assert_eq!(report.entries[0].pattern.pattern, "git push");
    assert_eq!(report.answers.len(), 1);
    assert_eq!(report.mode, PermissionMode::Manual);
}

#[tokio::test]
async fn a_reload_keeps_the_secret_values_the_session_already_knew() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let (mut session, _) = knowing_a_key(cwd.path(), "after");
    let fanout = crate::events::Fanout::new(
        Arc::new(DiscardEvents),
        Arc::new(DiscardEvents),
        8,
        Vec::new(),
    );
    let dispatcher = Arc::new(
        crate::dispatch::Dispatcher::start(
            None,
            None,
            &reload_new_command(),
            Emitter::new(Arc::clone(&fanout) as Arc<dyn crate::EventSink>),
            None,
        )
        .expect("a dispatcher starts"),
    );
    session.settings.dispatcher = Some(Arc::clone(&dispatcher));

    session.reload().await.expect("the reload succeeds");

    assert_eq!(
        session.redaction.redact_text("resolved-key configured-key"),
        "[redacted] [redacted]"
    );
    crate::dispatch::tests::call(
        &dispatcher,
        "reload-new",
        &["resolved-key"],
        &crate::dispatch::tests::no_call(&dispatcher),
    )
    .await;
    let recorded = serde_json::to_string(&fanout.committed()).expect("events serialize");
    assert!(recorded.contains("[redacted]"), "{recorded}");
    assert!(!recorded.contains("resolved-key"), "{recorded}");
}

/// The tool's text says what a long command becomes, so a reload that brings the `job`
/// command changes it, for the session and for a copy made afterwards.
#[tokio::test]
async fn a_reload_that_brings_jobs_changes_what_the_tool_says_of_a_long_command() {
    use servo_agent_plugin_sdk::DefaultTimeout::{BecomesJob, Kills};
    let cwd = tempfile::tempdir().expect("temp dir");
    let (mut session, _) = knowing_a_key(cwd.path(), "after");
    let dispatcher = crate::dispatch::Dispatcher::start(
        None,
        None,
        &reload_new_command(),
        Emitter::new(Arc::new(Keeps::default())),
        None,
    );
    session.settings.dispatcher = Some(Arc::new(dispatcher.expect("a dispatcher starts")));
    let seed = session.aside_seed();
    assert_eq!(
        session.request_tools(),
        super::ToolDefinition::bash_with_timeout(Kills(120))
    );
    let path = cwd.path().to_path_buf();
    session.set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
        let mut fresh = refresh(&path, reload_prompt("after"));
        fresh.commands = vec![servo_agent_plugin_sdk::RegisteredCommand::from_command(
            "test",
            0,
            servo_agent_plugin_sdk::CommandSpec::new("job", "run in the background", "help"),
            Arc::new(ReloadNew),
        )];
        Ok(fresh)
    })));

    session.reload().await.expect("the reload succeeds");

    let worded = super::ToolDefinition::bash_with_timeout(BecomesJob(120));
    assert_eq!(session.request_tools(), worded);
    assert_eq!(seed.get().expect("published").tools, worded);
}

/// Revoking `always` in config and reloading has to stop the next request
/// from being approved on the old policy.
#[tokio::test]
async fn a_reload_changes_who_answers_the_requests_that_follow() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let mut session = Session::start(
        settings(cwd.path()),
        reload_prompt("before"),
        Arc::new(UnusedProvider),
        Shell::new(
            Arc::new(LocalExecutor::new()),
            ShellSettings::new(cwd.path()),
        ),
        Emitter::new(Arc::new(Keeps::default())),
    );
    let always =
        servo_agent_plugin_sdk::ApprovalReport::new(servo_agent_plugin_sdk::ApprovalPolicy::Always);
    session.set_approvals(always.clone());
    let handle = session.approvals();
    let path = cwd.path().to_path_buf();
    let never =
        servo_agent_plugin_sdk::ApprovalReport::new(servo_agent_plugin_sdk::ApprovalPolicy::Never)
            .with_asks(always.asks)
            .with_roots(always.roots.clone())
            .with_hosts(always.hosts.clone());
    let refreshed_approval = never.clone();
    session.set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
        let mut fresh = refresh(&path, reload_prompt("after"));
        fresh.approval = Some(refreshed_approval.clone());
        Ok(fresh)
    })));

    session.reload().await.expect("the reload succeeds");

    assert_eq!(
        handle.report(),
        never,
        "the handle a frontend holds sees it"
    );
}

/// A copy of the session is built from what the session asks the model with,
/// so a reload that changes the prompt, the plugins and what the model is
/// shown changes what a copy made afterwards is built from.
#[tokio::test]
async fn a_reload_changes_what_a_copy_of_the_session_is_built_from() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let mut session = Session::start(
        settings(cwd.path()),
        reload_prompt("before"),
        Arc::new(UnusedProvider),
        Shell::new(
            Arc::new(LocalExecutor::new()),
            ShellSettings::new(cwd.path()),
        ),
        Emitter::new(Arc::new(Keeps::default())),
    );
    let seed = session.aside_seed();
    let first = seed.get().expect("published when the session was opened");
    assert_eq!(first.prompt.text(), "before");
    assert_eq!(first.context_policy.id(), "identity");
    let path = cwd.path().to_path_buf();
    session.set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
        Ok(refresh(&path, reload_prompt("after")))
    })));

    session.reload().await.expect("the reload succeeds");

    let reloaded = seed.get().expect("published again");
    assert_eq!(reloaded.prompt.text(), "after");
    assert_eq!(reloaded.context_policy.id(), "reverse");
    assert_eq!(reloaded.settings.plugins[0].version, "2.0.0");
}

#[tokio::test]
async fn a_reloaded_prompt_is_redacted_with_the_values_already_known() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let (mut session, _) = knowing_a_key(cwd.path(), "use resolved-key");

    let report = session.reload().await.expect("the reload succeeds");

    assert_eq!(session.prompt().text(), "use [redacted]");
    assert_eq!(
        report.system_prompt_sha256,
        crate::hash::sha256_hex(b"use [redacted]")
    );
}

#[tokio::test]
async fn a_reload_to_a_set_with_no_redactor_keeps_redacting_what_the_session_knew() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let (mut session, _) = knowing_a_key(cwd.path(), "unused");
    // What the host builds its executor and child hosting from, before the
    // session ever sees the refresh.
    let handed = Arc::new(Mutex::new(crate::plugins::RedactionBoundary::default()));
    let kept = Arc::clone(&handed);
    let cwd_path = cwd.path().to_path_buf();
    session.set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
        let mut fresh = refresh(&cwd_path, reload_prompt("use resolved-key"));
        // The redactor's plugin was disabled, so nothing came with one.
        fresh.redaction =
            crate::plugins::RedactionBoundary::default().with_seeds(["configured-key"]);
        *kept.lock().expect("the lock") = fresh.redaction.clone();
        Ok(fresh)
    })));

    session.reload().await.expect("the reload succeeds");

    assert_eq!(session.prompt().text(), "use [redacted]");
    for boundary in [&session.redaction, &*handed.lock().expect("the lock")] {
        assert_eq!(
            boundary.redact_text("resolved-key configured-key"),
            "[redacted] [redacted]"
        );
    }
}

/// A session on `low` and `high`, defaulting to `high`, whose reload
/// resolves to `reloaded` served by `provider`.
fn reloading_to(
    cwd: &Path,
    keeps: &Keeps,
    reloaded: crate::config::ReasoningProfile,
    provider: Arc<dyn Provider>,
) -> Session {
    let mut set = settings(cwd);
    set.reasoning = reasoning_profile(Some("high"), &["low", "high"]);
    let mut session = session_with_settings(cwd, keeps, set, Arc::new(UnusedProvider));
    let cwd = cwd.to_path_buf();
    session.set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
        // The prompt the session started with, so these tests see only what the
        // reload does to the model's profile and not the cache note a changed
        // prompt adds.
        let mut fresh = refresh(
            &cwd,
            futures::FutureExt::now_or_never(crate::prompt::render(
                &PromptEnv::new("linux", "x86_64", "."),
                &servo_agent_plugin_sdk::Contributions::default(),
                &[],
                SYSTEM_PROMPT_WARN_LIMIT,
            ))
            .expect("a prompt with nothing to wait for renders at once"),
        );
        fresh.reasoning = reloaded.clone();
        fresh.provider = Arc::clone(&provider);
        Ok(fresh)
    })));
    session
}

fn reasoning_changes(keeps: &Keeps) -> Vec<Option<String>> {
    committed(keeps)
        .into_iter()
        .filter_map(|event| match event.payload {
            servo_agent_plugin_sdk::EventPayload::ReasoningChanged { reasoning_effort } => {
                Some(reasoning_effort.map(|effort| effort.to_string()))
            }
            _ => None,
        })
        .collect()
}

/// What a reload protects is not named any more, by a completion or by a message.
#[tokio::test]
async fn a_reload_replaces_what_the_names_of_a_message_may_not_reach() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let posed = |protected: &str| {
        let policy = servo_agent_plugin_sdk::NetworkPolicy::default();
        let executor = Posed("posed", policy, vec![cwd.path().join(protected)]);
        Shell::new(Arc::new(executor), ShellSettings::new(cwd.path()))
    };
    let mut session = Session::start(
        settings(cwd.path()),
        reload_prompt("before"),
        Arc::new(UnusedProvider),
        posed("a.txt"),
        Emitter::new(Arc::new(Keeps::default())),
    );
    let mut fresh = refresh(cwd.path(), reload_prompt("after"));
    fresh.shell = posed("b.txt");
    let fresh = std::sync::Mutex::new(Some(fresh));
    session.set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
        Ok(fresh.lock().unwrap().take().expect("one reload"))
    })));
    let handles = session.lookup();
    let protected = || handles.here().folder.protected;
    assert_eq!(protected(), [cwd.path().join("a.txt")]);
    session.reload().await.expect("reloads");
    assert_eq!(protected(), [cwd.path().join("b.txt")]);
}

/// An executor that only reports the confinement it was given.
struct Posed(
    &'static str,
    servo_agent_plugin_sdk::NetworkPolicy,
    Vec<std::path::PathBuf>,
);

impl servo_agent_plugin_sdk::Executor for Posed {
    fn id(&self) -> &str {
        self.0
    }

    fn info(&self) -> servo_agent_plugin_sdk::ExecutorInfo {
        servo_agent_plugin_sdk::ExecutorInfo::new(true, "posed")
    }

    fn posture(&self) -> servo_agent_plugin_sdk::SandboxPosture {
        let mut posture = LocalExecutor::new().posture();
        posture.executor = self.0.to_owned();
        posture.network = self.1.clone();
        posture.protected_paths.clone_from(&self.2);
        posture
    }

    fn spawn(
        &self,
        _: servo_agent_plugin_sdk::SpawnSpec,
    ) -> super::Result<Box<dyn servo_agent_plugin_sdk::ExecChild>> {
        unreachable!("no command runs")
    }
}

fn policy(
    mode: servo_agent_plugin_sdk::NetworkMode,
    allow: &[&str],
    deny: &[&str],
) -> servo_agent_plugin_sdk::NetworkPolicy {
    let hosts = |names: &[&str]| {
        names
            .iter()
            .map(|name| servo_agent_plugin_sdk::HostPort::parse(name).expect("a host"))
            .collect()
    };
    servo_agent_plugin_sdk::NetworkPolicy::default()
        .with_mode(mode)
        .with_allow(hosts(allow))
        .with_deny(hosts(deny))
}

/// The warnings of a reload that moves a session confined as `before` to
/// `after`, with the host warning about `host`.
async fn reload_warnings(
    before: Posed,
    after: Posed,
    host: &[&str],
) -> servo_agent_plugin_sdk::ReloadReport {
    let cwd = tempfile::tempdir().expect("temp dir");
    let shell =
        |executor: Posed, cwd: &Path| Shell::new(Arc::new(executor), ShellSettings::new(cwd));
    let mut session = Session::start(
        settings(cwd.path()),
        reload_prompt("before"),
        Arc::new(UnusedProvider),
        shell(before, cwd.path()),
        Emitter::new(Arc::new(DiscardEvents)),
    );
    let path = cwd.path().to_path_buf();
    let host: Vec<servo_agent_plugin_sdk::Warning> = host
        .iter()
        .map(|line| servo_agent_plugin_sdk::Warning::new(*line, "a host warning has its own hint"))
        .collect();
    let (name, network) = (after.0, after.1);
    session.set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
        // The prompt stays the same: a reload that changes it also warns about
        // the cache, which is not what these tests are about.
        let mut fresh = refresh(&path, reload_prompt("before"));
        fresh.shell = shell(Posed(name, network.clone(), Vec::new()), &path);
        fresh.warnings.clone_from(&host);
        fresh.ignored = host
            .iter()
            .filter(|warning| warning.message.ends_with("is ignored"))
            .cloned()
            .collect();
        Ok(fresh)
    })));
    session.reload().await.expect("a warning never stops it")
}

/// A reload that waited for a turn to end has nobody to hand its report to.
#[tokio::test]
async fn a_reload_that_nobody_waits_for_says_what_needs_attention() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let keeps = Keeps::default();
    let session = Session::start(
        settings(cwd.path()),
        reload_prompt("before"),
        Arc::new(UnusedProvider),
        Shell::new(
            Arc::new(Posed(
                "tight",
                policy(servo_agent_plugin_sdk::NetworkMode::Off, &[], &[]),
                Vec::new(),
            )),
            ShellSettings::new(cwd.path()),
        ),
        Emitter::new(Arc::new(keeps.clone())),
    );
    session.config_applied(
        servo_agent_plugin_sdk::ReloadReport::new(
            servo_agent_plugin_sdk::Sha256Hex::new("abc"),
            servo_agent_plugin_sdk::BlobRef::new("sha256:abc"),
        )
        .with_attention(vec![servo_agent_plugin_sdk::Warning::new(
            "a setting is ignored",
            "remove it",
        )]),
    );
    let said = keeps.events().into_iter().any(|event| {
        matches!(&event.payload, servo_agent_plugin_sdk::protocol::EventPayload::Warning { message, .. }
            if message == "a setting is ignored")
    });
    assert!(said);
}

#[tokio::test]
async fn a_reload_reports_the_hosts_warnings_and_a_changed_confinement() {
    use servo_agent_plugin_sdk::NetworkMode::{Allowlist, Off};
    let report = reload_warnings(
        Posed("tight", policy(Off, &[], &[]), Vec::new()),
        Posed(
            "loose",
            policy(Allowlist, &["a.test:443", "b.test"], &["c.test"]),
            Vec::new(),
        ),
        &["a plugin warned", "a setting is ignored"],
    )
    .await;
    let messages = |warnings: &[servo_agent_plugin_sdk::Warning]| -> Vec<String> {
        warnings
            .iter()
            .map(|warning| warning.message.clone())
            .collect()
    };
    let confinement = [
        "the sandbox executor changed from tight to loose",
        "the sandbox network policy changed from off to \
             allowlist, allow a.test:443 b.test, deny c.test",
    ];
    assert_eq!(
        messages(&report.warnings),
        [
            &["a plugin warned", "a setting is ignored"][..],
            &confinement
        ]
        .concat()
    );
    assert_eq!(
        messages(&report.attention),
        [&["a setting is ignored"][..], &confinement].concat()
    );
    assert!(
        report
            .warnings
            .iter()
            .all(|warning| !warning.hint.is_empty())
    );
}

#[tokio::test]
async fn a_reload_that_keeps_the_confinement_warns_about_nothing() {
    let same = || {
        let off = policy(servo_agent_plugin_sdk::NetworkMode::Off, &[], &[]);
        Posed("tight", off, Vec::new())
    };
    let report = reload_warnings(same(), same(), &[]).await;
    assert_eq!(
        report.warnings,
        Vec::<servo_agent_plugin_sdk::Warning>::new()
    );
    assert_eq!(
        report.attention,
        Vec::<servo_agent_plugin_sdk::Warning>::new()
    );
}

struct Reloaded;

#[async_trait]
impl servo_agent_plugin_sdk::SlashCommand for Reloaded {
    fn name(&self) -> &str {
        "reloaded"
    }
    fn summary(&self) -> &str {
        "rebuilt by a reload"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Testing")
    }
    async fn run(
        &self,
        _: &str,
        _: &dyn servo_agent_plugin_sdk::FrontendServices,
        _: Arc<dyn servo_agent_plugin_sdk::SessionHandle>,
    ) -> super::Result<()> {
        Ok(())
    }
}

/// A report is data, so it names the rebuilt commands rather than carrying them.
#[tokio::test]
async fn a_reload_reports_the_names_of_the_rebuilt_slash_commands() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let mut session = Session::start(
        settings(cwd.path()),
        reload_prompt("before"),
        Arc::new(UnusedProvider),
        Shell::new(
            Arc::new(LocalExecutor::new()),
            ShellSettings::new(cwd.path()),
        ),
        Emitter::new(Arc::new(Keeps::default())),
    );
    let cwd_path = cwd.path().to_path_buf();
    session.set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
        let mut fresh = refresh(&cwd_path, reload_prompt("after"));
        fresh.slash_commands = vec![Arc::new(
            servo_agent_plugin_sdk::SlashCommandEntry::ordinary(Arc::new(Reloaded)),
        )];
        Ok(fresh)
    })));

    let report = session.reload().await.expect("reloads");

    assert_eq!(report.slash_commands, ["reloaded"]);
}

/// A handle that took a message before the reload finds the skills of after it too.
#[tokio::test]
async fn a_reload_replaces_the_skills_a_message_may_name() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let mut session = Session::start(
        settings(cwd.path()),
        reload_prompt("before"),
        Arc::new(UnusedProvider),
        Shell::new(
            Arc::new(LocalExecutor::new()),
            ShellSettings::new(cwd.path()),
        ),
        Emitter::new(Arc::new(Keeps::default())),
    );
    let skill = || {
        let options = servo_agent_plugin_sdk::SlashCommandOptions::default().with_kind("Skill");
        Arc::new(servo_agent_plugin_sdk::SlashCommandEntry::new(
            Arc::new(Reloaded),
            options,
        ))
    };
    let cwd_path = cwd.path().to_path_buf();
    let left = std::sync::Mutex::new(vec![Vec::new(), vec![skill()]]);
    session.set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
        let mut fresh = refresh(&cwd_path, reload_prompt("after"));
        fresh.slash_commands = left.lock().unwrap().pop().expect("two reloads");
        Ok(fresh)
    })));
    let handles = session.lookup().skills;
    assert!(handles.find("reloaded").is_none());

    session.reload().await.expect("reloads");
    assert!(handles.find("Reloaded").is_some());

    session.reload().await.expect("reloads");
    assert!(handles.find("reloaded").is_none(), "the skill is gone");
}

#[tokio::test]
async fn a_reload_reports_a_command_its_shims_shadow() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let mut session = Session::start(
        settings(cwd.path()),
        reload_prompt("before"),
        Arc::new(UnusedProvider),
        Shell::new(
            Arc::new(LocalExecutor::new()),
            ShellSettings::new(cwd.path()),
        ),
        Emitter::new(Arc::new(DiscardEvents)),
    );
    let dispatcher = crate::dispatch::Dispatcher::start(
        None,
        Some(cwd.path().join("bin")),
        &[],
        Emitter::new(Arc::new(DiscardEvents)),
        None,
    )
    .expect("a dispatcher starts");
    session.settings.dispatcher = Some(Arc::new(dispatcher));
    let path = cwd.path().to_path_buf();
    session.set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
        let mut fresh = refresh(&path, reload_prompt("after"));
        fresh.commands = vec![servo_agent_plugin_sdk::RegisteredCommand::from_command(
            "test",
            0,
            servo_agent_plugin_sdk::CommandSpec::new("env", "shadows env", "help"),
            Arc::new(ReloadNew),
        )];
        Ok(fresh)
    })));

    let warnings = session
        .reload()
        .await
        .expect("the reload succeeds")
        .warnings;

    assert!(
        warnings
            .iter()
            .any(|warning| warning.message.starts_with("the env command shadows ")),
        "{warnings:?}"
    );
}

#[tokio::test]
async fn a_reload_keeps_the_chosen_effort_and_takes_the_new_levels() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let keeps = Keeps::default();
    let reloaded = reasoning_profile(Some("medium"), &["low", "medium"]);
    let mut session = reloading_to(cwd.path(), &keeps, reloaded, Arc::new(UnusedProvider));
    let selector = session.shared_reasoning();
    session.share_reasoning(&selector);
    assert!(session.identity().ensure_created(session.emitter()));
    session
        .set_reasoning(Some("low"))
        .expect("a declared level");

    session.reload().await.expect("the reload succeeds");

    let info = session.reasoning_info();
    assert_eq!(info.effort.as_deref(), Some("low"));
    assert_eq!(info.supported, ["low", "medium"]);
    assert_eq!(selector.get(), info);
    assert_eq!(reasoning_changes(&keeps), [Some("low".to_owned())]);
}

#[tokio::test]
async fn a_reload_withdraws_an_effort_the_model_no_longer_declares() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let keeps = Keeps::default();
    let reloaded = reasoning_profile(Some("high"), &["high"]);
    let mut session = reloading_to(cwd.path(), &keeps, reloaded, Arc::new(UnusedProvider));
    assert!(session.identity().ensure_created(session.emitter()));
    session
        .set_reasoning(Some("low"))
        .expect("a declared level");

    let report = session.reload().await.expect("the reload succeeds");
    let [warning] = &report.warnings[..] else {
        panic!("one warning: {:?}", report.warnings);
    };
    assert!(
        warning
            .message
            .contains("the reasoning effort low was cleared"),
        "{warning:?}"
    );
    assert!(!warning.hint.is_empty(), "{warning:?}");
    assert_eq!(
        report.attention, report.warnings,
        "a cleared effort is kept in sight"
    );

    assert_eq!(session.reasoning_info().effort.as_deref(), Some("high"));
    // The only `reasoning.changed` is the one `set_reasoning` wrote: the
    // withdrawal is part of the reload's own record.
    assert_eq!(reasoning_changes(&keeps), [Some("low".to_owned())]);
    assert!(session.reasoning.is_empty());
    let events = committed(&keeps);
    assert!(super::reasoning_memory(&events).is_empty());
    let folded = crate::fold::fold(events).session.expect("session info");
    assert_eq!(folded.reasoning_effort, None);
}

/// A sink that takes a record unless `refused` says otherwise.
struct Refusing {
    keeps: Keeps,
    refused: fn(&servo_agent_plugin_sdk::EventPayload) -> bool,
}

impl crate::EventSink for Refusing {
    fn write(&self, event: servo_agent_plugin_sdk::Event) -> std::io::Result<()> {
        if (self.refused)(&event.payload) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::StorageFull,
                "the record could not be written",
            ));
        }
        crate::EventSink::write(&self.keeps, event)
    }
}

/// Reload a session on `low` to a model that only declares `high`, writing
/// to a log that refuses what `refused` names.
async fn reload_withdrawing(
    refused: fn(&servo_agent_plugin_sdk::EventPayload) -> bool,
) -> (super::Result<super::ReloadReport>, Session, Keeps) {
    let cwd = tempfile::tempdir().expect("temp dir");
    let keeps = Keeps::default();
    let mut set = settings(cwd.path());
    set.reasoning = reasoning_profile(Some("high"), &["low", "high"]);
    set.reasoning_effort = Some("low".parse().expect("a level"));
    let mut session = Session::start(
        set,
        reload_prompt("before"),
        Arc::new(UnusedProvider),
        Shell::new(
            Arc::new(LocalExecutor::new()),
            ShellSettings::new(cwd.path()),
        ),
        Emitter::new(Arc::new(Refusing {
            keeps: keeps.clone(),
            refused,
        })),
    );
    assert!(session.identity().ensure_created(session.emitter()));
    let cwd_path = cwd.path().to_path_buf();
    session.set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
        let mut fresh = refresh(&cwd_path, reload_prompt("after"));
        fresh.reasoning = reasoning_profile(Some("high"), &["high"]);
        Ok(fresh)
    })));
    (session.reload().await, session, keeps)
}

#[tokio::test]
async fn a_reload_that_withdraws_the_effort_depends_on_one_write() {
    let (reload, session, keeps) = reload_withdrawing(|payload| {
        matches!(
            payload,
            servo_agent_plugin_sdk::EventPayload::ReasoningChanged { .. }
        )
    })
    .await;

    reload.expect("there is no second record to fail");
    assert_eq!(session.prompt().text(), "after");
    let folded = crate::fold::fold(committed(&keeps))
        .session
        .expect("session info");
    assert_eq!(folded.reasoning_effort, None);
}

#[tokio::test]
async fn a_reload_that_cannot_record_the_withdrawal_changes_nothing() {
    let (reload, session, keeps) = reload_withdrawing(|payload| {
        matches!(
            payload,
            servo_agent_plugin_sdk::EventPayload::SessionReloaded { .. }
        )
    })
    .await;

    reload.expect_err("the one record fails");
    assert_eq!(session.prompt().text(), "before");
    assert_eq!(session.reasoning_info().effort.as_deref(), Some("low"));
    let folded = crate::fold::fold(committed(&keeps))
        .session
        .expect("session info");
    assert_eq!(
        folded.reasoning_effort,
        Some("low".parse().expect("a level"))
    );
}

#[tokio::test]
async fn a_reload_to_a_provider_that_cannot_carry_the_effort_is_refused() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let keeps = Keeps::default();
    let reloaded = reasoning_profile(Some("high"), &["low", "high"]);
    let mut session = reloading_to(
        cwd.path(),
        &keeps,
        reloaded,
        Arc::new(RefusingEffortProvider),
    );
    assert!(session.identity().ensure_created(session.emitter()));
    session
        .set_reasoning(Some("low"))
        .expect("a declared level");

    let error = session
        .reload()
        .await
        .expect_err("the encoder refuses the level");

    assert!(error.to_string().contains("cannot carry"), "{error}");
    assert_ne!(session.prompt().text(), "after");
    assert_eq!(session.reasoning_info().effort.as_deref(), Some("low"));
    assert!(
        committed_of(&keeps, |payload| matches!(
            payload,
            servo_agent_plugin_sdk::EventPayload::SessionReloaded { .. }
        ))
        .is_empty()
    );
}

/// The boundary is shared with handles that are already out, so a set that was turned down
/// must not have changed what they take out.
#[tokio::test]
async fn a_refused_reload_leaves_what_the_session_redacts_alone() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let mut session = session_with_settings(
        cwd.path(),
        &Keeps::default(),
        settings(cwd.path()),
        Arc::new(UnusedProvider),
    );
    session.set_redaction(test_redaction().with_seeds(["held-secret"]));
    let folder = cwd.path().to_path_buf();
    session.set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
        let mut fresh = refresh(&folder, reload_prompt("held-secret"));
        fresh.redaction = test_redaction().with_seeds(["other-secret"]);
        fresh.reasoning = reasoning_profile(Some("high"), &["low", "high"]);
        fresh.provider = Arc::new(RefusingEffortProvider);
        Ok(fresh)
    })));

    session.reload().await.expect_err("the level is refused");

    let left = session.redaction.redact_text("other-secret held-secret");
    assert!(left.contains("other-secret"), "{left}");
    assert!(!left.contains("held-secret"), "{left}");
}

#[tokio::test]
async fn an_effort_chosen_before_the_first_message_survives_a_reload_into_the_record() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let keeps = Keeps::default();
    let reloaded = reasoning_profile(None, &["low"]);
    let mut session = reloading_to(cwd.path(), &keeps, reloaded, Arc::new(UnusedProvider));
    session
        .set_reasoning(Some("low"))
        .expect("a declared level");

    session.reload().await.expect("the reload succeeds");
    assert!(session.identity().ensure_created(session.emitter()));

    let created = committed(&keeps);
    assert!(matches!(
        &created[..],
        [event] if matches!(
            &event.payload,
            servo_agent_plugin_sdk::EventPayload::SessionCreated {
                reasoning_effort: Some(effort),
                ..
            } if effort.as_str() == "low"
        )
    ));
}

struct FailsReloaded {
    keeps: Keeps,
}

impl crate::EventSink for FailsReloaded {
    fn write(&self, event: servo_agent_plugin_sdk::Event) -> std::io::Result<()> {
        if matches!(
            event.payload,
            servo_agent_plugin_sdk::EventPayload::SessionReloaded { .. }
        ) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::StorageFull,
                "the reload event could not be recorded",
            ));
        }
        crate::EventSink::write(&self.keeps, event)
    }
}

#[tokio::test]
async fn reload_without_a_refresher_is_refused() {
    let cwd = std::env::temp_dir();
    let mut session = session(&cwd);
    let error = session.reload().await.expect_err("there is no refresher");
    assert!(error.to_string().contains("no reload wiring"), "{error}");
}

#[tokio::test]
async fn a_reload_swaps_state_and_commits_session_reloaded() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let keeps = Keeps::default();
    let mut session = Session::start(
        settings(cwd.path()),
        reload_prompt("before"),
        Arc::new(UnusedProvider),
        Shell::new(
            Arc::new(LocalExecutor::new()),
            ShellSettings::new(cwd.path()),
        ),
        Emitter::new(Arc::new(keeps.clone())),
    );
    assert!(session.identity().ensure_created(session.emitter()));
    let marked = Arc::new(Mutex::new(false));
    let committed_marker = Arc::clone(&marked);
    let cwd_path = cwd.path().to_path_buf();
    session.set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
        let mut fresh = refresh(&cwd_path, reload_prompt("after"));
        let marker = Arc::clone(&committed_marker);
        fresh.on_commit = Some(Box::new(move || {
            *marker.lock().unwrap() = true;
        }));
        Ok(fresh)
    })));
    let report = session.reload().await.expect("the reload succeeds");
    assert_eq!(session.prompt().text(), "after");
    assert_eq!(session.settings.api, "chat_completions");
    assert_eq!(session.settings.executor, "none");
    assert_eq!(session.context_policy.id(), "reverse");
    assert_eq!(session.settings.plugins.len(), 1);
    assert_eq!(session.settings.plugins[0].id, "core");
    assert_eq!(report.plugins[0].version, "2.0.0");
    assert_eq!(
        report.system_prompt_sha256,
        crate::hash::sha256_hex(b"after")
    );
    assert!(*marked.lock().unwrap(), "on_commit ran");
    let reloaded = committed_of(&keeps, |payload| {
        matches!(
            payload,
            servo_agent_plugin_sdk::EventPayload::SessionReloaded { .. }
        )
    });
    assert_eq!(reloaded.len(), 1);
    let servo_agent_plugin_sdk::EventPayload::SessionReloaded {
        system_prompt_sha256,
        plugins,
        ..
    } = &reloaded[0]
    else {
        unreachable!()
    };
    assert_eq!(system_prompt_sha256, &report.system_prompt_sha256);
    assert_eq!(plugins, &report.plugins);
    let folded = crate::fold::fold(committed(&keeps));
    assert_eq!(
        folded.session.expect("session info").system_prompt_sha256,
        report.system_prompt_sha256
    );
}

#[tokio::test]
async fn a_reload_before_the_first_turn_does_not_commit_an_event() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let keeps = Keeps::default();
    let mut session = Session::start(
        settings(cwd.path()),
        reload_prompt("before"),
        Arc::new(UnusedProvider),
        Shell::new(
            Arc::new(LocalExecutor::new()),
            ShellSettings::new(cwd.path()),
        ),
        Emitter::new(Arc::new(keeps.clone())),
    );
    let cwd_path = cwd.path().to_path_buf();
    session.set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
        Ok(refresh(&cwd_path, reload_prompt("after")))
    })));
    session.reload().await.expect("the reload succeeds");
    assert_eq!(session.prompt().text(), "after");
    assert!(committed(&keeps).is_empty(), "no session was started");
}

#[tokio::test]
async fn a_refresh_failure_keeps_the_old_session_state() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let keeps = Keeps::default();
    let mut session = Session::start(
        settings(cwd.path()),
        reload_prompt("before"),
        Arc::new(UnusedProvider),
        Shell::new(
            Arc::new(LocalExecutor::new()),
            ShellSettings::new(cwd.path()),
        ),
        Emitter::new(Arc::new(keeps.clone())),
    );
    assert!(session.identity().ensure_created(session.emitter()));
    session.set_refresher(Arc::new(ClosureRefresher(|_: &SessionSettings| {
        Err(super::Error::Other("the config is broken".to_owned()))
    })));
    let error = session.reload().await.expect_err("the refresh fails");
    assert!(
        error.to_string().contains("the config is broken"),
        "{error}"
    );
    assert_eq!(session.prompt().text(), "before");
    assert_eq!(session.settings.plugins.len(), 0);
    assert!(
        committed_of(&keeps, |payload| {
            matches!(
                payload,
                servo_agent_plugin_sdk::EventPayload::SessionReloaded { .. }
            )
        })
        .is_empty()
    );
}

/// A session on a prompt of `text`, with its cell shared and nothing run yet.
fn sharing(cwd: &Path, text: &str) -> (Session, super::SharedContext) {
    let mut session = Session::start(
        settings(cwd),
        reload_prompt(text),
        Arc::new(UnusedProvider),
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(cwd)),
        Emitter::new(Arc::new(Keeps::default())),
    );
    let shared = super::SharedContext::default();
    session.share_context(&shared);
    (session, shared)
}

/// The prompt the next request carries is published with the sizes it measured,
/// so a surface can show it without asking a session that may be mid-turn.
#[tokio::test]
async fn a_session_publishes_the_prompt_it_runs_with_and_what_each_part_costs() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let (session, shared) = sharing(cwd.path(), "You are servo.");
    let report = shared.prompt().expect("the prompt is published");
    assert_eq!(report.text, "You are servo.");
    let measured: Vec<_> = session
        .prompt()
        .sizes()
        .iter()
        .map(|size| (size.id.clone(), size.bytes, size.tokens))
        .collect();
    let published: Vec<_> = report
        .contributions
        .iter()
        .map(|size| (size.id.clone(), size.bytes, size.tokens))
        .collect();
    assert_eq!(published, measured);
    assert!(!published.is_empty(), "the prompt has a base to measure");
    assert_eq!(
        report.total_tokens,
        super::estimate_tokens("You are servo.".len())
    );
    assert_eq!(report.base_tokens, session.prompt().base_tokens());
    assert_eq!(report.base_budget_tokens, super::BASE_PROMPT_MAX_TOKENS);
    assert_eq!(report.system_prompt_warn_limit, SYSTEM_PROMPT_WARN_LIMIT);
    assert_eq!(report.warning, None);
    let bash = servo_agent_plugin_sdk::ToolDefinition::bash();
    let bytes = serde_json::to_vec(&bash[0])
        .expect("a tool serializes")
        .len();
    let tools: Vec<_> = report
        .tools
        .iter()
        .map(|tool| (tool.id.as_str(), tool.bytes, tool.tokens))
        .collect();
    assert_eq!(
        tools,
        [(
            servo_agent_plugin_sdk::BASH_TOOL_NAME,
            bytes,
            super::estimate_tokens(bytes)
        )]
    );
}

/// A value the session's redaction knows is redacted from the published prompt as it
/// is from a request, so the page cannot show what the model is never sent.
#[tokio::test]
async fn a_known_secret_is_redacted_from_the_published_prompt() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let mut session = Session::start(
        settings(cwd.path()),
        reload_prompt("deploy with key-12345-abcde please"),
        Arc::new(UnusedProvider),
        Shell::new(
            Arc::new(LocalExecutor::new()),
            ShellSettings::new(cwd.path()),
        ),
        Emitter::new(Arc::new(Keeps::default())),
    );
    session.set_redaction(test_redaction().with_seeds(["key-12345-abcde"]));
    let shared = super::SharedContext::default();
    session.share_context(&shared);
    let report = shared.prompt().expect("published");
    assert_eq!(report.text, "deploy with [redacted] please");
}

/// The published ranges are found in the text as redacted, so a secret that
/// changed a block's length does not shift the names under it.
#[tokio::test]
async fn the_published_sections_follow_the_redacted_text() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let prompt = crate::prompt::render_with(
        &PromptEnv::new("linux", "x86_64", "."),
        &servo_agent_plugin_sdk::Contributions::default(),
        &[],
        SYSTEM_PROMPT_WARN_LIMIT,
        Some("deploy with key-12345-abcde please"),
    )
    .await;
    let mut session = Session::start(
        settings(cwd.path()),
        prompt,
        Arc::new(UnusedProvider),
        Shell::new(
            Arc::new(LocalExecutor::new()),
            ShellSettings::new(cwd.path()),
        ),
        Emitter::new(Arc::new(Keeps::default())),
    );
    session.set_redaction(
        crate::plugins::RedactionBoundary::new(
            Some(Arc::new(
                servo_agent_plugin_sdk::redaction::PatternRedactor::new(),
            )),
            None,
        )
        .with_seeds(["key-12345-abcde"]),
    );
    let shared = super::SharedContext::default();
    session.share_context(&shared);

    let report = shared.prompt().expect("published");
    let [base, closing] = report.sections.as_slice() else {
        panic!("a base and a closing line: {:?}", report.sections);
    };
    assert_eq!(
        &report.text[base.start..base.end],
        "deploy with [redacted] please"
    );
    assert_eq!(&report.text[closing.end..], "\n[redacted 1 secret(s)]");
}

/// Nothing is published until a cell is shared, and the cell reports that it has
/// nothing rather than a prompt of no text.
#[tokio::test]
async fn a_cell_with_no_session_behind_it_has_no_prompt() {
    let shared = super::SharedContext::default();
    assert_eq!(shared.prompt(), None);
    let cwd = tempfile::tempdir().expect("temp dir");
    let session = Session::start(
        settings(cwd.path()),
        reload_prompt("before"),
        Arc::new(UnusedProvider),
        Shell::new(
            Arc::new(LocalExecutor::new()),
            ShellSettings::new(cwd.path()),
        ),
        Emitter::new(Arc::new(Keeps::default())),
    );
    assert_eq!(session.prompt().text(), "before");
    assert_eq!(shared.prompt(), None, "a cell the session never saw");
}

/// A prompt over the warn limit publishes the warning a person is told at start.
#[tokio::test]
async fn a_prompt_over_the_warn_limit_publishes_its_warning() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let mut session = Session::start(
        settings(cwd.path()),
        crate::prompt::render(
            &PromptEnv::new("linux", "x86_64", "."),
            &servo_agent_plugin_sdk::Contributions::default(),
            &[],
            1,
        )
        .await
        .with_text("a prompt well over one token"),
        Arc::new(UnusedProvider),
        Shell::new(
            Arc::new(LocalExecutor::new()),
            ShellSettings::new(cwd.path()),
        ),
        Emitter::new(Arc::new(Keeps::default())),
    );
    let shared = super::SharedContext::default();
    session.share_context(&shared);
    let report = shared.prompt().expect("the prompt is published");
    assert_eq!(report.system_prompt_warn_limit, 1);
    let warning = report.warning.expect("the prompt is over its limit");
    assert!(
        warning.contains("budgets.system_prompt_warn_limit"),
        "{warning}"
    );
    assert_eq!(
        report.warning_hint.as_deref(),
        Some(crate::SYSTEM_PROMPT_WARN_HINT)
    );
    assert_eq!(Some(warning), session.prompt().budget_warning());
}

/// A session started without tools sends the prompt alone, so it reports no tool
/// schema, including when the tools were turned off after the cell was shared.
#[tokio::test]
async fn a_session_without_tools_publishes_no_tool_schema() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let (mut session, shared) = sharing(cwd.path(), "before");
    assert_eq!(shared.prompt().expect("published").tools.len(), 1);
    session.disable_tools();
    let report = shared.prompt().expect("published again");
    assert!(report.tools.is_empty(), "{:?}", report.tools);
    assert_eq!(report.text, "before");
}

/// A reload that rebuilt the prompt publishes the rebuilt one, because the cell is
/// what a surface reads and the session it describes has moved on.
#[tokio::test]
async fn a_reload_publishes_the_prompt_it_rebuilt() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let (mut session, shared) = sharing(cwd.path(), "before");
    let path = cwd.path().to_path_buf();
    session.set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
        Ok(refresh(&path, reload_prompt("after the reload")))
    })));
    session.reload().await.expect("the reload succeeds");
    let report = shared.prompt().expect("published");
    assert_eq!(report.text, "after the reload");
    assert_eq!(report.total_tokens, session.prompt().total_tokens());
}

/// A reload that fails leaves the old prompt in force, so it leaves the old
/// prompt published.
#[tokio::test]
async fn a_failed_reload_leaves_the_published_prompt_alone() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let (mut session, shared) = sharing(cwd.path(), "before");
    session.set_refresher(Arc::new(ClosureRefresher(|_: &SessionSettings| {
        Err(super::Error::Other("the config is broken".to_owned()))
    })));
    session.reload().await.expect_err("the refresh fails");
    assert_eq!(shared.prompt().expect("published").text, "before");
}

#[tokio::test]
async fn a_commit_failure_aborts_a_prepared_existing_dispatcher() {
    let cwd = tempfile::tempdir().expect("temp dir");
    #[cfg(unix)]
    std::fs::set_permissions(
        cwd.path(),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .expect("the runtime directory is private");
    let bin = cwd.path().join("bin");
    let old_commands = vec![servo_agent_plugin_sdk::RegisteredCommand::from_command(
        "test",
        0,
        servo_agent_plugin_sdk::CommandSpec::new("old-command", "old", "help"),
        Arc::new(ReloadNew),
    )];
    let dispatcher = crate::dispatch::Dispatcher::start_at(
        cwd.path().join("dispatch.sock"),
        None,
        Some(bin.clone()),
        &old_commands,
        Emitter::new(Arc::new(DiscardEvents)),
        None,
    )
    .expect("a dispatcher starts");
    let mut set = settings(cwd.path());
    set.dispatcher = Some(Arc::new(dispatcher));
    let keeps = Keeps::default();
    let mut session = Session::start(
        set,
        reload_prompt("before"),
        Arc::new(UnusedProvider),
        Shell::new(
            Arc::new(LocalExecutor::new()),
            ShellSettings::new(cwd.path()),
        ),
        Emitter::new(Arc::new(FailsReloaded {
            keeps: keeps.clone(),
        })),
    );
    assert!(session.identity().ensure_created(session.emitter()));
    let new_commands = reload_new_command();
    let cwd_path = cwd.path().to_path_buf();
    session.set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
        let mut fresh = refresh(&cwd_path, reload_prompt("after"));
        fresh.commands = new_commands.clone();
        Ok(fresh)
    })));
    let error = session.reload().await.expect_err("the commit fails");
    assert!(
        error.to_string().contains("could not be recorded"),
        "{error}"
    );
    assert_eq!(session.prompt().text(), "before");
    assert!(bin.join("old-command").symlink_metadata().is_ok());
    assert!(bin.join("reload-new").symlink_metadata().is_err());
    assert_eq!(
        session
            .settings
            .dispatcher
            .as_ref()
            .expect("the old dispatcher stays")
            .commands(),
        ["old-command"]
    );
}

#[tokio::test]
async fn a_fresh_dispatcher_is_activated_only_after_commit() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let bin = cwd.path().join("bin");
    let keeps = Keeps::default();
    let mut session = Session::start(
        settings(cwd.path()),
        reload_prompt("before"),
        Arc::new(UnusedProvider),
        Shell::new(
            Arc::new(LocalExecutor::new()),
            ShellSettings::new(cwd.path()),
        ),
        Emitter::new(Arc::new(keeps.clone())),
    );
    assert!(session.identity().ensure_created(session.emitter()));
    let commands = reload_new_command();
    let bin_path = bin.clone();
    let socket = Arc::new(Mutex::new(None::<std::path::PathBuf>));
    let socket_cell = Arc::clone(&socket);
    session.set_refresher(Arc::new(ClosureRefresher(
        move |settings: &SessionSettings| {
            let dispatcher = crate::dispatch::Dispatcher::prepare(
                Some(settings.session_id.clone()),
                Some(bin_path.clone()),
                &commands,
                Emitter::new(Arc::new(DiscardEvents)),
                None,
            )
            .expect("a dispatcher prepares");
            *socket_cell.lock().unwrap() = Some(dispatcher.socket().to_path_buf());
            let mut fresh = refresh(&bin_path, reload_prompt("after"));
            fresh.dispatcher = Some(Arc::new(dispatcher));
            Ok(fresh)
        },
    )));
    session.reload().await.expect("the reload succeeds");
    assert!(session.settings.dispatcher.is_some());
    let socket = socket.lock().unwrap().clone().expect("socket recorded");
    assert!(socket.exists(), "the fresh socket is bound");
    assert!(bin.join("reload-new").symlink_metadata().is_ok());
    let refreshed = session.settings.dispatcher.as_ref().unwrap();
    assert_eq!(refreshed.commands(), ["reload-new"]);
    session.end(EndReason::Completed).await.expect("ends");
    drop(session);
    assert!(!socket.exists());
    assert!(bin.join("reload-new").symlink_metadata().is_err());
}

#[tokio::test]
async fn a_fresh_dispatcher_rolls_back_when_commit_fails() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let bin = cwd.path().join("bin");
    let keeps = Keeps::default();
    let mut session = Session::start(
        settings(cwd.path()),
        reload_prompt("before"),
        Arc::new(UnusedProvider),
        Shell::new(
            Arc::new(LocalExecutor::new()),
            ShellSettings::new(cwd.path()),
        ),
        Emitter::new(Arc::new(FailsReloaded {
            keeps: keeps.clone(),
        })),
    );
    assert!(session.identity().ensure_created(session.emitter()));
    let commands = reload_new_command();
    let bin_path = bin.clone();
    let socket = Arc::new(Mutex::new(None::<std::path::PathBuf>));
    let socket_cell = Arc::clone(&socket);
    session.set_refresher(Arc::new(ClosureRefresher(
        move |settings: &SessionSettings| {
            let dispatcher = crate::dispatch::Dispatcher::prepare(
                Some(settings.session_id.clone()),
                Some(bin_path.clone()),
                &commands,
                Emitter::new(Arc::new(DiscardEvents)),
                None,
            )
            .expect("a dispatcher prepares");
            *socket_cell.lock().unwrap() = Some(dispatcher.socket().to_path_buf());
            let mut fresh = refresh(&bin_path, reload_prompt("after"));
            fresh.dispatcher = Some(Arc::new(dispatcher));
            Ok(fresh)
        },
    )));
    let error = session.reload().await.expect_err("the commit fails");
    assert!(
        error.to_string().contains("could not be recorded"),
        "{error}"
    );
    assert_eq!(session.prompt().text(), "before");
    assert!(session.settings.dispatcher.is_none());
    let socket = socket.lock().unwrap().clone().expect("socket recorded");
    assert!(!socket.exists(), "{}", socket.display());
    assert!(bin.join("reload-new").symlink_metadata().is_err());
}

/// A shim that connects while the reload's last pieces are being installed
/// must not run a command: the redaction boundary and what the host hands its
/// children may still be the old ones.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reload_admits_no_command_until_everything_is_installed() {
    for first_dispatcher in [false, true] {
        let cwd = tempfile::tempdir().expect("temp dir");
        let bin = cwd.path().join("bin");
        let start = |prepare: bool| {
            let commands = reload_new_command();
            let emitter = Emitter::new(Arc::new(DiscardEvents));
            let bin = Some(bin.clone());
            Arc::new(
                if prepare {
                    crate::dispatch::Dispatcher::prepare(None, bin, &commands, emitter, None)
                } else {
                    crate::dispatch::Dispatcher::start(None, bin, &commands, emitter, None)
                }
                .expect("a dispatcher"),
            )
        };
        let mut set = settings(cwd.path());
        let existing = (!first_dispatcher).then(|| start(false));
        set.dispatcher = existing.clone();
        let fresh_dispatcher = first_dispatcher.then(|| start(true));
        let dispatcher = existing.or_else(|| fresh_dispatcher.clone()).expect("one");
        let mut session = Session::start(
            set,
            reload_prompt("before"),
            Arc::new(UnusedProvider),
            Shell::new(
                Arc::new(LocalExecutor::new()),
                ShellSettings::new(cwd.path()),
            ),
            Emitter::new(Arc::new(DiscardEvents)),
        );
        let during = Arc::new(Mutex::new(None));
        let heard = Arc::clone(&during);
        let socket = dispatcher.socket().to_path_buf();
        let token = crate::dispatch::tests::no_call(&dispatcher);
        let cwd_path = cwd.path().to_path_buf();
        session.set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
            let mut fresh = refresh(&cwd_path, reload_prompt("after"));
            fresh.commands = reload_new_command();
            fresh.dispatcher = fresh_dispatcher.clone();
            let (socket, token, heard) = (socket.clone(), token.clone(), Arc::clone(&heard));
            fresh.on_commit = Some(Box::new(move || {
                *heard.lock().expect("the lock") = crate::dispatch::tests::call_blocking(
                    &socket,
                    "reload-new",
                    &token,
                    std::time::Duration::from_millis(500),
                );
            }));
            Ok(fresh)
        })));

        session.reload().await.expect("the reload succeeds");

        let during = during.lock().expect("the lock").take();
        match during {
            // A first dispatcher is not accepting yet, so nothing answers.
            None => assert!(first_dispatcher, "a live dispatcher always answers"),
            Some(reply) => assert!(reply.contains("reloading"), "{reply}"),
        }
        let after = crate::dispatch::tests::call(
            &dispatcher,
            "reload-new",
            &[],
            &crate::dispatch::tests::no_call(&dispatcher),
        )
        .await;
        assert!(
            after.iter().any(|frame| frame["result"]["exit_code"] == 0),
            "{after:?}"
        );
    }
}

#[tokio::test]
async fn a_reload_records_the_api_and_executor_the_session_moved_to() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let keeps = Keeps::default();
    let mut session = session_with_settings(
        cwd.path(),
        &keeps,
        settings(cwd.path()),
        Arc::new(UnusedProvider),
    );
    assert!(session.identity().ensure_created(session.emitter()));
    let cwd_path = cwd.path().to_path_buf();
    session.set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
        let mut fresh = refresh(&cwd_path, reload_prompt("after"));
        fresh.api = "other_api".to_owned();
        fresh.executor = "other_executor".to_owned();
        Ok(fresh)
    })));

    session.reload().await.expect("the reload succeeds");

    let folded = crate::fold::fold(committed(&keeps))
        .session
        .expect("session info");
    assert_eq!(folded.api, "other_api");
    assert_eq!(folded.executor, "other_executor");
}

/// One of everything a snapshot keeps besides the transcript, as the loop,
/// the dispatcher, and a resume commit it.
fn commit_history(emitter: &Emitter) {
    let turn = servo_agent_plugin_sdk::TurnId::from("turn_past");
    let req = servo_agent_plugin_sdk::ReqId::from("req_past");
    let kind = servo_agent_plugin_sdk::ErrorKind::new(servo_agent_plugin_sdk::ErrorKind::CONNECT);
    emitter.commit(servo_agent_plugin_sdk::CommittedPayload::TurnStarted {
        turn_id: turn.clone(),
    });
    emitter.commit(servo_agent_plugin_sdk::CommittedPayload::ModelRetry {
        req_id: req.clone(),
        attempt: 1,
        max_attempts: None,
        error_kind: kind.clone(),
        status: None,
        retry_in_ms: 1,
        message: None,
    });
    emitter.commit(servo_agent_plugin_sdk::CommittedPayload::ModelError {
        req_id: req,
        error_kind: kind,
        status: None,
        message: "no route".to_owned(),
    });
    emitter.commit(servo_agent_plugin_sdk::CommittedPayload::Warning {
        code: "test".to_owned(),
        message: "something to know".to_owned(),
        hint: Some("try again".to_owned()),
    });
    emitter.commit(servo_agent_plugin_sdk::CommittedPayload::CommandReaped {
        pid: 7,
        outcome: servo_agent_plugin_sdk::ReapOutcome::Stopped,
        reason: None,
        session_id: None,
    });
    emitter.commit(servo_agent_plugin_sdk::CommittedPayload::ContextEdit {
        edit: servo_agent_plugin_sdk::ContextEdit::new(
            servo_agent_plugin_sdk::ContextOp::Pin,
            vec![servo_agent_plugin_sdk::MsgId::from("msg_past")],
            None,
        ),
    });
    emitter.commit(servo_agent_plugin_sdk::CommittedPayload::TurnFinished {
        turn_id: turn,
        reason: servo_agent_plugin_sdk::TurnReason::Error,
        stopped_by: None,
    });
}

fn assert_history_matches(
    seen: &servo_agent_plugin_sdk::SessionSnapshot,
    events: Vec<servo_agent_plugin_sdk::Event>,
) {
    let folded = crate::fold::fold(events);
    assert!(!folded.turns.is_empty());
    assert_eq!(seen.turns, folded.turns);
    assert_eq!(seen.warnings, folded.warnings);
    assert_eq!(seen.model_errors, folded.model_errors);
    assert_eq!(seen.retries, folded.retries);
    assert_eq!(seen.reaped, folded.reaped);
    assert!(!folded.edits.is_empty(), "the edit is part of the history");
    assert_eq!(seen.edits, folded.edits);
}

#[tokio::test]
async fn a_context_policy_sees_the_history_the_log_folds_to() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let keeps = Keeps::default();
    let session = session_with_settings(
        cwd.path(),
        &keeps,
        settings(cwd.path()),
        Arc::new(UnusedProvider),
    );
    assert!(session.identity().ensure_created(session.emitter()));
    commit_history(session.emitter());

    let seen = session.context_snapshot();

    assert_history_matches(&seen, committed(&keeps));
    assert_eq!(seen.messages, session.messages());
    assert_eq!(seen.ids.len(), seen.messages.len());
}

#[tokio::test]
async fn a_resumed_session_shows_its_context_policy_the_earlier_history() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let keeps = Keeps::default();
    let first = session_with_settings(
        cwd.path(),
        &keeps,
        settings(cwd.path()),
        Arc::new(UnusedProvider),
    );
    assert!(first.identity().ensure_created(first.emitter()));
    commit_history(first.emitter());
    let earlier = committed(&keeps);
    drop(first);

    let resumed_log = Keeps::default();
    let resumed = Session::resume(
        settings(cwd.path()),
        reload_prompt("resumed"),
        Arc::new(UnusedProvider),
        Shell::new(
            Arc::new(LocalExecutor::new()),
            ShellSettings::new(cwd.path()),
        ),
        Emitter::new(Arc::new(resumed_log.clone())),
        &crate::recover::StoredLog::new(earlier.clone()),
        ResumeFindings::default(),
    );
    commit_history(resumed.emitter());

    let all = earlier.into_iter().chain(committed(&resumed_log)).collect();
    assert_history_matches(&resumed.context_snapshot(), all);
}

#[tokio::test]
async fn a_resumed_transcript_matches_the_live_one() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let keeps = Keeps::default();
    let first = session_with_settings(
        cwd.path(),
        &keeps,
        settings(cwd.path()),
        Arc::new(UnusedProvider),
    );
    assert!(first.identity().ensure_created(first.emitter()));
    commit_history(first.emitter());
    let live = first.context_snapshot();
    let earlier = committed(&keeps);
    drop(first);

    let resumed = Session::resume(
        settings(cwd.path()),
        reload_prompt("resumed"),
        Arc::new(UnusedProvider),
        Shell::new(
            Arc::new(LocalExecutor::new()),
            ShellSettings::new(cwd.path()),
        ),
        Emitter::new(Arc::new(Keeps::default())),
        &crate::recover::StoredLog::new(earlier),
        ResumeFindings::default(),
    );
    let replayed = resumed.context_snapshot();
    assert_eq!(replayed.messages, live.messages);
    assert_eq!(replayed.ids, live.ids);
    assert_eq!(replayed.last_message_id, live.last_message_id);
    assert_eq!(replayed.turns, live.turns);
    assert_eq!(replayed.warnings, live.warnings);
    assert_eq!(replayed.model_errors, live.model_errors);
    assert_eq!(replayed.retries, live.retries);
    assert_eq!(replayed.reaped, live.reaped);
    assert_eq!(replayed.edits, live.edits);
    assert_eq!(replayed.approvals, live.approvals);
    assert_eq!(replayed.questions, live.questions);
}

#[tokio::test]
async fn history_the_log_refused_is_not_shown_to_a_context_policy() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let keeps = Keeps::default();
    let session = Session::start(
        settings(cwd.path()),
        reload_prompt("before"),
        Arc::new(UnusedProvider),
        Shell::new(
            Arc::new(LocalExecutor::new()),
            ShellSettings::new(cwd.path()),
        ),
        Emitter::new(Arc::new(Refusing {
            keeps: keeps.clone(),
            refused: |payload| {
                matches!(
                    payload,
                    servo_agent_plugin_sdk::EventPayload::Warning { .. }
                )
            },
        })),
    );

    commit_history(session.emitter());

    let seen = session.context_snapshot();
    assert!(seen.warnings.is_empty(), "{:?}", seen.warnings);
    // What landed before the failure is still there.
    assert_eq!(seen.model_errors, ["connect: no route"]);
}

/// What the task that drives a session does when a frontend steers: leave the
/// input in the inbox. A hook does it here, at the point the test names, so the
/// input arrives at a moment of the turn the test chooses.
struct Steered {
    session: Session,
    /// What each offer was told: the turn that will read it, or `None` once
    /// the inbox was shut and a frontend would have had to queue it.
    answers: Arc<Mutex<Vec<Option<servo_agent_plugin_sdk::TurnId>>>>,
}

/// Input as a person types it into a running turn.
fn typed(text: &str) -> crate::steer::Accepted {
    crate::steer::Accepted::plain(servo_agent_plugin_sdk::Input::new(text))
}

/// Close the session's inbox and give the words of what no turn read.
fn unread(session: &Session) -> Vec<String> {
    session
        .steering()
        .close()
        .into_iter()
        .map(|steered| steered.input.text)
        .collect()
}

fn steered_at(
    cwd: &Path,
    keeps: &Keeps,
    provider: Arc<dyn Provider>,
    point: servo_agent_plugin_sdk::HookPoint,
    inputs: &'static [&'static str],
    hooks: Vec<servo_agent_plugin_sdk::RegisteredHook>,
) -> Steered {
    let inbox: Arc<std::sync::OnceLock<crate::steer::Steering>> = Arc::default();
    let answers: Arc<Mutex<Vec<Option<servo_agent_plugin_sdk::TurnId>>>> = Arc::default();
    let offered = std::sync::atomic::AtomicBool::new(false);
    let (seat, told) = (Arc::clone(&inbox), Arc::clone(&answers));
    let steerer = pointed("steerer", point, move |_: &mut TestEvent<'_>| {
        if !offered.swap(true, std::sync::atomic::Ordering::SeqCst)
            && let Some(steering) = seat.get()
        {
            for input in inputs {
                let answer = steering.offer(typed(input), |_, _| Ok(())).ok();
                told.lock().expect("no test poisons the lock").push(answer);
            }
        }
        Ok(TestOutcome::Continue)
    });
    let mut all = vec![steerer];
    all.extend(hooks);
    let session = session_watched(cwd, keeps, provider, all);
    inbox
        .set(session.steering())
        .expect("the inbox is seated once");
    Steered { session, answers }
}

/// The type of each committed event, in order, without the identity record
/// every session opens its log with.
fn kinds(keeps: &Keeps) -> Vec<String> {
    committed(keeps)
        .into_iter()
        .map(|event| {
            serde_json::to_value(&event.payload).expect("an event serializes")["type"]
                .as_str()
                .expect("an event names its type")
                .to_owned()
        })
        .filter(|kind| kind != "session.created")
        .collect()
}

/// The text and the `steered` flag of each user message the log committed.
fn said_by_the_person(keeps: &Keeps) -> Vec<(String, bool)> {
    committed_of(keeps, on_input)
        .into_iter()
        .map(|payload| {
            let servo_agent_plugin_sdk::EventPayload::UserMessage {
                content, steered, ..
            } = payload
            else {
                unreachable!("filtered to user messages");
            };
            let [servo_agent_plugin_sdk::ContentPart::Text { text }] = &content[..] else {
                panic!("one text part: {content:?}");
            };
            (text.clone(), steered)
        })
        .collect()
}

/// Input left while the model is being asked is read before the turn can end,
/// even when the reply being written would have been the last: it is answered
/// inside the turn it was steered into rather than becoming a turn of its own.
#[tokio::test]
async fn input_steered_while_the_model_answers_is_answered_inside_the_same_turn() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([
        saying("first", FinishReason::STOP),
        saying("second", FinishReason::STOP),
    ]);
    let Steered {
        mut session,
        answers,
    } = steered_at(
        &cwd,
        &keeps,
        provider.clone(),
        servo_agent_plugin_sdk::HookPoint::ModelRequest,
        &["use the v2 api"],
        Vec::new(),
    );

    let turn = session
        .send("hello", &CancellationToken::new())
        .await
        .expect("the turn runs");

    assert_eq!(turn.reason, servo_agent_plugin_sdk::TurnReason::Completed);
    assert!(
        answers.lock().unwrap()[0].is_some(),
        "the inbox was open, so the offer was taken"
    );
    assert_eq!(
        kinds(&keeps),
        [
            "user.message",
            "turn.started",
            "model.request",
            "model.response",
            "user.message",
            "model.request",
            "model.response",
            "turn.finished",
        ],
        "one turn, two rounds, and the steered message between them"
    );
    assert_eq!(
        said_by_the_person(&keeps),
        [
            ("hello".to_owned(), false),
            ("use the v2 api".to_owned(), true)
        ]
    );
    let asked = provider.asked();
    let [
        Message::User { .. },
        Message::Assistant { blocks, .. },
        Message::User {
            content: steered, ..
        },
    ] = &asked[1].messages[..]
    else {
        panic!("the second request: {:?}", asked[1].messages);
    };
    assert_eq!(
        servo_agent_plugin_sdk::Message::assistant_blocks(blocks.clone()).text(),
        "first"
    );
    assert_eq!(
        steered,
        &[servo_agent_plugin_sdk::ContentPart::Text {
            text: "use the v2 api".to_owned()
        }],
        "the model reads the steered words on its next request"
    );
}

/// Steered input lands between rounds, after every call of the reply before it
/// has its result, so a reply's calls are never split by words the model has
/// not seen.
#[tokio::test]
async fn steered_input_waits_for_the_results_of_the_calls_before_it() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([running("true"), saying("done", FinishReason::STOP)]);
    let Steered { mut session, .. } = steered_at(
        &cwd,
        &keeps,
        provider.clone(),
        servo_agent_plugin_sdk::HookPoint::ToolBefore,
        &["and then run the tests"],
        Vec::new(),
    );

    let turn = session
        .send("build it", &CancellationToken::new())
        .await
        .expect("the turn runs");

    assert_eq!(turn.reason, servo_agent_plugin_sdk::TurnReason::Completed);
    assert_eq!(
        kinds(&keeps),
        [
            "user.message",
            "turn.started",
            "model.request",
            "model.response",
            "tool.started",
            "tool.finished",
            "user.message",
            "model.request",
            "model.response",
            "turn.finished",
        ],
        "the steered message follows the call's result and precedes the next request"
    );
    let asked = provider.asked();
    assert!(
        matches!(
            &asked[1].messages[..],
            [
                Message::User { .. },
                Message::Assistant { .. },
                Message::Tool { .. },
                Message::User { .. }
            ]
        ),
        "{:?}",
        asked[1].messages
    );
}

/// A reply with no calls is the turn's last once it is decided: an input that
/// arrives after that point is refused, so the frontend queues it instead of
/// the turn finishing with words it never read.
#[tokio::test]
async fn input_offered_once_the_last_reply_is_decided_is_refused() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([saying("only", FinishReason::STOP)]);
    let Steered {
        mut session,
        answers,
    } = steered_at(
        &cwd,
        &keeps,
        provider.clone(),
        servo_agent_plugin_sdk::HookPoint::ModelResponse,
        &["too late"],
        Vec::new(),
    );

    let turn = session
        .send("hello", &CancellationToken::new())
        .await
        .expect("the turn runs");

    assert_eq!(turn.reason, servo_agent_plugin_sdk::TurnReason::Completed);
    assert_eq!(
        *answers.lock().unwrap(),
        [None],
        "the inbox was already shut when the reply was being recorded"
    );
    assert_eq!(committed_of(&keeps, on_request).len(), 1, "no second round");
    assert_eq!(said_by_the_person(&keeps), [("hello".to_owned(), false)]);
    assert!(
        session.steering().close().is_empty(),
        "a refused input is not left behind in the inbox"
    );
}

/// Steered words are the person's words, so they cross the same redaction
/// boundary as the message that opened the turn.
#[tokio::test]
async fn steered_input_is_redacted_before_the_log_and_the_model_see_it() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([
        saying("first", FinishReason::STOP),
        saying("second", FinishReason::STOP),
    ]);
    let Steered {
        mut session,
        answers: _,
    } = steered_at(
        &cwd,
        &keeps,
        provider.clone(),
        servo_agent_plugin_sdk::HookPoint::ModelRequest,
        &["the key is session-secret"],
        Vec::new(),
    );
    session.set_redaction(test_redaction());

    session
        .send("hello", &CancellationToken::new())
        .await
        .expect("the turn runs");

    assert_eq!(
        said_by_the_person(&keeps)[1],
        ("the key is [redacted]".to_owned(), true)
    );
    let sent = serde_json::to_string(&provider.asked()[1].messages).unwrap();
    assert!(!sent.contains("session-secret"), "{sent}");
}

/// A `user_message` hook that refuses a steered input ends the turn the way it
/// ends one at its start: nothing is committed for the refused words, and what
/// was waiting behind them is left for the frontend's task to queue.
#[tokio::test]
async fn a_hook_that_refuses_steered_input_stops_the_turn_and_leaves_the_rest() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([saying("first", FinishReason::STOP)]);
    let gate = pointed(
        "gate",
        servo_agent_plugin_sdk::HookPoint::UserMessage,
        |event: &mut TestEvent<'_>| match event {
            TestEvent::UserMessage { input } if input.contains("forbidden") => {
                Ok(TestOutcome::Stop {
                    reason: "not allowed".to_owned(),
                })
            }
            _ => Ok(TestOutcome::Continue),
        },
    );
    let Steered {
        mut session,
        answers: _,
    } = steered_at(
        &cwd,
        &keeps,
        provider,
        servo_agent_plugin_sdk::HookPoint::ModelRequest,
        &["fine", "forbidden", "after"],
        vec![gate],
    );

    let turn = session
        .send("hello", &CancellationToken::new())
        .await
        .expect("a stopped turn is not a failure");

    assert_eq!(turn.reason, servo_agent_plugin_sdk::TurnReason::Stopped);
    assert_eq!(
        turn.stopped_by.as_ref().map(|who| who.reason.as_str()),
        Some("not allowed"),
        "a stop at the round boundary says who ended the turn too"
    );
    assert_eq!(
        said_by_the_person(&keeps),
        [("hello".to_owned(), false), ("fine".to_owned(), true)],
        "the refused input and the one behind it were not committed"
    );
    let closing = committed_of(&keeps, |payload| {
        matches!(
            payload,
            servo_agent_plugin_sdk::EventPayload::SteerRefused { .. }
                | servo_agent_plugin_sdk::EventPayload::TurnFinished { .. }
        )
    });
    let [
        servo_agent_plugin_sdk::EventPayload::SteerRefused { turn_id: refused },
        servo_agent_plugin_sdk::EventPayload::TurnFinished {
            turn_id,
            reason,
            stopped_by,
            ..
        },
    ] = &closing[..]
    else {
        panic!("one refused steer and one ending: {closing:?}");
    };
    assert_eq!(
        refused, turn_id,
        "the surface is told the turn whose line was refused"
    );
    assert_eq!(*reason, servo_agent_plugin_sdk::TurnReason::Stopped);
    assert_eq!(
        stopped_by,
        &Some(servo_agent_plugin_sdk::StoppedBy::new(
            "gate".to_owned(),
            "not allowed".to_owned()
        ))
    );
    assert_eq!(
        unread(&session),
        ["after"],
        "what waited behind the refused input is still there to be queued"
    );
}

/// The answer is the last reply, so whether it was cut off is the last reply's
/// to say: a reply the limit cut off is followed by another when steered input
/// arrived, and the flag does not outlive it.
#[tokio::test]
async fn only_the_last_reply_of_a_steered_turn_says_whether_it_was_cut_off() {
    for (replies, cut) in [
        (
            [
                saying("cut off", FinishReason::LENGTH),
                saying("done", FinishReason::STOP),
            ],
            false,
        ),
        (
            [
                saying("fine", FinishReason::STOP),
                saying("cut off", FinishReason::LENGTH),
            ],
            true,
        ),
    ] {
        let cwd = std::env::temp_dir();
        let keeps = Keeps::default();
        let Steered { mut session, .. } = steered_at(
            &cwd,
            &keeps,
            Plays::new(replies),
            servo_agent_plugin_sdk::HookPoint::ModelRequest,
            &["keep going"],
            Vec::new(),
        );

        let turn = session
            .send("hello", &CancellationToken::new())
            .await
            .expect("the turn runs");

        assert_eq!(turn.reason, servo_agent_plugin_sdk::TurnReason::Completed);
        assert_eq!(session.last_reply_truncated(), cut);
    }
}

/// A cancel that lands while a `user_message` hook runs leaves the hook
/// unfinished, so the input is not committed as though it had: it goes back as
/// it was typed, for the turn that follows to run through the hooks properly.
#[tokio::test]
async fn steered_input_whose_hook_was_cancelled_is_restored_not_committed() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let cancel = CancellationToken::new();
    let trigger = cancel.clone();
    let gate = pointed(
        "gate",
        servo_agent_plugin_sdk::HookPoint::UserMessage,
        move |event: &mut TestEvent<'_>| {
            if let TestEvent::UserMessage { input } = event
                && input.contains("steer me")
            {
                input.push_str(" (rewritten)");
                trigger.cancel();
            }
            Ok(TestOutcome::Continue)
        },
    );
    let Steered { mut session, .. } = steered_at(
        &cwd,
        &keeps,
        Plays::new([saying("first", FinishReason::STOP)]),
        servo_agent_plugin_sdk::HookPoint::ModelRequest,
        &["steer me"],
        vec![gate],
    );

    let turn = session
        .send("hello", &cancel)
        .await
        .expect("an interrupted turn is not a failure");

    assert_eq!(turn.reason, servo_agent_plugin_sdk::TurnReason::Interrupted);
    assert_eq!(said_by_the_person(&keeps), [("hello".to_owned(), false)]);
    assert_eq!(
        unread(&session),
        ["steer me"],
        "the words as they were typed, not as the unfinished hook left them"
    );
}

/// A cancel that lands while the opening hooks run ends the turn before its
/// input is committed, rather than after the hook left it rewritten.
#[tokio::test]
async fn a_turn_cancelled_while_its_opening_user_message_hook_runs_commits_no_input() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let cancel = CancellationToken::new();
    let trigger = cancel.clone();
    let gate = pointed(
        "gate",
        servo_agent_plugin_sdk::HookPoint::UserMessage,
        move |event: &mut TestEvent<'_>| {
            if let TestEvent::UserMessage { input } = event {
                input.push_str(" (rewritten)");
                trigger.cancel();
            }
            Ok(TestOutcome::Continue)
        },
    );
    let mut session = session_watched(&cwd, &keeps, Arc::new(UnusedProvider), vec![gate]);

    let turn = session
        .send("hello", &cancel)
        .await
        .expect("an interrupted turn is not a failure");

    assert_eq!(turn.reason, servo_agent_plugin_sdk::TurnReason::Interrupted);
    assert!(said_by_the_person(&keeps).is_empty());
    assert!(committed_of(&keeps, on_request).is_empty());
    assert_eq!(kinds(&keeps), ["turn.started", "turn.finished"]);
}

/// The same for a cancel from the `turn_start` hook: no input is committed and
/// the `user_message` hook has nothing left to bend.
#[tokio::test]
async fn a_turn_cancelled_while_its_turn_start_hook_runs_commits_no_input() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let cancel = CancellationToken::new();
    let trigger = cancel.clone();
    let gate = pointed(
        "gate",
        servo_agent_plugin_sdk::HookPoint::TurnStart,
        move |_: &mut TestEvent<'_>| {
            trigger.cancel();
            Ok(TestOutcome::Continue)
        },
    );
    let mut session = session_watched(&cwd, &keeps, Arc::new(UnusedProvider), vec![gate]);

    let turn = session
        .send("hello", &cancel)
        .await
        .expect("an interrupted turn is not a failure");

    assert_eq!(turn.reason, servo_agent_plugin_sdk::TurnReason::Interrupted);
    assert!(said_by_the_person(&keeps).is_empty());
    assert_eq!(kinds(&keeps), ["turn.started", "turn.finished"]);
}

/// Nobody would say again what the harness said, so a turn that is interrupted before it
/// reads that keeps it for the next one.
#[tokio::test]
async fn a_developer_turn_cancelled_before_it_reads_its_words_keeps_them() {
    let cwd = std::env::temp_dir();
    for early in [true, false] {
        let keeps = Keeps::default();
        let cancel = CancellationToken::new();
        let trigger = cancel.clone();
        let gate = pointed(
            "gate",
            servo_agent_plugin_sdk::HookPoint::TurnStart,
            move |_: &mut TestEvent<'_>| {
                trigger.cancel();
                Ok(TestOutcome::Continue)
            },
        );
        let mut session = session_watched(&cwd, &keeps, Arc::new(UnusedProvider), vec![gate]);
        if early {
            cancel.cancel();
        }

        let trigger = servo_agent_plugin_sdk::WakeTrigger::Plugin {
            plugin: "watcher".to_owned(),
            cause: "because you asked".to_owned(),
            asked: Some("Open a pull request".to_owned()),
        };
        let turn = session
            .send_developer_as(
                servo_agent_plugin_sdk::TurnId::from("turn_wake"),
                "a job settled",
                Some(trigger),
                &cancel,
            )
            .await
            .expect("an interrupted turn is not a failure");

        assert_eq!(turn.reason, servo_agent_plugin_sdk::TurnReason::Interrupted);
        assert_eq!(
            kinds(&keeps),
            ["developer.message", "turn.started", "turn.finished"],
            "cancelled before it began: {early}"
        );
        let wished = keeps.events().into_iter().any(|event| {
            matches!(
                event.payload,
                servo_agent_plugin_sdk::EventPayload::DeveloperMessage {
                    trigger: Some(servo_agent_plugin_sdk::WakeTrigger::Plugin {
                        asked: Some(_),
                        ..
                    }),
                    ..
                }
            )
        });
        assert!(!wished, "a click that came to nothing excuses no command");
    }
}

/// Which messages were steered in is something the log says and the transcript
/// does not, so the context a command reads has to carry it: a caller looking for
/// where the last turn began must not stop at one, live or after a resume.
#[tokio::test]
async fn a_steered_message_is_marked_in_the_context_live_and_after_a_resume() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let keeps = Keeps::default();
    let Steered { mut session, .. } = steered_at(
        cwd.path(),
        &keeps,
        Plays::new([
            saying("first", FinishReason::STOP),
            saying("second", FinishReason::STOP),
        ]),
        servo_agent_plugin_sdk::HookPoint::ModelRequest,
        &["use the v2 api"],
        Vec::new(),
    );
    session
        .send("hello", &CancellationToken::new())
        .await
        .expect("the turn runs");

    let marks = |session: &Session| -> Vec<(std::borrow::Cow<'static, str>, bool)> {
        session
            .context_entries()
            .into_iter()
            .map(|entry| (entry.role, entry.steered))
            .collect()
    };
    let expected = [
        ("user".into(), false),
        ("assistant".into(), false),
        ("user".into(), true),
        ("assistant".into(), false),
    ];
    assert_eq!(marks(&session), expected, "live");

    let resumed = Session::resume(
        settings(cwd.path()),
        reload_prompt("resumed"),
        Arc::new(UnusedProvider),
        Shell::new(
            Arc::new(LocalExecutor::new()),
            ShellSettings::new(cwd.path()),
        ),
        Emitter::new(Arc::new(Keeps::default())),
        &crate::recover::StoredLog::new(committed(&keeps)),
        ResumeFindings::default(),
    );
    assert_eq!(marks(&resumed), expected, "after a resume");
}

/// A turn that is cancelled does not read what was steered into it: the words
/// stay in the inbox, uncommitted, for the task that drives the session to
/// queue as a turn of their own.
#[tokio::test]
async fn input_a_cancelled_turn_never_read_stays_in_the_inbox() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let cancel = CancellationToken::new();
    let trigger = cancel.clone();
    // At the reply rather than the request: the hook chain does not call a
    // plugin once the turn is cancelled, so cancelling at the request would
    // stop the input being left at all.
    let canceller = pointed(
        "canceller",
        servo_agent_plugin_sdk::HookPoint::ModelResponse,
        move |_: &mut TestEvent<'_>| {
            trigger.cancel();
            Ok(TestOutcome::Continue)
        },
    );
    let provider = Plays::new([saying("first", FinishReason::STOP)]);
    let Steered {
        mut session,
        answers: _,
    } = steered_at(
        &cwd,
        &keeps,
        provider,
        servo_agent_plugin_sdk::HookPoint::ModelRequest,
        &["left unread"],
        vec![canceller],
    );

    let turn = session
        .send("hello", &cancel)
        .await
        .expect("an interrupted turn is not a failure");

    assert_eq!(turn.reason, servo_agent_plugin_sdk::TurnReason::Interrupted);
    assert_eq!(said_by_the_person(&keeps), [("hello".to_owned(), false)]);
    assert_eq!(unread(&session), ["left unread"]);
}

/// What an edit of a message removes is what it counts: an assistant message
/// that made a call is sized with the call's arguments and its result, and the
/// result has no entry of its own.
#[tokio::test]
async fn a_message_that_made_a_call_is_sized_with_its_result_and_the_result_has_no_entry() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([
        running("printf 'from the command'"),
        saying("done", FinishReason::STOP),
    ]);
    let mut session = session_with(&cwd, &keeps, provider);
    session
        .send("run it", &CancellationToken::new())
        .await
        .expect("the turn runs");

    let entries = session.context_entries();

    let roles: Vec<&str> = entries.iter().map(|entry| &*entry.role).collect();
    assert_eq!(roles, ["user", "assistant", "assistant"]);
    let transcript = session.messages();
    let (arguments, result) = match (&transcript[1], &transcript[2]) {
        (Message::Assistant { .. }, Message::Tool { .. }) => (
            transcript[1].tool_calls()[0].arguments_raw.len(),
            transcript[2].text().len(),
        ),
        other => panic!("a call and its result: {other:?}"),
    };
    assert_eq!(entries[0].bytes, "run it".len());
    assert_eq!(
        entries[1].bytes,
        arguments + result,
        "the call and its result"
    );
    assert_eq!(entries[2].bytes, "done".len());
    let output: Vec<usize> = entries.iter().map(|it| it.output_bytes).collect();
    assert!(output[1] > 0 && output[1] < entries[1].bytes, "{output:?}");
    assert_eq!((output[0], output[2]), (0, 0));
}

/// What the model thought goes back with its message where the endpoint takes it, so
/// it fills the window and an edit of the message removes it. Compaction and
/// `context` read this size, and would otherwise report most of a session as kept.
#[tokio::test]
async fn a_message_is_sized_with_its_reasoning_where_that_is_sent_back() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let mut reply = vec![Ok(ModelDelta::Reasoning(ReasoningDelta::new("look first")))];
    reply.extend(saying("done", FinishReason::STOP));
    let mut session = session_with(&cwd, &keeps, Plays::new([reply]));
    session
        .send("do it", &CancellationToken::new())
        .await
        .expect("the turn runs");

    assert_eq!(
        session.context_entries()[1].bytes,
        "look first".len() + "done".len()
    );
    session.settings.reasoning.dialect = servo_agent_plugin_sdk::Dialect::default()
        .with_reasoning_echo(servo_agent_plugin_sdk::ReasoningEcho::None);
    assert_eq!(session.context_entries()[1].bytes, "done".len());
}

/// A reply that says `text` and reports `input_tokens` for its request.
fn saying_with_usage(text: &str, input_tokens: u64) -> Vec<super::Result<ModelDelta>> {
    vec![
        Ok(ModelDelta::Text(TextDelta::new(text.to_owned()))),
        Ok(ModelDelta::Finish {
            finish_reason: FinishReason::new(FinishReason::STOP),
            usage: Usage::new(input_tokens, 1, None, None),
        }),
    ]
}

/// A reply that reports no usage says nothing about the size of the context, so
/// the last reading stands: `context usage` does not claim that no reply ever
/// reported one.
#[tokio::test]
async fn a_reply_that_reports_no_usage_leaves_the_last_reading_in_place() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([saying_with_usage("one", 500), saying_with_usage("two", 0)]);
    let mut session = session_with(&cwd, &keeps, provider);
    let shared = crate::child::SharedContext::default();
    session.share_context(&shared);

    session
        .send("first", &CancellationToken::new())
        .await
        .expect("turn");
    assert_eq!(shared.get().last_input_tokens, Some(500));

    session
        .send("second", &CancellationToken::new())
        .await
        .expect("turn");
    assert_eq!(
        shared.get().last_input_tokens,
        Some(500),
        "a reply with no usage does not erase the one before it"
    );
}

/// What the session publishes is readable as text by the handle a plugin holds:
/// the user's words, the reply, the call it made and what it returned.
#[tokio::test]
async fn the_published_context_can_be_read_back_as_text() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([
        running("printf 'from the command'"),
        saying("done", FinishReason::STOP),
    ]);
    let mut session = session_with(&cwd, &keeps, provider);
    let shared = crate::child::SharedContext::default();
    session.share_context(&shared);
    session
        .send("run it", &CancellationToken::new())
        .await
        .expect("the turn runs");

    let ids: Vec<MsgId> = shared.get().entries.into_iter().map(|e| e.id).collect();
    let text = shared.read(&ids).expect("every published id is readable");

    assert!(text.contains("run it"), "{text}");
    assert!(text.contains("called bash:"), "{text}");
    assert!(text.contains("from the command"), "{text}");
    assert!(text.contains("done"), "{text}");
}

/// A session started without tools offers the model none, and a call it makes
/// anyway is answered with a refusal and never run: not offering a tool is not
/// what keeps a command from running.
#[tokio::test]
async fn a_session_without_tools_offers_none_and_refuses_a_call_that_comes_anyway() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([
        running("printf 'it ran'"),
        saying("done", FinishReason::STOP),
    ]);
    let mut session = session_with(&cwd, &keeps, provider.clone());
    session.disable_tools();

    let turn = session
        .send("read this", &CancellationToken::new())
        .await
        .expect("the turn runs");

    assert_eq!(turn.reason, servo_agent_plugin_sdk::TurnReason::Completed);
    let asked = provider.asked();
    assert!(
        asked.iter().all(|request| request.tools.is_empty()),
        "{asked:?}"
    );
    assert!(
        committed_of(
            &keeps,
            |payload: &servo_agent_plugin_sdk::EventPayload| matches!(
                payload,
                servo_agent_plugin_sdk::EventPayload::ToolStarted { .. }
            )
        )
        .is_empty(),
        "the command never started"
    );
    let results = committed_of(&keeps, on_result);
    let [
        servo_agent_plugin_sdk::EventPayload::ToolFinished {
            outcome: servo_agent_plugin_sdk::protocol::ExecOutcome { output_inline, .. },
            ..
        },
    ] = &results[..]
    else {
        panic!("the call is answered once: {results:?}");
    };
    assert!(
        output_inline.contains("tools are disabled"),
        "{output_inline}"
    );
    assert!(!output_inline.contains("it ran"));
}

/// A session that refuses its calls keeps offering the tool, so its requests
/// carry the schema a session that runs them does (which is what lets the
/// provider's cache serve both), and never runs what the model asks for: the
/// call is answered in the same words a session without tools uses, and the
/// model gets to answer in text.
#[tokio::test]
async fn a_session_that_refuses_its_calls_still_offers_the_tool_and_runs_none() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([
        running("printf 'it ran'"),
        saying("done", FinishReason::STOP),
    ]);
    let mut session = session_with(&cwd, &keeps, provider.clone());
    let tools = session.request_tools();
    session.refuse_tools(tools);

    let turn = session
        .send("read this", &CancellationToken::new())
        .await
        .expect("the turn runs");

    assert_eq!(turn.reason, servo_agent_plugin_sdk::TurnReason::Completed);
    let asked = provider.asked();
    assert_eq!(
        asked.len(),
        2,
        "the model was asked again after the refusal"
    );
    assert!(
        asked
            .iter()
            .all(|request| request.tools == servo_agent_plugin_sdk::ToolDefinition::bash()),
        "{asked:?}"
    );
    assert!(
        committed_of(
            &keeps,
            |payload: &servo_agent_plugin_sdk::EventPayload| matches!(
                payload,
                servo_agent_plugin_sdk::EventPayload::ToolStarted { .. }
            )
        )
        .is_empty(),
        "the command never started"
    );
    let answers: Vec<String> = committed_of(&keeps, on_result)
        .into_iter()
        .filter_map(|payload| match payload {
            servo_agent_plugin_sdk::EventPayload::ToolFinished {
                outcome: servo_agent_plugin_sdk::protocol::ExecOutcome { output_inline, .. },
                ..
            } => Some(output_inline),
            _ => None,
        })
        .collect();
    assert_eq!(
        answers,
        ["tools are disabled in this session; reply in text"],
        "the call is answered once, in words the model can read"
    );
}

/// Reads the window a hook's context carries and writes it down.
struct WindowProbe(Arc<Mutex<Vec<Option<u64>>>>);

#[async_trait]
impl servo_agent_plugin_sdk::UserMessageHook for WindowProbe {
    async fn call(
        &self,
        _: servo_agent_plugin_sdk::UserMessageInput,
        ctx: &servo_agent_plugin_sdk::SessionCtx,
    ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::UserMessageAnswer> {
        self.0.lock().unwrap().push(ctx.info().context_window);
        Ok(servo_agent_plugin_sdk::UserMessageAnswer::unchanged())
    }
}

/// Writes down what a message came to, and what of it was typed.
struct TypedProbe(Arc<Mutex<Vec<servo_agent_plugin_sdk::UserMessageInput>>>);

#[async_trait]
impl servo_agent_plugin_sdk::UserMessageHook for TypedProbe {
    async fn call(
        &self,
        input: servo_agent_plugin_sdk::UserMessageInput,
        _: &servo_agent_plugin_sdk::SessionCtx,
    ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::UserMessageAnswer> {
        self.0.lock().unwrap().push(input);
        Ok(servo_agent_plugin_sdk::UserMessageAnswer::unchanged())
    }
}

/// A plugin may act on what the owner asked for, and a file that they mention holds the
/// words of somebody else.
#[tokio::test]
async fn a_hook_is_told_what_was_typed_apart_from_what_a_message_names() {
    let home = tempfile::tempdir().expect("a folder");
    std::fs::write(home.path().join("notes.txt"), "of somebody else").expect("a file");
    let keeps = Keeps::default();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut set = settings(home.path());
    set.hooks = vec![servo_agent_plugin_sdk::RegisteredHook::user_message(
        "probe",
        Arc::new(TypedProbe(Arc::clone(&seen))),
    )];
    let provider = Plays::new([
        saying("one", FinishReason::STOP),
        saying("two", FinishReason::STOP),
    ]);
    let mut session = session_with_settings(home.path(), &keeps, set, provider);
    let at = 4..14;
    let named = servo_agent_plugin_sdk::Input::new("see @notes.txt").with_expand([at].to_vec());
    let expanded = servo_agent_plugin_sdk::Input::new("the text of a skill").typed_as("/skill");
    for (turn, input) in [("turn_1", named), ("turn_2", expanded)] {
        let message = crate::steer::Accepted::plain(input);
        session
            .send_accepted(
                servo_agent_plugin_sdk::TurnId::from(turn),
                message,
                None,
                &CancellationToken::new(),
            )
            .await
            .expect("a turn");
    }

    let seen = seen.lock().unwrap();
    assert!(seen[0].input.contains("of somebody else"), "{seen:?}");
    assert_eq!(seen[0].typed.as_deref(), Some("see @notes.txt"));
    assert_eq!(seen[1].input, "the text of a skill");
    assert_eq!(seen[1].typed.as_deref(), Some("/skill"));
}

/// Whoever learns from a session has to tell the owner's words from what they handed on, in
/// the text that the log keeps: with files read into it, and without secrets.
#[tokio::test]
async fn the_log_says_what_of_a_message_was_typed_by_hand() {
    let home = tempfile::tempdir().expect("a folder");
    std::fs::write(home.path().join("notes.txt"), "of somebody else").expect("a file");
    let keeps = Keeps::default();
    let provider = Plays::new([
        saying("one", FinishReason::STOP),
        saying("two", FinishReason::STOP),
        saying("three", FinishReason::STOP),
    ]);
    let mut session = session_with_settings(home.path(), &keeps, settings(home.path()), provider);
    let typed = |keyed: std::ops::Range<usize>| vec![keyed];
    let plain = servo_agent_plugin_sdk::Input::new("pasted, use pnpm").with_keyed(typed(8..16));
    let named = servo_agent_plugin_sdk::Input::new("see @notes.txt")
        .with_expand(typed(4..14))
        .with_keyed(typed(0..14));
    let mut foreign = servo_agent_plugin_sdk::Input::new("use npm").with_keyed(typed(0..7));
    foreign.from = Some("issue".to_owned());
    for (turn, input) in [("turn_1", plain), ("turn_2", named), ("turn_3", foreign)] {
        let message = crate::steer::Accepted::plain(input);
        let turn = servo_agent_plugin_sdk::TurnId::from(turn);
        session
            .send_accepted(turn, message, None, &CancellationToken::new())
            .await
            .expect("a turn");
    }
    let messages = committed_of(&keeps, on_input);
    let by_hand = messages.iter().map(|payload| {
        let servo_agent_plugin_sdk::EventPayload::UserMessage {
            content,
            typed,
            keyed,
            ..
        } = payload
        else {
            panic!("a message: {payload:?}");
        };
        let text = typed.clone().unwrap_or_else(|| match &content[0] {
            servo_agent_plugin_sdk::ContentPart::Text { text } => text.clone(),
            other => panic!("text: {other:?}"),
        });
        let words = keyed.iter().map(|range| text[range.clone()].to_owned());
        words.collect::<Vec<_>>()
    });
    let by_hand: Vec<_> = by_hand.collect();
    assert_eq!(by_hand, [["use pnpm"], ["see @notes.txt"]]);
}

/// The first message of a session that work was handed to is the model's draft, whatever the
/// owner made of it. What they say after it is theirs.
#[tokio::test]
async fn the_first_message_after_a_handoff_is_logged_as_a_draft() {
    let home = tempfile::tempdir().expect("a folder");
    for typed in ["also the tests", ""] {
        let keeps = Keeps::default();
        let provider = Plays::new([
            saying("one", FinishReason::STOP),
            saying("two", FinishReason::STOP),
        ]);
        let mut settings = settings(home.path());
        settings.handed_off_from = Some("sess_0".into());
        let mut session = session_with_settings(home.path(), &keeps, settings, provider);
        let mut first = servo_agent_plugin_sdk::Input::new("Finish it, also the tests");
        first.typed = Some(typed.to_owned());
        for (turn, input) in [
            ("turn_1", first),
            ("turn_2", servo_agent_plugin_sdk::Input::new("go on")),
        ] {
            let message = crate::steer::Accepted::plain(input);
            let turn = servo_agent_plugin_sdk::TurnId::from(turn);
            session
                .send_accepted(turn, message, None, &CancellationToken::new())
                .await
                .expect("a turn");
        }
        let logged: Vec<_> = committed_of(&keeps, on_input)
            .into_iter()
            .map(|payload| match payload {
                servo_agent_plugin_sdk::EventPayload::UserMessage { typed, drafted, .. } => {
                    (typed, drafted)
                }
                other => panic!("a message: {other:?}"),
            })
            .collect();
        assert_eq!(logged, [(Some(typed.to_owned()), true), (None, false)]);
    }
}

/// Resolves any model to one with a window of 300 tokens, served by `Plays`.
#[derive(Debug)]
struct WindowModels(Arc<Plays>);

impl super::Providers for WindowModels {
    fn resolve(&self, spec: &str) -> super::Result<super::ResolvedProvider> {
        let (provider, model) = spec.split_once('/').expect("provider/model");
        Ok((
            Arc::clone(&self.0) as Arc<dyn Provider>,
            super::ModelChoice {
                provider: provider.to_owned(),
                model: model.to_owned(),
                api: "chat_completions".to_owned(),
            },
            crate::config::ReasoningProfile {
                context_window: Some(300),
                ..Default::default()
            },
        ))
    }
}

/// A hook reads the window of the model the session asks now: the one it
/// started on, then the one it switched to, and nothing when none is stated.
#[tokio::test]
async fn a_hook_reads_the_window_of_the_model_the_session_asks_now() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let provider = Plays::new([saying("one", FinishReason::STOP)]);
    let switched = Plays::new([saying("two", FinishReason::STOP)]);
    let mut set = settings(&cwd);
    set.hooks = vec![servo_agent_plugin_sdk::RegisteredHook::user_message(
        "probe",
        Arc::new(WindowProbe(Arc::clone(&seen))),
    )];
    set.reasoning.context_window = Some(100);
    set.providers = Some(Arc::new(WindowModels(switched)));
    let mut session = session_with_settings(&cwd, &keeps, set, provider);

    session
        .send("first", &CancellationToken::new())
        .await
        .expect("turn");
    session.set_model("beta/b").await.expect("a switch");
    session
        .send("second", &CancellationToken::new())
        .await
        .expect("turn");

    assert_eq!(*seen.lock().unwrap(), [Some(100), Some(300)]);
}

/// Reads the plugin directory a hook's context names and writes it down.
struct DirProbe(Arc<Mutex<Vec<Option<std::path::PathBuf>>>>);

#[async_trait]
impl servo_agent_plugin_sdk::UserMessageHook for DirProbe {
    async fn call(
        &self,
        _: servo_agent_plugin_sdk::UserMessageInput,
        ctx: &servo_agent_plugin_sdk::SessionCtx,
    ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::UserMessageAnswer> {
        self.0.lock().unwrap().push(ctx.plugin_dir());
        Ok(servo_agent_plugin_sdk::UserMessageAnswer::unchanged())
    }
}

/// A hook is told where its plugin keeps this session's state when the
/// session has a directory, and is told nothing when it has none.
#[tokio::test]
async fn a_hook_reads_where_its_plugin_keeps_the_sessions_state() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut set = settings(&cwd);
    set.hooks = vec![servo_agent_plugin_sdk::RegisteredHook::user_message(
        "probe",
        Arc::new(DirProbe(Arc::clone(&seen))),
    )];
    set.session_dir = Some(std::path::PathBuf::from("/s/sessions/sess_1"));
    let provider = Plays::new([saying("one", FinishReason::STOP)]);
    let mut session = session_with_settings(&cwd, &keeps, set, provider);
    session
        .send("first", &CancellationToken::new())
        .await
        .expect("turn");

    let keeps = Keeps::default();
    let mut bare = settings(&cwd);
    bare.hooks = vec![servo_agent_plugin_sdk::RegisteredHook::user_message(
        "probe",
        Arc::new(DirProbe(Arc::clone(&seen))),
    )];
    let provider = Plays::new([saying("one", FinishReason::STOP)]);
    let mut session = session_with_settings(&cwd, &keeps, bare, provider);
    session
        .send("first", &CancellationToken::new())
        .await
        .expect("turn");

    assert_eq!(
        *seen.lock().unwrap(),
        [
            Some(std::path::PathBuf::from("/s/sessions/sess_1/plugins/probe")),
            None
        ]
    );
}

/// Reads the model a hook's context carries and writes it down.
struct ModelProbe(Arc<Mutex<Vec<Option<servo_agent_plugin_sdk::ModelRef>>>>);

#[async_trait]
impl servo_agent_plugin_sdk::UserMessageHook for ModelProbe {
    async fn call(
        &self,
        _: servo_agent_plugin_sdk::UserMessageInput,
        ctx: &servo_agent_plugin_sdk::SessionCtx,
    ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::UserMessageAnswer> {
        self.0.lock().unwrap().push(ctx.info().model);
        Ok(servo_agent_plugin_sdk::UserMessageAnswer::unchanged())
    }
}

/// A hook reads the provider and model the session asks now: the ones it
/// started on, then the ones it switched to.
#[tokio::test]
async fn a_hook_reads_the_provider_and_model_the_session_asks_now() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let provider = Plays::new([saying("one", FinishReason::STOP)]);
    let switched = Plays::new([saying("two", FinishReason::STOP)]);
    let mut set = settings(&cwd);
    set.hooks = vec![servo_agent_plugin_sdk::RegisteredHook::user_message(
        "probe",
        Arc::new(ModelProbe(Arc::clone(&seen))),
    )];
    set.providers = Some(Arc::new(WindowModels(switched)));
    let mut session = session_with_settings(&cwd, &keeps, set, provider);

    session
        .send("first", &CancellationToken::new())
        .await
        .expect("turn");
    session.set_model("beta/b").await.expect("a switch");
    session
        .send("second", &CancellationToken::new())
        .await
        .expect("turn");

    let model = |provider: &str, model: &str| {
        Some(servo_agent_plugin_sdk::ModelRef::new(
            provider.to_owned(),
            model.to_owned(),
        ))
    };
    assert_eq!(
        *seen.lock().unwrap(),
        [model("test", "test"), model("beta", "b")]
    );
}

/// Writes down what a hook's context makes of a piece of text a plugin keeps.
struct ScrubProbe(Arc<Mutex<Vec<String>>>);

#[async_trait]
impl servo_agent_plugin_sdk::UserMessageHook for ScrubProbe {
    async fn call(
        &self,
        _: servo_agent_plugin_sdk::UserMessageInput,
        ctx: &servo_agent_plugin_sdk::SessionCtx,
    ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::UserMessageAnswer> {
        self.0
            .lock()
            .unwrap()
            .push(ctx.redact("keep session-secret and configured-key"));
        Ok(servo_agent_plugin_sdk::UserMessageAnswer::unchanged())
    }
}

/// A hook scrubs what it keeps the way the session scrubs what it records: not
/// at all before the host installs a boundary, and through it after.
#[tokio::test]
async fn a_hook_scrubs_through_the_sessions_redaction_boundary() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut set = settings(&cwd);
    set.hooks = vec![servo_agent_plugin_sdk::RegisteredHook::user_message(
        "probe",
        Arc::new(ScrubProbe(Arc::clone(&seen))),
    )];
    let provider = Plays::new([
        saying("one", FinishReason::STOP),
        saying("two", FinishReason::STOP),
    ]);
    let mut session = session_with_settings(&cwd, &keeps, set, provider);
    session
        .send("first", &CancellationToken::new())
        .await
        .expect("turn");
    session.set_redaction(test_redaction().with_seeds(["configured-key"]));
    session
        .send("second", &CancellationToken::new())
        .await
        .expect("turn");

    assert_eq!(
        *seen.lock().unwrap(),
        [
            "keep session-secret and configured-key",
            "keep [redacted] and [redacted]",
        ]
    );
}

/// A reload replaces the boundary the session records with, and a hook scrubs
/// through the new one: its configured values and the ones the session already
/// knew.
#[tokio::test]
async fn a_hook_scrubs_through_the_boundary_a_reload_installed() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let (mut session, _) = knowing_a_key(cwd.path(), "after");
    let ctx = session.hooks.state().ctx(
        &servo_agent_plugin_sdk::SessionId::from("sess_1"),
        cwd.path(),
        "probe",
    );
    assert_eq!(
        ctx.redact("resolved-key configured-key"),
        "[redacted] configured-key"
    );

    session.reload().await.expect("the reload succeeds");

    assert_eq!(
        ctx.redact("resolved-key configured-key"),
        "[redacted] [redacted]"
    );
}

/// A hook that faults is recorded where the session was told to share its
/// faults, which is what lets a handle built before the session answer for it.
#[tokio::test]
async fn a_guard_that_faults_is_not_off_in_the_faults_the_session_shares() {
    struct Fails;

    #[async_trait]
    impl servo_agent_plugin_sdk::UserMessageHook for Fails {
        async fn call(
            &self,
            _: servo_agent_plugin_sdk::UserMessageInput,
            _ctx: &servo_agent_plugin_sdk::SessionCtx,
        ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::UserMessageAnswer> {
            Err(servo_agent_plugin_sdk::Error::Invalid("no".to_owned()))
        }
    }
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let mut set = settings(&cwd);
    set.hooks = vec![servo_agent_plugin_sdk::RegisteredHook::user_message(
        "shaky",
        Arc::new(Fails),
    )];
    let provider = Plays::new([saying("one", FinishReason::STOP)]);
    let mut session = session_with_settings(&cwd, &keeps, set, provider);
    let shared = crate::HookFaults::default();
    session.share_faults(&shared);
    assert!(!shared.is_off("shaky"));

    session
        .send("first", &CancellationToken::new())
        .await
        .expect("turn");

    assert!(!shared.is_off("shaky"));
    assert!(
        !session.faults().is_off("shaky"),
        "the session reads what it wrote"
    );
}

/// A summarizer that parks inside `send` until its task is cancelled, and
/// announces when it has started.
#[derive(Debug)]
struct StalledTitle {
    started: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
}

#[async_trait]
impl Provider for StalledTitle {
    fn id(&self) -> &str {
        "stalled"
    }

    fn encode(&self, _req: &ModelRequest) -> super::Result<WireRequest> {
        Ok(WireRequest::new(b"{}".to_vec()))
    }

    fn encoder_version(&self) -> u32 {
        0
    }

    async fn send(
        &self,
        _wire: WireRequest,
        _cancel: CancellationToken,
    ) -> super::Result<BoxStream<'static, super::Result<ModelDelta>>> {
        self.started.notify_one();
        self.release.notified().await;
        Ok(Box::pin(futures::stream::iter(saying(
            "late",
            FinishReason::STOP,
        ))))
    }
}

#[derive(Debug)]
struct StalledSummarizer(Arc<StalledTitle>);

impl super::Providers for StalledSummarizer {
    fn resolve(&self, _spec: &str) -> super::Result<super::ResolvedProvider> {
        Err(servo_agent_plugin_sdk::Error::Invalid(
            "only the summarizer is asked".to_owned(),
        ))
    }

    fn resolve_summarizer(&self) -> super::Result<super::ResolvedProvider> {
        Ok((
            Arc::clone(&self.0) as Arc<dyn Provider>,
            super::ModelChoice {
                provider: "stalled".to_owned(),
                model: "small".to_owned(),
                api: "chat_completions".to_owned(),
            },
            crate::config::ReasoningProfile::default(),
        ))
    }
}

/// A host whose summarizer role is one scripted provider.
#[derive(Debug)]
struct Summarizing(Arc<Plays>);

impl super::Providers for Summarizing {
    fn resolve(&self, _spec: &str) -> super::Result<super::ResolvedProvider> {
        Err(servo_agent_plugin_sdk::Error::Invalid(
            "only the summarizer is asked".to_owned(),
        ))
    }

    fn resolve_summarizer(&self) -> super::Result<super::ResolvedProvider> {
        Ok((
            Arc::clone(&self.0) as Arc<dyn Provider>,
            super::ModelChoice {
                provider: "test".to_owned(),
                model: "small".to_owned(),
                api: "chat_completions".to_owned(),
            },
            crate::config::ReasoningProfile::default(),
        ))
    }
}

/// The generated names the log holds, in order.
fn generated(keeps: &Keeps) -> Vec<String> {
    keeps
        .events()
        .into_iter()
        .filter_map(|event| match event.payload {
            servo_agent_plugin_sdk::EventPayload::SessionRenamed {
                title,
                generated: true,
            } => Some(title),
            _ => None,
        })
        .collect()
}

/// The title request runs beside the turn, so a test waits for it to land.
async fn until_titled(keeps: &Keeps) {
    for _ in 0..200 {
        if !generated(keeps).is_empty() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("no title was committed: {:?}", keeps.events());
}

/// Closing the session cancels an unfinished title request before the
/// emitter is released, so the task cannot commit after the close.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn closing_during_title_generation_cancels_the_title_task() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let started = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let mut set = settings(&cwd);
    set.providers = Some(Arc::new(StalledSummarizer(Arc::new(StalledTitle {
        started: Arc::clone(&started),
        release: Arc::clone(&release),
    }))));
    let mut session = session_with_settings(
        &cwd,
        &keeps,
        set,
        Plays::new([saying("the answer", FinishReason::STOP)]),
    );
    session.set_auto_title(true);

    session
        .send("first", &CancellationToken::new())
        .await
        .expect("a turn");
    tokio::time::timeout(std::time::Duration::from_secs(5), started.notified())
        .await
        .expect("the title request starts");
    session
        .end(EndReason::Completed)
        .await
        .expect("the close is clean");
    release.notify_one();
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    assert!(generated(&keeps).is_empty());
    assert!(
        session.emitter().failure().is_none(),
        "a cancelled title request leaves the closed session clean"
    );
    assert_eq!(cut_off(&keeps), [(Some("title".to_owned()), 0)]);
}

/// The first message goes to the summarizer, whose few words become the title
/// in the log, and the main model is never shown the request for it.
#[tokio::test]
async fn the_first_message_is_titled_by_the_summarizer() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let main = Plays::new([saying("the answer", FinishReason::STOP)]);
    let summarizer = Plays::new([saying("Parser rewrite", FinishReason::STOP)]);
    let mut set = settings(&cwd);
    set.providers = Some(Arc::new(Summarizing(Arc::clone(&summarizer))));
    let mut session = session_with_settings(&cwd, &keeps, set, main.clone());
    session.set_auto_title(true);

    session
        .send("rewrite the parser to be lazy", &CancellationToken::new())
        .await
        .expect("a turn");
    until_titled(&keeps).await;

    assert_eq!(generated(&keeps), vec!["Parser rewrite".to_owned()]);
    let used = committed_of(&keeps, |payload| {
        matches!(
            payload,
            servo_agent_plugin_sdk::EventPayload::ModelSideRequest { purpose, .. } if purpose == "title"
        )
    });
    assert_eq!(used.len(), 1);
    assert!(!format!("{used:?}").contains("rewrite the parser"));
    let asked = summarizer.asked();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].system_prompt, crate::titler::SYSTEM_PROMPT);
    assert!(asked[0].tools.is_empty());
    assert_eq!(
        main.asked().len(),
        1,
        "the turn is asked once, by its own model"
    );
    assert!(
        !main.asked()[0]
            .system_prompt
            .contains("You write short titles"),
        "the main model is not the title's"
    );
}

/// A title a model made of it would not say whose words it is about, so the session keeps
/// the one that does, also once its owner writes in it.
#[tokio::test]
async fn text_from_elsewhere_is_not_titled_by_the_summarizer() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let main = Plays::new([
        saying("one", FinishReason::STOP),
        saying("two", FinishReason::STOP),
    ]);
    let summarizer = Plays::new([saying("A title", FinishReason::STOP)]);
    let mut set = settings(&cwd);
    set.providers = Some(Arc::new(Summarizing(Arc::clone(&summarizer))));
    let mut session = session_with_settings(&cwd, &keeps, set, main);
    session.set_auto_title(true);

    let from = Some("acme/app#7".to_owned());
    let input = servo_agent_plugin_sdk::Input::new("it crashes").with_from(from);
    let cancel = CancellationToken::new();
    session
        .send_accepted(
            "turn_1".into(),
            super::Accepted::plain(input),
            None,
            &cancel,
        )
        .await
        .expect("a turn");
    session.send("fix that", &cancel).await.expect("a turn");
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;

    assert!(generated(&keeps).is_empty());
    assert!(summarizer.asked().is_empty());
}

/// Only the first message of a session is sent: the second is part of a
/// conversation that already has its name.
#[tokio::test]
async fn only_the_first_message_is_titled() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let main = Plays::new([
        saying("one", FinishReason::STOP),
        saying("two", FinishReason::STOP),
    ]);
    let summarizer = Plays::new([
        saying("First title", FinishReason::STOP),
        saying("Second title", FinishReason::STOP),
    ]);
    let mut set = settings(&cwd);
    set.providers = Some(Arc::new(Summarizing(Arc::clone(&summarizer))));
    let mut session = session_with_settings(&cwd, &keeps, set, main);
    session.set_auto_title(true);

    session
        .send("first", &CancellationToken::new())
        .await
        .expect("a turn");
    until_titled(&keeps).await;
    session
        .send("second", &CancellationToken::new())
        .await
        .expect("a turn");
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;

    assert_eq!(generated(&keeps), vec!["First title".to_owned()]);
    assert_eq!(summarizer.asked().len(), 1);
}

/// Without the setting, no request is made and nothing is recorded.
#[tokio::test]
async fn a_session_that_is_not_asked_to_title_makes_no_request() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let summarizer = Plays::new([saying("A title", FinishReason::STOP)]);
    let mut set = settings(&cwd);
    set.providers = Some(Arc::new(Summarizing(Arc::clone(&summarizer))));
    let mut session = session_with_settings(
        &cwd,
        &keeps,
        set,
        Plays::new([saying("one", FinishReason::STOP)]),
    );

    session
        .send("first", &CancellationToken::new())
        .await
        .expect("a turn");
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;

    assert!(generated(&keeps).is_empty());
    assert!(summarizer.asked().is_empty());
}

/// A session a plugin started is not one a person will look for in a list.
#[tokio::test]
async fn a_child_session_is_not_titled() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let summarizer = Plays::new([saying("A title", FinishReason::STOP)]);
    let mut set = settings(&cwd);
    set.depth = 1;
    set.parent_id = Some("sess_parent".into());
    set.providers = Some(Arc::new(Summarizing(Arc::clone(&summarizer))));
    let mut session = session_with_settings(
        &cwd,
        &keeps,
        set,
        Plays::new([saying("one", FinishReason::STOP)]),
    );
    session.set_auto_title(true);

    session
        .send("first", &CancellationToken::new())
        .await
        .expect("a turn");
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;

    assert!(summarizer.asked().is_empty());
}

/// A summarizer that fails costs the session nothing: the turn is answered
/// and no record of the failure is made.
#[tokio::test]
async fn a_summarizer_that_fails_leaves_the_session_untitled_and_the_turn_whole() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let summarizer = Plays::new([vec![Err(servo_agent_plugin_sdk::Error::Other(
        "the endpoint is down".to_owned(),
    ))]]);
    let mut set = settings(&cwd);
    set.providers = Some(Arc::new(Summarizing(Arc::clone(&summarizer))));
    let mut session = session_with_settings(
        &cwd,
        &keeps,
        set,
        Plays::new([saying("the answer", FinishReason::STOP)]),
    );
    session.set_auto_title(true);

    let turn = session
        .send("first", &CancellationToken::new())
        .await
        .expect("a turn");
    for _ in 0..100 {
        if !summarizer.asked().is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;

    assert_eq!(turn.reason, servo_agent_plugin_sdk::TurnReason::Completed);
    assert!(generated(&keeps).is_empty());
    assert!(
        keeps.events().iter().all(|event| !matches!(
            event.payload,
            servo_agent_plugin_sdk::EventPayload::Warning { .. }
        )),
        "a title is not worth a warning"
    );
}

/// A host with no summarizer role never titles, and says nothing.
#[tokio::test]
async fn a_host_with_no_summarizer_never_titles() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let mut session = session_with_settings(
        &cwd,
        &keeps,
        settings(&cwd),
        Plays::new([saying("one", FinishReason::STOP)]),
    );
    session.set_auto_title(true);

    session
        .send("first", &CancellationToken::new())
        .await
        .expect("a turn");
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    assert!(generated(&keeps).is_empty());
}

/// A session that states no window reports none, rather than a default a
/// hook would then divide by.
#[tokio::test]
async fn a_hook_is_told_when_the_model_has_no_stated_window() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let provider = Plays::new([saying("one", FinishReason::STOP)]);
    let mut set = settings(&cwd);
    set.hooks = vec![servo_agent_plugin_sdk::RegisteredHook::user_message(
        "probe",
        Arc::new(WindowProbe(Arc::clone(&seen))),
    )];
    let mut session = session_with_settings(&cwd, &keeps, set, provider);

    session
        .send("first", &CancellationToken::new())
        .await
        .expect("turn");

    assert_eq!(*seen.lock().unwrap(), [None]);
}

/// Reads the handle and the warning channel a hook's context carries.
struct HandleProbe(Arc<Mutex<Vec<Option<String>>>>);

#[async_trait]
impl servo_agent_plugin_sdk::UserMessageHook for HandleProbe {
    async fn call(
        &self,
        _: servo_agent_plugin_sdk::UserMessageInput,
        ctx: &servo_agent_plugin_sdk::SessionCtx,
    ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::UserMessageAnswer> {
        self.0
            .lock()
            .unwrap()
            .push(ctx.session().map(|session| session.id().to_string()));
        ctx.warn("the window is unknown", "set the model's context_window");
        Ok(servo_agent_plugin_sdk::UserMessageAnswer::unchanged())
    }
}

struct NoChildren;

#[async_trait]
impl crate::child::ChildHost for NoChildren {
    async fn build(
        self: Arc<Self>,
        _request: crate::child::ChildRequest<'_>,
    ) -> servo_agent_plugin_sdk::Result<Session> {
        Err(servo_agent_plugin_sdk::Error::Other(
            "no child here".to_owned(),
        ))
    }
}

/// A hook is handed the session's own handle once the host installs one, and
/// what it warns about reaches the log as a warning tagged with its plugin.
#[tokio::test]
async fn a_hook_is_handed_the_session_handle_and_can_warn_through_the_log() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let provider = Plays::new([
        saying("one", FinishReason::STOP),
        saying("two", FinishReason::STOP),
    ]);
    let mut set = settings(&cwd);
    set.hooks = vec![servo_agent_plugin_sdk::RegisteredHook::user_message(
        "probe",
        Arc::new(HandleProbe(Arc::clone(&seen))),
    )];
    let mut session = session_with_settings(&cwd, &keeps, set, provider);

    session
        .send("before", &CancellationToken::new())
        .await
        .expect("turn");
    session.set_session_handle(crate::child::CurrentSession::handle(
        crate::child::Hosting::new("sess_1".into(), 0, &cwd),
        Arc::new(NoChildren),
        session.emitter().clone(),
        crate::child::Children::new(),
    ));
    session
        .send("after", &CancellationToken::new())
        .await
        .expect("turn");

    assert_eq!(*seen.lock().unwrap(), [None, Some("sess_1".to_owned())]);
    let warnings: Vec<_> = committed_of(
        &keeps,
        |payload: &servo_agent_plugin_sdk::EventPayload| matches!(payload, servo_agent_plugin_sdk::EventPayload::Warning { code, .. } if code == "probe"),
    );
    assert_eq!(warnings.len(), 2, "one per call: {warnings:?}");
}
#[tokio::test]
async fn cancellation_during_first_turn_does_not_skip_startup_hooks() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut hooks = Vec::new();
    for (index, point) in [
        servo_agent_plugin_sdk::HookPoint::Headless,
        servo_agent_plugin_sdk::HookPoint::InstructionsLoaded,
        servo_agent_plugin_sdk::HookPoint::SessionStart,
    ]
    .into_iter()
    .enumerate()
    {
        configured_into(
            &mut hooks,
            &seen,
            &format!("command#{index}"),
            point,
            |_| servo_agent_plugin_sdk::HookOutcome::Continue,
        );
    }
    let mut session = configured_session(
        &cwd,
        &keeps,
        Plays::new([saying("never", FinishReason::STOP)]),
        hooks,
        instructed_prompt(),
        asks(false, servo_agent_plugin_sdk::ApprovalPolicy::Never),
    );
    let cancel = CancellationToken::new();
    cancel.cancel();
    let turn = session
        .send("hello", &cancel)
        .await
        .expect("the turn finishes");
    assert_eq!(turn.reason, servo_agent_plugin_sdk::TurnReason::Interrupted);
    let startup = take_seen(&seen);
    assert_eq!(
        points(&startup),
        [
            servo_agent_plugin_sdk::HookPoint::Headless,
            servo_agent_plugin_sdk::HookPoint::InstructionsLoaded,
            servo_agent_plugin_sdk::HookPoint::SessionStart,
        ],
        "a cancelled first turn still announces the session"
    );
}

#[tokio::test]
async fn configured_lifecycle_hooks_report_startup_reload_and_end() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let keeps = Keeps::default();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut hooks = Vec::new();
    for (index, point) in [
        servo_agent_plugin_sdk::HookPoint::Headless,
        servo_agent_plugin_sdk::HookPoint::InstructionsLoaded,
        servo_agent_plugin_sdk::HookPoint::SessionStart,
        servo_agent_plugin_sdk::HookPoint::SessionEnd,
    ]
    .into_iter()
    .enumerate()
    {
        configured_into(
            &mut hooks,
            &seen,
            &format!("command#{index}"),
            point,
            |_| servo_agent_plugin_sdk::HookOutcome::Continue,
        );
    }
    let mut session = configured_session(
        cwd.path(),
        &keeps,
        Arc::new(UnusedProvider),
        hooks.clone(),
        instructed_prompt(),
        asks(false, servo_agent_plugin_sdk::ApprovalPolicy::Never),
    );
    let next_hooks = hooks.clone();
    let cwd_for_reload = cwd.path().to_path_buf();
    session.set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
        let mut fresh = refresh(&cwd_for_reload, instructed_prompt());
        fresh.hooks = next_hooks.clone();
        Ok(fresh)
    })));

    session.announce_start().await;

    let startup = take_seen(&seen);
    assert_eq!(
        points(&startup),
        [
            servo_agent_plugin_sdk::HookPoint::Headless,
            servo_agent_plugin_sdk::HookPoint::InstructionsLoaded,
            servo_agent_plugin_sdk::HookPoint::SessionStart,
        ],
        "headless, then each instruction file, then session_start"
    );
    assert_eq!(startup[0].approval_policy.as_deref(), Some("never"));
    assert_eq!(startup[0].depth, Some(0));
    assert_eq!(startup[1].trigger.as_deref(), Some("startup"));
    assert_eq!(startup[1].path.as_deref(), Some("AGENTS.md"));
    assert_eq!(startup[1].contribution.as_deref(), Some("instructions"));
    assert_eq!(startup[1].kind.as_deref(), Some("context_file"));
    assert_eq!(startup[1].bytes, Some(5_000));
    assert_eq!(startup[1].truncated, Some(true));
    assert_eq!(startup[2].source.as_deref(), Some("startup"));
    for payload in &startup {
        assert_eq!(payload.session_id.as_deref(), Some("sess_1"));
        assert_eq!(payload.cwd.as_deref(), Some(cwd.path().to_str().unwrap()));
    }
    assert!(
        startup
            .iter()
            .all(|payload| payload.point != servo_agent_plugin_sdk::HookPoint::SessionEnd)
    );

    session.announce_start().await;
    assert!(take_seen(&seen).is_empty(), "the start pair is spent once");

    session.reload().await.expect("the reload succeeds");
    let reloaded = take_seen(&seen);
    assert_eq!(
        points(&reloaded),
        [
            servo_agent_plugin_sdk::HookPoint::InstructionsLoaded,
            servo_agent_plugin_sdk::HookPoint::SessionStart,
        ],
        "a reload never tells configured handlers the session ended"
    );
    assert_eq!(reloaded[0].trigger.as_deref(), Some("reload"));
    assert_eq!(reloaded[1].source.as_deref(), Some("reload"));

    session
        .end(EndReason::Completed)
        .await
        .expect("the session ends");
    let ended = take_seen(&seen);
    assert_eq!(
        points(&ended),
        [servo_agent_plugin_sdk::HookPoint::SessionEnd]
    );
    assert_eq!(ended[0].reason.as_deref(), Some("completed"));

    session
        .end(EndReason::Completed)
        .await
        .expect("ending again is harmless");
    assert!(take_seen(&seen).is_empty(), "session_end runs once");
}

#[tokio::test]
async fn configured_headless_and_end_stay_silent_when_a_person_is_asked_or_nothing_started() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let (headless, heard_headless) = configured(
        "command#0",
        servo_agent_plugin_sdk::HookPoint::Headless,
        |_| servo_agent_plugin_sdk::HookOutcome::Continue,
    );
    let (end, heard_end) = configured(
        "command#1",
        servo_agent_plugin_sdk::HookPoint::SessionEnd,
        |_| servo_agent_plugin_sdk::HookOutcome::Continue,
    );
    let mut session = configured_session(
        &cwd,
        &keeps,
        Arc::new(UnusedProvider),
        vec![headless, end],
        instructed_prompt(),
        asks(true, servo_agent_plugin_sdk::ApprovalPolicy::Always),
    );

    session
        .end(EndReason::Completed)
        .await
        .expect("ending an unannounced session does nothing");
    assert!(
        take_seen(&heard_end).is_empty(),
        "nothing started, nothing ends"
    );

    session.announce_start().await;
    assert!(
        take_seen(&heard_headless).is_empty(),
        "a person is asked, so the session is not headless"
    );

    session
        .end(EndReason::Interrupted)
        .await
        .expect("the session ends");
    let ended = take_seen(&heard_end);
    assert_eq!(
        points(&ended),
        [servo_agent_plugin_sdk::HookPoint::SessionEnd]
    );
    assert_eq!(ended[0].reason.as_deref(), Some("interrupted"));
}

#[tokio::test]
async fn configured_turn_end_reports_completed_stopped_and_error_once() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let (end, completed) = configured(
        "command#0",
        servo_agent_plugin_sdk::HookPoint::TurnEnd,
        |_| servo_agent_plugin_sdk::HookOutcome::Continue,
    );
    let mut session = configured_session(
        &cwd,
        &keeps,
        Plays::new([saying("done", FinishReason::STOP)]),
        vec![end],
        instructed_prompt(),
        asks(true, servo_agent_plugin_sdk::ApprovalPolicy::Never),
    );
    let turn = session
        .send("hello", &CancellationToken::new())
        .await
        .expect("the turn runs");
    assert_eq!(turn.reason, servo_agent_plugin_sdk::TurnReason::Completed);
    let seen = take_seen(&completed);
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].reason.as_deref(), Some("completed"));
    assert!(seen[0].turn_id.is_some());
    assert_eq!(seen[0].stopped_by, None);

    let keeps = Keeps::default();
    let (end, stopped) = configured(
        "command#1",
        servo_agent_plugin_sdk::HookPoint::TurnEnd,
        |_| servo_agent_plugin_sdk::HookOutcome::Continue,
    );
    let gate = pointed(
        "curfew",
        servo_agent_plugin_sdk::HookPoint::TurnStart,
        |_| {
            Ok(TestOutcome::Stop {
                reason: "quiet hours".to_owned(),
            })
        },
    );
    let mut session = configured_session(
        &cwd,
        &keeps,
        Plays::new([saying("never", FinishReason::STOP)]),
        vec![end, gate],
        instructed_prompt(),
        asks(true, servo_agent_plugin_sdk::ApprovalPolicy::Never),
    );
    let turn = session
        .send("hello", &CancellationToken::new())
        .await
        .expect("the turn runs");
    assert_eq!(turn.reason, servo_agent_plugin_sdk::TurnReason::Stopped);
    let seen = take_seen(&stopped);
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].reason.as_deref(), Some("stopped"));
    assert_eq!(
        seen[0].stopped_by,
        Some(serde_json::json!({"plugin": "curfew", "reason": "quiet hours"}))
    );

    let keeps = Keeps::default();
    let (end, errored) = configured(
        "command#2",
        servo_agent_plugin_sdk::HookPoint::TurnEnd,
        |_| servo_agent_plugin_sdk::HookOutcome::Continue,
    );
    let mut session = configured_session(
        &cwd,
        &keeps,
        Arc::new(FallsOver),
        vec![end],
        instructed_prompt(),
        asks(true, servo_agent_plugin_sdk::ApprovalPolicy::Never),
    );
    let cancel = CancellationToken::new();
    let unwound = {
        let sending = session.send("hello", &cancel);
        futures::pin_mut!(sending);
        futures::FutureExt::catch_unwind(std::panic::AssertUnwindSafe(sending)).await
    };
    assert!(unwound.is_err(), "the provider panicked");
    session.abandon_turn().await;
    let seen = take_seen(&errored);
    assert_eq!(seen.len(), 1, "the abandoned turn ends once");
    assert_eq!(seen[0].reason.as_deref(), Some("error"));
    assert_eq!(seen[0].stopped_by, None);
}

#[tokio::test]
async fn configured_interrupt_runs_once_before_turn_end_and_names_its_source() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut hooks = Vec::new();
    configured_into(
        &mut hooks,
        &seen,
        "command#0",
        servo_agent_plugin_sdk::HookPoint::Interrupt,
        |_| servo_agent_plugin_sdk::HookOutcome::Continue,
    );
    configured_into(
        &mut hooks,
        &seen,
        "command#1",
        servo_agent_plugin_sdk::HookPoint::TurnEnd,
        |_| servo_agent_plugin_sdk::HookOutcome::Continue,
    );
    let cancel = CancellationToken::new();
    let trigger = cancel.clone();
    let canceller = pointed(
        "canceller",
        servo_agent_plugin_sdk::HookPoint::ModelResponse,
        move |_| {
            trigger.cancel();
            Ok(TestOutcome::Continue)
        },
    );
    let mut all = hooks.clone();
    all.push(canceller);
    let mut session = configured_session(
        &cwd,
        &keeps,
        Plays::new([saying("thought", FinishReason::STOP)]),
        all,
        instructed_prompt(),
        asks(true, servo_agent_plugin_sdk::ApprovalPolicy::Never),
    );
    let turn = session
        .send("think", &cancel)
        .await
        .expect("an interrupted turn is not a failure");
    assert_eq!(turn.reason, servo_agent_plugin_sdk::TurnReason::Interrupted);
    let first = take_seen(&seen);
    assert_eq!(
        points(&first),
        [
            servo_agent_plugin_sdk::HookPoint::Interrupt,
            servo_agent_plugin_sdk::HookPoint::TurnEnd,
        ],
        "interrupt before turn_end"
    );
    assert_eq!(first[0].source.as_deref(), Some("turn"));
    assert_eq!(first[1].reason.as_deref(), Some("interrupted"));
    assert_eq!(first[0].turn_id, first[1].turn_id);
    assert_eq!(first[1].stopped_by, None);

    let keeps = Keeps::default();
    let cancel = CancellationToken::new();
    let trigger = cancel.clone();
    let canceller = pointed(
        "canceller",
        servo_agent_plugin_sdk::HookPoint::ModelResponse,
        move |_| {
            trigger.cancel();
            Ok(TestOutcome::Continue)
        },
    );
    let mut all = hooks;
    all.push(canceller);
    let mut session = configured_session(
        &cwd,
        &keeps,
        Plays::new([saying("thought", FinishReason::STOP)]),
        all,
        instructed_prompt(),
        asks(true, servo_agent_plugin_sdk::ApprovalPolicy::Never),
    );
    session.cancel_source().set(CancelCause::SessionEnd);
    let turn = session
        .send("think", &cancel)
        .await
        .expect("an interrupted turn is not a failure");
    assert_eq!(turn.reason, servo_agent_plugin_sdk::TurnReason::Interrupted);
    let second = take_seen(&seen);
    assert_eq!(
        second[0].point,
        servo_agent_plugin_sdk::HookPoint::Interrupt
    );
    assert_eq!(second[0].source.as_deref(), Some("session_end"));
}

/// A configured handler is shown the prompt as the plugin hooks left it, not as
/// it was typed.
#[tokio::test]
async fn configured_handlers_see_the_prompt_after_plugin_hooks_edit_it() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let shout = pointed(
        "shout",
        servo_agent_plugin_sdk::HookPoint::UserMessage,
        |event: &mut TestEvent<'_>| {
            let TestEvent::UserMessage { input } = event else {
                panic!("asked at another point");
            };
            input.push('!');
            Ok(TestOutcome::Continue)
        },
    );
    let (handler, seen) = configured(
        "command#0",
        servo_agent_plugin_sdk::HookPoint::UserMessage,
        |_| servo_agent_plugin_sdk::HookOutcome::Continue,
    );
    let mut session = configured_session(
        &cwd,
        &keeps,
        Plays::new([saying("done", FinishReason::STOP)]),
        vec![handler, shout],
        instructed_prompt(),
        asks(true, servo_agent_plugin_sdk::ApprovalPolicy::Never),
    );

    session
        .send("hello", &CancellationToken::new())
        .await
        .expect("the turn runs");

    let seen = take_seen(&seen);
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].prompt.as_deref(), Some("hello!"));
}

#[tokio::test]
async fn configured_user_message_blockers_refuse_plain_and_steered_input() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let (message, heard) = configured(
        "command#0",
        servo_agent_plugin_sdk::HookPoint::UserMessage,
        |payload| {
            if payload.prompt.as_deref() == Some("block me") {
                servo_agent_plugin_sdk::HookOutcome::Block {
                    reason: "not this".to_owned(),
                }
            } else {
                servo_agent_plugin_sdk::HookOutcome::Continue
            }
        },
    );
    let mut session = configured_session(
        &cwd,
        &keeps,
        Plays::new([saying("never asked", FinishReason::STOP)]),
        vec![message.clone()],
        instructed_prompt(),
        asks(true, servo_agent_plugin_sdk::ApprovalPolicy::Never),
    );
    let turn = session
        .send("block me", &CancellationToken::new())
        .await
        .expect("a blocked turn is not a failure");
    assert_eq!(turn.reason, servo_agent_plugin_sdk::TurnReason::Stopped);
    assert_eq!(
        turn.stopped_by, None,
        "a block does not name a plugin on the turn"
    );
    let seen = take_seen(&heard);
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].prompt.as_deref(), Some("block me"));
    assert_eq!(seen[0].source.as_deref(), Some("user"));
    assert!(
        committed_of(&keeps, on_input).is_empty(),
        "a blocked input is never committed"
    );
    let warnings = committed_of(&keeps, on_warning);
    assert!(
        matches!(
            warnings.as_slice(),
            [servo_agent_plugin_sdk::EventPayload::Warning { code, message, .. }]
                if code == "user_message_blocked" && message.contains("not this")
        ),
        "the block reason is shown without naming a plugin on the turn: {warnings:?}"
    );
    assert_eq!(committed_of(&keeps, on_closing).len(), 1);

    let keeps = Keeps::default();
    let provider = Plays::new([
        saying("first", FinishReason::STOP),
        saying("second", FinishReason::STOP),
    ]);
    let Steered { mut session, .. } = steered_at(
        &cwd,
        &keeps,
        provider,
        servo_agent_plugin_sdk::HookPoint::ModelRequest,
        &["block me"],
        vec![message],
    );
    let turn = session
        .send("hello", &CancellationToken::new())
        .await
        .expect("a blocked steered input is not a failure");
    assert_eq!(turn.reason, servo_agent_plugin_sdk::TurnReason::Stopped);
    let seen = take_seen(&heard);
    let steered: Vec<_> = seen
        .iter()
        .filter(|payload| payload.source.as_deref() == Some("steered"))
        .collect();
    assert_eq!(steered.len(), 1);
    assert_eq!(steered[0].prompt.as_deref(), Some("block me"));
    assert_eq!(said_by_the_person(&keeps), [("hello".to_owned(), false)]);
    let warnings = committed_of(&keeps, on_warning);
    assert!(
        matches!(
            warnings.as_slice(),
            [servo_agent_plugin_sdk::EventPayload::Warning { code, message, .. }]
                if code == "user_message_blocked" && message.contains("not this")
        ),
        "a refused steer carries its reason too: {warnings:?}"
    );
    let closing = committed_of(&keeps, |payload| {
        matches!(
            payload,
            servo_agent_plugin_sdk::EventPayload::SteerRefused { .. }
                | servo_agent_plugin_sdk::EventPayload::TurnFinished { .. }
        )
    });
    let [
        servo_agent_plugin_sdk::EventPayload::SteerRefused { turn_id: refused },
        servo_agent_plugin_sdk::EventPayload::TurnFinished { turn_id, .. },
    ] = &closing[..]
    else {
        panic!("one refused steer and one ending: {closing:?}");
    };
    assert_eq!(
        refused, turn_id,
        "the surface is told the turn whose line was refused"
    );
    assert!(
        session.steering().close().is_empty(),
        "the refused input is not queued as a turn of its own"
    );
}

#[tokio::test]
async fn configured_tool_hooks_see_the_call_and_final_output_and_can_block() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut hooks = Vec::new();
    configured_into(
        &mut hooks,
        &seen,
        "command#0",
        servo_agent_plugin_sdk::HookPoint::ToolBefore,
        |_| servo_agent_plugin_sdk::HookOutcome::Continue,
    );
    configured_into(
        &mut hooks,
        &seen,
        "command#1",
        servo_agent_plugin_sdk::HookPoint::ToolAfter,
        |_| servo_agent_plugin_sdk::HookOutcome::Continue,
    );
    let provider = Plays::new([
        running("printf 'the whole output'"),
        saying("done", FinishReason::STOP),
    ]);
    let mut session = configured_session(
        &cwd,
        &keeps,
        provider,
        hooks,
        instructed_prompt(),
        asks(true, servo_agent_plugin_sdk::ApprovalPolicy::Never),
    );
    session
        .send("run it", &CancellationToken::new())
        .await
        .expect("the turn runs");
    let seen = take_seen(&seen);
    assert_eq!(
        points(&seen),
        [
            servo_agent_plugin_sdk::HookPoint::ToolBefore,
            servo_agent_plugin_sdk::HookPoint::ToolAfter,
        ]
    );
    assert_eq!(seen[0].call_id.as_deref(), Some("call_1"));
    assert_eq!(seen[0].tool_name.as_deref(), Some("bash"));
    assert_eq!(
        seen[0]
            .tool_input
            .as_ref()
            .and_then(|input| input.get("command")),
        Some(&serde_json::json!("printf 'the whole output'"))
    );
    assert_eq!(seen[1].call_id.as_deref(), Some("call_1"));
    assert_eq!(seen[1].exit_code, Some(0));
    assert_eq!(seen[1].timed_out, Some(false));
    assert_eq!(seen[1].truncated, Some(false));
    assert_eq!(seen[1].output_path, None);
    let output = seen[1].tool_output.as_ref().expect("final output");
    assert_eq!(output["text"], "the whole output");
    assert_eq!(output["binary"], false);
    assert!(output["output_bytes"].as_u64().expect("bytes") > 0);
    assert_eq!(output["output_lines"], 1);

    let keeps = Keeps::default();
    let (before, blocked) = configured(
        "command#2",
        servo_agent_plugin_sdk::HookPoint::ToolBefore,
        |payload| {
            if payload
                .tool_input
                .as_ref()
                .and_then(|input| input.get("command"))
                .and_then(|command| command.as_str())
                == Some("printf 'never runs'")
            {
                servo_agent_plugin_sdk::HookOutcome::Block {
                    reason: "blocked by handler".to_owned(),
                }
            } else {
                servo_agent_plugin_sdk::HookOutcome::Continue
            }
        },
    );
    let provider = Plays::new([
        running("printf 'never runs'"),
        saying("understood", FinishReason::STOP),
    ]);
    let mut session = configured_session(
        &cwd,
        &keeps,
        provider.clone(),
        vec![before],
        instructed_prompt(),
        asks(true, servo_agent_plugin_sdk::ApprovalPolicy::Never),
    );
    session
        .send("run it", &CancellationToken::new())
        .await
        .expect("a blocked call is not a failed turn");
    let seen = take_seen(&blocked);
    assert_eq!(
        points(&seen),
        [servo_agent_plugin_sdk::HookPoint::ToolBefore]
    );
    let vetoed = committed_of(&keeps, on_veto);
    let [
        servo_agent_plugin_sdk::EventPayload::ToolVetoed {
            call_id,
            plugin,
            reason,
            ..
        },
    ] = &vetoed[..]
    else {
        panic!("one refusal: {vetoed:?}");
    };
    assert_eq!(call_id, &CallId::from("call_1"));
    assert_eq!(plugin, "command#2");
    assert_eq!(reason, "blocked by handler");
    assert!(
        committed(&keeps).iter().all(|event| !matches!(
            event.payload,
            servo_agent_plugin_sdk::EventPayload::ToolStarted { .. }
        )),
        "nothing ran"
    );
    let asked = provider.asked();
    assert!(
        results_in(asked.last().expect("a second request"))
            .iter()
            .any(|result| result == "Not run: the hook command#2 refused it: blocked by handler")
    );
}

#[tokio::test]
async fn a_configured_tool_before_allow_does_not_skip_the_call() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let (before, seen) = configured(
        "command#9",
        servo_agent_plugin_sdk::HookPoint::ToolBefore,
        |_| servo_agent_plugin_sdk::HookOutcome::Allow {
            reason: "let it run".to_owned(),
        },
    );
    let provider = Plays::new([running("printf 'ran'"), saying("done", FinishReason::STOP)]);
    let mut session = configured_session(
        &cwd,
        &keeps,
        provider,
        vec![before],
        instructed_prompt(),
        asks(true, servo_agent_plugin_sdk::ApprovalPolicy::Never),
    );
    session
        .send("run it", &CancellationToken::new())
        .await
        .expect("the turn runs");
    assert_eq!(
        take_seen(&seen).len(),
        1,
        "the configured handler was asked"
    );
    assert_eq!(
        committed_of(&keeps, on_result).len(),
        1,
        "allow at tool_before is ignored, so the call ran"
    );
}

/// Records the reading each turn starts with, which is what automatic compaction
/// acts on.
#[derive(Clone, Default)]
struct Measured(Arc<Mutex<Vec<Option<Usage>>>>);

#[async_trait]
impl servo_agent_plugin_sdk::TurnStartHook for Measured {
    async fn call(
        &self,
        input: servo_agent_plugin_sdk::TurnStartInput,
        ctx: &servo_agent_plugin_sdk::SessionCtx,
    ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::TurnStartAnswer> {
        self.0.lock().unwrap().push(ctx.info().last_usage);
        drop(input);
        Ok(servo_agent_plugin_sdk::TurnStartAnswer::Continue)
    }
}

/// The log of a session whose replies reported these input token counts.
async fn log_measuring(input_tokens: &[u64]) -> (Session, Keeps) {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new(
        input_tokens
            .iter()
            .map(|tokens| saying_with_usage("done", *tokens)),
    );
    let mut session = session_with(&cwd, &keeps, provider);
    for _ in input_tokens {
        session
            .send("hello", &CancellationToken::new())
            .await
            .expect("turn");
    }
    (session, keeps)
}

/// What a session resumed from `events` under `set` reads before its next reply:
/// at the start of its first turn, and through the handle a command holds.
async fn read_after_resume(
    events: Vec<Event>,
    mut set: SessionSettings,
) -> (Option<Usage>, Option<u64>) {
    let measured = Measured::default();
    set.hooks = vec![servo_agent_plugin_sdk::RegisteredHook::turn_start(
        "measured",
        Arc::new(measured.clone()),
    )];
    let cwd = std::env::temp_dir();
    let mut session = Session::resume(
        set,
        reload_prompt("resumed"),
        Plays::new([saying("again", FinishReason::STOP)]),
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
        Emitter::new(Arc::new(Keeps::default())),
        &crate::recover::StoredLog::new(events),
        ResumeFindings::default(),
    );
    let shared = crate::child::SharedContext::default();
    session.share_context(&shared);
    let held = shared.get().last_input_tokens;
    session
        .send("go on", &CancellationToken::new())
        .await
        .expect("turn");
    let seen = measured.0.lock().unwrap()[0];
    (seen, held)
}

fn measured_at(input_tokens: u64) -> (Option<Usage>, Option<u64>) {
    (
        Some(Usage::new(input_tokens, 1, None, None)),
        Some(input_tokens),
    )
}

fn an_edit() -> CommittedPayload {
    CommittedPayload::ContextEdit {
        edit: servo_agent_plugin_sdk::ContextEdit::new(
            servo_agent_plugin_sdk::ContextOp::Pin,
            vec![MsgId::from("msg_past")],
            None,
        ),
    }
}

#[tokio::test]
async fn a_resumed_session_reads_the_size_its_last_reply_reported() {
    let (_, keeps) = log_measuring(&[300, 500]).await;

    let read = read_after_resume(keeps.events(), settings(&std::env::temp_dir())).await;

    assert_eq!(read, measured_at(500));
}

#[tokio::test]
async fn a_resume_passes_over_a_reply_that_reported_no_usage() {
    let (_, keeps) = log_measuring(&[500, 0]).await;

    let read = read_after_resume(keeps.events(), settings(&std::env::temp_dir())).await;

    assert_eq!(read, measured_at(500));
}

#[tokio::test]
async fn a_resume_reads_nothing_when_no_reply_was_made() {
    let (_, keeps) = log_measuring(&[]).await;

    let read = read_after_resume(keeps.events(), settings(&std::env::temp_dir())).await;

    assert_eq!(read, (None, None));
}

#[tokio::test]
async fn a_context_edit_after_the_last_reply_leaves_a_resume_nothing_to_read() {
    let (session, keeps) = log_measuring(&[500]).await;
    session.emitter().commit(an_edit());

    let read = read_after_resume(keeps.events(), settings(&std::env::temp_dir())).await;

    assert_eq!(read, (None, None));
}

#[tokio::test]
async fn a_reply_made_after_a_context_edit_is_read_on_resume() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let mut session = session_with(&cwd, &keeps, Plays::new([saying_with_usage("done", 500)]));
    session.emitter().commit(an_edit());
    session
        .send("hello", &CancellationToken::new())
        .await
        .expect("turn");

    assert_eq!(
        super::standing_usage(&keeps.events()).map(|(_, edits)| edits),
        Some(1)
    );
    let read = read_after_resume(keeps.events(), settings(&cwd)).await;

    assert_eq!(read, measured_at(500));
}

/// An edit made while the reply was on its way is logged before it and was not in
/// what it measured, so the count of edits comes from the request.
#[tokio::test]
async fn a_resume_counts_the_edits_the_measured_request_carried() {
    let is_response = |event: &Event| {
        matches!(
            event.payload,
            servo_agent_plugin_sdk::EventPayload::ModelResponse { .. }
        )
    };
    let (session, keeps) = log_measuring(&[500]).await;
    session.emitter().commit(an_edit());
    let mut events = keeps.events();
    let edit = events.pop().expect("the edit");
    let reply = events.iter().position(is_response).expect("a reply");
    let counted = |events: &[Event]| super::standing_usage(events).map(|(_, edits)| edits);

    let mut during = events.clone();
    during.insert(reply, edit);
    assert_eq!(counted(&during), Some(0), "asked before the edit");

    during.retain(|event| {
        !matches!(
            event.payload,
            servo_agent_plugin_sdk::EventPayload::ModelRequest { .. }
        )
    });
    assert_eq!(counted(&during), Some(0), "a request nobody logged");
}

#[tokio::test]
async fn a_model_change_after_the_last_reply_leaves_a_resume_nothing_to_read() {
    let (session, keeps) = log_measuring(&[500]).await;
    session.emitter().commit(CommittedPayload::ModelChanged {
        provider: "test".to_owned(),
        model: "other".to_owned(),
        api: "openai-chat".to_owned(),
        reason: servo_agent_plugin_sdk::ModelChangeReason::Owner,
        from: None,
        error_kind: None,
    });
    let mut set = settings(&std::env::temp_dir());
    set.model = "other".to_owned();

    assert_eq!(read_after_resume(keeps.events(), set).await, (None, None));
}

#[tokio::test]
async fn resuming_on_another_model_or_provider_reads_nothing() {
    let (_, keeps) = log_measuring(&[500]).await;
    let mut other_model = settings(&std::env::temp_dir());
    other_model.model = "other".to_owned();
    let mut other_provider = settings(&std::env::temp_dir());
    other_provider.provider = "other".to_owned();

    for set in [other_model, other_provider] {
        assert_eq!(read_after_resume(keeps.events(), set).await, (None, None));
    }
}

/// The change an earlier resume made is in its own record, not in a
/// `model.changed`.
#[tokio::test]
async fn a_change_an_earlier_resume_made_leaves_the_next_one_nothing_to_read() {
    let (_, keeps) = log_measuring(&[500]).await;
    let cwd = std::env::temp_dir();
    let mut other_model = settings(&cwd);
    other_model.model = "other".to_owned();
    let mut other_provider = settings(&cwd);
    other_provider.provider = "other".to_owned();

    for set in [other_model, other_provider] {
        let earlier = Keeps::default();
        let _resumed = Session::resume(
            set.clone(),
            reload_prompt("resumed"),
            Arc::new(UnusedProvider),
            Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
            Emitter::new(Arc::new(earlier.clone())),
            &crate::recover::StoredLog::new(keeps.events()),
            ResumeFindings::default(),
        );
        let mut events = keeps.events();
        events.extend(earlier.events());

        assert_eq!(read_after_resume(events, set).await, (None, None));
    }
}

/// Ends the turn for a limit, which only the typed answer can say.
struct Capped;

#[async_trait]
impl servo_agent_plugin_sdk::TurnStartHook for Capped {
    async fn call(
        &self,
        _input: servo_agent_plugin_sdk::TurnStartInput,
        _ctx: &servo_agent_plugin_sdk::SessionCtx,
    ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::TurnStartAnswer> {
        Ok(servo_agent_plugin_sdk::TurnStartAnswer::stop_for(
            servo_agent_plugin_sdk::StopKind::new(servo_agent_plugin_sdk::StopKind::LIMIT),
            "capped",
            "raise the cap",
        ))
    }
}

/// What a host decides an exit by has to be on the turn it is handed and in the
/// log a resume reads.
#[tokio::test]
async fn the_kind_and_hint_of_a_stop_reach_the_turn_and_the_log() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([saying("never asked", FinishReason::STOP)]);
    let hooks = vec![servo_agent_plugin_sdk::RegisteredHook::turn_start(
        "capper",
        Arc::new(Capped),
    )];
    let mut session = session_watched(&cwd, &keeps, provider.clone(), hooks);
    let turn = session
        .send("hello", &CancellationToken::new())
        .await
        .expect("a stopped turn is not a failure");

    let mut expected =
        servo_agent_plugin_sdk::StoppedBy::new("capper".to_owned(), "capped".to_owned());
    expected.kind = Some(servo_agent_plugin_sdk::StopKind::new("limit"));
    expected.hint = Some("raise the cap".to_owned());
    assert_eq!(turn.stopped_by, Some(expected.clone()));
    let closing = committed_of(&keeps, on_closing);
    let [servo_agent_plugin_sdk::EventPayload::TurnFinished { stopped_by, .. }] = &closing[..]
    else {
        panic!("one ending: {closing:?}");
    };
    assert_eq!(stopped_by.as_ref(), Some(&expected));
}

/// A plugin's reason can quote what it looked at, a token in a prompt for one. The log,
/// the host that prints the turn, and the hooks that hear it end all get the same words.
#[tokio::test]
async fn a_secret_in_the_reason_of_a_stop_reaches_nobody() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let (end, heard) = configured(
        "command#0",
        servo_agent_plugin_sdk::HookPoint::TurnEnd,
        |_| servo_agent_plugin_sdk::HookOutcome::Continue,
    );
    let gate = pointed(
        "guard",
        servo_agent_plugin_sdk::HookPoint::TurnStart,
        |_| {
            Ok(TestOutcome::Stop {
                reason: "the prompt holds session-secret".to_owned(),
            })
        },
    );
    let mut session = configured_session(
        &cwd,
        &keeps,
        Arc::new(UnusedProvider),
        vec![end, gate],
        instructed_prompt(),
        asks(true, servo_agent_plugin_sdk::ApprovalPolicy::Never),
    );
    session.set_redaction(test_redaction());

    let turn = session
        .send("hello", &CancellationToken::new())
        .await
        .expect("a stopped turn is not a failure");

    let clean = "the prompt holds [redacted]";
    assert_eq!(turn.stopped_by.expect("a plugin stopped it").reason, clean);
    let told = take_seen(&heard);
    assert_eq!(
        told[0].stopped_by.as_ref().expect("who stopped it")["reason"],
        clean
    );
    let events = serde_json::to_string(&keeps.events()).expect("the events serialize");
    assert!(events.contains(clean), "{events}");
    assert!(!events.contains("session-secret"), "{events}");
}

/// A blocked prompt and a blocked model switch give their reason in words of their own.
#[tokio::test]
async fn a_secret_in_the_reason_of_a_block_reaches_nobody() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let blocks = |point| {
        handled("guard", point, |_: &servo_agent_plugin_sdk::HookPayload| {
            servo_agent_plugin_sdk::HookOutcome::Block {
                reason: "it holds session-secret".to_owned(),
            }
        })
    };
    let mut set = settings(&cwd);
    set.providers = Some(Arc::new(AnyModel {
        refuse: "nobody/none",
    }));
    set.hooks = vec![
        blocks(servo_agent_plugin_sdk::HookPoint::UserMessage),
        blocks(servo_agent_plugin_sdk::HookPoint::PreModelSwitch),
    ];
    let mut session = session_with_settings(&cwd, &keeps, set, Arc::new(UnusedProvider));
    session.set_redaction(test_redaction());

    session
        .send("hello", &CancellationToken::new())
        .await
        .expect("a blocked turn is a completed turn");
    let error = session
        .set_model("beta/other")
        .await
        .expect_err("the gate refuses the switch")
        .to_string();

    assert!(error.contains("it holds [redacted]"), "{error}");
    let events = serde_json::to_string(&keeps.events()).expect("the events serialize");
    assert!(
        events.contains("the prompt was blocked by guard: it holds [redacted]"),
        "{events}"
    );
    assert!(!events.contains("session-secret"), "{events}");
}

/// The model is told why its call was refused, in the same words as the log.
#[tokio::test]
async fn a_secret_in_the_reason_of_a_refused_call_is_kept_from_the_model() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let provider = Plays::new([running("echo hi"), saying("understood", FinishReason::STOP)]);
    let gate = pointed(
        "gate",
        servo_agent_plugin_sdk::HookPoint::ToolBefore,
        |_| {
            Ok(TestOutcome::Deny {
                reason: "it holds session-secret".to_owned(),
            })
        },
    );
    let mut session = session_watched(&cwd, &keeps, provider.clone(), vec![gate]);
    session.set_redaction(test_redaction());
    session
        .send("run it", &CancellationToken::new())
        .await
        .expect("a refused call is not a failed turn");

    let asked = provider.asked();
    let told = results_in(asked.last().expect("two requests"));
    assert_eq!(
        told,
        ["Not run: the hook gate refused it: it holds [redacted]"]
    );
    let events = serde_json::to_string(&keeps.events()).expect("the events serialize");
    assert!(!events.contains("session-secret"), "{events}");
}

/// The identity view, counted. It keeps the identity id, so the session treats
/// what it shows as recomputable from the log.
#[derive(Debug, Default)]
struct CountedView(Arc<AtomicUsize>);

impl ContextPolicy for CountedView {
    fn id(&self) -> &str {
        servo_agent_plugin_sdk::IDENTITY_CONTEXT_POLICY_ID
    }

    fn view(&self, snapshot: &servo_agent_plugin_sdk::SessionSnapshot) -> Vec<Message> {
        self.0.fetch_add(1, Ordering::Relaxed);
        snapshot.messages.clone()
    }
}

/// A view is a copy of the whole transcript, so a round builds one. A second is
/// only worth it to find out whether something rewrote what goes out.
#[tokio::test]
async fn a_round_builds_one_view_when_redaction_changes_no_message() {
    let cwd = std::env::temp_dir();
    let views = Arc::new(AtomicUsize::new(0));
    let mut session = session_with(&cwd, &Keeps::default(), Arc::new(Answers::default()))
        .with_context_policy(Arc::new(CountedView(Arc::clone(&views))));
    session.set_redaction(test_redaction());

    session
        .send("nothing to hide", &CancellationToken::new())
        .await
        .expect("the turn runs");

    assert_eq!(views.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn the_entries_are_lent_rather_than_copied_out() {
    let cwd = std::env::temp_dir();
    let mut session = session_with(
        &cwd,
        &Keeps::default(),
        Arc::new(Answers::replying("hello")),
    );
    assert!(session.entries().is_empty(), "nothing has been said yet");

    session
        .send("hi", &CancellationToken::new())
        .await
        .expect("the turn runs");

    let said: Vec<String> = session
        .entries()
        .iter()
        .map(|entry| entry.message.text())
        .collect();
    assert_eq!(said, ["hi", "hello"]);
}

/// Something only a task on the runtime can answer, so a call that waits for the
/// answer gets one only when it is not holding the runtime's thread.
#[derive(Clone, Debug)]
struct NeedsTheRuntime(tokio::sync::mpsc::UnboundedSender<std::sync::mpsc::Sender<()>>);

impl NeedsTheRuntime {
    /// Must be made on the runtime that answers, which is a test's one thread.
    fn start() -> Self {
        let (asks, mut asked) =
            tokio::sync::mpsc::unbounded_channel::<std::sync::mpsc::Sender<()>>();
        tokio::spawn(async move {
            while let Some(answer) = asked.recv().await {
                let _ = answer.send(());
            }
        });
        Self(asks)
    }

    fn ask(&self, what: &str) -> super::Result<()> {
        let (answer, answered) = std::sync::mpsc::channel();
        self.0.send(answer).expect("the answering task is alive");
        answered
            .recv_timeout(std::time::Duration::from_secs(2))
            .map_err(|_| super::Error::Other(format!("{what} held the runtime's thread")))
    }
}

#[async_trait]
impl Provider for NeedsTheRuntime {
    fn id(&self) -> &str {
        "chat_completions"
    }

    fn encode(&self, request: &ModelRequest) -> super::Result<WireRequest> {
        self.ask("the encode")?;
        Answers::default().encode(request)
    }

    fn encoder_version(&self) -> u32 {
        Answers::default().encoder_version()
    }

    async fn send(
        &self,
        wire: WireRequest,
        cancel: CancellationToken,
    ) -> super::Result<BoxStream<'static, super::Result<ModelDelta>>> {
        Answers::default().send(wire, cancel).await
    }
}

/// A blob store whose every call waits on the runtime.
#[derive(Debug)]
struct AsksTheRuntime {
    runtime: NeedsTheRuntime,
    blobs: Captures,
}

impl super::BlobStore for AsksTheRuntime {
    fn write(&self, bytes: &[u8]) -> super::Result<servo_agent_plugin_sdk::BlobRef> {
        self.runtime.ask("a blob write")?;
        self.blobs.write(bytes)
    }

    fn read(&self, blob: &servo_agent_plugin_sdk::BlobRef) -> super::Result<Vec<u8>> {
        self.runtime.ask("a blob read")?;
        self.blobs.read(blob)
    }
}

#[tokio::test]
async fn a_request_is_encoded_off_the_runtime() {
    let cwd = std::env::temp_dir();
    let provider = Arc::new(NeedsTheRuntime::start());
    let mut session = session_with(&cwd, &Keeps::default(), provider);

    session
        .send("hi", &CancellationToken::new())
        .await
        .expect("the turn runs");
}

/// An attachment can be tens of megabytes, both when it is stored and when a
/// session reads it back to send it again.
#[tokio::test]
async fn an_attachment_is_stored_and_read_back_off_the_runtime() {
    let cwd = std::env::temp_dir();
    let mut session = session_with(&cwd, &Keeps::default(), Arc::new(Answers::default()));
    session.settings.blobs = Some(Arc::new(AsksTheRuntime {
        runtime: NeedsTheRuntime::start(),
        blobs: Captures::default(),
    }));
    let cancel = CancellationToken::new();
    session
        .send_with(
            "look",
            vec![crate::Attachment::new("shot.png", PNG.to_vec())],
            &cancel,
        )
        .await
        .expect("the attachment is stored");
    // As a resumed session stands: the log cites the blob, the bytes are on disk.
    *session.media.lock().expect("no test poisons the lock") = Default::default();

    session
        .send("again", &cancel)
        .await
        .expect("the attachment is read back");
}

#[tokio::test]
async fn the_list_a_request_cites_is_stored_off_the_runtime() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    // A view the log cannot be trusted to reproduce always cites a blob.
    let mut session = session_with(&cwd, &keeps, Arc::new(Answers::default()))
        .with_context_policy(Arc::new(OwnView));
    session.settings.blobs = Some(Arc::new(AsksTheRuntime {
        runtime: NeedsTheRuntime::start(),
        blobs: Captures::default(),
    }));

    session
        .send("hi", &CancellationToken::new())
        .await
        .expect("the turn runs");

    assert!(
        keeps.events().iter().any(|event| matches!(
            event.payload,
            servo_agent_plugin_sdk::EventPayload::ModelRequest {
                messages_blob: Some(_),
                ..
            }
        )),
        "the request cites the stored list"
    );
}

#[derive(Debug)]
struct OwnView;

impl ContextPolicy for OwnView {
    fn id(&self) -> &str {
        "test.own"
    }

    fn view(&self, snapshot: &servo_agent_plugin_sdk::SessionSnapshot) -> Vec<Message> {
        snapshot.messages.clone()
    }
}

/// Moving the encode to another thread must not turn its panic into an error.
#[tokio::test]
#[should_panic(expected = "the encoder broke")]
async fn a_panic_while_encoding_still_unwinds_the_turn() {
    struct Panics;

    #[async_trait]
    impl Provider for Panics {
        fn id(&self) -> &str {
            "chat_completions"
        }

        fn encode(&self, _request: &ModelRequest) -> super::Result<WireRequest> {
            panic!("the encoder broke");
        }

        fn encoder_version(&self) -> u32 {
            1
        }

        async fn send(
            &self,
            _wire: WireRequest,
            _cancel: CancellationToken,
        ) -> super::Result<BoxStream<'static, super::Result<ModelDelta>>> {
            unreachable!("nothing was encoded")
        }
    }

    let cwd = std::env::temp_dir();
    let mut session = session_with(&cwd, &Keeps::default(), Arc::new(Panics));
    let _ = session.send("hi", &CancellationToken::new()).await;
}

/// A session whose shell keeps background jobs under `dir`.
fn session_keeping_jobs(cwd: &Path, dir: &Path) -> Session {
    let mut shell = ShellSettings::new(cwd);
    shell.session_dir = Some(dir.to_path_buf());
    Session::start(
        settings(cwd),
        reload_prompt("jobs"),
        Arc::new(UnusedProvider),
        Shell::new(Arc::new(LocalExecutor::new()), shell),
        Emitter::new(Arc::new(Keeps::default())),
    )
}

async fn job_log_of(session: &Session, cwd: &Path) -> String {
    use servo_agent_plugin_sdk::BackgroundProcesses as _;
    let jobs = session.background().expect("a session directory");
    let argv = ["/bin/sh", "-c", "echo session-secret"].map(str::to_owned);
    jobs.start("job", &argv, cwd).await.expect("starts");
    let status = jobs
        .wait("job", Some(std::time::Duration::from_secs(30)))
        .await
        .expect("finishes");
    std::fs::read_to_string(status.log).expect("the log")
}

#[tokio::test]
async fn the_sessions_boundary_redacts_its_background_job_logs() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let dir = tempfile::tempdir().expect("temp dir");
    let mut session = session_keeping_jobs(cwd.path(), dir.path());

    session.set_redaction(test_redaction());

    assert_eq!(job_log_of(&session, cwd.path()).await, "[redacted]\n");
}

#[tokio::test]
async fn a_reload_that_brings_a_redactor_reaches_later_job_logs() {
    let cwd = tempfile::tempdir().expect("temp dir");
    let dir = tempfile::tempdir().expect("temp dir");
    let mut session = session_keeping_jobs(cwd.path(), dir.path());
    let reloaded = cwd.path().to_path_buf();
    session.set_refresher(Arc::new(ClosureRefresher(move |_: &SessionSettings| {
        let mut fresh = refresh(&reloaded, reload_prompt("jobs"));
        fresh.redaction = test_redaction();
        Ok(fresh)
    })));

    session.reload().await.expect("the reload succeeds");

    assert_eq!(job_log_of(&session, cwd.path()).await, "[redacted]\n");
}

fn signed(signature: &str) -> Option<servo_agent_plugin_sdk::ProviderOpaque> {
    Some(servo_agent_plugin_sdk::ProviderOpaque::new(
        serde_json::json!(signature),
    ))
}

fn thinking(block: u32, text: &str, signature: Option<&str>) -> super::Result<ModelDelta> {
    Ok(ModelDelta::Reasoning(
        ReasoningDelta::new(text)
            .with_block(Some(block))
            .with_opaque(signature.and_then(signed)),
    ))
}

fn answering(block: u32, text: &str) -> super::Result<ModelDelta> {
    Ok(ModelDelta::Text(
        TextDelta::new(text).with_block(Some(block)),
    ))
}

/// What a surface was streamed: the block each piece names, whether it was a
/// thought, its words, and the provider data that came with it.
type Shown = (Option<u32>, bool, String, Option<serde_json::Value>);

fn shown(keeps: &Keeps) -> Vec<Shown> {
    keeps
        .events()
        .into_iter()
        .filter_map(|event| match event.payload {
            servo_agent_plugin_sdk::EventPayload::Transient(
                servo_agent_plugin_sdk::TransientPayload::ModelDelta {
                    block,
                    reasoning,
                    text,
                    opaque,
                    ..
                },
            ) => {
                let thought = reasoning.is_some();
                let words = reasoning.or(text)?;
                let opaque = opaque
                    .map(|opaque| serde_json::to_value(opaque).expect("provider data serializes"));
                Some((block, thought, words, opaque))
            }
            _ => None,
        })
        .collect()
}

async fn replied(
    deltas: Vec<super::Result<ModelDelta>>,
    redaction: Option<crate::plugins::RedactionBoundary>,
) -> (Keeps, Vec<servo_agent_plugin_sdk::AssistantBlock>) {
    let keeps = Keeps::default();
    let mut session = session_with(&std::env::temp_dir(), &keeps, Plays::new([deltas]));
    if let Some(redaction) = redaction {
        session.set_redaction(redaction);
    }
    session
        .send("answer", &CancellationToken::new())
        .await
        .expect("the turn runs");
    let replies = committed_of(&keeps, on_reply);
    let servo_agent_plugin_sdk::EventPayload::ModelResponse { blocks, .. } = &replies[0] else {
        panic!("one reply: {replies:?}");
    };
    let blocks = blocks.clone();
    (keeps, blocks)
}

#[tokio::test]
async fn numbered_pieces_join_their_block_and_keep_its_provider_data() {
    use servo_agent_plugin_sdk::AssistantBlock;

    let (keeps, blocks) = replied(
        vec![
            thinking(0, "a", Some("first")),
            thinking(1, "b", Some("second")),
            thinking(0, "c", None),
            Ok(ModelDelta::Text(
                TextDelta::new("x")
                    .with_block(Some(2))
                    .with_opaque(signed("phase")),
            )),
            Ok(ModelDelta::Text(TextDelta::new("y"))),
            answering(3, "z"),
            finishing(FinishReason::STOP),
        ],
        None,
    )
    .await;

    assert_eq!(
        blocks,
        [
            AssistantBlock::reasoning("ac", signed("first")),
            AssistantBlock::reasoning("b", signed("second")),
            AssistantBlock::Text(
                servo_agent_plugin_sdk::TextBlock::new("xy").with_opaque(signed("phase"))
            ),
            AssistantBlock::text("z"),
        ],
        "a number joins its block wherever it is, and no number joins the newest"
    );
    let numbers: Vec<_> = shown(&keeps)
        .into_iter()
        .map(|(block, _, words, _)| (block, words))
        .collect();
    assert_eq!(
        numbers,
        [
            (Some(0), "a".to_owned()),
            (Some(1), "b".to_owned()),
            (Some(0), "c".to_owned()),
            (Some(2), "x".to_owned()),
            (None, "y".to_owned()),
            (Some(3), "z".to_owned()),
        ]
    );
}

/// An unnumbered piece after a block of the other kind starts a block, as it
/// did before pieces could be numbered.
#[tokio::test]
async fn an_unnumbered_piece_starts_a_block_after_one_of_the_other_kind() {
    use servo_agent_plugin_sdk::AssistantBlock;

    let (_, blocks) = replied(
        vec![
            answering(0, "one"),
            thinking(1, "hm", None),
            Ok(ModelDelta::Text(TextDelta::new("two"))),
            finishing(FinishReason::STOP),
        ],
        None,
    )
    .await;

    assert_eq!(
        blocks,
        [
            AssistantBlock::text("one"),
            AssistantBlock::reasoning("hm", None),
            AssistantBlock::text("two"),
        ]
    );
}

/// The redactor holds back a piece that could be the start of a secret. Provider
/// data leaves under its own block; the held words wait for what follows them,
/// because showing them at the boundary would leave the redactor unable to see
/// a secret that crosses it.
#[tokio::test]
async fn a_signature_leaves_with_its_block_while_held_words_wait_for_what_follows() {
    let (keeps, _) = replied(
        vec![
            thinking(0, "s", Some("first")),
            thinking(1, "more", Some("second")),
            answering(2, "as"),
            answering(3, "done"),
            finishing(FinishReason::STOP),
        ],
        Some(streaming_test_redaction()),
    )
    .await;

    let first = Some(serde_json::json!("first"));
    let second = Some(serde_json::json!("second"));
    assert_eq!(
        shown(&keeps),
        [
            (Some(0), true, String::new(), first),
            (Some(1), true, "smore".to_owned(), second),
            (Some(2), false, "a".to_owned(), None),
            (Some(3), false, "sdone".to_owned(), None),
        ]
    );
}

/// A secret split across two blocks of one kind reads as one string wherever
/// the blocks are run together, so neither the live stream nor the record may
/// hold it.
#[tokio::test]
async fn a_secret_split_across_blocks_is_neither_shown_nor_recorded() {
    use servo_agent_plugin_sdk::AssistantBlock;

    for redaction in [test_redaction, streaming_test_redaction] {
        let (keeps, blocks) = replied(
            vec![
                thinking(0, "session-", Some("first")),
                thinking(1, "secret", None),
                answering(2, "session-"),
                thinking(3, " hm", None),
                answering(4, "secret answer"),
                finishing(FinishReason::STOP),
            ],
            Some(redaction()),
        )
        .await;

        let live = shown(&keeps);
        for thought in [true, false] {
            let run: String = live
                .iter()
                .filter(|(_, kind, ..)| *kind == thought)
                .map(|(_, _, words, _)| words.as_str())
                .collect();
            assert!(!run.contains("session-secret"), "{run}");
            assert!(run.contains("[redacted]"), "{run}");
        }
        assert_eq!(
            blocks,
            [
                AssistantBlock::reasoning("[redacted] hm", signed("first")),
                AssistantBlock::reasoning("", None),
                AssistantBlock::text("[redacted] answer"),
                AssistantBlock::reasoning("", None),
                AssistantBlock::text(""),
            ],
            "the run of one kind is kept redacted in its first block"
        );
    }
}

/// Blocks that hold no secret between them keep their own words.
#[tokio::test]
async fn redaction_leaves_blocks_without_a_secret_as_they_were() {
    use servo_agent_plugin_sdk::AssistantBlock;

    let (_, blocks) = replied(
        vec![
            answering(0, "one"),
            answering(1, "two"),
            finishing(FinishReason::STOP),
        ],
        Some(streaming_test_redaction()),
    )
    .await;

    assert_eq!(
        blocks,
        [AssistantBlock::text("one"), AssistantBlock::text("two")]
    );
}

/// A redactor that cannot release anything early redacts a field whole when the
/// reply ends. Text that waited behind a thought is part of that field, however
/// long it is.
#[tokio::test]
async fn a_long_answer_behind_a_held_thought_is_shown_whole_when_the_reply_ends() {
    let answer = "word ".repeat(5_000);
    let (keeps, _) = replied(
        vec![
            thinking(0, "hm", None),
            answering(1, &answer),
            finishing(FinishReason::STOP),
        ],
        Some(test_redaction()),
    )
    .await;

    let text: String = shown(&keeps)
        .into_iter()
        .filter(|(_, thought, ..)| !thought)
        .map(|(_, _, words, _)| words)
        .collect();
    assert_eq!(text.len(), answer.len());
}

/// The request a model is sent is redacted the same way, so a value learned
/// after a reply was recorded cannot go out split across its blocks.
#[test]
fn a_request_redacts_a_secret_split_across_a_messages_blocks() {
    use servo_agent_plugin_sdk::AssistantBlock;

    let mut message = Message::assistant_blocks(vec![
        AssistantBlock::text("session-"),
        AssistantBlock::text("secret"),
    ]);
    let pass = test_redaction().pass().expect("a redactor is installed");

    assert!(pass.message(&mut message));
    assert_eq!(message.text(), "[redacted]");
}

fn pattern_pass() -> crate::plugins::RedactionPass {
    crate::plugins::RedactionBoundary::new(
        Some(Arc::new(
            servo_agent_plugin_sdk::redaction::PatternRedactor::new(),
        )),
        None,
    )
    .pass()
    .expect("a redactor is installed")
}

fn redacted_blocks(blocks: &[&str]) -> Vec<String> {
    let mut blocks: Vec<String> = blocks.iter().map(|block| (*block).to_owned()).collect();
    pattern_pass().run_together(blocks.iter_mut().collect());
    blocks
}

/// Run together, two blocks can hide a match that either shows alone: a token
/// that starts a block has a word boundary there and none in the joined text.
#[test]
fn a_match_that_joining_would_hide_is_still_redacted() {
    let blocks = redacted_blocks(&["prefix", "sk-abcdefghijklmnop sk-zyxwvutsrqponmlk "]);

    let all = blocks.concat();
    assert!(!all.contains("sk-abcdefghijklmnop"), "{all}");
    assert!(!all.contains("sk-zyxwvutsrqponmlk"), "{all}");
}

#[test]
fn a_secret_inside_one_block_leaves_the_other_blocks_their_words() {
    let blocks = redacted_blocks(&["before ", "sk-abcdefghijklmnop after"]);

    assert_eq!(blocks[0], "before ");
    assert!(blocks[1].contains("after"), "{blocks:?}");
    assert!(!blocks[1].contains("sk-abcdefghijklmnop"), "{blocks:?}");
}

#[test]
fn a_secret_in_the_first_of_two_blocks_keeps_both_in_place() {
    let blocks = redacted_blocks(&["sk-abcdefghijklmnop ", "after"]);

    assert_eq!(blocks[1], "after", "{blocks:?}");
    assert!(!blocks[0].contains("sk-abcdefghijklmnop"), "{blocks:?}");
}

/// A consumer joins live pieces by their number, so a provider that returns to
/// an earlier block would have it put together words the redactor never saw
/// side by side. The rest of that block is left to the committed record.
#[tokio::test]
async fn a_returned_to_block_is_not_streamed_again_while_redaction_is_active() {
    for (piece, thought) in [
        (
            thinking_piece as fn(u32, &str) -> super::Result<ModelDelta>,
            true,
        ),
        (answering, false),
    ] {
        let (keeps, _) = replied(
            vec![
                piece(0, "hello "),
                piece(1, "secret"),
                piece(0, "session-"),
                piece(1, " ok"),
                finishing(FinishReason::STOP),
            ],
            Some(streaming_test_redaction()),
        )
        .await;

        let shown: Vec<_> = shown(&keeps)
            .into_iter()
            .filter(|(_, kind, ..)| *kind == thought)
            .map(|(block, _, words, _)| (block, words))
            .collect();
        assert_eq!(
            shown,
            [
                (Some(0), "hello ".to_owned()),
                (Some(1), "secret".to_owned()),
                (Some(1), " ok".to_owned()),
            ]
        );
    }
}

fn thinking_piece(block: u32, text: &str) -> super::Result<ModelDelta> {
    thinking(block, text, None)
}

/// The endpoint picks the indexes, and one at the end of the range left no
/// higher number for the call that shared it.
#[test]
fn two_calls_that_share_the_last_index_there_is_are_told_apart() {
    let mut slots = super::ToolCallSlots::default();
    let mut admitted = |id: &str| {
        let delta = slots.admit(ModelDelta::ToolCall {
            index: u32::MAX,
            id: Some(CallId::from(id.to_owned())),
            name: None,
            arguments: None,
            opaque: None,
        });
        let ModelDelta::ToolCall { index, .. } = delta else {
            panic!("still a call");
        };
        index
    };
    assert_eq!((admitted("a"), admitted("b")), (u32::MAX, 0));
}

/// A name and a limit given at the start belong to the session, which has no log until
/// something is sent: they follow the record that names it.
#[tokio::test]
async fn what_a_session_is_started_as_is_written_with_its_identity() {
    let cwd = std::env::temp_dir();
    let keeps = Keeps::default();
    let main = Plays::new([saying("done", FinishReason::STOP)]);
    let summarizer = Plays::new([saying("Generated", FinishReason::STOP)]);
    let mut set = settings(&cwd);
    set.providers = Some(Arc::new(Summarizing(Arc::clone(&summarizer))));
    let mut session = session_with_settings(&cwd, &keeps, set, main);
    session.set_auto_title(true);
    session.record_read_only();
    assert_eq!(session.name(" Login page ").expect("a name"), "Login page");
    assert!(session.name("\n").is_err());
    assert!(keeps.events().is_empty(), "nothing was sent yet");

    session
        .send("hello", &CancellationToken::new())
        .await
        .expect("a turn");
    let events = committed(&keeps);
    assert!(matches!(
        events[0].payload,
        servo_agent_plugin_sdk::EventPayload::SessionCreated { .. }
    ));
    assert_eq!(
        events[1..3]
            .iter()
            .map(|event| &event.payload)
            .collect::<Vec<_>>(),
        [
            &servo_agent_plugin_sdk::EventPayload::SessionReadOnly {},
            &servo_agent_plugin_sdk::EventPayload::SessionRenamed {
                title: "Login page".to_owned(),
                generated: false,
            }
        ]
    );
    assert!(summarizer.asked().is_empty(), "the chosen name stays");
    assert!(super::recorded_read_only(&events));

    // The one command it can run is read back too, but not from what a fork copied.
    assert_eq!(super::recorded_only_command(&events), None);
    session.record_only_command("mcp-jira");
    let mut events = committed(&keeps);
    let only = super::recorded_only_command(&events);
    assert_eq!(only.as_deref(), Some("mcp-jira"));
    let through = events.last().and_then(servo_agent_plugin_sdk::Event::seq);
    let servo_agent_plugin_sdk::EventPayload::SessionCreated { forked_from, .. } =
        &mut events[0].payload
    else {
        panic!("it starts with that");
    };
    let through = through.expect("it is stored");
    *forked_from = Some(servo_agent_plugin_sdk::protocol::ForkedFrom::new(
        "sess_0".into(),
        1,
        through,
    ));
    assert_eq!(super::recorded_only_command(&events), None);

    // Once the log names the session, the record is written at once.
    session.record_read_only();
    assert!(matches!(
        committed(&keeps).last().expect("a record").payload,
        servo_agent_plugin_sdk::EventPayload::SessionReadOnly {}
    ));
}

/// A sink that writes the log the way the store's writer does, so the saved usage
/// can be read back from the same directory.
struct FileLog(Arc<Mutex<std::fs::File>>);

impl crate::EventSink for FileLog {
    fn write(&self, event: servo_agent_plugin_sdk::Event) -> std::io::Result<()> {
        use std::io::Write as _;
        if !event.is_committed() {
            return Ok(());
        }
        let mut line = serde_json::to_vec(&event).map_err(std::io::Error::other)?;
        line.push(b'\n');
        self.0
            .lock()
            .expect("no test poisons the lock")
            .write_all(&line)
    }
}

#[tokio::test]
async fn closing_a_session_saves_what_it_used_beside_its_log() {
    let dir = tempfile::tempdir().expect("a directory");
    let session_dir = dir.path().join("sess_1");
    std::fs::create_dir_all(&session_dir).expect("a session directory");
    let log = std::fs::File::create(session_dir.join(servo_agent_plugin_sdk::EVENTS_FILE))
        .expect("a log file");
    let cwd = std::env::temp_dir();
    let mut set = settings(&cwd);
    set.session_dir = Some(session_dir.clone());
    let provider = Plays::new([saying_with_usage("hello", 500)]);
    let mut session = Session::start(
        set,
        crate::prompt::render(
            &PromptEnv::new("linux", "x86_64", "."),
            &servo_agent_plugin_sdk::Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        )
        .await,
        provider,
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
        Emitter::new(Arc::new(FileLog(Arc::new(Mutex::new(log))))),
    );

    session
        .send("hello", &CancellationToken::new())
        .await
        .expect("a turn");
    session
        .end_with(
            EndReason::Completed,
            Some(servo_agent_plugin_sdk::AnswerResult::fits(
                serde_json::json!(null),
            )),
        )
        .await
        .expect("the session ends");

    let log_path = session_dir.join(servo_agent_plugin_sdk::EVENTS_FILE);
    let saved = servo_agent_plugin_sdk::usage_file::read_for(&session_dir, &log_path)
        .expect("its usage is saved for the complete log");
    let [request] = saved.requests.as_slice() else {
        panic!("one request: {:?}", saved.requests);
    };
    assert_eq!(request.turn, Some(1));
    assert_eq!(request.round, Some(1));
    assert_eq!(
        request
            .usage
            .map(|usage| (usage.input_tokens, usage.output_tokens)),
        Some((500, 1))
    );
}

#[tokio::test]
async fn a_session_whose_log_failed_saves_no_usage() {
    let dir = tempfile::tempdir().expect("a directory");
    let session_dir = dir.path().join("sess_1");
    std::fs::create_dir_all(&session_dir).expect("a session directory");
    std::fs::write(
        servo_agent_plugin_sdk::usage_file::path(&session_dir),
        b"stale",
    )
    .expect("a stale file");
    let cwd = std::env::temp_dir();
    let mut set = settings(&cwd);
    set.session_dir = Some(session_dir.clone());
    let mut session = Session::start(
        set,
        crate::prompt::render(
            &PromptEnv::new("linux", "x86_64", "."),
            &servo_agent_plugin_sdk::Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        )
        .await,
        Arc::new(UnusedProvider),
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
        Emitter::new(Arc::new(FailingSink)),
    );
    let _ = session.send("hello", &CancellationToken::new()).await;
    assert!(session.log_failure().is_some());
    let _ = session.end(EndReason::Completed).await;

    assert!(!servo_agent_plugin_sdk::usage_file::path(&session_dir).exists());
}

#[tokio::test]
async fn a_close_before_a_turn_saves_the_usage_of_the_log_it_was_resumed_from() {
    let dir = tempfile::tempdir().expect("a directory");
    let session_dir = dir.path().join("sess_1");
    std::fs::create_dir_all(&session_dir).expect("a session directory");
    let log = session_dir.join(servo_agent_plugin_sdk::EVENTS_FILE);
    std::fs::write(&log, concat!(
        r#"{"seq":1,"ts":"2026-12-18T10:00:00.000Z","type":"session.created","schema_version":12,"session_id":"sess_1","depth":0,"cwd":"/work","model":"scenario","provider":"mock","api":"chat_completions","executor":"none","servo_version":"0.0.0","plugins":[],"system_prompt_sha256":"abc","system_prompt_blob":"sha256:abc"}"#, "\n",
        r#"{"seq":2,"ts":"2026-12-18T10:00:01.000Z","type":"turn.started","turn_id":"turn_1"}"#, "\n",
        r#"{"seq":3,"ts":"2026-12-18T10:00:02.000Z","type":"model.request","turn_id":"turn_1","req_id":"req_1","attempt":1,"provider":"mock","api":"chat_completions","encoder_version":1,"model":"scenario","message_ids":[],"params":{},"system_prompt_sha256":"abc","body_sha256":"def","body_len":10}"#, "\n",
        r#"{"seq":4,"ts":"2026-12-18T10:00:03.000Z","type":"model.response","req_id":"req_1","msg_id":"msg_2","text":"ok","tool_calls":[],"finish_reason":"stop","usage":{"input_tokens":10,"output_tokens":2},"latency_ms":1,"reply_blob":"sha256:abc","interrupted":false}"#, "\n",
        r#"{"seq":5,"ts":"2026-12-18T10:00:04.000Z","type":"turn.finished","turn_id":"turn_1","reason":"completed"}"#, "\n"
    ))
    .expect("a log");
    crate::store::save_usage(&session_dir).expect("the original summary");
    // A resume appends its record before anything else, and then the owner leaves.
    let mut text = std::fs::read_to_string(&log).expect("the log");
    text.push_str("{\"seq\":6,\"ts\":\"2026-12-19T10:00:00.000Z\",\"type\":\"session.resumed\",\"schema_version\":12,\"recovered_events\":5,\"dropped_bytes\":0,\"servo_version\":\"0.0.0\",\"system_prompt_sha256\":\"abc\",\"system_prompt_blob\":\"sha256:abc\"}\n");
    std::fs::write(&log, text).expect("the resumed log");
    assert!(
        servo_agent_plugin_sdk::usage_file::read_for(&session_dir, &log).is_none(),
        "the old summary no longer describes the resumed log"
    );

    let cwd = std::env::temp_dir();
    let mut set = settings(&cwd);
    set.session_dir = Some(session_dir.clone());
    let mut session = Session::start(
        set,
        crate::prompt::render(
            &PromptEnv::new("linux", "x86_64", "."),
            &servo_agent_plugin_sdk::Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        )
        .await,
        Arc::new(UnusedProvider),
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
        Emitter::new(Arc::new(DiscardEvents)),
    );
    session
        .end(EndReason::Completed)
        .await
        .expect("the session closes");

    let saved = servo_agent_plugin_sdk::usage_file::read_for(&session_dir, &log)
        .expect("the resumed log has a summary again");
    assert_eq!(saved.requests.len(), 1);
}

/// What a command showed the user is stored as it came, and its words are redacted. When
/// it can't be stored, the log cites nothing, the user is warned, and the model reads why.
#[tokio::test]
async fn what_the_user_is_shown_is_stored_redacted_or_said_to_be_missing() {
    use crate::dispatch::{OneToUser, ToUser};
    use servo_agent_plugin_sdk::{CommittedPayload, EventPayload, PictureToShow};

    let shown = || {
        let picture = PictureToShow::new("a.png", b"the file".to_vec())
            .with_caption(Some("With session-secret".to_owned()));
        vec![ToUser {
            pictures: vec![OneToUser {
                picture,
                media_type: "image/png",
                size: (4, 2),
            }],
            compare: false,
        }]
    };
    let cwd = std::env::temp_dir();
    let id = CallId::from("call_1");
    let keeps = Keeps::default();
    let over = |blobs: Option<Arc<dyn super::BlobStore>>| {
        let set = SessionSettings {
            blobs,
            ..settings(&cwd)
        };
        let mut session = started(set, &cwd, Arc::new(keeps.clone()));
        session.set_redaction(test_redaction());
        session
    };

    let captures = Arc::new(Captures::default());
    let session = over(Some(captures.clone()));
    let kept = session.keep_shown(&id, shown()).await.expect("it is kept");
    let [CommittedPayload::PicturesShown { pictures, .. }] = &kept[..] else {
        panic!("one event: {kept:?}")
    };
    assert_eq!(pictures[0].caption.as_deref(), Some("With [redacted]"));
    let blob = super::BlobStore::read(&*captures, &pictures[0].blob);
    assert_eq!(blob.expect("its file"), b"the file");
    let none = session.keep_shown(&id, Vec::new()).await;
    assert_eq!(none.map(|all| all.len()).ok(), Some(0));

    for (blobs, why) in [
        (None, "no blob store"),
        (
            Some(Arc::new(FailingBlobs) as Arc<dyn super::BlobStore>),
            "the disk is full",
        ),
    ] {
        let session = over(blobs);
        let error = session.keep_shown(&id, shown()).await;
        let note = session.leaves_out_pictures(&error.expect_err("it is not kept"));
        assert!(note.contains(why), "{note}");
    }
    let warned = committed_of(&keeps, |payload| {
        matches!(payload, EventPayload::Warning { .. })
    });
    assert_eq!(warned.len(), 2, "{warned:?}");
}
