//! The agents a session started: child sessions that work beside it and report back.
//!
//! An agent is a job of the session that started it. It has a number there, it is
//! stopped when that session ends, and its answer arrives by itself. Each time one is
//! started or continued, a task of its own takes it from the queue to its ending:
//! it waits for a slot, opens the agent's session, gives it its task, waits until it
//! has nothing left to do, closes it, and writes the ending in the log of the session
//! that started it. Between two such stretches an agent is a record and holds nothing
//! open.
//!
//! That log is the only account of a session's agents. What is kept here is the same
//! account in memory, and a resume fills it in again from there.

mod hosted;
mod mail;
mod program;
mod record;
pub use record::{leaves_agents, moved_path};

use std::collections::BTreeMap;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use async_trait::async_trait;
use servo_agent_plugin_sdk::protocol::connection::OutputPart;
use servo_agent_plugin_sdk::{
    AgentBrief, AgentInfo, AgentOutcome, AgentProgram, AgentSent, AgentState, AgentWorkspace,
    AskingAgent, Assignment, BackgroundEntry, ChildHandle, ChildSpawnSpec, ChildSpec,
    CommittedPayload, EndReason, Error, Event, EventStream, HistoryPage, HostedWork, Input,
    OwnTurn, ProgramInfo, ReportedAgent, Result, SessionId, SpendCap, StopKind, TurnId, TurnReason,
    Viewed, WatchFrom, Watched, read_only_mark,
};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use hosted::Hosted;
pub(crate) use hosted::host;
pub(crate) use mail::{Directed, Doorbell, Mail, Report, Said, directions};
use program::{Known, Working};
use record::{Owed, Recorded};

use crate::actor::{OwnWork, Settled, Started, printed};
use crate::attention::Moment;
use crate::background::Background;
use crate::child::{
    AgentOpen, By, ChildHost, CurrentSession, Lineage, Place, child_depth, child_hosting,
    link_child, spec_json,
};
use crate::clock::now_ms;
use crate::events::{DiscardEvents, Fanout};
use crate::sealed::Sealed;
use crate::spending::{count, count_limited, count_unread, stored_events};
use crate::tree::{Seat, Tree, Turnstile, Used};

/// What an agent is called when neither the caller nor a definition named it.
const DEFAULT_LABEL: &str = "agent";

/// Why an agent was told to stop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stop {
    /// The session that started it asked.
    Parent,
    /// The owner asked.
    Owner,
    /// A session further up asked.
    Ancestor,
    /// The session that started it ended first.
    ParentEnded,
    /// Servo is going away.
    Exiting,
}

/// The plugin whose worktrees agents work in, as the turn that tells one of its uncommitted
/// files is recorded.
const WORKTREE: &str = "worktree";

impl Stop {
    fn state(self) -> AgentState {
        match self {
            Self::Exiting => AgentState::Interrupted,
            _ => AgentState::Stopped,
        }
    }

    fn reason(self) -> &'static str {
        match self {
            Self::Parent => "stopped by the session that started it",
            Self::Owner => "stopped by the user",
            Self::Ancestor => "stopped by a session above the one that started it",
            Self::ParentEnded => "stopped because the session that started it ended",
            Self::Exiting => "Servo exited while it worked",
        }
    }
}

/// The agents one session started, and its mail.
///
/// Shared by the session, every handle on it, and its background service, so the
/// numbers it gives out and the agents it lists are the same ones wherever they are
/// asked for.
#[derive(Clone, Default)]
pub struct AgentTable(Arc<Table>);

#[derive(Default)]
struct Table {
    agents: Mutex<BTreeMap<u64, Sealed<Agent>>>,
    /// What plugins have the session hold beside them, under the same numbers.
    hosted: Sealed<Mutex<BTreeMap<u64, Arc<Hosted>>>>,
    /// The highest number given out, to an agent or to a process.
    highest: AtomicU64,
    mail: Mail,
    /// Held while the owner is asked about a program.
    asking: tokio::sync::Mutex<()>,
    /// What opens and closes these agents, known once there is one.
    host: OnceLock<Arc<dyn ChildHost>>,
}

impl fmt::Debug for AgentTable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AgentTable")
            .field("agents", &self.all().len())
            .field("mail", &self.0.mail)
            .finish()
    }
}

/// One agent.
struct Agent {
    number: u64,
    /// The session that started it.
    home: SessionId,
    label: String,
    started_at_ms: u64,
    seat: Seat,
    cell: Mutex<Cell>,
    /// The state of [`Cell::life`], for whoever waits on it. Only [`enter`](Agent::enter)
    /// sends it.
    changed: watch::Sender<AgentState>,
}

/// What changes about an agent.
struct Cell {
    life: Life,
    /// Ends the work of this life early.
    halt: Halt,
    /// What it was last told to do.
    task: String,
    /// What it may do, as the log records it.
    spec: ChildSpawnSpec,
    session: Option<SessionId>,
    model: Option<String>,
    /// What it reads with its task, until it has.
    brief: AgentBrief,
    /// What the program that it is said of itself, once anyone needed it.
    known: Option<Known>,
    /// The agents it started itself.
    below: Below,
    /// What it works for, when that is not the session that started it.
    assignment: Option<Assignment>,
    /// The hosted job it works for, whose limits count its spending too.
    job: Option<String>,
}

/// Where an agent is between the moment it is queued and its ending.
enum Life {
    /// It waits for a slot, or is being opened.
    Queued {
        /// What it was told since.
        waiting: Vec<String>,
    },
    Running(Work),
    /// Its work is over, and its ending is not written yet. It takes nothing in.
    Closing {
        /// What it is still listed as.
        listed: AgentState,
        /// What is being closed.
        work: Option<Work>,
    },
    Ended(Ended),
}

/// What shows the work of an agent and is told more.
enum Work {
    Session(Arc<Open>),
    Program(Arc<Working>),
}

/// What an agent left behind when it ended.
struct Ended {
    state: AgentState,
    reason: Option<String>,
    answer: Option<String>,
    /// It sent no answer that starts a turn.
    silent: bool,
    /// What the host said about the work.
    notes: Vec<String>,
    /// The files it changed in its worktree.
    files: Vec<String>,
    /// Its worktree was seen to when the session that started it ended.
    retired: bool,
    at_ms: Option<u64>,
}

/// How the work of an agent is ended early.
#[derive(Default)]
struct Halt {
    asked: CancellationToken,
    /// Who asked first.
    by: Option<Stop>,
}

/// The agents that an agent started, as far as this process knows them.
enum Below {
    Unread,
    /// What its log says, with nothing in it settled or told.
    Stored(AgentTable),
    /// This process has had its session open.
    Live(AgentTable),
}

impl Life {
    fn state(&self) -> AgentState {
        match self {
            Self::Queued { .. } => AgentState::Queued,
            Self::Running(_) => AgentState::Running,
            Self::Closing { listed, .. } => *listed,
            Self::Ended(ended) => ended.state,
        }
    }

    fn work(&self) -> Option<&Work> {
        match self {
            Self::Running(work) => Some(work),
            Self::Closing { work, .. } => work.as_ref(),
            Self::Queued { .. } | Self::Ended(_) => None,
        }
    }

    fn ended(&self) -> Option<&Ended> {
        match self {
            Self::Ended(ended) => Some(ended),
            _ => None,
        }
    }

    fn ended_mut(&mut self) -> Option<&mut Ended> {
        match self {
            Self::Ended(ended) => Some(ended),
            _ => None,
        }
    }

    /// Stop taking anything in. What is being closed stays there to be watched if it `shows`.
    fn close(&mut self, shows: bool) {
        let listed = self.state();
        if !listed.is_live() {
            return;
        }
        let closing = Self::Closing { listed, work: None };
        if let Self::Running(at) | Self::Closing { work: Some(at), .. } =
            std::mem::replace(self, closing)
            && shows
        {
            *self = Self::Closing {
                listed,
                work: Some(at),
            };
        }
    }
}

/// An agent's session while it works.
struct Open {
    started: Started,
    lineage: Lineage,
    fanout: Arc<Fanout>,
    background: Option<Arc<Background>>,
}

impl Open {
    /// Whether the session has nothing left to do or to read since the turn `judged` ended.
    /// Its intake ends with that, unless `goes_on` says that it stays open.
    fn is_quiet(&self, judged: Option<&TurnId>, goes_on: bool) -> bool {
        // Asked before the intake is locked. A wake that fires locks the two the other
        // way round, and one that has fired has counted its turn by the time it is no
        // longer pending.
        let woken = self
            .background
            .as_ref()
            .is_some_and(|background| background.has_pending_wake());
        let agents = &self.lineage.hosting.place().agents;
        // An answer in its mail counted a turn before it was put there. One that is left
        // when no turn is counted is one a hook would not have it read.
        let quiet = || agents.live() == 0;
        !woken
            && match goes_on {
                true => self.started.is_quiet(judged, quiet),
                false => self.started.end_if_quiet(judged, quiet),
            }
    }

