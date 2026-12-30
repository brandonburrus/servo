//! Session-scoped background processes.
//!
//! The host owns the process, its guard record under `<session>/jobs/run/`, and
//! its capped private log under `<session>/jobs/`, which holds only what the
//! session's redaction released. A plugin names the job, asks what happened, and
//! decides what a person sees; it never holds a child.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, UNIX_EPOCH};

use async_trait::async_trait;
use futures::StreamExt as _;
use futures::stream::FuturesUnordered;
use servo_agent_sdk::protocol::connection::ServedPort;
use servo_agent_sdk::{
    AgentState, BackgroundEntry, BackgroundEntryState, BackgroundKill, BackgroundKind,
    BackgroundProcesses, BackgroundStart, BackgroundState, BackgroundStatus, BackgroundUnverified,
    BackgroundWake, BackgroundWakeEvent, BackgroundWakeListener, CallId, Error, ExecChild,
    Executor, ExitStatus, FileAccess, NetworkMode, ProcessSignal, Reaped, RedactionStream, Result,
    Signal, SpawnSpec, WakeReason, WakeRequest, WakeTimer, Warning, readable_time, without_escapes,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::sync::{Mutex as AsyncMutex, watch};
use tokio::task::{JoinHandle, spawn_blocking};

use crate::agents::AgentTable;
use crate::attached_env::Lent;
use crate::clock::now_ms;
use crate::plugins::RedactionBoundary;
use crate::shell::{Closing, take_text};
use crate::supervisor::Supervisor;

/// How long a job that was sent KILL may take to be observed exiting.
const KILL_SETTLE: Duration = Duration::from_secs(2);

/// How many wakes on time alone may fire with nothing from the owner in between. Each one
/// is a turn, and nothing else ends a session that keeps looking.
const MOST_TIMERS: u32 = 50;

/// What the one after those is refused with.
pub(crate) const TOO_MANY_TIMERS: &str = "50 timed wakes fired with nothing from the user in between, so no more are armed until they \
     send a message. End your turn and say where things stand";

/// How the monitor tells the session a listener is still open.
type WarningSink = Arc<dyn Fn(Warning) + Send + Sync>;

/// How often the ports of a job are looked at.
const LISTEN_CHECK: Duration = Duration::from_secs(1);

/// How many looks at a job's ports may fail in a row before it is ended. One can fail
/// because the computer is busy, which says nothing about the job.
const LISTEN_FAILURES: u32 = 3;

/// The largest job id accepted from a caller, in bytes.
const MAX_ID_LEN: usize = 64;

/// How long a finished job's process group has to be observed gone.
const GROUP_SETTLE_TIMEOUT: Duration = Duration::from_secs(2);

/// What one resume reconciliation found among background guards.
#[derive(Clone, Debug, Default)]
pub struct BackgroundReconciliation {
    /// The executor verdicts for guards that were settled or could not be
    /// verified, in the order they were read.
    pub reaped: Vec<Reaped>,
    /// Guards this host could not verify, including ones whose reap failed.
    pub unverified: Vec<BackgroundUnverified>,
    /// Human-readable failures encountered while walking the guard directory.
    pub failed: Vec<String>,
}

struct BackgroundConfig {
    executor: Arc<dyn Executor>,
    env: Vec<(String, String)>,
    lent: Lent,
    grace: Duration,
}

struct Job {
    /// How many bytes of its log are in the file, for a wake that reads it.
    written: watch::Sender<u64>,
    label: Option<String>,
    /// The line of the `bash` call it was, when it was one.
    line: Option<String>,
    excluded: bool,
    /// Local ports this job was allowed to listen on.
    listen: Vec<u16>,
    /// The process it began with.
    pid: Option<u32>,
    status: watch::Sender<BackgroundStatus>,
    signal: Option<Arc<dyn ProcessSignal>>,
    kill: AsyncMutex<()>,
}

impl Job {
    fn new(status: BackgroundStatus, signal: Option<Arc<dyn ProcessSignal>>) -> Self {
        let (sender, _) = watch::channel(status);
        Self {
            written: watch::Sender::new(0),
            label: None,
            line: None,
            excluded: false,
            listen: Vec::new(),
            pid: None,
            status: sender,
            signal,
            kill: AsyncMutex::new(()),
        }
    }

    fn status(&self) -> BackgroundStatus {
        self.status.borrow().clone()
    }
}

struct InflightGuard<'a> {
    background: &'a Background,
    id: String,
}

impl Drop for InflightGuard<'_> {
    fn drop(&mut self) {
        self.background
            .inflight
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.id);
    }
}

/// Why a wake has nothing to say about a job's end.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Told {
    /// A wake or a command's output has told of it.
    Reported,
    /// The model stopped it, so a wake for the first to end waits for another.
    Stopped,
}

#[derive(Default)]
struct WakeState {
    listener: Option<BackgroundWakeListener>,
    /// The pending wakes, each with the ids of the commands it waits for.
    tasks: Vec<(Vec<String>, JoinHandle<()>)>,
    /// The jobs whose end nobody is owed a word about. Ids are never reused.
    told: BTreeMap<String, Told>,
    /// The excluded jobs, whose ends go out with the next message a wake brings.
    excluded: Vec<Excluded>,
    /// The wake that waits for time alone.
    timer: Option<Timer>,
    /// How many of those fired since the owner last said something.
    fired: u32,
}

struct Timer {
    wake: WakeTimer,
    task: JoinHandle<()>,
    /// Tells it from the one that took its place.
    number: u64,
}

/// A job that a wake for all or for any leaves out.
struct Excluded {
    id: String,
    label: Option<String>,
    status: watch::Receiver<BackgroundStatus>,
}

impl WakeState {
    fn call_off(&mut self) {
        for (_, task) in self.tasks.drain(..) {
            task.abort();
        }
        self.stop_timer();
    }

    fn stop_timer(&mut self) -> bool {
        let timer = self.timer.take();
        timer.map(|timer| timer.task.abort()).is_some()
    }

    /// Say that the time of the wake `number` is up, unless another took its place.
    fn timer_up(&mut self, number: u64) {
        let Some(timer) = self.timer.take_if(|timer| timer.number == number) else {
            return;
        };
        self.fired += 1;
        self.send(
            BackgroundWakeEvent::new(Vec::new()).with_why(WakeReason::Timer(timer.wake.time)),
        );
    }

    /// Mark job `id`, and say whether it had no mark yet.
    fn mark(&mut self, id: &str, how: Told) -> bool {
        if self.told.contains_key(id) {
            return false;
        }
        self.told.insert(id.to_owned(), how);
        true
    }

    /// Whether the model stopped the job that `target` is.
    fn stopped(&self, target: &SettledTarget) -> bool {
        matches!(target, SettledTarget::Command(id, ..) if self.told.get(id) == Some(&Told::Stopped))
    }

    /// Whether a pending wake still has something to say about command `id`.
    fn covers(&self, id: &str) -> bool {
        !self.told.contains_key(id)
            && self
                .tasks
                .iter()
                .any(|(ids, task)| !task.is_finished() && ids.iter().any(|held| held == id))
    }

    /// Send the listener what of `settled` has not been told.
    fn deliver(&mut self, settled: Vec<SettledTarget>) {
        if self.listener.is_none() {
            return;
        }
        let news = self.news(settled);
        if !news.is_empty() {
            self.send(wake_event(news));
        }
    }

    /// Say that the job of `output` printed what was waited for, unless its end is
    /// what there is to tell by now.
    fn printed(&mut self, output: &Output) -> bool {
        let id = &output.job.id;
        if self.told.contains_key(id) {
            return true;
        }
        if !output.status.borrow().is_running() {
            return false;
        }
        let at_work = Duration::from_millis(now_ms().saturating_sub(output.job.started_at_ms));
        let names = output
            .job
            .label
            .clone()
            .map(|label| (id.clone(), label))
            .into_iter()
            .collect();
        self.send(
            BackgroundWakeEvent::new(Vec::new())
                .with_why(WakeReason::Output)
                .with_names(names)
                .with_still_running(vec![(id.clone(), BackgroundKind::Command, at_work)]),
        );
        true
    }

    /// Say that the time of `deadline` is up, with what has `settled` since it was set.
    fn time_up(&mut self, deadline: Deadline, settled: Vec<SettledTarget>) {
        if self.listener.is_none() {
            return;
        }
        let ended: Vec<&str> = settled.iter().map(SettledTarget::id).collect();
        let now = now_ms();
        let still: Vec<&BackgroundEntry> = deadline
            .waits_for
            .iter()
            .filter(|entry| {
                !ended.contains(&entry.id.as_str()) && !self.told.contains_key(&entry.id)
            })
            .collect();
        let still_running: Vec<(String, BackgroundKind, Duration)> = still
            .iter()
            .map(|entry| {
                let at_work = Duration::from_millis(now.saturating_sub(entry.started_at_ms));
                (entry.id.clone(), entry.kind, at_work)
            })
            .collect();
        let names: Vec<(String, String)> = still
            .iter()
            .filter_map(|entry| Some((entry.id.clone(), entry.label.clone()?)))
            .collect();
        let news = self.news(settled);
        if news.is_empty() && still_running.is_empty() {
            return;
        }
        // The turn this starts reads the answers that are there.
        let agents: Vec<String> = deadline
            .waits_for
            .iter()
            .filter(|entry| entry.kind == BackgroundKind::Agent)
            .map(|entry| entry.id.clone())
            .collect();
        if let Some(hold) = deadline.hold {
            deadline.agents.mail().let_go(hold, &agents);
        }
        let mut event = wake_event(news);
        event.names.extend(names);
        self.send(
            event
                .with_why(WakeReason::TimeUp(deadline.within))
                .with_still_running(still_running),
        );
    }

    /// What of `settled` a wake has to tell, marked as told. An agent's answer reaches
    /// the session by itself, so a wake does not tell of it.
    fn news(&mut self, mut settled: Vec<SettledTarget>) -> Vec<SettledTarget> {
        settled.retain(|target| match target {
            SettledTarget::Command(id, ..) => self.mark(id, Told::Reported),
            SettledTarget::Agent(..) => false,
        });
        settled.sort_by_key(|target| number(target.id()));
        settled
    }

