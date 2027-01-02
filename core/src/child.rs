//! Handles on a session: the one a command runs inside, and the ones it starts.
//!
//! A command is invoked from inside a turn, so the session that hosts it cannot
//! answer another turn while it waits for that command: the handle it is given says
//! so instead of deadlocking. A child is a session of its own, so its handle can be
//! asked for a turn, and every turn it runs is serialized by the task that owns it.
//! Dropping the handle ends the child, which is what fires its `session.end` hooks;
//! so does the process ending, which is why `Children` outlives every handle.

use std::collections::BTreeMap;
use std::fmt::{self, Write as _};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use async_trait::async_trait;
use futures::FutureExt as _;
use servo_agent_plugin_sdk::paths::PLUGIN_STATE_DIR;
use servo_agent_plugin_sdk::{
    AgentInfo, AgentLoad, AgentProgram, Assignment, AutomationRun, BackgroundProcesses,
    ChildHandle, ChildSpec, CommandFilter, EndReason, Error, EventStream, Executor, HoldRequest,
    HostedJob, HostedWork, JobPost, LineOutcome, ModelInfo, OwnChoice, OwnModel, OwnTurn,
    PastSessions, PluginLine, ProgramLaunch, ProgramPlace, ProgramVersion, ProjectHold,
    QuestionReply, QuestionRequest, ReasoningInfo, Result, SessionDriver, SessionError, SessionOps,
    SessionRef, SharedWorktree, Spawned, StartRequest, StayOpen, SummarizerReply,
    SummarizerRequest, Told, TurnOutcome, Warning, WorkOrigin, WorktreeLeft,
};
use servo_agent_plugin_sdk::{
    AgentWorktree, AskingAgent, ChildKind, ChildSpawnSpec, CommittedPayload, ContextEdit,
    ContextInfo, Event, ForkTake, Message, MsgId, PromptReport, SessionId, SessionSnapshot,
    TranscriptEntry, TurnId, TurnReason,
};
use tokio::sync::{Notify, watch};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::actor::OwnWork;
use crate::agents::{AgentTable, AgentWork};
use crate::events::{Emitter, Fanout};
use crate::exec::{Hold, ReadOnly};
use crate::metering::Meter;
use crate::others::Others;
use crate::own_model::Own;
use crate::past::Past;
use crate::permissions::{Permissions, Surroundings, files_to_give};
use crate::plugins::RedactionBoundary;
use crate::sealed::Sealed;
use crate::session::{Identity, LineHost, OffersAsked, Session};
use crate::side_request::{Summarizer, ask_summarizer};
use crate::store::SessionStore;
use crate::title::chosen_title;
use crate::tree::{History, Seat, Tree};
use crate::view::StoredConversation;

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
    /// Where it sits among the sessions it is started below, for its [`Hosting`].
    pub place: Place,
}

/// What a line of `bash` can run in a session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Reach {
    /// What its permissions let through, as in a session of a person who codes.
    #[default]
    Any,
    /// The same, and without a question the commands of the session, which a program offered.
    Offered,
}

/// Where a session sits: the tree it is part of, its slot there, and its own agents.
#[derive(Clone, Debug, Default)]
pub struct Place {
    /// The scheduler every session of the tree shares.
    pub tree: Tree,
    /// Its place in that tree when it is an agent. A session nobody queued has none
    /// and never waits for a slot.
    pub seat: Option<Seat>,
    /// The agents it starts, and its mail.
    pub agents: AgentTable,
    /// Whether it never has write access to its project. [`is_read_only`](Self::is_read_only)
    /// also counts a plugin that holds the project.
    pub read_only: bool,
    /// Whether a plugin holds the project now.
    pub hold: Arc<Hold>,
    /// The one command that its model can run, when it was started like that.
    pub only_command: Option<Arc<str>>,
    /// What a line of its `bash` can run.
    pub reach: Reach,
    /// The depth it was itself held to when it was started. `None` for a top session.
    pub max_depth: Option<u8>,
    /// What the top session calls it, when it is an agent with only agents above it.
    /// Its permission questions are put to the owner under this name.
    pub agent: Option<AskingAgent>,
    /// The session at the top of the tree, when that is another one.
    pub top: Option<TopSession>,
    /// What it works for, when that is not the session it was started from.
    pub assignment: Option<Assignment>,
    /// Whether the running turn read text that came from somewhere else than the owner.
    pub outside: Arc<AtomicBool>,
    /// The automation whose run is at work in it, which is not always the one that started
    /// the session.
    pub(crate) automation: Arc<Mutex<Option<AutomationRun>>>,
    /// Whether a run is at work whose commands get no network. Its agents share it.
    pub offline: Arc<AtomicBool>,
    /// What it does for a plugin rather than for a person or the model.
    pub(crate) own: OwnWork,
}

/// The session that a surface has open, as the ones below it know it.
#[derive(Clone, Debug)]
pub struct TopSession {
    id: SessionId,
    /// Its directory in the store, when it has one.
    dir: Option<PathBuf>,
}

impl TopSession {
    fn plugin_dir(&self, plugin: &str) -> Option<PathBuf> {
        let dir = self.dir.as_ref()?;
        Some(dir.join(PLUGIN_STATE_DIR).join(plugin))
    }
}

impl Place {
    /// Whether it has no write access to its project now.
    #[must_use]
    pub fn is_read_only(&self) -> bool {
        self.read_only || self.hold.is_on()
    }

    /// The same, to ask again later.
    pub(crate) fn writes(&self) -> ReadOnly {
        ReadOnly {
            always: self.read_only,
            hold: Arc::clone(&self.hold),
        }
    }

    /// The automation whose run is at work in it.
    pub(crate) fn automation(&self) -> Option<AutomationRun> {
        self.running_automation().clone()
    }

    pub(crate) fn set_automation(&self, automation: Option<AutomationRun>) {
        *self.running_automation() = automation;
    }

    fn running_automation(&self) -> MutexGuard<'_, Option<AutomationRun>> {
        self.automation
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// An agent's session to open, for the first time or again.
#[derive(Debug)]
pub struct AgentOpen<'a> {
    pub child: ChildRequest<'a>,
    /// What the log of the session that started it says it may do.
    pub recorded: &'a ChildSpawnSpec,
    /// Its session, when it has one to go on with.
    pub session: Option<&'a SessionId>,
}

/// An agent's session, ready to be driven.
#[derive(Debug)]
pub struct OpenedAgent {
    pub session: Session,
    /// What its events go through, holding what its log already had.
    pub fanout: Arc<Fanout>,
    /// Lines it reads before its first request, for what its prompt could not say.
    pub notes: Vec<String>,
}

/// What had to exist before an agent could be queued.
#[derive(Clone, Debug, Default)]
pub struct AgentSetup {
    /// The worktree it will work in, whose branch and starting commit exist.
    pub worktree: Option<AgentWorktree>,
    /// Whether nothing will hold it to read-only, which the owner allowed.
    pub unenforced: bool,
    /// Lines for whoever started it.
    pub notes: Vec<String>,
}

/// What a line runs in that is not in the folder of its session.
#[derive(Clone)]
pub struct LinePlace {
    /// The folder.
    pub dir: PathBuf,
    /// Confines it as the commands of a session that works there.
    pub executor: Arc<dyn Executor>,
}

