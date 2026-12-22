//! Handles on a session: the one a command runs inside, and the ones it starts.
//!
//! A command is invoked from inside a turn, so the session that hosts it cannot
//! answer another turn while it waits for that command: the handle it is given says
//! so instead of deadlocking. A child is a session of its own, so its handle can be
//! asked for a turn, and every turn it runs is serialized by the task that owns it.
//! Dropping the handle ends the child, which is what fires its `session.end` hooks;
//! so does the process ending, which is why `Children` outlives every handle.

use std::fmt::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use std::panic::AssertUnwindSafe;

use async_trait::async_trait;
use futures::FutureExt;
use servo_agent_sdk::{
    BackgroundProcesses, ChildSpec, CommandFilter, EndReason, Error, EventStream, ModelInfo,
    ReasoningInfo, ReplyEnd, Result, SessionDriver, SessionError, SessionHandle, SessionOps,
    SessionRef, Spawned, TurnOutcome, WakeTrigger,
};
use servo_agent_sdk::{
    ChildKind, ChildSpawnSpec, CommittedPayload, ContextEdit, ContextInfo, Message, MsgId,
    SessionId, SessionSnapshot, TranscriptEntry, TurnId, TurnReason,
};
use tokio::sync::{Notify, mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::events::Emitter;
use crate::plugins::RedactionBoundary;
use crate::session::{Identity, Session};
use crate::title::chosen_title;

/// What a host needs to know to build a session for a plugin.
#[derive(Debug)]
pub struct ChildRequest<'a> {
    /// The session that started it.
    pub parent: SessionId,
    /// The directory `parent` runs in, which is what a child defaults to and what
    /// a relative `spec.cwd` is relative to.
    pub parent_cwd: &'a Path,
    /// The depth the child sits at: one below the session that started it.
    pub depth: u8,
    /// The commands `parent` hosts. A child's filter narrows this set; it can never
    /// hand the child a command the session that started it does not have.
    pub parent_commands: &'a [String],
    /// The model `parent` resolved to, as `provider/model`. A child that names no
    /// model of its own asks the same endpoint its parent asked.
    pub parent_model: &'a str,
    /// The parent's redaction boundary, carrying the values it has already
    /// seeded or resolved. The child inherits these before storing its prompt,
    /// so it scrubs a parent credential without reading the keychain again.
    pub parent_redaction: &'a RedactionBoundary,
    /// What the plugin asked for.
    pub spec: &'a ChildSpec,
}

/// Builds the session a plugin asked for.
///
/// The host does the parts a session needs and the registry cannot do: its own
/// store directory, its prompt with the index `spec.commands` allows, its command
/// socket, and a provider. It is a trait because those are composition-root
/// decisions, and `servo-agent-core` has none.
#[async_trait]
pub trait ChildHost: Send + Sync {
    /// Build the session `request` describes, ready for its first turn.
    ///
    /// The child's id is the one the store minted for it. Failing here is the
    /// plugin's error to see; nothing was logged. The receiver is an `Arc<Self>`
    /// so that a host which hosts commands can hand the child's commands a host
    /// of their own, which is how a grandchild is built.
    async fn build(self: Arc<Self>, request: ChildRequest<'_>) -> Result<Session>;
}

/// A child's driver, and the token that cuts short the turn it is running.
struct Running {
    driver: JoinHandle<Option<Error>>,
    /// Cancelled by [`Children::shutdown`] so a turn waiting on its provider ends
    /// with the process rather than holding it open.
    interrupt: CancellationToken,
}

/// The child sessions this process started, so they can be ended before it exits.
///
/// A child's driver task ends the session when the last handle on it drops, which
/// fires its `session.end` hooks. A process that exits first never gets there, so
/// the frontend holds one of these and shuts the children down on its way out.
/// Cloned into every handle that can start a child, at any depth.
#[derive(Clone)]
pub struct Children {
    started: Arc<Mutex<Vec<Running>>>,
    /// Tells a driver to stop between turns, whatever handles it still has.
    stopping: watch::Sender<bool>,
    /// How many children are being built right now. A build registers a driver
    /// when it is done, and a shutdown that returned before that would leave the
    /// driver running with nobody waiting for its teardown.
    building: Arc<AtomicUsize>,
    /// Told when a build finishes, so a shutdown waiting on one stops waiting.
    built: Arc<Notify>,
    /// The runtime a child's driver belongs on: the one this registry was made
    /// on, which is the session's.
    ///
    /// A command runs on the invocation runtime, because a plugin that blocks its
    /// thread would otherwise stop the session's own close being polled. A child
    /// started from one would then leave its driver there, where the blocking
    /// command that started it holds a worker and the parent's shutdown waits on a
    /// driver nothing is driving. The registry is made before any command runs, on
    /// the runtime the frontend owns, so that is where a driver goes back to.
    ///
    /// Absent only where no runtime was current to record, which is a test that
    /// never starts one: the ambient spawn is then the only choice, and it fails
    /// the same way it would have without this.
    driver: Option<tokio::runtime::Handle>,
}

impl fmt::Debug for Children {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Children").finish_non_exhaustive()
    }
}

impl Default for Children {
    fn default() -> Self {
        Self::new()
    }
}

impl Children {
    /// A registry with no children in it yet.
    #[must_use]
    pub fn new() -> Self {
        let (stopping, _) = watch::channel(false);
        Self {
            started: Arc::new(Mutex::new(Vec::new())),
            stopping,
            building: Arc::new(AtomicUsize::new(0)),
            built: Arc::new(Notify::new()),
            driver: tokio::runtime::Handle::try_current().ok(),
        }
    }

    /// Spawn a task that belongs to the session rather than to whoever asked.
    ///
    /// See [`Children::driver`]. The future is driven where the registry was made,
    /// so a child a blocking command started is not hosted by that command's
    /// runtime.
    pub(crate) fn spawn_driver<F>(&self, future: F) -> JoinHandle<F::Output>
    where
        F: std::future::Future + Send + 'static,
        F::Output: Send + 'static,
    {
        match &self.driver {
            Some(runtime) => runtime.spawn(future),
            None => tokio::spawn(future),
        }
    }

    /// Where a task that belongs to this process's sessions has to be spawned.
    ///
    /// See [`Children::driver`]. A build that starts something of its own -- a
    /// child's dispatcher, say -- asks here rather than letting the ambient
    /// runtime decide, because the ambient one while a command runs is the
    /// invocation's.
    #[must_use]
    pub fn runtime(&self) -> Option<tokio::runtime::Handle> {
        self.driver.clone()
    }

