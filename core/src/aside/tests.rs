use servo_agent_plugin_sdk::TextDelta;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;
use servo_agent_plugin_sdk::{
    CallId, ChildSpec, ContentPart, DefaultTimeout, Event, FinishReason, ModelDelta, ModelRequest,
    PromptEnv, Provider, SessionHandle, ToolDefinition, Usage, WireRequest,
};
use servo_agent_plugin_sdk::{Error, Message};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use super::*;
use crate::child::{Children, CurrentSession, Hosting};
use crate::events::{DiscardEvents, Emitter, EventSink, FANOUT_CAPACITY, Fanout};
use crate::session::{Session, SessionSettings};
use crate::{LocalExecutor, RetryPolicy, SYSTEM_PROMPT_WARN_LIMIT, Shell, ShellSettings};

mod asking;
mod handoff;

/// A store that keeps what it is given and counts the writes, standing in for
/// the directory of the session being copied.
#[derive(Debug, Default)]
struct Original {
    held: Mutex<HashMap<BlobRef, Vec<u8>>>,
    writes: AtomicUsize,
}

impl BlobStore for Original {
    fn write(&self, bytes: &[u8]) -> Result<BlobRef> {
        self.writes.fetch_add(1, Ordering::SeqCst);
        let blob = blob_ref(&sha256_hex(bytes));
        self.held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(blob.clone(), bytes.to_vec());
        Ok(blob)
    }

    fn read(&self, blob: &BlobRef) -> Result<Vec<u8>> {
        self.held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(blob)
            .cloned()
            .ok_or_else(|| Error::Other(format!("{blob} is not stored")))
    }
}

fn overlay(original: &Arc<Original>) -> OverlayBlobs {
    OverlayBlobs::over(&(Arc::clone(original) as Arc<dyn BlobStore>))
}

#[test]
fn a_blob_the_original_holds_is_read_from_it() {
    let original = Arc::new(Original::default());
    let blob = original.write(b"a picture").expect("stored");
    let overlay = overlay(&original);

    assert_eq!(overlay.read(&blob).expect("read through"), b"a picture");
}

#[test]
fn a_blob_the_copy_writes_is_readable_by_it_and_never_reaches_the_original() {
    let original = Arc::new(Original::default());
    let overlay = overlay(&original);

    let blob = overlay.write(b"an answer").expect("kept in memory");

    assert_eq!(overlay.read(&blob).expect("read back"), b"an answer");
    assert_eq!(
        blob,
        blob_ref(&sha256_hex(b"an answer")),
        "named by its content, as the original's store names it"
    );
    assert_eq!(original.writes.load(Ordering::SeqCst), 0);
    assert!(original.read(&blob).is_err(), "the original never got it");
}

#[test]
fn writing_what_the_original_already_holds_still_leaves_it_untouched() {
    let original = Arc::new(Original::default());
    let blob = original.write(b"a prompt").expect("stored");
    let overlay = overlay(&original);

    assert_eq!(overlay.write(b"a prompt").expect("kept"), blob);
    assert_eq!(
        original.writes.load(Ordering::SeqCst),
        1,
        "only the original's own write"
    );
}

#[test]
fn a_blob_only_a_gone_original_held_cannot_be_read_but_the_copys_own_can() {
    let original = Arc::new(Original::default());
    let theirs = original.write(b"a picture").expect("stored");
    let copy = overlay(&original);
    let ours = copy.write(b"an answer").expect("kept in memory");

    drop(original);

    let said = copy
        .read(&theirs)
        .expect_err("the original is gone")
        .to_string();
    assert!(said.contains("no longer running"), "{said}");
    assert_eq!(copy.read(&ours).expect("still ours"), b"an answer");
}

