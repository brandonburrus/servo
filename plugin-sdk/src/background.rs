//! Session-owned background processes a plugin can start, observe, and stop.
//!
//! The host owns the process, its guard record, and its capped log; a plugin
//! names a job, reads its status, and decides what to show a person. The service
//! hands out the ids, because it holds the session's agents beside its processes and
//! no two of them may share one.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;

use crate::protocol::{AgentState, WorkflowAt, WorkflowState};
use crate::{ExitStatus, Result};

/// The default largest log a background job keeps, in bytes.
pub const DEFAULT_BACKGROUND_LOG_CAP: u64 = 50 * 1024 * 1024;

/// How a background job ended, or that it is still running.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum BackgroundState {
    /// The process group has not been observed to exit.
    Running,
    /// The process group exited on its own.
    Exited(ExitStatus),
    /// The process group was signalled to stop, or a stale group was reaped.
    Killed(ExitStatus),
}

impl BackgroundState {
    /// Whether the job has reached a terminal state.
    #[must_use]
    pub fn is_running(&self) -> bool {
        matches!(self, Self::Running)
    }

    /// The exit status, when the job is terminal.
    #[must_use]
    pub fn exit_status(&self) -> Option<ExitStatus> {
        match self {
            Self::Running => None,
            Self::Exited(status) | Self::Killed(status) => Some(*status),
        }
    }
}

/// What the host knows about one background job.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct BackgroundStatus {
    /// Whether the job is running or how it ended.
    pub state: BackgroundState,
    /// Whether output past the log cap was discarded.
    pub truncated: bool,
    /// The private log file holding merged stdout and stderr.
    pub log: PathBuf,
    /// When the process was spawned, in milliseconds since the Unix epoch.
    pub started_at_ms: u64,
    /// When the job reached its terminal state, in milliseconds since the Unix
    /// epoch, when it has.
    pub ended_at_ms: Option<u64>,
    /// Why a guard left by a killed host could not be verified or settled.
    pub unverified: Option<String>,
    /// Why Servo ended the job itself, when it did so for a reason of its own.
    pub reason: Option<String>,
}

impl BackgroundStatus {
    /// Whether the job is terminal and verified.
    #[must_use]
    pub fn is_running(&self) -> bool {
        self.state.is_running() && self.unverified.is_none()
    }

    /// A job whose output is whole, has not ended and is verified.
    #[must_use]
    pub fn new(state: BackgroundState, log: impl Into<PathBuf>, started_at_ms: u64) -> Self {
        Self {
            state,
            truncated: false,
            log: log.into(),
            started_at_ms,
            ended_at_ms: None,
            unverified: None,
            reason: None,
        }
    }

    with_fields!(
        with_truncated => truncated: bool,
        with_ended_at_ms => ended_at_ms: Option<u64>,
        with_unverified => unverified: Option<String>,
        with_reason => reason: Option<String>,
    );
}

/// A guard left from a previous host that reconciliation could not verify.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct BackgroundUnverified {
    /// The job id named by the guard.
    pub id: String,
    /// Why the executor could not confirm whether the group stopped.
    pub reason: String,
}

impl BackgroundUnverified {
    /// The job `id`, unverified because of `reason`.
    #[must_use]
    pub fn new(id: impl Into<String>, reason: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            reason: reason.into(),
        }
    }
}

/// Which running background jobs a wake request waits for.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum BackgroundWake {
    /// Wait until every job that is running when the request is made settles.
    All,
    /// Wait until any job that is running when the request is made settles.
    Any,
    /// Wait until this one job settles.
    Job(String),
    /// Wait until all of these jobs settle. Nothing is armed when one of them is unknown
    /// or unverified.
    Jobs(Vec<String>),
    /// Wait until every running job of one kind settles.
    AllOf(BackgroundKind),
    /// Wait until any running job of one kind settles.
    AnyOf(BackgroundKind),
    /// Wait for no job, only for the time that [`WakeRequest::within`] gives. A session has
    /// one such wake at a time: a new one takes the place of the one before.
    Timer,
}

/// One wake to arm.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct WakeRequest {
    pub on: BackgroundWake,
    /// Also wake after this long, naming what still runs, if the wake has not fired
    /// by then. Nothing is stopped.
    pub within: Option<Duration>,
    /// Also wake when a line of the job's redacted log has this text. Only for a wake
    /// on one command.
    pub output: Option<String>,
}