    /// End every child this process started, and wait for each to finish.
    ///
    /// Between turns, so a turn in flight is not cut in half: what the child was
    /// asked is answered before its session ends. A handle a plugin still holds is
    /// left holding a child that is over, which is what exiting means.
    /// A child whose own teardown could not be recorded says so here: its log is
    /// short and only the frontend can report it, because the plugin that started
    /// it already had its answer.
    ///
    /// A turn in flight is cut short rather than waited for: a child waiting on a
    /// provider that never answers would hold the process open past its own end.
    pub async fn shutdown(&self) -> Option<Error> {
        self.stopping.send_replace(true);
        let mut failure = None;
        loop {
            // Read before the list, not after. A build registers its driver and
            // then decrements, so a build counted here is one whose driver the take
            // below is about to see; a count of zero means no build is between the
            // two, and the one that would have raced is refused by `begin_build`
            // before it registers anything. The other order read a list that could
            // miss a driver pushed between the take and the count.
            let building = self.building.load(Ordering::SeqCst);
            let drivers: Vec<Running> = {
                let mut started = self.started.lock().unwrap_or_else(|e| e.into_inner());
                std::mem::take(&mut *started)
            };
            // Every one of them before any is awaited: the driver that is running a
            // turn only ends once its token is cancelled, so cancelling them one at
            // a time would leave the others running for as long as the first takes.
            for running in &drivers {
                running.interrupt.cancel();
            }
            if drivers.is_empty() {
                if building == 0 {
                    break;
                }
                // A child still being built registers its driver after this loop
                // saw an empty list, so it is waited for rather than left running.
                self.built.notified().await;
                continue;
            }
            for running in drivers {
                match running.driver.await {
                    Ok(Some(error)) => {
                        failure.get_or_insert(error);
                    }
                    Ok(None) => {}
                    Err(error) => {
                        failure.get_or_insert(Error::Other(format!(
                            "a child session driver ended unexpectedly: {error}"
                        )));
                    }
                }
            }
        }
        failure
    }

    /// Watch a driver until it ends, so a child a driver started while shutting
    /// down is waited for too.
    fn started(&self, driver: JoinHandle<Option<Error>>, interrupt: CancellationToken) {
        self.started
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(Running { driver, interrupt });
    }

    /// Begin building a child. A shutdown that started first is a refusal, and one
    /// that starts after this returns waits for the driver it registers.
    fn begin_build(&self) -> Result<Building> {
        self.building.fetch_add(1, Ordering::SeqCst);
        let building = Building {
            children: self.clone(),
        };
        if *self.stopping.borrow() {
            return Err(Error::Other(
                "the process is shutting down, so it cannot start a child".to_owned(),
            ));
        }
        Ok(building)
    }

    fn is_stopping(&self) -> bool {
        *self.stopping.borrow()
    }
}

/// A child being built, which a shutdown waits for.
struct Building {
    children: Children,
}

impl Drop for Building {
    fn drop(&mut self) {
        self.children.building.fetch_sub(1, Ordering::SeqCst);
        // `notify_one` leaves a permit behind, so a shutdown that looks after this
        // drops does not wait for the next build to finish.
        self.children.built.notify_one();
    }
}

/// The model a session asks, shared with the handles that start its children.
///
/// A switch happens on the session, which a handle cannot read, and a child
/// started afterwards has to inherit the model the session asks now rather than
/// the one it was opened with. Both sides hold this instead of a copy.
#[derive(Clone, Debug)]
pub struct ModelSelector(Arc<std::sync::Mutex<String>>);

impl ModelSelector {
    /// `model` is the selector a session asks, e.g. `local/qwen3`.
    #[must_use]
    pub fn new(model: impl Into<String>) -> Self {
        Self(Arc::new(std::sync::Mutex::new(model.into())))
    }

    /// The model a child started now inherits.
    #[must_use]
    pub fn get(&self) -> String {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Record the model a switch landed on.
    pub fn set(&self, model: impl Into<String>) {
        *self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = model.into();
    }
}

/// The reasoning level a session uses now and the levels its model declares,
/// shared with the handles that show or change it.
#[derive(Clone, Debug)]
pub struct ReasoningSelector(Arc<Mutex<ReasoningInfo>>);

impl ReasoningSelector {
    /// `info` is the session's current effective reasoning information.
    #[must_use]
    pub fn new(info: ReasoningInfo) -> Self {
        Self(Arc::new(Mutex::new(info)))
    }