    /// Have the agent see to `files`, which are not committed in its worktree. It may not be
    /// the only one that works there when it is `shared`. `None` when there are none or its
    /// session is over.
    fn tell_uncommitted(&self, files: &[String], shared: bool) -> Option<TurnId> {
        let text = uncommitted_words(files, shared)?;
        let hosting = &self.lineage.hosting;
        let turn = OwnTurn::new(WORKTREE, "files that are not committed", text)
            .with_outside(vec![("git-status".to_owned(), listed(files))]);
        hosting.place().own.start(turn, &hosting.redaction()).ok()
    }
}

/// What an agent is told about `files` that it has not committed, unless there are none.
fn uncommitted_words(files: &[String], shared: bool) -> Option<String> {
    let count = match files.len() {
        0 => return None,
        1 => "1 file that is not committed".to_owned(),
        many => format!("{many} files that are not committed"),
    };
    let rest = match shared {
        true => {
            "Commit what belongs to your work and discard what else you made, but leave what is \
             not yours: others work in this worktree too. Nobody commits for you, and what you \
             leave is there for who works in it next."
        }
        false => {
            "Commit what belongs to your work and discard the rest: nobody does it for you. What \
             you leave stays in the worktree, and the session that started you is told."
        }
    };
    Some(format!(
        "You are about to end, and your worktree has {count}. {rest} Then give your whole answer \
         again, because only your last message reaches the session that started you."
    ))
}

/// What a message to an agent meets.
enum Reached {
    Queued,
    /// The program that it is has it.
    Told,
    Open(Arc<Open>),
    /// Its session is closed or closing, and its ending is not written yet.
    Closing,
    Ended,
}

/// How one stretch of an agent's work ended.
struct Ending {
    state: AgentState,
    reason: Option<String>,
    answer: Option<String>,
    turn: Option<TurnId>,
}

impl Ending {
    fn new(state: AgentState, reason: Option<String>) -> Self {
        Self {
            state,
            reason,
            answer: None,
            turn: None,
        }
    }

    /// The same ending, with what the last turn left.
    fn after(mut self, settled: &Settled) -> Self {
        if let Some(last) = &settled.last {
            self.turn = Some(last.turn_id.clone());
            self.answer = Some(last.text.clone()).filter(|text| !text.trim().is_empty());
        }
        self
    }
}

impl AgentTable {
    /// The session's mail.
    pub(crate) fn mail(&self) -> &Mail {
        &self.0.mail
    }

    /// A number nothing in this session has had, above `floor`.
    pub(crate) fn next_number(&self, floor: u64) -> Result<u64> {
        self.saw(floor);
        self.0
            .highest
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |highest| {
                highest.checked_add(1)
            })
            .map(|highest| highest + 1)
            .map_err(|_| Error::Other("this session has no job ids left".to_owned()))
    }

    /// Keep `number` from being given out again.
    pub(crate) fn saw(&self, number: u64) {
        self.0.highest.fetch_max(number, Ordering::SeqCst);
    }

    /// How many are queued or working, and how many hosted jobs go on.
    #[must_use]
    pub fn live(&self) -> usize {
        // The jobs first: one that ends has started the last of its agents by then.
        let hosted = self
            .hosted()
            .values()
            .filter(|hosted| hosted.is_live())
            .count();
        let agents = self
            .all()
            .iter()
            .filter(|agent| agent.changed.borrow().is_live())
            .count();
        hosted + agents
    }

    /// Whether an answer waits that the session has not read.
    #[must_use]
    pub fn has_unread(&self) -> bool {
        self.mail().waiting()
    }

    /// How many have ended since `ms`. What ended an agent in an earlier process is not
    /// always known, and was before.
    pub(crate) fn ended_since(&self, ms: u64) -> usize {
        self.all()
            .iter()
            .filter(|agent| agent.cell().ended_since(ms))
            .count()
    }

    /// Whether the owner stopped one that ended since `ms`.
    pub(crate) fn owner_stopped_since(&self, ms: u64) -> bool {
        self.all().iter().any(|agent| {
            let cell = agent.cell();
            cell.halt.by == Some(Stop::Owner) && cell.ended_since(ms)
        })
    }

    /// The agents and the hosted jobs as the background service lists them.
    pub(crate) fn entries(&self) -> Vec<BackgroundEntry> {
        let hosted: Vec<_> = self.hosted().values().cloned().collect();
        let hosted: Vec<BackgroundEntry> = hosted.iter().map(|job| job.entry()).collect();
        self.all()
            .iter()
            .map(|agent| {
                let cell = agent.cell();
                BackgroundEntry::agent(
                    agent.number.to_string(),
                    agent.label.clone(),
                    cell.life.state(),
                    agent.started_at_ms,
                    cell.life.ended().and_then(|ended| ended.at_ms),
                )
                .with_note(
                    read_only_mark(cell.spec.read_only, !cell.spec.unenforced).map(str::to_owned),
                )
            })
            .chain(hosted)
            .collect()
    }

    /// Have the answers of this session's agents start no turn before the agents `ids`
    /// have ended. With none, each answer starts its own again. Returns the hold, to
    /// [let go](Mail::let_go) of it.
    pub(crate) fn wake_on(&self, ids: &[String]) -> u64 {
        let hold = self.mail().wait_for(ids.iter().cloned());
        // One that ended just before this was written down is not waited for.
        for id in ids {
            if self.watch(id).is_none_or(|state| !state.borrow().is_live()) {
                drop(self.mail().over(id));
            }
        }
        hold
    }

    /// Whether agent `id` ended without an answer that starts a turn.
    pub(crate) fn ended_silently(&self, id: &str) -> bool {
        id.parse()
            .ok()
            .and_then(|number| self.get(number))
            .is_some_and(|agent| agent.cell().life.ended().is_some_and(|ended| ended.silent))
    }

    /// The state of agent `id`, to wait on.
    pub(crate) fn watch(&self, id: &str) -> Option<watch::Receiver<AgentState>> {
        let agent = self.get(id.parse().ok()?)?;
        Some(agent.changed.subscribe())
    }

    /// Stop every agent, wait until they have ended, and take down what they leave
    /// for a session that goes on.
    pub(crate) async fn stop_all(&self, why: Stop) {
        // Before the agents, which they would otherwise start more of.
        self.stop_hosted(why).await;
        let agents = self.all();
        for agent in &agents {
            agent.ask_to_stop(why);
        }
        for agent in &agents {
            agent.ended().await;
        }
        let Some(host) = self.0.host.get() else {
            return;
        };
        for agent in &agents {
            let spec = {
                let mut cell = agent.cell();
                // A driver and its session both end what the session started.
                let done = cell
                    .life
                    .ended_mut()
                    .is_none_or(|ended| std::mem::replace(&mut ended.retired, true));
                (!done && cell.spec.worktree.is_some()).then(|| cell.spec.clone())
            };
            if let Some(spec) = spec {
                host.retire_agent(&spec).await;
            }
        }
    }

    /// Stop every hosted job, and let go of them when the session is over.
    async fn stop_hosted(&self, why: Stop) {
        let hosted: Vec<Arc<Hosted>> = self.hosted().values().cloned().collect();
        futures::future::join_all(hosted.iter().map(|hosted| hosted.stop(why))).await;
        if matches!(why, Stop::ParentEnded | Stop::Exiting) {
            // Their work can hold a handle on this session.
            self.hosted().clear();
        }
    }

    /// Stop hosted job `id`. `false` when there is none by that number.
    pub(crate) async fn stop_job(&self, id: &str, by_owner: bool) -> bool {
        let hosted = id
            .parse()
            .ok()
            .and_then(|number: u64| self.hosted().get(&number).cloned());
        match hosted {
            Some(hosted) => {
                hosted
                    .stop(if by_owner { Stop::Owner } else { Stop::Parent })
                    .await;
                true
            }
            None => false,
        }
    }

    /// The work behind the newest job of `plugin`.
    pub(crate) fn hosted_work(&self, plugin: &str) -> Option<Arc<dyn HostedWork>> {
        let hosted = self.hosted();
        let mut newest = hosted.values().rev();
        newest.find_map(|hosted| hosted.work_of(plugin))
    }

    /// What the work of each hosted job has to say beside a message of the owner.
    pub(crate) fn beside_message(&self) -> Vec<String> {
        let hosted: Vec<_> = self.hosted().values().cloned().collect();
        let said = hosted.iter().filter_map(|job| job.beside_message());
        said.collect()
    }

    /// Ask every agent that works or waits to stop, for a session that goes on.
    pub(crate) fn ask_all_to_stop(&self, why: Stop) {
        for agent in self.all() {
            agent.ask_to_stop(why);
        }
    }

    fn all(&self) -> Vec<Sealed<Agent>> {
        self.agents().values().cloned().collect()
    }

    fn get(&self, number: u64) -> Option<Sealed<Agent>> {
        self.agents().get(&number).cloned()
    }

    fn insert(&self, agent: Sealed<Agent>) {
        self.saw(agent.number);
        self.agents().insert(agent.number, agent);
    }

    fn agents(&self) -> MutexGuard<'_, BTreeMap<u64, Sealed<Agent>>> {
        self.0.agents.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn hosted(&self) -> MutexGuard<'_, BTreeMap<u64, Arc<Hosted>>> {
        self.0.hosted.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The agents a stored log names, as it leaves them. Nothing is written: this is
    /// for looking at a session that is not open.
    fn stored(tree: &Tree, home: &SessionId, events: &[Event]) -> Self {
        let table = Self::default();
        for recorded in record::recorded(events).into_values() {
            table.insert(Sealed::new(Agent::stored(tree, home, recorded)));
        }
        table
    }
}