impl WakeRequest {
    /// A wake after `time`, whatever runs or does not.
    #[must_use]
    pub fn after(time: Duration) -> Self {
        Self::new(BackgroundWake::Timer).with_within(Some(time))
    }

    /// A wake on `on`, with no limit on how long it waits.
    #[must_use]
    pub fn new(on: BackgroundWake) -> Self {
        Self {
            on,
            within: None,
            output: None,
        }
    }

    with_fields!(
        with_within => within: Option<Duration>,
        with_output => output: Option<String>,
    );
}

/// Why a wake fired.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum WakeReason {
    /// What it waited for ended.
    #[default]
    Ended,
    /// The time it was given was up.
    TimeUp(Duration),
    /// The job named in `still_running` printed the text waited for.
    Output,
    /// It waited for this long, and for nothing else.
    Timer(Duration),
}

/// A wake that waits for time alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct WakeTimer {
    /// How long it waits in all.
    pub time: Duration,
    /// When it was armed, in milliseconds since the Unix epoch.
    pub armed_at_ms: u64,
}

impl WakeTimer {
    #[must_use]
    pub fn new(time: Duration, armed_at_ms: u64) -> Self {
        Self { time, armed_at_ms }
    }

    /// How long it still waits at `now_ms`, in milliseconds since the Unix epoch.
    #[must_use]
    pub fn left(&self, now_ms: u64) -> Duration {
        let waited = Duration::from_millis(now_ms.saturating_sub(self.armed_at_ms));
        self.time.saturating_sub(waited)
    }
}

/// What a background job is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum BackgroundKind {
    /// A process the session started.
    Command,
    /// A child session that works for this one.
    Agent,
    /// A run of a workflow.
    Workflow,
}

impl BackgroundKind {
    /// The word a listing shows.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Command => "command",
            Self::Agent => "agent",
            Self::Workflow => "workflow",
        }
    }
}

/// How one entry of the service stands.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum BackgroundEntryState {
    Command(BackgroundStatus),
    Agent(AgentState),
    Workflow(WorkflowState),
}

/// One thing the service holds.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct BackgroundEntry {
    pub id: String,
    pub kind: BackgroundKind,
    /// What the host calls it: an agent's label, or the name a job was started with.
    pub label: Option<String>,
    pub state: BackgroundEntryState,
    /// When it started, in milliseconds since the Unix epoch.
    pub started_at_ms: u64,
    /// When it ended, in milliseconds since the Unix epoch, when it has.
    pub ended_at_ms: Option<u64>,
    /// What a list says about it besides, such as that an agent is read-only.
    pub note: Option<String>,
    /// Whether a wake that is still pending covers it.
    pub wake_armed: bool,
    /// Whether a wake for all or for any leaves it out.
    pub excluded: bool,
    /// The line of the `bash` call that this was, redacted, when it became a job by
    /// reaching the default time limit. Nobody but the host has seen it start.
    pub line: Option<String>,
    /// Where a workflow is.
    pub at: Option<WorkflowAt>,
}

impl BackgroundEntry {
    /// The process `id`, standing as `status` says.
    #[must_use]
    pub fn command(id: impl Into<String>, status: BackgroundStatus) -> Self {
        Self {
            id: id.into(),
            kind: BackgroundKind::Command,
            label: None,
            started_at_ms: status.started_at_ms,
            ended_at_ms: status.ended_at_ms,
            state: BackgroundEntryState::Command(status),
            note: None,
            wake_armed: false,
            excluded: false,
            line: None,
            at: None,
        }
    }

    /// The agent `id`, called `label`.
    #[must_use]
    pub fn agent(
        id: impl Into<String>,
        label: impl Into<String>,
        state: AgentState,
        started_at_ms: u64,
        ended_at_ms: Option<u64>,
    ) -> Self {
        Self {
            id: id.into(),
            kind: BackgroundKind::Agent,
            label: Some(label.into()),
            state: BackgroundEntryState::Agent(state),
            started_at_ms,
            ended_at_ms,
            note: None,
            wake_armed: false,
            excluded: false,
            line: None,
            at: None,
        }
    }