    /// The reasoning information the session has now.
    #[must_use]
    pub fn get(&self) -> ReasoningInfo {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Record a change the session made to its reasoning effort.
    pub fn set(&self, info: ReasoningInfo) {
        *self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = info;
    }
}

/// What a session says about its context, for the handle a command runs with.
///
/// The session that owns the transcript is blocked on the command while it runs,
/// so the command cannot ask it: the session publishes into this cell instead,
/// the way it does for the model and the reasoning effort. The edits are not
/// here. The log holds them, and a handle reads them from its emitter.
#[derive(Clone, Debug, Default)]
pub struct SharedContext(Arc<Published>);

#[derive(Debug, Default)]
struct Published {
    info: Mutex<ContextInfo>,
    /// A copy of the session's transcript, kept so a plugin can read the messages
    /// it is about to summarize. It only ever grows by what the session appended.
    transcript: Mutex<Vec<TranscriptEntry>>,
}

/// The most characters of one message's text, call arguments, or result a reader of
/// the context is given. A summarizer's window is finite and one noisy command
/// would otherwise fill it alone.
const READ_LIMIT: usize = 4_000;

impl SharedContext {
    /// What the session last published.
    #[must_use]
    pub fn get(&self) -> ContextInfo {
        self.0
            .info
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Publish the context as it stands now.
    pub fn set(&self, info: ContextInfo) {
        *self
            .0
            .info
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = info;
    }

    /// Bring the published transcript up to `transcript`: append what is new, or
    /// start over when `transcript` does not extend what was published.
    pub fn sync_transcript(&self, transcript: &[TranscriptEntry]) {
        let mut held = self
            .0
            .transcript
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let extends = match held.last() {
            None => true,
            Some(last) => held.len() <= transcript.len() && transcript[held.len() - 1] == *last,
        };
        if !extends {
            held.clear();
        }
        let from = held.len();
        held.extend(transcript[from..].iter().cloned());
    }

    /// How many messages are published, for a test that proves the sync is
    /// incremental.
    #[cfg(test)]
    fn transcript_len(&self) -> usize {
        self.0
            .transcript
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }

    /// The messages `ids` name as text, in transcript order. An assistant message
    /// is followed by the calls it made and their results.
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] naming the first id the transcript does not hold.
    pub fn read(&self, ids: &[MsgId]) -> Result<String> {
        let held = self
            .0
            .transcript
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(unknown) = ids
            .iter()
            .find(|id| !held.iter().any(|entry| entry.id.as_ref() == Some(*id)))
        {
            return Err(Error::Invalid(format!(
                "`{unknown}` is not a message in this session"
            )));
        }
        let mut text = String::new();
        let mut reading = false;
        for TranscriptEntry { id, message, .. } in held.iter() {
            match message {
                Message::Tool { .. } => {
                    if reading {
                        let _ = writeln!(text, "result: {}", shortened(&message.text()));
                    }
                }
                Message::User { .. } | Message::Developer { .. } | Message::Assistant { .. } => {
                    let Some(id) = id else {
                        reading = false;
                        continue;
                    };
                    reading = ids.contains(id);
                    if !reading {
                        continue;
                    }
                    if !text.is_empty() {
                        text.push('\n');
                    }
                    match message {
                        Message::User { .. } => {
                            let _ = writeln!(text, "[{id} user]\n{}", shortened(&message.text()));
                        }
                        Message::Developer { .. } => {
                            let _ =
                                writeln!(text, "[{id} developer]\n{}", shortened(&message.text()));
                        }
                        Message::Assistant { .. } => {
                            let _ =
                                writeln!(text, "[{id} assistant]\n{}", shortened(&message.text()));
                            for call in message.tool_calls() {
                                let _ = writeln!(
                                    text,
                                    "called {}: {}",
                                    call.name,
                                    shortened(&call.arguments_raw)
                                );
                            }
                        }
                        Message::Tool { .. } => {}
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        Ok(text)
    }
}

/// `text`, cut to [`READ_LIMIT`] characters with a note of how much went.
fn shortened(text: &str) -> String {
    if text.chars().count() <= READ_LIMIT {
        return text.to_owned();
    }
    let kept: String = text.chars().take(READ_LIMIT).collect();
    format!("{kept}[... {} more bytes]", text.len() - kept.len())
}

/// The background service slot shared by a session's handles and its children.
#[derive(Clone, Default)]
struct BackgroundSlot(Arc<Mutex<Option<Arc<dyn BackgroundProcesses>>>>);

impl fmt::Debug for BackgroundSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BackgroundSlot")
            .field("installed", &self.get().is_some())
            .finish()
    }
}

impl BackgroundSlot {
    fn get(&self) -> Option<Arc<dyn BackgroundProcesses>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn set(&self, background: Arc<dyn BackgroundProcesses>) {
        *self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(background);
    }

    fn from_option(background: Option<Arc<dyn BackgroundProcesses>>) -> Self {
        Self(Arc::new(Mutex::new(background)))
    }
}

/// What a session is, where it runs, and what it can hand on to a child.
#[derive(Clone, Debug)]
pub struct Hosting {
    id: SessionId,
    depth: u8,
    /// The directory this session runs in, which its children default to.
    cwd: PathBuf,
    /// The session's own directory in the store, when it has one, which is where
    /// a plugin's per-session state lives.
    dir: Option<PathBuf>,
    /// The commands it hosts, which a child's filter narrows rather than replaces.
    /// Shared so a reload updates what later children inherit.
    commands: Arc<Mutex<Vec<String>>>,
    /// The model it asks, as `provider/model`, with the session's own copy so a
    /// child started after a switch inherits the new one.
    model: ModelSelector,
    /// The reasoning effort the session uses now, shared with the session so a
    /// change is visible through the handle a surface drives.
    reasoning: ReasoningSelector,
    /// What the session published about its context, shared with the session so a
    /// command can read it and check an edit against it.
    context: SharedContext,
    /// The record that names this session, shared with the session itself so a
    /// child spawned before the first turn writes it rather than leaving a log
    /// whose first record is `child.spawned`.
    identity: Identity,
    /// The parent's redaction boundary, used to scrub the spec it logs for a
    /// child and inherited by that child's own handle.
    redaction: Arc<Mutex<RedactionBoundary>>,
    /// What confines this session's commands, filled in once the shell exists
    /// and replaced when a reload rebuilds the executor.
    posture: Option<Arc<Mutex<Option<servo_agent_sdk::SandboxPosture>>>>,
    /// The plugins whose hooks the session has turned off, written by its hook
    /// chain and read here to answer `hooks_active`.
    faults: crate::HookFaults,
    /// The session-owned background process service, installed once the shell
    /// exists and shared with every handle built over this hosting.
    background: BackgroundSlot,
}

/// Where a handle sits: what it is, the host that builds its children, and the log
/// it commits to.
struct Lineage {
    hosting: Hosting,
    host: Arc<dyn ChildHost>,
    emitter: Emitter,
    /// The children of the whole process, which this session's are part of.
    children: Children,
}

/// The session a command is running inside.
///
/// It can start children, because that is a new session rather than a turn of this
/// one, and it cannot be asked for a turn, because a turn of this session is what
/// is waiting for the answer.
pub struct CurrentSession {
    lineage: Lineage,
}

impl CurrentSession {
    /// The handle to hand a command that runs inside `hosting`'s session.
    ///
    /// `emitter` must be the one that writes the session's log: `child.spawned`
    /// belongs in it. `children` is the process's registry, so the children
    /// started from here are ended when the frontend shuts it down. The handle is boxed as the trait object callers take,
    /// because nothing outside this module needs the concrete type.
    #[must_use]
    pub fn handle(
        hosting: Hosting,
        host: Arc<dyn ChildHost>,
        emitter: Emitter,
        children: Children,
    ) -> Arc<dyn SessionHandle> {
        Arc::new(Self {
            lineage: Lineage {
                hosting,
                host,
                emitter,
                children,
            },
        })
    }
}

impl Hosting {
    /// The session this is.
    #[must_use]
    pub fn id(&self) -> &SessionId {
        &self.id
    }

    /// How deep it is: the session its frontend opened is 0.
    #[must_use]
    pub fn depth(&self) -> u8 {
        self.depth
    }

    /// The model it asks now, which a child started without one inherits.
    #[must_use]
    pub fn model(&self) -> &ModelSelector {
        &self.model
    }

    /// The reasoning effort it uses now, as a surface reads it.
    #[must_use]
    pub fn reasoning(&self) -> &ReasoningSelector {
        &self.reasoning
    }

    /// A session that hosts nothing and asks the default model, which a `Hosting`
    /// built from a live session never is.
    #[must_use]
    pub fn new(id: SessionId, depth: u8, cwd: impl Into<PathBuf>) -> Self {
        Self {
            id,
            depth,
            cwd: cwd.into(),
            dir: None,
            commands: Arc::new(Mutex::new(Vec::new())),
            model: ModelSelector::new(""),
            reasoning: ReasoningSelector::new(ReasoningInfo::default()),
            context: SharedContext::default(),
            identity: Identity::pending(),
            redaction: Arc::new(Mutex::new(RedactionBoundary::default())),
            posture: None,
            faults: crate::HookFaults::default(),
            background: BackgroundSlot::default(),
        }
    }

    /// Install the background process service the session's shell owns.
    pub fn set_background(&self, background: Arc<dyn BackgroundProcesses>) {
        self.background.set(background);
    }

    /// The session's background process service, when it has one.
    #[must_use]
    pub fn background(&self) -> Option<Arc<dyn BackgroundProcesses>> {
        if let Some(adopted) = crate::session::adopted_background(&self.id) {
            return Some(adopted);
        }
        self.background.get()
    }

    /// The same session, reading hook faults from `faults`, which the session is
    /// given with `Session::share_faults` so both name one set.
    #[must_use]
    pub fn with_faults(mut self, faults: crate::HookFaults) -> Self {
        self.faults = faults;
        self
    }

    /// The faults this record reads, to hand to the session that writes them.
    #[must_use]
    pub fn faults(&self) -> crate::HookFaults {
        self.faults.clone()
    }

    /// The same session, naming `dir` as its own directory in the store.
    #[must_use]
    pub fn with_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.dir = Some(dir.into());
        self
    }

    /// The same session, reporting its posture from the slot its caller installs.
    ///
    /// The caller fills the slot once the shell exists, so a handle that
    /// outlives the shell still reports the live posture. A spawned child does
    /// not inherit its parent's slot: its hosting starts with `posture: None`
    /// unless a caller installs one with this method.
    #[must_use]
    pub fn with_posture(
        mut self,
        posture: Arc<Mutex<Option<servo_agent_sdk::SandboxPosture>>>,
    ) -> Self {
        self.posture = Some(posture);
        self
    }

    /// Replace the posture this session reports after a reload rebuilt its shell.
    pub fn set_posture(&self, posture: servo_agent_sdk::SandboxPosture) {
        if let Some(slot) = &self.posture {
            *slot
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(posture);
        }
    }

    /// The posture installed on this session's slot, when one is known.
    #[must_use]
    pub fn posture(&self) -> Option<servo_agent_sdk::SandboxPosture> {
        self.posture.as_ref().and_then(|slot| {
            slot.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
        })
    }

    /// The same session, hosting `commands`.
    #[must_use]
    pub fn with_commands(mut self, commands: Vec<String>) -> Self {
        self.commands = Arc::new(Mutex::new(commands));
        self
    }

    /// Replace the commands later children inherit, keeping existing handles in sync.
    pub fn set_commands(&self, commands: Vec<String>) {
        *self
            .commands
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = commands;
    }

    /// The commands a child started now would inherit.
    #[must_use]
    pub fn commands(&self) -> Vec<String> {
        self.commands
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// The same session, asking `model`.
    ///
    /// The session that owns the model installs the same selector with
    /// `Session::share_model`, so a later switch is visible here too.
    #[must_use]
    pub fn with_model(mut self, model: impl Into<ModelSelector>) -> Self {
        self.model = model.into();
        self
    }

    /// The same session, using `reasoning` and its supported levels.
    #[must_use]
    pub fn with_reasoning(mut self, reasoning: ReasoningSelector) -> Self {
        self.reasoning = reasoning;
        self
    }

    /// The same session, reporting the context published to `context`.
    ///
    /// The session that owns it installs the same cell with
    /// `Session::share_context`.
    #[must_use]
    pub fn with_context(mut self, context: SharedContext) -> Self {
        self.context = context;
        self
    }

    /// The same session, sharing `identity`.
    ///
    /// The session that owns it installs the same one with `Session::share_identity`,
    /// so a child spawned before its first turn still leaves a log that starts
    /// with the session's identity.
    #[must_use]
    pub fn with_identity(mut self, identity: Identity) -> Self {
        self.identity = identity;
        self
    }

    /// The same session, redacting child specs through `redaction`.
    #[must_use]
    pub fn with_redaction(mut self, redaction: RedactionBoundary) -> Self {
        self.redaction = Arc::new(Mutex::new(redaction));
        self
    }

    /// Replace the redaction boundary later children inherit and specs use.
    pub fn set_redaction(&self, redaction: RedactionBoundary) {
        *self
            .redaction
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = redaction;
    }

    /// The redaction boundary a child started now inherits.
    #[must_use]
    pub fn redaction(&self) -> RedactionBoundary {
        self.redaction
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

tokio::task_local! {
    /// The session whose command is running in this task.
    ///
    /// A handle names a session, not a way of reaching it, so a plugin that kept
    /// the handle it was given can ask the session its command is running inside
    /// through a different trait object than the one it was handed. Asking it
    /// queues a turn behind the command that is waiting for the answer, so the
    /// ask has to be refused wherever it comes from.
    pub(crate) static EXECUTING: SessionId;
}

impl fmt::Debug for CurrentSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CurrentSession")
            .field("id", &self.lineage.hosting.id)
            .field("depth", &self.lineage.hosting.depth)
            .finish_non_exhaustive()
    }
}

#[async_trait]
impl SessionRef for CurrentSession {
    fn id(&self) -> SessionId {
        self.lineage.hosting.id.clone()
    }

    fn depth(&self) -> u8 {
        self.lineage.hosting.depth
    }

    fn model(&self) -> String {
        self.lineage.hosting.model().get()
    }

    fn cwd(&self) -> Option<PathBuf> {
        Some(self.lineage.hosting.cwd.clone())
    }

    fn dir(&self) -> Option<PathBuf> {
        self.lineage.hosting.dir.clone()
    }

    fn hooks_active(&self, plugin: &str) -> bool {
        !self.lineage.hosting.faults.is_off(plugin)
    }

    fn sandbox(&self) -> Option<servo_agent_sdk::SandboxPosture> {
        self.lineage.hosting.posture()
    }

    fn background(&self) -> Option<Arc<dyn BackgroundProcesses>> {
        self.lineage.hosting.background()
    }

    fn redact_text(&self, text: &str) -> String {
        self.lineage.hosting.redaction().redact_text(text)
    }

    fn reasoning(&self) -> ReasoningInfo {
        self.lineage.hosting.reasoning().get()
    }
}

#[async_trait]
impl SessionOps for CurrentSession {
    async fn spawn(&self, spec: ChildSpec) -> Result<Spawned> {
        spawn_child(&self.lineage, spec).await
    }

    async fn ask(&self, _task: &str) -> Result<String> {
        Err(SessionError::Reentrant(format!(
            "session {} is running the command that asked",
            self.lineage.hosting.id
        ))
        .into())
    }

    // Reading and editing the context are not driving the session: a command
    // reads what the session published and commits an edit to the log, and the
    // next request is the one that carries it. Neither waits for the turn.
    async fn context(&self) -> Result<ContextInfo> {
        let mut info = self.lineage.hosting.context.get();
        info.edits = self.lineage.emitter.history().edits;
        Ok(info)
    }

    async fn context_text(&self, ids: &[MsgId]) -> Result<String> {
        self.lineage.hosting.context.read(ids)
    }

    async fn edit_context(&self, edit: ContextEdit) -> Result<()> {
        let known: Vec<MsgId> = self
            .lineage
            .hosting
            .context
            .get()
            .entries
            .into_iter()
            .map(|entry| entry.id)
            .collect();
        edit.check(&known)?;
        // The summary is text somebody wrote: it crosses the session's redaction
        // boundary like a user message does, before the log and the stream see it.
        let redaction = self.lineage.hosting.redaction();
        self.lineage.emitter.commit(CommittedPayload::ContextEdit {
            edit: ContextEdit::new(
                edit.op,
                edit.msg_ids,
                edit.text.map(|text| redaction.redact_text(&text)),
            ),
        });
        match self.lineage.emitter.failure() {
            Some(error) => Err(Error::Other(format!(
                "the session log could not be written: {error}"
            ))),
            None => Ok(()),
        }
    }

    // A name is a record in the log, like an edit, so it is committed from here
    // without waiting for the turn: a person can name a session while it works.
    async fn rename(&self, title: &str) -> Result<()> {
        // What the person typed crosses the redaction boundary like a message
        // does, before it is a title anyone can read.
        let redacted = self.lineage.hosting.redaction().redact_text(title);
        let title =
            chosen_title(&redacted).map_err(|refusal| Error::Invalid(refusal.to_string()))?;
        // `written` is true only once `session.created` is in the log, so a name
        // never lands ahead of the record that names the session.
        if !self.lineage.hosting.identity.written() {
            return Err(Error::Invalid(
                "the session has no log yet: send a message, then rename it".to_owned(),
            ));
        }
        self.lineage
            .emitter
            .commit(CommittedPayload::SessionRenamed {
                title,
                generated: false,
            });
        match self.lineage.emitter.failure() {
            Some(error) => Err(Error::Other(format!(
                "the session log could not be written: {error}"
            ))),
            None => Ok(()),
        }
    }

    // Driving is for the surface that owns the session. A command runs inside the
    // turn it would have to queue behind, so every one of these is the same
    // reentrancy the ask is refused for.
    async fn send(&self, _input: &str) -> Result<TurnId> {
        Err(self.cannot_drive())
    }
}

#[async_trait]
impl SessionDriver for CurrentSession {
    async fn subscribe(&self, _since: Option<u64>) -> Result<EventStream> {
        Err(self.cannot_drive())
    }

    async fn snapshot(&self) -> Result<SessionSnapshot> {
        Err(self.cannot_drive())
    }

    async fn interrupt(&self) -> Result<()> {
        Err(self.cannot_drive())
    }

    async fn wait_idle(&self) -> Result<TurnOutcome> {
        Err(self.cannot_drive())
    }

    async fn set_model(&self, _spec: &str) -> Result<ModelInfo> {
        Err(self.cannot_drive())
    }

    async fn set_reasoning(&self, _effort: Option<&str>) -> Result<ReasoningInfo> {
        Err(self.cannot_drive())
    }
}

impl CurrentSession {
    fn cannot_drive(&self) -> Error {
        SessionError::Reentrant(format!(
            "session {} is running the command that asked; a frontend drives the session it owns",
            self.lineage.hosting.id
        ))
        .into()
    }
}

/// A turn queued for a child: an ask from a plugin, or a developer turn a
/// settled background job woke it for.
enum Ask {
    User {
        task: String,
        reply: oneshot::Sender<Result<String>>,
    },
    Wake {
        input: String,
        trigger: WakeTrigger,
    },
}

/// A session a plugin started, driven one turn at a time by the task that owns it.
pub struct ChildSession {
    lineage: Lineage,
    asks: mpsc::UnboundedSender<Ask>,
}

impl fmt::Debug for ChildSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChildSession")
            .field("id", &self.lineage.hosting.id)
            .field("depth", &self.lineage.hosting.depth)
            .finish_non_exhaustive()
    }
}

#[async_trait]
impl SessionRef for ChildSession {
    fn id(&self) -> SessionId {
        self.lineage.hosting.id.clone()
    }

