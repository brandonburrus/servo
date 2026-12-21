//! Session-owned background processes a plugin can start, observe, and stop.
//!
//! The host owns the process, its guard record, and its capped log; a plugin
//! names a job, reads its status, and decides what to show a person. The service
//! speaks in job ids the caller chose, so the jobs plugin can keep its metadata
//! under its own names without the host knowing that store.

use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;

use crate::{ExitStatus, Result};

/// The default largest log a background job keeps, in bytes.
pub const DEFAULT_BACKGROUND_LOG_CAP: u64 = 50 * 1024 * 1024;

/// How a background job ended, or that it is still running.
#[derive(Clone, Debug, PartialEq, Eq)]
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
}

/// A guard left from a previous host that reconciliation could not verify.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackgroundUnverified {
    /// The job id named by the guard.
    pub id: String,
    /// Why the executor could not confirm whether the group stopped.
    pub reason: String,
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

    /// The current status of `id`, or `None` for an id this session does not
    /// know.
    async fn status(&self, id: &str) -> Option<BackgroundStatus>;

    /// Wait for `id` to reach a terminal state, or return its running status
    /// when `timeout` elapses first.
    ///
    /// An unverified job is refused with the reason rather than reported as
    /// running or stopped.
    async fn wait(&self, id: &str, timeout: Option<Duration>) -> Result<BackgroundStatus>;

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