    /// The run `id` of the workflow `name`.
    #[must_use]
    pub fn workflow(
        id: impl Into<String>,
        name: impl Into<String>,
        state: WorkflowState,
        started_at_ms: u64,
        ended_at_ms: Option<u64>,
    ) -> Self {
        Self {
            id: id.into(),
            kind: BackgroundKind::Workflow,
            label: Some(name.into()),
            state: BackgroundEntryState::Workflow(state),
            started_at_ms,
            ended_at_ms,
            note: None,
            wake_armed: false,
            excluded: false,
            line: None,
            at: None,
        }
    }

    #[must_use]
    pub fn with_note(mut self, note: Option<String>) -> Self {
        self.note = note;
        self
    }

    #[must_use]
    pub fn with_label(mut self, label: Option<String>) -> Self {
        self.label = label;
        self
    }

    #[must_use]
    pub fn with_excluded(mut self, excluded: bool) -> Self {
        self.excluded = excluded;
        self
    }

    #[must_use]
    pub fn with_line(mut self, line: Option<String>) -> Self {
        self.line = line;
        self
    }

    #[must_use]
    pub fn with_at(mut self, at: Option<WorkflowAt>) -> Self {
        self.at = at;
        self
    }

    #[must_use]
    pub fn with_wake_armed(mut self, wake_armed: bool) -> Self {
        self.wake_armed = wake_armed;
        self
    }

    /// Whether it has yet to end.
    #[must_use]
    pub fn is_running(&self) -> bool {
        match &self.state {
            BackgroundEntryState::Command(status) => status.is_running(),
            BackgroundEntryState::Agent(state) => state.is_live(),
            BackgroundEntryState::Workflow(state) => state.is_live(),
        }
    }
}

/// The jobs that settled for a [`BackgroundWake`] request.
///
/// A job may settle as unverified rather than terminal; the event says so in
/// the status instead of leaving the wait hanging.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct BackgroundWakeEvent {
    /// The settled jobs and their statuses, ordered by job id.
    pub jobs: Vec<(String, BackgroundStatus)>,
    /// The agents among what settled, ordered by id.
    pub agents: Vec<(String, AgentState)>,
    /// What the jobs that were given a name are called, under their ids.
    pub names: Vec<(String, String)>,
    /// The excluded jobs that have ended since the model last heard of any, which no
    /// wake waited for.
    pub also_ended: Vec<(String, BackgroundStatus)>,
    pub why: WakeReason,
    /// What the wake waited for that had not ended when its time was up, and how long
    /// each had been at work.
    pub still_running: Vec<(String, BackgroundKind, Duration)>,
}

impl BackgroundWakeEvent {
    /// What activated this wake, for the transcript that shows it.
    #[must_use]
    pub fn trigger(&self) -> crate::WakeTrigger {
        match self.why {
            WakeReason::TimeUp(_) => crate::WakeTrigger::WakeTime {
                count: self.still_running.len(),
            },
            WakeReason::Output => crate::WakeTrigger::JobOutput {
                job: self
                    .still_running
                    .first()
                    .map(|(id, ..)| id.clone())
                    .unwrap_or_default(),
            },
            WakeReason::Timer(time) => crate::WakeTrigger::Timer {
                seconds: time.as_secs(),
            },
            WakeReason::Ended => crate::WakeTrigger::BackgroundJobs {
                count: self.jobs.len() + self.agents.len() + self.also_ended.len(),
            },
        }
    }

    /// A wake carrying the states of `jobs`.
    #[must_use]
    pub fn new(jobs: Vec<(String, BackgroundStatus)>) -> Self {
        Self {
            jobs,
            agents: Vec::new(),
            names: Vec::new(),
            also_ended: Vec::new(),
            why: WakeReason::Ended,
            still_running: Vec::new(),
        }
    }

    with_fields!(
        with_agents => agents: Vec<(String, AgentState)>,
        with_names => names: Vec<(String, String)>,
        with_also_ended => also_ended: Vec<(String, BackgroundStatus)>,
        with_why => why: WakeReason,
        with_still_running => still_running: Vec<(String, BackgroundKind, Duration)>,
    );
}

/// What a session's host calls when a [`BackgroundWake`] request is satisfied.
pub type BackgroundWakeListener = Arc<dyn Fn(BackgroundWakeEvent) + Send + Sync>;