    /// Send `event`, with the excluded jobs that ended since the last one.
    fn send(&mut self, mut event: BackgroundWakeEvent) {
        let Some(listener) = self.listener.clone() else {
            return;
        };
        let mut also_ended = Vec::new();
        for job in std::mem::take(&mut self.excluded) {
            let status = job.status.borrow().clone();
            if status.is_running() {
                self.excluded.push(job);
            } else if self.mark(&job.id, Told::Reported) {
                event
                    .names
                    .extend(job.label.map(|label| (job.id.clone(), label)));
                also_ended.push((job.id, status));
            }
        }
        listener(event.with_also_ended(also_ended));
    }
}

/// The developer message input a background wake sends the model.
///
/// It has only what Servo knows about each job. No line of a job's output is in it,
/// which would arrive with more authority than it has.
#[must_use]
pub fn wake_prompt(event: &BackgroundWakeEvent) -> String {
    let called = |id: &str| {
        event
            .names
            .iter()
            .find(|(named, _)| named == id)
            // A model chose it, so it may not be a sentence in Servo's own message.
            .map(|(_, name)| format!(" ({})", crate::agents::name(name)))
            .unwrap_or_default()
    };
    let line = |(id, status): &(String, BackgroundStatus)| {
        let called = called(id);
        let ran = status
            .ended_at_ms
            .filter(|_| status.unverified.is_none())
            .map(|ended| format!(" after {}", age(ended.saturating_sub(status.started_at_ms))))
            .unwrap_or_default();
        format!("- {id}{called}: {}{ran}\n", describe_status(status))
    };
    if event.why == WakeReason::Output {
        return printed_prompt(event, &called, line);
    }
    let time_up = match event.why {
        WakeReason::TimeUp(within) => Some(within),
        _ => None,
    };
    if let WakeReason::Timer(time) = event.why {
        return timer_prompt(event, time, line);
    }
    let mut input = match time_up {
        Some(within) if event.still_running.is_empty() => {
            format!("{} is up.\n", readable_time(within.as_secs()))
        }
        Some(within) => {
            let mut said = format!(
                "{} is up. Still running:\n",
                readable_time(within.as_secs())
            );
            said.extend(event.still_running.iter().map(|(id, kind, at_work)| {
                let agent = match kind {
                    BackgroundKind::Agent => "agent ",
                    _ => "",
                };
                format!(
                    "- {agent}{id}{}: running for {}\n",
                    called(id),
                    age(at_work.as_millis() as u64)
                )
            }));
            if !event.jobs.is_empty() {
                said.push_str("Ended:\n");
            }
            said
        }
        None => String::from("Background jobs you asked to wake on ended:\n"),
    };
    input.extend(event.jobs.iter().map(line));
    if !event.also_ended.is_empty() {
        input.push_str("Excluded jobs that ended too:\n");
        input.extend(event.also_ended.iter().map(line));
    }
    if time_up.is_some() {
        input.push_str(
            "Nothing was stopped. This wake is used up: run wake again to keep waiting.\n",
        );
    }
    // An agent has no log, so this is left out when no command is named.
    let commands = !event.jobs.is_empty()
        || !event.also_ended.is_empty()
        || event
            .still_running
            .iter()
            .any(|(_, kind, _)| *kind == BackgroundKind::Command);
    if commands {
        input.push_str("Use job logs <id> for the output, then continue.");
    }
    input.truncate(input.trim_end().len());
    input
}

/// What a wake on time alone says.
fn timer_prompt(
    event: &BackgroundWakeEvent,
    time: Duration,
    line: impl Fn(&(String, BackgroundStatus)) -> String,
) -> String {
    let mut input = format!(
        "{} is up, which you asked to wait.\n",
        readable_time(time.as_secs())
    );
    if !event.also_ended.is_empty() {
        input.push_str("Excluded jobs that ended:\n");
        input.extend(event.also_ended.iter().map(line));
        input.push_str("Use job logs <id> for the output.\n");
    }
    input.push_str(
        "This wake is used up: run wake again to keep waiting, or continue with what you \
         waited for.",
    );
    input
}

/// What a wake on output says.
fn printed_prompt(
    event: &BackgroundWakeEvent,
    called: &impl Fn(&str) -> String,
    line: impl Fn(&(String, BackgroundStatus)) -> String,
) -> String {
    let Some((id, ..)) = event.still_running.first() else {
        return String::new();
    };
    let mut input = format!(
        "Background job {id}{} printed the text you waited for. It is still running.\n",
        called(id)
    );
    if !event.also_ended.is_empty() {
        input.push_str("Excluded jobs that ended too:\n");
        input.extend(event.also_ended.iter().map(line));
    }
    input.push_str(&format!("Use job logs {id} for the output, then continue."));
    input
}

/// A time as its largest whole unit, as `job list` shows an age.
fn age(millis: u64) -> String {
    match millis / 1000 {
        seconds @ 0..=59 => format!("{seconds}s"),
        seconds @ 60..=3599 => format!("{}m", seconds / 60),
        seconds @ 3600..=86_399 => format!("{}h", seconds / 3600),
        seconds => format!("{}d", seconds / 86_400),
    }
}

/// Refuse a listen list no job could be granted, whatever plugin asked for it.
fn check_listen(ports: &[u16]) -> Result<()> {
    if ports.len() > servo_agent_sdk::MAX_LISTEN_PORTS {
        return Err(Error::Invalid(
            "a job may listen on at most four ports".to_owned(),
        ));
    }
    let mut seen = Vec::new();
    for port in ports {
        if *port < servo_agent_sdk::MIN_UNPRIVILEGED_PORT {
            return Err(Error::Invalid(format!(
                "port {port} is below 1024, which a job may not listen on"
            )));
        }
        if *port == servo_agent_sdk::DEFAULT_WEB_PORT {
            return Err(Error::Invalid(format!(
                "port {port} is Servo's own, which a job may not listen on"
            )));
        }
        if seen.contains(port) {
            return Err(Error::Invalid(format!("port {port} was named twice")));
        }
        seen.push(*port);
    }
    Ok(())
}

pub(crate) fn describe_status(status: &BackgroundStatus) -> String {
    if let Some(reason) = &status.unverified {
        return format!("unverified: {reason}");
    }
    if let Some(reason) = &status.reason
        && matches!(status.state, BackgroundState::Killed(_))
    {
        return format!("killed: {reason}");
    }
    match &status.state {
        BackgroundState::Running => "still running".to_owned(),
        BackgroundState::Exited(exit) => describe_exit("exited", exit),
        BackgroundState::Killed(exit) => describe_exit("killed", exit),
        _ => "in an unknown state".to_owned(),
    }
}

fn describe_exit(verb: &str, exit: &ExitStatus) -> String {
    if let Some(code) = exit.code {
        format!("{verb} {code}")
    } else if let Some(signal) = exit.signal {
        format!("{verb} by signal {signal}")
    } else {
        verb.to_owned()
    }
}

/// What one job runs with beyond the session's own environment.
#[derive(Default)]
pub(crate) struct JobPass {
    pub(crate) files: FileAccess,
    /// Variables it gets in place of the session's of the same name.
    pub(crate) env: Vec<(String, String)>,
    /// Names the job to the session, until it is dropped.
    pub(crate) pass: Option<crate::dispatch::Pass>,
}

/// Gives each job its pass, for a session that holds jobs to its permissions.
pub(crate) trait Passes: Send + Sync {
    /// The pass for a job `origin` started, or that no running call did.
    fn issue(&self, origin: Option<&CallId>) -> JobPass;

    /// Whether `call` is a `bash` call of the model that is running.
    fn by_model(&self, call: &CallId) -> bool {
        let _ = call;
        false
    }
}

/// The session-scoped background process service.
pub struct Background {
    passes: RwLock<Option<Arc<dyn Passes>>>,
    jobs_dir: PathBuf,
    guard_dir: PathBuf,
    config: RwLock<BackgroundConfig>,
    redaction: RwLock<RedactionBoundary>,
    log_cap: Arc<AtomicU64>,
    jobs: Mutex<BTreeMap<String, Arc<Job>>>,
    inflight: Mutex<BTreeSet<String>>,
    wake: Arc<Mutex<WakeState>>,
    /// The number of the next wake on time alone.
    timers: AtomicU64,
    /// The session's agents, which share its ids and its wakes with its processes.
    agents: Mutex<AgentTable>,
    /// Where the session is told of something only it can report, such as a
    /// listener left behind by a job that listened on every address.
    warnings: RwLock<Option<WarningSink>>,
}

impl std::fmt::Debug for Background {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Background")
            .field("jobs_dir", &self.jobs_dir)
            .field("guard_dir", &self.guard_dir)
            .finish_non_exhaustive()
    }
}

impl Background {
    /// A service for `session_dir`, spawning through `executor` with `env`.
    #[must_use]
    pub fn new(
        executor: Arc<dyn Executor>,
        env: Vec<(String, String)>,
        grace: Duration,
        session_dir: &Path,
    ) -> Arc<Self> {
        let jobs_dir = session_dir.join("jobs");
        let guard_dir = jobs_dir.join("run");
        Arc::new(Self {
            passes: RwLock::default(),
            jobs_dir,
            guard_dir,
            config: RwLock::new(BackgroundConfig {
                executor,
                env,
                lent: Lent::default(),
                grace,
            }),
            redaction: RwLock::default(),
            log_cap: Arc::new(AtomicU64::new(servo_agent_sdk::DEFAULT_BACKGROUND_LOG_CAP)),
            jobs: Mutex::new(BTreeMap::new()),
            inflight: Mutex::new(BTreeSet::new()),
            wake: Arc::new(Mutex::new(WakeState::default())),
            timers: AtomicU64::new(0),
            agents: Mutex::default(),
            warnings: RwLock::default(),
        })
    }

    /// Give every job started from here on a pass from `passes`.
    pub(crate) fn set_passes(&self, passes: Arc<dyn Passes>) {
        *self.passes.write().unwrap_or_else(|e| e.into_inner()) = Some(passes);
    }

    /// Have the monitor report a leftover listener through `sink`.
    pub(crate) fn set_warning_sink(&self, sink: WarningSink) {
        *self.warnings.write().unwrap_or_else(|e| e.into_inner()) = Some(sink);
    }

