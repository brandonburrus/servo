//! A copy of a session that lives in memory for one side question.
//!
//! The session being copied cannot be asked for it while a turn runs, because the
//! turn owns it, so everything the copy needs of the session is published into a
//! cell the handle reads, and the log it is built from is the one the fanout has
//! already kept. Nothing the copy does is written anywhere the original reads.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError, Weak};

use async_trait::async_trait;
use servo_agent_sdk::{
    BlobRef, ContextPolicy, Error, Event, EventPayload, ExecChild, Executor, ExecutorInfo,
    Provider, Result, SessionHandle, SpawnSpec,
};

use crate::actor::start;
use crate::child::{ChildHost, ChildRequest, Children, CurrentSession, Hosting};
use crate::events::{DiscardEvents, Emitter, EventSink, FANOUT_CAPACITY, Fanout};
use crate::fork::settled;
use crate::hash::sha256_hex;
use crate::id::new_session_id;
use crate::plugins::RedactionBoundary;
use crate::prompt::Prompt;
use crate::recover::StoredLog;
use crate::session::{BlobStore, ResumeFindings, Session, SessionSettings, blob_ref};
use crate::shell::{Shell, ShellSettings};

/// What a session publishes so that a copy of it can be made while it is busy.
///
/// The session owns its state for as long as a turn runs, and the handle a
/// frontend holds has no way into it. The session therefore writes what a copy is
/// built from here whenever that changes, the way it does for the model and the
/// reasoning effort, and the handle reads it.
#[derive(Clone, Default)]
pub(crate) struct AsideSeed(Arc<Mutex<Option<Seed>>>);

/// The parts of a session a copy of it asks the model with.
#[derive(Clone)]
pub(crate) struct Seed {
    /// The session's settings without its store, its wiring, or what hooks it.
    pub(crate) settings: SessionSettings,
    /// The session's store, held weakly. The cell lives as long as any handle on
    /// the session, which a frontend may keep after the session closed, and the
    /// store is what holds the session's directory open: a strong reference here
    /// would stop the session being resumed for as long as the handle is kept.
    pub(crate) blobs: Option<Weak<dyn BlobStore>>,
    pub(crate) prompt: Prompt,
    pub(crate) provider: Arc<dyn Provider>,
    /// What the model is shown of the transcript.
    pub(crate) context_policy: Arc<dyn ContextPolicy>,
    /// What is kept from the model, and so from a side question's words too.
    pub(crate) redaction: RedactionBoundary,
    /// Whether the session offers the model no tool at all.
    pub(crate) tools_disabled: bool,
}