/// One background job to start.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct BackgroundStart {
    pub id: String,
    /// The exact program and arguments, with no shell in between.
    pub argv: Vec<String>,
    pub cwd: PathBuf,
    /// The `bash` call that asked for it. A file the owner allowed for that call
    /// is allowed for the job too.
    pub origin: Option<crate::CallId>,
    /// What the job is called, which a wake shows beside its id.
    pub label: Option<String>,
    /// Have a wake for all or for any leave it out, as one that runs until it is
    /// stopped should be.
    pub excluded: bool,
    /// Arm a wake for it as it starts, before anything can see it end. The start is
    /// refused when nobody listens for wakes.
    pub wake: bool,
    /// Local ports this job was allowed to listen on.
    pub listen: Vec<u16>,
}

impl BackgroundStart {
    /// Start `argv` in `cwd` as job `id`, for no call in particular.
    #[must_use]
    pub fn new(id: impl Into<String>, argv: Vec<String>, cwd: impl Into<PathBuf>) -> Self {
        Self {
            id: id.into(),
            argv,
            cwd: cwd.into(),
            origin: None,
            label: None,
            excluded: false,
            wake: false,
            listen: Vec::new(),
        }
    }

    with_fields!(
        with_origin => origin: Option<crate::CallId>,
        with_label => label: Option<String>,
        with_excluded => excluded: bool,
        with_wake => wake: bool,
        with_listen => listen: Vec<u16>,
    );
}

/// One background job to stop, and who asks.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct BackgroundKill {
    pub id: String,
    /// The `bash` call that asked, when one did.
    pub origin: Option<crate::CallId>,
}

impl BackgroundKill {
    /// Stop `id`, for no call in particular.
    #[must_use]
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            origin: None,
        }
    }

    with_fields!(with_origin => origin: Option<crate::CallId>);
}

/// The session-scoped background process service.
///
/// One service belongs to a session and lives for as long as the session is
/// open. A reload updates its configuration without stopping the jobs it holds.
#[async_trait]
pub trait BackgroundProcesses: Send + Sync {
    /// Start `argv` in `cwd` as job `id` and return as soon as it is guarded.
    ///
    /// `argv` is passed to the executor exactly as given, with no shell in
    /// between. The service refuses an id that is not a single safe path
    /// component or that already names a live job, log, or guard.
    async fn start(&self, id: &str, argv: &[String], cwd: &Path) -> Result<BackgroundStatus>;

    /// Start a job as [`start`](Self::start) does, for the call that asked.
    ///
    /// A service that does not track calls starts it for none.
    async fn start_for(&self, job: &BackgroundStart) -> Result<BackgroundStatus> {
        self.start(&job.id, &job.argv, &job.cwd).await
    }

    /// The current status of `id`, or `None` for an id this session does not
    /// know.
    async fn status(&self, id: &str) -> Option<BackgroundStatus>;

    /// Wait for `id` to reach a terminal state, or return its running status
    /// when `timeout` elapses first.
    ///
    /// An unverified job is refused with the reason rather than reported as
    /// running or stopped.
    async fn wait(&self, id: &str, timeout: Option<Duration>) -> Result<BackgroundStatus>;

    /// Arm a non-blocking wake for the running jobs `selector` names.
    ///
    /// An agent's answer starts a turn by itself, so a selection of nothing but agents
    /// sends no event: it decides which of them have to end before an answer does.
    ///
    /// Returns once the watch is armed. When the selected jobs settle, the
    /// listener installed with [`set_wake_listener`](Self::set_wake_listener)
    /// is called with their statuses. The end of a job is told once: a later
    /// event leaves it out, and one with nothing left is not sent. A job selector
    /// that is unknown or unverified is refused. One that is already terminal
    /// arms nothing, and counts as told, because the caller reports how it ended.
    /// A selection with no running jobs is a no-op.
    async fn wake(&self, selector: BackgroundWake) -> Result<()>;

    /// Arm a wake exactly as [`wake`](Self::wake) does and report the jobs the
    /// host actually selected.
    ///
    /// Each returned entry is a job and the status the host observed while it
    /// held its wake lock. A verified running job has a watch armed right now;
    /// an unverified job has no watch and appears with its unverified status so
    /// a caller can report it without claiming it was armed. For
    /// [`BackgroundWake::Job`], a verified terminal job is reported with its
    /// terminal status, for the caller to show. For
    /// [`BackgroundWake::All`] and [`BackgroundWake::Any`], verified terminal
    /// jobs are not selected.
    ///
    /// Implementations that only implement [`wake`](Self::wake) get a
    /// best-effort report of the statuses currently visible for the selection.
    async fn wake_with_outcome(
        &self,
        selector: BackgroundWake,
    ) -> Result<Vec<(String, BackgroundStatus)>> {
        let ids: Vec<String> = match &selector {
            BackgroundWake::Job(id) => vec![id.clone()],
            _ => self.active_ids(),
        };
        self.wake(selector).await?;
        let mut report = Vec::new();
        for id in ids {
            if let Some(status) = self.status(&id).await {
                report.push((id, status));
            }
        }
        Ok(report)
    }