    /// Hold `agents` beside the processes.
    pub(crate) fn set_agents(&self, agents: AgentTable) {
        *self.agents.lock().unwrap_or_else(|e| e.into_inner()) = agents;
    }

    fn agents(&self) -> AgentTable {
        self.agents
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// The highest number a job of this session has had, live or not: a log or a
    /// guard keeps its number taken after the process that wrote it is gone.
    fn highest_id(&self) -> u64 {
        let numbered = |dir: &Path, extension: &str| {
            std::fs::read_dir(dir)
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|entry| {
                    entry
                        .file_name()
                        .to_str()?
                        .strip_suffix(extension)?
                        .parse::<u64>()
                        .ok()
                })
                .max()
                .unwrap_or(0)
        };
        let held = self
            .jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .keys()
            .filter_map(|id| id.parse().ok())
            .max()
            .unwrap_or(0);
        numbered(&self.jobs_dir, ".log")
            .max(numbered(&self.guard_dir, ".guard"))
            .max(held)
    }

    /// The directory holding background logs.
    #[must_use]
    pub fn jobs_dir(&self) -> &Path {
        &self.jobs_dir
    }

    /// The directory holding background guard records.
    #[must_use]
    pub fn guard_dir(&self) -> &Path {
        &self.guard_dir
    }

    /// Update the executor, environment, and kill grace from a reloaded shell
    /// without stopping live jobs.
    pub fn reconfigure(
        &self,
        executor: Arc<dyn Executor>,
        env: Vec<(String, String)>,
        grace: Duration,
    ) {
        let mut config = self.config.write().unwrap_or_else(|e| e.into_inner());
        config.executor = executor;
        config.env = env;
        config.grace = grace;
    }

    /// Have the jobs that start from now on take what `lent` gives them.
    pub(crate) fn lend(&self, lent: Lent) {
        self.config.write().unwrap_or_else(|e| e.into_inner()).lent = lent;
    }

    /// Redact the logs of jobs started from here on through `boundary`.
    pub(crate) fn set_redaction(&self, boundary: RedactionBoundary) {
        *self.redaction.write().unwrap_or_else(|e| e.into_inner()) = boundary;
    }

    /// The pass for one job's output, with the values known as it starts.
    fn log_redaction(&self) -> Option<LogRedaction> {
        let boundary = self.redaction.read().unwrap_or_else(|e| e.into_inner());
        boundary.pass().map(|pass| LogRedaction {
            stream: pass.bounded_stream(),
            decoder: Vec::new(),
        })
    }

    /// Keep the host-withheld variable names out of future background spawns.
    pub fn withhold(&self, names: &[String]) {
        if names.is_empty() {
            return;
        }
        let mut config = self.config.write().unwrap_or_else(|e| e.into_inner());
        config.env.retain(|(name, _)| !names.contains(name));
        config.lent.withhold(names);
    }

    fn config(&self) -> (Arc<dyn Executor>, Vec<(String, String)>, Duration) {
        let config = self.config.read().unwrap_or_else(|e| e.into_inner());
        let env = config.lent.over(config.env.clone());
        (config.executor.clone(), env, config.grace)
    }

    fn log_path(&self, id: &str) -> PathBuf {
        self.jobs_dir.join(format!("{id}.log"))
    }

    fn guard_path(&self, id: &str) -> PathBuf {
        self.guard_dir.join(format!("{id}.guard"))
    }

    fn lookup(&self, id: &str) -> Result<Arc<Job>> {
        self.jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .cloned()
            .ok_or_else(|| Error::Invalid(format!("unknown background job {id}")))
    }

    fn ensure_dirs(&self) -> io::Result<()> {
        crate::store::create_dir_private(&self.jobs_dir)?;
        crate::store::create_dir_private(&self.guard_dir)
    }