#[test]
fn a_blob_neither_holds_is_an_error() {
    let overlay = overlay(&Arc::new(Original::default()));
    let missing = blob_ref(&sha256_hex(b"never written"));

    assert!(overlay.read(&missing).is_err());
}
/// What one attempt of the scripted model does.
#[derive(Debug)]
enum Play {
    /// Say this and stop.
    Say(&'static str),
    /// Ask for `bash` with this command.
    Call(String),
    /// Say this once the test opens the gate: a model slow to answer.
    SayAfter(Arc<Notify>, &'static str),
    /// Never answer: the request lasts until it is cancelled.
    Silence,
    /// Say this and be cut off by the output limit.
    Cut(&'static str),
}

/// Counts the streams a model has handed out that nothing has dropped yet, so
/// a test can tell a request that was cancelled from one still waiting.
struct Alive(Arc<AtomicUsize>);

impl Alive {
    fn start(count: &Arc<AtomicUsize>) -> Self {
        count.fetch_add(1, Ordering::SeqCst);
        Self(Arc::clone(count))
    }
}

impl Drop for Alive {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// A model that plays its script, one attempt at a time, for whichever session
/// asks, and keeps what it was asked.
#[derive(Debug)]
struct Model {
    script: Mutex<VecDeque<Play>>,
    asked: Mutex<Vec<ModelRequest>>,
    bodies: Mutex<Vec<Vec<u8>>>,
    tokens: Mutex<Vec<CancellationToken>>,
    streams: Arc<AtomicUsize>,
}

impl Model {
    fn new(script: impl IntoIterator<Item = Play>) -> Arc<Self> {
        Arc::new(Self {
            script: Mutex::new(script.into_iter().collect()),
            asked: Mutex::new(Vec::new()),
            bodies: Mutex::new(Vec::new()),
            tokens: Mutex::new(Vec::new()),
            streams: Arc::new(AtomicUsize::new(0)),
        })
    }

    fn asked(&self) -> Vec<ModelRequest> {
        self.asked.lock().expect("no test poisons the lock").clone()
    }

    fn bodies(&self) -> Vec<Vec<u8>> {
        self.bodies
            .lock()
            .expect("no test poisons the lock")
            .clone()
    }
}

fn finishing(reason: &str) -> ModelDelta {
    ModelDelta::Finish {
        finish_reason: FinishReason::new(reason),
        usage: Usage::default(),
    }
}

fn saying(text: &str) -> Vec<ModelDelta> {
    vec![
        ModelDelta::Text(TextDelta::new(text.to_owned())),
        finishing(FinishReason::STOP),
    ]
}

fn cut_off(text: &str) -> Vec<ModelDelta> {
    vec![
        ModelDelta::Text(TextDelta::new(text.to_owned())),
        finishing(FinishReason::LENGTH),
    ]
}

fn calling(command: &str) -> Vec<ModelDelta> {
    let arguments = serde_json::json!({"command": command, "description": "a command"});
    vec![
        ModelDelta::ToolCall {
            index: 0,
            id: Some(CallId::from("call_1")),
            name: Some("bash".to_owned()),
            arguments: Some(arguments.to_string()),
            opaque: None,
        },
        finishing(FinishReason::TOOL_CALLS),
    ]
}

/// A stream that holds its deltas back until the gate opens, and counts as
/// alive until it is dropped.
fn held(
    alive: Alive,
    gate: Arc<Notify>,
    deltas: Vec<ModelDelta>,
) -> BoxStream<'static, servo_agent_plugin_sdk::Result<ModelDelta>> {
    Box::pin(futures::stream::unfold(
        (alive, Some(gate), VecDeque::from(deltas)),
        |(alive, gate, mut rest)| async move {
            if let Some(gate) = gate {
                gate.notified().await;
            }
            let delta = rest.pop_front()?;
            Some((Ok(delta), (alive, None, rest)))
        },
    ))
}

#[async_trait]
impl Provider for Model {
    fn id(&self) -> &str {
        "chat_completions"
    }

    fn encode(&self, request: &ModelRequest) -> servo_agent_plugin_sdk::Result<WireRequest> {
        let body = serde_json::to_vec(request).expect("a request serializes");
        self.asked
            .lock()
            .expect("no test poisons the lock")
            .push(request.clone());
        self.bodies
            .lock()
            .expect("no test poisons the lock")
            .push(body.clone());
        Ok(WireRequest::new(body))
    }

    fn encoder_version(&self) -> u32 {
        1
    }

    async fn send(
        &self,
        _wire: WireRequest,
        cancel: CancellationToken,
    ) -> servo_agent_plugin_sdk::Result<
        BoxStream<'static, servo_agent_plugin_sdk::Result<ModelDelta>>,
    > {
        self.tokens
            .lock()
            .expect("no test poisons the lock")
            .push(cancel);
        let play = self
            .script
            .lock()
            .expect("no test poisons the lock")
            .pop_front()
            .ok_or_else(|| Error::Other("the script ran out".to_owned()))?;
        let alive = Alive::start(&self.streams);
        Ok(match play {
            Play::Say(text) => Box::pin(futures::stream::iter(saying(text).into_iter().map(Ok))),
            Play::Call(command) => {
                Box::pin(futures::stream::iter(calling(&command).into_iter().map(Ok)))
            }
            Play::SayAfter(gate, text) => held(alive, gate, saying(text)),
            Play::Silence => held(alive, Arc::new(Notify::new()), Vec::new()),
            Play::Cut(text) => Box::pin(futures::stream::iter(cut_off(text).into_iter().map(Ok))),
        })
    }
}

/// Every event the session's log was handed, in order.
#[derive(Default)]
struct Log(Mutex<Vec<Event>>);

impl EventSink for Log {
    fn write(&self, event: Event) -> std::io::Result<()> {
        self.0.lock().expect("no test poisons the lock").push(event);
        Ok(())
    }
}

/// A session driven by its own task, with what a test needs to look at it.
struct Parent {
    handle: Arc<dyn SessionHandle>,
    closer: crate::actor::Closer,
    fanout: Arc<Fanout>,
    log: Arc<Log>,
    /// Held so the directory the session runs in outlives it.
    _dir: tempfile::TempDir,
}

impl Parent {
    /// Everything the session has recorded, as the bytes a log would hold.
    fn record(&self) -> Vec<u8> {
        let log = self.log.0.lock().expect("no test poisons the lock").clone();
        serde_json::to_vec(&(self.fanout.committed(), log)).expect("events serialize")
    }

    /// What the session recorded after its first `before` events.
    fn since(&self, before: usize) -> Vec<EventPayload> {
        let all = self.fanout.committed();
        all.into_iter()
            .skip(before)
            .map(|event| event.payload.clone())
            .collect()
    }

    /// The question asked since then was cut off, once.
    fn has_one_estimate(&self, before: usize) {
        let since = self.since(before);
        let cut = since.iter().filter_map(|event| match event {
            EventPayload::ModelUnfinished { purpose, usage, .. } => {
                Some((purpose.as_deref(), usage.input_tokens > 0))
            }
            _ => None,
        });
        assert_eq!(cut.collect::<Vec<_>>(), [(Some("btw"), true)], "{since:?}");
    }

    async fn say(&self, input: &str) -> String {
        self.handle.ask(input).await.expect("the turn is answered")
    }
}

fn prompt() -> crate::prompt::Prompt {
    futures::FutureExt::now_or_never(crate::prompt::render(
        &PromptEnv::new("linux", "x86_64", "."),
        &servo_agent_plugin_sdk::Contributions::default(),
        &[],
        SYSTEM_PROMPT_WARN_LIMIT,
    ))
    .expect("a prompt with nothing to wait for renders at once")
}

fn settings(cwd: &Path) -> SessionSettings {
    SessionSettings {
        session_id: "sess_parent".into(),
        parent_id: None,
        depth: 0,
        automation: None,
        purpose: None,
        handed_off_from: None,
        source: None,
        cwd: cwd.display().to_string(),
        model: "alpha".to_owned(),
        provider: "test".to_owned(),
        api: "chat_completions".to_owned(),
        executor: "none".to_owned(),
        servo_version: "0.0.0".to_owned(),
        plugins: Vec::new(),
        params: serde_json::Map::new(),
        reasoning: crate::config::ReasoningProfile::default(),
        reasoning_effort: None,
        retry: RetryPolicy::immediate(),
        blobs: None,
        dispatcher: None,
        providers: None,
        hooks: Vec::new(),
        hook_timeouts: std::collections::BTreeMap::new(),
        session_dir: None,
    }
}

fn parent(model: &Arc<Model>) -> Parent {
    tuned(model, |_| {}, |_| {})
}

/// A parent whose settings, and then whose session, a test can change before
/// it is driven.
fn tuned(
    model: &Arc<Model>,
    settings_of: impl FnOnce(&mut SessionSettings),
    session_of: impl FnOnce(&mut Session),
) -> Parent {
    let dir = tempfile::tempdir().expect("a scratch directory");
    let mut set = settings(dir.path());
    settings_of(&mut set);
    let log = Arc::new(Log::default());
    let fanout = Fanout::new(
        Arc::clone(&log) as Arc<dyn EventSink>,
        Arc::new(DiscardEvents),
        FANOUT_CAPACITY,
        Vec::new(),
    );
    let mut session = opened(model, set, &fanout, dir.path());
    session_of(&mut session);
    driven(session, fanout, log, dir)
}

/// A session on `model` that writes through `fanout`, before any turn.
fn opened(model: &Arc<Model>, set: SessionSettings, fanout: &Arc<Fanout>, cwd: &Path) -> Session {
    Session::start(
        set,
        prompt(),
        Arc::clone(model) as Arc<dyn Provider>,
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(cwd)),
        Emitter::new(Arc::clone(fanout) as Arc<dyn EventSink>),
    )
}

/// `session`, handed to the task that drives it the way a frontend's is.
fn driven(session: Session, fanout: Arc<Fanout>, log: Arc<Log>, dir: tempfile::TempDir) -> Parent {
    let hosted = CurrentSession::handle(
        Hosting::new(session.id().clone(), 0, dir.path()),
        Arc::new(NoChildren),
        session.emitter().clone(),
        Children::new(),
    );
    let started = crate::actor::start(session, hosted, Children::new(), Arc::clone(&fanout));
    Parent {
        handle: started.session,
        closer: started.closer,
        fanout,
        log,
        _dir: dir,
    }
}

/// Wait, without a fixed sleep, for a condition a task elsewhere brings about.
async fn until(what: &str, condition: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {what}"));
}

/// A fork answers from the transcript the session had, and all the session's record gets
/// of it is what the request used.
#[tokio::test]
async fn a_fork_answers_and_leaves_the_session_it_was_cut_from_as_it_was() {
    let model = Model::new([Play::Say("the first answer"), Play::Say("a side answer")]);
    let parent = parent(&model);
    parent.say("first").await;
    let before = parent.fanout.committed().len();

    let fork = parent
        .handle
        .ephemeral_fork()
        .await
        .expect("a session with a turn behind it can be forked");
    let answer = fork.ask("what was that?").await.expect("the fork answers");

    assert_eq!(answer, "a side answer");
    assert_ne!(
        fork.id(),
        parent.handle.id(),
        "a fork is a session of its own"
    );
    let [
        EventPayload::ModelSideRequest {
            req_id, purpose, ..
        },
    ] = &parent.since(before)[..]
    else {
        panic!("one record: {:?}", parent.since(before));
    };
    assert_eq!(purpose, "btw");
    assert!(req_id.as_str().starts_with("side_"), "{req_id:?}");
    let record = String::from_utf8(parent.record()).expect("JSON");
    assert!(!record.contains("what was that?") && !record.contains("a side answer"));
}

/// The question and its answer are kept beside the log, and nothing of the conversation is kept
/// a second time.
#[tokio::test]
async fn what_a_fork_was_asked_is_kept_with_the_session() {
    let model = Model::new([Play::Say("the first answer"), Play::Say("a side answer")]);
    let folder = tempfile::tempdir().expect("the session's folder");
    let parent = tuned(
        &model,
        |settings| settings.session_dir = Some(folder.path().to_path_buf()),
        |_| {},
    );
    parent.say("first").await;
    let before = parent.fanout.committed().len();
    let fork = parent.handle.ephemeral_fork().await.expect("a fork");
    fork.ask("what was that?").await.expect("the fork answers");

    let [EventPayload::ModelSideRequest { req_id, .. }] = &parent.since(before)[..] else {
        panic!("one record: {:?}", parent.since(before));
    };
    let kept = crate::own_text::read(folder.path(), req_id).expect("it reads");
    let kept = kept.expect("it is kept");
    assert_eq!(kept.instructions, None);
    assert_eq!(kept.input, "what was that?");
    assert_eq!(kept.answer.as_deref(), Some("a side answer"));
}

#[tokio::test]
async fn a_session_that_only_text_from_elsewhere_was_sent_to_can_be_forked() {
    let model = Model::new([Play::Say("the first answer"), Play::Say("a side answer")]);
    let parent = parent(&model);
    let sent =
        servo_agent_plugin_sdk::Input::new("it crashes").with_from(Some("acme/app#7".to_owned()));
    parent.handle.send(sent).await.expect("it is taken");
    parent.handle.wait_idle().await.expect("a turn ran");
    let fork = parent.handle.ephemeral_fork().await;
    let answer = fork.expect("it has a transcript").ask("why?").await;
    assert_eq!(answer.expect("the fork answers"), "a side answer");
}

/// A session nothing has been said in has no transcript to ask the model
/// about, so it is refused with what to do instead, and asking leaves nothing
/// behind: the session is not made one by being asked to fork.
#[tokio::test]
async fn a_session_nothing_has_been_said_in_has_nothing_to_fork() {
    let model = Model::new([Play::Say("hello")]);
    let parent = parent(&model);

    let refused = parent
        .handle
        .ephemeral_fork()
        .await
        .map(|_| ())
        .expect_err("there is nothing to copy");

    let said = refused.to_string();
    assert!(matches!(refused, Error::Invalid(_)), "{said}");
    assert!(said.contains("nothing to fork yet"), "{said}");
    assert!(said.contains("send it as a message instead"), "{said}");
    assert!(parent.fanout.committed().is_empty(), "nothing was created");
    assert!(model.asked().is_empty(), "nobody asked the model");
    assert_eq!(parent.say("now there is something").await, "hello");
}

/// A session that has a name and no message, which a command that started a
/// child before the first turn leaves behind, is as empty as one with no log.
#[tokio::test]
async fn a_session_that_is_only_named_has_nothing_to_fork() {
    let dir = tempfile::tempdir().expect("a scratch directory");
    let session = Session::start(
        settings(dir.path()),
        prompt(),
        Model::new([]) as Arc<dyn Provider>,
        Shell::new(
            Arc::new(LocalExecutor::new()),
            ShellSettings::new(dir.path()),
        ),
        Emitter::new(Arc::new(DiscardEvents)),
    );
    let named = Event::committed(
        1,
        "2026-12-18T10:00:00.000Z",
        crate::session::identity_of(&settings(dir.path()), &prompt()),
    );

    let refused = session
        .aside_seed()
        .fork(&[named], servo_agent_plugin_sdk::BTW_PURPOSE)
        .err();

    assert!(
        matches!(refused, Some(Error::Invalid(ref said)) if said.contains("nothing to fork yet")),
        "{refused:?}"
    );
}
/// The fork is offered the tool, because the request has to carry what its
/// session's does, and runs none of what the model asks for: the call is
/// refused in words the model can read, and the model answers in text.
#[tokio::test]
async fn a_call_the_fork_makes_is_refused_unrun_and_the_model_then_answers_in_text() {
    let scratch = tempfile::tempdir().expect("a scratch directory");
    let marker = scratch.path().join("ran");
    let model = Model::new([
        Play::Say("the first answer"),
        Play::Call(format!("touch {}", marker.display())),
        Play::Say("in words, then"),
    ]);
    let parent = parent(&model);
    parent.say("first").await;
    let before = parent.fanout.committed().len();

    let fork = parent.handle.ephemeral_fork().await.expect("a fork");
    let answer = fork.ask("make the marker").await.expect("the fork answers");

    assert_eq!(answer, "in words, then");
    assert!(!marker.exists(), "the command did not run");
    let asked = model.asked();
    assert_eq!(
        asked.len(),
        3,
        "the model was asked again after the refusal"
    );
    assert_eq!(
        asked[1].tools,
        ToolDefinition::bash(),
        "the tool is offered"
    );
    assert_eq!(
        asked[2].messages.last(),
        Some(&Message::Tool {
            tool_call_id: CallId::from("call_1"),
            content: vec![ContentPart::Text {
                text: "tools are disabled in this session; reply in text".to_owned()
            }],
            is_error: true,
            annotations: Vec::new(),
        })
    );
    let since = parent.since(before);
    let used = |event: &EventPayload| matches!(event, EventPayload::ModelSideRequest { .. });
    assert!(since.len() == 2 && since.iter().all(used), "{since:?}");
}
/// What makes a request the provider can serve from its cache is that it starts
/// the way the last one did, so the fork's is the session's own next request:
/// asked the words the session is sent next, the two are the same bytes.
#[tokio::test]
async fn the_fork_asks_what_the_session_asks_next() {
    let high = servo_agent_plugin_sdk::ReasoningEffort::parse("high").expect("a level");
    let model = Model::new([
        Play::Say("the first answer"),
        Play::Say("a side answer"),
        Play::Say("the second answer"),
    ]);
    let parent = tuned(
        &model,
        |set| {
            set.params
                .insert("temperature".to_owned(), serde_json::json!(0.25));
            set.reasoning = crate::config::ReasoningProfile {
                supported: vec![high.clone()],
                default: Some(high.clone()),
                caching: crate::config::CacheMode::Markers,
                ..Default::default()
            };
        },
        |_| {},
    );
    parent.say("first").await;

    let fork = parent.handle.ephemeral_fork().await.expect("a fork");
    fork.ask("and then?").await.expect("the fork answers");
    parent.say("and then?").await;

    let (asked, bodies) = (model.asked(), model.bodies());
    assert_eq!(asked.len(), 3);
    assert_eq!(asked[1], asked[2], "the same request");
    assert_eq!(bodies[1], bodies[2], "and so the same bytes");
    assert_eq!(asked[1].tools, ToolDefinition::bash());
    assert_eq!(
        asked[1].messages.len(),
        3,
        "the turn so far and the question"
    );
    assert!(asked[1].cache_markers);
    assert_eq!(asked[1].reasoning_effort, Some(high));
    assert_eq!(asked[1].params["temperature"], 0.25);
}

/// The tool says when a long command becomes a job, which depends on the session's
/// settings and commands. A fork has neither, and still says the same.
#[tokio::test]
async fn the_fork_offers_the_tool_as_the_session_words_it() {
    let model = Model::new([Play::Say("the first answer"), Play::Say("a side answer")]);
    let worded = ToolDefinition::bash_with_timeout(DefaultTimeout::Kills(45));
    let dir = tempfile::tempdir().expect("a scratch directory");
    let mut limits = ShellSettings::new(dir.path());
    limits.default_timeout_s = 45;
    let log = Arc::new(Log::default());
    let fanout = Fanout::new(
        Arc::clone(&log) as Arc<dyn EventSink>,
        Arc::new(DiscardEvents),
        FANOUT_CAPACITY,
        Vec::new(),
    );
    let session = Session::start(
        settings(dir.path()),
        prompt(),
        Arc::clone(&model) as Arc<dyn Provider>,
        Shell::new(Arc::new(LocalExecutor::new()), limits),
        Emitter::new(Arc::clone(&fanout) as Arc<dyn EventSink>),
    );
    let parent = driven(session, fanout, log, dir);
    parent.say("first").await;

    let fork = parent.handle.ephemeral_fork().await.expect("a fork");
    fork.ask("and then?").await.expect("the fork answers");

    let asked = model.asked();
    assert_eq!(asked[0].tools, worded);
    assert_eq!(asked[1].tools, worded);
}

/// A side question is a request like any other the session makes, so it speaks
/// the model's dialect and carries its knobs. The one it leaves out is a forced
/// tool call, which a copy that refuses every call could never answer.
#[tokio::test]
async fn a_fork_speaks_the_sessions_dialect_and_forces_no_tool_call() {
    let model = Model::new([Play::Say("the first answer"), Play::Say("a side answer")]);
    let parent = tuned(
        &model,
        |set| {
            set.reasoning.dialect.system_role = servo_agent_plugin_sdk::SystemRole::Developer;
            set.reasoning.request.insert("seed".to_owned(), 7.into());
            set.reasoning
                .request
                .insert("tool_choice".to_owned(), "required".into());
        },
        |_| {},
    );
    parent.say("first").await;

    let fork = parent.handle.ephemeral_fork().await.expect("a fork");
    fork.ask("and then?").await.expect("the fork answers");

    let asked = model.asked();
    assert_eq!(asked[0].params["tool_choice"], "required");
    assert_eq!(asked[1].dialect, asked[0].dialect);
    assert_eq!(
        asked[1].dialect.system_role,
        servo_agent_plugin_sdk::SystemRole::Developer
    );
    assert_eq!(asked[1].params["seed"], 7);
    assert!(
        !asked[1].params.contains_key("tool_choice"),
        "{:?}",
        asked[1].params
    );
}

/// Resolves every model it is asked for to the one model it was given, on a
/// profile that takes the levels `low` and `high`.
#[derive(Debug)]
struct Elsewhere(Arc<Model>);

impl crate::session::Providers for Elsewhere {
    fn resolve(&self, spec: &str) -> Result<crate::session::ResolvedProvider> {
        let (provider, model) = spec.split_once('/').expect("a test names provider/model");
        let level =
            |name: &str| servo_agent_plugin_sdk::ReasoningEffort::parse(name).expect("a level");
        Ok((
            Arc::clone(&self.0) as Arc<dyn Provider>,
            crate::session::ModelChoice {
                provider: provider.to_owned(),
                model: model.to_owned(),
                api: "chat_completions".to_owned(),
            },
            crate::config::ReasoningProfile {
                supported: vec![level("low"), level("high")],
                ..Default::default()
            },
        ))
    }
}

/// The model a person switched to is the one the fork asks, however long ago
/// the session was opened on another.
#[tokio::test]
async fn the_fork_asks_the_model_the_session_was_switched_to() {
    let original = Model::new([Play::Say("the first answer")]);
    let elsewhere = Model::new([Play::Say("from the other model")]);
    let parent = tuned(
        &original,
        |set| set.providers = Some(Arc::new(Elsewhere(Arc::clone(&elsewhere)))),
        |_| {},
    );
    parent.say("first").await;
    parent
        .handle
        .set_model("beta/other")
        .await
        .expect("a switch");

    let fork = parent.handle.ephemeral_fork().await.expect("a fork");
    let answer = fork.ask("which are you?").await.expect("the fork answers");

    assert_eq!(answer, "from the other model");
    assert_eq!(
        original.asked().len(),
        1,
        "the first model heard nothing more"
    );
    assert_eq!(fork.model(), "beta/other");
}

/// The effort a person chose after the session began is the one the fork asks
/// with, not the one it began on.
#[tokio::test]
async fn the_fork_asks_the_effort_the_session_was_changed_to() {
    let level = |name: &str| servo_agent_plugin_sdk::ReasoningEffort::parse(name).expect("a level");
    let model = Model::new([Play::Say("the first answer"), Play::Say("a side answer")]);
    let parent = tuned(
        &model,
        |set| {
            set.reasoning = crate::config::ReasoningProfile {
                supported: vec![level("low"), level("high")],
                ..Default::default()
            };
            set.reasoning_effort = Some(level("low"));
        },
        |_| {},
    );
    parent.say("first").await;
    parent
        .handle
        .set_reasoning(Some("high"))
        .await
        .expect("a level it takes");

    let fork = parent.handle.ephemeral_fork().await.expect("a fork");
    fork.ask("how hard?").await.expect("the fork answers");

    let asked = model.asked();
    assert_eq!(asked[0].reasoning_effort, Some(level("low")));
    assert_eq!(asked[1].reasoning_effort, Some(level("high")));
}

/// A session told to offer no tool stays that way in the request its fork
/// sends, or the two would not share the bytes a cache is read over.
#[tokio::test]
async fn a_fork_of_a_session_that_offers_no_tool_offers_none() {
    let model = Model::new([
        Play::Say("the first answer"),
        Play::Say("a side answer"),
        Play::Say("the second answer"),
    ]);
    let parent = tuned(&model, |_| {}, Session::disable_tools);
    parent.say("first").await;

    let fork = parent.handle.ephemeral_fork().await.expect("a fork");
    fork.ask("and then?").await.expect("the fork answers");
    parent.say("and then?").await;

    let asked = model.asked();
    assert!(asked[1].tools.is_empty());
    assert_eq!(asked[1], asked[2]);
}

/// Hides a secret wherever it is written, the way the host's boundary does.
struct Hides;

impl servo_agent_plugin_sdk::Redactor for Hides {
    fn id(&self) -> &str {
        "aside-test-redactor"
    }

    fn redact(&self, text: &str, _known: &[String]) -> servo_agent_plugin_sdk::Redaction {
        servo_agent_plugin_sdk::Redaction::new(
            text.replace("hunter2", "[redacted]"),
            text.matches("hunter2").count(),
        )
    }
}

/// A secret the person types into a side question crosses the same boundary a
/// message to the session does, before any model reads it.
#[tokio::test]
async fn a_secret_in_a_side_question_never_reaches_the_model() {
    let model = Model::new([Play::Say("the first answer"), Play::Say("noted")]);
    let parent = tuned(
        &model,
        |_| {},
        |session| {
            session.set_redaction(crate::plugins::RedactionBoundary::new(
                Some(Arc::new(Hides)),
                None,
            ));
        },
    );
    parent.say("first").await;

    let fork = parent.handle.ephemeral_fork().await.expect("a fork");
    fork.ask("the password is hunter2")
        .await
        .expect("the fork answers");

    let asked = model.asked();
    let sent = serde_json::to_string(&asked[1]).expect("a request serializes");
    assert!(!sent.contains("hunter2"), "{sent}");
    assert!(sent.contains("the password is [redacted]"), "{sent}");
}

/// Shows the model only what came last, standing in for a plugin's policy.
struct LastOnly;

impl servo_agent_plugin_sdk::ContextPolicy for LastOnly {
    fn id(&self) -> &str {
        "aside-test-last-only"
    }

    fn view(&self, snapshot: &servo_agent_plugin_sdk::SessionSnapshot) -> Vec<Message> {
        snapshot.messages.last().cloned().into_iter().collect()
    }
}

/// What the model is shown of the transcript is the session's policy's to
/// say, so the fork's request is shaped by it as the session's is.
#[tokio::test]
async fn the_fork_shows_the_model_what_the_sessions_context_policy_shows() {
    let model = Model::new([Play::Say("the first answer"), Play::Say("a side answer")]);
    let parent = tuned(
        &model,
        |_| {},
        |session| session.set_context_policy(Arc::new(LastOnly)),
    );
    parent.say("first").await;

    let fork = parent.handle.ephemeral_fork().await.expect("a fork");
    fork.ask("and then?").await.expect("the fork answers");

    let asked = model.asked();
    assert_eq!(
        asked[1].messages.len(),
        1,
        "the policy showed one message: {:?}",
        asked[1].messages
    );
}
/// The kinds of the events, in the order the log has them.
fn kinds(events: &[Event]) -> Vec<String> {
    events
        .iter()
        .map(|event| {
            serde_json::to_value(&event.payload).expect("a payload serializes")["type"]
                .as_str()
                .expect("every payload has a type")
                .to_owned()
        })
        .collect()
}

/// The model being slow is when a person asks a side question. The session is
/// busy, so the fork answers from what it has committed, and the turn that
/// was running finishes as though nobody had asked.
#[tokio::test]
async fn a_fork_made_while_a_turn_runs_leaves_the_turn_to_finish_untouched() {
    let gate = Arc::new(Notify::new());
    let model = Model::new([
        Play::SayAfter(Arc::clone(&gate), "the slow answer"),
        Play::Say("a side answer"),
    ]);
    let parent = parent(&model);
    let running = {
        let handle = Arc::clone(&parent.handle);
        tokio::spawn(async move { handle.ask("a slow question").await })
    };
    until("the model to be asked", || {
        model.streams.load(Ordering::SeqCst) == 1
    })
    .await;

    let fork = parent
        .handle
        .ephemeral_fork()
        .await
        .expect("a busy session can be forked");
    let answer = fork.ask("meanwhile?").await.expect("the fork answers");

    assert_eq!(answer, "a side answer");
    assert_eq!(
        model.asked()[1].messages.len(),
        2,
        "the question being answered, and the new one"
    );
    gate.notify_one();
    let finished = running.await.expect("the task joins");
    assert_eq!(finished.expect("the turn is answered"), "the slow answer");
    let kinds = kinds(&parent.fanout.committed());
    assert_eq!(
        kinds.iter().filter(|kind| *kind == "model.request").count(),
        1
    );
    assert_eq!(
        kinds.iter().filter(|kind| *kind == "user.message").count(),
        1
    );
    assert_eq!(kinds.last().map(String::as_str), Some("turn.finished"));
}

/// A call that is still running is not in the transcript the fork starts from,
/// nor is the reply that made it: a transcript that ends on a call with no
/// result is not one a provider takes. The command is left to finish.
#[tokio::test]
async fn a_call_still_running_is_left_out_of_the_fork_and_left_to_finish() {
    let scratch = tempfile::tempdir().expect("a scratch directory");
    let (started, gate) = (scratch.path().join("started"), scratch.path().join("gate"));
    let model = Model::new([
        Play::Call(format!(
            "touch {}; while [ ! -f {} ]; do sleep 0.02; done",
            started.display(),
            gate.display()
        )),
        Play::Say("a side answer"),
        Play::Say("the turn is over"),
    ]);
    let parent = parent(&model);
    let running = {
        let handle = Arc::clone(&parent.handle);
        tokio::spawn(async move { handle.ask("run it").await })
    };
    until("the command to start", || started.exists()).await;

    let fork = parent.handle.ephemeral_fork().await.expect("a fork");
    let answer = fork.ask("meanwhile?").await.expect("the fork answers");

    assert_eq!(answer, "a side answer");
    let sent = &model.asked()[1].messages;
    assert!(
        sent.iter()
            .all(|message| matches!(message, Message::User { .. })),
        "only the two questions: {sent:?}"
    );
    std::fs::write(&gate, b"").expect("the gate opens");
    let finished = running.await.expect("the task joins");
    assert_eq!(finished.expect("the turn is answered"), "the turn is over");
}

/// The caller of a side question holds the only handle on the fork inside its
/// future, so dropping the future is how it gives the question up: the request
/// to the provider is cancelled with it, and the session records what it may have cost.
#[tokio::test]
async fn dropping_the_question_cancels_the_forks_request() {
    let model = Model::new([Play::Say("the first answer"), Play::Silence]);
    let parent = parent(&model);
    parent.say("first").await;
    let before = parent.fanout.committed().len();
    let fork = parent.handle.ephemeral_fork().await.expect("a fork");

    let asking = async move { fork.ask("a long one").await };
    tokio::select! {
        outcome = asking => panic!("a silent model answered: {outcome:?}"),
        () = until("the fork's request to be sent", || {
            model.streams.load(Ordering::SeqCst) == 1
        }) => {}
    }

    until("the request to be dropped", || {
        model.streams.load(Ordering::SeqCst) == 0
    })
    .await;
    let token = model
        .tokens
        .lock()
        .expect("no test poisons the lock")
        .last()
        .cloned()
        .expect("the fork's request was sent");
    assert!(token.is_cancelled(), "the provider was told to stop");
    parent.has_one_estimate(before);
}

/// Nobody could count a question that goes on after the session it was asked in.
#[tokio::test]
async fn a_session_that_ends_cancels_a_question_and_records_it() {
    let model = Model::new([Play::Say("the first answer"), Play::Silence]);
    let parent = parent(&model);
    parent.say("first").await;
    let before = parent.fanout.committed().len();
    let fork = parent.handle.ephemeral_fork().await.expect("a fork");
    let asking = tokio::spawn(async move { fork.ask("a long one").await });
    until("the fork's request to be sent", || {
        model.streams.load(Ordering::SeqCst) == 1
    })
    .await;

    parent
        .closer
        .close(servo_agent_plugin_sdk::EndReason::Completed)
        .await
        .expect("the session closes");

    parent.has_one_estimate(before);
    let answer = tokio::time::timeout(Duration::from_secs(5), asking).await;
    let answer = answer.expect("it stops").expect("the task ends");
    assert!(answer.is_err(), "{answer:?}");
    assert_eq!(model.streams.load(Ordering::SeqCst), 0);
}

/// A fork is not a place to start more sessions from.
#[tokio::test]
async fn a_fork_cannot_start_a_child() {
    let model = Model::new([Play::Say("the first answer")]);
    let parent = parent(&model);
    parent.say("first").await;
    let fork = parent.handle.ephemeral_fork().await.expect("a fork");

    let refused = fork.spawn(ChildSpec::new("do it")).await.err();

    assert!(
        matches!(refused, Some(Error::Invalid(ref said)) if said == "an aside cannot start a child"),
        "{refused:?}"
    );
}
/// A session opened again from its log is forked from that log and what it has
/// added since, as one that never closed is.
#[tokio::test]
async fn a_session_opened_again_from_its_log_can_be_forked() {
    let model = Model::new([Play::Say("the first answer"), Play::Say("a side answer")]);
    let earlier = {
        let first = parent(&model);
        first.say("first").await;
        first.fanout.committed()
    };
    let dir = tempfile::tempdir().expect("a scratch directory");
    let log = Arc::new(Log::default());
    let fanout = Fanout::new(
        Arc::clone(&log) as Arc<dyn EventSink>,
        Arc::new(DiscardEvents),
        FANOUT_CAPACITY,
        earlier.clone(),
    );
    let session = Session::resume(
        settings(dir.path()),
        prompt(),
        Arc::clone(&model) as Arc<dyn Provider>,
        Shell::new(
            Arc::new(LocalExecutor::new()),
            ShellSettings::new(dir.path()),
        ),
        Emitter::new(Arc::clone(&fanout) as Arc<dyn EventSink>),
        &StoredLog::new(earlier),
        ResumeFindings::default(),
    );
    let resumed = driven(session, fanout, log, dir);

    let fork = resumed.handle.ephemeral_fork().await.expect("a fork");
    fork.ask("what did we say?")
        .await
        .expect("the fork answers");

    assert_eq!(
        model.asked()[1].messages.len(),
        3,
        "the turn from the log, and the question"
    );
}

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

/// Every file under `dir`, with what is in it.
fn files_under(dir: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
    let mut found = std::collections::BTreeMap::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(next) = pending.pop() {
        for entry in std::fs::read_dir(&next).expect("a readable directory") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                pending.push(path);
            } else {
                let bytes = std::fs::read(&path).expect("a readable file");
                found.insert(path, bytes);
            }
        }
    }
    found
}

