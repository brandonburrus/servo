use servo_agent_plugin_sdk::TextDelta;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;
use servo_agent_plugin_sdk::{
    ContentPart, EventPayload, FinishReason, Input, Message, ModelDelta, ModelRequest, PromptEnv,
    ReasoningEffort, TranscriptEntry, TurnReason,
};
use servo_agent_plugin_sdk::{Contributions, EndReason, Provider, SessionHandle};
use tokio_util::sync::CancellationToken;

use super::{
    ChildHost, ChildRequest, Children, CurrentSession, EXECUTING, Hosting, Lineage, ModelSelector,
    SessionOps, SessionRef, answer_since, answered, commands_from, end_reason, granted_from,
    spec_json, turn,
};
use crate::config::{CommandRule, PermissionsConfig};
use crate::permissions::Permissions;
use crate::plugins::RedactionBoundary;
use crate::{
    DiscardEvents, Emitter, EventSink, Identity, LocalExecutor, RetryPolicy,
    SYSTEM_PROMPT_WARN_LIMIT, Session, Shell, ShellSettings,
};

/// Answers every turn with the text of the last thing it was asked, so a test
/// can tell one turn's reply from another's.
struct Echo;

#[async_trait]
impl Provider for Echo {
    fn id(&self) -> &str {
        "echo"
    }

