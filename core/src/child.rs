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

use async_trait::async_trait;
use serde_json::{Map, Value};
use servo_agent_sdk::{
    BackgroundProcesses, ChildSpec, CommandFilter, EndReason, Error, EventStream, ModelInfo,
    ReasoningInfo, ReplyEnd, Result, SessionHandle, Spawned, TurnOutcome, WakeTrigger,
};
use servo_agent_sdk::{
    ChildKind, ContextEdit, ContextInfo, EventPayload, Message, MsgId, PromptReport, SessionId,
    SessionSnapshot, TurnId, TurnReason,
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
                if let Some(error) = running.driver.await.unwrap_or_default() {
                    failure.get_or_insert(error);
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

/// What a session says about its context and its prompt, for the handle a command
/// runs with and the one a frontend shows.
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
    /// The prompt the next request carries and what it costs, set when the session
    /// starts and each time a reload rebuilds it. `None` until the session has one.
    prompt: Mutex<Option<PromptReport>>,
    /// A copy of the session's transcript, kept so a plugin can read the messages
    /// it is about to summarize. It only ever grows by what the session appended.
    transcript: Mutex<Vec<(MsgId, Message)>>,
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

    /// The prompt the session last published, or `None` before it has.
    #[must_use]
    pub fn prompt(&self) -> Option<PromptReport> {
        self.0
            .prompt
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Publish the prompt as the next request carries it.
    pub fn set_prompt(&self, report: PromptReport) {
        *self
            .0
            .prompt
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(report);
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
    pub fn sync_transcript(&self, transcript: &[(MsgId, Message)]) {
        let mut held = self
            .0
            .transcript
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let extends = match held.last() {
            None => true,
            Some((last, _)) => {
                held.len() <= transcript.len() && transcript[held.len() - 1].0 == *last
            }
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
            .find(|id| !held.iter().any(|(held, _)| held == *id))
        {
            return Err(Error::Invalid(format!(
                "`{unknown}` is not a message in this session"
            )));
        }
        let mut text = String::new();
        let mut reading = false;
        for (id, message) in held.iter() {
            match message {
                Message::Tool { content, .. } => {
                    if reading {
                        let _ = writeln!(text, "result: {}", shortened(content));
                    }
                }
                Message::User { .. } | Message::Developer { .. } | Message::Assistant { .. } => {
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
                        Message::Assistant {
                            content,
                            tool_calls,
                            ..
                        } => {
                            let _ = writeln!(text, "[{id} assistant]\n{}", shortened(content));
                            for call in tool_calls {
                                let _ = writeln!(
                                    text,
                                    "called {}: {}",
                                    call.name,
                                    shortened(&call.arguments_raw)
                                );
                            }
                        }
                        Message::Tool { .. } => {}
                    }
                }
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

/// The reentrant hook runner, shared with every handle built over this hosting.
#[derive(Clone, Default)]
pub(crate) struct HookService(Arc<Mutex<Option<Arc<dyn servo_agent_sdk::HookRunner>>>>);

impl fmt::Debug for HookService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HookService")
            .field(
                "installed",
                &self
                    .0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .is_some(),
            )
            .finish()
    }
}

impl HookService {
    fn get(&self) -> Option<Arc<dyn servo_agent_sdk::HookRunner>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn set(&self, runner: Arc<dyn servo_agent_sdk::HookRunner>) {
        *self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(runner);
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
    /// The session's reentrant hook runner, installed once the session exists.
    hooks: HookService,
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
            hooks: HookService::default(),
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

    /// Install the reentrant hook runner the session's chain exposes.
    pub fn set_hook_runner(&self, runner: Arc<dyn servo_agent_sdk::HookRunner>) {
        self.hooks.set(runner);
    }

    /// The same session, firing reentrant hooks through `runner`.
    #[must_use]
    pub fn with_hook_runner(self, runner: Arc<dyn servo_agent_sdk::HookRunner>) -> Self {
        self.hooks.set(runner);
        self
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
impl SessionHandle for CurrentSession {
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

    async fn fire_hook(
        &self,
        payload: servo_agent_sdk::HookPayload,
    ) -> servo_agent_sdk::HookOutcome {
        match self.lineage.hosting.hooks.get() {
            Some(runner) => {
                if runner.runs_at(payload.point) {
                    self.lineage
                        .hosting
                        .identity
                        .ensure_created(&self.lineage.emitter);
                }
                runner.fire(payload).await
            }
            None => servo_agent_sdk::HookOutcome::Continue,
        }
    }

    async fn elicit(
        &self,
        request: servo_agent_sdk::ElicitationRequest,
    ) -> servo_agent_sdk::ElicitationOutcome {
        match self.lineage.hosting.hooks.get() {
            Some(runner) => runner.elicit(request).await,
            None => {
                servo_agent_sdk::ElicitationOutcome::declined("policy", Some("no_owner".to_owned()))
            }
        }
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

    async fn spawn(&self, spec: ChildSpec) -> Result<Spawned> {
        spawn_child(&self.lineage, spec).await
    }

    async fn ask(&self, _task: &str) -> Result<String> {
        Err(Error::Reentrant(format!(
            "session {} is running the command that asked",
            self.lineage.hosting.id
        )))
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

    // Read from what the session published, like the context: the prompt is the
    // session's to change and a command or a frontend only looks at it.
    async fn system_prompt(&self) -> Result<PromptReport> {
        self.lineage.hosting.context.prompt().ok_or_else(|| {
            Error::Other("the session has not published its system prompt".to_owned())
        })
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
        self.lineage.emitter.commit(EventPayload::ContextEdit {
            op: edit.op,
            msg_ids: edit.msg_ids,
            text: edit.text.map(|text| redaction.redact_text(&text)),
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
        self.lineage.emitter.commit(EventPayload::SessionRenamed {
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
        Error::Reentrant(format!(
            "session {} is running the command that asked; a frontend drives the session it owns",
            self.lineage.hosting.id
        ))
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
impl SessionHandle for ChildSession {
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

    async fn fire_hook(
        &self,
        payload: servo_agent_sdk::HookPayload,
    ) -> servo_agent_sdk::HookOutcome {
        match self.lineage.hosting.hooks.get() {
            Some(runner) => {
                if runner.runs_at(payload.point) {
                    self.lineage
                        .hosting
                        .identity
                        .ensure_created(&self.lineage.emitter);
                }
                runner.fire(payload).await
            }
            None => servo_agent_sdk::HookOutcome::Continue,
        }
    }

    async fn elicit(
        &self,
        request: servo_agent_sdk::ElicitationRequest,
    ) -> servo_agent_sdk::ElicitationOutcome {
        match self.lineage.hosting.hooks.get() {
            Some(runner) => runner.elicit(request).await,
            None => {
                servo_agent_sdk::ElicitationOutcome::declined("policy", Some("no_owner".to_owned()))
            }
        }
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
            return Err(Error::Reentrant(format!(
                "session {} is running the command that asked",
                self.lineage.hosting.id
            )));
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
    // Here rather than in each host, so no composition root can forget it.
    if spec.model_role == servo_agent_sdk::ModelRole::Summarizer {
        session.omit_response_format();
    }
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
    lineage.emitter.commit(EventPayload::ChildSpawned {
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
    let child_redaction = session.redaction();
    let hooks = session.hook_runner();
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
                    redaction: Arc::new(Mutex::new(child_redaction)),
                    posture: None,
                    faults,
                    background: BackgroundSlot::from_option(
                        background.map(|service| service as Arc<dyn BackgroundProcesses>),
                    ),
                    hooks: HookService::default(),
                }
                .with_hook_runner(hooks),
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
    let _wake_listener = background.as_ref().map(|background| {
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
    let mut last;
    {
        let cancel = interrupt.child_token();
        let (outcome, reason) = turn(&mut session, &opening, &cancel).await;
        last = reason;
        // How the reply ended travels with it: a reply the output limit cut off, or
        // an interrupt stopped, is text the caller must not take for the answer.
        let end = match reason {
            TurnReason::Completed if session.last_reply_refused() => ReplyEnd::Refused,
            TurnReason::Completed if session.last_reply_truncated() => ReplyEnd::Truncated,
            TurnReason::Completed => ReplyEnd::Complete,
            TurnReason::Interrupted | TurnReason::Stopped | TurnReason::Error => {
                ReplyEnd::Interrupted
            }
        };
        let _ = started.send(outcome.map(|text| (text, end)));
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
                last = match session.send_developer(&input, Some(trigger), &cancel).await {
                    Ok(ran) => ran.reason,
                    Err(error) => {
                        session.emitter().commit(EventPayload::Warning {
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
        let running = turn(&mut session, &task, &cancel);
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
        last = reason;
        let _ = reply.send(outcome);
    }
    if let Some(background) = &background {
        background.set_wake_listener(None);
    }
    // A child whose last turn failed ended on an error, and its `session.end` hooks
    // are the one place that can see it: the plugin that asked already got the error.
    // Ending the session stops the commands it hosts and lets go of its writer, so
    // a handle the plugin still holds does not keep the log locked.
    let stopped = session.end(end_reason(last)).await;
    // A hook at that end that could not be written leaves the child's log short,
    // and only the frontend can report it: the answer to the plugin is already sent.
    match session.log_failure() {
        Some(error) => Some(crate::actor::unlogged(error)),
        None => stopped.err(),
    }
}

/// How a child that ended on `last` ended, for the hooks at its end.
pub(crate) fn end_reason(last: TurnReason) -> EndReason {
    match last {
        TurnReason::Error => EndReason::Error,
        TurnReason::Interrupted => EndReason::Interrupted,
        TurnReason::Completed | TurnReason::Stopped => EndReason::Completed,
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
            Message::Assistant { content, .. } => Some(content.clone()),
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
fn spec_json(spec: &ChildSpec, granted: &[String], redaction: &RedactionBoundary) -> Value {
    let mut map = Map::new();
    let task = redaction.redact_text(&spec.task);
    map.insert("task".to_owned(), Value::String(task));
    map.insert("commands".to_owned(), commands_json(&spec.commands));
    map.insert(
        "granted".to_owned(),
        Value::Array(
            granted
                .iter()
                .cloned()
                .map(Value::String)
                .collect::<Vec<_>>(),
        ),
    );
    if let Some(cwd) = &spec.cwd {
        map.insert("cwd".to_owned(), Value::String(cwd.display().to_string()));
    }
    if let Some(model) = &spec.model {
        map.insert("model".to_owned(), Value::String(model.clone()));
    }
    if spec.no_tools {
        map.insert("tools".to_owned(), Value::Bool(false));
    }
    if spec.model_role != servo_agent_sdk::ModelRole::Default {
        map.insert(
            "model_role".to_owned(),
            Value::String(spec.model_role.as_str().to_owned()),
        );
    }
    if let Some(system_prompt) = &spec.system_prompt {
        map.insert(
            "system_prompt".to_owned(),
            Value::String(redaction.redact_text(system_prompt)),
        );
    }
    map.insert("max_depth".to_owned(), Value::from(spec.max_depth));
    Value::Object(map)
}

/// A filter as one value: a bare string, or the object naming the names it keeps
/// or holds back, so a reader can tell `only` from `except` without a schema.
fn commands_json(commands: &CommandFilter) -> Value {
    let names = |names: &[String]| Value::Array(names.iter().cloned().map(Value::String).collect());
    match commands {
        CommandFilter::All => Value::String("all".to_owned()),
        CommandFilter::Only(only) => {
            let mut map = Map::new();
            map.insert("only".to_owned(), names(only));
            Value::Object(map)
        }
        CommandFilter::Except(except) => {
            let mut map = Map::new();
            map.insert("except".to_owned(), names(except));
            Value::Object(map)
        }
    }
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
pub fn granted_from(spec: &Value) -> Option<Vec<String>> {
    spec.get("granted")?
        .as_array()?
        .iter()
        .map(|name| Some(name.as_str()?.to_owned()))
        .collect()
}

/// The filter a recorded spec was started with, if it says one this build knows.
///
/// The reverse of [`commands_json`], and the read a session resumed on its own
/// makes: a child's own log names the session that started it, and that session's
/// log holds the spec it was asked for. Without reading it back, a child spawned
/// `only delegate` comes back from a resume holding every command its workspace
/// config loads -- and can hand them to children of its own.
///
/// `None` is a spec that names no filter: none recorded, a bare word that is not
/// `all`, or a shape this build does not read. The caller decides what that means,
/// because the answer that cannot grant more than the parent did is the caller's
/// to choose.
#[must_use]
pub fn commands_from(spec: &Value) -> Option<CommandFilter> {
    let names = |value: &Value| -> Option<Vec<String>> {
        value
            .as_array()?
            .iter()
            .map(|name| Some(name.as_str()?.to_owned()))
            .collect()
    };
    match spec.get("commands")? {
        Value::String(all) if all == "all" => Some(CommandFilter::All),
        Value::Object(map) => match (map.get("only"), map.get("except")) {
            (Some(only), None) => Some(CommandFilter::Only(names(only)?)),
            (None, Some(except)) => Some(CommandFilter::Except(names(except)?)),
            _ => None,
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    use async_trait::async_trait;
    use futures::StreamExt;
    use futures::stream::BoxStream;
    use servo_agent_sdk::{
        ContentPart, EventPayload, FinishReason, Message, ModelDelta, ModelRequest, PromptEnv,
        ReasoningEffort, TurnReason,
    };
    use servo_agent_sdk::{Contributions, EndReason, Provider};
    use tokio_util::sync::CancellationToken;

    use super::{
        ChildHost, ChildRequest, ChildSession, Children, CurrentSession, EXECUTING, Hosting,
        Lineage, ModelSelector, SessionHandle, answer_since, answered, commands_from,
        commands_json, end_reason, granted_from, spec_json, turn,
    };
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
        ) -> servo_agent_sdk::Result<servo_agent_sdk::WireRequest> {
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
            Ok(servo_agent_sdk::WireRequest {
                body: asked.into_bytes(),
            })
        }

        fn encoder_version(&self) -> u32 {
            0
        }

        async fn send(
            &self,
            wire: servo_agent_sdk::WireRequest,
            _cancel: CancellationToken,
        ) -> servo_agent_sdk::Result<BoxStream<'static, servo_agent_sdk::Result<ModelDelta>>>
        {
            let asked = String::from_utf8(wire.body).unwrap_or_default();
            // A task that starts with `hang:` is never answered: the turn waits for
            // its own cancellation, which a test then finds written down.
            // `cut:` stops at the output limit, and `partial:` says half a sentence
            // and then waits to be interrupted. `gate:` is answered normally, but
            // only once a test opens `GATE`.
            if asked.starts_with("cut:") {
                return Ok(futures::stream::iter(vec![
                    Ok(ModelDelta::Text {
                        text: "half a sent".to_owned(),
                    }),
                    Ok(ModelDelta::Finish {
                        finish_reason: FinishReason::new(FinishReason::LENGTH),
                        usage: servo_agent_sdk::Usage::default(),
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
                        Ok(ModelDelta::Text {
                            text: "I can't help with that".to_owned(),
                        }),
                        Ok(ModelDelta::Finish {
                            finish_reason: FinishReason::new(ending),
                            usage: servo_agent_sdk::Usage::default(),
                        }),
                    ])
                    .boxed());
                }
            }
            if asked.starts_with("partial:") {
                return Ok(futures::stream::iter(vec![Ok(ModelDelta::Text {
                    text: "half a sent".to_owned(),
                })])
                .chain(futures::stream::pending())
                .boxed());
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
                Ok(ModelDelta::Text {
                    text: format!("echo: {asked}"),
                }),
                Ok(ModelDelta::Finish {
                    finish_reason: FinishReason::new(FinishReason::STOP),
                    usage: servo_agent_sdk::Usage {
                        input_tokens: 0,
                        output_tokens: 0,
                        cached_tokens: None,
                        cache_write_tokens: None,
                        reasoning_tokens: None,
                    },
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
    impl servo_agent_sdk::Hook for Ended {
        fn point(&self) -> servo_agent_sdk::HookPoint {
            servo_agent_sdk::HookPoint::SessionEnd
        }

        async fn call(
            &self,
            event: &mut servo_agent_sdk::HookEvent<'_>,
            _ctx: &servo_agent_sdk::SessionCtx,
        ) -> servo_agent_sdk::Result<servo_agent_sdk::HookOutcome> {
            if let servo_agent_sdk::HookEvent::SessionEnd { session, .. } = event
                && let Ok(mut ended) = self.0.lock()
            {
                ended.push(session.session_id.to_string());
            }
            Ok(servo_agent_sdk::HookOutcome::Continue)
        }
    }

    /// Tells a test whether it still exists, through the channel it holds open
    /// the way the log sink holds the session's log lock.
    struct Holds(std::sync::mpsc::Sender<()>);

    impl EventSink for Holds {
        fn write(&self, _event: servo_agent_sdk::Event) -> std::io::Result<()> {
            let _ = self.0.send(());
            Ok(())
        }
    }

    /// Remembers the events committed to it.
    #[derive(Default)]
    struct Record(Mutex<Vec<servo_agent_sdk::EventPayload>>);

    impl EventSink for Record {
        fn write(&self, event: servo_agent_sdk::Event) -> std::io::Result<()> {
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
        parent: servo_agent_sdk::SessionId,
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
        ) -> servo_agent_sdk::Result<Session> {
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
                vec![servo_agent_sdk::RegisteredHook::new(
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
        hooks: Vec<servo_agent_sdk::RegisteredHook>,
        sink: std::sync::Arc<dyn crate::EventSink>,
    ) -> Session {
        session_named("sess_child", cwd, hooks, sink)
    }

    fn session_reasoning(
        cwd: &Path,
        hooks: Vec<servo_agent_sdk::RegisteredHook>,
        sink: std::sync::Arc<dyn crate::EventSink>,
        reasoning: crate::config::ReasoningProfile,
    ) -> Session {
        session_named_reasoning("sess_child", cwd, hooks, sink, reasoning)
    }

    fn session_named(
        id: &str,
        cwd: &Path,
        hooks: Vec<servo_agent_sdk::RegisteredHook>,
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
        hooks: Vec<servo_agent_sdk::RegisteredHook>,
        sink: std::sync::Arc<dyn crate::EventSink>,
        reasoning: crate::config::ReasoningProfile,
    ) -> Session {
        Session::start(
            crate::SessionSettings {
                session_id: id.into(),
                parent_id: None,
                depth: 0,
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
            crate::prompt::render(
                &PromptEnv::new("linux", "x86_64", ".", "2026-12-09"),
                &Contributions::default(),
                &[],
                SYSTEM_PROMPT_WARN_LIMIT,
            ),
            std::sync::Arc::new(Echo),
            Shell::new(
                std::sync::Arc::new(LocalExecutor::new()),
                ShellSettings::new(cwd),
            ),
            Emitter::new(sink),
        )
    }

    fn handle(cwd: &Path, depth: u8) -> (std::sync::Arc<dyn SessionHandle>, std::sync::Arc<Host>) {
        let (handle, host, _children) = handle_with(cwd, depth, Children::new());
        (handle, host)
    }

    fn handle_with(
        cwd: &Path,
        depth: u8,
        children: Children,
    ) -> (
        std::sync::Arc<dyn SessionHandle>,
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
                servo_agent_sdk::ChildSpec::new("say it")
                    .with_model_role(servo_agent_sdk::ModelRole::Summarizer),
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
            .spawn(servo_agent_sdk::ChildSpec::new("say it"))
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
        let parent_reasoning =
            crate::child::ReasoningSelector::new(servo_agent_sdk::ReasoningInfo {
                effort: Some("high".to_owned()),
                supported: vec!["low".to_owned(), "high".to_owned()],
            });
        let parent = CurrentSession::handle(
            Hosting::new("sess_parent".into(), 0, &dir)
                .with_identity(Identity::created())
                .with_reasoning(parent_reasoning.clone()),
            host,
            Emitter::new(Arc::new(DiscardEvents)),
            Children::new(),
        );
        let spawned = parent
            .spawn(servo_agent_sdk::ChildSpec::new("inspect"))
            .await
            .expect("the child starts");
        assert_eq!(
            parent_reasoning.get(),
            servo_agent_sdk::ReasoningInfo {
                effort: Some("high".to_owned()),
                supported: vec!["low".to_owned(), "high".to_owned()],
            },
            "the parent's surface was not changed"
        );
        assert_eq!(
            spawned.session.reasoning(),
            servo_agent_sdk::ReasoningInfo {
                effort: Some("medium".to_owned()),
                supported: vec!["low".to_owned(), "medium".to_owned(), "high".to_owned(),],
            },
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
            .spawn(servo_agent_sdk::ChildSpec::new("go"))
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
        let path =
            std::env::temp_dir().join(format!("servo-{name}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&path).expect("the temp directory can be made");
        path
    }

    /// A child is a turn of another session waiting on this one, so asking it would
    /// deadlock. The handle says so instead.
    #[tokio::test]
    async fn the_session_hosting_the_command_refuses_to_be_asked() {
        let dir = tempdir("child-reentrant");
        let (handle, _host) = handle(&dir, 0);
        let err = handle.ask("what now").await.unwrap_err();
        assert!(
            matches!(err, servo_agent_sdk::Error::Reentrant(_)),
            "{err:?}"
        );
        std::fs::remove_dir_all(&dir).ok();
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
            .spawn(servo_agent_sdk::ChildSpec::new("read the tests"))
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
            matches!(refused, Err(servo_agent_sdk::Error::Reentrant(_))),
            "{refused:?}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Running a command for a person is a frontend's call. The handle a command
    /// runs with, and the one it gets for a child it started, keep the refusal the
    /// trait gives, so nothing the model started can reach it.
    #[tokio::test]
    async fn the_handles_a_command_holds_refuse_to_run_a_command_for_a_person() {
        let dir = tempdir("child-no-shell");
        let (handle, _host) = handle(&dir, 0);
        let spawned = handle
            .spawn(servo_agent_sdk::ChildSpec::new("read the tests"))
            .await
            .expect("the child starts");

        for (name, held) in [("its own", &handle), ("a child's", &spawned.session)] {
            let refused = held.run_shell("echo hi").await;
            assert!(
                matches!(&refused, Err(servo_agent_sdk::Error::Other(message)) if message.contains("cannot run a shell command")),
                "{name} handle: {refused:?}"
            );
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    struct Observed(Arc<AtomicBool>);

    #[async_trait]
    impl servo_agent_sdk::Hook for Observed {
        fn point(&self) -> servo_agent_sdk::HookPoint {
            servo_agent_sdk::HookPoint::UserMessage
        }

        async fn call(
            &self,
            event: &mut servo_agent_sdk::HookEvent<'_>,
            _ctx: &servo_agent_sdk::SessionCtx,
        ) -> servo_agent_sdk::Result<servo_agent_sdk::HookOutcome> {
            if matches!(event, servo_agent_sdk::HookEvent::Observed { .. }) {
                self.0.store(true, Ordering::SeqCst);
            }
            Ok(servo_agent_sdk::HookOutcome::Continue)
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
        ) -> servo_agent_sdk::Result<Session> {
            Ok(session_with(
                &self.cwd.join(request.depth.to_string()),
                vec![servo_agent_sdk::RegisteredHook::new(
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
            .spawn(servo_agent_sdk::ChildSpec::new("go"))
            .await
            .expect("the child starts");

        spawned
            .session
            .fire_hook(servo_agent_sdk::HookPayload::new(
                servo_agent_sdk::HookPoint::UserMessage,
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
            .spawn(servo_agent_sdk::ChildSpec::new("read the tests"))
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
            .spawn(servo_agent_sdk::ChildSpec::new("first"))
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
            .spawn(servo_agent_sdk::ChildSpec::new("go"))
            .await
            .expect("the child starts");
        let payloads = record.payloads();
        assert_eq!(payloads.len(), 1, "{payloads:?}");
        match &payloads[0] {
            EventPayload::ChildSpawned {
                child_id,
                kind,
                spec,
            } => {
                assert_eq!(child_id.as_str(), spawned.session.id().as_str());
                assert_eq!(*kind, servo_agent_sdk::ChildKind::Child);
                assert_eq!(spec["task"], "go");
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
            .spawn(servo_agent_sdk::ChildSpec::new("go"))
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
        impl servo_agent_sdk::HookRunner for Bookkeeping {
            async fn fire(
                &self,
                _payload: servo_agent_sdk::HookPayload,
            ) -> servo_agent_sdk::HookOutcome {
                self.0.commit(EventPayload::Warning {
                    code: "bookkeeping".to_owned(),
                    message: "hook ran".to_owned(),
                });
                servo_agent_sdk::HookOutcome::Continue
            }

            async fn elicit(
                &self,
                _request: servo_agent_sdk::ElicitationRequest,
            ) -> servo_agent_sdk::ElicitationOutcome {
                servo_agent_sdk::ElicitationOutcome::declined("policy", Some("no_owner".to_owned()))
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
            .fire_hook(servo_agent_sdk::HookPayload::new(
                servo_agent_sdk::HookPoint::WorktreeCreate,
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
            .fire_hook(servo_agent_sdk::HookPayload::new(
                servo_agent_sdk::HookPoint::WorktreeCreate,
            ))
            .await;

        assert!(matches!(outcome, servo_agent_sdk::HookOutcome::Continue));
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
            .spawn(servo_agent_sdk::ChildSpec::new("go"))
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
        let spec = servo_agent_sdk::ChildSpec::new("too deep");
        let err = handle.spawn(spec).await.unwrap_err();
        match err {
            servo_agent_sdk::Error::Invalid(message) => {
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
        let spec = servo_agent_sdk::ChildSpec::new("deeper").with_max_depth(255);
        let err = handle.spawn(spec).await.unwrap_err();
        match err {
            servo_agent_sdk::Error::Invalid(message) => {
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
            .spawn(servo_agent_sdk::ChildSpec::new("first"))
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
        fn write(&self, _event: servo_agent_sdk::Event) -> std::io::Result<()> {
            Err(std::io::Error::other("the parent's log was closed"))
        }
    }

    /// Panics at the end, which the chain turns into a `plugin.error`.
    struct FaultsAtEnd;

    #[async_trait]
    impl servo_agent_sdk::Hook for FaultsAtEnd {
        fn point(&self) -> servo_agent_sdk::HookPoint {
            servo_agent_sdk::HookPoint::SessionEnd
        }

        async fn call(
            &self,
            _event: &mut servo_agent_sdk::HookEvent<'_>,
            _ctx: &servo_agent_sdk::SessionCtx,
        ) -> servo_agent_sdk::Result<servo_agent_sdk::HookOutcome> {
            panic!("the teardown hook panicked")
        }
    }

    /// Refuses the one event a faulty teardown produces, so the child's log is
    /// missing what went wrong at its end.
    struct RefusesErrors;

    impl EventSink for RefusesErrors {
        fn write(&self, event: servo_agent_sdk::Event) -> std::io::Result<()> {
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
        ) -> servo_agent_sdk::Result<Session> {
            Ok(session_with(
                &self.0.join(request.depth.to_string()),
                vec![servo_agent_sdk::RegisteredHook::new(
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

    /// A plugin that gives up on a spawn (its hook timed out, its turn was
    /// interrupted) drops the future; the child it was building the answer for stops
    /// its turn rather than running on, with nobody to read the result.
    #[tokio::test]
    async fn dropping_a_spawn_stops_the_child_it_started() {
        let dir = tempdir("child-spawn-dropped");
        let (handle, _host) = handle(&dir, 0);

        let abandoned = tokio::time::timeout(
            std::time::Duration::from_millis(300),
            handle.spawn(servo_agent_sdk::ChildSpec::new("hang: summarize")),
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
            .spawn(servo_agent_sdk::ChildSpec::new("first"))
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
            .spawn(servo_agent_sdk::ChildSpec::new("first"))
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
    impl servo_agent_sdk::Hook for EndedBecause {
        fn point(&self) -> servo_agent_sdk::HookPoint {
            servo_agent_sdk::HookPoint::SessionEnd
        }

        async fn call(
            &self,
            event: &mut servo_agent_sdk::HookEvent<'_>,
            _ctx: &servo_agent_sdk::SessionCtx,
        ) -> servo_agent_sdk::Result<servo_agent_sdk::HookOutcome> {
            if let servo_agent_sdk::HookEvent::SessionEnd { reason, .. } = event
                && let Ok(mut ends) = self.0.lock()
            {
                ends.push(*reason);
            }
            Ok(servo_agent_sdk::HookOutcome::Continue)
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
        ) -> servo_agent_sdk::Result<Session> {
            Ok(session_with(
                &self.cwd.join(request.depth.to_string()),
                vec![servo_agent_sdk::RegisteredHook::new(
                    "reasons",
                    std::sync::Arc::new(EndedBecause(std::sync::Arc::clone(&self.ends))),
                )],
                self.record.clone(),
            ))
        }
    }

    /// A session to spawn children from, with what they log and how they end.
    fn logging_handle(
        cwd: &Path,
    ) -> (
        std::sync::Arc<dyn SessionHandle>,
        std::sync::Arc<Record>,
        Ends,
    ) {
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
            .spawn(servo_agent_sdk::ChildSpec::new("first"))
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
            .spawn(servo_agent_sdk::ChildSpec::new("first"))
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
        .expect(
            "the child never answered the next ask: the turn of the dropped ask is still running",
        )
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
            .spawn(servo_agent_sdk::ChildSpec::new("first"))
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

    /// The child is not ended by the turn that was interrupted for it: it ends when
    /// the last handle on it goes, and its `session.end` hooks are told how its last
    /// turn ended, as for any other.
    #[tokio::test]
    async fn a_child_whose_last_ask_was_dropped_ends_as_interrupted_when_its_handle_goes() {
        let dir = tempdir("child-ask-dropped-ends");
        let (handle, _record, ends) = logging_handle(&dir);
        let spawned = handle
            .spawn(servo_agent_sdk::ChildSpec::new("first"))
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
            .spawn(servo_agent_sdk::ChildSpec::new("say it"))
            .await
            .expect("spawned");
        assert_eq!(whole.end, servo_agent_sdk::ReplyEnd::Complete);

        let cut = handle
            .spawn(servo_agent_sdk::ChildSpec::new("cut: say it"))
            .await
            .expect("a reply that hit the limit is still a reply");
        assert_eq!(cut.reply, "half a sent");
        assert_eq!(cut.end, servo_agent_sdk::ReplyEnd::Truncated);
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
                .spawn(servo_agent_sdk::ChildSpec::new(task))
                .await
                .expect("a refusal is still a reply");

            assert_eq!(spawned.reply, "I can't help with that", "{task}");
            assert_eq!(spawned.end, servo_agent_sdk::ReplyEnd::Refused, "{task}");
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
            .spawn(servo_agent_sdk::ChildSpec::new("partial: say it"))
            .await
            .expect("what arrived is still returned");

        assert_eq!(interrupted.reply, "half a sent");
        assert_eq!(interrupted.end, servo_agent_sdk::ReplyEnd::Interrupted);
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
            .spawn(servo_agent_sdk::ChildSpec::new("too late"))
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
            .spawn(servo_agent_sdk::ChildSpec::new("go"))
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
            .spawn(servo_agent_sdk::ChildSpec::new("first"))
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
        let redaction = RedactionBoundary::new(Some(Arc::new(KnownRedactor)), None)
            .with_seeds(["sk-inherited"]);
        let handle = CurrentSession::handle(
            Hosting::new("sess_parent".into(), 0, &dir)
                .with_identity(Identity::created())
                .with_redaction(redaction),
            host.clone(),
            Emitter::new(std::sync::Arc::new(DiscardEvents)),
            Children::new(),
        );
        handle
            .spawn(servo_agent_sdk::ChildSpec::new("go"))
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
            .spawn(servo_agent_sdk::ChildSpec::new("first"))
            .await
            .expect("the child starts");
        let grandchild = spawned
            .session
            .spawn(servo_agent_sdk::ChildSpec::new("second"))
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
                content: "old".to_owned(),
                tool_calls: Vec::new(),
                reasoning: None,
                name: None,
                reasoning_details: None,
                reasoning_field: None,
            },
            Message::user("second"),
            Message::Assistant {
                content: "new".to_owned(),
                tool_calls: Vec::new(),
                reasoning: None,
                name: None,
                reasoning_details: None,
                reasoning_field: None,
            },
        ];
        assert_eq!(answer_since(&messages, 0).as_deref(), Some("new"));
        assert_eq!(answer_since(&messages, 2).as_deref(), Some("new"));
        assert_eq!(
            answer_since(&messages, 4),
            None,
            "a turn that committed nothing has no answer, not the one before it"
        );
        assert_eq!(
            answer_since(&messages, 2),
            Some("new".to_owned()),
            "a turn asked later must not answer with an earlier one"
        );
        assert_eq!(
            answer_since(&[messages[0].clone()], 0),
            None,
            "a turn a hook stopped asked nothing, so it has no answer"
        );
    }

    struct GivenRedactor;

    impl servo_agent_sdk::Redactor for GivenRedactor {
        fn id(&self) -> &str {
            "given"
        }

        fn redact(&self, text: &str, _: &[String]) -> servo_agent_sdk::Redaction {
            if text.contains("sk-secret") {
                servo_agent_sdk::Redaction {
                    text: text.replace("sk-secret", "[redacted]"),
                    count: 1,
                }
            } else {
                servo_agent_sdk::Redaction::unchanged(text)
            }
        }
    }

    struct KnownRedactor;

    impl servo_agent_sdk::Redactor for KnownRedactor {
        fn id(&self) -> &str {
            "known"
        }

        fn redact(&self, text: &str, known: &[String]) -> servo_agent_sdk::Redaction {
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
            servo_agent_sdk::Redaction {
                text: output,
                count,
            }
        }
    }

    #[test]
    fn a_child_spec_is_logged_redacted() {
        let boundary = RedactionBoundary::new(Some(Arc::new(GivenRedactor)), None);
        let spec = servo_agent_sdk::ChildSpec::new("use sk-secret please")
            .with_system_prompt("also sk-secret")
            .with_commands(servo_agent_sdk::CommandFilter::Only(vec![
                "hello".to_owned(),
            ]));
        let logged = spec_json(&spec, &["hello".to_owned()], &boundary);
        assert_eq!(logged["task"], "use [redacted] please");
        assert_eq!(logged["system_prompt"], "also [redacted]");
        assert_eq!(logged["commands"], serde_json::json!({"only": ["hello"]}));
    }

    #[test]
    fn a_child_spec_is_logged_in_the_shape_a_reader_can_use() {
        let spec = servo_agent_sdk::ChildSpec::new("look")
            .with_system_prompt("be brief")
            .with_commands(servo_agent_sdk::CommandFilter::Only(vec![
                "hello".to_owned(),
            ]))
            .with_cwd("./sub")
            .with_max_depth(3);
        let logged = spec_json(&spec, &["hello".to_owned()], &RedactionBoundary::default());
        assert_eq!(
            logged,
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
            commands_json(&servo_agent_sdk::CommandFilter::All),
            serde_json::json!("all")
        );
        let only = servo_agent_sdk::CommandFilter::Only(vec!["hello".to_owned()]);
        assert_eq!(commands_json(&only), serde_json::json!({"only": ["hello"]}));
        let except = servo_agent_sdk::CommandFilter::Except(vec!["job".to_owned()]);
        assert_eq!(
            commands_json(&except),
            serde_json::json!({"except": ["job"]})
        );
    }

    #[test]
    fn a_logged_filter_reads_back_as_the_one_that_was_logged() {
        for filter in [
            servo_agent_sdk::CommandFilter::All,
            servo_agent_sdk::CommandFilter::Only(vec!["hello".to_owned()]),
            servo_agent_sdk::CommandFilter::Except(vec!["job".to_owned()]),
            servo_agent_sdk::CommandFilter::Only(Vec::new()),
        ] {
            let spec = servo_agent_sdk::ChildSpec::new("go").with_commands(filter.clone());
            assert_eq!(
                commands_from(&spec_json(&spec, &[], &RedactionBoundary::default())),
                Some(filter)
            );
        }

        // A spec that says nothing this build reads is not read as `all`: the
        // caller would be granting what it could not see.
        assert_eq!(commands_from(&serde_json::json!({})), None);
        assert_eq!(
            commands_from(&serde_json::json!({"commands": "some"})),
            None
        );
        assert_eq!(
            commands_from(&serde_json::json!({"commands": {"only": "x"}})),
            None
        );
        assert_eq!(
            commands_from(&serde_json::json!({"commands": {"only": ["x"], "except": ["y"]}})),
            None
        );
    }

    #[test]
    fn a_logged_grant_reads_back_as_the_set_the_child_was_given() {
        let spec = servo_agent_sdk::ChildSpec::new("go");
        let logged = spec_json(
            &spec,
            &["hello".to_owned(), "delegate".to_owned()],
            &RedactionBoundary::default(),
        );
        assert_eq!(
            granted_from(&logged),
            Some(vec!["hello".to_owned(), "delegate".to_owned()]),
            "an `all` filter can still have granted a narrower set"
        );
        assert_eq!(
            granted_from(&serde_json::json!({"commands": "all"})),
            None,
            "a log written before the grant was recorded falls back to the filter"
        );
        assert_eq!(
            granted_from(&serde_json::json!({"granted": ["hello", 1]})),
            None,
            "a grant this build cannot read is not read as an empty one"
        );
    }

    /// The message a handle that may not be driven gives for any call that would
    /// drive it.
    fn reentrant<T>(result: servo_agent_sdk::Result<T>) -> String {
        match result {
            Err(servo_agent_sdk::Error::Reentrant(message)) => message,
            other => panic!("expected a reentrant refusal, got {:?}", other.is_ok()),
        }
    }

    /// The message a child handle gives, which is a different refusal: a child is
    /// driven by its ask, not by a surface.
    fn not_a_surface<T>(result: servo_agent_sdk::Result<T>) -> String {
        match result {
            Err(servo_agent_sdk::Error::Invalid(message)) => message,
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
        }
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
        model.set("after");
        assert_eq!(hosting.model().get(), "after");
        assert_eq!(
            Hosting::new("sess_plain".into(), 0, "/work").model().get(),
            "",
            "a record built by hand asks the default model"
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

    /// A handle inside a command names the session it runs in and cannot drive it:
    /// every call that would need the session's own turn is the same reentrancy
    /// the ask is refused for.
    #[tokio::test]
    async fn a_handle_inside_a_command_names_its_session_and_cannot_drive_it() {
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

        for refusal in [
            reentrant(current.send("hi").await),
            reentrant(current.subscribe(None).await),
            reentrant(current.snapshot().await),
            reentrant(current.interrupt().await),
            reentrant(current.wait_idle().await),
            reentrant(current.set_model("other/model").await),
            reentrant(current.set_reasoning(Some("high")).await),
        ] {
            assert!(
                refusal.starts_with("session sess_parent is running the command that asked"),
                "{refusal}"
            );
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    /// What a session publishes about its context: two messages and a request that
    /// used 900 of 8000 tokens.
    fn published_context() -> servo_agent_sdk::ContextInfo {
        servo_agent_sdk::ContextInfo {
            entries: vec![
                servo_agent_sdk::ContextEntry {
                    id: "msg_1".into(),
                    role: "user",
                    bytes: 12,
                    steered: false,
                },
                servo_agent_sdk::ContextEntry {
                    id: "msg_2".into(),
                    role: "assistant",
                    bytes: 40,
                    steered: false,
                },
            ],
            last_input_tokens: Some(900),
            limit: Some(8000),
            edits: Vec::new(),
            prompt_cache: false,
            rejected_for_length: false,
        }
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
            .edit_context(servo_agent_sdk::ContextEdit::pin(vec!["msg_1".into()]))
            .await
            .expect("a held message can be pinned");
        let after = current.context().await.expect("the context is readable");
        assert_eq!(
            after.edits,
            [servo_agent_sdk::ContextEdit::pin(vec!["msg_1".into()])]
        );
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
            servo_agent_sdk::ContextEdit::drop_messages(vec!["msg_9".into()]),
            servo_agent_sdk::ContextEdit::drop_messages(Vec::new()),
            servo_agent_sdk::ContextEdit::summarize(vec!["msg_1".into()], " "),
        ] {
            let refused = current.edit_context(edit).await.unwrap_err();
            assert!(
                matches!(refused, servo_agent_sdk::Error::Invalid(_)),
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
            .edit_context(servo_agent_sdk::ContextEdit::summarize(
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
            fn write(&self, _: servo_agent_sdk::Event) -> std::io::Result<()> {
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
            .edit_context(servo_agent_sdk::ContextEdit::pin(vec!["msg_1".into()]))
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
                hosting: Hosting::new("sess_parent".into(), 0, &dir)
                    .with_identity(Identity::pending()),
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
            fn write(&self, _: servo_agent_sdk::Event) -> std::io::Result<()> {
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

    /// A conversation the session published: a task, a reply that ran one command,
    /// its result, and a later question.
    fn published_transcript() -> Vec<(servo_agent_sdk::MsgId, Message)> {
        vec![
            ("msg_2".into(), Message::user("fix the build")),
            (
                "msg_4".into(),
                Message::Assistant {
                    content: "running it".to_owned(),
                    tool_calls: vec![servo_agent_sdk::ToolCall {
                        call_id: "call_1".into(),
                        name: "bash".to_owned(),
                        arguments_raw: r#"{"command":"cargo build"}"#.to_owned(),
                    }],
                    reasoning: None,
                    name: None,
                    reasoning_details: None,
                    reasoning_field: None,
                },
            ),
            (
                "msg_5".into(),
                Message::Tool {
                    tool_call_id: "call_1".into(),
                    content: "exit=0\nFinished".to_owned(),
                },
            ),
            ("msg_6".into(), Message::user("and the tests?")),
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
    /// shortened so one noisy command cannot fill a summarizer's window alone.
    #[tokio::test]
    async fn reading_context_refuses_an_unknown_id_and_shortens_a_long_result() {
        let dir = tempdir("child-context-text-edge");
        let current = current_with_transcript(&dir);
        let refused = current.context_text(&["msg_99".into()]).await.unwrap_err();
        assert!(refused.to_string().contains("msg_99"), "{refused}");

        let shared = super::SharedContext::default();
        shared.sync_transcript(&[
            ("msg_2".into(), Message::user("go")),
            (
                "msg_3".into(),
                Message::developer("a background job settled"),
            ),
            (
                "msg_4".into(),
                Message::Assistant {
                    content: String::new(),
                    tool_calls: vec![servo_agent_sdk::ToolCall {
                        call_id: "call_1".into(),
                        name: "bash".to_owned(),
                        arguments_raw: "{}".to_owned(),
                    }],
                    reasoning: None,
                    name: None,
                    reasoning_details: None,
                    reasoning_field: None,
                },
            ),
            (
                "msg_5".into(),
                Message::Tool {
                    tool_call_id: "call_1".into(),
                    content: "x".repeat(50_000),
                },
            ),
        ]);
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
        assert!(text.contains("more bytes"), "says it cut: {text}");
        std::fs::remove_dir_all(&dir).ok();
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
        let (asks, _kept) = tokio::sync::mpsc::unbounded_channel();
        let child = ChildSession {
            lineage: lineage(&dir),
            asks,
        };

        assert!(child.context().await.is_err());
        assert!(
            child
                .edit_context(servo_agent_sdk::ContextEdit::pin(vec!["msg_1".into()]))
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
        let (asks, _kept) = tokio::sync::mpsc::unbounded_channel();
        let child = ChildSession {
            lineage: lineage(&dir),
            asks,
        };
        assert_eq!(child.id().as_str(), "sess_parent");
        assert_eq!(child.depth(), 1);
        assert_eq!(
            format!("{child:?}"),
            "ChildSession { id: SessionId(\"sess_parent\"), depth: 1, .. }"
        );

        for message in [
            not_a_surface(child.send("hi").await),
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
        let (asks, mut rx) = tokio::sync::mpsc::unbounded_channel::<super::Ask>();
        let child = ChildSession {
            lineage: lineage(&dir),
            asks,
        };
        let answering = tokio::spawn(async move {
            let super::Ask::User { reply, .. } = rx.recv().await.expect("the ask arrives") else {
                panic!("an ask is queued as a user ask");
            };
            drop(reply);
        });
        assert_eq!(
            child.ask("anybody there").await.unwrap_err().to_string(),
            "session sess_parent is gone"
        );
        answering.await.expect("the task finishes");

        let (gone, closed) = tokio::sync::mpsc::unbounded_channel();
        drop(closed);
        let closed = ChildSession {
            lineage: lineage(&dir),
            asks: gone,
        };
        assert_eq!(
            closed.ask("anybody there").await.unwrap_err().to_string(),
            "session sess_parent is gone",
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
            .spawn(servo_agent_sdk::ChildSpec::new("too late"))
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
        ) -> servo_agent_sdk::Result<Session> {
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
        let (outcome, reason) =
            turn(&mut session, "read the tests", &CancellationToken::new()).await;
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
        let id = servo_agent_sdk::SessionId::from("sess_child");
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
            answer_since(&messages, 2).as_deref(),
            Some("second answer"),
            "an earlier turn's answer is not this turn's"
        );
        assert_eq!(answer_since(&messages, 0).as_deref(), Some("second answer"));

        let asked_nothing = vec![
            Message::user("first"),
            Message::assistant("first answer"),
            Message::user("second"),
        ];
        assert_eq!(
            answer_since(&asked_nothing, 2),
            None,
            "a turn the model has not answered has no answer yet"
        );
        assert_eq!(
            answer_since(&messages, 9),
            None,
            "a turn that is not in the transcript has no answer"
        );
    }

    /// What a child was started with is written down as the log records it,
    /// including the model and directory it was given.
    #[test]
    fn a_child_started_with_a_model_records_it() {
        let spec = servo_agent_sdk::ChildSpec::new("go")
            .with_model("local/qwen3")
            .with_cwd("/tmp/child");
        let logged = spec_json(&spec, &[], &RedactionBoundary::default());
        assert_eq!(logged["task"], "go");
        assert_eq!(logged["model"], "local/qwen3");
        assert_eq!(logged["cwd"], "/tmp/child");

        let bare = spec_json(
            &servo_agent_sdk::ChildSpec::new("go"),
            &[],
            &RedactionBoundary::default(),
        );
        assert_eq!(
            bare.get("model"),
            None,
            "a child that inherited the model records none of its own"
        );
    }

    /// A role is recorded by name so a reader of the parent's log can tell why a
    /// child ran on another model; the default role is the absence of one.
    #[test]
    fn a_child_started_without_tools_records_that() {
        let bare = servo_agent_sdk::ChildSpec::new("go").without_tools();
        let logged = spec_json(&bare, &[], &RedactionBoundary::default());
        assert_eq!(logged["tools"], false);
        let normal = spec_json(
            &servo_agent_sdk::ChildSpec::new("go"),
            &[],
            &RedactionBoundary::default(),
        );
        assert_eq!(normal.get("tools"), None);
    }

    #[test]
    fn a_child_started_on_a_role_records_the_role_and_the_default_records_none() {
        let summarizer = servo_agent_sdk::ChildSpec::new("go")
            .with_model_role(servo_agent_sdk::ModelRole::Summarizer);
        let logged = spec_json(&summarizer, &[], &RedactionBoundary::default());
        assert_eq!(logged["model_role"], "summarizer");

        let default = spec_json(
            &servo_agent_sdk::ChildSpec::new("go"),
            &[],
            &RedactionBoundary::default(),
        );
        assert_eq!(default.get("model_role"), None);
    }
}