/// A session over a real store, whose first turn had a picture attached, and
/// the store it opened: what a test needs to see which files are touched and
/// who still holds the directory.
async fn stored(model: &Arc<Model>) -> (Parent, Arc<crate::OpenSession>, tempfile::TempDir) {
    let home = tempfile::tempdir().expect("a scratch directory");
    let open = Arc::new(
        crate::store::SessionStore::at(home.path().join("sessions"))
            .create(crate::store::NewSession {
                cwd: "/work".to_owned(),
                model: "alpha".to_owned(),
                provider: "test".to_owned(),
                api: "chat_completions".to_owned(),
                servo_version: "0.0.0".to_owned(),
            })
            .expect("a stored session"),
    );
    let dir = tempfile::tempdir().expect("a scratch directory");
    let mut set = settings(dir.path());
    set.session_id = open.meta().id;
    set.blobs = Some(Arc::clone(&open) as Arc<dyn BlobStore>);
    let log = Arc::new(Log::default());
    let fanout = Fanout::new(
        open.append_only(),
        Arc::new(DiscardEvents),
        FANOUT_CAPACITY,
        Vec::new(),
    );
    let mut session = opened(model, set, &fanout, dir.path());
    session
        .send_with(
            "what is this?",
            vec![crate::Attachment::new("shot.png", PNG.to_vec())],
            &CancellationToken::new(),
        )
        .await
        .expect("the turn runs");
    (driven(session, fanout, log, dir), open, home)
}