impl fmt::Debug for LinePlace {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LinePlace")
            .field("dir", &self.dir)
            .finish_non_exhaustive()
    }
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

    /// Check that an agent can be started as `request` asks, and make what has to
    /// show the files as they are now. Failing leaves nothing behind.
    async fn prepare_agent(&self, _request: &ChildRequest<'_>) -> Result<AgentSetup> {
        Err(Error::Invalid("this host starts no agents".to_owned()))
    }

    /// Take back what [`prepare_agent`](Self::prepare_agent) made for an agent that
    /// was not started after all.
    async fn forget_agent(&self, _spec: &ChildSpawnSpec) {}

    /// Open an agent's session: a new one, or the one it had, held to what was
    /// recorded when it was started.
    async fn open_agent(self: Arc<Self>, _open: AgentOpen<'_>) -> Result<OpenedAgent> {
        Err(Error::Invalid("this host starts no agents".to_owned()))
    }

    /// Whether the agent in `session` can be opened again now, and why not.
    async fn can_continue(&self, _session: &SessionId, _spec: &ChildSpawnSpec) -> Result<()> {
        Ok(())
    }

    /// The files an agent has not committed in the worktree it has of its own, by names a
    /// command chose.
    async fn uncommitted(&self, _spec: &ChildSpawnSpec) -> Vec<String> {
        Vec::new()
    }

    /// Say what an agent that ended left in its worktree, which stays when that would lose
    /// something.
    async fn close_agent(&self, _spec: &ChildSpawnSpec) -> AgentWork {
        AgentWork::default()
    }

    /// Take down the worktree of an agent whose parent's session is ending. Its
    /// branch stays.
    async fn retire_agent(&self, _spec: &ChildSpawnSpec) {}

    /// Make a worktree for `session`, which works in `cwd`, that belongs to no agent.
    async fn start_shared(
        &self,
        _session: &SessionId,
        _cwd: &Path,
        _label: &str,
    ) -> Result<SharedWorktree> {
        Err(Error::Invalid("this host makes no worktrees".to_owned()))
    }

    /// Say what is in a worktree of [`start_shared`](Self::start_shared) that is over, and
    /// remove it when that loses nothing.
    async fn end_shared(&self, _worktree: &AgentWorktree) -> WorktreeLeft {
        WorktreeLeft::default()
    }

    /// Where a line of the session that works in `cwd` runs, when that is `worktree`.
    async fn line_place(
        &self,
        _worktree: &AgentWorktree,
        _cwd: &Path,
        _session_dir: Option<PathBuf>,
    ) -> Result<LinePlace> {
        Err(Error::Invalid("this host makes no worktrees".to_owned()))
    }

    /// Look for the program that `request` wants as an agent, and say why it cannot be one
    /// there.
    async fn find_program(&self, _request: &ChildRequest<'_>) -> Result<ProgramFound> {
        Err(Error::Invalid(
            "this host starts no other programs".to_owned(),
        ))
    }

    /// Keep the owner's word that `program` may work at `place`, for the project of the
    /// session that works in `cwd`.
    async fn allow_program(
        &self,
        _cwd: &Path,
        _program: AgentProgram,
        _place: ProgramPlace,
    ) -> Result<()> {
        Ok(())
    }

    /// Get ready to start the program that an agent is.
    async fn open_program(self: Arc<Self>, _open: ProgramOpen<'_>) -> Result<ProgramLaunch> {
        Err(Error::Invalid(
            "this host starts no other programs".to_owned(),
        ))
    }

    /// The file that has what agent `number` of `session` did, when that is a program.
    fn program_log(&self, session: &SessionId, _number: u64) -> Result<PathBuf> {
        Err(Error::Other(format!(
            "what the agents of {session} did cannot be read"
        )))
    }

    /// The events a session has in the store.
    fn stored(&self, _session: &SessionId) -> Result<Vec<Event>> {
        Ok(Vec::new())
    }

    /// The conversation of a session in the store, as blocks.
    fn conversation(&self, session: &SessionId) -> Result<StoredConversation> {
        Err(Error::Other(format!("the log of {session} cannot be read")))
    }

    /// The saved output of a session in the store that a result says is at `path`.
    fn saved_output(&self, session: &SessionId, _path: &str) -> Result<File> {
        Err(Error::Other(format!(
            "the saved output of {session} cannot be read"
        )))
    }
}

/// A program that can be an agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProgramFound {
    pub version: ProgramVersion,
    /// The owner's earlier answer for the project.
    pub allowed: Option<ProgramPlace>,
    /// Whether it can have a worktree there.
    pub in_git: bool,
}

/// What a program is started with.
#[derive(Debug)]
pub struct ProgramOpen<'a> {
    pub child: ChildRequest<'a>,
    pub recorded: &'a ChildSpawnSpec,
    /// What the program calls the conversation that goes on.
    pub session: Option<&'a str>,
    /// Where a socket can be, for something that the program starts.
    pub side: PathBuf,
}

/// A child's driver, and the token that cuts short the turn it is running.
struct Running {
    driver: JoinHandle<Option<Error>>,
    /// Cancelled by [`Children::shutdown`] so a turn waiting on its provider ends
    /// with the process rather than holding it open.
    interrupt: CancellationToken,
}

/// The drivers a [`Children`] watches.
#[derive(Default)]
struct Drivers {
    running: Vec<Running>,
    /// The first failure of those that ended and were dropped from `running`.
    failed: Option<Error>,
}

impl Drivers {
    /// Keep why a driver failed, when it did and none failed before it.
    fn note(&mut self, ended: std::result::Result<Option<Error>, tokio::task::JoinError>) {
        let error = ended.unwrap_or_else(|error| {
            Some(Error::Other(format!(
                "a child session driver ended unexpectedly: {error}"
            )))
        });
        if self.failed.is_none() {
            self.failed = error;
        }
    }

    /// Drop the drivers that have ended, which otherwise stay in memory until the
    /// process is over.
    fn reap(&mut self) {
        for mut running in std::mem::take(&mut self.running) {
            let ended = running.driver.is_finished().then(|| {
                // Outside the task's budget, which can answer that a finished one is not.
                tokio::task::unconstrained(&mut running.driver).now_or_never()
            });
            match ended.flatten() {
                Some(ended) => self.note(ended),
                None => self.running.push(running),
            }
        }
    }
}

/// The child sessions this process started, so they can be ended before it exits.
///
/// A child's driver task ends the session when the last handle on it drops, which
/// fires its `session.end` hooks. A process that exits first never gets there, so
/// the frontend holds one of these and shuts the children down on its way out.
/// Cloned into every handle that can start a child, at any depth.
#[derive(Clone)]
pub struct Children {
    started: Arc<Mutex<Drivers>>,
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
            started: Arc::default(),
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
                if let Some(error) = started.failed.take() {
                    failure.get_or_insert(error);
                }
                std::mem::take(&mut started.running)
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
    pub(crate) fn started(&self, driver: JoinHandle<Option<Error>>, interrupt: CancellationToken) {
        let mut started = self.started.lock().unwrap_or_else(|e| e.into_inner());
        started.reap();
        started.running.push(Running { driver, interrupt });
    }

    /// Begin building a child. A shutdown that started first is a refusal, and one
    /// that starts after this returns waits for the driver it registers.
    pub(crate) fn begin_build(&self) -> Result<Building> {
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

    pub(crate) fn is_stopping(&self) -> bool {
        *self.stopping.borrow()
    }
}

/// A child being built, which a shutdown waits for.
pub(crate) struct Building {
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
pub struct ModelSelector(Arc<std::sync::Mutex<Asked>>);

#[derive(Debug)]
struct Asked {
    model: String,
    /// The model the owner chose, while `model` is a backup of it.
    main: Option<String>,
}

impl ModelSelector {
    /// `model` is the selector a session asks, e.g. `local/qwen3`.
    #[must_use]
    pub fn new(model: impl Into<String>) -> Self {
        let model = model.into();
        Self(Arc::new(std::sync::Mutex::new(Asked { model, main: None })))
    }

    /// The model a child started now inherits.
    #[must_use]
    pub fn get(&self) -> String {
        self.asked().model.clone()
    }

    /// The model the owner chose, while a backup of it answers.
    #[must_use]
    pub fn main(&self) -> Option<String> {
        self.asked().main.clone()
    }

    /// Record the model a switch landed on, and the one it stands in for.
    pub fn set(&self, model: impl Into<String>, main: Option<String>) {
        let model = model.into();
        *self.asked() = Asked { model, main };
    }

    fn asked(&self) -> std::sync::MutexGuard<'_, Asked> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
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
pub struct SharedContext(Sealed<Published>);

/// The commands a session hosts. They can hold the session, which would then never end
/// if what it publishes held them.
type HostedWeakly = BTreeMap<String, Weak<dyn servo_agent_plugin_sdk::Command>>;

#[derive(Debug, Default)]
struct Published {
    info: Mutex<ContextInfo>,
    /// The prompt the next request carries and what it costs, set when the session
    /// starts and each time a reload rebuilds it. `None` until the session has one.
    prompt: Mutex<Option<PromptReport>>,
    /// Where a line of the session runs, for whoever asks what would come of one.
    surroundings: Mutex<Option<(Surroundings, HostedWeakly)>>,
    /// What a line of a plugin runs with. The session has it, and lets go of it when it
    /// ends.
    lines: Mutex<Weak<LineHost>>,
    /// A copy of the session's transcript, kept so a plugin can read the messages
    /// it is about to summarize. It only ever grows by what the session appended.
    transcript: Mutex<Vec<Arc<TranscriptEntry>>>,
    /// Who answers the session's side requests now, for a handle that asks one.
    summarizer: Mutex<Option<Summarizer>>,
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