    /// Settle guards left by a previous host.
    ///
    /// Live jobs in this host are skipped: their worker owns the guard until
    /// the child exits. A guard the executor could not verify stays on disk and
    /// its job is recorded as unverified so every surface refuses to pretend it
    /// stopped.
    pub fn reconcile(&self) -> BackgroundReconciliation {
        let mut found = BackgroundReconciliation::default();
        let entries = match std::fs::read_dir(&self.guard_dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return found,
            Err(error) => {
                found
                    .failed
                    .push(format!("{}: {error}", self.guard_dir.display()));
                return found;
            }
        };
        let (executor, _, _) = self.config();
        let known: BTreeMap<String, Arc<Job>> = self
            .jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(id, job)| (id.clone(), Arc::clone(job)))
            .collect();
        let inflight = self
            .inflight
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    found
                        .failed
                        .push(format!("{}: {error}", self.guard_dir.display()));
                    continue;
                }
            };
            let path = entry.path();
            if path.extension().and_then(std::ffi::OsStr::to_str) != Some("guard") {
                continue;
            }
            let raw_id = path
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default();
            if inflight.contains(&raw_id) {
                continue;
            }
            let started_at_ms = file_mtime_ms(&path).unwrap_or_else(now_ms);
            let id = safe_id(&raw_id).then_some(raw_id.clone());
            if let Some(job) = known.get(&raw_id) {
                let Ok(_guard) = job.kill.try_lock() else {
                    continue;
                };
                if job.status().unverified.is_none() {
                    continue;
                }
                let result = executor.reap(&path);
                self.settle_reconciled_guard(
                    &mut found,
                    &path,
                    &raw_id,
                    id,
                    started_at_ms,
                    result,
                    Some(job),
                );
                continue;
            }
            let result = executor.reap(&path);
            self.settle_reconciled_guard(
                &mut found,
                &path,
                &raw_id,
                id,
                started_at_ms,
                result,
                None,
            );
        }
        found
    }

    #[allow(clippy::too_many_arguments)]
    fn settle_reconciled_guard(
        &self,
        found: &mut BackgroundReconciliation,
        path: &Path,
        raw_id: &str,
        id: Option<String>,
        started_at_ms: u64,
        result: Result<Reaped>,
        existing: Option<&Arc<Job>>,
    ) {
        match result {
            Ok(verdict @ (Reaped::Stopped { .. } | Reaped::Gone)) => {
                let _ = std::fs::remove_file(path);
                if let Some(job) = existing {
                    let current = job.status();
                    let status = BackgroundStatus::new(
                        BackgroundState::Killed(reaped_kill_status()),
                        current.log,
                        current.started_at_ms,
                    )
                    .with_truncated(current.truncated)
                    .with_ended_at_ms(Some(now_ms()));
                    job.status.send_replace(status);
                    found.reaped.push(verdict);
                } else if let Some(id) = id {
                    let status = BackgroundStatus::new(
                        BackgroundState::Killed(reaped_kill_status()),
                        self.log_path(&id),
                        started_at_ms,
                    )
                    .with_ended_at_ms(Some(now_ms()));
                    self.insert_reconciled(&id, status);
                    found.reaped.push(verdict);
                }
            }
            Ok(Reaped::Unverified { pid, reason }) => {
                if let Some(job) = existing {
                    job.status.send_modify(|status| {
                        status.unverified = Some(reason.clone());
                    });
                } else if let Some(id) = id {
                    let status = BackgroundStatus::new(
                        BackgroundState::Running,
                        self.log_path(&id),
                        started_at_ms,
                    )
                    .with_unverified(Some(reason.clone()));
                    self.insert_reconciled(&id, status);
                }
                found
                    .unverified
                    .push(BackgroundUnverified::new(raw_id.to_owned(), reason.clone()));
                found.reaped.push(Reaped::Unverified { pid, reason });
            }
            Ok(_) => {}
            Err(error) => {
                let reason = error.to_string();
                if let Some(job) = existing {
                    job.status.send_modify(|status| {
                        status.unverified = Some(reason.clone());
                    });
                } else if let Some(id) = id {
                    let status = BackgroundStatus::new(
                        BackgroundState::Running,
                        self.log_path(&id),
                        started_at_ms,
                    )
                    .with_unverified(Some(reason.clone()));
                    self.insert_reconciled(&id, status);
                }
                found
                    .unverified
                    .push(BackgroundUnverified::new(raw_id.to_owned(), reason));
                found.failed.push(format!("{}: {error}", path.display()));
            }
        }
    }

    async fn reconcile_unknown_guards(&self) -> BackgroundReconciliation {
        let mut found = BackgroundReconciliation::default();
        let entries = match std::fs::read_dir(&self.guard_dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return found,
            Err(error) => {
                found
                    .failed
                    .push(format!("{}: {error}", self.guard_dir.display()));
                return found;
            }
        };
        let (executor, _, _) = self.config();
        let known: BTreeSet<String> = self
            .jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .keys()
            .cloned()
            .collect();
        let inflight = self
            .inflight
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let mut guards = Vec::new();
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    found
                        .failed
                        .push(format!("{}: {error}", self.guard_dir.display()));
                    continue;
                }
            };
            let path = entry.path();
            if path.extension().and_then(std::ffi::OsStr::to_str) != Some("guard") {
                continue;
            }
            let raw_id = path
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default();
            if known.contains(&raw_id) || inflight.contains(&raw_id) {
                continue;
            }
            let started_at_ms = file_mtime_ms(&path).unwrap_or_else(now_ms);
            let id = safe_id(&raw_id).then_some(raw_id.clone());
            guards.push((path, raw_id, id, started_at_ms));
        }
        let results = futures::future::join_all(guards.into_iter().map(
            |(path, raw_id, id, started_at_ms)| {
                let executor = Arc::clone(&executor);
                async move {
                    let result = reap_offloaded(executor, path.clone()).await;
                    (path, raw_id, id, started_at_ms, result)
                }
            },
        ))
        .await;
        for (path, raw_id, id, started_at_ms, result) in results {
            self.settle_reconciled_guard(
                &mut found,
                &path,
                &raw_id,
                id,
                started_at_ms,
                result,
                None,
            );
        }
        found
    }

    fn insert_reconciled(&self, id: &str, status: BackgroundStatus) {
        let job = Arc::new(Job::new(status, None));
        self.jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.to_owned(), job);
    }

    async fn wait_for_terminal(
        &self,
        id: &str,
        timeout: Option<Duration>,
    ) -> Result<BackgroundStatus> {
        let job = self.lookup(id)?;
        let current = job.status();
        if let Some(reason) = &current.unverified {
            return Err(Error::Process(format!(
                "background job {id} is unverified: {reason}"
            )));
        }
        if !current.state.is_running() {
            return Ok(current);
        }
        if timeout.is_some_and(|timeout| timeout.is_zero()) {
            return Ok(current);
        }
        let status = wait_status(&job.status, timeout).await;
        if let Some(reason) = &status.unverified {
            return Err(Error::Process(format!(
                "background job {id} is unverified: {reason}"
            )));
        }
        Ok(status)
    }

    async fn start_inner(
        &self,
        job: &BackgroundStart,
        guard_path: PathBuf,
        log_path: PathBuf,
    ) -> Result<BackgroundStatus> {
        let BackgroundStart {
            id,
            argv,
            cwd,
            origin,
            listen,
            ..
        } = job;
        if !cwd.is_dir() {
            return Err(Error::Invalid(format!(
                "working directory {} does not exist",
                cwd.display()
            )));
        }
        // Refused before anything runs, so that a start that fails arms nothing.
        if job.wake
            && self
                .wake
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .listener
                .is_none()
        {
            return Err(Error::Invalid(
                "no session is listening for background wake-ups".to_owned(),
            ));
        }
        self.ensure_dirs()
            .map_err(|error| Error::Process(format!("could not create jobs directory: {error}")))?;
        let (executor, mut env, _) = self.config();
        let passes = self
            .passes
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let JobPass {
            files,
            env: own,
            pass,
        } = passes
            .map(|passes| passes.issue(origin.as_ref()))
            .unwrap_or_default();
        env.retain(|(name, _)| !own.iter().any(|(replaced, _)| replaced == name));
        env.extend(own);
        executor.prepare().await;
        if let Some(pass) = &pass {
            pass.root.starting();
        }

        let mut reserve = OpenOptions::new();
        reserve.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            reserve.mode(0o600);
        }
        let reserved = reserve.open(&guard_path).map_err(|error| {
            if error.kind() == io::ErrorKind::AlreadyExists {
                Error::Invalid(format!("background job id {id} is already in use"))
            } else {
                Error::Process(format!("could not reserve job guard: {error}"))
            }
        })?;
        drop(reserved);

        let mut child = match executor.spawn(
            SpawnSpec::new(argv[0].clone(), cwd.clone())
                .with_args(argv[1..].to_vec())
                .with_env(env)
                .with_files(files)
                .with_listen(listen.clone()),
        ) {
            Ok(child) => child,
            Err(error) => {
                let _ = std::fs::remove_file(&guard_path);
                return Err(error);
            }
        };
        if let Err(error) = child.guard(&guard_path) {
            let _ = child.signal_group(Signal::Kill);
            return match child.wait().await {
                Ok(_) => {
                    let _ = std::fs::remove_file(&guard_path);
                    Err(error)
                }
                Err(wait_error) => {
                    let _ = child.signal_group(Signal::Kill);
                    Err(Error::Process(format!(
                        "{error}; the child did not stop after KILL: {wait_error}"
                    )))
                }
            };
        }
        if let Some(pass) = &pass {
            pass.root.started(child.process_id());
        }
        let log_file = match create_private_file(&log_path) {
            Ok(file) => file,
            Err(error) => {
                let _ = child.signal_group(Signal::Kill);
                return match child.wait().await {
                    Ok(_) => {
                        let _ = std::fs::remove_file(&guard_path);
                        Err(Error::Process(format!(
                            "could not create job log {}: {error}",
                            log_path.display()
                        )))
                    }
                    Err(wait_error) => Err(Error::Process(format!(
                        "could not create job log {}: {error}; \
                         the child did not stop after KILL: {wait_error}",
                        log_path.display()
                    ))),
                };
            }
        };
        let output = child.output();
        let status = BackgroundStatus::new(BackgroundState::Running, log_path, now_ms());
        let signal = child.signal_handle();
        let BackgroundStart {
            label,
            excluded,
            wake,
            ..
        } = job;
        let job = Job {
            label: label.clone(),
            excluded: *excluded,
            listen: listen.clone(),
            pid: child.process_id(),
            ..Job::new(status.clone(), signal)
        };
        let log = self.log(&job, log_file);
        self.launch(
            Launch {
                id: id.clone(),
                job: Arc::new(job),
                guard: guard_path,
                log,
                redaction: self.log_redaction(),
                // The job speaks for itself for as long as it runs.
                held: Box::new(pass),
            },
            *wake,
            child,
            output,
        );
        Ok(status)
    }

    fn log(&self, job: &Job, file: File) -> JobLog {
        JobLog {
            file: tokio::fs::File::from_std(file),
            published: job.written.clone(),
            cap: self.log_cap.load(Ordering::Relaxed),
            written: 0,
            pending: Vec::new(),
            stopped: false,
            status: job.status.clone(),
        }
    }

    /// List a job whose process runs already, and look after it until it ends.
    fn launch(
        &self,
        launch: Launch,
        wake: bool,
        child: Box<dyn ExecChild>,
        output: Box<dyn AsyncRead + Send + Unpin>,
    ) {
        let Launch {
            id,
            job,
            guard,
            log,
            redaction,
            held,
        } = launch;
        // Watched before anything can see the process end, so a job that ends at once
        // still wakes the session.
        {
            let mut state = self.wake.lock().unwrap_or_else(|e| e.into_inner());
            if job.excluded {
                state.excluded.push(Excluded {
                    id: id.clone(),
                    label: job.label.clone(),
                    status: job.status.subscribe(),
                });
            }
            if wake {
                let target = Target::Command(id.clone(), job.label.clone(), job.status.subscribe());
                let handle = tokio::spawn(dispatch_wake(
                    true,
                    vec![target],
                    Until::default(),
                    Arc::clone(&self.wake),
                ));
                state.tasks.push((vec![id.clone()], handle));
            }
        }
        self.jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id, Arc::clone(&job));
        let (executor, _, _) = self.config();
        if !job.listen.is_empty()
            && executor.posture().sandboxed
            && executor.posture().network.mode != NetworkMode::Open
        {
            let sink = self
                .warnings
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            let job = Arc::clone(&job);
            let monitor = Arc::clone(&executor);
            tokio::spawn(async move {
                monitor_listen(job, monitor, sink).await;
            });
        }
        let (signal, sender) = (job.signal.clone(), job.status.clone());
        tokio::spawn(async move {
            let _held = held;
            supervise(
                child, output, log, redaction, guard, executor, signal, sender,
            )
            .await;
        });
    }

    fn listens(&self) -> bool {
        let state = self.wake.lock().unwrap_or_else(|e| e.into_inner());
        state.listener.is_some()
    }

    /// Get everything ready for the running command `child` to go on as a job that
    /// `adopted` describes. Until [`Berth::take`] is called the command is still the
    /// caller's, who also keeps it when this fails.
    pub(crate) async fn berth(
        &self,
        child: &mut Supervisor,
        adopted: Adopted,
    ) -> Result<Berth<'_>> {
        // Without a wake or a way to stop it, the model could only lose sight of it.
        if !self.listens() {
            return Err(Error::Invalid(
                "no session is listening for background wake-ups".to_owned(),
            ));
        }
        let signal = child.signal_handle().ok_or_else(|| {
            Error::Process("the command has no process group to signal".to_owned())
        })?;
        self.ensure_dirs()
            .map_err(|error| Error::Process(format!("could not create jobs directory: {error}")))?;
        let id = self.next_id(0).await?;
        let (log_path, guard) = (self.log_path(&id), self.guard_path(&id));
        let inflight = self.reserve(&id, &log_path, &guard)?;
        let file = create_private_file(&log_path)
            .map_err(|error| Error::Process(format!("could not create job log: {error}")))?;
        if let Err(error) = child.move_guard(&guard) {
            let _ = std::fs::remove_file(&log_path);
            return Err(error);
        }
        let started_at_ms = now_ms().saturating_sub(adopted.ran.as_millis() as u64);
        let status = BackgroundStatus::new(BackgroundState::Running, log_path, started_at_ms);
        let job = Job {
            label: Some(adopted.label),
            line: Some(adopted.line),
            ..Job::new(status, Some(signal))
        };
        let log = self.log(&job, file);
        Ok(Berth {
            background: self,
            _inflight: inflight,
            launch: Launch {
                id,
                job: Arc::new(job),
                guard,
                log,
                redaction: self.log_redaction(),
                held: Box::new(()),
            },
        })
    }

    /// Keep `id` for one start, unless something has it already.
    fn reserve(&self, id: &str, log: &Path, guard: &Path) -> Result<InflightGuard<'_>> {
        let mut inflight = self.inflight.lock().unwrap_or_else(|e| e.into_inner());
        let exists = self
            .jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(id)
            || inflight.contains(id)
            || log.exists()
            || guard.exists();
        if exists {
            return Err(Error::Invalid(format!(
                "background job id {id} is already in use"
            )));
        }
        inflight.insert(id.to_owned());
        Ok(InflightGuard {
            background: self,
            id: id.to_owned(),
        })
    }
}

/// A job whose process runs, about to be listed.
struct Launch {
    id: String,
    job: Arc<Job>,
    guard: PathBuf,
    log: JobLog,
    redaction: Option<LogRedaction>,
    /// What has to last as long as the job does.
    held: Box<dyn std::any::Any + Send>,
}

/// What a running command is called once it is a job.
pub(crate) struct Adopted {
    pub(crate) label: String,
    /// Its command line, redacted.
    pub(crate) line: String,
    /// How long it has run already.
    pub(crate) ran: Duration,
}

/// A job that is ready for the process that is to go on as it.
pub(crate) struct Berth<'a> {
    background: &'a Background,
    _inflight: InflightGuard<'a>,
    launch: Launch,
}