/// The session's directory is its record. What a person attached is read from
/// it so the fork sees what the session saw, and nothing the fork produces,
/// its answer included, is written beside it. The log gets what it used.
#[tokio::test]
async fn a_fork_reads_the_sessions_files_and_writes_nothing_beside_them() {
    let model = Model::new([Play::Say("a picture"), Play::Say("a side answer")]);
    let (parent, open, _home) = stored(&model).await;
    let before = files_under(open.dir());
    assert!(before.len() > 2, "the session has files to be left alone");

    let fork = parent.handle.ephemeral_fork().await.expect("a fork");
    fork.ask("and its colors?").await.expect("the fork answers");

    let picture = blob_ref(&sha256_hex(PNG));
    assert_eq!(model.asked()[1].media.get(&picture), Some(PNG));
    let mut after = files_under(open.dir());
    let log = open.dir().join(servo_agent_plugin_sdk::EVENTS_FILE);
    let grown = after.insert(log.clone(), before[&log].clone());
    // What the session list reads is kept up with the log.
    let index = open.dir().join("meta.json");
    after.insert(index.clone(), before[&index].clone());
    assert_eq!(after, before);
    // What the question used is all that the log gets.
    let grown = grown.expect("a log");
    let new = grown.strip_prefix(&before[&log][..]).expect("a longer log");
    let new = String::from_utf8(new.to_vec()).expect("JSON");
    assert_eq!(new.lines().count(), 1, "{new}");
    assert!(new.contains(r#""type":"model.side_request""#), "{new}");
}

/// Whoever still holds a handle on a session that was closed must not hold its
/// directory with it: the session is resumed by opening the directory again,
/// and a directory still held is one that cannot be. That goes for the handle
/// the frontend kept and for a fork that outlives the session it was cut from.
#[tokio::test]
async fn a_closed_session_is_not_kept_open_by_its_handle_or_by_a_fork() {
    let model = Model::new([Play::Say("a picture")]);
    let (parent, open, _home) = stored(&model).await;
    let _fork = parent.handle.ephemeral_fork().await.expect("a fork");

    parent
        .closer
        .close(servo_agent_plugin_sdk::EndReason::Completed)
        .await
        .expect("the session closes");

    assert_eq!(
        Arc::strong_count(&open),
        1,
        "only this test still holds the directory, though a handle and a fork remain"
    );
}

/// A frontend may keep a handle past the close, and that must not be a way to
/// go on asking the model on behalf of a session that is over.
#[tokio::test]
async fn a_closed_session_cannot_be_forked() {
    let model = Model::new([Play::Say("hello")]);
    let parent = parent(&model);
    parent.say("first").await;
    parent
        .closer
        .close(servo_agent_plugin_sdk::EndReason::Completed)
        .await
        .expect("the session closes");

    let refused = parent
        .handle
        .ephemeral_fork()
        .await
        .map(|_| ())
        .expect_err("a session that is over has no copy");

    assert!(
        refused.to_string().contains("no longer running"),
        "{refused}"
    );
    assert_eq!(model.asked().len(), 1, "only the turn asked the model");
}

/// A command a person ran is a message the model reads, so a session that holds
/// nothing else still has something to ask about.
#[tokio::test]
async fn a_session_that_only_ran_a_command_for_a_person_can_be_forked() {
    let model = Model::new([Play::Say("it printed the word")]);
    let parent = parent(&model);
    parent
        .handle
        .run_shell("echo marmalade")
        .await
        .expect("the command starts");
    until("the command to finish", || {
        parent
            .fanout
            .committed()
            .iter()
            .any(|event| matches!(event.payload, EventPayload::ShellFinished { .. }))
    })
    .await;

    let fork = parent
        .handle
        .ephemeral_fork()
        .await
        .expect("the command's result is a conversation");
    let answer = fork.ask("what did that print?").await.expect("answered");

    assert_eq!(answer, "it printed the word");
    let asked = model.asked();
    assert!(
        asked[0]
            .messages
            .iter()
            .any(|message| message.text().contains("marmalade")),
        "{:?}",
        asked[0].messages
    );
}

/// Whatever reads the fork back reads the fork's own id, not the one of the
/// session it was cut from.
#[tokio::test]
async fn the_record_of_a_fork_names_the_fork() {
    let model = Model::new([Play::Say("hello")]);
    let parent = parent(&model);
    parent.say("first").await;
    let fork = parent.handle.ephemeral_fork().await.expect("a fork");

    let held = fork.snapshot().await.expect("the fork's record");

    assert_eq!(
        held.session.expect("a created session").session_id,
        fork.id()
    );
}

/// The fork is a session whose conversation is the one it was cut from and then
/// its own question and answer, which is what a caller reading it sees.
#[tokio::test]
async fn the_fork_holds_the_conversation_it_was_cut_from_and_its_own_exchange() {
    let model = Model::new([Play::Say("the first answer"), Play::Say("a side answer")]);
    let parent = parent(&model);
    parent.say("first").await;
    let fork = parent.handle.ephemeral_fork().await.expect("a fork");
    fork.ask("and then?").await.expect("the fork answers");

    let held = fork.snapshot().await.expect("the fork's record");

    let said: Vec<String> = held.messages.iter().map(Message::text).collect();
    assert_eq!(
        said,
        ["first", "the first answer", "and then?", "a side answer"]
    );
}
/// Counts the requests it is asked to look at.
struct Counts(Arc<AtomicUsize>);

#[async_trait]
impl servo_agent_plugin_sdk::ModelRequestHook for Counts {
    async fn call(
        &self,
        _: servo_agent_plugin_sdk::ModelRequestInput,
        _ctx: &servo_agent_plugin_sdk::SessionCtx,
    ) -> Result<servo_agent_plugin_sdk::ModelRequestAnswer> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(servo_agent_plugin_sdk::ModelRequestAnswer::unchanged())
    }
}

/// A plugin's hook is the session's, to run on the turns it takes. A side
/// question is not one of them, and a hook that logs, counts or caps requests
/// would otherwise be told about a request the session never made.
#[tokio::test]
async fn the_fork_runs_none_of_the_sessions_hooks() {
    let seen = Arc::new(AtomicUsize::new(0));
    let model = Model::new([Play::Say("the first answer"), Play::Say("a side answer")]);
    let parent = tuned(
        &model,
        |set| {
            set.hooks = vec![servo_agent_plugin_sdk::RegisteredHook::model_request(
                "counter",
                Arc::new(Counts(Arc::clone(&seen))),
            )];
        },
        |_| {},
    );
    parent.say("first").await;
    assert_eq!(seen.load(Ordering::SeqCst), 1, "the session's own request");

    let fork = parent.handle.ephemeral_fork().await.expect("a fork");
    fork.ask("and then?").await.expect("the fork answers");

    assert_eq!(
        seen.load(Ordering::SeqCst),
        1,
        "the fork's request was not shown to it"
    );
}

/// What the fork says as it says it, and that it was cut off, are read from the
/// fork's own stream: the answer a caller is handed is the text, with nothing
/// in it to say the model ran out of room.
#[tokio::test]
async fn a_fork_cut_off_by_the_output_limit_answers_with_what_it_said_and_says_so() {
    let model = Model::new([Play::Say("the first answer"), Play::Cut("half an ans")]);
    let parent = parent(&model);
    parent.say("first").await;
    let fork = parent.handle.ephemeral_fork().await.expect("a fork");
    let mut watching = fork.subscribe(None).await.expect("the fork's own stream");

    let answer = fork.ask("tell me everything").await.expect("answered");

    assert_eq!(answer, "half an ans");
    let mut heard = Vec::new();
    while let Ok(Some(item)) =
        tokio::time::timeout(Duration::from_millis(50), watching.next()).await
    {
        if let servo_agent_plugin_sdk::StreamItem::Event { event, .. } = item {
            heard.push(*event);
        }
    }
    let kinds = kinds(&heard);
    assert!(kinds.contains(&"model.delta".to_owned()), "{kinds:?}");
    let warned = heard.iter().any(
        |event| matches!(&event.payload, EventPayload::Warning { code, .. } if code == "truncated"),
    );
    assert!(warned, "{kinds:?}");
}

/// A model that says nothing has answered with nothing: the turn completed, and
/// the caller is handed the empty text rather than an error it did not earn.
#[tokio::test]
async fn a_fork_whose_model_says_nothing_answers_with_nothing() {
    let model = Model::new([Play::Say("the first answer"), Play::Say("")]);
    let parent = parent(&model);
    parent.say("first").await;
    let fork = parent.handle.ephemeral_fork().await.expect("a fork");

    let answer = fork.ask("well?").await;

    assert_eq!(answer.expect("a completed turn"), "");
}
/// The fork has no way to resolve another model, so a switch is refused rather
/// than quietly changing what it is a copy of.
#[tokio::test]
async fn a_fork_cannot_be_switched_to_another_model() {
    let original = Model::new([Play::Say("the first answer")]);
    let elsewhere = Model::new([]);
    let parent = tuned(
        &original,
        |set| set.providers = Some(Arc::new(Elsewhere(Arc::clone(&elsewhere)))),
        |_| {},
    );
    parent.say("first").await;
    let fork = parent.handle.ephemeral_fork().await.expect("a fork");

    let refused = fork.set_model("beta/other").await.err();

    assert!(
        refused.is_some(),
        "the fork stays on the model it was cut on"
    );
    assert_eq!(fork.model(), "test/alpha");
}
/// The shell a fork carries has nowhere to run anything, so a call that somehow
/// got past the refusal would still start no process.
#[tokio::test]
async fn the_shell_a_fork_carries_starts_no_process() {
    let dir = tempfile::tempdir().expect("a scratch directory");
    let marker = dir.path().join("ran");
    let shell = Shell::with_env(
        Arc::new(Inert),
        ShellSettings::new(dir.path()),
        Vec::<(String, String)>::new(),
    );

    let outcome = shell
        .run(
            crate::ShellCall::new("call_1", &format!("touch {}", marker.display())),
            &CancellationToken::new(),
        )
        .await;

    assert!(outcome.is_err(), "{outcome:?}");
    assert!(!marker.exists());
    assert_eq!(shell.posture().executor, "aside");
}
/// A turn a person interrupted answered the calls it had started with a result
/// that says so, and the reply that made them stays: the fork starts from a
/// transcript every call of which has its result.
#[tokio::test]
async fn a_session_whose_turn_was_interrupted_is_forked_with_the_results_it_wrote() {
    let scratch = tempfile::tempdir().expect("a scratch directory");
    let started = scratch.path().join("started");
    let model = Model::new([
        Play::Call(format!("touch {}; sleep 30", started.display())),
        Play::Say("a side answer"),
    ]);
    let parent = parent(&model);
    let running = {
        let handle = Arc::clone(&parent.handle);
        tokio::spawn(async move { handle.ask("run it").await })
    };
    until("the command to start", || started.exists()).await;
    parent.handle.interrupt().await.expect("an interrupt");
    running.await.expect("the task joins").ok();

    let fork = parent.handle.ephemeral_fork().await.expect("a fork");
    fork.ask("what happened?").await.expect("the fork answers");

    let roles: Vec<&str> = model.asked()[1]
        .messages
        .iter()
        .map(|message| match message {
            Message::User { .. } => "user",
            Message::Developer { .. } => "developer",
            Message::Assistant { .. } => "assistant",
            Message::Tool { .. } => "tool",
            _ => panic!("unexpected message"),
        })
        .collect();
    assert_eq!(roles, ["user", "assistant", "tool", "user"]);
}