    /// Where a line of the session would run now, or `None` before it has started.
    pub(crate) fn surroundings(&self) -> Option<Surroundings> {
        let published = self.0.surroundings.lock();
        let (mut around, hosted) = published
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()?;
        let hosted = hosted.into_iter();
        let there = hosted.filter_map(|(name, command)| Some((name, command.upgrade()?)));
        around.hosted = Arc::new(there.collect());
        Some(around)
    }

    pub(crate) fn set_lines(&self, lines: &Arc<LineHost>) {
        *self
            .0
            .lines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Arc::downgrade(lines);
    }

    /// What a line of a plugin runs with and where, unless the session is over.
    pub(crate) fn lines(&self) -> Result<(Arc<LineHost>, Surroundings)> {
        let lines = self
            .0
            .lines
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .upgrade();
        lines
            .zip(self.surroundings())
            .ok_or_else(|| Error::Invalid("the session is over, or has not started yet".to_owned()))
    }

    pub(crate) fn set_surroundings(&self, mut around: Surroundings) {
        let hosted = std::mem::take(&mut around.hosted);
        let hosted = hosted
            .iter()
            .map(|(name, command)| (name.clone(), Arc::downgrade(command)))
            .collect();
        *self
            .0
            .surroundings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((around, hosted));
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

    /// Publish who answers the session's side requests, or that nobody does.
    pub(crate) fn set_summarizer(&self, summarizer: Option<Summarizer>) {
        *self
            .0
            .summarizer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = summarizer;
    }

    fn summarizer(&self) -> Option<Summarizer> {
        self.0
            .summarizer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Bring the published transcript up to `transcript`: append what is new, or
    /// start over when `transcript` does not extend what was published.
    pub fn sync_transcript(&self, transcript: &[Arc<TranscriptEntry>]) {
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
                "{unknown} is not a message in this session"
            )));
        }
        let mut text = String::new();
        let mut reading = false;
        for entry in held.iter() {
            let TranscriptEntry { id, message, .. } = &**entry;
            match message {
                Message::Tool { .. } => {
                    if reading {
                        let _ = writeln!(text, "result: {}", shortened(&message.text()));
                    }
                }
                Message::User { .. }
                | Message::Outside { .. }
                | Message::Developer { .. }
                | Message::Report { .. }
                | Message::Assistant { .. } => {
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
                        Message::Outside { from, .. } => {
                            let said = shortened(&message.text());
                            let _ = writeln!(text, "[{id} outside, from {from}]\n{said}");
                        }
                        Message::Developer { .. } => {
                            let _ =
                                writeln!(text, "[{id} developer]\n{}", shortened(&message.text()));
                        }
                        Message::Report { .. } => {
                            let _ = writeln!(text, "[{id} report]\n{}", shortened(&message.text()));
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

/// `text`, held to [`READ_LIMIT`] characters by leaving out its middle, with a note
/// of how much went.
///
/// Both ends stay: a file or a script says what it is at its start, and a command
/// says how it went at its end.
fn shortened(text: &str) -> String {
    let count = text.chars().count();
    if count <= READ_LIMIT {
        return text.to_owned();
    }
    let byte_of = |nth| {
        text.char_indices()
            .nth(nth)
            .map_or(text.len(), |(at, _)| at)
    };
    let kept = READ_LIMIT / 2;
    let (head, tail) = (byte_of(kept), byte_of(count - kept));
    format!(
        "{}\n[... {} bytes left out ...]\n{}",
        &text[..head],
        tail - head,
        &text[tail..]
    )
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
pub(crate) struct HookService(Arc<Mutex<Option<Arc<dyn servo_agent_plugin_sdk::HookRunner>>>>);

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
    fn get(&self) -> Option<Arc<dyn servo_agent_plugin_sdk::HookRunner>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn set(&self, runner: Arc<dyn servo_agent_plugin_sdk::HookRunner>) {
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
    posture: Option<Arc<Mutex<Option<servo_agent_plugin_sdk::SandboxPosture>>>>,
    /// What a file a person attaches may not be read from, replaced when a reload changes
    /// the settings it comes from.
    read_denied: Arc<Mutex<Option<Vec<PathBuf>>>>,
    /// The plugins whose hooks the session has turned off, written by its hook
    /// chain and read here to answer `hooks_active`.
    faults: crate::HookFaults,
    /// The session-owned background process service, installed once the shell
    /// exists and shared with every handle built over this hosting.
    background: BackgroundSlot,
    /// The session's reentrant hook runner, installed once the session exists.
    hooks: HookService,
    /// Where it sits in its tree, and the agents it started.
    place: Place,
    /// What decides its commands, shared with the session.
    permissions: Arc<Permissions>,
}

/// Who a handle acts for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum By {
    /// The model, through a command.
    Model,
    /// The owner, through a surface.
    Owner,
}

/// Where a handle sits: what it is, the host that builds its children, and the log
/// it commits to.
#[derive(Clone)]
pub(crate) struct Lineage {
    pub(crate) hosting: Hosting,
    pub(crate) host: Arc<dyn ChildHost>,
    pub(crate) emitter: Emitter,
    /// The children of the whole process, which this session's are part of.
    pub(crate) children: Children,
    pub(crate) by: By,
}

/// What a session lends a child while it is being built.
pub(crate) struct Lent {
    commands: Vec<String>,
    model: String,
    pub(crate) redaction: RedactionBoundary,
}

impl Lineage {
    /// Refuse `edit` when it takes away a message that a plugin pinned. The pin of one that is
    /// not loaded any more is like any other.
    fn leave_pinned(&self, edit: &ContextEdit) -> Result<()> {
        if edit.owner.is_some() || edit.op == servo_agent_plugin_sdk::ContextOp::Pin {
            return Ok(());
        }
        // The log holds the edits; what the session published of its context has none.
        let edits = self.emitter.edits();
        for (id, plugin, says) in servo_agent_plugin_sdk::plugin_pins(&edits) {
            if !edit.msg_ids.contains(&id) {
                continue;
            }
            if matches!(self.hosting.hooks.get(), Some(hooks) if hooks.has_hooks_of(&plugin)) {
                return Err(Error::Invalid(format!("{id} {says}")));
            }
            if edit.op == servo_agent_plugin_sdk::ContextOp::Unpin {
                let edit = ContextEdit::unpin(vec![id]).with_owner(Some(plugin));
                self.emitter.commit(CommittedPayload::ContextEdit { edit });
            }
        }
        Ok(())
    }

    /// Add `payload` to the log now, also while a turn runs.
    fn committed(&self, payload: CommittedPayload) -> Result<()> {
        self.emitter.commit(payload);
        match self.emitter.failure() {
            Some(error) => Err(Error::Other(format!(
                "the session log could not be written: {error}"
            ))),
            None => Ok(()),
        }
    }

    pub(crate) fn lend(&self) -> Lent {
        Lent {
            commands: self.hosting.commands(),
            model: self.hosting.model.get(),
            redaction: self.hosting.redaction(),
        }
    }

    pub(crate) fn request<'a>(
        &'a self,
        lent: &'a Lent,
        spec: &'a ChildSpec,
        depth: u8,
        place: Place,
    ) -> ChildRequest<'a> {
        ChildRequest {
            parent: self.hosting.id.clone(),
            parent_cwd: &self.hosting.cwd,
            depth,
            parent_commands: &lent.commands,
            parent_model: &lent.model,
            parent_redaction: &lent.redaction,
            spec,
            place,
        }
    }
}

/// The session a command is running inside.
///
/// It can start children, because that is a new session rather than a turn of this
/// one. It is a [`SessionOps`] and not a `SessionDriver`: a turn of this session
/// is what is waiting for the command, so the handle has no way to drive it.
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
    ) -> Arc<dyn SessionOps> {
        Self::acting(By::Model, hosting, host, emitter, children)
    }

    /// The handle to drive `hosting`'s session through on a surface: the same one,
    /// acting for the owner. A session is told what the owner did to its agents.
    #[must_use]
    pub fn surface(
        hosting: Hosting,
        host: Arc<dyn ChildHost>,
        emitter: Emitter,
        children: Children,
    ) -> Arc<dyn SessionOps> {
        Self::acting(By::Owner, hosting, host, emitter, children)
    }

    fn acting(
        by: By,
        hosting: Hosting,
        host: Arc<dyn ChildHost>,
        emitter: Emitter,
        children: Children,
    ) -> Arc<dyn SessionOps> {
        Arc::new(Self {
            lineage: Lineage {
                hosting,
                host,
                emitter,
                children,
                by,
            },
        })
    }

    /// Take over the agents the log of a resumed session names, before its first
    /// turn: the ones a crash cut off are ended, and answers that were not delivered
    /// wait for that turn.
    pub async fn resume_agents(
        hosting: Hosting,
        host: Arc<dyn ChildHost>,
        emitter: Emitter,
        children: Children,
        events: &[Event],
    ) {
        let lineage = Lineage {
            hosting,
            host,
            emitter,
            children,
            by: By::Model,
        };
        crate::agents::resume(&lineage, events).await;
    }
}

impl Hosting {
    /// The session this is.
    #[must_use]
    pub fn id(&self) -> &SessionId {
        &self.id
    }