    fn depth(&self) -> u8 {
        self.lineage.hosting.depth
    }

    fn model(&self) -> String {
        self.lineage.hosting.model().get()
    }

    fn cwd(&self) -> Option<PathBuf> {
        Some(self.lineage.hosting.cwd.clone())
    }

    fn dir(&self) -> Option<PathBuf> {
        self.lineage.hosting.dir.clone()
    }

    fn hooks_active(&self, plugin: &str) -> bool {
        !self.lineage.hosting.faults.is_off(plugin)
    }

    fn sandbox(&self) -> Option<servo_agent_sdk::SandboxPosture> {
        self.lineage.hosting.posture()
    }

    fn background(&self) -> Option<Arc<dyn BackgroundProcesses>> {
        self.lineage.hosting.background()
    }

    fn redact_text(&self, text: &str) -> String {
        self.lineage.hosting.redaction().redact_text(text)
    }

    fn reasoning(&self) -> ReasoningInfo {
        self.lineage.hosting.reasoning().get()
    }
}

#[async_trait]
impl SessionOps for ChildSession {
    async fn spawn(&self, spec: ChildSpec) -> Result<Spawned> {
        spawn_child(&self.lineage, spec).await
    }

    async fn ask(&self, task: &str) -> Result<String> {
        // A handle on the session the command is running inside is the same session
        // as the one waiting for it, whichever handle it is: the ask would queue a
        // turn behind a command that cannot finish until the ask returns.
        let asked_itself =
            EXECUTING.try_with(|executing| *executing == self.lineage.hosting.id) == Ok(true);
        if asked_itself {
            return Err(SessionError::Reentrant(format!(
                "session {} is running the command that asked",
                self.lineage.hosting.id
            ))
            .into());
        }
        let (reply, answer) = oneshot::channel();
        self.asks
            .send(Ask::User {
                task: task.to_owned(),
                reply,
            })
            .map_err(|_| Error::Other(format!("session {} is gone", self.lineage.hosting.id)))?;
        answer
            .await
            .map_err(|_| Error::Other(format!("session {} is gone", self.lineage.hosting.id)))?
    }