impl Agent {
    fn new(
        number: u64,
        home: SessionId,
        label: String,
        seat: Seat,
        task: String,
        spec: ChildSpawnSpec,
    ) -> Self {
        seat.stands(AgentState::Queued);
        let life = Life::Queued {
            waiting: Vec::new(),
        };
        Self::with(
            number,
            home,
            label,
            now_ms(),
            seat,
            Cell::new(life, task, spec),
        )
    }

    fn stored(tree: &Tree, home: &SessionId, recorded: Recorded) -> Self {
        let life = Life::Ended(Ended {
            state: recorded.state.unwrap_or(AgentState::Interrupted),
            reason: None,
            answer: None,
            silent: false,
            notes: Vec::new(),
            files: Vec::new(),
            retired: recorded.unmade(),
            at_ms: recorded.ended_at_ms,
        });
        let task = recorded.spec.task.clone();
        let mut cell = Cell::new(life, task, recorded.spec);
        cell.session = recorded.session;
        Self::with(
            recorded.number,
            home.clone(),
            recorded.label,
            recorded.started_at_ms,
            tree.seat(),
            cell,
        )
    }

    fn with(
        number: u64,
        home: SessionId,
        label: String,
        started_at_ms: u64,
        seat: Seat,
        cell: Cell,
    ) -> Self {
        Self {
            number,
            home,
            label,
            started_at_ms,
            seat,
            changed: watch::channel(cell.life.state()).0,
            cell: Mutex::new(cell),
        }
    }

    /// Have it go on to `life`, and say so to whoever waits, in one step. Gives back the life
    /// that it leaves.
    fn enter(&self, cell: &mut Cell, life: Life) -> Life {
        let left = std::mem::replace(&mut cell.life, life);
        let state = cell.life.state();
        self.seat.stands(state);
        self.changed.send_replace(state);
        left
    }

    /// Have it run as `work`. Gives what it was told while it waited.
    fn runs(&self, cell: &mut Cell, work: Work) -> Vec<String> {
        match self.enter(cell, Life::Running(work)) {
            Life::Queued { waiting } => waiting,
            _ => Vec::new(),
        }
    }

    /// What the top session above `lineage`'s calls this agent, unless something other
    /// than an agent is in between.
    fn named_below(&self, lineage: &Lineage) -> Option<AskingAgent> {
        let id = match &lineage.hosting.place().agent {
            Some(above) => format!("{}.{}", above.id, self.number),
            None if lineage.hosting.depth() == 0 => self.number.to_string(),
            None => return None,
        };
        let program = self.cell().spec.program.as_ref().map(|it| it.name);
        Some(AskingAgent::new(id, name(&self.label)).with_program(program))
    }

    fn cell(&self) -> MutexGuard<'_, Cell> {
        self.cell.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn state(&self) -> AgentState {
        *self.changed.borrow()
    }

    /// Where a message to it goes now. One that is waiting for a slot keeps it for
    /// when it starts.
    fn take_message(&self, message: &str) -> Reached {
        let mut cell = self.cell();
        // It is on its way out, and what it is told now it would not read.
        let halted = cell.halt.asked.is_cancelled();
        match &mut cell.life {
            Life::Ended(_) => Reached::Ended,
            Life::Closing { .. } => Reached::Closing,
            _ if halted => Reached::Closing,
            Life::Queued { waiting } => {
                waiting.push(message.to_owned());
                Reached::Queued
            }
            Life::Running(Work::Session(open)) => Reached::Open(Arc::clone(open)),
            Life::Running(Work::Program(program)) => match program.told.send(message.to_owned()) {
                Ok(()) => Reached::Told,
                Err(_) => Reached::Closing,
            },
        }
    }

    /// Ask a live agent to stop. The first to ask is who it was stopped by.
    fn ask_to_stop(&self, why: Stop) {
        let mut cell = self.cell();
        if cell.life.state().is_live() {
            cell.halt.by.get_or_insert(why);
            cell.halt.asked.cancel();
        }
    }

    /// Wait until it is neither queued nor working.
    async fn ended(&self) {
        let mut changed = self.changed.subscribe();
        // The sender is this agent, so the channel cannot close while it waits.
        let _ = changed.wait_for(|state| !state.is_live()).await;
    }

    /// What the program that it is said of itself, when it is one.
    async fn known(&self, host: &Arc<dyn ChildHost>) -> Option<Known> {
        {
            let cell = self.cell();
            cell.spec.program.as_ref()?;
            if let Some(known) = &cell.known {
                return Some(known.clone());
            }
        }
        // What cannot be read is tried again the next time.
        let events = program::events(host, &self.home, self.number).await.ok()?;
        let known = Known::of(&events);
        Some(self.cell().known.get_or_insert(known).clone())
    }

    /// What it left behind, with `info` as it stands.
    fn outcome(&self, info: AgentInfo) -> AgentOutcome {
        let cell = self.cell();
        let Some(ended) = cell.life.ended() else {
            return AgentOutcome::new(info, None);
        };
        AgentOutcome::new(info, ended.answer.clone())
            .with_notes(ended.notes.clone())
            .with_files(ended.files.clone())
    }

    /// The agents this one started, read from its log when it is not open.
    async fn below(&self, host: &Arc<dyn ChildHost>, tree: &Tree) -> AgentTable {
        let session = {
            let cell = self.cell();
            if let Below::Stored(below) | Below::Live(below) = &cell.below {
                return below.clone();
            }
            cell.session.clone()
        };
        let Some(session) = session else {
            return AgentTable::default();
        };
        // One that cannot be read is tried again the next time, and what it used stays
        // to be counted, so no limit is judged without it.
        let Ok(events) = stored_events(host, &session).await else {
            return AgentTable::default();
        };
        count(tree, host, &session, &events);
        let below = AgentTable::stored(tree, &session, &events);
        let mut cell = self.cell();
        match &cell.below {
            Below::Unread => {
                cell.below = Below::Stored(below.clone());
                below
            }
            // Someone else was first.
            Below::Stored(first) | Below::Live(first) => first.clone(),
        }
    }

    async fn describe(
        &self,
        host: &Arc<dyn ChildHost>,
        tree: &Tree,
        id: String,
        depth: u8,
    ) -> AgentInfo {
        // Its own log, and those below it, are read once if this process has not
        // seen it work: what it used is counted from there.
        self.below(host, tree).await;
        let known = self.known(host).await;
        let (info, fanout) = {
            let cell = self.cell();
            let ended = cell.life.ended();
            let state = cell.life.state();
            let info = AgentInfo::new(id, self.label.clone(), cell.task.clone(), state)
                .with_reason(ended.and_then(|ended| ended.reason.clone()))
                .with_definition(
                    cell.spec
                        .definition
                        .as_ref()
                        .map(|definition| definition.name.clone()),
                )
                .with_session_id(cell.session.clone())
                .with_depth(depth)
                .with_model(cell.model.clone().or_else(|| cell.spec.model.clone()))
                .with_effort(cell.spec.effort.clone())
                .with_limits(cell.spec.limits)
                .with_started_at_ms(self.started_at_ms)
                .with_ended_at_ms(ended.and_then(|ended| ended.at_ms))
                .with_read_only(cell.spec.read_only)
                .with_enforced(!cell.spec.unenforced)
                .with_workflow(cell.spec.workflow.clone())
                .with_step(cell.spec.step.clone())
                .with_branch(
                    cell.spec
                        .worktree
                        .as_ref()
                        .map(|worktree| worktree.branch.clone()),
                );
            let program = cell.spec.program.as_ref().map(|program| {
                let known = known.unwrap_or_default();
                ProgramInfo::new(program.clone(), known.session)
                    .with_tokens(known.input, known.output)
            });
            (info.with_program(program), cell.fanout())
        };
        if let Some(session) = &info.session_id {
            // One that cannot be read leaves the figures low, which is all a listing
            // can do about it.
            let _ = count_unread(tree, session).await;
        }
        let used = used_by(tree, info.session_id.as_ref());
        with_use(info, used).with_activity(fanout.and_then(|fanout| fanout.activity()))
    }
}