impl AsideSeed {
    pub(crate) fn publish(&self, seed: Seed) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(seed);
    }

    pub(crate) fn get(&self) -> Option<Seed> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// A session of its own, in memory, holding what `committed` says the session
    /// this seed belongs to had said by the time it was last settled.
    pub(crate) fn fork(&self, committed: &[Event]) -> Result<Arc<dyn SessionHandle>> {
        let seed = self
            .get()
            .ok_or_else(|| Error::Invalid("this session cannot be forked".to_owned()))?;
        let kept = &committed[..settled(committed)];
        // A name is not a transcript: with no message in it the copy would ask the
        // model a question with nothing behind it, which is what sending is for. A
        // command a person ran is a message too once it has finished.
        if !kept.iter().any(|event| {
            matches!(
                event.payload,
                EventPayload::UserMessage { .. }
                    | EventPayload::DeveloperMessage { .. }
                    | EventPayload::ShellFinished { .. }
            )
        }) {
            return Err(Error::Invalid(
                "there is nothing to fork yet: send it as a message instead".to_owned(),
            ));
        }
        let original = seed
            .blobs
            .map(|store| {
                store
                    .upgrade()
                    .ok_or_else(|| Error::Other("the session is no longer running".to_owned()))
            })
            .transpose()?;
        let mut settings = seed.settings;
        let id = new_session_id();
        settings.session_id = id.clone();
        // The record the copy starts from names the session it was cut from, and
        // whoever reads the copy back has to find the copy's own id there.
        let mut kept = kept.to_vec();
        if let Some(EventPayload::SessionCreated { session_id, .. }) = kept
            .iter_mut()
            .map(|event| &mut event.payload)
            .find(|payload| matches!(payload, EventPayload::SessionCreated { .. }))
        {
            *session_id = id.clone();
        }
        settings.blobs = original
            .as_ref()
            .map(|original| Arc::new(OverlayBlobs::over(original)) as Arc<dyn BlobStore>);
        let (cwd, depth) = (settings.cwd.clone(), settings.depth);
        // Its own fanout over sinks that keep nothing: the copy's events are for
        // whoever holds its handle, and reach no log, no telemetry and no one who
        // is watching the session it was cut from. It starts from the events the
        // copy was cut at, as a resumed session's does, so what the handle reads
        // back is the whole conversation and not only the side question.
        let fanout = Fanout::new(
            Arc::new(DiscardEvents),
            Arc::new(DiscardEvents),
            FANOUT_CAPACITY,
            kept.clone(),
        );
        let emitter = Emitter::new(Arc::clone(&fanout) as Arc<dyn EventSink>);
        let shell = Shell::with_env(
            Arc::new(Inert),
            ShellSettings::new(&cwd),
            Vec::<(String, String)>::new(),
        );
        let mut session = Session::resume(
            settings,
            seed.prompt,
            seed.provider,
            shell,
            emitter,
            &StoredLog::from_slice(&kept),
            ResumeFindings::default(),
        );
        session.set_redaction(seed.redaction);
        session.set_context_policy(seed.context_policy);
        if seed.tools_disabled {
            session.disable_tools();
        }
        session.refuse_tools();
        let hosting = Hosting::new(id, depth, cwd)
            .with_model(session.shared_model())
            .with_reasoning(session.shared_reasoning())
            .with_identity(session.identity());
        let hosted = CurrentSession::handle(
            hosting,
            Arc::new(NoChildren),
            session.emitter().clone(),
            Children::new(),
        );
        Ok(start(session, hosted, Children::new(), fanout).session)
    }
}

/// The executor of a session that refuses every call, which nothing reaches.
struct Inert;

impl Executor for Inert {
    fn id(&self) -> &str {
        "aside"
    }

    fn info(&self) -> ExecutorInfo {
        ExecutorInfo::new(true, "an aside runs no command")
    }

    fn spawn(&self, _spec: SpawnSpec) -> Result<Box<dyn ExecChild>> {
        Err(Error::Process("an aside runs no command".to_owned()))
    }
}

/// The host of a session that starts no child.
struct NoChildren;

#[async_trait]
impl ChildHost for NoChildren {
    async fn build(self: Arc<Self>, _request: ChildRequest<'_>) -> Result<Session> {
        Err(Error::Invalid("an aside cannot start a child".to_owned()))
    }
}

/// The blobs of a session, which a copy of it reads and does not write to.
///
/// What the original holds, such as a file a person attached or a message it
/// stored, is read from its store, so the copy sees the same transcript. What the
/// copy writes, such as the parsed reply of its own answer, stays here and goes
/// with it: the original's directory is the original's record, and a blob a side
/// question added to it would be one no log of the original cites.
///
/// The original is held weakly, for the reason the seed holds it so: a copy that
/// outlives its session must not keep the session's directory open.
#[derive(Debug)]
pub(crate) struct OverlayBlobs {
    parent: Weak<dyn BlobStore>,
    written: Mutex<HashMap<BlobRef, Vec<u8>>>,
}

impl OverlayBlobs {
    pub(crate) fn over(parent: &Arc<dyn BlobStore>) -> Self {
        Self {
            parent: Arc::downgrade(parent),
            written: Mutex::new(HashMap::new()),
        }
    }
}

impl BlobStore for OverlayBlobs {
    fn write(&self, bytes: &[u8]) -> Result<BlobRef> {
        let blob = blob_ref(&sha256_hex(bytes));
        self.written
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(blob.clone())
            .or_insert_with(|| bytes.to_vec());
        Ok(blob)
    }