    // A child is driven by the plugin that started it, one ask at a time: it has
    // no surface, so there is nothing to stream to, nothing to interrupt from
    // outside its own turn, and no owner watching a model change land. The
    // session a frontend shows is the one the manager opened for it, not this.
    async fn send(&self, _input: &str) -> Result<TurnId> {
        Err(self.not_a_surface())
    }
}

#[async_trait]
impl SessionDriver for ChildSession {
    async fn subscribe(&self, _since: Option<u64>) -> Result<EventStream> {
        Err(self.not_a_surface())
    }

    async fn snapshot(&self) -> Result<SessionSnapshot> {
        Err(self.not_a_surface())
    }

    async fn interrupt(&self) -> Result<()> {
        Err(self.not_a_surface())
    }

    async fn wait_idle(&self) -> Result<TurnOutcome> {
        Err(self.not_a_surface())
    }

    async fn set_model(&self, _spec: &str) -> Result<ModelInfo> {
        Err(self.not_a_surface())
    }

    async fn set_reasoning(&self, _effort: Option<&str>) -> Result<ReasoningInfo> {
        Err(self.not_a_surface())
    }
}

impl ChildSession {
    fn not_a_surface(&self) -> Error {
        Error::Invalid(format!(
            "session {} was started by a plugin and is driven by the ask that started it",
            self.lineage.hosting.id
        ))
    }
}

/// Cancels a token when it is dropped before being disarmed.
struct CancelOnDrop(Option<CancellationToken>);

impl CancelOnDrop {
    fn disarm(mut self) {
        self.0 = None;
    }
}

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if let Some(token) = self.0.take() {
            token.cancel();
        }
    }
}

