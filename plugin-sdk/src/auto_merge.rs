//! Auto-merge as an app shows and steers it: how the pull requests of a session stand, and what
//! Servo does about each. See `spec/tech/auto-merge.md`.

use crate::protocol::{
    AutoMergeStarted, AutoMergeStatus, ContinueAutoMerge, MergePull, OpenOwnPull, SetAutoMerge,
    StartAutoMerge, StopAutoMerge,
};
use std::sync::Arc;

use async_trait::async_trait;

use crate::protocol::RpcError;
use crate::session::SessionHandle;

/// Looks after the pull requests of a session.
///
/// The host asks it for a surface that is not a terminal, which has `/auto-merge` for the same.
/// The owner is at that surface, so what it asks for is what they want.
#[async_trait]
pub trait AutoMerge: Send + Sync + 'static {
    /// What is known now. It asks nobody, since it is read again and again.
    fn known(&self, session: &Arc<dyn SessionHandle>) -> AutoMergeStatus;

    /// Ask GitHub, and say what is known then.
    async fn look(&self, session: Arc<dyn SessionHandle>) -> Result<AutoMergeStatus, RpcError>;

    async fn start(
        &self,
        session: Arc<dyn SessionHandle>,
        asked: StartAutoMerge,
    ) -> Result<AutoMergeStarted, RpcError>;

    /// Have the model open a pull request, in a turn of its own.
    async fn open(
        &self,
        session: Arc<dyn SessionHandle>,
        asked: OpenOwnPull,
    ) -> Result<(), RpcError>;

    async fn set(
        &self,
        session: Arc<dyn SessionHandle>,
        asked: SetAutoMerge,
    ) -> Result<(), RpcError>;

    async fn stop(
        &self,
        session: Arc<dyn SessionHandle>,
        asked: StopAutoMerge,
    ) -> Result<(), RpcError>;

    async fn go_on(
        &self,
        session: Arc<dyn SessionHandle>,
        asked: ContinueAutoMerge,
    ) -> Result<(), RpcError>;

    async fn merge(
        &self,
        session: Arc<dyn SessionHandle>,
        asked: MergePull,
    ) -> Result<(), RpcError>;
}

crate::service::services!(dyn AutoMerge => "what looks after pull requests");