    fn read(&self, blob: &BlobRef) -> Result<Vec<u8>> {
        let written = self
            .written
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(blob)
            .cloned();
        match written {
            Some(bytes) => Ok(bytes),
            None => self
                .parent
                .upgrade()
                .ok_or_else(|| {
                    Error::Other(format!(
                        "{blob} is held by a session that is no longer running"
                    ))
                })?
                .read(blob),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use async_trait::async_trait;
    use futures::StreamExt;
    use futures::stream::BoxStream;
    use servo_agent_sdk::{
        CallId, ChildSpec, Event, FinishReason, ModelDelta, ModelRequest, PromptEnv, Provider,
        SessionHandle, ToolDefinition, Usage, WireRequest,
    };
    use servo_agent_sdk::{Error, Message};
    use tokio::sync::Notify;
    use tokio_util::sync::CancellationToken;

    use super::*;
    use crate::child::{Children, CurrentSession, Hosting};
    use crate::events::{DiscardEvents, Emitter, EventSink, FANOUT_CAPACITY, Fanout};
    use crate::session::{Session, SessionSettings};
    use crate::{LocalExecutor, RetryPolicy, SYSTEM_PROMPT_WARN_LIMIT, Shell, ShellSettings};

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
            ModelDelta::Text {
                text: text.to_owned(),
            },
            finishing(FinishReason::STOP),
        ]
    }

