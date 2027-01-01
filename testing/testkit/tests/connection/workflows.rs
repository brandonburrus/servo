//! The run of a workflow, over a connection.

use super::*;
use servo_agent_plugin_sdk::{
    ReadWorkflowStep, RepairWorkflowStep, RpcError, SaveWorkflow, SavedWorkflow, SessionWorkflows,
    WorkflowLook, WorkflowRun, WorkflowState, WorkflowStepDetail,
};

/// Has one run, until it is stopped.
struct OneRun(AtomicBool);

impl OneRun {
    fn done(&self, what: &str) -> Steered<()> {
        match self.0.load(Ordering::SeqCst) {
            true => Ok(()),
            false => Err(RpcError::failed(&Error::Other(what.to_owned()))),
        }
    }
}

#[async_trait]
impl SessionWorkflows for OneRun {
    async fn run(&self, _: Arc<dyn SessionHandle>) -> Steered<WorkflowLook> {
        let state = match self.0.load(Ordering::SeqCst) {
            true => WorkflowState::Running,
            false => WorkflowState::Stopped,
        };
        Ok(WorkflowLook::new(Some(WorkflowRun::new(
            1, "convert", state, 0, 1_000,
        ))))
    }

    async fn step(
        &self,
        _: Arc<dyn SessionHandle>,
        asked: ReadWorkflowStep,
    ) -> Steered<WorkflowStepDetail> {
        Ok(WorkflowStepDetail::new().with_task(Some(asked.step)))
    }

    async fn repair(&self, _: Arc<dyn SessionHandle>, _: RepairWorkflowStep) -> Steered<()> {
        self.done("nothing runs")
    }

    async fn stop(&self, _: Arc<dyn SessionHandle>) -> Steered<()> {
        self.done("nothing runs")?;
        self.0.store(false, Ordering::SeqCst);
        Ok(())
    }

    async fn resume(&self, _: Arc<dyn SessionHandle>) -> Steered<()> {
        self.done("nothing to go on with")
    }

    async fn save(&self, _: Arc<dyn SessionHandle>, _: SaveWorkflow) -> Steered<SavedWorkflow> {
        Ok(SavedWorkflow::new(".servo/workflows/convert"))
    }
}

#[tokio::test]
async fn a_client_follows_the_run_of_a_workflow_and_stops_it() {
    let host = Host::with(Contributed {
        known_workflows: Some(Arc::new(OneRun(AtomicBool::new(true)))),
        ..Contributed::default()
    });
    let mut raw = Raw::over(host.accept());
    raw.greet().await;
    let none = || serde_json::json!({});
    let read = raw.call(2, "workflow.read", none()).await;
    assert_eq!(read["result"]["run"]["workflow"], "convert", "{read}");
    assert_eq!(read["result"]["run"]["state"], "running", "{read}");
    let step = serde_json::json!({"step": "Find"});
    let detail = raw.call(3, "workflow.step", step.clone()).await;
    assert_eq!(detail["result"]["task"], "Find", "{detail}");
    let saved = raw.call(4, "workflow.save", none()).await;
    assert_eq!(saved["result"]["folder"], ".servo/workflows/convert");
    let repaired = raw.call(5, "workflow.repair", step.clone()).await;
    assert!(repaired["result"].is_object(), "{repaired}");
    let stopped = raw.call(6, "workflow.stop", none()).await;
    assert!(stopped["result"].is_object(), "{stopped}");
    let read = raw.call(7, "workflow.read", none()).await;
    assert_eq!(read["result"]["run"]["state"], "stopped", "{read}");
    let refused = raw.call(8, "workflow.repair", step).await;
    assert!(refused["error"].is_object(), "{refused}");
}

#[tokio::test]
async fn a_session_without_workflows_says_so() {
    let host = Host::start();
    let mut raw = Raw::over(host.accept());
    raw.greet().await;
    let answer = raw.call(2, "workflow.read", serde_json::json!({})).await;
    assert_eq!(answer["error"]["data"]["code"], "not_available", "{answer}");
}
