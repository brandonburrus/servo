//! The background jobs of a session in another process.

use std::path::Path;
use std::sync::Weak;
use std::time::Duration;

use async_trait::async_trait;
use servo_agent_sdk::protocol::connection::Interrupt;
use servo_agent_sdk::{
    BackgroundProcesses, BackgroundStatus, BackgroundUnverified, BackgroundWake,
    BackgroundWakeListener, Result,
};

use super::{RemoteSession, cannot, lost};

/// What a surface may know of the jobs and do with them. Everything else about one is done
/// by a command of the session, which runs in the host.
pub(super) struct Jobs(pub(super) Weak<RemoteSession>);

#[async_trait]
impl BackgroundProcesses for Jobs {
    async fn start(&self, _: &str, _: &[String], _: &Path) -> Result<BackgroundStatus> {
        Err(cannot("start a job"))
    }

    async fn status(&self, _: &str) -> Option<BackgroundStatus> {
        None
    }

    async fn wait(&self, _: &str, _: Option<Duration>) -> Result<BackgroundStatus> {
        Err(cannot("wait for a job"))
    }

    async fn wake(&self, _: BackgroundWake) -> Result<()> {
        Err(cannot("wait for a job"))
    }

    fn set_wake_listener(&self, _: Option<BackgroundWakeListener>) {}

    async fn kill(&self, _: &str) -> Result<BackgroundStatus> {
        Err(cannot("stop one job"))
    }

    async fn retry_reap(&self, _: &str) -> Result<BackgroundStatus> {
        Err(cannot("settle a job"))
    }

    fn active_ids(&self) -> Vec<String> {
        self.0
            .upgrade()
            .and_then(|session| session.told(|state| state.jobs.clone()))
            .unwrap_or_default()
    }

    fn unverified(&self) -> Vec<BackgroundUnverified> {
        Vec::new()
    }

    /// Stops the turn that is running as well, which the host does with the same call.
    async fn stop_all(&self) -> Result<()> {
        let session = self.0.upgrade().ok_or_else(lost)?;
        session
            .call(Interrupt::default().with_jobs(true))
            .await
            .map(drop)
    }

    fn set_log_cap(&self, _: u64) {}
}