    fn cut_off(text: &str) -> Vec<ModelDelta> {
        vec![
            ModelDelta::Text {
                text: text.to_owned(),
            },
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
    ) -> BoxStream<'static, servo_agent_sdk::Result<ModelDelta>> {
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

        fn encode(&self, request: &ModelRequest) -> servo_agent_sdk::Result<WireRequest> {
            let body = serde_json::to_vec(request).expect("a request serializes");
            self.asked
                .lock()
                .expect("no test poisons the lock")
                .push(request.clone());
            self.bodies
                .lock()
                .expect("no test poisons the lock")
                .push(body.clone());
            Ok(WireRequest { body })
        }

        fn encoder_version(&self) -> u32 {
            1
        }

        async fn send(
            &self,
            _wire: WireRequest,
            cancel: CancellationToken,
        ) -> servo_agent_sdk::Result<BoxStream<'static, servo_agent_sdk::Result<ModelDelta>>>
        {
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
                Play::Say(text) => {
                    Box::pin(futures::stream::iter(saying(text).into_iter().map(Ok)))
                }
                Play::Call(command) => {
                    Box::pin(futures::stream::iter(calling(&command).into_iter().map(Ok)))
                }
                Play::SayAfter(gate, text) => held(alive, gate, saying(text)),
                Play::Silence => held(alive, Arc::new(Notify::new()), Vec::new()),
                Play::Cut(text) => {
                    Box::pin(futures::stream::iter(cut_off(text).into_iter().map(Ok)))
                }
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

        async fn say(&self, input: &str) -> String {
            self.handle.ask(input).await.expect("the turn is answered")
        }
    }

    fn prompt() -> crate::prompt::Prompt {
        crate::prompt::render(
            &PromptEnv::new("linux", "x86_64", ".", "2026-12-09"),
            &servo_agent_sdk::Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        )
    }

    fn settings(cwd: &Path) -> SessionSettings {
        SessionSettings {
            session_id: "sess_parent".into(),
            parent_id: None,
            depth: 0,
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
    fn opened(
        model: &Arc<Model>,
        set: SessionSettings,
        fanout: &Arc<Fanout>,
        cwd: &Path,
    ) -> Session {
        Session::start(
            set,
            prompt(),
            Arc::clone(model) as Arc<dyn Provider>,
            Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(cwd)),
            Emitter::new(Arc::clone(fanout) as Arc<dyn EventSink>),
        )
    }

    /// `session`, handed to the task that drives it the way a frontend's is.
    fn driven(
        session: Session,
        fanout: Arc<Fanout>,
        log: Arc<Log>,
        dir: tempfile::TempDir,
    ) -> Parent {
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

    /// A fork answers from the transcript the session had, and what it does is
    /// nobody else's business: the session's record is the same bytes before and
    /// after, and nothing was handed to a subscriber of it.
    #[tokio::test]
    async fn a_fork_answers_and_leaves_the_session_it_was_cut_from_as_it_was() {
        let model = Model::new([Play::Say("the first answer"), Play::Say("a side answer")]);
        let parent = parent(&model);
        parent.say("first").await;
        let before = parent.record();
        let mut watching = parent.handle.subscribe(None).await.expect("a stream");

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
        assert_eq!(parent.record(), before, "the record is untouched");
        let heard = tokio::time::timeout(Duration::from_millis(50), watching.next()).await;
        assert!(heard.is_err(), "nothing reached the session's subscribers");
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
            crate::session::identity_of(&settings(dir.path()), &sha256_hex(b"prompt")),
        );

        let refused = session.aside_seed().fork(&[named]).err();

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
        let before = parent.record();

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
                content: "tools are disabled in this session; reply in text".to_owned(),
            })
        );
        assert_eq!(parent.record(), before, "the session never saw the call");
    }
    /// What makes a request the provider can serve from its cache is that it starts
    /// the way the last one did, so the fork's is the session's own next request:
    /// asked the words the session is sent next, the two are the same bytes.
    #[tokio::test]
    async fn the_fork_asks_what_the_session_asks_next() {
        let high = servo_agent_sdk::ReasoningEffort::parse("high").expect("a level");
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
    /// A side question is a request like any other the session makes, so it speaks
    /// the model's dialect and carries its knobs. The one it leaves out is a forced
    /// tool call, which a copy that refuses every call could never answer.
    #[tokio::test]
    async fn a_fork_speaks_the_sessions_dialect_and_forces_no_tool_call() {
        let model = Model::new([Play::Say("the first answer"), Play::Say("a side answer")]);
        let parent = tuned(
            &model,
            |set| {
                set.reasoning.dialect.system_role = servo_agent_sdk::SystemRole::Developer;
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
            servo_agent_sdk::SystemRole::Developer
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
                |name: &str| servo_agent_sdk::ReasoningEffort::parse(name).expect("a level");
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
        let level = |name: &str| servo_agent_sdk::ReasoningEffort::parse(name).expect("a level");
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

    impl servo_agent_sdk::Redactor for Hides {
        fn id(&self) -> &str {
            "aside-test-redactor"
        }

        fn redact(&self, text: &str, _known: &[String]) -> servo_agent_sdk::Redaction {
            servo_agent_sdk::Redaction {
                text: text.replace("hunter2", "[redacted]"),
                count: text.matches("hunter2").count(),
            }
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

    impl servo_agent_sdk::ContextPolicy for LastOnly {
        fn id(&self) -> &str {
            "aside-test-last-only"
        }

        fn view(&self, snapshot: &servo_agent_sdk::SessionSnapshot) -> Vec<Message> {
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
    /// to the provider is cancelled with it, and the session is none the wiser.
    #[tokio::test]
    async fn dropping_the_question_cancels_the_forks_request() {
        let model = Model::new([Play::Say("the first answer"), Play::Silence]);
        let parent = parent(&model);
        parent.say("first").await;
        let before = parent.record();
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
        assert_eq!(parent.record(), before);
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
    /// its answer included, is written beside it.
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
        assert_eq!(files_under(open.dir()), before);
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
            .close(servo_agent_sdk::EndReason::Completed)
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
            .close(servo_agent_sdk::EndReason::Completed)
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
    impl servo_agent_sdk::Hook for Counts {
        fn point(&self) -> servo_agent_sdk::HookPoint {
            servo_agent_sdk::HookPoint::ModelRequest
        }

        async fn call(
            &self,
            _event: &mut servo_agent_sdk::HookEvent<'_>,
            _ctx: &servo_agent_sdk::SessionCtx,
        ) -> Result<servo_agent_sdk::HookOutcome> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(servo_agent_sdk::HookOutcome::Continue)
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
                set.hooks = vec![servo_agent_sdk::RegisteredHook::new(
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
            if let servo_agent_sdk::StreamItem::Event { event, .. } = item {
                heard.push(*event);
            }
        }
        let kinds = kinds(&heard);
        assert!(kinds.contains(&"model.delta".to_owned()), "{kinds:?}");
        let warned = heard.iter().any(|event| {
            matches!(&event.payload, EventPayload::Warning { code, .. } if code == "truncated")
        });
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
                crate::ShellCall {
                    call_id: "call_1",
                    command: &format!("touch {}", marker.display()),
                    dir: None,
                    timeout_s: None,
                    grant: None,
                },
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
            })
            .collect();
        assert_eq!(roles, ["user", "assistant", "tool", "user"]);
    }
}
