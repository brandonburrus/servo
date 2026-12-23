//! Session-owned background processes a plugin can start, observe, and stop.
//!
//! The host owns the process, its guard record, and its capped log; a plugin
//! names a job, reads its status, and decides what to show a person. The service
//! speaks in job ids the caller chose, so the jobs plugin can keep its metadata
//! under its own names without the host knowing that store.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;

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
        }
    }

    with_fields!(
        with_truncated => truncated: bool,
        with_ended_at_ms => ended_at_ms: Option<u64>,
        with_unverified => unverified: Option<String>,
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
}

impl BackgroundWakeEvent {
    /// What activated this wake, for the transcript that shows it.
    #[must_use]
    pub fn trigger(&self) -> crate::WakeTrigger {
        crate::WakeTrigger::BackgroundJobs {
            count: self.jobs.len(),
        }
    }

    /// A wake carrying the states of `jobs`.
    #[must_use]
    pub fn new(jobs: Vec<(String, BackgroundStatus)>) -> Self {
        Self { jobs }
    }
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
    /// Returns once the watch is armed. When the selected jobs settle, the
    /// listener installed with [`set_wake_listener`](Self::set_wake_listener)
    /// is called with their statuses. A job selector that is unknown or
    /// unverified is refused; one that is already terminal is delivered to the
    /// listener at once so the caller still hears how it ended. A selection
    /// with no running jobs is a no-op.
    async fn wake(&self, selector: BackgroundWake) -> Result<()>;

    /// Arm a wake exactly as [`wake`](Self::wake) does and report the jobs the
    /// host actually selected.
    ///
    /// Each returned entry is a job and the status the host observed while it
    /// held its wake lock. A verified running job has a watch armed right now;
    /// an unverified job has no watch and appears with its unverified status so
    /// a caller can report it without claiming it was armed. For
    /// [`BackgroundWake::Job`], a verified terminal job is reported with the
    /// terminal status that was delivered to the listener. For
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
            BackgroundWake::All | BackgroundWake::Any => self.active_ids(),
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

    /// Install the one listener woke requests notify, or clear it.
    ///
    /// Clearing cancels watches that have not fired; a session clears it when
    /// it ends so no wake can arrive after teardown.
    fn set_wake_listener(&self, listener: Option<BackgroundWakeListener>);

    /// Stop `id` with TERM, then KILL after a short grace, and return its
    /// terminal status. A terminal job is returned unchanged.
    async fn kill(&self, id: &str) -> Result<BackgroundStatus>;

    /// Retry settling an unverified guard for `id`.
    ///
    /// A job that is not unverified is returned unchanged.
    async fn retry_reap(&self, id: &str) -> Result<BackgroundStatus>;

    /// The ids of jobs running in this host.
    fn active_ids(&self) -> Vec<String>;

    /// The guards reconciliation could not verify, with the reason each failed.
    fn unverified(&self) -> Vec<BackgroundUnverified>;

    /// Stop every live job in this host, in parallel, with the same TERM,
    /// grace, and KILL sequence as [`kill`](Self::kill).
    async fn stop_all(&self) -> Result<()>;

    /// Set the largest log each job keeps, in bytes; zero keeps none.
    fn set_log_cap(&self, bytes: u64);
}