/// Build the child, log that it exists, and run the task it was started with.
async fn spawn_child(lineage: &Lineage, spec: ChildSpec) -> Result<Spawned> {
    // A process on its way out does not start children: `Children::shutdown` ends
    // them, and this one would be driven after it had returned.
    let building = lineage.children.begin_build()?;
    // `depth` is one byte, so the deepest session is at 255 and it may not start
    // another: a saturating count would let the limit be passed in silence.
    let Some(depth) = lineage.hosting.depth.checked_add(1) else {
        return Err(Error::Invalid(format!(
            "session {} is {} deep, the deepest a session can be; it cannot start another",
            lineage.hosting.id, lineage.hosting.depth
        )));
    };
    if depth > spec.max_depth {
        return Err(Error::Invalid(format!(
            "session {} is already {} deep; this child would be {depth}, past max_depth {}",
            lineage.hosting.id, lineage.hosting.depth, spec.max_depth
        )));
    }

    // A session that has never been used still has to be named before anything is
    // recorded against it: this command runs inside it, so spawning a child is a
    // use of it, and a fold cannot read a link that comes before the record it
    // belongs to. Writing it here is also what a session opened and spawned from
    // without a turn of its own gets. A handle whose session has not been opened
    // yet has no record to write, and a child is refused rather than linked to a
    // session nothing names.
    if !lineage.hosting.identity.ensure_created(&lineage.emitter) {
        return Err(Error::Invalid(format!(
            "session {} is still opening and cannot be named yet: no child was started",
            lineage.hosting.id
        )));
    }

    // Cloned so the host keeps its own reference: the child's handle needs one too.
    let host = lineage.host.clone();
    let hosting = &lineage.hosting;
    let parent_commands = hosting.commands();
    let parent_redaction = hosting.redaction();
    let mut session = Arc::clone(&host)
        .build(ChildRequest {
            parent: hosting.id.clone(),
            parent_cwd: &hosting.cwd,
            depth,
            parent_commands: &parent_commands,
            parent_model: &hosting.model.get(),
            parent_redaction: &parent_redaction,
            spec: &spec,
        })
        .await?;
    let id = session.id().clone();
    // The child resolves its own directory, so its own children default to that
    // one rather than to this session's. Its commands and model are its own too:
    // a grandchild inherits what this child ended up with, not what it asked for.
    let cwd = PathBuf::from(session.cwd());
    let dir = session.session_dir().map(std::path::Path::to_path_buf);
    let commands = session.commands().to_vec();
    let model = session.shared_model();
    let reasoning = session.shared_reasoning();
    let identity = session.identity();
    let faults = session.faults();
    // The child's handle commits to the child's log, so a grandchild is recorded
    // by the session that started it and not by this one.
    let emitter = session.emitter().clone();

    // The parent's log is the only place the link to this child exists. A child
    // whose link could not be written is one no frontend can find, so it does not
    // run: the store error is the answer instead.
    lineage.emitter.commit(CommittedPayload::ChildSpawned {
        child_id: id.clone(),
        kind: ChildKind::Child,
        spec: spec_json(&spec, &commands, &lineage.hosting.redaction()),
    });
    if let Some(error) = lineage.emitter.failure() {
        let _ = session.end(EndReason::Interrupted).await;
        return Err(Error::Other(format!(
            "session {id} was built but not started: the session log could not be written: {error}"
        )));
    }
    // A shutdown that began while this child was being built ends it here, before
    // its driver is registered and the shutdown has stopped looking.
    if lineage.children.is_stopping() {
        let _ = session.end(EndReason::Interrupted).await;
        return Err(Error::Other(format!(
            "session {id} was not started: the process is shutting down"
        )));
    }

    let background = session.background();
    // The opening turn runs inside the driver task, so that every turn of the
    // child is serialized by the task that owns it. Its outcome comes back
    // through its own channel: `spawn` reports it, no `ask` does.
    let (asks, rx) = mpsc::unbounded_channel();
    let (opening, started) = oneshot::channel::<Result<(String, ReplyEnd)>>();
    // A shutdown cancels this, so the turn the child is running -- the opening one
    // included -- is interrupted rather than waited for.
    let interrupt = CancellationToken::new();
    let driver = lineage.children.spawn_driver(drive(ChildDriver {
        session,
        opening: spec.task.clone(),
        started: opening,
        asks: rx,
        wake_sender: asks.downgrade(),
        children: lineage.children.clone(),
        interrupt: interrupt.clone(),
    }));
    // A caller that stops waiting (its hook timed out, its own turn was interrupted)
    // drops this future; the child's opening turn is then interrupted rather than
    // run to the end for an answer nobody will read.
    let stop_if_abandoned = CancelOnDrop(Some(interrupt.clone()));
    lineage.children.started(driver, interrupt);
    drop(building);
    let reply = started
        .await
        .map_err(|_| Error::Other(format!("session {id} did not finish its first turn")));
    stop_if_abandoned.disarm();
    let (reply, end) = reply??;

    Ok(Spawned {
        end,
        session: Arc::new(ChildSession {
            lineage: Lineage {
                hosting: Hosting {
                    id,
                    depth,
                    cwd,
                    dir,
                    // What the child resolved for itself: its own model, and the
                    // commands its own filter left it, which its children inherit.
                    commands: Arc::new(Mutex::new(commands)),
                    model,
                    reasoning,
                    // The plugin drives a child with asks and never edits its
                    // context through this handle, so nothing publishes here.
                    context: SharedContext::default(),
                    identity,
                    redaction: Arc::new(Mutex::new(lineage.hosting.redaction())),
                    posture: None,
                    faults,
                    background: BackgroundSlot::from_option(
                        background.map(|service| service as Arc<dyn BackgroundProcesses>),
                    ),
                },
                host,
                emitter,
                children: lineage.children.clone(),
            },
            asks,
        }),
        reply,
    })
}

