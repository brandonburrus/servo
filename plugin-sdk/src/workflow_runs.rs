//! The run of a workflow in a session as an app shows it: its steps, what each was told and
//! gave, and what the owner can do about it. See `spec/tech/rpc.md`.

use crate::protocol::{
    ReadWorkflowStep, RepairWorkflowStep, SaveWorkflow, SavedWorkflow, WorkflowLook,
    WorkflowStepDetail,
};
use std::sync::Arc;

use async_trait::async_trait;

use crate::protocol::RpcError;
use crate::session::SessionHandle;

/// Knows the runs of a session's workflows.
///
/// The host asks it for a surface that is not a terminal, which has `/workflows` for the same.
/// The owner is at that surface, so what it asks for is what they want.
#[async_trait]
pub trait SessionWorkflows: Send + Sync + 'static {
    /// The newest run of the session, or nothing when it never had one.
    async fn run(&self, session: Arc<dyn SessionHandle>) -> Result<WorkflowLook, RpcError>;

    /// One step of that run in full.
    async fn step(
        &self,
        session: Arc<dyn SessionHandle>,
        asked: ReadWorkflowStep,
    ) -> Result<WorkflowStepDetail, RpcError>;

    /// Have a step that failed run again, or go on without it.
    async fn repair(
        &self,
        session: Arc<dyn SessionHandle>,
        asked: RepairWorkflowStep,
    ) -> Result<(), RpcError>;

    /// End the run, and return once it has ended.
    async fn stop(&self, session: Arc<dyn SessionHandle>) -> Result<(), RpcError>;

    /// Go on with a run that was interrupted, or that a limit holds up.
    async fn resume(&self, session: Arc<dyn SessionHandle>) -> Result<(), RpcError>;

    /// Keep the workflow of the run, so that it can be started again elsewhere.
    async fn save(
        &self,
        session: Arc<dyn SessionHandle>,
        asked: SaveWorkflow,
    ) -> Result<SavedWorkflow, RpcError>;
}

crate::service::services!(dyn SessionWorkflows => "what knows the runs of workflows");
