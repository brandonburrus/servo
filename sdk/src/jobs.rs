//! The background jobs of a session as an app shows them: what each runs, how it stands, what it
//! printed, and a way to stop it. See `spec/tech/rpc.md`.

use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::protocol::RpcError;
use crate::session::SessionHandle;

/// Knows the background jobs of a session.
///
/// The host asks it for a surface that is not a terminal, which has `/jobs` for the same. The
/// owner is at that surface, so what it asks for is what they want.
#[async_trait]
pub trait SessionJobs: Send + Sync + 'static {
    /// The commands among the jobs, those that run first and the newest first among each. Agents
    /// are not there, since the session's state has them.
    async fn list(&self, session: Arc<dyn SessionHandle>) -> Result<JobList, RpcError>;

    /// The end of what a job printed.
    async fn log(
        &self,
        session: Arc<dyn SessionHandle>,
        asked: ReadJobLog,
    ) -> Result<JobLog, RpcError>;

    /// Stop a job, and return once it has ended.
    async fn stop(&self, session: Arc<dyn SessionHandle>, asked: StopJob) -> Result<(), RpcError>;
}

crate::service::services!(dyn SessionJobs => "what knows the background jobs");

/// Read the background jobs of the session. The ids of those that run are in its state, so a
/// surface asks again when these change.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadJobs {}

impl ReadJobs {
    #[must_use]
    pub const fn new() -> Self {
        Self {}
    }
}

/// The background jobs of a session, ended ones too.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct JobList {
    /// Those that run come first, and the newest first among each.
    pub jobs: Vec<JobInfo>,
}

impl JobList {
    #[must_use]
    pub fn new(jobs: Vec<JobInfo>) -> Self {
        Self { jobs }
    }
}

/// How a background job stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum JobState {
    Running,
    /// It ended by itself, without a problem.
    Finished,
    Failed,
    /// Somebody stopped it.
    Stopped,
    /// It was started before Servo was opened again, and whether it still runs could not be found out.
    Unknown,
}

/// One background job. Its texts are redacted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct JobInfo {
    pub id: String,
    /// What it was called when it was started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub command: String,
    pub state: JobState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signal: Option<i32>,
    /// Why Servo ended it, or why it is not known how it stands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// In milliseconds since the Unix epoch.
    pub started_at_ms: u64,
    /// In milliseconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at_ms: Option<u64>,
}

impl JobInfo {
    /// The job `id`, which runs `command`.
    #[must_use]
    pub fn new(
        id: impl Into<String>,
        command: impl Into<String>,
        state: JobState,
        started_at_ms: u64,
    ) -> Self {
        Self {
            id: id.into(),
            name: None,
            command: command.into(),
            state,
            exit_code: None,
            signal: None,
            reason: None,
            started_at_ms,
            ended_at_ms: None,
        }
    }

    with_fields!(
        with_name => name: Option<String>,
        with_exit_code => exit_code: Option<i32>,
        with_signal => signal: Option<i32>,
        with_reason => reason: Option<String>,
        with_ended_at_ms => ended_at_ms: Option<u64>,
    );
}

/// Read the end of what a background job printed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadJobLog {
    pub id: String,
    /// How many of the last lines, or 2,000, which is also the most.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines: Option<u32>,
}

impl ReadJobLog {
    #[must_use]
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            lines: None,
        }
    }

    with_fields!(with_lines => lines: Option<u32>,);
}

/// The end of what a background job printed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct JobLog {
    /// Redacted, and without the codes that color a terminal.
    pub text: String,
    /// Whether it printed more before this.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub more: bool,
    /// Whether the log reached its size limit, so that what came later was not kept.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}

impl JobLog {
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }

    with_fields!(
        with_more => more: bool,
        with_truncated => truncated: bool,
    );
}

/// Stop a background job. It is answered once the job has ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct StopJob {
    pub id: String,
}

impl StopJob {
    #[must_use]
    pub fn new(id: impl Into<String>) -> Self {
        Self { id: id.into() }
    }
}