/// Clears a child's background wake listener on teardown, including an unwind.
struct WakeListenerGuard(Arc<crate::Background>);

impl Drop for WakeListenerGuard {
    fn drop(&mut self) {
        self.0.set_wake_listener(None);
    }
}

/// Run the child's turns one at a time until every handle on it is gone.
///
/// The task it was started with is the first turn, and its outcome goes to the
/// caller waiting in `spawn`. Dropping the last handle ends the session, which is
/// where its `session.end` hooks run.
struct ChildDriver {
    session: Session,
    opening: String,
    started: oneshot::Sender<Result<(String, ReplyEnd)>>,
    asks: mpsc::UnboundedReceiver<Ask>,
    wake_sender: mpsc::WeakUnboundedSender<Ask>,
    children: Children,
    interrupt: CancellationToken,
}

async fn drive(driver: ChildDriver) -> Option<Error> {
    let ChildDriver {
        mut session,
        opening,
        started,
        mut asks,
        wake_sender,
        children,
        interrupt,
    } = driver;
    // Background jobs a child starts can wake it into a developer turn too. The
    // weak sender is what keeps the listener from holding the queue open after
    // the last handle is dropped, so the child still ends when its plugin lets go.
    let background = session.background();
    let wake_listener = background.as_ref().map(|background| {
        let guard = WakeListenerGuard(Arc::clone(background));
        background.set_wake_listener(Some(Arc::new(move |event| {
            let Some(asks) = wake_sender.upgrade() else {
                return;
            };
            let _ = asks.send(Ask::Wake {
                input: crate::background::wake_prompt(&event),
                trigger: event.trigger(),
            });
        })));
        guard
    });
    let mut started = Some(started);
    let mut last = TurnReason::Completed;
    // Same unwind boundary as a top-level session: a provider or hook panic leaves
    // an open turn behind, which is closed before the child ends on an error rather
    // than leaving its log and handles to guess what happened.
    let panicked = {
        let mut turns = ChildTurns {
            session: &mut session,
            started: &mut started,
            asks: &mut asks,
            children: &children,
            interrupt: &interrupt,
            last: &mut last,
        };
        let serving = serve_child(&mut turns, &opening);
        futures::pin_mut!(serving);
        AssertUnwindSafe(serving).catch_unwind().await.is_err()
    };
    drop(wake_listener);
    let reason = if panicked {
        if let Some(started) = started.take() {
            let _ = started.send(Err(Error::Other(format!(
                "session {} panicked during its turn",
                session.id()
            ))));
        }
        if std::panic::catch_unwind(AssertUnwindSafe(|| session.abandon_turn())).is_err() {
            session.emitter().release();
        }
        EndReason::Error
    } else {
        end_reason(last)
    };
    // A child whose last turn failed ended on an error, and its `session.end` hooks
    // are the one place that can see it: the plugin that asked already got the error.
    // Ending the session stops the commands it hosts and lets go of its writer, so
    // a handle the plugin still holds does not keep the log locked.
    let stopped = match AssertUnwindSafe(session.end(reason)).catch_unwind().await {
        Ok(stopped) => stopped,
        Err(_) => {
            // `end` marks the session ended before its hooks, so an unwind there
            // still leaves the log writer to be let go of.
            session.emitter().release();
            Err(Error::Other(format!(
                "session {} panicked while ending",
                session.id()
            )))
        }
    };
    let failure = match session.log_failure() {
        // A hook at that end that could not be written leaves the child's log short,
        // and only the frontend can report it: the answer to the plugin is already sent.
        Some(error) => Some(crate::actor::unlogged(error)),
        None => stopped.err(),
    };
    failure.or_else(|| {
        panicked.then(|| {
            Error::Other(format!(
                "session {} panicked during a turn and ended on an error",
                session.id()
            ))
        })
    })
}

/// What a child's turns borrow from its driver, so an unwind leaves the session
/// and teardown state where the driver can finish them.
struct ChildTurns<'a> {
    session: &'a mut Session,
    started: &'a mut Option<oneshot::Sender<Result<(String, ReplyEnd)>>>,
    asks: &'a mut mpsc::UnboundedReceiver<Ask>,
    children: &'a Children,
    interrupt: &'a CancellationToken,
    last: &'a mut TurnReason,
}