impl Cell {
    fn new(life: Life, task: String, spec: ChildSpawnSpec) -> Self {
        Self {
            life,
            halt: Halt::default(),
            task,
            spec,
            session: None,
            model: None,
            brief: AgentBrief::default(),
            known: None,
            below: Below::Unread,
            assignment: None,
            job: None,
        }
    }

    /// What shows the work, while there is any.
    fn fanout(&self) -> Option<Arc<Fanout>> {
        Some(Arc::clone(match self.life.work()? {
            Work::Session(open) => &open.fanout,
            Work::Program(program) => &program.fanout,
        }))
    }

    /// Its session, while that is open.
    fn open(&self) -> Option<&Arc<Open>> {
        match self.life.work()? {
            Work::Session(open) => Some(open),
            Work::Program(_) => None,
        }
    }

    fn ended_since(&self, ms: u64) -> bool {
        let at = self.life.ended().and_then(|ended| ended.at_ms);
        at.is_some_and(|at| at >= ms)
    }
}

/// What an agent and everything below it used, which is nothing before it has a
/// session.
fn used_by(tree: &Tree, session: Option<&SessionId>) -> Used {
    session
        .map(|session| tree.used(session))
        .unwrap_or_default()
}

fn with_use(info: AgentInfo, used: Used) -> AgentInfo {
    info.with_requests(used.requests)
        .with_tokens(used.tokens)
        .with_cost_micros(used.cost_micros)
}

/// Start an agent below `lineage`'s session.
pub(crate) async fn start(lineage: &Lineage, mut spec: ChildSpec) -> Result<AgentHandle> {
    let asked = Moment::now();
    // Held until the agent is in the log, so a shutdown that begins now waits for it.
    let building = lineage.children.begin_build()?;
    let hosting = &lineage.hosting;
    let place = hosting.place();
    // The settings it was read from are those of this session's directory, which can
    // say less than what this session was itself started under.
    if let Some(most) = place.max_depth {
        spec.max_depth = spec.max_depth.min(most);
    }
    let depth = child_depth(hosting, &spec)?;
    if spec.task.trim().is_empty() {
        return Err(Error::Invalid("an agent needs a task".to_owned()));
    }
    if !hosting.identity().ensure_created(&lineage.emitter) {
        return Err(Error::Invalid(format!(
            "session {} is still opening and cannot be named yet: no agent was started",
            hosting.id()
        )));
    }
    let max_running = spec.max_running.filter(|_| hosting.depth() == 0);
    if let Some(slots) = max_running {
        place.tree.set_slots(slots);
    }
    // What a read-only session starts is read-only, whatever it asked for. It starts also
    // where nothing holds it to that, since nothing holds the session above it either.
    let read_only = place.is_read_only();
    spec.read_only |= read_only;
    spec.allow_unenforced_read_only |= read_only;
    spec.check_agent()?;
    let lent = lineage.lend();
    // Enough of its place to see the limits above it.
    let in_tree = Place {
        tree: place.tree.clone(),
        ..Place::default()
    };
    let program = match spec.program {
        Some(name) => {
            let mut worktree = spec.workspace == AgentWorkspace::Own;
            let request = lineage.request(&lent, &spec, depth, in_tree.clone());
            let program = program::admit(lineage, &request, name, &mut worktree).await?;
            if worktree {
                spec.workspace = AgentWorkspace::Own;
            }
            Some(program)
        }
        None => None,
    };
    let setup = lineage
        .host
        .prepare_agent(&lineage.request(&lent, &spec, depth, in_tree))
        .await?;

    let number = number_for(lineage).await?;
    let unnamed = spec.program.map_or(DEFAULT_LABEL, AgentProgram::as_str);
    let label = spec.label.clone().unwrap_or_else(|| {
        spec.definition
            .as_ref()
            .map_or_else(|| unnamed.to_owned(), |definition| definition.name.clone())
    });
    let label = lent.redaction.redact_text(&label);
    let mut recorded = spec_json(&spec, None, &lent.redaction);
    recorded.worktree = setup.worktree.clone();
    recorded.unenforced = setup.unenforced;
    recorded.max_running = max_running;
    recorded.program = program;
    lineage.emitter.commit(CommittedPayload::AgentQueued {
        id: number.to_string(),
        label: label.clone(),
        spec: recorded.clone(),
    });
    if let Some(error) = lineage.emitter.failure() {
        lineage.host.forget_agent(&recorded).await;
        return Err(Error::Other(format!(
            "the agent was not started: the session log could not be written: {error}"
        )));
    }
    let _ = place.agents.0.host.set(Arc::clone(&lineage.host));
    let agent = Sealed::new(Agent::new(
        number,
        hosting.id().clone(),
        label,
        place.tree.seat(),
        spec.task.clone(),
        recorded,
    ));
    agent.cell().assignment.clone_from(&spec.assignment);
    agent.cell().job.clone_from(&spec.job);
    agent.cell().brief = spec.brief;
    place.agents.insert(agent.clone());
    drop(building);
    if lineage.by == By::Owner {
        // The step of a workflow is told what its file says, not what the owner said.
        if spec.job.is_none() {
            directed(lineage, &agent, true, &spec.task);
        }
        // Once there is an agent to wait for, so the work is not taken for over at once,
        // and before its first step, so the turn that reads its answer is part of it.
        place.tree.attention().owner_spoke(asked);
    }
    put_to_work(lineage, &agent);
    Ok(AgentHandle {
        parent: Some(lineage.clone()),
        host: Arc::clone(&lineage.host),
        tree: place.tree.clone(),
        agent,
        id: number.to_string(),
        depth,
        above: false,
        by: lineage.by,
        start_notes: setup.notes,
    })
}

/// The next number among the jobs of `lineage`'s session.
async fn number_for(lineage: &Lineage) -> Result<u64> {
    match lineage.hosting.background() {
        Some(background) => background
            .next_id(0)
            .await?
            .parse()
            .map_err(|error| Error::Other(format!("the job has no number: {error}"))),
        None => lineage.hosting.place().agents.next_number(0),
    }
}

/// Record that the owner started `agent` of `lineage`'s session or told it `text`, and
/// leave it for the session's model to read.
fn directed(lineage: &Lineage, agent: &Agent, started: bool, text: &str) {
    let redaction = lineage.hosting.redaction();
    let text = redaction.redact_text(text);
    let id = agent.number.to_string();
    let seq = lineage
        .emitter
        .commit_numbered(CommittedPayload::AgentDirected {
            id: id.clone(),
            label: agent.label.clone(),
            started,
            text: text.clone(),
        });
    // One that is not in the log ends the session, which then asks its model nothing.
    if let Some(seq) = seq {
        lineage.hosting.place().agents.mail().direct(Directed {
            seq,
            id,
            label: name(&agent.label),
            started,
            words: text,
        });
    }
}