    /// Whose work the running turn is.
    pub(crate) fn work_origin(&self) -> WorkOrigin {
        if self.depth > 0 {
            WorkOrigin::Agent
        } else if self.permissions.is_nested() {
            WorkOrigin::Nested
        } else if self.automation().is_some() {
            WorkOrigin::Automation
        } else if self.place.outside.load(Ordering::SeqCst) {
            WorkOrigin::Outside
        } else {
            WorkOrigin::Owner
        }
    }

    /// The directory the session runs in.
    pub(crate) fn cwd_path(&self) -> &Path {
        &self.cwd
    }

    /// What a line of a plugin runs with and where, unless the session is over.
    pub(crate) fn lines(&self) -> Result<(Arc<LineHost>, Surroundings)> {
        self.context.lines()
    }

    /// Whether the run at work must have no network.
    pub(crate) fn is_offline(&self) -> bool {
        self.place.offline.load(Ordering::SeqCst)
    }

    /// The session at the top of the tree, which is this one when nothing is above it.
    pub(crate) fn top(&self) -> TopSession {
        self.place.top.clone().unwrap_or_else(|| TopSession {
            id: self.id.clone(),
            dir: self.dir.clone(),
        })
    }

    /// The automation that it works for: the one whose run is at work in it, or else the one
    /// that started it.
    fn automation(&self) -> Option<AutomationRun> {
        self.place
            .automation()
            .or_else(|| self.identity.automation())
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
            read_denied: Arc::default(),
            faults: crate::HookFaults::default(),
            background: BackgroundSlot::default(),
            hooks: HookService::default(),
            place: Place::default(),
            permissions: Arc::default(),
        }
    }

    /// The same session, sitting at `place`, which the session itself is given with
    /// `Session::join` so both name one tree and one set of agents.
    #[must_use]
    pub fn with_place(mut self, place: Place) -> Self {
        self.place = place;
        self
    }

    pub(crate) fn folder(&self) -> &Path {
        &self.cwd
    }

    /// The session's own directory in the store.
    pub(crate) fn session_dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    /// What decides its commands.
    pub(crate) fn permissions(&self) -> &Permissions {
        &self.permissions
    }

    /// Where the session sits.
    #[must_use]
    pub fn place(&self) -> &Place {
        &self.place
    }

    /// The same session, whose commands are decided by `permissions`, which the
    /// session itself is given with `Session::set_permissions` or
    /// `Session::inherit_permissions`.
    #[must_use]
    pub fn with_permissions(mut self, permissions: Arc<Permissions>) -> Self {
        self.permissions = permissions;
        self
    }