/// The turns a child serves, through the driver's borrowed state.
async fn serve_child(turns: &mut ChildTurns<'_>, opening: &str) {
    let ChildTurns {
        session,
        started,
        asks,
        children,
        interrupt,
        last,
    } = turns;
    {
        let cancel = interrupt.child_token();
        let (outcome, reason) = turn(session, opening, &cancel).await;
        **last = reason;
        // How the reply ended travels with it: a reply the output limit cut off, or
        // an interrupt stopped, is text the caller must not take for the answer.
        let end = match reason {
            TurnReason::Completed if session.last_reply_truncated() => ReplyEnd::Truncated,
            TurnReason::Completed => ReplyEnd::Complete,
            TurnReason::Interrupted | TurnReason::Stopped | TurnReason::Error => {
                ReplyEnd::Interrupted
            }
            _ => ReplyEnd::Interrupted,
        };
        if let Some(started) = started.take() {
            let _ = started.send(outcome.map(|text| (text, end)));
        }
    }
    let mut stopping = children.stopping.subscribe();
    loop {
        // A shutdown that arrived during the opening turn is already the answer:
        // waiting on `changed` would wait for a second notification that never
        // comes, and `Children::shutdown` waits on this driver.
        if *stopping.borrow_and_update() {
            break;
        }
        let ask = tokio::select! {
            biased;
            // Between turns, so the last thing a child was asked is answered.
            _ = stopping.changed() => break,
            ask = asks.recv() => match ask {
                Some(ask) => ask,
                None => break,
            },
        };
        let (task, mut reply) = match ask {
            Ask::User { task, reply } => (task, reply),
            Ask::Wake { input, trigger } => {
                // A wake has no caller to answer: its failure belongs in the
                // child's own log, as it does when a frontend session wakes.
                let cancel = interrupt.child_token();
                **last = match session.send_developer(&input, Some(trigger), &cancel).await {
                    Ok(ran) => ran.reason,
                    Err(error) => {
                        session.emitter().commit(CommittedPayload::Warning {
                            code: "turn.failed".to_owned(),
                            message: error.to_string(),
                        });
                        TurnReason::Error
                    }
                };
                continue;
            }
        };
        // An ask given up on while it queued behind another turn is not started:
        // the turn would be run, and written to the log, for nobody.
        if reply.is_closed() {
            continue;
        }
        let cancel = interrupt.child_token();
        let running = turn(session, &task, &cancel);
        tokio::pin!(running);
        // Biased, with the turn first: the driver can be woken with the turn done
        // and its asker gone in the same poll. A random order would sometimes try
        // `reply.closed()` first, and the cancel it raises would end a turn the
        // model had already finished as interrupted, in the log and in the
        // child's `session.end` reason. A turn that is done is reported as it ended.
        let (outcome, reason) = tokio::select! {
            biased;
            ran = &mut running => ran,
            // The caller dropped its ask (its hook timed out, its own turn was
            // interrupted), so nobody will read the answer. Only this turn's own
            // token is cancelled, never `interrupt`: that one outlives the turn
            // and every later ask is a child of it. The turn is still awaited, so
            // the log closes it and the session is whole for the next one.
            () = reply.closed() => {
                cancel.cancel();
                running.await
            }
        };
        **last = reason;
        let _ = reply.send(outcome);
    }
}

/// How a child that ended on `last` ended, for the hooks at its end.
pub(crate) fn end_reason(last: TurnReason) -> EndReason {
    match last {
        TurnReason::Error => EndReason::Error,
        TurnReason::Interrupted => EndReason::Interrupted,
        TurnReason::Completed | TurnReason::Stopped => EndReason::Completed,
        _ => EndReason::Error,
    }
}

/// One turn of a child, and the reason it ended.
///
/// The reason is passed on rather than dropped, because the turn that ends a child
/// decides how its `session.end` hooks are told it ended.
async fn turn(
    session: &mut Session,
    task: &str,
    cancel: &CancellationToken,
) -> (Result<String>, TurnReason) {
    let id = session.id().clone();
    let before = session.messages().len();
    match session.send(task, cancel).await {
        Ok(ran) => {
            let answer = answer_since(&session.messages(), before);
            (answered(&id, answer, ran.reason), ran.reason)
        }
        Err(error) => (Err(error), TurnReason::Error),
    }
}

pub(crate) fn answered(
    id: &SessionId,
    answer: Option<String>,
    reason: TurnReason,
) -> Result<String> {
    answer.ok_or_else(|| {
        Error::Other(format!(
            "session {id} finished the turn ({reason:?}) without a reply"
        ))
    })
}

/// The last thing the model said in the turn that started at `before`, which is
/// what a caller waiting on a session wants.
///
/// Sliced at the length the transcript had before the turn was sent, and then at
/// the message the turn asked: a user message or a developer wake, since both
/// open turns. A turn a hook stopped asked nothing, so it has no answer -- and
/// one it does not have must not be taken from an earlier turn.
pub(crate) fn answer_since(messages: &[Message], before: usize) -> Option<String> {
    let asked = messages
        .get(before..)?
        .iter()
        .rposition(|message| matches!(message, Message::User { .. } | Message::Developer { .. }))?;
    messages[before + asked + 1..]
        .iter()
        .rev()
        .find_map(|message| match message {
            Message::Assistant { .. } => Some(message.text()),
            _ => None,
        })
}

/// What the child was started with, in the shape a reader of the log can use.
///
/// `granted` is the set the child actually came up with, not the filter it asked
/// for: a spawn hands over its filter intersected with what the spawner hosts, and
/// what a spawner hosts depends on its own workspace config. A resume that read
/// only the filter would apply it to a config that may load more, so the grant is
/// written down where the child can read it back.
fn spec_json(
    spec: &ChildSpec,
    granted: &[String],
    redaction: &RedactionBoundary,
) -> ChildSpawnSpec {
    let mut logged =
        ChildSpawnSpec::new(redaction.redact_text(&spec.task)).with_granted(granted.to_vec());
    logged.commands = spec.commands.clone();
    logged.cwd = spec.cwd.as_ref().map(|cwd| cwd.display().to_string());
    logged.model = spec.model.clone();
    logged.no_tools = spec.no_tools;
    if spec.model_role != servo_agent_sdk::ModelRole::Default {
        logged.model_role = Some(spec.model_role);
    }
    logged.system_prompt = spec
        .system_prompt
        .as_deref()
        .map(|prompt| redaction.redact_text(prompt));
    logged.max_depth = spec.max_depth;
    logged
}

/// The commands a spawn actually gave the child, if the log records them.
///
/// This is the settled answer where [`commands_from`] is only the request: the
/// names here are the ones the child came up with, so a resume that reads them
/// cannot widen the child by applying its filter to a config that loads more than
/// the spawner's did.
///
/// `None` is a log written before the grant was recorded, which the caller answers
/// with the filter instead.
#[must_use]
pub fn granted_from(spec: &ChildSpawnSpec) -> Option<Vec<String>> {
    spec.granted.clone()
}

/// The filter a recorded spec was started with.
///
/// The read a session resumed on its own makes: a child's own log names the
/// session that started it, and that session's log holds the spec it was asked
/// for. Without reading it back, a child spawned `only delegate` comes back from
/// a resume holding every command its workspace config loads -- and can hand them
/// to children of its own.
#[must_use]
pub fn commands_from(spec: &ChildSpawnSpec) -> Option<CommandFilter> {
    Some(spec.commands.clone())
}

#[cfg(test)]
mod tests;