    /// Arm a wake exactly as [`wake`](Self::wake) does and report everything the host
    /// selected, agents included, each as it stood while the host held its wake lock.
    async fn wake_entries(&self, selector: BackgroundWake) -> Result<Vec<BackgroundEntry>> {
        Ok(self
            .wake_with_outcome(selector)
            .await?
            .into_iter()
            .map(|(id, status)| BackgroundEntry::command(id, status))
            .collect())
    }

    /// Arm the wake `request` describes, and report what was selected as
    /// [`wake_entries`](Self::wake_entries) does.
    ///
    /// The default refuses what only a service that keeps time, or waits for several
    /// ids, can do.
    async fn arm(&self, request: &WakeRequest) -> Result<Vec<BackgroundEntry>> {
        if request.within.is_some()
            || request.output.is_some()
            || matches!(&request.on, BackgroundWake::Jobs(ids) if ids.len() > 1)
        {
            return Err(crate::Error::Invalid(
                "this background service cannot arm that wake".to_owned(),
            ));
        }
        self.wake_entries(request.on.clone()).await
    }

    /// The wake that waits for time alone, when one is armed.
    fn timer(&self) -> Option<WakeTimer> {
        None
    }

    /// Take that wake back, so that it starts no turn. `false` when there was none.
    fn stop_timer(&self) -> bool {
        false
    }

    /// Install the one listener woke requests notify, or clear it.
    ///
    /// Clearing cancels watches that have not fired; a session clears it when
    /// it ends so no wake can arrive after teardown.
    fn set_wake_listener(&self, listener: Option<BackgroundWakeListener>);

    /// Stop `id` with TERM, then KILL after a short grace, and return its
    /// terminal status. A terminal job is returned unchanged.
    ///
    /// An agent is not a process and is refused: its
    /// [`ChildHandle`](crate::ChildHandle) stops it.
    async fn kill(&self, id: &str) -> Result<BackgroundStatus>;

    /// Stop a job as [`kill`](Self::kill) does, for the call that asked.
    ///
    /// The model knows how a job ended that it stopped itself, so no wake tells it
    /// of one. A job that the owner or another job stops is told as before. A
    /// service that does not track calls stops it for none.
    async fn kill_for(&self, kill: &BackgroundKill) -> Result<BackgroundStatus> {
        self.kill(&kill.id).await
    }

    /// Retry settling an unverified guard for `id`.
    ///
    /// A job that is not unverified is returned unchanged.
    async fn retry_reap(&self, id: &str) -> Result<BackgroundStatus>;

    /// The ids of jobs running in this host.
    fn active_ids(&self) -> Vec<String>;

    /// The local ports that the running jobs may listen on.
    ///
    /// The default knows of none.
    fn served_ports(&self) -> Vec<crate::protocol::connection::ServedPort> {
        Vec::new()
    }

    /// Everything the service holds, processes and agents, in the order of their
    /// ids.
    ///
    /// The default lists nothing, which a service that holds no agents can leave.
    fn entries(&self) -> Vec<BackgroundEntry> {
        Vec::new()
    }

    /// A new id, larger than every one this session has used and than `above`, the
    /// highest one the caller's own records name.
    ///
    /// Ids are whole numbers and are never handed out twice, whether or not
    /// anything was started under them.
    async fn next_id(&self, _above: u64) -> Result<String> {
        Err(crate::Error::Invalid(
            "this background service hands out no ids".to_owned(),
        ))
    }

    /// The guards reconciliation could not verify, with the reason each failed.
    fn unverified(&self) -> Vec<BackgroundUnverified>;

    /// Stop every live job in this host, in parallel, with the same TERM,
    /// grace, and KILL sequence as [`kill`](Self::kill).
    async fn stop_all(&self) -> Result<()>;

    /// Set the largest log each job keeps, in bytes; zero keeps none.
    fn set_log_cap(&self, bytes: u64);
}