    /// The record that names the session.
    pub(crate) fn identity(&self) -> &Identity {
        &self.identity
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
    pub fn set_hook_runner(&self, runner: Arc<dyn servo_agent_plugin_sdk::HookRunner>) {
        self.hooks.set(runner);
    }

    /// The same session, firing reentrant hooks through `runner`.
    #[must_use]
    pub fn with_hook_runner(self, runner: Arc<dyn servo_agent_plugin_sdk::HookRunner>) -> Self {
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
        posture: Arc<Mutex<Option<servo_agent_plugin_sdk::SandboxPosture>>>,
    ) -> Self {
        self.posture = Some(posture);
        self
    }

    /// Replace the posture this session reports after a reload rebuilt its shell.
    pub fn set_posture(&self, posture: servo_agent_plugin_sdk::SandboxPosture) {
        if let Some(slot) = &self.posture {
            *slot
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(posture);
        }
    }

    /// The posture installed on this session's slot, when one is known.
    #[must_use]
    pub fn posture(&self) -> Option<servo_agent_plugin_sdk::SandboxPosture> {
        self.posture.as_ref().and_then(|slot| {
            slot.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
        })
    }

    /// Say what a file a person attaches may not be read from, here and in every handle
    /// built over this hosting.
    pub fn set_read_denied(&self, denied: Vec<PathBuf>) {
        *self
            .read_denied
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(denied);
    }

    /// The paths a file a person attaches may not be read from, when they are known.
    #[must_use]
    pub fn read_denied(&self) -> Option<Vec<PathBuf>> {
        self.read_denied
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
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

    /// What serves models here, for work on the owner's own account: a session's agents do
    /// none.
    fn own_providers(&self) -> Result<Summarizer> {
        let own = self.context.summarizer().filter(|_| self.depth == 0);
        own.ok_or_else(|| Error::Invalid("only a session of the owner's can do this".to_owned()))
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
impl SessionRef for Lineage {
    fn id(&self) -> SessionId {
        self.hosting.id.clone()
    }

    fn depth(&self) -> u8 {
        self.hosting.depth
    }

    fn model(&self) -> String {
        self.hosting.model().get()
    }

    fn main_model(&self) -> Option<String> {
        self.hosting.model().main()
    }

    fn cwd(&self) -> Option<PathBuf> {
        Some(self.hosting.cwd.clone())
    }

    fn dir(&self) -> Option<PathBuf> {
        self.hosting.dir.clone()
    }

    fn top_id(&self) -> SessionId {
        self.hosting.top().id
    }

    fn top_plugin_dir(&self, plugin: &str) -> Option<PathBuf> {
        self.hosting.top().plugin_dir(plugin)
    }

    fn hooks_active(&self, plugin: &str) -> bool {
        !self.hosting.faults.is_off(plugin)
    }

    fn sandbox(&self) -> Option<servo_agent_plugin_sdk::SandboxPosture> {
        self.hosting.posture()
    }

    fn is_offline(&self) -> bool {
        self.hosting.is_offline()
    }

    fn read_denied(&self) -> Option<Vec<PathBuf>> {
        self.hosting.read_denied()
    }

    fn background(&self) -> Option<Arc<dyn BackgroundProcesses>> {
        self.hosting.background()
    }

    fn redact_text(&self, text: &str) -> String {
        self.hosting.redaction().redact_text(text)
    }

    fn assignment(&self) -> Option<Assignment> {
        self.hosting.place().assignment.clone()
    }

    fn hosted_work(&self, plugin: &str) -> Option<Arc<dyn HostedWork>> {
        self.hosting.place().agents.hosted_work(plugin)
    }

    fn reasoning(&self) -> ReasoningInfo {
        self.hosting.reasoning().get()
    }

    fn automation(&self) -> Option<AutomationRun> {
        self.hosting.automation()
    }
}

/// A hold that the log doesn't have yet. It ends when what asked for it is stopped before that.
struct Unsaid<'a>(Option<(&'a crate::exec::Hold, &'a str)>);

impl Drop for Unsaid<'_> {
    fn drop(&mut self) {
        if let Some((hold, plugin)) = self.0.take() {
            hold.end(plugin);
        }
    }
}

#[async_trait]
impl SessionOps for Lineage {
    async fn fire_hook(
        &self,
        payload: servo_agent_plugin_sdk::HookPayload,
    ) -> servo_agent_plugin_sdk::HookOutcome {
        match self.hosting.hooks.get() {
            Some(runner) => {
                if runner.runs_at(payload.point) {
                    self.hosting.identity.ensure_created(&self.emitter);
                }
                runner.fire(payload).await
            }
            None => servo_agent_plugin_sdk::HookOutcome::Continue,
        }
    }

    fn plugin_ctx(&self, plugin: &str) -> Option<servo_agent_plugin_sdk::SessionCtx> {
        self.hosting.hooks.get()?.plugin_ctx(plugin)
    }

    async fn elicit(
        &self,
        request: servo_agent_plugin_sdk::ElicitationRequest,
    ) -> servo_agent_plugin_sdk::ElicitationOutcome {
        match self.hosting.hooks.get() {
            Some(runner) => runner.elicit(request).await,
            None => servo_agent_plugin_sdk::ElicitationOutcome::declined(
                "policy",
                Some("no_owner".to_owned()),
            ),
        }
    }

    async fn spawn(&self, spec: ChildSpec) -> Result<Spawned> {
        spawn_child(self, spec).await
    }

    async fn start_child(&self, spec: ChildSpec) -> Result<Arc<dyn ChildHandle>> {
        let agent = crate::agents::start(self, spec).await?;
        Ok(Arc::new(agent))
    }

    async fn host_job(&self, job: HostedJob) -> Result<Arc<dyn JobPost>> {
        crate::agents::host(self, job).await
    }

    async fn stop_job(&self, id: &str, by_owner: bool) -> Result<bool> {
        let agents = &self.hosting.place().agents;
        Ok(agents.stop_job(id, by_owner).await)
    }

    fn tell_model(&self, told: Told) -> Result<()> {
        self.hosting.place().agents.mail().tell(told);
        Ok(())
    }

    fn leave_note(&self, line: &str) -> Result<()> {
        self.hosting.place().agents.mail().note(line);
        Ok(())
    }

    async fn run_line(
        &self,
        line: PluginLine,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<LineOutcome> {
        let (lines, around) = self.hosting.context.lines()?;
        let Some(worktree) = &line.worktree else {
            return lines.run(line, around, cancel).await;
        };
        let held = self.hosting.dir.clone();
        let place = self.host.line_place(worktree, &self.hosting.cwd, held);
        lines.run_in(place.await?, line, around, cancel).await
    }

    async fn start_worktree(&self, label: &str) -> Result<SharedWorktree> {
        if self.hosting.place.is_read_only() {
            return Err(Error::Invalid(
                "a read-only session makes no worktrees".to_owned(),
            ));
        }
        let label = self.hosting.redaction().redact_text(label);
        let hosting = &self.hosting;
        self.host
            .start_shared(&hosting.id, &hosting.cwd, &label)
            .await
    }

    async fn end_worktree(&self, worktree: &AgentWorktree) -> WorktreeLeft {
        self.host.end_shared(worktree).await
    }

    async fn allow_start(
        &self,
        start: StartRequest,
        call_id: Option<&servo_agent_plugin_sdk::CallId>,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<()> {
        let (lines, around) = self.hosting.context.lines()?;
        lines.allow_start(start, call_id, around, cancel).await
    }

    async fn agents(&self) -> Result<Vec<AgentInfo>> {
        Ok(crate::agents::list(self).await)
    }

    async fn agent(&self, id: &str) -> Result<Option<Arc<dyn ChildHandle>>> {
        Ok(crate::agents::find(self, id)
            .await
            .map(|agent| Arc::new(agent) as Arc<dyn ChildHandle>))
    }

    fn agent_load(&self) -> AgentLoad {
        self.hosting.place.tree.load()
    }

    fn read_only(&self) -> bool {
        self.hosting.place.is_read_only()
    }

    async fn hold_project(&self, request: HoldRequest) -> Result<ProjectHold> {
        let hosting = &self.hosting;
        let hold = &hosting.place.hold;
        let is_new = !hold.is_on();
        hold.start(request.clone())?;
        // Until the log has it, nobody but this knows that the project is held.
        let mut unsaid = Unsaid(is_new.then_some((&**hold, &*request.plugin)));
        let env = match hosting.context.lines() {
            Ok((lines, _)) => lines.env.clone(),
            Err(_) => Vec::new(),
        };
        hold.look(Path::new(&hosting.cwd), env).await;
        let Some(standing) = hold.standing(Path::new(&hosting.cwd)) else {
            return Err(Error::Invalid(
                "the project was released meanwhile".to_owned(),
            ));
        };
        hosting.identity.ensure_created(&self.emitter);
        self.emitter.commit(CommittedPayload::ProjectHeld {
            plugin: request.plugin.clone(),
            why: request.why.clone(),
            places: request.places.clone(),
            enforced: standing.enforced,
            folders: standing.folders.clone(),
        });
        unsaid.0 = None;
        Ok(standing)
    }

    fn release_project(&self, plugin: &str) -> Result<()> {
        if self.hosting.place.hold.end(plugin) {
            self.emitter.commit(CommittedPayload::ProjectReleased {
                plugin: plugin.to_owned(),
            });
        }
        Ok(())
    }

    fn project_hold(&self) -> Option<ProjectHold> {
        let hosting = &self.hosting;
        hosting.place.hold.standing(Path::new(&hosting.cwd))
    }

    fn only_command(&self) -> Option<Arc<str>> {
        self.hosting.place.only_command.clone()
    }

    fn work_origin(&self) -> Option<WorkOrigin> {
        Some(self.hosting.work_origin())
    }

    fn allowed_by_name(&self, argv: &[String]) -> bool {
        let permissions = &self.hosting.permissions;
        permissions.policy().allows_by_name(argv)
    }

    async fn grant_listen(
        &self,
        ports: &[u16],
        command: &str,
        call_id: Option<&servo_agent_plugin_sdk::CallId>,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<Vec<u16>> {
        let posture = self.hosting.posture();
        let agent = self.hosting.place().agent.clone();
        self.hosting
            .permissions
            .grant_listen(
                ports,
                command,
                call_id,
                agent.as_ref(),
                posture.as_ref(),
                cancel,
            )
            .await
    }

    async fn ask_browser(
        &self,
        wants: servo_agent_plugin_sdk::GrantRequest,
        call_id: Option<&servo_agent_plugin_sdk::CallId>,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<servo_agent_plugin_sdk::BrowserAllowed> {
        let hosting = &self.hosting;
        let agent = hosting.place().agent.clone();
        let files = match &wants {
            servo_agent_plugin_sdk::GrantRequest::Upload { files, .. } => {
                let cwd = servo_agent_plugin_sdk::SessionRef::cwd(self);
                files_to_give(files, cwd.as_deref(), hosting.read_denied().as_deref())?
            }
            _ => Vec::new(),
        };
        let wants = match wants {
            servo_agent_plugin_sdk::GrantRequest::Upload { site, .. } => {
                servo_agent_plugin_sdk::GrantRequest::upload(site, files.clone())
            }
            other => other,
        };
        let asked = hosting
            .permissions
            .ask_browser(wants, call_id, agent.as_ref(), cancel);
        Ok(asked.await?.with_files(files))
    }

    // Reading and editing the context are not driving the session: a command
    // reads what the session published and commits an edit to the log, and the
    // next request is the one that carries it. Neither waits for the turn.
    async fn context(&self) -> Result<ContextInfo> {
        let mut info = self.hosting.context.get();
        info.edits = self.emitter.edits();
        Ok(info)
    }

    async fn context_text(&self, ids: &[MsgId]) -> Result<String> {
        self.hosting.context.read(ids)
    }

    async fn edit_context(&self, edit: ContextEdit) -> Result<()> {
        let known: Vec<MsgId> = self
            .hosting
            .context
            .get()
            .entries
            .into_iter()
            .map(|entry| entry.id)
            .collect();
        edit.check(&known)?;
        self.leave_pinned(&edit)?;
        // The summary is text somebody wrote: it crosses the session's redaction
        // boundary like a user message does, before the log and the stream see it.
        let redaction = self.hosting.redaction();
        let text = edit.text.map(|text| redaction.redact_text(&text));
        self.emitter.commit(CommittedPayload::ContextEdit {
            edit: ContextEdit::new(edit.op, edit.msg_ids, text).with_owner(edit.owner),
        });
        match self.emitter.failure() {
            Some(error) => Err(Error::Other(format!(
                "the session log could not be written: {error}"
            ))),
            None => Ok(()),
        }
    }

    async fn warn_owner(&self, code: &str, warning: &Warning) -> Result<()> {
        let hosting = &self.hosting;
        let above = hosting.place.top.as_ref();
        let Some((emitter, above)) = above.and_then(|_| hosting.permissions.owners_log()) else {
            return self.log_warning(code, warning).await;
        };
        let own = hosting.redaction();
        let scrub = |text: &str| above.redact_text(&own.redact_text(text));
        emitter.commit(CommittedPayload::Warning {
            code: code.to_owned(),
            message: scrub(&warning.message),
            hint: Some(scrub(&warning.hint)),
        });
        match emitter.failure() {
            Some(error) => Err(Error::Other(format!(
                "the session log could not be written: {error}"
            ))),
            None => Ok(()),
        }
    }

    async fn log_warning(&self, code: &str, warning: &Warning) -> Result<()> {
        let hosting = &self.hosting;
        let redaction = hosting.redaction();
        // A log opens with the session's own record.
        hosting.identity.ensure_created(&self.emitter);
        self.emitter.commit(CommittedPayload::Warning {
            code: code.to_owned(),
            message: redaction.redact_text(&warning.message),
            hint: Some(redaction.redact_text(&warning.hint)),
        });
        match self.emitter.failure() {
            Some(error) => Err(Error::Other(format!(
                "the session log could not be written: {error}"
            ))),
            None => Ok(()),
        }
    }

    async fn start_turn(&self, turn: OwnTurn) -> Result<TurnId> {
        let hosting = &self.hosting;
        hosting.place.own.start(turn, &hosting.redaction())
    }

    fn apply_config_later(&self) -> Result<()> {
        self.hosting.place.own.apply_config()
    }

    fn log_event(&self, plugin: &str, kind: &str, data: serde_json::Value) -> Result<()> {
        let hosting = &self.hosting;
        // A log opens with the session's own record.
        hosting.identity.ensure_created(&self.emitter);
        self.emitter.commit(CommittedPayload::PluginEvent {
            plugin: plugin.to_owned(),
            kind: kind.to_owned(),
            data,
        });
        Ok(())
    }

    async fn ask_owner(&self, question: QuestionRequest) -> Result<Option<QuestionReply>> {
        let hosting = &self.hosting;
        // A log opens with the session's own record.
        hosting.identity.ensure_created(&self.emitter);
        let redaction = hosting.redaction();
        let own = &hosting.place.own;
        own.ask(question, &self.emitter, &redaction).await
    }

    async fn models(&self, refresh: bool) -> Result<servo_agent_plugin_sdk::ModelOffers> {
        let providers = self.hosting.own_providers()?.providers;
        // Asked for something else than this conversation, so its size counts for nothing.
        let asked = OffersAsked {
            current: self.model(),
            efforts: Default::default(),
            conversation_tokens: 0,
            refresh,
        };
        providers.offers(asked).await
    }

    async fn plugin_settings(
        &self,
        plugin: &str,
    ) -> Result<serde_json::Map<String, serde_json::Value>> {
        self.hosting.place.own.plugin_settings(plugin).await
    }

    async fn save_plugin_settings(
        &self,
        plugin: &str,
        settings: Vec<(Vec<String>, serde_json::Value)>,
    ) -> Result<PathBuf> {
        let own = &self.hosting.place.own;
        own.save_plugin_settings(plugin, settings).await
    }

    fn tell_owner(&self, news: servo_agent_plugin_sdk::OwnerNews) {
        self.hosting.place.own.tell_owner(news);
    }

    fn goes_on(&self) -> bool {
        self.hosting.place.own.goes_on()
    }

    fn stay_open(&self) -> Option<StayOpen> {
        self.hosting.place.own.stay_open()
    }

    fn own_model(&self, choice: &OwnChoice) -> Result<Arc<dyn OwnModel>> {
        let hosting = &self.hosting;
        let own = hosting.own_providers()?;
        Ok(Arc::new(Own {
            served: own.providers.own_model(choice)?,
            retry: own.retry,
            redaction: hosting.redaction(),
        }))
    }

    fn other_sessions(&self) -> Result<Arc<dyn servo_agent_plugin_sdk::OtherSessions>> {
        let hosting = &self.hosting;
        if hosting.automation().is_some() {
            return Err(Error::Invalid(
                "the run of an automation cannot ask other sessions".to_owned(),
            ));
        }
        Ok(Arc::new(Others {
            hosting: hosting.clone(),
            emitter: self.emitter.clone(),
            own: hosting.own_providers()?,
        }))
    }

    fn past_sessions(&self) -> Result<Arc<dyn PastSessions>> {
        let hosting = &self.hosting;
        let home = hosting.own_providers()?.providers.home();
        let home = home.ok_or_else(|| Error::Invalid("there is no Servo home".to_owned()))?;
        Ok(Arc::new(Past {
            store: SessionStore::new(home),
            cwd: hosting.cwd.display().to_string(),
            this: hosting.id.clone(),
            redaction: hosting.redaction(),
        }))
    }

    async fn ask_summarizer(&self, request: SummarizerRequest) -> Result<SummarizerReply> {
        let hosting = &self.hosting;
        let summarizer = hosting.context.summarizer().ok_or_else(|| {
            Error::Invalid("this session has no summarizer model to ask".to_owned())
        })?;
        // What the request uses is recorded, and a log opens with the session's own
        // record.
        hosting.identity.ensure_created(&self.emitter);
        ask_summarizer(
            &summarizer,
            &hosting.redaction(),
            &Meter::new(
                self.emitter.clone(),
                hosting.place().tree.clone(),
                hosting.id.clone(),
            )
            .keeping_in(hosting.session_dir()),
            request,
        )
        .await
    }

    // A name is a record in the log, like an edit, so it is committed from here
    // without waiting for the turn: a person can name a session while it works.
    async fn rename(&self, title: &str) -> Result<()> {
        // What the person typed crosses the redaction boundary like a message
        // does, before it is a title anyone can read.
        let redacted = self.hosting.redaction().redact_text(title);
        let title =
            chosen_title(&redacted).map_err(|refusal| Error::Invalid(refusal.to_string()))?;
        // `written` is true only once `session.created` is in the log, so a name
        // never lands ahead of the record that names the session.
        if !self.hosting.identity.written() {
            return Err(Error::Invalid(
                "the session has no log yet: send a message, then rename it".to_owned(),
            ));
        }
        self.committed(CommittedPayload::SessionRenamed {
            title,
            generated: false,
        })
    }

    // From here for the same reason. Whoever asks keeps every turn of the fork from
    // starting, so one that waits must not be waited for.
    async fn record_take(&self, take: ForkTake) -> Result<()> {
        if !self.hosting.identity.written() {
            return Err(Error::Invalid("the session has no log yet".to_owned()));
        }
        self.committed(taken(take)?)
    }
}

/// Give a handle the session traits by way of its [`Lineage`], which holds what they do
/// once. With `everything`, those that only the session a command runs inside has as well.
macro_rules! session_of_lineage {
    ($handle:ty) => {
        session_of_lineage!($handle, ref {} ops {});
    };
    ($handle:ty, everything) => {
        session_of_lineage!($handle, ref {
            fn assignment(&self) -> Option<Assignment> {
                self.lineage.assignment()
            }

            fn hosted_work(&self, plugin: &str) -> Option<Arc<dyn HostedWork>> {
                self.lineage.hosted_work(plugin)
            }

            fn automation(&self) -> Option<AutomationRun> {
                self.lineage.automation()
            }
        } ops {
            async fn context(&self) -> Result<ContextInfo> {
                self.lineage.context().await
            }

            async fn context_text(&self, ids: &[MsgId]) -> Result<String> {
                self.lineage.context_text(ids).await
            }

            async fn edit_context(&self, edit: ContextEdit) -> Result<()> {
                self.lineage.edit_context(edit).await
            }

            async fn warn_owner(&self, code: &str, warning: &Warning) -> Result<()> {
                self.lineage.warn_owner(code, warning).await
            }

            async fn log_warning(&self, code: &str, warning: &Warning) -> Result<()> {
                self.lineage.log_warning(code, warning).await
            }

            async fn start_turn(&self, turn: OwnTurn) -> Result<TurnId> {
                self.lineage.start_turn(turn).await
            }

            fn apply_config_later(&self) -> Result<()> {
                self.lineage.apply_config_later()
            }

            fn log_event(&self, plugin: &str, kind: &str, data: serde_json::Value) -> Result<()> {
                self.lineage.log_event(plugin, kind, data)
            }

            async fn models(&self, refresh: bool) -> Result<servo_agent_plugin_sdk::ModelOffers> {
                self.lineage.models(refresh).await
            }

            async fn ask_owner(&self, question: QuestionRequest) -> Result<Option<QuestionReply>> {
                self.lineage.ask_owner(question).await
            }

            async fn plugin_settings(
                &self,
                plugin: &str,
            ) -> Result<serde_json::Map<String, serde_json::Value>> {
                self.lineage.plugin_settings(plugin).await
            }

            async fn save_plugin_settings(
                &self,
                plugin: &str,
                settings: Vec<(Vec<String>, serde_json::Value)>,
            ) -> Result<PathBuf> {
                self.lineage.save_plugin_settings(plugin, settings).await
            }

            fn tell_owner(&self, news: servo_agent_plugin_sdk::OwnerNews) {
                self.lineage.tell_owner(news)
            }

            fn goes_on(&self) -> bool {
                self.lineage.goes_on()
            }

            fn stay_open(&self) -> Option<StayOpen> {
                self.lineage.stay_open()
            }

            fn own_model(&self, choice: &OwnChoice) -> Result<Arc<dyn OwnModel>> {
                self.lineage.own_model(choice)
            }

            fn other_sessions(&self) -> Result<Arc<dyn servo_agent_plugin_sdk::OtherSessions>> {
                self.lineage.other_sessions()
            }

            fn past_sessions(&self) -> Result<Arc<dyn PastSessions>> {
                self.lineage.past_sessions()
            }

            async fn ask_summarizer(&self, request: SummarizerRequest) -> Result<SummarizerReply> {
                self.lineage.ask_summarizer(request).await
            }

            async fn rename(&self, title: &str) -> Result<()> {
                self.lineage.rename(title).await
            }

            async fn record_take(&self, take: ForkTake) -> Result<()> {
                self.lineage.record_take(take).await
            }
        });
    };
    ($handle:ty, ref { $($more_ref:tt)* } ops { $($more_ops:tt)* }) => {
        #[async_trait]
        impl SessionRef for $handle {
            fn id(&self) -> SessionId {
                self.lineage.id()
            }

            fn depth(&self) -> u8 {
                self.lineage.depth()
            }

            fn model(&self) -> String {
                self.lineage.model()
            }

            fn main_model(&self) -> Option<String> {
                self.lineage.main_model()
            }

            fn cwd(&self) -> Option<PathBuf> {
                self.lineage.cwd()
            }

            fn dir(&self) -> Option<PathBuf> {
                self.lineage.dir()
            }

            fn top_id(&self) -> SessionId {
                self.lineage.top_id()
            }

            fn top_plugin_dir(&self, plugin: &str) -> Option<PathBuf> {
                self.lineage.top_plugin_dir(plugin)
            }

            fn hooks_active(&self, plugin: &str) -> bool {
                self.lineage.hooks_active(plugin)
            }

            fn sandbox(&self) -> Option<servo_agent_plugin_sdk::SandboxPosture> {
                self.lineage.sandbox()
            }

            fn is_offline(&self) -> bool {
                self.lineage.is_offline()
            }

            fn read_denied(&self) -> Option<Vec<PathBuf>> {
                self.lineage.read_denied()
            }

            fn background(&self) -> Option<Arc<dyn BackgroundProcesses>> {
                self.lineage.background()
            }

            fn redact_text(&self, text: &str) -> String {
                self.lineage.redact_text(text)
            }

            fn reasoning(&self) -> ReasoningInfo {
                self.lineage.reasoning()
            }
            $($more_ref)*
        }

        #[async_trait]
        impl SessionOps for $handle {
            async fn fire_hook(
                &self,
                payload: servo_agent_plugin_sdk::HookPayload,
            ) -> servo_agent_plugin_sdk::HookOutcome {
                self.lineage.fire_hook(payload).await
            }

            fn plugin_ctx(&self, plugin: &str) -> Option<servo_agent_plugin_sdk::SessionCtx> {
                self.lineage.plugin_ctx(plugin)
            }

            async fn elicit(
                &self,
                request: servo_agent_plugin_sdk::ElicitationRequest,
            ) -> servo_agent_plugin_sdk::ElicitationOutcome {
                self.lineage.elicit(request).await
            }

            async fn spawn(&self, spec: ChildSpec) -> Result<Spawned> {
                self.lineage.spawn(spec).await
            }

            async fn start_child(&self, spec: ChildSpec) -> Result<Arc<dyn ChildHandle>> {
                self.lineage.start_child(spec).await
            }

            async fn host_job(&self, job: HostedJob) -> Result<Arc<dyn JobPost>> {
                self.lineage.host_job(job).await
            }

            async fn stop_job(&self, id: &str, by_owner: bool) -> Result<bool> {
                self.lineage.stop_job(id, by_owner).await
            }

            fn tell_model(&self, told: Told) -> Result<()> {
                self.lineage.tell_model(told)
            }

            fn leave_note(&self, line: &str) -> Result<()> {
                self.lineage.leave_note(line)
            }

            async fn run_line(
                &self,
                line: PluginLine,
                cancel: &tokio_util::sync::CancellationToken,
            ) -> Result<LineOutcome> {
                self.lineage.run_line(line, cancel).await
            }

            async fn start_worktree(&self, label: &str) -> Result<SharedWorktree> {
                self.lineage.start_worktree(label).await
            }

            async fn end_worktree(&self, worktree: &AgentWorktree) -> WorktreeLeft {
                self.lineage.end_worktree(worktree).await
            }

            async fn allow_start(
                &self,
                start: StartRequest,
                call_id: Option<&servo_agent_plugin_sdk::CallId>,
                cancel: &tokio_util::sync::CancellationToken,
            ) -> Result<()> {
                self.lineage.allow_start(start, call_id, cancel).await
            }

            async fn agents(&self) -> Result<Vec<AgentInfo>> {
                self.lineage.agents().await
            }

            async fn agent(&self, id: &str) -> Result<Option<Arc<dyn ChildHandle>>> {
                self.lineage.agent(id).await
            }

            fn agent_load(&self) -> AgentLoad {
                self.lineage.agent_load()
            }

            fn read_only(&self) -> bool {
                self.lineage.read_only()
            }

            async fn hold_project(&self, request: HoldRequest) -> Result<ProjectHold> {
                self.lineage.hold_project(request).await
            }

            fn release_project(&self, plugin: &str) -> Result<()> {
                self.lineage.release_project(plugin)
            }

            fn project_hold(&self) -> Option<ProjectHold> {
                self.lineage.project_hold()
            }

            fn only_command(&self) -> Option<Arc<str>> {
                self.lineage.only_command()
            }

            fn work_origin(&self) -> Option<WorkOrigin> {
                self.lineage.work_origin()
            }

            fn allowed_by_name(&self, argv: &[String]) -> bool {
                self.lineage.allowed_by_name(argv)
            }

            async fn grant_listen(
                &self,
                ports: &[u16],
                command: &str,
                call_id: Option<&servo_agent_plugin_sdk::CallId>,
                cancel: &tokio_util::sync::CancellationToken,
            ) -> Result<Vec<u16>> {
                self.lineage.grant_listen(ports, command, call_id, cancel).await
            }

            async fn ask_browser(
                &self,
                wants: servo_agent_plugin_sdk::GrantRequest,
                call_id: Option<&servo_agent_plugin_sdk::CallId>,
                cancel: &tokio_util::sync::CancellationToken,
            ) -> Result<servo_agent_plugin_sdk::BrowserAllowed> {
                self.lineage.ask_browser(wants, call_id, cancel).await
            }
            $($more_ops)*
        }
    };
}

session_of_lineage!(CurrentSession, everything);

/// What the log of a fork says of `take`.
///
/// # Errors
///
/// It is of a kind that this version does not know.
pub fn taken(take: ForkTake) -> Result<CommittedPayload> {
    match take {
        ForkTake::Taken {
            snapshot,
            to,
            files,
        } => Ok(CommittedPayload::ForkTaken {
            snapshot,
            to,
            files,
        }),
        ForkTake::Untaken { snapshot } => Ok(CommittedPayload::ForkUntaken { snapshot }),
        _ => Err(Error::Invalid(
            "the log has no record for that take".to_owned(),
        )),
    }
}

/// A session a plugin started, driven one turn at a time by the task that owns it.
pub struct ChildSession {
    lineage: Lineage,
    driver: crate::actor::Started,
}

impl fmt::Debug for ChildSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChildSession")
            .field("id", &self.lineage.hosting.id)
            .field("depth", &self.lineage.hosting.depth)
            .finish_non_exhaustive()
    }
}

session_of_lineage!(ChildSession);

#[async_trait]
impl SessionDriver for ChildSession {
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
        self.driver
            .ask_detailed(task)
            .await
            .map(|answered| answered.text)
    }

    // A child is driven by the plugin that started it, one ask at a time: it has
    // no surface, so there is nothing to stream to, nothing to interrupt from
    // outside its own turn, and no owner watching a model change land. The
    // session a frontend shows is the one the manager opened for it, not this.
    async fn send(&self, _input: servo_agent_plugin_sdk::Input) -> Result<TurnId> {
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

/// The depth a child of `hosting` runs at, refusing one past either limit.
pub(crate) fn child_depth(hosting: &Hosting, spec: &ChildSpec) -> Result<u8> {
    // `depth` is one byte, so the deepest session is at 255 and it may not start
    // another: a saturating count would let the limit be passed in silence.
    let Some(depth) = hosting.depth.checked_add(1) else {
        return Err(Error::Invalid(format!(
            "session {} is {} deep, the deepest a session can be; it cannot start another",
            hosting.id, hosting.depth
        )));
    };
    if depth > spec.max_depth {
        return Err(Error::Invalid(format!(
            "session {} is already {} deep; this child would be {depth}, past max_depth {}",
            hosting.id, hosting.depth, spec.max_depth
        )));
    }
    Ok(depth)
}

/// Ask the host for the child's session, built from what its parent holds.
async fn build_child(
    lineage: &Lineage,
    spec: &ChildSpec,
    depth: u8,
    place: Place,
) -> Result<Session> {
    let lent = lineage.lend();
    let mut session = Arc::clone(&lineage.host)
        .build(lineage.request(&lent, spec, depth, place))
        .await?;
    // Here rather than in each host, so no composition root can forget it.
    if spec.model_role == servo_agent_plugin_sdk::ModelRole::Summarizer {
        session.omit_response_format();
    }
    let hosting = &lineage.hosting;
    let cache = hosting.identity.cache_key();
    session
        .identity()
        .share_cache(Some(cache.unwrap_or_else(|| hosting.id.to_string())));
    Ok(session)
}

/// Record the link from the parent to a built child. A child that cannot be
/// linked, or that arrives as the process is leaving, is ended and not run.
pub(crate) async fn link_child(
    lineage: &Lineage,
    session: &mut Session,
    spec: ChildSpawnSpec,
    agent_id: Option<String>,
) -> Result<()> {
    let id = session.id().clone();
    // The parent's log is the only place the link to this child exists. A child
    // whose link could not be written is one no frontend can find, so it does not
    // run: the store error is the answer instead.
    lineage.emitter.commit(CommittedPayload::ChildSpawned {
        child_id: id.clone(),
        kind: ChildKind::Child,
        spec,
        agent_id,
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
    Ok(())
}

/// What the child's handle is hosted with: what the child itself resolved.
pub(crate) fn child_hosting(session: &Session, depth: u8, commands: Vec<String>) -> Hosting {
    // The child resolves its own directory, so its own children default to that
    // one rather than to this session's. Its commands and model are its own too:
    // a grandchild inherits what this child ended up with, not what it asked for.
    let background = session.background();
    Hosting {
        id: session.id().clone(),
        depth,
        cwd: PathBuf::from(session.cwd()),
        dir: session.session_dir().map(std::path::Path::to_path_buf),
        // What the child resolved for itself: its own model, and the
        // commands its own filter left it, which its children inherit.
        commands: Arc::new(Mutex::new(commands)),
        model: session.shared_model(),
        reasoning: session.shared_reasoning(),
        // The plugin drives a child with asks and never edits its
        // context through this handle, so nothing publishes here.
        context: SharedContext::default(),
        identity: session.identity(),
        redaction: Arc::new(Mutex::new(session.redaction())),
        posture: None,
        // An agent is sent text only.
        read_denied: Arc::default(),
        faults: session.faults(),
        background: BackgroundSlot::from_option(
            background.map(|service| service as Arc<dyn BackgroundProcesses>),
        ),
        hooks: HookService::default(),
        place: session.place().clone(),
        permissions: session.permissions(),
    }
    .with_hook_runner(session.hook_runner())
}

/// Build the child, log that it exists, and run the task it was started with.
async fn spawn_child(lineage: &Lineage, spec: ChildSpec) -> Result<Spawned> {
    // A process on its way out does not start children: `Children::shutdown` ends
    // them, and this one would be driven after it had returned.
    let building = lineage.children.begin_build()?;
    // Refused rather than dropped: the log would say that this one is held to it.
    spec.check_child()?;
    let depth = child_depth(&lineage.hosting, &spec)?;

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

    // It runs inside a turn of this session, so it asks the model on this session's
    // slot and takes none of its own.
    let above = lineage.hosting.place();
    let place = Place {
        tree: above.tree.clone(),
        seat: None,
        agents: AgentTable::default(),
        read_only: above.is_read_only(),
        hold: Arc::default(),
        only_command: above.only_command.clone(),
        reach: above.reach,
        max_depth: above.max_depth,
        agent: None,
        top: Some(lineage.hosting.top()),
        assignment: None,
        outside: Arc::default(),
        automation: Arc::default(),
        offline: Arc::clone(&above.offline),
        own: OwnWork::default(),
    };
    let mut session = build_child(lineage, &spec, depth, place).await?;
    above
        .tree
        .join(session.id(), Some(&lineage.hosting.id), spec.limits.into());
    // It is new, so no log holds anything it used before now.
    above.tree.restore(session.id(), History::default());
    let commands = session.commands().to_vec();
    let recorded = spec_json(&spec, Some(&commands), &lineage.hosting.redaction());
    link_child(lineage, &mut session, recorded, None).await?;

    // Cloned so the host keeps its own reference: the child's handle needs one too.
    let host = lineage.host.clone();
    let hosting = child_hosting(&session, depth, commands);
    // The child's handle commits to the child's log, so a grandchild is recorded
    // by the session that started it and not by this one.
    let emitter = session.emitter().clone();
    let child_lineage = Lineage {
        hosting: hosting.clone(),
        host: host.clone(),
        emitter: emitter.clone(),
        children: lineage.children.clone(),
        by: By::Model,
    };
    let hosted = CurrentSession::handle(hosting, host, emitter, lineage.children.clone());
    // A shutdown cancels this, so the turn the child is running -- the opening one
    // included -- is interrupted rather than waited for.
    let interrupt = CancellationToken::new();
    // The opening turn runs inside the driver task, so that every turn of the
    // child is serialized by the task that owns it. Its outcome comes back
    // through the ask: `spawn` reports it, no `ask` does.
    let (driver, task) = crate::actor::launch(
        session,
        hosted,
        lineage.children.clone(),
        None,
        false,
        Some(interrupt.clone()),
    );
    // A caller that stops waiting (its hook timed out, its own turn was interrupted)
    // drops this future; the child's opening turn is then interrupted rather than
    // run to the end for an answer nobody will read.
    let stop_if_abandoned = CancelOnDrop(Some(interrupt.clone()));
    lineage.children.started(task, interrupt);
    drop(building);
    let answered = driver.ask_detailed(&spec.task).await;
    stop_if_abandoned.disarm();
    let answered = answered?;

    Ok(Spawned::new(
        Arc::new(ChildSession {
            lineage: child_lineage,
            driver,
        }),
        answered.text,
        answered.end,
    ))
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
#[cfg(test)]
async fn turn(
    session: &mut Session,
    task: &str,
    cancel: &CancellationToken,
) -> (Result<String>, TurnReason) {
    let id = session.id().clone();
    let before = session.entries().len();
    match session.send(task, cancel).await {
        Ok(ran) => {
            let answer = answer_since(session.entries(), before);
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
/// the message the turn asked: whoever wrote it, or a developer wake, since both
/// open turns. A turn a hook stopped asked nothing, so it has no answer -- and
/// one it does not have must not be taken from an earlier turn.
pub(crate) fn answer_since(entries: &[Arc<TranscriptEntry>], before: usize) -> Option<String> {
    let asked = entries.get(before..)?.iter().rposition(|entry| {
        matches!(
            entry.message,
            Message::User { .. }
                | Message::Outside { .. }
                | Message::Developer { .. }
                | Message::Report { .. }
        )
    })?;
    entries[before + asked + 1..]
        .iter()
        .rev()
        .find_map(|entry| match &entry.message {
            Message::Assistant { .. } => Some(entry.message.text()),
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
///
/// `None` is an agent that has not been opened yet, so nothing was granted.
pub(crate) fn spec_json(
    spec: &ChildSpec,
    granted: Option<&[String]>,
    redaction: &RedactionBoundary,
) -> ChildSpawnSpec {
    spec.record(granted, |text| redaction.redact_text(text))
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