/// Take over the agents a resumed session's log names: end the ones a crash cut off,
/// and leave every answer that was never delivered for the owner's next turn.
/// Nothing starts again by itself.
pub(crate) async fn resume(lineage: &Lineage, events: &[Event]) {
    let place = lineage.hosting.place();
    count(&place.tree, &lineage.host, lineage.hosting.id(), events);
    let recorded = record::recorded(events);
    if recorded.is_empty() {
        return;
    }
    for unread in record::undelivered(events) {
        place.agents.mail().direct(Directed {
            label: name(&unread.label),
            ..unread
        });
    }
    // Nothing else says it before the next agent is started, and one that is only
    // continued takes a slot too.
    if lineage.hosting.depth() == 0
        && let Some(slots) = recorded
            .values()
            .rev()
            .find_map(|stored| stored.spec.max_running)
    {
        place.tree.set_slots(slots);
    }
    let _ = place.agents.0.host.set(Arc::clone(&lineage.host));
    for mut stored in recorded.into_values() {
        let cut_off = stored.state.is_none();
        let latest = cut_off || stored.owed.last().is_some_and(|owed| !owed.continued);
        let (number, label) = (stored.number, stored.label.clone());
        let mut facts = Vec::new();
        let mut files = Vec::new();
        let mut uncommitted = Vec::new();
        if cut_off && let Some(session) = &stored.session {
            retire_below(&lineage.host, session).await;
        }
        // Closed already when it ended and nobody was told: closing it again changes
        // nothing and says what is there.
        if latest && stored.spec.worktree.is_some() && !stored.unmade() {
            let work = closed(lineage, &stored.spec, &number.to_string()).await;
            facts = work.facts;
            files = work.files;
            uncommitted = work.uncommitted;
        }
        let session = stored.session.clone();
        // What cannot be read has no words to tell, and is told as that.
        let said = match &session {
            Some(session) if cut_off || !stored.owed.is_empty() => {
                stored_events(&lineage.host, session)
                    .await
                    .unwrap_or_default()
            }
            None if stored.spec.program.is_some() && (cut_off || !stored.owed.is_empty()) => {
                program::events(&lineage.host, lineage.hosting.id(), number)
                    .await
                    .unwrap_or_default()
            }
            _ => Vec::new(),
        };
        if cut_off {
            let turn = record::turn_since(&said, stored.turn.as_ref());
            // A step answers to its run, which says itself what became of it.
            let reported = stored.spec.step.is_some();
            stored.state = Some(AgentState::Interrupted);
            lineage.emitter.commit(CommittedPayload::AgentEnded {
                id: number.to_string(),
                state: AgentState::Interrupted,
                child_id: session.clone(),
                turn: turn.clone(),
                reported,
            });
            let after = stored.turn.clone();
            stored.turn = turn.clone().or(stored.turn.take());
            if !reported {
                stored.owed.push(Owed {
                    state: AgentState::Interrupted,
                    turn,
                    after,
                    continued: false,
                });
            }
        }
        let owed = std::mem::take(&mut stored.owed);
        let agent = Sealed::new(Agent::stored(&place.tree, lineage.hosting.id(), stored));
        place.agents.insert(agent.clone());
        if owed.is_empty() {
            continue;
        }
        let state = agent.state();
        facts.insert(0, headline(number, &label, state));
        for owed in owed {
            let answer = record::words_for(&said, &owed);
            let (facts, reason, files, uncommitted) = if owed.continued {
                (
                    vec![continued(number, &label, owed.state)],
                    None,
                    Vec::new(),
                    Vec::new(),
                )
            } else {
                if let Some(ended) = agent.cell().life.ended_mut() {
                    ended.answer.clone_from(&answer);
                }
                let reason = cut_off.then(|| Stop::Exiting.reason());
                (
                    std::mem::take(&mut facts),
                    reason,
                    std::mem::take(&mut files),
                    std::mem::take(&mut uncommitted),
                )
            };
            drop(place.agents.mail().post(Report {
                agent: ReportedAgent::new(number.to_string(), session.clone(), owed.turn),
                facts,
                words: words(reason, answer.as_deref(), &files, &uncommitted),
                wakes: false,
                is_look: false,
            }));
        }
    }
}

/// Take down the worktrees of what an agent that a crash cut off had started. They
/// ended with it, and nobody else would look at them until it is continued. Before its
/// own, because theirs were made from it.
fn retire_below<'a>(
    host: &'a Arc<dyn ChildHost>,
    session: &'a SessionId,
) -> futures::future::BoxFuture<'a, ()> {
    Box::pin(async move {
        // What cannot be read is left as it is, and is settled if it is continued.
        let events = stored_events(host, session).await.unwrap_or_default();
        for below in record::recorded(&events).into_values() {
            if below.state.is_none()
                && let Some(session) = &below.session
            {
                retire_below(host, session).await;
            }
            if below.spec.worktree.is_some() && !below.unmade() {
                host.retire_agent(&below.spec).await;
            }
        }
    })
}

/// Run one stretch of an agent's work on the session's own runtime.
fn put_to_work(lineage: &Lineage, agent: &Sealed<Agent>) {
    let (lineage, agent) = (lineage.clone(), agent.clone());
    let children = lineage.children.clone();
    children.spawn_driver(async move {
        // An agent whose task died is one its parent would wait for without end.
        let ending =
            futures::FutureExt::catch_unwind(std::panic::AssertUnwindSafe(work(&lineage, &agent)))
                .await
                .unwrap_or_else(|_| {
                    Ending::new(
                        AgentState::Failed,
                        Some("the agent panicked; this is a servo bug".to_owned()),
                    )
                });
        finish(&lineage, &agent, ending).await;
    });
}

/// From the queue to the last turn.
async fn work(lineage: &Lineage, agent: &Sealed<Agent>) -> Ending {
    let stop = agent.cell().halt.asked.clone();
    tokio::select! {
        biased;
        () = stop.cancelled() => return stopped(agent),
        () = agent.seat.take(Turnstile::Starting) => {}
    }
    let is_program = agent.cell().spec.program.is_some();
    if is_program {
        let ending = program::work(lineage, agent, &stop).await;
        if lineage.children.is_stopping() && ending.state == AgentState::Failed {
            agent.ask_to_stop(Stop::Exiting);
            return stopped(agent);
        }
        return ending;
    }
    let open = match open(lineage, agent).await {
        Ok(open) => open,
        Err(_) if lineage.children.is_stopping() => {
            agent.ask_to_stop(Stop::Exiting);
            return stopped(agent);
        }
        Err(error) => return Ending::new(AgentState::Failed, Some(error.to_string())),
    };
    // Taken in one step with the session becoming reachable: a message sent now
    // either joins the task or reaches the session, and is not left in between.
    let (first, beside, assignment) = {
        let mut cell = agent.cell();
        let mut waiting = agent.runs(&mut cell, Work::Session(Arc::clone(&open)));
        let brief = std::mem::take(&mut cell.brief);
        let mut words = vec![cell.task.clone()];
        words.extend((!brief.text.is_empty()).then_some(brief.text));
        words.append(&mut waiting);
        let said = words.join("\n\n");
        (said, brief.beside, cell.assignment.clone())
    };
    let files = assignment.map_or_else(Vec::new, |it| it.attachments());
    let first = Input::new(first)
        .with_attachments(files)
        .with_beside(beside);

    let ending = match open.started.tell(first).await {
        Ok(true) => follow(lineage, agent, &open, &stop).await,
        Ok(false) => ended_early(lineage, agent),
        Err(error) => Ending::new(AgentState::Failed, Some(error.to_string())),
    };
    agent.cell().life.close(true);
    let reason = match ending.state {
        AgentState::Finished => EndReason::Completed,
        AgentState::Stopped | AgentState::Interrupted => EndReason::Interrupted,
        _ => EndReason::Error,
    };
    // Its jobs and its own agents end with it, and its log is let go of, before
    // anyone is told: a message can then open it again.
    let _ = open.started.closer.close(reason).await;
    agent.cell().life.close(false);
    ending
}

/// An agent that was told what it had not committed when it was about to end.
struct Told {
    /// The turn it was told in.
    turn: TurnId,
    /// How it would have ended.
    before: Ending,
}

impl Told {
    /// `ending`, with the answer the agent had given already when it was cut short before it
    /// gave another.
    fn answered(told: Option<Self>, ending: Ending, last: Option<TurnId>) -> Ending {
        match told {
            Some(Self { turn, before }) if last.as_ref() == Some(&turn) || last == before.turn => {
                Ending {
                    answer: before.answer,
                    turn: before.turn,
                    ..ending
                }
            }
            _ => ending,
        }
    }
}