impl Berth<'_> {
    pub(crate) fn id(&self) -> &str {
        &self.launch.id
    }

    pub(crate) fn log_path(&self) -> PathBuf {
        self.launch.job.status().log
    }

    /// The job's log, and what is to redact the rest of the output on its way there.
    pub(crate) fn log(&mut self) -> (&mut JobLog, &mut Option<LogRedaction>) {
        (&mut self.launch.log, &mut self.launch.redaction)
    }

    /// Have `child` go on as the job, with a wake armed for its end and `held` kept
    /// until then.
    pub(crate) fn take(
        self,
        child: Supervisor,
        output: Box<dyn AsyncRead + Send + Unpin>,
        held: Box<dyn std::any::Any + Send>,
    ) {
        let launch = Launch {
            held,
            ..self.launch
        };
        self.background
            .launch(launch, true, child.release(), output);
    }
}

/// One thing a wake waits for.
enum Target {
    Command(String, Option<String>, watch::Receiver<BackgroundStatus>),
    Agent(String, watch::Receiver<AgentState>, AgentTable),
}

/// How a target settled.
enum SettledTarget {
    Command(String, Option<String>, BackgroundStatus),
    /// And whether no answer of it starts a turn: the session stopped it, the owner
    /// did, or the call that ran it took the answer.
    Agent(String, AgentState, bool),
}

impl SettledTarget {
    fn id(&self) -> &str {
        match self {
            Self::Command(id, ..) | Self::Agent(id, ..) => id,
        }
    }
}

/// What ends a wake besides the end of its jobs.
#[derive(Default)]
struct Until {
    deadline: Option<Deadline>,
    output: Option<Output>,
}

/// A line that a job's log is read for.
struct Output {
    text: String,
    path: PathBuf,
    written: watch::Receiver<u64>,
    status: watch::Receiver<BackgroundStatus>,
    redaction: RedactionBoundary,
    /// The job, as it stood when the wake was armed.
    job: BackgroundEntry,
}

impl Output {
    fn has_text(&self, line: &[u8]) -> bool {
        line_has(&String::from_utf8_lossy(line), &self.text, |line| {
            self.redaction.redact_text(line)
        })
    }

    /// Resolve once a finished line of the log has the text. One reader goes through
    /// the file and then waits for more, so no line falls between reading and
    /// watching. A job that ends without the text never resolves it: its end is then
    /// what the wake hears.
    async fn printed(&mut self) {
        let Ok(mut file) = tokio::fs::File::open(&self.path).await else {
            return std::future::pending().await;
        };
        let mut buffer = vec![0u8; 8 * 1024];
        let mut line = Vec::new();
        let mut read = 0;
        loop {
            // Asked first: a job that has ended has written all there will be.
            let ended = !self.status.borrow_and_update().is_running();
            let written = *self.written.borrow_and_update();
            while read < written {
                let want = buffer.len().min((written - read) as usize);
                let Ok(count @ 1..) = file.read(&mut buffer[..want]).await else {
                    break;
                };
                read += count as u64;
                for piece in buffer[..count].split_inclusive(|&byte| byte == b'\n') {
                    line.extend_from_slice(piece);
                    if piece.ends_with(b"\n") {
                        if self.has_text(&line) {
                            return;
                        }
                        line.clear();
                    }
                }
            }
            if ended {
                if !line.is_empty() && self.has_text(&line) {
                    return;
                }
                break;
            }
            let changed = tokio::select! {
                changed = self.written.changed() => changed,
                changed = self.status.changed() => changed,
            };
            if changed.is_err() {
                break;
            }
        }
        std::future::pending().await
    }
}

/// Whether `line` of a log has `text`, read as `job logs` shows it: without terminal
/// escapes, and redacted again, so that it cannot be used to guess a secret.
pub(crate) fn line_has(line: &str, text: &str, redact: impl Fn(&str) -> String) -> bool {
    let plain = without_escapes(line);
    // Redacting is the costly part, and only takes text away.
    plain.contains(text) && redact(&plain).contains(text)
}

/// When a wake stops waiting, and what it needs to say then.
struct Deadline {
    within: Duration,
    /// What the wake waits for, as it stood when it was armed.
    waits_for: Vec<BackgroundEntry>,
    /// The hold the wake put on the agents' answers, when it waits for any.
    hold: Option<u64>,
    agents: AgentTable,
}

impl Target {
    fn id(&self) -> String {
        match self {
            Self::Command(id, ..) | Self::Agent(id, ..) => id.clone(),
        }
    }

    async fn settle(self) -> SettledTarget {
        match self {
            Self::Command(id, label, rx) => {
                SettledTarget::Command(id, label, wait_settled(rx).await)
            }
            Self::Agent(id, mut rx, agents) => {
                let state = rx
                    .wait_for(|state| !state.is_live())
                    .await
                    .map_or(AgentState::Interrupted, |state| *state);
                let silent = agents.ended_silently(&id);
                SettledTarget::Agent(id, state, silent)
            }
        }
    }
}

/// The ids of the agents among `targets`, and of the commands.
fn part(targets: &[Target]) -> (Vec<String>, Vec<String>) {
    let mut agents = Vec::new();
    let mut commands = Vec::new();
    for target in targets {
        match target {
            Target::Agent(id, ..) => agents.push(id.clone()),
            Target::Command(id, ..) => commands.push(id.clone()),
        }
    }
    (agents, commands)
}

fn wake_event(settled: Vec<SettledTarget>) -> BackgroundWakeEvent {
    let mut jobs = Vec::new();
    let mut agents = Vec::new();
    let mut names = Vec::new();
    for target in settled {
        match target {
            SettledTarget::Command(id, label, status) => {
                names.extend(label.map(|label| (id.clone(), label)));
                jobs.push((id, status));
            }
            SettledTarget::Agent(id, state, _) => agents.push((id, state)),
        }
    }
    BackgroundWakeEvent::new(jobs)
        .with_agents(agents)
        .with_names(names)
}

enum WakePlan {
    Watched {
        wait_all: bool,
        targets: Vec<Target>,
        /// The jobs that have ended. The caller says how, so no wake tells of them.
        ended: Vec<String>,
        report: Vec<BackgroundEntry>,
    },
    /// Only agents, whose answers start a turn by themselves. The ones in `until` have
    /// to end before any does.
    Answers {
        until: Vec<String>,
        ended: Vec<String>,
        report: Vec<BackgroundEntry>,
    },
    Nothing {
        ended: Vec<String>,
        report: Vec<BackgroundEntry>,
    },
}

/// Where `id` sorts: by number, which is the order jobs were started in. An id that is
/// not a number, which a caller of an older plugin chose, goes last.
fn number(id: &str) -> (u64, String) {
    (id.parse().unwrap_or(u64::MAX), id.to_owned())
}

fn in_order(entries: &mut [BackgroundEntry]) {
    entries.sort_by_key(|entry| number(&entry.id));
}

impl Background {
    fn wake_plan(&self, selector: &BackgroundWake, timed: bool) -> Result<WakePlan> {
        let (kind, wait_all) = match selector {
            BackgroundWake::Job(id) => {
                return self.wake_plan_for(std::slice::from_ref(id), timed);
            }
            BackgroundWake::Jobs(ids) => return self.wake_plan_for(ids, timed),
            BackgroundWake::All => (None, true),
            BackgroundWake::Any => (None, false),
            BackgroundWake::AllOf(kind) => (Some(*kind), true),
            BackgroundWake::AnyOf(kind) => (Some(*kind), false),
            BackgroundWake::Timer => {
                return Err(Error::Invalid(
                    "a wake on time alone needs the time".to_owned(),
                ));
            }
            _ => {
                return Err(Error::Invalid(
                    "unknown background wake selector".to_owned(),
                ));
            }
        };
        let mut targets = Vec::new();
        let mut report = Vec::new();
        for entry in self.listed(&self.agents()) {
            if kind.is_some_and(|kind| kind != entry.kind) || entry.excluded {
                continue;
            }
            // An unverified job has no watch to arm, but its status is part of the
            // selection, so a caller never mistakes an all-unverified result for
            // "nothing running".
            let unverified = matches!(
                &entry.state,
                BackgroundEntryState::Command(status) if status.unverified.is_some()
            );
            if entry.is_running() {
                targets.extend(self.target(&entry));
            } else if !unverified {
                continue;
            }
            report.push(entry);
        }
        Ok(self.plan(wait_all, targets, Vec::new(), report, timed))
    }

    /// The plan for the jobs `ids` name, which all have to be ones a wake can be on.
    fn wake_plan_for(&self, ids: &[String], timed: bool) -> Result<WakePlan> {
        let entries = self.listed(&self.agents());
        let mut targets = Vec::new();
        let mut ended = Vec::new();
        let mut report: Vec<BackgroundEntry> = Vec::new();
        for id in ids {
            if report.iter().any(|entry| entry.id == *id) {
                continue;
            }
            let Some(entry) = entries.iter().find(|entry| entry.id == *id) else {
                // A job of an earlier run of the session has left its log and nothing
                // else. It has ended, so there is nothing to report or to wait for.
                if safe_id(id) && self.log_path(id).is_file() {
                    continue;
                }
                return Err(Error::Invalid(format!("background job {id} is unknown")));
            };
            if let BackgroundEntryState::Command(status) = &entry.state
                && let Some(reason) = &status.unverified
            {
                return Err(Error::Process(format!(
                    "background job {id} is unverified and cannot be woken on: {reason}"
                )));
            }
            if entry.is_running() {
                targets.extend(self.target(entry));
            } else if entry.kind == BackgroundKind::Command {
                ended.push(id.clone());
            }
            report.push(entry.clone());
        }
        Ok(self.plan(true, targets, ended, report, timed))
    }

    fn plan(
        &self,
        wait_all: bool,
        targets: Vec<Target>,
        ended: Vec<String>,
        report: Vec<BackgroundEntry>,
        timed: bool,
    ) -> WakePlan {
        if targets.is_empty() {
            return WakePlan::Nothing { ended, report };
        }
        let (agents, commands) = part(&targets);
        if commands.is_empty() && !timed {
            return WakePlan::Answers {
                until: if wait_all { agents } else { Vec::new() },
                ended,
                report,
            };
        }
        WakePlan::Watched {
            wait_all,
            targets,
            ended,
            report,
        }
    }