    fn encode(
        &self,
        req: &ModelRequest,
    ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::WireRequest> {
        let mut asked: String = req
            .messages
            .iter()
            .rev()
            .find_map(|message| match message {
                Message::User { content, .. } => Some(
                    content
                        .iter()
                        .filter_map(|part| match part {
                            ContentPart::Text { text } => Some(text.as_str()),
                            _ => None,
                        })
                        .collect::<String>(),
                ),
                _ => None,
            })
            .unwrap_or_default();
        // Echoed back, so a test can see what a child was sent for the knob.
        if let Some(format) = req.params.get("response_format") {
            asked.push_str(&format!(" +response_format={format}"));
        }
        Ok(servo_agent_plugin_sdk::WireRequest::new(asked.into_bytes()))
    }

    fn encoder_version(&self) -> u32 {
        0
    }

    async fn send(
        &self,
        wire: servo_agent_plugin_sdk::WireRequest,
        _cancel: CancellationToken,
    ) -> servo_agent_plugin_sdk::Result<
        BoxStream<'static, servo_agent_plugin_sdk::Result<ModelDelta>>,
    > {
        let asked = String::from_utf8(wire.body).unwrap_or_default();
        // A task that starts with `hang:` is never answered: the turn waits for
        // its own cancellation, which a test then finds written down.
        // `cut:` stops at the output limit, and `partial:` says half a sentence
        // and then waits to be interrupted. `gate:` is answered normally, but
        // only once a test opens `GATE`.
        if asked.starts_with("panic:") {
            panic!("the provider fell over");
        }
        if asked.starts_with("cut:") {
            return Ok(futures::stream::iter(vec![
                Ok(ModelDelta::Text(TextDelta::new("half a sent"))),
                Ok(ModelDelta::Finish {
                    finish_reason: FinishReason::new(FinishReason::LENGTH),
                    usage: servo_agent_plugin_sdk::Usage::default(),
                }),
            ])
            .boxed());
        }
        // `refused:` declines in words and `filtered:` is cut by the endpoint's
        // content filter: both are text that is not an answer.
        for (prefix, ending) in [
            ("refused:", FinishReason::REFUSAL),
            ("filtered:", "content_filter"),
        ] {
            if asked.starts_with(prefix) {
                return Ok(futures::stream::iter(vec![
                    Ok(ModelDelta::Text(TextDelta::new("I can't help with that"))),
                    Ok(ModelDelta::Finish {
                        finish_reason: FinishReason::new(ending),
                        usage: servo_agent_plugin_sdk::Usage::default(),
                    }),
                ])
                .boxed());
            }
        }
        if asked.starts_with("partial:") {
            return Ok(
                futures::stream::iter(vec![Ok(ModelDelta::Text(TextDelta::new("half a sent")))])
                    .chain(futures::stream::pending())
                    .boxed(),
            );
        }
        if asked.starts_with("gate:") {
            PARKED.notify_one();
            GATE.notified().await;
        }
        if asked.starts_with("hang:") {
            // The turn stops waiting by dropping this future, which is the only
            // way a cancelled round tells a provider.
            struct Abandoned(String);
            impl Drop for Abandoned {
                fn drop(&mut self) {
                    CANCELLED.lock().unwrap().push(std::mem::take(&mut self.0));
                }
            }
            let _abandoned = Abandoned(asked.clone());
            std::future::pending::<()>().await;
        }
        Ok(futures::stream::iter(vec![
            Ok(ModelDelta::Text(TextDelta::new(format!("echo: {asked}")))),
            Ok(ModelDelta::Finish {
                finish_reason: FinishReason::new(FinishReason::STOP),
                usage: servo_agent_plugin_sdk::Usage::new(0, 0, None, None),
            }),
        ])
        .boxed())
    }
}

/// The tasks whose turn was cancelled while it waited for an answer.
static CANCELLED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Opened by a test to let a `gate:` task's reply through.
static GATE: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// Told by the provider that a `gate:` task has reached `GATE` and waits there.
static PARKED: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// Records the id of the session it ends, so a test can see a child was over.
struct Ended(std::sync::Arc<Mutex<Vec<String>>>);

#[async_trait]
impl servo_agent_plugin_sdk::SessionEndHook for Ended {
    async fn call(
        &self,
        input: servo_agent_plugin_sdk::SessionEndInput,
        _ctx: &servo_agent_plugin_sdk::SessionCtx,
    ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::SessionEndAnswer> {
        if let Ok(mut ended) = self.0.lock() {
            ended.push(input.session.session_id.to_string());
        }
        Ok(servo_agent_plugin_sdk::SessionEndAnswer::Continue)
    }
}

/// Tells a test whether it still exists, through the channel it holds open
/// the way the log sink holds the session's log lock.
struct Holds(std::sync::mpsc::Sender<()>);

impl EventSink for Holds {
    fn write(&self, _event: servo_agent_plugin_sdk::Event) -> std::io::Result<()> {
        let _ = self.0.send(());
        Ok(())
    }
}

/// Remembers the events committed to it.
#[derive(Default)]
struct Record(Mutex<Vec<servo_agent_plugin_sdk::EventPayload>>);

impl EventSink for Record {
    fn write(&self, event: servo_agent_plugin_sdk::Event) -> std::io::Result<()> {
        if let Ok(mut record) = self.0.lock() {
            record.push(event.payload);
        }
        Ok(())
    }
}

impl Record {
    fn payloads(&self) -> Vec<EventPayload> {
        self.0
            .lock()
            .map(|record| record.clone())
            .unwrap_or_default()
    }
}

/// What a build was asked for, which is all a child session carries that a
/// test wants to see.
#[derive(Debug)]
struct Ask {
    parent: servo_agent_plugin_sdk::SessionId,
    parent_cwd: std::path::PathBuf,
    depth: u8,
    parent_redaction: String,
}

/// Builds children the way a composition root would, and records what it was
/// asked for.
struct Host {
    cwd: std::path::PathBuf,
    asked: Mutex<Vec<Ask>>,
    /// The ids of the children that ran their `session.end` hooks.
    ended: std::sync::Arc<Mutex<Vec<String>>>,
    /// What every child this host builds resolves for itself.
    reasoning: crate::config::ReasoningProfile,
}

#[async_trait]
impl ChildHost for Host {
    async fn build(
        self: std::sync::Arc<Self>,
        request: ChildRequest<'_>,
    ) -> servo_agent_plugin_sdk::Result<Session> {
        if let Ok(mut asked) = self.asked.lock() {
            asked.push(Ask {
                parent: request.parent.clone(),
                parent_cwd: request.parent_cwd.to_path_buf(),
                depth: request.depth,
                parent_redaction: request.parent_redaction.redact_text("sk-inherited"),
            });
        }
        // Each child gets a directory of its own, so a test can tell whose
        // directory a grandchild defaulted to.
        Ok(session_reasoning(
            &self.cwd.join(request.depth.to_string()),
            vec![servo_agent_plugin_sdk::RegisteredHook::session_end(
                "recorder",
                std::sync::Arc::new(Ended(std::sync::Arc::clone(&self.ended))),
            )],
            std::sync::Arc::new(DiscardEvents),
            self.reasoning.clone(),
        ))
    }
}

fn session_with(
    cwd: &Path,
    hooks: Vec<servo_agent_plugin_sdk::RegisteredHook>,
    sink: std::sync::Arc<dyn crate::EventSink>,
) -> Session {
    session_named("sess_child", cwd, hooks, sink)
}

fn session_reasoning(
    cwd: &Path,
    hooks: Vec<servo_agent_plugin_sdk::RegisteredHook>,
    sink: std::sync::Arc<dyn crate::EventSink>,
    reasoning: crate::config::ReasoningProfile,
) -> Session {
    session_named_reasoning("sess_child", cwd, hooks, sink, reasoning)
}

fn session_named(
    id: &str,
    cwd: &Path,
    hooks: Vec<servo_agent_plugin_sdk::RegisteredHook>,
    sink: std::sync::Arc<dyn crate::EventSink>,
) -> Session {
    session_named_reasoning(
        id,
        cwd,
        hooks,
        sink,
        crate::config::ReasoningProfile::default(),
    )
}

fn session_named_reasoning(
    id: &str,
    cwd: &Path,
    hooks: Vec<servo_agent_plugin_sdk::RegisteredHook>,
    sink: std::sync::Arc<dyn crate::EventSink>,
    reasoning: crate::config::ReasoningProfile,
) -> Session {
    Session::start(
        crate::SessionSettings {
            session_id: id.into(),
            parent_id: None,
            depth: 0,
            automation: None,
            purpose: None,
            handed_off_from: None,
            source: None,
            cwd: cwd.display().to_string(),
            model: "echo".to_owned(),
            provider: "echo".to_owned(),
            api: "test".to_owned(),
            executor: "none".to_owned(),
            servo_version: "0.0.0".to_owned(),
            plugins: Vec::new(),
            params: serde_json::Map::new(),
            retry: RetryPolicy::immediate(),
            blobs: None,
            providers: None,
            dispatcher: None,
            hooks,
            hook_timeouts: std::collections::BTreeMap::new(),
            // Every fake session has a directory of its own, so a test can
            // tell whose a handle names.
            session_dir: Some(cwd.join("session-dir")),
            reasoning,
            reasoning_effort: None,
        },
        futures::FutureExt::now_or_never(crate::prompt::render(
            &PromptEnv::new("linux", "x86_64", "."),
            &Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        ))
        .expect("a prompt with nothing to wait for renders at once"),
        std::sync::Arc::new(Echo),
        Shell::new(
            std::sync::Arc::new(LocalExecutor::new()),
            ShellSettings::new(cwd),
        ),
        Emitter::new(sink),
    )
}

fn handle(cwd: &Path, depth: u8) -> (std::sync::Arc<dyn SessionOps>, std::sync::Arc<Host>) {
    let (handle, host, _children) = handle_with(cwd, depth, Children::new());
    (handle, host)
}

fn handle_with(
    cwd: &Path,
    depth: u8,
    children: Children,
) -> (
    std::sync::Arc<dyn SessionOps>,
    std::sync::Arc<Host>,
    Children,
) {
    let host = std::sync::Arc::new(Host {
        cwd: cwd.to_path_buf(),
        asked: Mutex::new(Vec::new()),
        ended: std::sync::Arc::new(Mutex::new(Vec::new())),
        reasoning: crate::config::ReasoningProfile::default(),
    });
    let handle = CurrentSession::handle(
        Hosting::new("sess_parent".into(), depth, cwd).with_identity(Identity::created()),
        host.clone(),
        Emitter::new(std::sync::Arc::new(DiscardEvents)),
        children.clone(),
    );
    (handle, host, children)
}

/// A summarizer answers in prose, and the model's `response_format` would
/// force the summary into the shape the person's own answers take. It sends a
/// `null`, which also beats a format the endpoint's `extra_body` adds. Any
/// other child is sent what its model is configured with.
#[tokio::test]
async fn a_summarizer_child_is_not_sent_the_models_response_format() {
    let dir = tempdir("child-summarizer-format");
    let mut reasoning = crate::config::ReasoningProfile::default();
    reasoning.request.insert(
        "response_format".to_owned(),
        serde_json::json!({"type": "json_object"}),
    );
    let host = std::sync::Arc::new(Host {
        cwd: dir.clone(),
        asked: Mutex::new(Vec::new()),
        ended: std::sync::Arc::new(Mutex::new(Vec::new())),
        reasoning,
    });
    let handle = CurrentSession::handle(
        Hosting::new("sess_parent".into(), 0, &dir).with_identity(Identity::created()),
        host,
        Emitter::new(std::sync::Arc::new(DiscardEvents)),
        Children::new(),
    );

    let summarizer = handle
        .spawn(
            servo_agent_plugin_sdk::ChildSpec::new("say it")
                .with_model_role(servo_agent_plugin_sdk::ModelRole::Summarizer),
        )
        .await
        .expect("spawned");
    assert_eq!(summarizer.reply, "echo: say it +response_format=null");
    assert_eq!(
        summarizer.session.ask("again").await.expect("it answers"),
        "echo: again +response_format=null",
        "a follow-up turn is not sent it either"
    );

    let other = handle
        .spawn(servo_agent_plugin_sdk::ChildSpec::new("say it"))
        .await
        .expect("spawned");
    assert_eq!(
        other.reply,
        r#"echo: say it +response_format={"type":"json_object"}"#
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// A child's reasoning surface is its own: the parent's override and its
/// supported levels are not passed down, and the child answers from the
/// profile its own model declares.
#[tokio::test]
async fn a_child_uses_its_own_reasoning_profile_and_does_not_inherit_the_parents_effort() {
    let dir = tempdir("child-reasoning");
    let levels = |names: &[&str]| {
        names
            .iter()
            .map(|name| ReasoningEffort::parse(*name).expect("a valid level"))
            .collect::<Vec<_>>()
    };
    let host = std::sync::Arc::new(Host {
        cwd: dir.clone(),
        asked: Mutex::new(Vec::new()),
        ended: std::sync::Arc::new(Mutex::new(Vec::new())),
        reasoning: crate::config::ReasoningProfile {
            supported: levels(&["low", "medium", "high"]),
            default: Some(ReasoningEffort::parse("medium").expect("a valid level")),
            ..Default::default()
        },
    });
    let parent_reasoning = crate::child::ReasoningSelector::new(
        servo_agent_plugin_sdk::ReasoningInfo::default()
            .with_effort(Some("high".to_owned()))
            .with_supported(vec!["low".to_owned(), "high".to_owned()]),
    );
    let parent = CurrentSession::handle(
        Hosting::new("sess_parent".into(), 0, &dir)
            .with_identity(Identity::created())
            .with_reasoning(parent_reasoning.clone()),
        host,
        Emitter::new(Arc::new(DiscardEvents)),
        Children::new(),
    );
    let spawned = parent
        .spawn(servo_agent_plugin_sdk::ChildSpec::new("inspect"))
        .await
        .expect("the child starts");
    assert_eq!(
        parent_reasoning.get(),
        servo_agent_plugin_sdk::ReasoningInfo::default()
            .with_effort(Some("high".to_owned()))
            .with_supported(vec!["low".to_owned(), "high".to_owned()]),
        "the parent's surface was not changed"
    );
    assert_eq!(
        spawned.session.reasoning(),
        servo_agent_plugin_sdk::ReasoningInfo::default()
            .with_effort(Some("medium".to_owned()))
            .with_supported(vec![
                "low".to_owned(),
                "medium".to_owned(),
                "high".to_owned(),
            ]),
        "the child starts on its own default and declares its own levels"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// The handle a plugin keeps for its child names the child's own directory,
/// not its parent's: the child keeps its own plugin state.
#[tokio::test]
async fn a_spawned_childs_handle_names_the_childs_own_session_directory() {
    let dir = tempdir("child-own-dir");
    let (parent, _host) = handle(&dir, 0);
    let spawned = parent
        .spawn(servo_agent_plugin_sdk::ChildSpec::new("go"))
        .await
        .expect("the child starts");
    let child_cwd = dir.join("1");
    assert_eq!(spawned.session.dir(), Some(child_cwd.join("session-dir")));
    assert_eq!(
        spawned.session.plugin_dir("checkpoints"),
        Some(child_cwd.join("session-dir/plugins/checkpoints"))
    );
    std::fs::remove_dir_all(&dir).ok();
}

fn tempdir(name: &str) -> std::path::PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or_default();
    let path = std::env::temp_dir().join(format!("servo-{name}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&path).expect("the temp directory can be made");
    path
}

/// A handle names a session, not a way of reaching it, so the handle a plugin
/// kept on a child it started is the same session the child's own command runs
/// inside once the child is asked to run one. That ask is refused too, rather
/// than queued behind the command that is waiting for it.
#[tokio::test]
async fn an_alias_of_the_session_running_the_command_refuses_to_be_asked() {
    let dir = tempdir("child-alias-reentrant");
    let (handle, _host) = handle(&dir, 0);
    let spawned = handle
        .spawn(servo_agent_plugin_sdk::ChildSpec::new("read the tests"))
        .await
        .expect("the child starts");
    let child = spawned.session;

    // The child is still driven, so outside one of its commands it answers.
    let answered = child.ask("and then").await;
    assert!(answered.is_ok(), "{answered:?}");

    let refused = EXECUTING
        .scope(child.id(), async { child.ask("the same session").await })
        .await;
    assert!(
        matches!(refused, Err(servo_agent_plugin_sdk::Error::Reentrant(_))),
        "{refused:?}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// Running a command for a person is a frontend's call. The handle a command
/// runs with has no such call, and the one it gets for a child it started keeps
/// the refusal the trait gives, so nothing the model started can reach it.
#[tokio::test]
async fn a_childs_handle_refuses_to_run_a_command_for_a_person() {
    let dir = tempdir("child-no-shell");
    let (handle, _host) = handle(&dir, 0);
    let spawned = handle
        .spawn(servo_agent_plugin_sdk::ChildSpec::new("read the tests"))
        .await
        .expect("the child starts");

    let refused = spawned.session.run_shell("echo hi").await;
    assert!(
        matches!(&refused, Err(servo_agent_plugin_sdk::Error::Other(message)) if message.contains("cannot run a shell command")),
        "{refused:?}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

struct Observed(Arc<AtomicBool>);

#[async_trait]
impl servo_agent_plugin_sdk::ConfiguredHook for Observed {
    fn point(&self) -> servo_agent_plugin_sdk::HookPoint {
        servo_agent_plugin_sdk::HookPoint::UserMessage
    }

    fn handler_id(&self) -> String {
        "command#0".to_owned()
    }

    fn timeout(&self) -> std::time::Duration {
        crate::DEFAULT_HOOK_TIMEOUT
    }

    async fn call(
        &self,
        _payload: servo_agent_plugin_sdk::HookPayload,
        _ctx: &servo_agent_plugin_sdk::HandlerCtx,
    ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::HookOutcome> {
        self.0.store(true, Ordering::SeqCst);
        Ok(servo_agent_plugin_sdk::HookOutcome::Continue)
    }
}

struct HookHost {
    cwd: std::path::PathBuf,
    heard: Arc<AtomicBool>,
}

#[async_trait]
impl ChildHost for HookHost {
    async fn build(
        self: Arc<Self>,
        request: ChildRequest<'_>,
    ) -> servo_agent_plugin_sdk::Result<Session> {
        Ok(session_with(
            &self.cwd.join(request.depth.to_string()),
            vec![servo_agent_plugin_sdk::RegisteredHook::configured(
                "recorder",
                Arc::new(Observed(Arc::clone(&self.heard))),
            )],
            Arc::new(DiscardEvents),
        ))
    }
}

#[tokio::test]
async fn a_spawned_child_handle_fires_reentrant_hooks() {
    let dir = tempdir("child-hooks");
    let heard = Arc::new(AtomicBool::new(false));
    let host = Arc::new(HookHost {
        cwd: dir.clone(),
        heard: Arc::clone(&heard),
    });
    let children = Children::new();
    let handle = CurrentSession::handle(
        Hosting::new("sess_parent".into(), 0, &dir).with_identity(Identity::created()),
        host,
        Emitter::new(Arc::new(DiscardEvents)),
        children,
    );
    let spawned = handle
        .spawn(servo_agent_plugin_sdk::ChildSpec::new("go"))
        .await
        .expect("the child starts");

    spawned
        .session
        .fire_hook(servo_agent_plugin_sdk::HookPayload::new(
            servo_agent_plugin_sdk::HookPoint::UserMessage,
        ))
        .await;

    assert!(
        heard.load(Ordering::SeqCst),
        "the child handle has its hook runner"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// The opening turn is the task the plugin asked for, and its answer comes back
/// to the plugin rather than through a second round trip.
#[tokio::test]
async fn spawning_runs_the_task_and_reports_what_the_child_answered() {
    let dir = tempdir("child-spawn");
    let (handle, host) = handle(&dir, 0);
    let spawned = handle
        .spawn(servo_agent_plugin_sdk::ChildSpec::new("read the tests"))
        .await
        .expect("the child starts");
    assert_eq!(spawned.reply, "echo: read the tests");
    assert_eq!(spawned.session.depth(), 1);
    let asked = host.asked.lock().unwrap();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].parent.as_str(), "sess_parent");
    assert_eq!(asked[0].parent_cwd, dir);
    assert_eq!(asked[0].depth, 1);
    std::fs::remove_dir_all(&dir).ok();
}

/// A plugin keeps the handle on the child it started, so the child's own
/// writer has to be let go on the way out: a log held open would make the
/// session impossible to resume in this process, and the parent cannot close
/// what the handle holds.
#[tokio::test]
async fn an_ended_session_lets_go_of_its_writer() {
    let dir = tempdir("child-release");
    let (alive, held) = std::sync::mpsc::channel::<()>();
    let mut session = session_with(&dir, Vec::new(), std::sync::Arc::new(Holds(alive)));
    // A session ends after it has been used, which is when it has a log worth
    // holding open.
    let cancel = CancellationToken::new();
    session
        .send("read the tests", &cancel)
        .await
        .expect("the turn is answered");
    while held.try_recv().is_ok() {}

    session
        .end(EndReason::Completed)
        .await
        .expect("a session with no commands ends cleanly");

    assert!(
        matches!(
            held.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Disconnected)
        ),
        "an ended session holds nothing open"
    );
    // Ending twice is what a parent and a driver can both do.
    session
        .end(EndReason::Completed)
        .await
        .expect("ending an ended session is not a failure");
    std::fs::remove_dir_all(&dir).ok();
}

/// A handle stays good for more turns, and each one is answered by that turn.
#[tokio::test]
async fn a_child_answers_the_turns_it_is_asked() {
    let dir = tempdir("child-ask");
    let (handle, _host) = handle(&dir, 0);
    let spawned = handle
        .spawn(servo_agent_plugin_sdk::ChildSpec::new("first"))
        .await
        .expect("the child starts");
    let reply = spawned
        .session
        .ask("second")
        .await
        .expect("the child answers");
    assert_eq!(reply, "echo: second");
    std::fs::remove_dir_all(&dir).ok();
}

/// `child.spawned` belongs in the log of the session that started the child.
#[tokio::test]
async fn starting_a_child_is_committed_to_the_parent() {
    let dir = tempdir("child-event");
    let host = std::sync::Arc::new(Host {
        cwd: dir.clone(),
        asked: Mutex::new(Vec::new()),
        ended: std::sync::Arc::new(Mutex::new(Vec::new())),
        reasoning: crate::config::ReasoningProfile::default(),
    });
    let record = std::sync::Arc::new(Record::default());
    let handle = CurrentSession::handle(
        Hosting::new("sess_parent".into(), 0, &dir).with_identity(Identity::created()),
        host,
        Emitter::new(record.clone()),
        Children::new(),
    );
    let spawned = handle
        .spawn(servo_agent_plugin_sdk::ChildSpec::new("go"))
        .await
        .expect("the child starts");
    let payloads = record.payloads();
    assert_eq!(payloads.len(), 1, "{payloads:?}");
    match &payloads[0] {
        EventPayload::ChildSpawned {
            child_id,
            kind,
            spec,
            ..
        } => {
            assert_eq!(child_id.as_str(), spawned.session.id().as_str());
            assert_eq!(*kind, servo_agent_plugin_sdk::ChildKind::Child);
            assert_eq!(spec.task, "go");
        }
        other => panic!("expected child.spawned, got {other:?}"),
    }
    drop(spawned);
    std::fs::remove_dir_all(&dir).ok();
}

/// A session that spawns before its first turn is still named first.
///
/// A command runs inside a session, so starting a child from one is a use of
/// it: the log says what the session is before it says what it started, which
/// is what a fold needs to read either record.
#[tokio::test]
async fn a_session_that_spawns_before_its_first_turn_is_named_first() {
    let dir = tempdir("child-identity");
    let record = std::sync::Arc::new(Record::default());
    let mut session = session_named("sess_parent", &dir, Vec::new(), record.clone());
    let identity = Identity::pending();
    session.share_identity(&identity);
    let handle = CurrentSession::handle(
        Hosting::new("sess_parent".into(), 0, &dir).with_identity(identity),
        std::sync::Arc::new(Host {
            cwd: dir.clone(),
            asked: Mutex::new(Vec::new()),
            ended: std::sync::Arc::new(Mutex::new(Vec::new())),
            reasoning: crate::config::ReasoningProfile::default(),
        }),
        session.emitter().clone(),
        Children::new(),
    );
    let spawned = handle
        .spawn(servo_agent_plugin_sdk::ChildSpec::new("go"))
        .await
        .expect("the child starts");
    let payloads = record.payloads();
    assert!(
        matches!(
            payloads.first(),
            Some(EventPayload::SessionCreated { session_id, .. })
                if session_id.as_str() == "sess_parent"
        ),
        "{payloads:?}"
    );
    assert!(
        payloads
            .iter()
            .any(|payload| matches!(payload, EventPayload::ChildSpawned { .. })),
        "{payloads:?}"
    );
    // The turn that follows finds the record written, rather than writing a
    // second one: two identities are as unreadable as none.
    let cancel = CancellationToken::new();
    session.send("hello", &cancel).await.expect("the turn runs");
    let created = record
        .payloads()
        .iter()
        .filter(|payload| matches!(payload, EventPayload::SessionCreated { .. }))
        .count();
    assert_eq!(created, 1);
    drop(spawned);
    drop(session);
    std::fs::remove_dir_all(&dir).ok();
}

/// A hook a worktree command fires before the first turn writes its
/// bookkeeping after the session is named, so the log can be folded.
#[tokio::test]
async fn a_reentrant_worktree_hook_is_named_before_it_writes() {
    struct Bookkeeping(Emitter);

    #[async_trait]
    impl servo_agent_plugin_sdk::HookRunner for Bookkeeping {
        async fn fire(
            &self,
            _payload: servo_agent_plugin_sdk::HookPayload,
        ) -> servo_agent_plugin_sdk::HookOutcome {
            self.0
                .commit(servo_agent_plugin_sdk::CommittedPayload::Warning {
                    code: "bookkeeping".to_owned(),
                    message: "hook ran".to_owned(),
                    hint: Some("nothing to do".to_owned()),
                });
            servo_agent_plugin_sdk::HookOutcome::Continue
        }

        async fn elicit(
            &self,
            _request: servo_agent_plugin_sdk::ElicitationRequest,
        ) -> servo_agent_plugin_sdk::ElicitationOutcome {
            servo_agent_plugin_sdk::ElicitationOutcome::declined(
                "policy",
                Some("no_owner".to_owned()),
            )
        }
    }

    let dir = tempdir("child-hook-identity");
    let record = Arc::new(Record::default());
    let mut session = session_named("sess_parent", &dir, Vec::new(), record.clone());
    let identity = Identity::pending();
    session.share_identity(&identity);
    let emitter = session.emitter().clone();
    let handle = CurrentSession::handle(
        Hosting::new("sess_parent".into(), 0, &dir)
            .with_identity(identity)
            .with_hook_runner(Arc::new(Bookkeeping(emitter))),
        Arc::new(Host {
            cwd: dir.clone(),
            asked: Mutex::new(Vec::new()),
            ended: Arc::new(Mutex::new(Vec::new())),
            reasoning: crate::config::ReasoningProfile::default(),
        }),
        session.emitter().clone(),
        Children::new(),
    );

    handle
        .fire_hook(servo_agent_plugin_sdk::HookPayload::new(
            servo_agent_plugin_sdk::HookPoint::WorktreeCreate,
        ))
        .await;

    let payloads = record.payloads();
    assert!(
        matches!(
            payloads.first(),
            Some(EventPayload::SessionCreated { session_id, .. })
                if session_id.as_str() == "sess_parent"
        ),
        "{payloads:?}"
    );
    assert!(
        matches!(
            payloads.get(1),
            Some(EventPayload::Warning { code, .. }) if code == "bookkeeping"
        ),
        "{payloads:?}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// Firing a hook point no registered hook listens at writes nothing, so a
/// deferred session is not named before its first prompt.
#[tokio::test]
async fn a_hook_point_with_nothing_to_run_does_not_name_the_session() {
    let dir = tempdir("child-hook-empty");
    let record = Arc::new(Record::default());
    let mut session = session_named("sess_parent", &dir, Vec::new(), record.clone());
    let identity = Identity::pending();
    session.share_identity(&identity);
    let handle = CurrentSession::handle(
        Hosting::new("sess_parent".into(), 0, &dir)
            .with_identity(identity)
            .with_hook_runner(session.hook_runner()),
        Arc::new(Host {
            cwd: dir.clone(),
            asked: Mutex::new(Vec::new()),
            ended: Arc::new(Mutex::new(Vec::new())),
            reasoning: crate::config::ReasoningProfile::default(),
        }),
        session.emitter().clone(),
        Children::new(),
    );

    let outcome = handle
        .fire_hook(servo_agent_plugin_sdk::HookPayload::new(
            servo_agent_plugin_sdk::HookPoint::WorktreeCreate,
        ))
        .await;

    assert!(matches!(
        outcome,
        servo_agent_plugin_sdk::HookOutcome::Continue
    ));
    assert!(record.payloads().is_empty(), "{:?}", record.payloads());
    std::fs::remove_dir_all(&dir).ok();
}

/// A handle whose session has not been opened cannot link a child to it.
///
/// Nothing names the session yet, so a `child.spawned` written here would land
/// in a log no fold can read. The child is refused instead, and the refusal
/// leaves no record and no child behind.
#[tokio::test]
async fn a_child_is_refused_while_the_session_is_still_opening() {
    let dir = tempdir("child-unopened");
    let host = std::sync::Arc::new(Host {
        cwd: dir.clone(),
        asked: Mutex::new(Vec::new()),
        ended: std::sync::Arc::new(Mutex::new(Vec::new())),
        reasoning: crate::config::ReasoningProfile::default(),
    });
    let record = std::sync::Arc::new(Record::default());
    let handle = CurrentSession::handle(
        Hosting::new("sess_parent".into(), 0, &dir).with_identity(Identity::pending()),
        std::sync::Arc::clone(&host) as std::sync::Arc<dyn ChildHost>,
        Emitter::new(record.clone()),
        Children::new(),
    );
    let err = handle
        .spawn(servo_agent_plugin_sdk::ChildSpec::new("go"))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("still opening"), "{err}");
    assert!(record.payloads().is_empty(), "nothing was written");
    assert!(host.asked.lock().unwrap().is_empty(), "nothing was built");
    std::fs::remove_dir_all(&dir).ok();
}

/// A session at the limit cannot start one more: the check happens before
/// anything is built, so a refused spawn leaves no half-made session behind.
#[tokio::test]
async fn a_child_past_the_depth_limit_is_refused_before_it_is_built() {
    let dir = tempdir("child-depth");
    let (handle, host) = handle(&dir, 2);
    let spec = servo_agent_plugin_sdk::ChildSpec::new("too deep");
    let err = handle.spawn(spec).await.unwrap_err();
    match err {
        servo_agent_plugin_sdk::Error::Invalid(message) => {
            assert!(message.contains("max_depth 2"), "{message}");
        }
        other => panic!("expected an Invalid error, got {other:?}"),
    }
    assert!(host.asked.lock().unwrap().is_empty(), "nothing was built");
    std::fs::remove_dir_all(&dir).ok();
}

/// `depth` is one byte, so 255 is the last session there can be. A saturating
/// count would report the same depth for its child and let the limit be passed.
#[tokio::test]
async fn the_deepest_session_a_byte_can_hold_cannot_start_another() {
    let dir = tempdir("child-deepest");
    let (handle, host) = handle(&dir, 255);
    let spec = servo_agent_plugin_sdk::ChildSpec::new("deeper").with_max_depth(255);
    let err = handle.spawn(spec).await.unwrap_err();
    match err {
        servo_agent_plugin_sdk::Error::Invalid(message) => {
            assert!(message.contains("deepest"), "{message}");
        }
        other => panic!("expected an Invalid error, got {other:?}"),
    }
    assert!(host.asked.lock().unwrap().is_empty(), "nothing was built");
    std::fs::remove_dir_all(&dir).ok();
}

/// The handle is what ends a child, but a process that exits while a plugin
/// still holds one would never run that child's `session.end` hooks. Shutting
/// the process's children down does, without waiting for the handle to go.
#[tokio::test]
async fn shutting_down_ends_a_child_a_plugin_still_holds() {
    let dir = tempdir("child-shutdown");
    let (handle, host, children) = handle_with(&dir, 0, Children::new());
    let spawned = handle
        .spawn(servo_agent_plugin_sdk::ChildSpec::new("first"))
        .await
        .expect("the child starts");
    assert!(host.ended.lock().unwrap().is_empty(), "still running");

    let failure = children.shutdown().await;
    assert!(failure.is_none(), "a clean shutdown has nothing to report");
    assert_eq!(
        host.ended.lock().unwrap().len(),
        1,
        "the child's session.end hooks ran"
    );
    // The handle survives the shutdown, and the child it names is over.
    assert_eq!(
        spawned.session.ask("again").await.unwrap_err().to_string(),
        format!("session {} is gone", spawned.session.id())
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// A sink that takes nothing, so the log it is handed loses every event.
struct Refuses;

impl EventSink for Refuses {
    fn write(&self, _event: servo_agent_plugin_sdk::Event) -> std::io::Result<()> {
        Err(std::io::Error::other("the parent's log was closed"))
    }
}

/// Panics at the end, which the chain turns into a `plugin.error`.
struct FaultsAtEnd;

#[async_trait]
impl servo_agent_plugin_sdk::SessionEndHook for FaultsAtEnd {
    async fn call(
        &self,
        _: servo_agent_plugin_sdk::SessionEndInput,
        _ctx: &servo_agent_plugin_sdk::SessionCtx,
    ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::SessionEndAnswer> {
        panic!("the teardown hook panicked")
    }
}

/// Refuses the one event a faulty teardown produces, so the child's log is
/// missing what went wrong at its end.
struct RefusesErrors;

impl EventSink for RefusesErrors {
    fn write(&self, event: servo_agent_plugin_sdk::Event) -> std::io::Result<()> {
        if matches!(event.payload, EventPayload::PluginError { .. }) {
            return Err(std::io::Error::other("the child's log was closed"));
        }
        Ok(())
    }
}

/// Builds a child whose own teardown cannot be recorded.
struct LostEnd(std::path::PathBuf);

#[async_trait]
impl ChildHost for LostEnd {
    async fn build(
        self: std::sync::Arc<Self>,
        request: ChildRequest<'_>,
    ) -> servo_agent_plugin_sdk::Result<Session> {
        Ok(session_with(
            &self.0.join(request.depth.to_string()),
            vec![servo_agent_plugin_sdk::RegisteredHook::session_end(
                "faulty",
                std::sync::Arc::new(FaultsAtEnd),
            )],
            std::sync::Arc::new(RefusesErrors),
        ))
    }
}

/// A driver started by a command goes back to the runtime the registry was made
/// on, not the one the command is running on.
///
/// A command runs on the invocation runtime, where a blocking plugin holds a
/// worker: a driver left there would be one the parent's shutdown waits for and
/// nothing polls.
#[test]
fn a_driver_runs_where_the_registry_was_made() {
    let session = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .thread_name("session")
        .enable_all()
        .build()
        .expect("the session runtime starts");
    let asking = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .thread_name("asking")
        .enable_all()
        .build()
        .expect("the asking runtime starts");
    let children = session.block_on(async { Children::new() });
    let landed = asking.block_on(async move {
        children
            .spawn_driver(async { std::thread::current().name().map(str::to_owned) })
            .await
            .expect("the driver finishes")
    });
    assert_eq!(
        landed.as_deref(),
        Some("session"),
        "the driver was started from the asking runtime"
    );
}

/// A build that began before the shutdown still registers its driver, and the
/// shutdown waits for it rather than returning on an empty list.
#[tokio::test]
async fn a_shutdown_waits_for_the_child_being_built() {
    let children = Children::new();
    let ended = Arc::new(AtomicBool::new(false));
    // Stands in for a spawn between `begin_build` and the registration that
    // follows it: the shutdown sees a build in flight and waits.
    let building = children
        .begin_build()
        .expect("nothing is shutting down yet");
    let shutdown = tokio::spawn({
        let children = children.clone();
        async move { children.shutdown().await }
    });
    tokio::task::yield_now().await;

    let flag = Arc::clone(&ended);
    children.started(
        tokio::spawn(async move {
            flag.store(true, Ordering::SeqCst);
            None
        }),
        CancellationToken::new(),
    );
    drop(building);

    let failure = tokio::time::timeout(std::time::Duration::from_secs(10), shutdown)
        .await
        .expect("the shutdown returns once the build is done")
        .expect("the shutdown task finishes");
    assert!(failure.is_none(), "a clean shutdown has nothing to report");
    assert!(
        ended.load(Ordering::SeqCst),
        "the driver the build registered was awaited"
    );
}

/// A turn is cut short by a shutdown instead of waited for: a child waiting on
/// a provider that never answers would otherwise keep the process open past the
/// end it was asked for.
#[tokio::test]
async fn a_shutdown_interrupts_the_turn_a_child_is_running() {
    let children = Children::new();
    let interrupt = CancellationToken::new();
    let turn = interrupt.child_token();
    let driver = children.spawn_driver(async move {
        turn.cancelled().await;
        None
    });
    children.started(driver, interrupt.clone());

    let failure = tokio::time::timeout(std::time::Duration::from_secs(10), children.shutdown())
        .await
        .expect("the shutdown interrupts the turn rather than waiting for it");
    assert!(
        failure.is_none(),
        "a turn that was interrupted is not a failure"
    );
    assert!(interrupt.is_cancelled(), "the child was told to stop");
}

/// A driver that ends without returning leaves a JoinError, and a shutdown
/// reports it rather than treating the missing result as a clean ending.
#[tokio::test]
async fn a_shutdown_reports_a_driver_that_ended_unexpectedly() {
    let children = Children::new();
    let interrupt = CancellationToken::new();
    let driver = children.spawn_driver(async {
        panic!("driver fell over");
    });
    children.started(driver, interrupt);

    let failure = children.shutdown().await.expect("the driver failure");
    assert!(
        failure.to_string().contains("ended unexpectedly"),
        "{failure}"
    );
    assert!(
        failure.to_string().contains("driver fell over"),
        "{failure}"
    );
}

/// A plugin that gives up on a spawn (its hook timed out, its turn was
/// interrupted) drops the future; the child it was building the answer for stops
/// its turn rather than running on, with nobody to read the result.
#[tokio::test]
async fn dropping_a_spawn_stops_the_child_it_started() {
    let dir = tempdir("child-spawn-dropped");
    let (handle, _host) = handle(&dir, 0);

    let abandoned = tokio::time::timeout(
        std::time::Duration::from_millis(300),
        handle.spawn(servo_agent_plugin_sdk::ChildSpec::new("hang: summarize")),
    )
    .await;
    assert!(abandoned.is_err(), "the child never answered");

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !CANCELLED
        .lock()
        .unwrap()
        .iter()
        .any(|task| task.contains("hang: summarize"))
    {
        assert!(
            std::time::Instant::now() < deadline,
            "the child kept waiting for a model nobody was waiting for"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    std::fs::remove_dir_all(&dir).ok();
}

/// Asks `task` and gives up on the answer, the way a plugin whose hook timed
/// out does: the ask future is dropped while its turn is still running.
async fn give_up_on(session: &dyn SessionHandle, task: &str) {
    let abandoned =
        tokio::time::timeout(std::time::Duration::from_millis(300), session.ask(task)).await;
    assert!(abandoned.is_err(), "{task} was never answered");
}

/// Waits for the provider to have been told `task` was cancelled.
async fn cancelled(task: &str) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !CANCELLED
        .lock()
        .unwrap()
        .iter()
        .any(|cancelled| cancelled.contains(task))
    {
        assert!(
            std::time::Instant::now() < deadline,
            "the child kept waiting for a model nobody was waiting for: {task}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

/// A plugin that asks a child and then gives up on the answer (its hook timed
/// out, its own turn was interrupted) drops the ask future; the turn that ask
/// started stops rather than running on for nobody.
#[tokio::test]
async fn dropping_an_ask_stops_the_turn_it_started() {
    let dir = tempdir("child-ask-dropped");
    let (handle, _host) = handle(&dir, 0);
    let spawned = handle
        .spawn(servo_agent_plugin_sdk::ChildSpec::new("first"))
        .await
        .expect("the child starts");

    give_up_on(&*spawned.session, "hang: second").await;

    cancelled("hang: second").await;
    std::fs::remove_dir_all(&dir).ok();
}

/// Only the turn that was abandoned is cut short: the child it ran in is still
/// there, and the next thing it is asked is answered as any other.
#[tokio::test]
async fn a_child_answers_the_ask_after_one_that_was_dropped() {
    let dir = tempdir("child-ask-after-dropped");
    let (handle, _host) = handle(&dir, 0);
    let spawned = handle
        .spawn(servo_agent_plugin_sdk::ChildSpec::new("first"))
        .await
        .expect("the child starts");
    give_up_on(&*spawned.session, "hang: second").await;

    let reply = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        spawned.session.ask("third"),
    )
    .await
    .expect("the child is not still running the turn nobody wanted")
    .expect("the child answers");

    assert_eq!(reply, "echo: third");
    std::fs::remove_dir_all(&dir).ok();
}

/// Why the sessions a test's hook saw end ended, in the order they did.
type Ends = std::sync::Arc<Mutex<Vec<EndReason>>>;

/// Records why each session it sees end, so a test can tell how a child ended.
struct EndedBecause(Ends);

#[async_trait]
impl servo_agent_plugin_sdk::SessionEndHook for EndedBecause {
    async fn call(
        &self,
        input: servo_agent_plugin_sdk::SessionEndInput,
        _ctx: &servo_agent_plugin_sdk::SessionCtx,
    ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::SessionEndAnswer> {
        if let Ok(mut ends) = self.0.lock() {
            ends.push(input.reason);
        }
        Ok(servo_agent_plugin_sdk::SessionEndAnswer::Continue)
    }
}

/// Builds children whose own log, and the reason they ended, a test can read.
struct Logs {
    cwd: std::path::PathBuf,
    record: std::sync::Arc<Record>,
    ends: Ends,
}

#[async_trait]
impl ChildHost for Logs {
    async fn build(
        self: std::sync::Arc<Self>,
        request: ChildRequest<'_>,
    ) -> servo_agent_plugin_sdk::Result<Session> {
        Ok(session_with(
            &self.cwd.join(request.depth.to_string()),
            vec![servo_agent_plugin_sdk::RegisteredHook::session_end(
                "reasons",
                std::sync::Arc::new(EndedBecause(std::sync::Arc::clone(&self.ends))),
            )],
            self.record.clone(),
        ))
    }
}

/// A session to spawn children from, with what they log and how they end.
fn logging_handle(cwd: &Path) -> (std::sync::Arc<dyn SessionOps>, std::sync::Arc<Record>, Ends) {
    let record = std::sync::Arc::new(Record::default());
    let ends = std::sync::Arc::new(Mutex::new(Vec::new()));
    let handle = CurrentSession::handle(
        Hosting::new("sess_parent".into(), 0, cwd).with_identity(Identity::created()),
        std::sync::Arc::new(Logs {
            cwd: cwd.to_path_buf(),
            record: record.clone(),
            ends: std::sync::Arc::clone(&ends),
        }),
        Emitter::new(std::sync::Arc::new(DiscardEvents)),
        Children::new(),
    );
    (handle, record, ends)
}

/// What the child was asked, in the order its log committed it.
fn asked_in(record: &Record) -> Vec<String> {
    record
        .payloads()
        .into_iter()
        .filter_map(|payload| match payload {
            EventPayload::UserMessage { content, .. } => Some(
                content
                    .iter()
                    .filter_map(|part| match part {
                        ContentPart::Text { text } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect::<String>(),
            ),
            _ => None,
        })
        .collect()
}

/// A turn nobody waits for does not start: an ask that was queued behind a
/// running turn and abandoned before its turn came is not run when it does, and
/// the child's log never hears of it.
#[tokio::test]
async fn an_ask_dropped_while_it_waits_its_turn_never_starts() {
    let dir = tempdir("child-ask-queued");
    let (handle, record, _ends) = logging_handle(&dir);
    let spawned = handle
        .spawn(servo_agent_plugin_sdk::ChildSpec::new("first"))
        .await
        .expect("the child starts");

    // Both asks are sent, the running one first. The queued one is given up on
    // while the running one still holds the child, and both futures are then
    // dropped together.
    let running = spawned.session.ask("hang: running");
    let queued = tokio::time::timeout(
        std::time::Duration::from_millis(300),
        spawned.session.ask("queued: nobody waits"),
    );
    tokio::select! {
        biased;
        _ = running => panic!("the running turn was never answered"),
        gave_up = queued => assert!(gave_up.is_err(), "the queued ask waited for its turn"),
    }

    let reply = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        spawned.session.ask("after"),
    )
    .await
    .expect("the child went on to the next ask")
    .expect("the child answers");
    assert_eq!(reply, "echo: after");
    assert_eq!(
        asked_in(&record),
        ["first", "hang: running", "after"],
        "the abandoned ask was never committed to the child's log"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// The turn that was cut short is still finished: the child's log closes it as
/// interrupted rather than leaving it open, and the turns around it are whole.
#[tokio::test]
async fn the_turn_of_a_dropped_ask_is_closed_in_the_childs_log_as_interrupted() {
    let dir = tempdir("child-ask-logged");
    let (handle, record, _ends) = logging_handle(&dir);
    let spawned = handle
        .spawn(servo_agent_plugin_sdk::ChildSpec::new("first"))
        .await
        .expect("the child starts");
    give_up_on(&*spawned.session, "hang: second").await;
    // A turn nobody stopped never ends, and the ask queued behind it would wait
    // for it for as long as the test is allowed to run.
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        spawned.session.ask("third"),
    )
    .await
    .expect("the child never answered the next ask: the turn of the dropped ask is still running")
    .expect("the child answers once the dropped turn is over");

    let payloads = record.payloads();
    let started = payloads
        .iter()
        .filter(|payload| matches!(payload, EventPayload::TurnStarted { .. }))
        .count();
    let finished: Vec<TurnReason> = payloads
        .iter()
        .filter_map(|payload| match payload {
            EventPayload::TurnFinished { reason, .. } => Some(*reason),
            _ => None,
        })
        .collect();
    assert_eq!(started, 3, "one turn for each ask that started");
    assert_eq!(
        finished,
        [
            TurnReason::Completed,
            TurnReason::Interrupted,
            TurnReason::Completed
        ],
        "every turn is closed, and the abandoned one as interrupted"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// A turn whose answer is ready in the very poll its ask is given up on is
/// reported as it ended: the model had finished, so the child's log closes the
/// turn as completed, not as interrupted.
#[tokio::test]
async fn a_turn_that_finishes_as_its_ask_is_dropped_is_logged_as_completed() {
    let dir = tempdir("child-ask-dropped-as-done");
    let (handle, record, _ends) = logging_handle(&dir);
    let spawned = handle
        .spawn(servo_agent_plugin_sdk::ChildSpec::new("first"))
        .await
        .expect("the child starts");

    let mut held = Box::pin(spawned.session.ask("gate: held"));
    tokio::select! {
        _ = &mut held => panic!("the held turn was answered before its gate opened"),
        parked = tokio::time::timeout(std::time::Duration::from_secs(5), PARKED.notified()) => {
            parked.expect("the provider never reached the gate: the held ask did not start");
        }
    }
    // Nothing is awaited between these two, so the driver is next polled with
    // the turn's answer ready and its asker already gone: both branches of its
    // race are ready at once, and the order they are tried in decides it.
    GATE.notify_one();
    drop(held);

    let reply = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        spawned.session.ask("after"),
    )
    .await
    .expect("the child never answered the next ask: the held turn did not end")
    .expect("the child answers");
    assert_eq!(reply, "echo: after");

    let finished: Vec<TurnReason> = record
        .payloads()
        .iter()
        .filter_map(|payload| match payload {
            EventPayload::TurnFinished { reason, .. } => Some(*reason),
            _ => None,
        })
        .collect();
    assert_eq!(
        finished,
        [
            TurnReason::Completed,
            TurnReason::Completed,
            TurnReason::Completed
        ],
        "the model had finished the held turn, so it is not logged as interrupted"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// A panic in a child's opening turn is caught by the child's driver, not left
/// to unwind the task: the turn is closed on an error, the child ends with its
/// `session.end` hooks, and the caller gets the failure instead of silence.
#[tokio::test]
async fn a_provider_panic_in_a_childs_opening_turn_ends_the_child_on_an_error() {
    let dir = tempdir("child-opening-panic");
    let (handle, record, ends) = logging_handle(&dir);
    let error = handle
        .spawn(servo_agent_plugin_sdk::ChildSpec::new("panic: opening"))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("panicked"), "{error}");
    assert_eq!(*ends.lock().unwrap(), [EndReason::Error]);
    let finished: Vec<_> = record
        .payloads()
        .into_iter()
        .filter_map(|payload| match payload {
            EventPayload::TurnFinished { reason, .. } => Some(reason),
            _ => None,
        })
        .collect();
    assert_eq!(finished.last(), Some(&TurnReason::Error));
    std::fs::remove_dir_all(&dir).ok();
}

/// A panic in a later ask is caught the same way: the child ends on an error
/// instead of lingering with an open turn, and shutdown reports the failure
/// rather than swallowing the driver's result.
#[tokio::test]
async fn a_provider_panic_in_an_ask_ends_the_child_and_shutdown_reports_it() {
    let dir = tempdir("child-ask-panic");
    let (handle, record, ends) = logging_handle(&dir);
    let spawned = handle
        .spawn(servo_agent_plugin_sdk::ChildSpec::new("first"))
        .await
        .expect("the child starts");
    let error = spawned.session.ask("panic: second").await.unwrap_err();
    assert!(
        error.to_string().contains("panicked") || error.to_string().contains("gone"),
        "{error}"
    );
    assert_eq!(*ends.lock().unwrap(), [EndReason::Error]);
    let finished: Vec<_> = record
        .payloads()
        .into_iter()
        .filter_map(|payload| match payload {
            EventPayload::TurnFinished { reason, .. } => Some(reason),
            _ => None,
        })
        .collect();
    assert_eq!(finished.last(), Some(&TurnReason::Error));
    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test]
async fn shutting_down_after_a_child_panic_reports_the_failure() {
    let dir = tempdir("child-panic-shutdown");
    let (handle, _host, children) = handle_with(&dir, 0, Children::new());
    let error = handle
        .spawn(servo_agent_plugin_sdk::ChildSpec::new("panic: opening"))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("panicked"), "{error}");
    let failure = children.shutdown().await.expect("the panic is reported");
    assert!(failure.to_string().contains("panicked"), "{failure}");
    std::fs::remove_dir_all(&dir).ok();
}

/// The child is not ended by the turn that was interrupted for it: it ends when
/// the last handle on it goes, and its `session.end` hooks are told how its last
/// turn ended, as for any other.
#[tokio::test]
async fn a_child_whose_last_ask_was_dropped_ends_as_interrupted_when_its_handle_goes() {
    let dir = tempdir("child-ask-dropped-ends");
    let (handle, _record, ends) = logging_handle(&dir);
    let spawned = handle
        .spawn(servo_agent_plugin_sdk::ChildSpec::new("first"))
        .await
        .expect("the child starts");
    give_up_on(&*spawned.session, "hang: second").await;
    cancelled("hang: second").await;
    assert!(
        ends.lock().unwrap().is_empty(),
        "an interrupted turn does not end the child"
    );

    drop(spawned);

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while ends.lock().unwrap().is_empty() {
        assert!(
            std::time::Instant::now() < deadline,
            "the child did not end after its last handle went"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(*ends.lock().unwrap(), [EndReason::Interrupted]);
    std::fs::remove_dir_all(&dir).ok();
}

/// What the first turn ended on travels with the reply, so a plugin can tell a
/// whole answer from one the output limit cut off or an interrupt stopped.
#[tokio::test]
async fn a_spawn_says_whether_the_reply_is_whole() {
    let dir = tempdir("child-reply-end");
    let (handle, _host) = handle(&dir, 0);

    let whole = handle
        .spawn(servo_agent_plugin_sdk::ChildSpec::new("say it"))
        .await
        .expect("spawned");
    assert_eq!(whole.end, servo_agent_plugin_sdk::ReplyEnd::Complete);

    let cut = handle
        .spawn(servo_agent_plugin_sdk::ChildSpec::new("cut: say it"))
        .await
        .expect("a reply that hit the limit is still a reply");
    assert_eq!(cut.reply, "half a sent");
    assert_eq!(cut.end, servo_agent_plugin_sdk::ReplyEnd::Truncated);
    std::fs::remove_dir_all(&dir).ok();
}

/// A refusal or a filtered reply finishes its turn like any other, and its
/// text is still handed back, but the caller is told it is no answer.
#[tokio::test]
async fn a_spawn_says_when_the_reply_was_refused_or_filtered() {
    let dir = tempdir("child-reply-refused");
    let (handle, _host) = handle(&dir, 0);

    for task in ["refused: say it", "filtered: say it"] {
        let spawned = handle
            .spawn(servo_agent_plugin_sdk::ChildSpec::new(task))
            .await
            .expect("a refusal is still a reply");

        assert_eq!(spawned.reply, "I can't help with that", "{task}");
        assert_eq!(
            spawned.end,
            servo_agent_plugin_sdk::ReplyEnd::Refused,
            "{task}"
        );
        assert_eq!(
            spawned.session.ask("say it").await.expect("it answers"),
            "echo: say it",
            "{task}: the child is still usable"
        );
    }
    std::fs::remove_dir_all(&dir).ok();
}

#[tokio::test]
async fn an_interrupted_opening_turn_is_reported_as_interrupted_with_what_arrived() {
    let dir = tempdir("child-reply-interrupted");
    let (handle, _host, children) = handle_with(&dir, 0, Children::new());
    let stopper = {
        let children = children.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            children.shutdown().await;
        })
    };

    let interrupted = handle
        .spawn(servo_agent_plugin_sdk::ChildSpec::new("partial: say it"))
        .await
        .expect("what arrived is still returned");

    assert_eq!(interrupted.reply, "half a sent");
    assert_eq!(
        interrupted.end,
        servo_agent_plugin_sdk::ReplyEnd::Interrupted
    );
    stopper.await.expect("the shutdown finishes");
    std::fs::remove_dir_all(&dir).ok();
}

/// A child a shutdown has already ended must not be started after it: the driver
/// would run on past the return, and nothing would wait for its teardown.
#[tokio::test]
async fn a_child_cannot_be_started_once_the_process_is_shutting_down() {
    let dir = tempdir("child-late");
    let (handle, host, children) = handle_with(&dir, 0, Children::new());
    children.shutdown().await;

    let err = handle
        .spawn(servo_agent_plugin_sdk::ChildSpec::new("too late"))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("shutting down"), "{err}");
    assert!(host.asked.lock().unwrap().is_empty(), "nothing was built");
}

/// `child.spawned` is the only record of the link between a child and the session
/// that started it. A child whose link could not be written is one no frontend can
/// find, so it does not run its task at all.
#[tokio::test]
async fn a_child_whose_link_could_not_be_written_does_not_run() {
    let dir = tempdir("child-unrecorded");
    let host = std::sync::Arc::new(Host {
        cwd: dir.clone(),
        asked: Mutex::new(Vec::new()),
        ended: std::sync::Arc::new(Mutex::new(Vec::new())),
        reasoning: crate::config::ReasoningProfile::default(),
    });
    let handle = CurrentSession::handle(
        Hosting::new("sess_parent".into(), 0, &dir).with_identity(Identity::created()),
        std::sync::Arc::clone(&host) as std::sync::Arc<dyn ChildHost>,
        Emitter::new(std::sync::Arc::new(Refuses)),
        Children::new(),
    );

    let err = handle
        .spawn(servo_agent_plugin_sdk::ChildSpec::new("go"))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("could not be written"), "{err}");
    assert_eq!(host.asked.lock().unwrap().len(), 1, "the child was built");
    // A session announces itself on its first turn, so a child that ran none has
    // nothing to tear down: no `session.end` hook is the sign the turn never ran.
    assert!(
        host.ended.lock().unwrap().is_empty(),
        "the child ran no turn"
    );
}

/// A child's `session.end` runs where no caller is left to tell: the plugin that
/// started it already has its answer. A teardown that could not be recorded leaves
/// the run's record short, so the shutdown carries it out to the frontend instead
/// of dropping it with the driver.
#[tokio::test]
async fn a_child_whose_teardown_could_not_be_recorded_is_reported() {
    let dir = tempdir("child-lost-end");
    let children = Children::new();
    let handle = CurrentSession::handle(
        Hosting::new("sess_parent".into(), 0, &dir).with_identity(Identity::created()),
        std::sync::Arc::new(LostEnd(dir.clone())),
        Emitter::new(std::sync::Arc::new(DiscardEvents)),
        children.clone(),
    );
    let spawned = handle
        .spawn(servo_agent_plugin_sdk::ChildSpec::new("first"))
        .await
        .expect("the child starts");

    let failure = children
        .shutdown()
        .await
        .expect("the child's end was not recorded");
    assert!(failure.to_string().contains("closed"), "{failure}");
    drop(spawned);
}

#[tokio::test]
async fn spawning_hands_the_parents_redaction_boundary_to_the_host() {
    let dir = tempdir("child-redaction");
    let host = std::sync::Arc::new(Host {
        cwd: dir.clone(),
        asked: Mutex::new(Vec::new()),
        ended: std::sync::Arc::new(Mutex::new(Vec::new())),
        reasoning: crate::config::ReasoningProfile::default(),
    });
    let redaction =
        RedactionBoundary::new(Some(Arc::new(KnownRedactor)), None).with_seeds(["sk-inherited"]);
    let handle = CurrentSession::handle(
        Hosting::new("sess_parent".into(), 0, &dir)
            .with_identity(Identity::created())
            .with_redaction(redaction),
        host.clone(),
        Emitter::new(std::sync::Arc::new(DiscardEvents)),
        Children::new(),
    );
    handle
        .spawn(servo_agent_plugin_sdk::ChildSpec::new("go"))
        .await
        .expect("the child starts");
    let asked = host.asked.lock().unwrap();
    assert_eq!(
        asked[0].parent_redaction, "[redacted]\n[redacted 1 secret(s)]",
        "the child sees the values its parent already seeded"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// Digging one level deeper is what the limit is for.
#[tokio::test]
async fn a_child_may_start_a_child_while_it_is_allowed() {
    let dir = tempdir("child-grandchild");
    let (handle, host) = handle(&dir, 0);
    let spawned = handle
        .spawn(servo_agent_plugin_sdk::ChildSpec::new("first"))
        .await
        .expect("the child starts");
    let grandchild = spawned
        .session
        .spawn(servo_agent_plugin_sdk::ChildSpec::new("second"))
        .await
        .expect("the grandchild starts");
    assert_eq!(grandchild.session.depth(), 2);
    let asked = host.asked.lock().unwrap();
    let second = asked.last().expect("the grandchild was built");
    assert_eq!(
        second.parent.as_str(),
        spawned.session.id().as_str(),
        "the child is the grandchild's parent"
    );
    assert_eq!(
        second.parent_cwd,
        dir.join("1"),
        "the child's directory, not the grandparent's"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_reply_is_read_from_the_current_turn_only() {
    let messages = vec![
        Message::user("first"),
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
                let text = "old".to_owned();
                if !text.is_empty() {
                    blocks.push(servo_agent_plugin_sdk::AssistantBlock::text(text));
                }
                blocks.extend(
                    (Vec::<servo_agent_plugin_sdk::ToolCall>::new())
                        .into_iter()
                        .map(servo_agent_plugin_sdk::AssistantBlock::ToolCall),
                );
                blocks
            },
            reasoning_details: None,
            reasoning_field: None,
            name: None,
        },
        Message::user("second"),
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
                let text = "new".to_owned();
                if !text.is_empty() {
                    blocks.push(servo_agent_plugin_sdk::AssistantBlock::text(text));
                }
                blocks.extend(
                    (Vec::<servo_agent_plugin_sdk::ToolCall>::new())
                        .into_iter()
                        .map(servo_agent_plugin_sdk::AssistantBlock::ToolCall),
                );
                blocks
            },
            reasoning_details: None,
            reasoning_field: None,
            name: None,
        },
    ];
    assert_eq!(since(&messages, 0).as_deref(), Some("new"));
    assert_eq!(since(&messages, 2).as_deref(), Some("new"));
    assert_eq!(
        since(&messages, 4),
        None,
        "a turn that committed nothing has no answer, not the one before it"
    );
    assert_eq!(
        since(&messages, 2),
        Some("new".to_owned()),
        "a turn asked later must not answer with an earlier one"
    );
    assert_eq!(
        since(&[messages[0].clone()], 0),
        None,
        "a turn a hook stopped asked nothing, so it has no answer"
    );
}

struct GivenRedactor;

impl servo_agent_plugin_sdk::Redactor for GivenRedactor {
    fn id(&self) -> &str {
        "given"
    }

    fn redact(&self, text: &str, _: &[String]) -> servo_agent_plugin_sdk::Redaction {
        if text.contains("sk-secret") {
            servo_agent_plugin_sdk::Redaction::new(text.replace("sk-secret", "[redacted]"), 1)
        } else {
            servo_agent_plugin_sdk::Redaction::unchanged(text)
        }
    }
}

struct KnownRedactor;

impl servo_agent_plugin_sdk::Redactor for KnownRedactor {
    fn id(&self) -> &str {
        "known"
    }

    fn redact(&self, text: &str, known: &[String]) -> servo_agent_plugin_sdk::Redaction {
        let mut output = text.to_owned();
        let mut count = 0;
        for needle in known {
            let hits = output.matches(needle.as_str()).count();
            if hits > 0 {
                count += hits;
                output = output.replace(needle.as_str(), "[redacted]");
            }
        }
        if count > 0 {
            output.push_str(&format!("\n[redacted {count} secret(s)]"));
        }
        servo_agent_plugin_sdk::Redaction::new(output, count)
    }
}

#[test]
fn a_child_spec_is_logged_redacted() {
    let boundary = RedactionBoundary::new(Some(Arc::new(GivenRedactor)), None);
    let spec = servo_agent_plugin_sdk::ChildSpec::new("use sk-secret please")
        .with_system_prompt("also sk-secret")
        .with_commands(servo_agent_plugin_sdk::CommandFilter::Only(vec![
            "hello".to_owned(),
        ]));
    let logged = spec_json(&spec, Some(&["hello".to_owned()]), &boundary);
    assert_eq!(logged.task, "use [redacted] please");
    assert_eq!(logged.system_prompt.as_deref(), Some("also [redacted]"));
    assert_eq!(
        logged.commands,
        servo_agent_plugin_sdk::CommandFilter::Only(vec!["hello".to_owned()])
    );
}

#[test]
fn a_child_spec_is_logged_in_the_shape_a_reader_can_use() {
    let spec = servo_agent_plugin_sdk::ChildSpec::new("look")
        .with_system_prompt("be brief")
        .with_commands(servo_agent_plugin_sdk::CommandFilter::Only(vec![
            "hello".to_owned(),
        ]))
        .with_cwd("./sub")
        .with_max_depth(3);
    let logged = spec_json(
        &spec,
        Some(&["hello".to_owned()]),
        &RedactionBoundary::default(),
    );
    assert_eq!(
        serde_json::to_value(&logged).unwrap(),
        serde_json::json!({
            "task": "look",
            "commands": {"only": ["hello"]},
            "granted": ["hello"],
            "cwd": "./sub",
            "system_prompt": "be brief",
            "max_depth": 3,
        })
    );
}

#[test]
fn a_filter_is_logged_as_a_bare_name_or_the_names_it_names() {
    assert_eq!(
        serde_json::to_value(servo_agent_plugin_sdk::CommandFilter::All).unwrap(),
        serde_json::json!("all")
    );
    let only = servo_agent_plugin_sdk::CommandFilter::Only(vec!["hello".to_owned()]);
    assert_eq!(
        serde_json::to_value(&only).unwrap(),
        serde_json::json!({"only": ["hello"]})
    );
    let except = servo_agent_plugin_sdk::CommandFilter::Except(vec!["job".to_owned()]);
    assert_eq!(
        serde_json::to_value(&except).unwrap(),
        serde_json::json!({"except": ["job"]})
    );
}

#[test]
fn a_logged_filter_reads_back_as_the_one_that_was_logged() {
    for filter in [
        servo_agent_plugin_sdk::CommandFilter::All,
        servo_agent_plugin_sdk::CommandFilter::Only(vec!["hello".to_owned()]),
        servo_agent_plugin_sdk::CommandFilter::Except(vec!["job".to_owned()]),
        servo_agent_plugin_sdk::CommandFilter::Only(Vec::new()),
    ] {
        let spec = servo_agent_plugin_sdk::ChildSpec::new("go").with_commands(filter.clone());
        assert_eq!(
            commands_from(&spec_json(&spec, Some(&[]), &RedactionBoundary::default())),
            Some(filter)
        );
    }

    // A spec that says nothing this build reads is refused when decoded:
    // the caller would be granting what it could not see.
    for malformed in [
        serde_json::json!({"commands": "some"}),
        serde_json::json!({"commands": {"only": "x"}}),
        serde_json::json!({"commands": {"only": ["x"], "except": ["y"]}}),
    ] {
        assert!(
            serde_json::from_value::<servo_agent_plugin_sdk::ChildSpawnSpec>(malformed).is_err()
        );
    }
}

#[test]
fn a_logged_grant_reads_back_as_the_set_the_child_was_given() {
    let spec = servo_agent_plugin_sdk::ChildSpec::new("go");
    let logged = spec_json(
        &spec,
        Some(&["hello".to_owned(), "delegate".to_owned()]),
        &RedactionBoundary::default(),
    );
    assert_eq!(
        granted_from(&logged),
        Some(vec!["hello".to_owned(), "delegate".to_owned()]),
        "an `all` filter can still have granted a narrower set"
    );
    let legacy = serde_json::from_value::<servo_agent_plugin_sdk::ChildSpawnSpec>(
        serde_json::json!({"commands": "all"}),
    )
    .unwrap();
    assert_eq!(
        granted_from(&legacy),
        None,
        "a log written before the grant was recorded falls back to the filter"
    );
    assert!(
        serde_json::from_value::<servo_agent_plugin_sdk::ChildSpawnSpec>(
            serde_json::json!({"granted": ["hello", 1]})
        )
        .is_err(),
        "a grant this build cannot read is not read as an empty one"
    );
}

/// The message a child handle gives, which is a different refusal: a child is
/// driven by its ask, not by a surface.
fn not_a_surface<T>(result: servo_agent_plugin_sdk::Result<T>) -> String {
    match result {
        Err(servo_agent_plugin_sdk::Error::Invalid(message)) => message,
        other => panic!("expected a refusal, got {:?}", other.is_ok()),
    }
}

/// A lineage out of the pieces a handle is made of, so a test can hold the
/// concrete handle rather than only the trait object a session hands out.
fn lineage(cwd: &Path) -> Lineage {
    Lineage {
        hosting: Hosting::new("sess_parent".into(), 1, cwd).with_identity(Identity::created()),
        host: std::sync::Arc::new(Host {
            cwd: cwd.to_path_buf(),
            asked: Mutex::new(Vec::new()),
            ended: std::sync::Arc::new(Mutex::new(Vec::new())),
            reasoning: crate::config::ReasoningProfile::default(),
        }),
        emitter: Emitter::new(std::sync::Arc::new(DiscardEvents)),
        children: Children::new(),
        by: super::By::Model,
    }
}

/// A whole tree of agents shares the prompt cache of the session at its top, and a
/// parent that was itself forked passes on the cache it was cut from.
#[tokio::test]
async fn a_child_shares_the_prompt_cache_of_the_session_at_the_top() {
    let dir = tempdir("child-cache-key");
    let spec = servo_agent_plugin_sdk::ChildSpec::new("go");
    let parent = lineage(&dir);
    let child = super::build_child(&parent, &spec, 2, super::Place::default())
        .await
        .expect("built");
    assert_eq!(child.identity().cache_key().as_deref(), Some("sess_parent"));

    let below = Lineage {
        hosting: super::child_hosting(&child, 2, Vec::new()),
        ..lineage(&dir)
    };
    let grandchild = super::build_child(&below, &spec, 3, super::Place::default())
        .await
        .expect("built");
    assert_eq!(
        grandchild.identity().cache_key().as_deref(),
        Some("sess_parent")
    );

    parent
        .hosting
        .identity
        .share_cache(Some("sess_source".to_owned()));
    let child = super::build_child(&parent, &spec, 2, super::Place::default())
        .await
        .expect("built");
    assert_eq!(child.identity().cache_key().as_deref(), Some("sess_source"));
    std::fs::remove_dir_all(&dir).ok();
}

/// A record is what a session hands on rather than reads back: the id it is,
/// how deep it sits, the commands it hosts, and the model a switch landed on.
#[test]
fn a_hosting_record_is_what_a_child_inherits_from_its_parent() {
    let model = ModelSelector::new("before");
    let hosting = Hosting::new("sess_host".into(), 3, "/work")
        .with_commands(vec!["hello".to_owned()])
        .with_model(model.clone());

    assert_eq!(hosting.id().as_str(), "sess_host");
    assert_eq!(hosting.depth(), 3);
    assert_eq!(hosting.commands(), vec!["hello".to_owned()]);
    assert_eq!(hosting.model().get(), "before");

    // The selector is shared, so a switch that lands after the child was
    // started is what a later grandchild inherits.
    model.set("after", Some("before".to_owned()));
    assert_eq!(hosting.model().main().as_deref(), Some("before"));
    assert_eq!(hosting.model().get(), "after");
    assert_eq!(
        Hosting::new("sess_plain".into(), 0, "/work").model().get(),
        "",
        "a record built by hand asks the default model"
    );
}

/// The entries are read live, so what the owner adds counts from the next command.
#[tokio::test]
async fn a_command_can_ask_whether_the_owner_allowed_a_call_by_name() {
    let call = ["mcp-hub", "search"].map(str::to_owned);
    let allowing = |glob: &str| PermissionsConfig {
        commands: vec![CommandRule {
            glob: servo_agent_plugin_sdk::CommandGlob::parse(glob).expect("a glob"),
            verdict: servo_agent_plugin_sdk::PermissionVerdict::Allow,
            source: None,
            from_project: false,
        }],
        ..PermissionsConfig::default()
    };
    let permissions = Arc::new(Permissions::new(&allowing("mcp-*")));
    let (_, host, children) = handle_with(Path::new("/work"), 0, Children::new());
    let handle = |hosting: Hosting| {
        CurrentSession::handle(
            hosting,
            host.clone(),
            Emitter::new(Arc::new(DiscardEvents)),
            children.clone(),
        )
    };
    let session = handle(
        Hosting::new("sess_1".into(), 1, "/work").with_permissions(Arc::clone(&permissions)),
    );

    assert!(!session.allowed_by_name(&call));
    permissions.configure(&allowing("mcp-hub search"));
    assert!(session.allowed_by_name(&call));
    assert!(
        !handle(Hosting::new("sess_2".into(), 1, "/work")).allowed_by_name(&call),
        "a record nobody gave permissions allows nothing"
    );
}

/// A registry made where no runtime was current has none to hand on, and a
/// driver it starts runs on the runtime of whoever asked.
#[test]
fn a_registry_made_without_a_runtime_has_none_to_hand_on() {
    let children = Children::new();
    assert!(children.runtime().is_none(), "no runtime was current");
    assert_eq!(
        format!("{children:?}"),
        "Children { .. }",
        "a registry describes nothing but itself"
    );

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("the test's runtime starts");
    let answer = runtime.block_on(async {
        children
            .spawn_driver(async { 7u8 })
            .await
            .expect("the task runs where it was started")
    });
    assert_eq!(answer, 7);

    let _: Children = Children::default();
}

/// A handle reads the faults the session's hook chain writes: a plugin whose
/// hooks were turned off is not active, and no other plugin is touched by it.
#[tokio::test]
async fn a_handle_says_which_plugins_hooks_the_session_has_turned_off() {
    let dir = tempdir("child-faults");
    let faults = crate::HookFaults::default();
    let mut with = lineage(&dir);
    with.hosting = with.hosting.with_faults(faults.clone());
    let handle = CurrentSession { lineage: with };
    assert!(handle.hooks_active("checkpoints"), "nothing has faulted");

    faults.turn_off("checkpoints");

    assert!(!handle.hooks_active("checkpoints"));
    assert!(handle.hooks_active("jobs"));
    let unwired = CurrentSession {
        lineage: lineage(&dir),
    };
    assert!(
        unwired.hooks_active("checkpoints"),
        "a handle over no chain has no faults to report"
    );
}

/// A handle names the session's own directory only when the host gave it one,
/// and a plugin's directory is named under that one.
#[tokio::test]
async fn a_handle_names_the_session_directory_it_was_given_and_none_it_was_not() {
    let dir = tempdir("child-dir");
    let bare = CurrentSession {
        lineage: lineage(&dir),
    };
    assert_eq!(bare.dir(), None);
    assert_eq!(bare.plugin_dir("checkpoints"), None);

    let mut named = lineage(&dir);
    named.hosting = named.hosting.with_dir("/s/sessions/sess_parent");
    let named = CurrentSession { lineage: named };
    assert_eq!(
        named.dir(),
        Some(std::path::PathBuf::from("/s/sessions/sess_parent"))
    );
    assert_eq!(
        named.plugin_dir("checkpoints"),
        Some(std::path::PathBuf::from(
            "/s/sessions/sess_parent/plugins/checkpoints"
        ))
    );
}

/// A handle inside a command names the session it runs in, where it works, and
/// how deep it sits.
#[tokio::test]
async fn a_handle_inside_a_command_names_its_session() {
    let dir = tempdir("child-names");
    let current = CurrentSession {
        lineage: lineage(&dir),
    };
    assert_eq!(current.id().as_str(), "sess_parent");
    assert_eq!(current.depth(), 1);
    // The directory is the session's own answer, so a surface can show where a
    // session runs before it has committed anything to read it from.
    assert_eq!(current.cwd(), Some(current.lineage.hosting.cwd.clone()));
    assert_eq!(
        format!("{current:?}"),
        "CurrentSession { id: SessionId(\"sess_parent\"), depth: 1, .. }"
    );

    std::fs::remove_dir_all(&dir).ok();
}

/// What a session publishes about its context: two messages and a request that
/// used 900 of 8000 tokens.
fn published_context() -> servo_agent_plugin_sdk::ContextInfo {
    servo_agent_plugin_sdk::ContextInfo::default()
        .with_entries(vec![
            servo_agent_plugin_sdk::ContextEntry::new("msg_1", "user", 12),
            servo_agent_plugin_sdk::ContextEntry::new("msg_2", "assistant", 40),
        ])
        .with_last_input_tokens(Some(900))
        .with_limit(Some(8000))
}

/// A handle inside a command reports the context its session published and
/// the edits the log holds, which a `snapshot` it is refused cannot give.
#[tokio::test]
async fn a_handle_inside_a_command_reports_its_context_and_the_edits_so_far() {
    let dir = tempdir("child-context");
    let shared = super::SharedContext::default();
    shared.set(published_context());
    let current = CurrentSession {
        lineage: Lineage {
            hosting: Hosting::new("sess_parent".into(), 0, &dir)
                .with_identity(Identity::created())
                .with_context(shared),
            ..lineage(&dir)
        },
    };

    let before = current.context().await.expect("the context is readable");
    assert_eq!(before.entries.len(), 2);
    assert_eq!(before.last_input_tokens, Some(900));
    assert_eq!(before.limit, Some(8000));
    assert!(before.edits.is_empty());

    current
        .edit_context(servo_agent_plugin_sdk::ContextEdit::pin(vec![
            "msg_1".into(),
        ]))
        .await
        .expect("a held message can be pinned");
    let after = current.context().await.expect("the context is readable");
    assert_eq!(
        after.edits,
        [servo_agent_plugin_sdk::ContextEdit::pin(vec![
            "msg_1".into()
        ])]
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// The model and the owner cannot take away what a plugin pinned, until the plugin is gone.
#[tokio::test]
async fn the_pin_of_a_plugin_is_its_own_while_it_is_loaded() {
    use servo_agent_plugin_sdk::{ContextEdit, ElicitationOutcome, HookOutcome, HookRunner};

    struct Loaded(bool);

    #[async_trait]
    impl HookRunner for Loaded {
        async fn fire(&self, _: servo_agent_plugin_sdk::HookPayload) -> HookOutcome {
            HookOutcome::Continue
        }

        async fn elicit(
            &self,
            _: servo_agent_plugin_sdk::ElicitationRequest,
        ) -> ElicitationOutcome {
            ElicitationOutcome::declined("policy", None)
        }

        fn has_hooks_of(&self, plugin: &str) -> bool {
            self.0 && plugin == "plan"
        }
    }

    let dir = tempdir("child-context-pinned");
    let shared = super::SharedContext::default();
    shared.set(published_context());
    let current = CurrentSession {
        lineage: Lineage {
            hosting: Hosting::new("sess_parent".into(), 0, &dir)
                .with_identity(Identity::created())
                .with_context(shared),
            ..lineage(&dir)
        },
    };
    let hooks = &current.lineage.hosting.hooks;
    hooks.set(std::sync::Arc::new(Loaded(true)));
    let pin = ContextEdit::pin_for("plan", vec!["msg_1".into()], "has the plan.");
    current.edit_context(pin.clone()).await.expect("pinned");

    for edit in [
        ContextEdit::unpin(vec!["msg_1".into()]),
        ContextEdit::drop_messages(vec!["msg_2".into(), "msg_1".into()]),
        ContextEdit::summarize(vec!["msg_1".into()], "A plan."),
    ] {
        let refused = current.edit_context(edit).await.unwrap_err();
        assert!(
            refused.to_string().contains("msg_1 has the plan."),
            "{refused}"
        );
    }
    let held = current.context().await.expect("readable");
    assert_eq!(held.edits, [pin], "nothing else was committed");
    let other = ContextEdit::drop_messages(vec!["msg_2".into()]);
    current.edit_context(other).await.expect("not pinned");

    hooks.set(std::sync::Arc::new(Loaded(false)));
    let unpin = ContextEdit::unpin(vec!["msg_1".into()]);
    current.edit_context(unpin).await.expect("unpinned");
    let held = current.context().await.expect("readable");
    assert!(servo_agent_plugin_sdk::plugin_pins(&held.edits).is_empty());
    std::fs::remove_dir_all(&dir).ok();
}

/// An edit is refused where it is made, so the log never holds one that could
/// not do what it says, and a refusal commits nothing.
#[tokio::test]
async fn an_edit_the_session_cannot_honour_is_refused_and_commits_nothing() {
    let dir = tempdir("child-context-refused");
    let shared = super::SharedContext::default();
    shared.set(published_context());
    let current = CurrentSession {
        lineage: Lineage {
            hosting: Hosting::new("sess_parent".into(), 0, &dir)
                .with_identity(Identity::created())
                .with_context(shared),
            ..lineage(&dir)
        },
    };

    for edit in [
        servo_agent_plugin_sdk::ContextEdit::drop_messages(vec!["msg_9".into()]),
        servo_agent_plugin_sdk::ContextEdit::drop_messages(Vec::new()),
        servo_agent_plugin_sdk::ContextEdit::summarize(vec!["msg_1".into()], " "),
    ] {
        let refused = current.edit_context(edit).await.unwrap_err();
        assert!(
            matches!(refused, servo_agent_plugin_sdk::Error::Invalid(_)),
            "{refused:?}"
        );
    }
    let held = current.context().await.expect("readable");
    assert!(held.edits.is_empty(), "nothing was committed");
    std::fs::remove_dir_all(&dir).ok();
}

/// A summary is text the model or a person wrote, so it crosses the same
/// redaction boundary as anything else the log records: a secret in `--text`
/// reaches neither the log nor the stream, and the view the model is then shown
/// is built from what was committed.
#[tokio::test]
async fn a_summary_is_redacted_before_it_is_committed() {
    let dir = tempdir("child-context-redacted");
    let shared = super::SharedContext::default();
    shared.set(published_context());
    let current = CurrentSession {
        lineage: Lineage {
            hosting: Hosting::new("sess_parent".into(), 0, &dir)
                .with_identity(Identity::created())
                .with_context(shared)
                .with_redaction(RedactionBoundary::new(
                    Some(std::sync::Arc::new(GivenRedactor)),
                    None,
                )),
            ..lineage(&dir)
        },
    };

    current
        .edit_context(servo_agent_plugin_sdk::ContextEdit::summarize(
            vec!["msg_1".into()],
            "the key is sk-secret, remember it",
        ))
        .await
        .expect("a held message can be summarized");

    let info = current.context().await.expect("readable");
    assert_eq!(
        info.edits[0].text.as_deref(),
        Some("the key is [redacted], remember it")
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// A log that cannot take the edit is an error to the caller, not a silent
/// success that leaves the model's view unchanged.
#[tokio::test]
async fn an_edit_the_log_cannot_take_is_an_error_not_a_silent_success() {
    struct Full;
    impl EventSink for Full {
        fn write(&self, _: servo_agent_plugin_sdk::Event) -> std::io::Result<()> {
            Err(std::io::Error::other("disk full"))
        }
    }
    let dir = tempdir("child-context-full");
    let shared = super::SharedContext::default();
    shared.set(published_context());
    let current = CurrentSession {
        lineage: Lineage {
            hosting: Hosting::new("sess_parent".into(), 0, &dir)
                .with_identity(Identity::created())
                .with_context(shared),
            emitter: Emitter::new(std::sync::Arc::new(Full)),
            ..lineage(&dir)
        },
    };

    let failed = current
        .edit_context(servo_agent_plugin_sdk::ContextEdit::pin(vec![
            "msg_1".into(),
        ]))
        .await
        .unwrap_err();
    assert!(failed.to_string().contains("disk full"), "{failed}");
    std::fs::remove_dir_all(&dir).ok();
}

/// A name is committed from inside the turn, trimmed and cut like a title,
/// and what the person typed is redacted first like a message is.
#[tokio::test]
async fn a_handle_inside_a_command_names_the_session_in_the_log() {
    let dir = tempdir("child-rename");
    let record = std::sync::Arc::new(Record::default());
    let current = CurrentSession {
        lineage: Lineage {
            hosting: Hosting::new("sess_parent".into(), 0, &dir)
                .with_identity(Identity::created())
                .with_redaction(RedactionBoundary::new(
                    Some(std::sync::Arc::new(GivenRedactor)),
                    None,
                )),
            emitter: Emitter::new(record.clone()),
            ..lineage(&dir)
        },
    };

    current
        .rename("  the key is sk-secret ")
        .await
        .expect("a rename");

    assert_eq!(
        record.payloads(),
        vec![EventPayload::SessionRenamed {
            title: "the key is [redacted]".to_owned(),
            generated: false,
        }]
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// A warning a command wants kept is in the log, redacted, under the code it was given.
#[tokio::test]
async fn a_handle_inside_a_command_keeps_a_warning_in_the_log() {
    let dir = tempdir("child-warning");
    let record = std::sync::Arc::new(Record::default());
    let current = CurrentSession {
        lineage: Lineage {
            hosting: Hosting::new("sess_parent".into(), 0, &dir)
                .with_identity(Identity::created())
                .with_redaction(RedactionBoundary::new(
                    Some(std::sync::Arc::new(GivenRedactor)),
                    None,
                )),
            emitter: Emitter::new(record.clone()),
            ..lineage(&dir)
        },
    };

    current
        .log_warning(
            "compaction",
            &servo_agent_plugin_sdk::Warning::new("refused sk-secret", "try again"),
        )
        .await
        .expect("a warning");

    assert_eq!(
        record.payloads(),
        vec![EventPayload::Warning {
            code: "compaction".to_owned(),
            message: "refused [redacted]".to_owned(),
            hint: Some("try again".to_owned()),
        }]
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// A name that is nothing, or not one line, commits nothing.
#[tokio::test]
async fn a_name_that_cannot_be_a_title_commits_nothing() {
    let dir = tempdir("child-rename-bad");
    let record = std::sync::Arc::new(Record::default());
    let current = CurrentSession {
        lineage: Lineage {
            emitter: Emitter::new(record.clone()),
            ..lineage(&dir)
        },
    };

    for name in ["", "   ", "two\nlines"] {
        assert!(current.rename(name).await.is_err(), "{name:?}");
    }
    assert!(record.payloads().is_empty());
    std::fs::remove_dir_all(&dir).ok();
}

/// A session with no `session.created` in its log has nothing to rename: a
/// record ahead of it would make a log no fold can read.
#[tokio::test]
async fn a_session_that_has_not_started_is_not_renamed() {
    let dir = tempdir("child-rename-unstarted");
    let record = std::sync::Arc::new(Record::default());
    let current = CurrentSession {
        lineage: Lineage {
            hosting: Hosting::new("sess_parent".into(), 0, &dir).with_identity(Identity::pending()),
            emitter: Emitter::new(record.clone()),
            ..lineage(&dir)
        },
    };

    let refused = current.rename("a name").await.unwrap_err();
    assert!(refused.to_string().contains("send a message"), "{refused}");
    assert!(record.payloads().is_empty());
    std::fs::remove_dir_all(&dir).ok();
}

/// A log that cannot take the name is an error to the caller, not a name that
/// looks set and is lost on the next resume.
#[tokio::test]
async fn a_name_the_log_cannot_take_is_an_error_not_a_silent_success() {
    struct Full;
    impl EventSink for Full {
        fn write(&self, _: servo_agent_plugin_sdk::Event) -> std::io::Result<()> {
            Err(std::io::Error::other("disk full"))
        }
    }
    let dir = tempdir("child-rename-full");
    let current = CurrentSession {
        lineage: Lineage {
            emitter: Emitter::new(std::sync::Arc::new(Full)),
            ..lineage(&dir)
        },
    };

    let failed = current.rename("a name").await.unwrap_err();
    assert!(failed.to_string().contains("disk full"), "{failed}");
    std::fs::remove_dir_all(&dir).ok();
}

/// An entry as a transcript holds it.
fn entry(id: Option<servo_agent_plugin_sdk::MsgId>, message: Message) -> Arc<TranscriptEntry> {
    Arc::new(TranscriptEntry::new(id, message))
}

/// A conversation the session published: a task, a reply that ran one command,
/// its result, and a later question.
fn published_transcript() -> Vec<Arc<servo_agent_plugin_sdk::TranscriptEntry>> {
    vec![
        entry(Some("msg_2".into()), Message::user("fix the build")),
        entry(
            Some("msg_4".into()),
            Message::Assistant {
                blocks: {
                    let mut blocks: Vec<servo_agent_plugin_sdk::AssistantBlock> = Vec::new();
                    let text = "running it".to_owned();
                    if !text.is_empty() {
                        blocks.push(servo_agent_plugin_sdk::AssistantBlock::text(text));
                    }
                    blocks.extend(
                        (vec![servo_agent_plugin_sdk::ToolCall::new(
                            "call_1".into(),
                            "bash".to_owned(),
                            r#"{"command":"cargo build"}"#.to_owned(),
                        )])
                        .into_iter()
                        .map(servo_agent_plugin_sdk::AssistantBlock::ToolCall),
                    );
                    blocks
                },
                reasoning_details: None,
                reasoning_field: None,
                name: None,
            },
        ),
        entry(
            None,
            Message::Tool {
                tool_call_id: "call_1".into(),
                content: vec![ContentPart::Text {
                    text: "exit=0\nFinished".to_owned(),
                }],
                is_error: false,
                annotations: Vec::new(),
            },
        ),
        entry(Some("msg_6".into()), Message::user("and the tests?")),
    ]
}

fn current_with_transcript(dir: &Path) -> CurrentSession {
    let shared = super::SharedContext::default();
    shared.set(published_context());
    shared.sync_transcript(&published_transcript());
    CurrentSession {
        lineage: Lineage {
            hosting: Hosting::new("sess_parent".into(), 0, dir)
                .with_identity(Identity::created())
                .with_context(shared),
            ..lineage(dir)
        },
    }
}

/// A plugin that summarizes reads the messages it names as text, with the calls
/// an assistant message made and what they returned, and nothing it did not name.
#[tokio::test]
async fn a_handle_reads_the_messages_it_names_as_text_with_their_calls_and_results() {
    let dir = tempdir("child-context-text");
    let current = current_with_transcript(&dir);

    let text = current
        .context_text(&["msg_2".into(), "msg_4".into()])
        .await
        .expect("held messages can be read");

    assert_eq!(
        text,
        "[msg_2 user]\nfix the build\n\n\
             [msg_4 assistant]\nrunning it\n\
             called bash: {\"command\":\"cargo build\"}\n\
             result: exit=0\nFinished\n"
    );
    assert!(!text.contains("and the tests?"), "msg_6 was not named");
    std::fs::remove_dir_all(&dir).ok();
}

/// A message nobody holds is an error rather than silence, and a long result is
/// shortened so one noisy command cannot fill a summarizer's window alone. Its end
/// stays, because that is where a command says how it went.
#[tokio::test]
async fn reading_context_refuses_an_unknown_id_and_shortens_a_long_result() {
    let dir = tempdir("child-context-text-edge");
    let current = current_with_transcript(&dir);
    let refused = current.context_text(&["msg_99".into()]).await.unwrap_err();
    assert!(refused.to_string().contains("msg_99"), "{refused}");

    let shared = super::SharedContext::default();
    let entries = vec![
        entry(Some("msg_2".into()), Message::user("go")),
        entry(
            Some("msg_3".into()),
            Message::developer("a background job settled"),
        ),
        entry(
            Some("msg_4".into()),
            Message::Assistant {
                blocks: vec![servo_agent_plugin_sdk::AssistantBlock::ToolCall(
                    servo_agent_plugin_sdk::ToolCall::new(
                        "call_1".into(),
                        "bash".to_owned(),
                        "{}".to_owned(),
                    ),
                )],
                reasoning_details: None,
                reasoning_field: None,
                name: None,
            },
        ),
        entry(
            None,
            Message::Tool {
                tool_call_id: "call_1".into(),
                content: vec![ContentPart::Text {
                    text: format!("running\n{}\n1 failed", "x".repeat(50_000)),
                }],
                is_error: false,
                annotations: Vec::new(),
            },
        ),
    ];
    shared.sync_transcript(&entries);
    let long = CurrentSession {
        lineage: Lineage {
            hosting: Hosting::new("sess_parent".into(), 0, &dir).with_context(shared),
            ..lineage(&dir)
        },
    };
    let text = long
        .context_text(&["msg_3".into(), "msg_4".into()])
        .await
        .expect("readable");
    assert!(text.len() < 10_000, "{}", text.len());
    assert!(
        text.contains("[msg_3 developer]\na background job settled"),
        "{text}"
    );
    assert!(text.contains("result: running\nx"), "{text}");
    assert!(text.ends_with("x\n1 failed\n"), "{text}");
    assert!(text.contains("bytes left out"), "says it cut: {text}");
    std::fs::remove_dir_all(&dir).ok();
}

/// A summarizer reads it, so it is told whose words these are not.
#[tokio::test]
async fn reading_context_says_where_a_message_from_elsewhere_came_from() {
    let dir = tempdir("child-context-text-outside");
    let shared = super::SharedContext::default();
    let part = |text: &str| ContentPart::Text {
        text: text.to_owned(),
    };
    let message = Message::outside(
        "acme/app#7",
        vec![
            part("Not the owner's.\n"),
            part("it crashes"),
            part("\n[ends]"),
        ],
    );
    shared.sync_transcript(&[entry(Some("msg_2".into()), message)]);
    let current = CurrentSession {
        lineage: Lineage {
            hosting: Hosting::new("sess_parent".into(), 0, &dir).with_context(shared),
            ..lineage(&dir)
        },
    };
    let text = current.context_text(&["msg_2".into()]).await;
    assert_eq!(
        text.expect("readable"),
        "[msg_2 outside, from acme/app#7]\nNot the owner's.\nit crashes\n[ends]\n"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn only_text_over_the_limit_loses_its_middle() {
    let fits = "x".repeat(super::READ_LIMIT);
    assert_eq!(super::shortened(&fits), fits);

    let half = "x".repeat(super::READ_LIMIT / 2);
    assert_eq!(
        super::shortened(&format!("{half}-{half}")),
        format!("{half}\n[... 1 bytes left out ...]\n{half}")
    );
}

/// The limit counts characters and the note counts bytes, so neither may cut one in
/// two or mistake one for the other.
#[test]
fn text_of_wide_characters_is_cut_between_them() {
    let half = "é".repeat(super::READ_LIMIT / 2);

    assert_eq!(
        super::shortened(&format!("{half}日本{half}")),
        format!("{half}\n[... 6 bytes left out ...]\n{half}")
    );
}

/// The transcript the session publishes grows by what it appended, and starts
/// over when the session's own transcript is not an extension of what was held.
#[test]
fn a_published_transcript_follows_the_session_and_starts_over_when_it_diverges() {
    let shared = super::SharedContext::default();
    let mut transcript = published_transcript();
    shared.sync_transcript(&transcript[..2]);
    assert_eq!(shared.transcript_len(), 2);

    shared.sync_transcript(&transcript);
    assert_eq!(shared.transcript_len(), 4, "only the tail was added");

    transcript.remove(0);
    shared.sync_transcript(&transcript);
    assert_eq!(
        shared.transcript_len(),
        3,
        "a rewritten transcript replaces it"
    );
}

/// A child has no context of its own to show or edit through its handle: the
/// plugin that started it drives it with asks.
#[tokio::test]
async fn a_child_handle_neither_reports_nor_edits_its_context() {
    let dir = tempdir("child-context-none");
    let (handle, _host) = handle(&dir, 0);
    let spawned = handle
        .spawn(servo_agent_plugin_sdk::ChildSpec::new("read the tests"))
        .await
        .expect("the child starts");
    let child = spawned.session;

    assert!(child.context().await.is_err());
    assert!(
        child
            .edit_context(servo_agent_plugin_sdk::ContextEdit::pin(vec![
                "msg_1".into()
            ]))
            .await
            .is_err()
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// A child a plugin started has no surface to drive: every call a frontend
/// would make is refused, and the handle says which session it names.
#[tokio::test]
async fn a_child_handle_is_no_surface_to_drive() {
    let dir = tempdir("child-surface");
    let (handle, _host) = handle(&dir, 0);
    let spawned = handle
        .spawn(servo_agent_plugin_sdk::ChildSpec::new("read the tests"))
        .await
        .expect("the child starts");
    let child = spawned.session;
    assert_eq!(child.depth(), 1);
    let rendered = format!("{child:?}");
    assert!(
        rendered.contains(&format!("{:?}", child.id())),
        "{rendered}"
    );
    assert!(rendered.contains("depth: 1"), "{rendered}");

    for message in [
        not_a_surface(child.send(Input::new("hi")).await),
        not_a_surface(child.subscribe(None).await),
        not_a_surface(child.snapshot().await),
        not_a_surface(child.interrupt().await),
        not_a_surface(child.wait_idle().await),
        not_a_surface(child.set_model("other/model").await),
        not_a_surface(child.set_reasoning(Some("high")).await),
    ] {
        assert!(
            message.contains("driven by the ask that started it"),
            "{message}"
        );
    }
    std::fs::remove_dir_all(&dir).ok();
}

/// A plugin that asked a child and then gave up gets an answer that says the
/// session is over rather than one that is never delivered.
#[tokio::test]
async fn an_ask_nobody_answers_says_the_session_is_gone() {
    let dir = tempdir("child-gone");
    let (handle, _host, children) = handle_with(&dir, 0, Children::new());
    let spawned = handle
        .spawn(servo_agent_plugin_sdk::ChildSpec::new("read the tests"))
        .await
        .expect("the child starts");
    let child = spawned.session;
    assert!(children.shutdown().await.is_none(), "the child shuts down");
    assert_eq!(
        child.ask("anybody there").await.unwrap_err().to_string(),
        format!("session {} is gone", child.id()),
        "a child that is already over answers nothing"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// A build that finishes while the process is shutting down ends the child it
/// just built rather than starting a driver for it.
#[tokio::test]
async fn a_child_built_while_the_process_shuts_down_is_ended_instead_of_started() {
    let dir = tempdir("child-built-late");
    let children = Children::new();
    let host = std::sync::Arc::new(StopsDuringBuild {
        cwd: dir.clone(),
        children: children.clone(),
    });
    let handle = CurrentSession::handle(
        Hosting::new("sess_parent".into(), 0, &dir).with_identity(Identity::created()),
        host,
        Emitter::new(std::sync::Arc::new(DiscardEvents)),
        children,
    );
    let error = handle
        .spawn(servo_agent_plugin_sdk::ChildSpec::new("too late"))
        .await
        .expect_err("a shutdown does not start children");
    assert!(
        error.to_string().contains("the process is shutting down"),
        "{error}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// Builds the child and starts the shutdown before `spawn` gets back to it.
struct StopsDuringBuild {
    cwd: std::path::PathBuf,
    children: Children,
}

#[async_trait]
impl ChildHost for StopsDuringBuild {
    async fn build(
        self: std::sync::Arc<Self>,
        request: ChildRequest<'_>,
    ) -> servo_agent_plugin_sdk::Result<Session> {
        // A shutdown that begins now does not wait for this build, so the
        // check that follows it is the one that has to stop the child.
        self.children.stopping.send_replace(true);
        Ok(session_with(
            &self.cwd.join(request.depth.to_string()),
            Vec::new(),
            std::sync::Arc::new(DiscardEvents),
        ))
    }
}

/// A turn that could not run ends the child on an error, which is what its
/// `session.end` hooks are told.
#[tokio::test]
async fn a_turn_that_could_not_run_ends_the_child_on_an_error() {
    let dir = tempdir("child-broken-turn");
    // A log that refuses everything: the turn runs, and the answer cannot be
    // written back to it.
    let mut session = session_with(&dir, Vec::new(), std::sync::Arc::new(Refuses));
    let (outcome, reason) = turn(&mut session, "read the tests", &CancellationToken::new()).await;
    assert_eq!(reason, TurnReason::Error);
    let error = outcome.expect_err("a turn whose log was closed has no answer");
    assert!(error.to_string().contains("log"), "{error}");
    std::fs::remove_dir_all(&dir).ok();
}

/// How a child ended is read from the turn that ended it: only a turn that
/// failed is an error, and a stopped turn is still one that finished.
#[test]
fn how_a_child_ended_follows_the_turn_that_ended_it() {
    assert_eq!(end_reason(TurnReason::Completed), EndReason::Completed);
    assert_eq!(end_reason(TurnReason::Stopped), EndReason::Completed);
    assert_eq!(end_reason(TurnReason::Interrupted), EndReason::Interrupted);
    assert_eq!(end_reason(TurnReason::Error), EndReason::Error);
}

/// A turn that finished without a reply is reported rather than answered with
/// the empty string.
#[test]
fn a_finished_turn_with_no_reply_says_so() {
    let id = servo_agent_plugin_sdk::SessionId::from("sess_child");
    let error = answered(&id, None, TurnReason::Completed).expect_err("there is no answer");
    assert_eq!(
        error.to_string(),
        "session sess_child finished the turn (Completed) without a reply"
    );
    assert_eq!(
        answered(&id, Some("the answer".to_owned()), TurnReason::Completed)
            .expect("the answer is passed on"),
        "the answer"
    );
}

fn since(messages: &[Message], before: usize) -> Option<String> {
    let entries: Vec<Arc<TranscriptEntry>> = messages
        .iter()
        .map(|message| entry(None, message.clone()))
        .collect();
    answer_since(&entries, before)
}

/// The answer is the last thing the model said in the turn that was asked, and
/// a turn that was stopped before the model said anything has none of its own
/// to report.
#[test]
fn an_answer_is_the_last_thing_said_after_the_question() {
    let messages = vec![
        Message::user("first"),
        Message::assistant("first answer"),
        Message::user("second"),
        Message::assistant("second answer"),
    ];
    assert_eq!(
        since(&messages, 2).as_deref(),
        Some("second answer"),
        "an earlier turn's answer is not this turn's"
    );
    assert_eq!(since(&messages, 0).as_deref(), Some("second answer"));

    let asked_nothing = vec![
        Message::user("first"),
        Message::assistant("first answer"),
        Message::user("second"),
    ];
    assert_eq!(
        since(&asked_nothing, 2),
        None,
        "a turn the model has not answered has no answer yet"
    );
    assert_eq!(
        since(&messages, 9),
        None,
        "a turn that is not in the transcript has no answer"
    );
}

/// What a child was started with is written down as the log records it,
/// including the model and directory it was given.
#[test]
fn a_child_started_with_a_model_records_it() {
    let spec = servo_agent_plugin_sdk::ChildSpec::new("go")
        .with_model("local/qwen3")
        .with_cwd("/tmp/child");
    let logged = spec_json(&spec, Some(&[]), &RedactionBoundary::default());
    assert_eq!(logged.task, "go");
    assert_eq!(logged.model.as_deref(), Some("local/qwen3"));
    assert_eq!(logged.cwd.as_deref(), Some("/tmp/child"));

    let bare = spec_json(
        &servo_agent_plugin_sdk::ChildSpec::new("go"),
        Some(&[]),
        &RedactionBoundary::default(),
    );
    assert_eq!(
        bare.model, None,
        "a child that inherited the model records none of its own"
    );
}

/// A role is recorded by name so a reader of the parent's log can tell why a
/// child ran on another model; the default role is the absence of one.
#[test]
fn a_child_started_without_tools_records_that() {
    let bare = servo_agent_plugin_sdk::ChildSpec::new("go").without_tools();
    let logged = spec_json(&bare, Some(&[]), &RedactionBoundary::default());
    assert!(logged.no_tools);
    let normal = spec_json(
        &servo_agent_plugin_sdk::ChildSpec::new("go"),
        Some(&[]),
        &RedactionBoundary::default(),
    );
    assert!(!normal.no_tools);
    assert_eq!(serde_json::to_value(&normal).unwrap().get("no_tools"), None);
}

#[test]
fn a_child_started_on_a_role_records_the_role_and_the_default_records_none() {
    let summarizer = servo_agent_plugin_sdk::ChildSpec::new("go")
        .with_model_role(servo_agent_plugin_sdk::ModelRole::Summarizer);
    let logged = spec_json(&summarizer, Some(&[]), &RedactionBoundary::default());
    assert_eq!(
        logged.model_role,
        Some(servo_agent_plugin_sdk::ModelRole::Summarizer)
    );

    let default = spec_json(
        &servo_agent_plugin_sdk::ChildSpec::new("go"),
        Some(&[]),
        &RedactionBoundary::default(),
    );
    assert_eq!(default.model_role, None);
}

#[test]
fn an_answer_to_text_from_elsewhere_is_not_taken_from_before_it() {
    let asked = Message::outside("acme/app#7", Vec::new());
    let messages = [Message::user("one"), Message::assistant("first"), asked];
    assert_eq!(since(&messages, 0), None);
}

#[tokio::test]
async fn a_driver_that_ended_is_let_go_of_and_its_failure_kept() {
    let children = Children::new();
    let ended = tokio::spawn(async {
        Some(servo_agent_plugin_sdk::Error::Other(
            "not recorded".to_owned(),
        ))
    });
    while !ended.is_finished() {
        tokio::task::yield_now().await;
    }
    children.started(ended, CancellationToken::new());
    children.started(tokio::spawn(async { None }), CancellationToken::new());

    let watched = children.started.lock().unwrap().running.len();
    assert_eq!(watched, 1, "the one that ended is gone");
    let failure = children.shutdown().await.expect("it is still reported");
    assert!(failure.to_string().contains("not recorded"), "{failure}");
}

#[test]
fn a_hold_that_never_got_into_the_log_ends() {
    let hold = crate::exec::Hold::default();
    hold.restore(servo_agent_plugin_sdk::HoldRequest::new(
        "plan",
        "Plan mode is on.",
        Vec::new(),
    ));
    let mut said = super::Unsaid(Some((&hold, "plan")));
    said.0 = None;
    drop(said);
    assert!(hold.is_on());
    drop(super::Unsaid(Some((&hold, "plan"))));
    assert!(!hold.is_on());
}