/// Follow a working agent until it has nothing left to do or something ends it.
async fn follow(
    lineage: &Lineage,
    agent: &Sealed<Agent>,
    open: &Arc<Open>,
    stop: &CancellationToken,
) -> Ending {
    let (own_worktree, shared) = {
        let spec = &agent.cell().spec;
        let shared = spec.worktree.as_ref().is_some_and(|held| held.shared);
        (spec.worktree.is_some() && !spec.read_only, shared)
    };
    let mut told: Option<Told> = None;
    // The turn after which its worktree was last looked at.
    let mut looked: Option<TurnId> = None;
    loop {
        let settled = tokio::select! {
            biased;
            () = stop.cancelled() => {
                return Told::answered(told, stopped(agent), open.started.last_turn());
            }
            settled = open.started.settled() => settled,
        };
        let last = settled.last.as_ref().map(|last| last.turn_id.clone());
        if settled.ended {
            let ending = ended_early(lineage, agent).after(&settled);
            return Told::answered(told, ending, last);
        }
        if let Some(ending) = verdict(&settled) {
            return Told::answered(told, ending.after(&settled), last);
        }
        let place = open.lineage.hosting.place();
        // The turn is over and went well. What is left is to find that nothing else
        // is coming, in the one step that also keeps anything else from coming.
        let judged = last.as_ref();
        // Once it ended, nobody can ask it to commit what it worked on.
        let looks = own_worktree && told.is_none() && looked != last;
        let look = || {
            if open.is_quiet(judged, looks) {
                return Some(true);
            }
            // Another turn runs, or ran while nobody looked: it is judged first.
            if open.started.busy() || open.started.last_turn().as_ref() != judged {
                return Some(false);
            }
            // Its own agents need slots to move, so it does not sit on one.
            if place.agents.live() > 0 {
                agent.seat.release();
            }
            None
        };
        let quiet = tokio::select! {
            biased;
            () = stop.cancelled() => return Told::answered(told, stopped(agent), last),
            quiet = open.started.until(look) => quiet,
        };
        if !quiet {
            continue;
        }
        let ending = Ending::new(AgentState::Finished, None).after(&settled);
        if !looks {
            return ending;
        }
        let spec = agent.cell().spec.clone();
        let files = tokio::select! {
            biased;
            () = stop.cancelled() => return Told::answered(told, stopped(agent), last),
            files = lineage.host.uncommitted(&spec) => files,
        };
        // It can have been given more to do meanwhile, and is asked after that.
        if open.is_quiet(judged, true) {
            told = open.tell_uncommitted(&files, shared).map(|turn| Told {
                turn,
                before: ending,
            });
        }
        looked = last;
    }
}

/// How a turn that ended ends the agent, or `None` when it may go on.
fn verdict(settled: &Settled) -> Option<Ending> {
    let last = settled.last.as_ref()?;
    match last.reason {
        TurnReason::Completed => None,
        TurnReason::Interrupted => Some(Ending::new(
            AgentState::Stopped,
            Some("its turn was interrupted".to_owned()),
        )),
        TurnReason::Stopped => {
            let by = last.stopped_by.as_ref();
            let reason = by.map(|by| by.reason.clone());
            match by.and_then(|by| by.kind.as_ref()).map(StopKind::as_str) {
                Some(StopKind::LIMIT) => Some(Ending::new(AgentState::Limited, reason)),
                Some(StopKind::HOOK_FAULT) => Some(Ending::new(AgentState::Failed, reason)),
                // A plugin that ended the turn on purpose ended it well.
                _ => None,
            }
        }
        _ => Some(Ending::new(
            AgentState::Failed,
            Some(
                settled
                    .error
                    .clone()
                    .unwrap_or_else(|| "its turn failed".to_owned()),
            ),
        )),
    }
}

fn stopped(agent: &Agent) -> Ending {
    let why = agent.cell().halt.by.unwrap_or(Stop::Parent);
    Ending::new(why.state(), Some(why.reason().to_owned()))
}

/// The session ended without being asked to by this module.
fn ended_early(lineage: &Lineage, agent: &Agent) -> Ending {
    if lineage.children.is_stopping() {
        agent.ask_to_stop(Stop::Exiting);
        return stopped(agent);
    }
    Ending::new(
        AgentState::Failed,
        Some("its session ended unexpectedly".to_owned()),
    )
}

/// Open the agent's session and start driving it.
async fn open(lineage: &Lineage, agent: &Sealed<Agent>) -> Result<Arc<Open>> {
    let building = lineage.children.begin_build()?;
    let parent = lineage.hosting.place();
    let depth = lineage.hosting.depth().saturating_add(1);
    let (task, recorded, stored, below) = {
        let cell = agent.cell();
        (
            cell.task.clone(),
            cell.spec.clone(),
            cell.session.clone(),
            match &cell.below {
                Below::Live(below) => Some(below.clone()),
                Below::Unread | Below::Stored(_) => None,
            },
        )
    };
    // One whose log this process has not taken over has endings of its own to settle.
    let unsettled = stored.is_some() && below.is_none();
    let place = Place {
        tree: parent.tree.clone(),
        seat: Some(agent.seat.clone()),
        agents: below.unwrap_or_default(),
        read_only: recorded.read_only,
        hold: Arc::default(),
        only_command: None,
        reach: parent.reach,
        max_depth: Some(recorded.max_depth),
        agent: agent.named_below(lineage),
        top: Some(lineage.hosting.top()),
        assignment: agent.cell().assignment.clone(),
        outside: Arc::default(),
        automation: Arc::default(),
        offline: Arc::clone(&parent.offline),
        own: OwnWork::default(),
    };
    let spec = ChildSpec::recorded(&recorded, task);
    let lent = lineage.lend();
    let opened = Arc::clone(&lineage.host)
        .open_agent(AgentOpen {
            child: lineage.request(&lent, &spec, depth, place.clone()),
            recorded: &recorded,
            session: stored.as_ref(),
        })
        .await?;
    let mut session = opened.session;
    let commands = session.commands();
    if stored.is_none() {
        let mut linked = recorded.clone();
        linked.granted = Some(commands.clone());
        link_child(
            lineage,
            &mut session,
            linked,
            Some(agent.number.to_string()),
        )
        .await?;
    }
    let job = agent.cell().job.clone();
    let payer = job.map(|job| hosted::account(lineage.hosting.id(), &job));
    parent.tree.join(
        session.id(),
        Some(payer.as_ref().unwrap_or(lineage.hosting.id())),
        SpendCap::from(recorded.limits),
    );
    let history = opened.fanout.committed();
    count(&parent.tree, &lineage.host, session.id(), &history);
    {
        let mut cell = agent.cell();
        cell.session = Some(session.id().clone());
        cell.model = Some(session.model_selector());
        cell.below = Below::Live(place.agents.clone());
        if cell.spec.granted.is_none() {
            cell.spec.granted = Some(commands.clone());
        }
    }
    let hosting = child_hosting(&session, depth, commands).with_place(place.clone());
    let emitter = session.emitter().clone();
    let background = session.background();
    let below = Lineage {
        hosting: hosting.clone(),
        host: Arc::clone(&lineage.host),
        emitter: emitter.clone(),
        children: lineage.children.clone(),
        by: By::Model,
    };
    if unsettled {
        Box::pin(resume(&below, &history)).await;
    }
    for note in opened.notes {
        place.agents.mail().note(note);
    }
    let hosted = CurrentSession::handle(
        hosting,
        Arc::clone(&lineage.host),
        emitter,
        lineage.children.clone(),
    );
    let interrupt = CancellationToken::new();
    let (started, task) = crate::actor::launch(
        session,
        hosted,
        lineage.children.clone(),
        Some(Arc::clone(&opened.fanout)),
        false,
        Some(interrupt.clone()),
    );
    lineage.children.started(task, interrupt);
    drop(building);
    Ok(Arc::new(Open {
        started,
        lineage: below,
        fanout: opened.fanout,
        background,
    }))
}

/// What agent `id` left in its worktree, and what can be done about it.
async fn closed(lineage: &Lineage, spec: &ChildSpawnSpec, id: &str) -> AgentWork {
    let mut work = lineage.host.close_agent(spec).await;
    if !work.uncommitted.is_empty() {
        work.facts.push(format!(
            "To have it commit or discard them, run: agent send {id} MESSAGE"
        ));
    }
    work
}