    /// The jobs and agents, without saying which a wake covers. Planning a wake reads
    /// this while it holds the wake lock.
    fn listed(&self, agents: &AgentTable) -> Vec<BackgroundEntry> {
        let mut entries: Vec<BackgroundEntry> = self
            .jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(id, job)| {
                BackgroundEntry::command(id.clone(), job.status())
                    .with_label(job.label.clone())
                    .with_line(job.line.clone())
                    .with_excluded(job.excluded)
            })
            .collect();
        entries.extend(agents.entries());
        in_order(&mut entries);
        entries
    }

    /// The log to read for `text`, of the one command in `report`.
    fn output(&self, text: &str, report: &[BackgroundEntry]) -> Option<Output> {
        let job = report.first()?;
        let held = self
            .jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&job.id)
            .cloned()?;
        Some(Output {
            text: text.to_owned(),
            path: held.status().log,
            written: held.written.subscribe(),
            status: held.status.subscribe(),
            redaction: self
                .redaction
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
            job: job.clone(),
        })
    }

    /// What to wait on for `entry`.
    fn target(&self, entry: &BackgroundEntry) -> Option<Target> {
        let id = entry.id.clone();
        match entry.kind {
            BackgroundKind::Agent => self
                .agents()
                .watch(&id)
                .map(|state| Target::Agent(id, state, self.agents())),
            _ => self
                .jobs
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&id)
                .map(|job| Target::Command(id, job.label.clone(), job.status.subscribe())),
        }
    }

    fn wake_plan_locked(
        &self,
        selector: &BackgroundWake,
        within: Option<Duration>,
        text: Option<&str>,
    ) -> Result<Vec<BackgroundEntry>> {
        let mut state = self.wake.lock().unwrap_or_else(|e| e.into_inner());
        if state.listener.is_none() {
            return Err(Error::Invalid(
                "no session is listening for background wake-ups".to_owned(),
            ));
        }
        if let (BackgroundWake::Timer, Some(time), None) = (selector, within, text) {
            return self.set_timer(&mut state, time).map(|()| Vec::new());
        }
        if text.is_some()
            && !matches!(selector, BackgroundWake::Job(_))
            && !matches!(selector, BackgroundWake::Jobs(ids) if ids.len() == 1)
        {
            return Err(Error::Invalid(
                "a wake on output waits for one command".to_owned(),
            ));
        }
        let plan = self.wake_plan(selector, within.is_some())?;
        let (WakePlan::Watched { ended, .. }
        | WakePlan::Answers { ended, .. }
        | WakePlan::Nothing { ended, .. }) = &plan;
        for id in ended {
            state.mark(id, Told::Reported);
        }
        match plan {
            WakePlan::Watched {
                wait_all,
                targets,
                report,
                ..
            } => {
                let (agents, _) = part(&targets);
                // The answers wait for the last agent and never for a command, which may
                // not end. A wake for the first of them holds none.
                let hold = (!agents.is_empty()).then(|| {
                    let held = if wait_all { agents } else { Vec::new() };
                    self.agents().wake_on(&held)
                });
                let output = text.and_then(|text| self.output(text, &report));
                let deadline = within.map(|within| Deadline {
                    within,
                    waits_for: report
                        .iter()
                        .filter(|entry| entry.is_running())
                        .cloned()
                        .collect(),
                    agents: self.agents(),
                    hold,
                });
                let covered: Vec<String> = targets.iter().map(Target::id).collect();
                state.tasks.retain(|(_, task)| !task.is_finished());
                let handle = tokio::spawn(dispatch_wake(
                    wait_all,
                    targets,
                    Until { deadline, output },
                    Arc::clone(&self.wake),
                ));
                state.tasks.push((covered, handle));
                Ok(report)
            }
            WakePlan::Answers { until, report, .. } => {
                self.agents().wake_on(&until);
                Ok(report)
            }
            WakePlan::Nothing { report, .. } => Ok(report),
        }
    }

    /// Wake after `time`, in place of the wake that waits for time already.
    fn set_timer(&self, state: &mut WakeState, time: Duration) -> Result<()> {
        if state.fired >= MOST_TIMERS {
            return Err(Error::Invalid(TOO_MANY_TIMERS.to_owned()));
        }
        state.stop_timer();
        let number = self.timers.fetch_add(1, Ordering::Relaxed);
        let wake = Arc::clone(&self.wake);
        let task = tokio::spawn(async move {
            tokio::time::sleep(time).await;
            wake.lock()
                .unwrap_or_else(|e| e.into_inner())
                .timer_up(number);
        });
        state.timer = Some(Timer {
            wake: WakeTimer::new(time, now_ms()),
            task,
            number,
        });
        Ok(())
    }

    /// The owner said something, so the wakes on time alone are counted anew.
    pub(crate) fn heard_owner(&self) {
        self.wake.lock().unwrap_or_else(|e| e.into_inner()).fired = 0;
    }

    /// Take over from the session when it reads what its agents answered: `listener` is
    /// told that an answer is waiting, and [`Closer::read_answers`](crate::Closer::read_answers)
    /// has it read. Like the wake listener, it is gone once the session ends.
    pub fn set_answer_listener(&self, listener: impl Fn() + Send + Sync + 'static) {
        self.agents().mail().set_listener(listener);
    }

    /// Whether something the session started will still have it take a turn: a wake it
    /// armed, an agent that works, or an answer it has not read.
    #[must_use]
    pub fn has_more_to_say(&self) -> bool {
        let agents = self.agents();
        self.has_pending_wake() || agents.live() > 0 || agents.has_unread()
    }

    /// Have no job wake the session that was to. One can be told to again.
    pub(crate) fn call_off_wakes(&self) {
        let mut state = self.wake.lock().unwrap_or_else(|e| e.into_inner());
        state.call_off();
    }

    /// Whether a wake this session armed is still waiting for its jobs.
    #[must_use]
    pub fn has_pending_wake(&self) -> bool {
        let mut state = self.wake.lock().unwrap_or_else(|e| e.into_inner());
        state.tasks.retain(|(_, task)| !task.is_finished());
        !state.tasks.is_empty() || state.timer.is_some()
    }
}

impl Drop for Background {
    fn drop(&mut self) {
        self.wake
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .call_off();
    }
}

async fn wait_settled(mut rx: watch::Receiver<BackgroundStatus>) -> BackgroundStatus {
    loop {
        let current = rx.borrow_and_update().clone();
        if !current.is_running() {
            return current;
        }
        if rx.changed().await.is_err() {
            return rx.borrow().clone();
        }
    }
}

async fn dispatch_wake(
    wait_all: bool,
    targets: Vec<Target>,
    until: Until,
    wake: Arc<Mutex<WakeState>>,
) {
    let Until {
        deadline,
        mut output,
    } = until;
    let mut waiting: FuturesUnordered<_> = targets.into_iter().map(Target::settle).collect();
    let within = deadline.as_ref().map(|deadline| deadline.within);
    let time_up = async move {
        match within {
            Some(within) => tokio::time::sleep(within).await,
            None => std::future::pending().await,
        }
    };
    tokio::pin!(time_up);
    let mut settled = Vec::new();
    let mut looking = output.is_some();
    // The listener runs under the same lock that installs and clears it, so a
    // session that has cleared its listener is never called after it returned.
    loop {
        tokio::select! {
            // What has ended is heard before the time it did not use.
            biased;
            () = async {
                match &mut output {
                    Some(output) => output.printed().await,
                    None => std::future::pending().await,
                }
            }, if looking => {
                looking = false;
                if let Some(output) = &output
                    && wake
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .printed(output)
                {
                    return;
                }
            }
            next = waiting.next() => match next {
                Some(target) if wait_all => settled.push(target),
                Some(target) => {
                    let mut state = wake.lock().unwrap_or_else(|e| e.into_inner());
                    // The first to end is one the session still has to hear of. What
                    // it stopped, and an agent that sends no answer, is passed over.
                    if state.stopped(&target) || matches!(target, SettledTarget::Agent(.., true)) {
                        settled.push(target);
                    } else {
                        state.deliver(vec![target]);
                        return;
                    }
                }
                None => break,
            },
            () = &mut time_up => {
                if let Some(deadline) = deadline {
                    wake.lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .time_up(deadline, settled);
                }
                return;
            }
        }
    }
    if wait_all {
        wake.lock()
            .unwrap_or_else(|e| e.into_inner())
            .deliver(settled);
    }
}

#[async_trait]
impl BackgroundProcesses for Background {
    async fn start(&self, id: &str, argv: &[String], cwd: &Path) -> Result<BackgroundStatus> {
        self.start_for(&BackgroundStart::new(id, argv.to_vec(), cwd))
            .await
    }

    async fn start_for(&self, job: &BackgroundStart) -> Result<BackgroundStatus> {
        let BackgroundStart {
            id, argv, listen, ..
        } = job;
        check_listen(listen)?;
        if !safe_id(id) {
            return Err(Error::Invalid(format!(
                "background job id {id} is not a safe single path component"
            )));
        }
        if argv.first().is_none_or(String::is_empty) {
            return Err(Error::Invalid(
                "a background job needs a program to run".to_owned(),
            ));
        }
        let log_path = self.log_path(id);
        let guard_path = self.guard_path(id);
        let _inflight = self.reserve(id, &log_path, &guard_path)?;
        self.start_inner(job, guard_path, log_path).await
    }

    async fn status(&self, id: &str) -> Option<BackgroundStatus> {
        self.jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .map(|job| job.status())
    }

    async fn wait(&self, id: &str, timeout: Option<Duration>) -> Result<BackgroundStatus> {
        self.wait_for_terminal(id, timeout).await
    }

    async fn wake(&self, selector: BackgroundWake) -> Result<()> {
        self.wake_plan_locked(&selector, None, None).map(|_| ())
    }

    async fn wake_with_outcome(
        &self,
        selector: BackgroundWake,
    ) -> Result<Vec<(String, BackgroundStatus)>> {
        Ok(self
            .wake_plan_locked(&selector, None, None)?
            .into_iter()
            .filter_map(|entry| match entry.state {
                BackgroundEntryState::Command(status) => Some((entry.id, status)),
                _ => None,
            })
            .collect())
    }

    async fn wake_entries(&self, selector: BackgroundWake) -> Result<Vec<BackgroundEntry>> {
        self.wake_plan_locked(&selector, None, None)
    }

    async fn arm(&self, request: &WakeRequest) -> Result<Vec<BackgroundEntry>> {
        self.wake_plan_locked(&request.on, request.within, request.output.as_deref())
    }

