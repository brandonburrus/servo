//! The background jobs of a session as an app shows them: what each runs, how it stands, what it
//! printed, and a way to stop it. See `spec/tech/rpc.md`.

use crate::protocol::{JobList, JobLog, ReadJobLog, StopJob};
use std::sync::Arc;

use async_trait::async_trait;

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