/// Write the ending down, and leave the answer for whoever is owed it.
async fn finish(lineage: &Lineage, agent: &Sealed<Agent>, ending: Ending) {
    let hosting = &lineage.hosting;
    let place = hosting.place();
    // Nothing below asks the model, so the slot is somebody else's already.
    agent.seat.release();
    let (spec, session, stopped, assignment) = {
        let mut cell = agent.cell();
        cell.life.close(false);
        (
            cell.spec.clone(),
            cell.session.clone(),
            cell.halt.by,
            cell.assignment.clone(),
        )
    };
    let id = agent.number.to_string();
    let work = if spec.worktree.is_some() {
        closed(lineage, &spec, &id).await
    } else {
        AgentWork::default()
    };
    // One that finished before the stop reached it has an answer nobody has heard.
    let reported = spec.step.is_some()
        || (stopped == Some(Stop::Parent) && ending.state == AgentState::Stopped);
    lineage.emitter.commit(CommittedPayload::AgentEnded {
        id: id.clone(),
        state: ending.state,
        child_id: session.clone(),
        turn: ending.turn.clone(),
        reported,
    });
    let report = (!reported).then(|| {
        let mut facts = vec![headline(agent.number, &agent.label, ending.state)];
        facts.extend(work.facts.iter().cloned());
        Report {
            agent: ReportedAgent::new(id, session.clone(), ending.turn.clone()),
            facts,
            words: words(
                ending.reason.as_deref(),
                ending.answer.as_deref(),
                &work.files,
                &work.uncommitted,
            ),
            // The owner who stopped one is at the session already. An agent that is
            // waiting for this one has nobody else to tell it.
            is_look: false,
            wakes: match stopped {
                Some(Stop::Owner) => hosting.depth() > 0,
                Some(Stop::ParentEnded | Stop::Exiting) => false,
                _ => true,
            },
        }
    });
    let silent = report.as_ref().is_none_or(|report| !report.wakes);
    // Counted before the agent stops being live, so the session never looks as if
    // it had neither an agent to wait for nor an answer to read.
    let posted = match report {
        Some(report) => place.agents.mail().post(report),
        None => place.agents.mail().over(&agent.number.to_string()),
    };
    let ended = Ended {
        state: ending.state,
        reason: ending.reason,
        answer: ending.answer,
        silent,
        notes: work.facts,
        files: work.files,
        retired: false,
        at_ms: Some(now_ms()),
    };
    let left = agent.enter(&mut agent.cell(), Life::Ended(ended));
    drop(left);
    drop(posted);
    // A wake may have been asked for since the answer was put there.
    drop(place.agents.mail().over(&agent.number.to_string()));
    if reported {
        place.agents.mail().stir();
    }
    if let Some(assignment) = assignment {
        // Told last, so what it does next finds the agent ended.
        let outcome = outcome(lineage, agent).await;
        assignment.ended(outcome).await;
    }
}

/// How `agent`, which has ended, left its work.
async fn outcome(lineage: &Lineage, agent: &Agent) -> AgentOutcome {
    let depth = lineage.hosting.depth().saturating_add(1);
    let info = agent
        .describe(
            &lineage.host,
            &lineage.hosting.place().tree,
            agent.number.to_string(),
            depth,
        )
        .await;
    agent.outcome(info)
}

/// `label` as a name in Servo's own message, or above a command the owner is asked to
/// allow. A model chose it, so it may not be a sentence there.
pub(crate) fn name(label: &str) -> String {
    const LONGEST: usize = 40;
    let mut name = String::new();
    for letter in label.chars().take(LONGEST) {
        if letter.is_alphanumeric() || matches!(letter, '_' | '.') {
            name.push(letter);
        } else if !name.ends_with('-') {
            name.push('-');
        }
    }
    name
}

/// How an ending is put after the agent's name.
fn how(state: AgentState) -> &'static str {
    match state {
        AgentState::Finished => "finished",
        AgentState::Failed => "failed",
        AgentState::Limited => "was stopped by a limit",
        AgentState::Interrupted => "was cut off when Servo exited",
        _ => "was stopped",
    }
}

/// What Servo says about an ending that others followed.
fn continued(number: u64, label: &str, state: AgentState) -> String {
    format!(
        "{} before it was given more to do",
        headline(number, label, state)
    )
}

/// What Servo says about an ending, in facts it knows itself. What the agent used is in
/// `agent list`, for a model that asks.
fn headline(number: u64, label: &str, state: AgentState) -> String {
    format!("agent {number} ({}) {}", name(label), how(state))
}

/// What is not Servo's to vouch for: why it failed, what it said, and the names of
/// the files it changed and of those it did not commit.
fn words(
    reason: Option<&str>,
    answer: Option<&str>,
    files: &[String],
    uncommitted: &[String],
) -> String {
    let mut parts = Vec::new();
    if let Some(reason) = reason {
        parts.push(format!("Why it ended: {reason}"));
    }
    match answer {
        Some(answer) => parts.push(answer.to_owned()),
        None => parts.push("It gave no answer.".to_owned()),
    }
    if !files.is_empty() {
        parts.push(format!("Files changed:\n{}", files.join("\n")));
    }
    if !uncommitted.is_empty() {
        parts.push(format!("Files not committed:\n{}", listed(uncommitted)));
    }
    parts.join("\n\n")
}

/// Up to twenty of `files`, a line each, and how many more there are.
fn listed(files: &[String]) -> String {
    const MOST: usize = 20;
    let mut listed = files[..files.len().min(MOST)].join("\n");
    if let Some(more) = files.len().checked_sub(MOST).filter(|more| *more > 0) {
        listed.push_str(&format!("\nand {more} more"));
    }
    listed
}

/// What an agent left behind in its worktree.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AgentWork {
    /// Lines Servo vouches for: the branch, how much changed, and the command that
    /// takes the work.
    pub facts: Vec<String>,
    /// The files it changed. A command named them, so they are not vouched for.
    pub files: Vec<String>,
    /// The files it did not commit, which its worktree still has. A command named these too.
    pub uncommitted: Vec<String>,
}

/// Every agent below `lineage`'s session, each one's own right after it.
pub(crate) async fn list(lineage: &Lineage) -> Vec<AgentInfo> {
    let place = lineage.hosting.place();
    let mut out = Vec::new();
    list_below(
        &lineage.host,
        &place.tree,
        &place.agents,
        "",
        lineage.hosting.depth(),
        &mut out,
    )
    .await;
    out
}

fn list_below<'a>(
    host: &'a Arc<dyn ChildHost>,
    tree: &'a Tree,
    table: &'a AgentTable,
    prefix: &'a str,
    depth: u8,
    out: &'a mut Vec<AgentInfo>,
) -> futures::future::BoxFuture<'a, ()> {
    Box::pin(async move {
        for agent in table.all() {
            let id = format!("{prefix}{}", agent.number);
            let depth = depth.saturating_add(1);
            out.push(agent.describe(host, tree, id.clone(), depth).await);
            let below = agent.below(host, tree).await;
            list_below(host, tree, &below, &format!("{id}."), depth, out).await;
        }
    })
}

/// The agent `lineage`'s session calls `id`: its own by number, and one further down
/// by the numbers on the way to it.
pub(crate) async fn find(lineage: &Lineage, id: &str) -> Option<AgentHandle> {
    let place = lineage.hosting.place();
    let mut parent = Some(lineage.clone());
    let mut table = place.agents.clone();
    let mut depth = lineage.hosting.depth();
    let mut steps = id.split('.').peekable();
    let mut above = false;
    while let Some(step) = steps.next() {
        let agent = table.get(step.parse().ok()?)?;
        depth = depth.saturating_add(1);
        if steps.peek().is_none() {
            return Some(AgentHandle {
                parent,
                host: Arc::clone(&lineage.host),
                tree: place.tree.clone(),
                agent,
                id: id.to_owned(),
                depth,
                above,
                by: lineage.by,
                start_notes: Vec::new(),
            });
        }
        table = agent.below(&lineage.host, &place.tree).await;
        parent = agent.cell().open().map(|open| open.lineage.clone());
        above = true;
    }
    None
}

/// `events` of an agent that is not at work, to read as those of one that is.
fn unwatched(events: Vec<Event>) -> Arc<Fanout> {
    let nobody = || Arc::new(DiscardEvents);
    Fanout::new(nobody(), nobody(), 1, events)
}

/// One agent, as `by` can reach it.
pub(crate) struct AgentHandle {
    /// The session that started it, when that one is open.
    parent: Option<Lineage>,
    host: Arc<dyn ChildHost>,
    tree: Tree,
    agent: Sealed<Agent>,
    id: String,
    depth: u8,
    /// Whether the caller is further up than the session that started it.
    above: bool,
    by: By,
    start_notes: Vec<String>,
}

impl AgentHandle {
    fn fanout(&self) -> Result<Arc<Fanout>> {
        self.agent.cell().fanout().ok_or_else(|| {
            Error::Invalid(format!(
                "agent {} is not at work: it can be watched once it is listed as running",
                self.id
            ))
        })
    }

    fn stop_by(&self) -> Stop {
        match (self.by, self.above) {
            (By::Owner, _) => Stop::Owner,
            (By::Model, true) => Stop::Ancestor,
            (By::Model, false) => Stop::Parent,
        }
    }

    /// The agent has what was said to it at `asked`, which starts the clock if it was the
    /// owner who said it.
    fn heard(&self, asked: Moment) {
        if self.by == By::Owner {
            self.tree.attention().owner_spoke(asked);
        }
    }