    fn entries(&self) -> Vec<BackgroundEntry> {
        let agents = self.agents();
        let mut entries = self.listed(&agents);
        let state = self.wake.lock().unwrap_or_else(|e| e.into_inner());
        for entry in &mut entries {
            entry.wake_armed = match entry.kind {
                BackgroundKind::Agent => {
                    entry.is_running()
                        && (state.covers(&entry.id) || agents.mail().waits_on(&entry.id))
                }
                _ => state.covers(&entry.id),
            };
        }
        entries
    }

    async fn next_id(&self, above: u64) -> Result<String> {
        let floor = above.max(self.highest_id());
        self.agents()
            .next_number(floor)
            .map(|number| number.to_string())
    }

    fn timer(&self) -> Option<WakeTimer> {
        let state = self.wake.lock().unwrap_or_else(|e| e.into_inner());
        state.timer.as_ref().map(|timer| timer.wake)
    }

    fn stop_timer(&self) -> bool {
        self.wake
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .stop_timer()
    }

    fn set_wake_listener(&self, listener: Option<BackgroundWakeListener>) {
        let mut state = self.wake.lock().unwrap_or_else(|e| e.into_inner());
        state.listener = listener;
        if state.listener.is_none() {
            state.call_off();
        }
    }

    async fn kill(&self, id: &str) -> Result<BackgroundStatus> {
        if self.agents().watch(id).is_some() {
            return Err(Error::Invalid(format!(
                "job {id} is an agent and has no process to kill; stop the agent instead"
            )));
        }
        let job = self.lookup(id)?;
        if job.status().unverified.is_some() {
            return self.retry_reap(id).await;
        }
        let _guard = job.kill.lock().await;
        let current = job.status();
        if current.unverified.is_some() {
            drop(_guard);
            return self.retry_reap(id).await;
        }
        if !current.state.is_running() {
            return Ok(current);
        }
        let Some(signal) = job.signal.as_ref() else {
            return Err(Error::Process(format!(
                "background job {id} has no process group to signal"
            )));
        };
        let (_, _, grace) = self.config();
        let _ = signal.signal_group(Signal::Term);
        let mut status = wait_status(&job.status, Some(grace)).await;
        if status.unverified.is_some() {
            drop(_guard);
            return self.retry_reap(id).await;
        }
        if !status.state.is_running() {
            return Ok(status);
        }
        let kill_error = signal.signal_group(Signal::Kill).err();
        status = wait_status(&job.status, Some(KILL_SETTLE)).await;
        if status.unverified.is_some() {
            drop(_guard);
            return self.retry_reap(id).await;
        }
        if !status.state.is_running() {
            return Ok(status);
        }
        Err(Error::Process(match kill_error {
            Some(error) => format!("background job {id} did not stop after KILL: {error}"),
            None => format!("background job {id} did not stop after KILL"),
        }))
    }

    async fn kill_for(&self, kill: &BackgroundKill) -> Result<BackgroundStatus> {
        let BackgroundKill { id, origin, .. } = kill;
        let passes = self
            .passes
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let by_model = origin
            .as_ref()
            .zip(passes)
            .is_some_and(|(call, passes)| passes.by_model(call));
        if !by_model {
            return self.kill(id).await;
        }
        // Marked before the signal, so that no wake the end satisfies tells of it.
        let marked = self.lookup(id).is_ok_and(|job| {
            let how = match job.status().is_running() {
                true => Told::Stopped,
                false => Told::Reported,
            };
            self.wake
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .mark(id, how)
        });
        let result = self.kill(id).await;
        if marked && result.is_err() {
            self.wake
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .told
                .remove(id);
        }
        result
    }

    async fn retry_reap(&self, id: &str) -> Result<BackgroundStatus> {
        let job = self.lookup(id)?;
        let _guard = job.kill.lock().await;
        let current = job.status();
        if current.unverified.is_none() {
            return Ok(current);
        }
        let (executor, _, _) = self.config();
        let guard_path = self.guard_path(id);
        match reap_offloaded(executor, guard_path.clone()).await {
            Ok(Reaped::Stopped { .. }) | Ok(Reaped::Gone) => {
                let _ = std::fs::remove_file(&guard_path);
                let mut status = current;
                status.state = BackgroundState::Killed(reaped_kill_status());
                status.ended_at_ms = Some(now_ms());
                status.unverified = None;
                job.status.send_replace(status.clone());
                Ok(status)
            }
            Ok(Reaped::Unverified { reason, .. }) => {
                job.status.send_modify(|status| {
                    status.unverified = Some(reason.clone());
                });
                Err(Error::Process(format!(
                    "background job {id} is unverified: {reason}"
                )))
            }
            Ok(_) => Err(Error::Process(format!(
                "background job {id} reported an unknown reaping outcome"
            ))),
            Err(error) => {
                let reason = error.to_string();
                job.status.send_modify(|status| {
                    status.unverified = Some(reason.clone());
                });
                Err(Error::Process(format!(
                    "background job {id} could not be reaped: {reason}"
                )))
            }
        }
    }

    fn active_ids(&self) -> Vec<String> {
        self.jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|(_, job)| {
                let status = job.status();
                status.state.is_running() && status.unverified.is_none()
            })
            .map(|(id, _)| id.clone())
            .collect()
    }

    fn served_ports(&self) -> Vec<ServedPort> {
        let jobs = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        let mut served = Vec::new();
        for (id, job) in jobs.iter() {
            let Some(pid) = job.pid.filter(|_| !job.listen.is_empty()) else {
                continue;
            };
            let status = job.status();
            if status.state.is_running() && status.unverified.is_none() {
                let ports = job.listen.iter();
                served.extend(ports.map(|port| ServedPort::new(*port, id, pid)));
            }
        }
        served.sort_by_key(|served| served.port);
        served
    }

    fn unverified(&self) -> Vec<BackgroundUnverified> {
        self.jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter_map(|(id, job)| {
                job.status()
                    .unverified
                    .map(|reason| BackgroundUnverified::new(id.clone(), reason))
            })
            .collect()
    }

    async fn stop_all(&self) -> Result<()> {
        self.stop_timer();
        let targets: Vec<(String, bool)> = self
            .jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter_map(|(id, job)| {
                let status = job.status();
                let unverified = status.unverified.is_some();
                (status.state.is_running() || unverified).then(|| (id.clone(), unverified))
            })
            .collect();
        let results = futures::future::join_all(targets.iter().map(|(id, unverified)| {
            let id = id.clone();
            let unverified = *unverified;
            async move {
                if unverified {
                    self.retry_reap(&id).await
                } else {
                    self.kill(&id).await
                }
            }
        }))
        .await;
        let mut errors: Vec<String> = results
            .into_iter()
            .zip(targets.iter())
            .filter_map(|(result, (id, _))| match result {
                Ok(_) => None,
                Err(error) => Some(format!("{id}: {error}")),
            })
            .collect();

        // A worker removes its own guard once the child is terminal; any guard
        // whose job is already verified terminal is leftover and safe to drop.
        let settled: Vec<String> = self
            .jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter_map(|(id, job)| {
                let status = job.status();
                (!status.state.is_running() && status.unverified.is_none()).then(|| id.clone())
            })
            .collect();
        for id in settled {
            let _ = std::fs::remove_file(self.guard_path(&id));
        }

        // Failed stops for known jobs were just retried above; settle any guards
        // this host never knew about or that no job record names.
        let report = self.reconcile_unknown_guards().await;
        for unverified in &report.unverified {
            let message = format!("{}: unverified: {}", unverified.id, unverified.reason);
            if !errors.iter().any(|error| error.contains(&message)) {
                errors.push(message);
            }
        }
        for failure in report.failed {
            if !errors.iter().any(|error| error.contains(&failure)) {
                errors.push(failure);
            }
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(Error::Process(format!(
                "background jobs did not all stop: {}",
                errors.join("; ")
            )))
        }
    }

    fn set_log_cap(&self, bytes: u64) {
        self.log_cap.store(bytes, Ordering::Relaxed);
    }
}

/// A job's output on its way to a redacted log.
pub(crate) struct LogRedaction {
    stream: Box<dyn RedactionStream>,
    /// The bytes of a character that has not all arrived.
    decoder: Vec<u8>,
}

impl LogRedaction {
    /// Go on with `stream`, which has read all of the output but the bytes in `decoder`.
    pub(crate) fn resume(stream: Box<dyn RedactionStream>, decoder: Vec<u8>) -> Self {
        Self { stream, decoder }
    }

    fn push(&mut self, bytes: &[u8]) -> String {
        self.decoder.extend_from_slice(bytes);
        self.stream.push(&take_text(&mut self.decoder))
    }

    /// Everything still held, now that no more output is coming.
    fn finish(&mut self) -> String {
        let rest = std::mem::take(&mut self.decoder);
        let mut released = self.stream.push(&String::from_utf8_lossy(&rest));
        released.push_str(&self.stream.finish());
        released
    }
}

/// A job's log file: whole lines up to the cap.
pub(crate) struct JobLog {
    file: tokio::fs::File,
    /// Told how much of the file a reader can take.
    published: watch::Sender<u64>,
    cap: u64,
    written: u64,
    /// A line whose end has not arrived.
    pending: Vec<u8>,
    stopped: bool,
    status: watch::Sender<BackgroundStatus>,
}

impl JobLog {
    /// Write what the command printed, once `redaction` has released it.
    pub(crate) async fn write(&mut self, bytes: &[u8], redaction: Option<&mut LogRedaction>) {
        // A capped log takes nothing more, so nothing more is redacted.
        if self.stopped {
            return;
        }
        match redaction {
            Some(redaction) => {
                let released = redaction.push(bytes);
                self.push(released.as_bytes()).await;
            }
            None => self.push(bytes).await,
        }
    }

    /// Say that some of the output is missing here.
    pub(crate) async fn gap(&mut self, why: &str) {
        self.mark_truncated();
        let line = format!("\n[… {why}]\n");
        self.push(line.as_bytes()).await;
    }

    /// Whether it takes nothing more.
    pub(crate) fn is_full(&self) -> bool {
        self.stopped
    }

    /// Say that the log has less than the whole output.
    pub(crate) fn mark_truncated(&self) {
        mark_truncated(&self.status);
    }

    async fn push(&mut self, bytes: &[u8]) {
        self.take(bytes).await;
        self.publish().await;
    }

    /// Say how far the file goes, once what was written has reached it.
    async fn publish(&mut self) {
        if *self.published.borrow() != self.written && self.file.flush().await.is_ok() {
            self.published.send_replace(self.written);
        }
    }

    async fn take(&mut self, mut bytes: &[u8]) {
        while !bytes.is_empty() && !self.stopped {
            let end = bytes.iter().position(|&byte| byte == b'\n');
            let (piece, rest) = bytes.split_at(end.map_or(bytes.len(), |newline| newline + 1));
            bytes = rest;
            if (self.pending.len() + piece.len()) as u64 > self.cap.saturating_sub(self.written) {
                self.stop();
                return;
            }
            self.pending.extend_from_slice(piece);
            if end.is_some() {
                self.write_pending().await;
            }
        }
    }

    async fn write_pending(&mut self) {
        match self.file.write_all(&self.pending).await {
            Ok(()) => {
                self.written += self.pending.len() as u64;
                self.pending.clear();
            }
            Err(_) => self.stop(),
        }
    }

    fn stop(&mut self) {
        self.pending.clear();
        self.stopped = true;
        mark_truncated(&self.status);
    }

    /// Write the last line, which no newline ended, and close the file.
    async fn close(mut self) {
        if !self.pending.is_empty() {
            self.write_pending().await;
        }
        self.publish().await;
        let _ = self.file.flush().await;
    }
}

#[allow(clippy::too_many_arguments)]
async fn supervise(
    mut child: Box<dyn ExecChild>,
    mut output: Box<dyn AsyncRead + Send + Unpin>,
    mut log: JobLog,
    mut redaction: Option<LogRedaction>,
    guard: PathBuf,
    executor: Arc<dyn Executor>,
    signal: Option<Arc<dyn ProcessSignal>>,
    status: watch::Sender<BackgroundStatus>,
) {
    let mut buffer = [0u8; 8 * 1024];
    let mut exited: Option<Result<ExitStatus>> = None;
    let mut wait_failure: Option<String> = None;
    let mut reader_done = false;
    let drain = tokio::time::sleep(Duration::from_millis(0));
    tokio::pin!(drain);
    let mut closing: Option<Closing> = None;

    loop {
        if exited.is_some() && reader_done {
            break;
        }
        tokio::select! {
            biased;
            wait = child.wait(), if exited.is_none() => {
                let result = wait;
                if let Err(error) = &result {
                    wait_failure = Some(error.to_string());
                    let _ = child.signal_group(Signal::Kill);
                }
                exited = Some(result);
                if !reader_done {
                    let begun = closing.insert(Closing::new());
                    drain.as_mut().reset(begun.end());
                }
            }
            read = output.read(&mut buffer), if !reader_done => match read {
                Ok(0) | Err(_) => {
                    reader_done = true;
                }
                Ok(count) => {
                    log.write(&buffer[..count], redaction.as_mut()).await;
                    if let Some(closing) = closing.as_mut() {
                        reader_done = !closing.read();
                        drain.as_mut().reset(closing.end());
                    }
                }
            },
            _ = &mut drain, if closing.is_some() && !reader_done => {
                reader_done = true;
            }
        }
    }

    if !log.stopped
        && let Some(mut redaction) = redaction
    {
        log.push(redaction.finish().as_bytes()).await;
    }
    log.close().await;
    let exit = exited.unwrap_or(Ok(ExitStatus::new(None, None)));
    let state = match exit {
        Ok(status) if status.signal.is_some() => BackgroundState::Killed(status),
        Ok(status) => BackgroundState::Exited(status),
        Err(_) => BackgroundState::Killed(ExitStatus::new(None, None)),
    };
    let settle_failure = if wait_failure.is_none() {
        match signal {
            Some(signal) => settle_process_group(executor, &guard, signal).await.err(),
            None => None,
        }
    } else {
        None
    };
    if wait_failure.is_none() && settle_failure.is_none() {
        let _ = tokio::fs::remove_file(&guard).await;
    }
    let mut final_status = status.borrow().clone();
    final_status.state = state;
    final_status.ended_at_ms = Some(now_ms());
    final_status.unverified = match (wait_failure, settle_failure) {
        (Some(reason), _) => Some(format!(
            "the background job could not be waited for: {reason}"
        )),
        (None, Some(reason)) => Some(format!(
            "the background job's process group could not be settled: {reason}"
        )),
        (None, None) => None,
    };
    status.send_replace(final_status);
}

async fn settle_process_group(
    executor: Arc<dyn Executor>,
    guard: &Path,
    signal: Arc<dyn ProcessSignal>,
) -> std::result::Result<(), String> {
    let deadline = tokio::time::Instant::now() + GROUP_SETTLE_TIMEOUT;
    let mut signalled = false;
    loop {
        let last_reason = match reap_offloaded(Arc::clone(&executor), guard.to_path_buf()).await {
            Ok(Reaped::Stopped { .. } | Reaped::Gone) => return Ok(()),
            Ok(Reaped::Unverified { reason, .. }) => reason,
            Ok(_) => return Err("the process group reported an unknown outcome".to_owned()),
            Err(error) => error.to_string(),
        };
        if !signalled {
            let _ = signal.signal_group(Signal::Kill);
            signalled = true;
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(last_reason);
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Watch a job's ports once a second, ending it when it listens anywhere other
/// than loopback, and looking once more after it has ended.
async fn monitor_listen(job: Arc<Job>, executor: Arc<dyn Executor>, sink: Option<WarningSink>) {
    let ports = job.listen.clone();
    let mut tick = tokio::time::interval(LISTEN_CHECK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut rx = job.status.subscribe();
    let mut failures = 0;
    loop {
        tick.tick().await;
        if !job.status.borrow().state.is_running() {
            break;
        }
        let found = listening_offloaded(Arc::clone(&executor), ports.clone()).await;
        failures = if found.is_ok() { 0 } else { failures + 1 };
        let reason = match found {
            Ok(found) => match found.iter().find(|listener| !listener.loopback) {
                Some(listener)
                    if listener.address == "*"
                        || listener.address == "0.0.0.0"
                        || listener.address == "::" =>
                {
                    "It listened on every address, so others on your network could reach it. \
                     Start it on 127.0.0.1"
                        .to_owned()
                }
                Some(listener) => format!(
                    "It listened on {}, so others on your network could reach it. Start it on \
                     127.0.0.1",
                    without_escapes(&listener.address)
                ),
                None => continue,
            },
            Err(_) if failures < LISTEN_FAILURES => continue,
            Err(error) => format!(
                "Servo could not check which address the job listened on, so it was stopped: {error}"
            ),
        };
        job.status.send_modify(|status| {
            if status.reason.is_none() {
                status.reason = Some(reason.clone());
            }
        });
        if let Some(signal) = &job.signal {
            let _ = signal.signal_group(Signal::Kill);
        }
        while rx.borrow_and_update().state.is_running() {
            if rx.changed().await.is_err() {
                break;
            }
        }
        break;
    }
    let mut last = listening_offloaded(Arc::clone(&executor), ports.clone()).await;
    for _ in 1..LISTEN_FAILURES {
        if last.is_ok() {
            break;
        }
        tokio::time::sleep(LISTEN_CHECK).await;
        last = listening_offloaded(Arc::clone(&executor), ports.clone()).await;
    }
    match last {
        Ok(found) => {
            if let Some(listener) = found.iter().find(|listener| !listener.loopback)
                && let Some(sink) = sink
            {
                let program = listener
                    .program
                    .as_deref()
                    .map(|program| without_escapes(program).into_owned())
                    .unwrap_or_else(|| "a program".to_owned());
                let pid = listener
                    .pid
                    .map(|pid| format!(" (pid {pid})"))
                    .unwrap_or_default();
                sink(Warning::new(
                    format!(
                        "port {} is still open to others, held by {program}{pid}",
                        listener.port
                    ),
                    "stop that program, or start it on 127.0.0.1",
                ));
            }
        }
        Err(error) => {
            if let Some(sink) = sink {
                sink(Warning::new(
                    format!("Servo could not check the job's local ports: {error}"),
                    "check which program holds the port, then start the job again",
                ));
            }
        }
    }
}

async fn listening_offloaded(
    executor: Arc<dyn Executor>,
    ports: Vec<u16>,
) -> Result<Vec<servo_agent_sdk::Listener>> {
    tokio::task::spawn_blocking(move || executor.listening(&ports))
        .await
        .map_err(|error| Error::Process(format!("listener check failed: {error}")))?
}

fn mark_truncated(status: &watch::Sender<BackgroundStatus>) {
    status.send_if_modified(|current| {
        if current.truncated {
            false
        } else {
            current.truncated = true;
            true
        }
    });
}

fn safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_LEN
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

fn file_mtime_ms(path: &Path) -> Option<u64> {
    std::fs::metadata(path)
        .ok()?
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|duration| duration.as_millis() as u64)
}

fn reaped_kill_status() -> ExitStatus {
    ExitStatus::new(None, Some(9))
}

fn create_private_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(path)
}

async fn reap_offloaded(executor: Arc<dyn Executor>, path: PathBuf) -> Result<Reaped> {
    spawn_blocking(move || executor.reap(&path))
        .await
        .map_err(|error| Error::Process(format!("the process-group reap task failed: {error}")))?
}

async fn wait_status(
    status: &watch::Sender<BackgroundStatus>,
    timeout: Option<Duration>,
) -> BackgroundStatus {
    let mut rx = status.subscribe();
    let deadline = timeout.map(|duration| tokio::time::Instant::now() + duration);
    loop {
        let current = rx.borrow_and_update().clone();
        if !current.state.is_running() || current.unverified.is_some() {
            return current;
        }
        let changed = rx.changed();
        match deadline {
            Some(deadline) => {
                tokio::select! {
                    result = changed => {
                        if result.is_err() {
                            return rx.borrow().clone();
                        }
                    }
                    _ = tokio::time::sleep_until(deadline) => {
                        return rx.borrow().clone();
                    }
                }
            }
            None => {
                if changed.await.is_err() {
                    return rx.borrow().clone();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