    /// Tell the session that started the agent what someone else said to it.
    fn note_message(&self, message: &str) {
        let by = self.stop_by();
        if by == Stop::Parent {
            return;
        }
        let Some(parent) = &self.parent else {
            return;
        };
        if by == Stop::Owner {
            directed(parent, &self.agent, false, message);
            return;
        }
        let agent = format!("agent {} ({})", self.agent.number, name(&self.agent.label));
        parent
            .hosting
            .place()
            .agents
            .mail()
            .note(format!("A session above you sent {agent} a message."));
    }

    /// Put an agent that has ended back to work. `false` when someone else did first.
    async fn continue_with(&self, message: &str, asked: Moment) -> Result<bool> {
        let agent = &self.agent;
        let over = || {
            Error::Invalid(format!(
                "agent {} works for an agent that has ended; continue that one first",
                self.id
            ))
        };
        let parent = self.parent.as_ref().ok_or_else(over)?;
        let (mut spec, session) = {
            let cell = agent.cell();
            (cell.spec.clone(), cell.session.clone())
        };
        let mut had_task = session.is_some();
        if spec.program.is_some() {
            spec.program = Some(program::admit_again(parent, agent).await?);
            let known = agent.known(&self.host).await;
            had_task = known.is_some_and(|known| known.session.is_some());
        }
        if let Some(session) = &session {
            count_limited(&self.tree, session).await.map_err(|error| {
                Error::Invalid(format!(
                    "agent {} has a limit that cannot be checked: {error}",
                    self.id
                ))
            })?;
            if let Some(limit) = self.tree.limit_reached(session) {
                return Err(Error::Invalid(format!(
                    "agent {} is stopped by a limit that still holds: {limit}",
                    self.id
                )));
            }
            self.host.can_continue(session, &spec).await?;
        }
        let building = parent.children.begin_build()?;
        // In one step with finding that the session it works for goes on, which then does not
        // end before this one has.
        let queue = || {
            let mut cell = agent.cell();
            if cell.life.state().is_live() {
                return None;
            }
            let halt = std::mem::take(&mut cell.halt);
            let waiting = Vec::new();
            Some((agent.enter(&mut cell, Life::Queued { waiting }), halt))
        };
        let own = &parent.hosting.place().own;
        let Some((before, halt)) = own.while_open(queue).ok_or_else(over)? else {
            return Ok(false);
        };
        // One that never got a session still has its first task to do.
        let task = if had_task {
            message.to_owned()
        } else {
            format!("{}\n\n{message}", agent.cell().task)
        };
        spec.task = parent.hosting.redaction().redact_text(&task);
        parent.emitter.commit(CommittedPayload::AgentQueued {
            id: agent.number.to_string(),
            label: agent.label.clone(),
            spec: spec.clone(),
        });
        if let Some(error) = parent.emitter.failure() {
            let mut cell = agent.cell();
            cell.halt = halt;
            agent.enter(&mut cell, before);
            return Err(Error::Other(format!(
                "agent {} was not continued: the session log could not be written: {error}",
                self.id
            )));
        }
        {
            let mut cell = agent.cell();
            cell.task = task;
            cell.spec = spec;
        }
        drop(building);
        // Before its first step, as for a new agent.
        self.heard(asked);
        put_to_work(parent, agent);
        Ok(true)
    }
}

#[async_trait]
impl ChildHandle for AgentHandle {
    async fn info(&self) -> AgentInfo {
        self.agent
            .describe(&self.host, &self.tree, self.id.clone(), self.depth)
            .await
    }

    fn start_notes(&self) -> Vec<String> {
        self.start_notes.clone()
    }

    async fn send(&self, message: &str) -> Result<AgentSent> {
        if message.trim().is_empty() {
            return Err(Error::Invalid("there is nothing to send".to_owned()));
        }
        let program = self.agent.cell().spec.program.as_ref().map(|it| it.name);
        if let (By::Model, Some(program), Some(parent)) = (self.by, program, &self.parent) {
            program::refuse_offline(parent, program)?;
        }
        let asked = Moment::now();
        let sent = loop {
            match self.agent.take_message(message) {
                Reached::Queued => {
                    self.heard(asked);
                    break AgentSent::Queued;
                }
                Reached::Told => {
                    self.heard(asked);
                    break AgentSent::Delivered;
                }
                Reached::Open(open) if open.started.tell(Input::new(message)).await? => {
                    self.heard(asked);
                    break AgentSent::Delivered;
                }
                // It is closing, so there is nothing to tell until it has.
                Reached::Open(_) | Reached::Closing => self.agent.ended().await,
                Reached::Ended if self.continue_with(message, asked).await? => {
                    break AgentSent::Continued;
                }
                Reached::Ended => {}
            }
        };
        self.note_message(message);
        Ok(sent)
    }

    async fn assign(&self, assignment: Assignment, job: Option<String>) -> Result<()> {
        let mut cell = self.agent.cell();
        if cell.life.state().is_live() {
            return Err(Error::Invalid(format!("agent {} still works", self.id)));
        }
        cell.assignment = Some(assignment);
        cell.job = job;
        Ok(())
    }

    async fn stop(&self) -> Result<AgentInfo> {
        self.agent.ask_to_stop(self.stop_by());
        self.agent.ended().await;
        Ok(self.info().await)
    }

    async fn wait(&self) -> Result<AgentOutcome> {
        if self.agent.state().is_live()
            && let Some(seat) = self
                .parent
                .as_ref()
                .and_then(|parent| parent.hosting.place().seat.clone())
        {
            // Taken back before the waiting session next asks the model.
            seat.release();
        }
        self.agent.ended().await;
        let info = self.info().await;
        Ok(self.agent.outcome(info))
    }

    async fn events(&self) -> Result<Vec<Event>> {
        if let Ok(fanout) = self.fanout() {
            return Ok(fanout.committed());
        }
        let (session, is_program) = {
            let cell = self.agent.cell();
            (cell.session.clone(), cell.spec.program.is_some())
        };
        match session {
            Some(session) => stored_events(&self.host, &session).await,
            None if is_program => {
                program::events(&self.host, &self.agent.home, self.agent.number).await
            }
            None => Ok(Vec::new()),
        }
    }

    async fn subscribe(&self, since: Option<u64>) -> Result<EventStream> {
        Ok(self.fanout()?.subscribe(since))
    }

    async fn watch(&self, from: WatchFrom) -> Result<Watched> {
        self.fanout()?.watch(from)
    }

    async fn history(&self, before: u64, limit: usize) -> Result<HistoryPage> {
        if let Ok(fanout) = self.fanout() {
            return Ok(fanout.history(before, limit));
        }
        Ok(unwatched(self.events().await?).history(before, limit))
    }

    async fn view(&self, limit: usize) -> Result<Viewed> {
        let (fanout, session, is_program) = {
            let cell = self.agent.cell();
            let is_program = cell.spec.program.is_some();
            (cell.fanout(), cell.session.clone(), is_program)
        };
        let stored = match (&fanout, is_program) {
            (None, true) => Some(self.events().await?).filter(|events| !events.is_empty()),
            _ => None,
        };
        let host = Arc::clone(&self.host);
        let id = self.id.clone();
        let read = move || match (fanout, stored, session) {
            (Some(fanout), ..) => Ok(fanout.view(limit)),
            (None, Some(stored), _) => Ok(unwatched(stored).view(limit)),
            (None, None, Some(session)) => Ok(host.conversation(&session)?.viewed(limit)),
            (None, None, None) => Err(Error::Invalid(format!(
                "agent {id} has not started: its conversation can be read once it is listed as \
                 running"
            ))),
        };
        tokio::task::spawn_blocking(read)
            .await
            .map_err(|error| Error::Other(format!("the log could not be read: {error}")))?
    }

    async fn read_output(&self, seq: u64, offset: u64, limit: Option<usize>) -> Result<OutputPart> {
        let (open, session) = {
            let cell = self.agent.cell();
            (cell.open().cloned(), cell.session.clone())
        };
        let session = session.ok_or_else(|| {
            Error::Invalid(format!("agent {} has not run a command yet", self.id))
        })?;
        let host = Arc::clone(&self.host);
        let read = move || {
            let events = match open {
                Some(open) => open.fanout.history(seq.saturating_add(1), 1).events,
                None => host.stored(&session)?,
            };
            let file = |path: &str| host.saved_output(&session, path);
            printed(&events, file, seq, offset, limit)
        };
        tokio::task::spawn_blocking(read)
            .await
            .map_err(|error| Error::Other(format!("the output could not be read: {error}")))?
    }
}

#[cfg(test)]
pub(crate) mod tests;
