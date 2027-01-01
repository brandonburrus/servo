//! The run of a workflow in a session as an app shows it: its steps, what each was told and
//! gave, and what the owner can do about it. See `spec/tech/rpc.md`.

use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::protocol::{RpcError, WorkflowGiven, WorkflowState};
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

macro_rules! empty_calls {
    ($($(#[$meta:meta])* $name:ident,)+) => {$(
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
        #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
        #[non_exhaustive]
        pub struct $name {}

        impl $name {
            #[must_use]
            pub const fn new() -> Self {
                Self {}
            }
        }
    )+};
}

empty_calls! {
    /// Read the newest run of a workflow in the session. Nothing says when it changes, so a
    /// surface that shows it asks again while it goes on.
    ReadWorkflowRun,
    /// End the run, which stops everything that works for it.
    StopWorkflow,
    /// Go on with a run that is interrupted or that a limit holds up.
    ResumeWorkflow,
}

/// The newest run of a session.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkflowLook {
    /// Absent when no workflow has run in the session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<Box<WorkflowRun>>,
}

impl WorkflowLook {
    #[must_use]
    pub fn new(run: Option<WorkflowRun>) -> Self {
        Self {
            run: run.map(Box::new),
        }
    }
}

/// What a run may use. An absent one is not limited.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkflowLimits {
    /// In millionths of a dollar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_micros: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requests: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_ms: Option<u64>,
}

impl WorkflowLimits {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            cost_micros: None,
            tokens: None,
            requests: None,
            time_ms: None,
        }
    }

    with_fields!(
        with_cost_micros => cost_micros: Option<u64>,
        with_tokens => tokens: Option<u64>,
        with_requests => requests: Option<u64>,
        with_time_ms => time_ms: Option<u64>,
    );
}

/// A run of a workflow, as it is now.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkflowRun {
    /// Which run of the session it is, counted from 1.
    pub number: u32,
    /// What the workflow is started by.
    pub workflow: String,
    /// What the workflow is for, in one line.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub about: String,
    pub state: WorkflowState,
    /// Why it stands or ended, when there is something to say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub started_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at_ms: Option<u64>,
    /// How long it has taken, without the time that it was interrupted.
    pub lasted_ms: u64,
    /// In millionths of a dollar. Absent while no price is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_micros: Option<u64>,
    pub tokens: u64,
    pub limits: WorkflowLimits,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<WorkflowGiven>,
    /// The workflow as it is written.
    pub plan: Vec<PlannedStep>,
    /// Each step as it stands, those in a group below it.
    pub steps: Vec<RunStep>,
    /// Whether it was written in the session and is kept nowhere else yet.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub can_save: bool,
}

impl WorkflowRun {
    #[must_use]
    pub fn new(
        number: u32,
        workflow: impl Into<String>,
        state: WorkflowState,
        started_at_ms: u64,
        lasted_ms: u64,
    ) -> Self {
        Self {
            number,
            workflow: workflow.into(),
            about: String::new(),
            state,
            reason: None,
            started_at_ms,
            ended_at_ms: None,
            lasted_ms,
            cost_micros: None,
            tokens: 0,
            limits: WorkflowLimits::new(),
            inputs: Vec::new(),
            plan: Vec::new(),
            steps: Vec::new(),
            can_save: false,
        }
    }

    with_fields!(
        with_about => about: String,
        with_reason => reason: Option<String>,
        with_ended_at_ms => ended_at_ms: Option<u64>,
        with_cost_micros => cost_micros: Option<u64>,
        with_tokens => tokens: u64,
        with_limits => limits: WorkflowLimits,
        with_inputs => inputs: Vec<WorkflowGiven>,
        with_plan => plan: Vec<PlannedStep>,
        with_steps => steps: Vec<RunStep>,
        with_can_save => can_save: bool,
    );

    /// Every text of it that comes from the workflow or from what a step gave.
    pub fn texts_mut(&mut self) -> impl Iterator<Item = &mut String> {
        let inputs = self.inputs.iter_mut().map(|given| &mut given.value);
        let plan = self.plan.iter_mut().flat_map(PlannedStep::texts_mut);
        let steps = self.steps.iter_mut().flat_map(|step| {
            let texts = step.input.iter_mut().chain(&mut step.says);
            texts.chain([&mut step.name])
        });
        self.reason
            .iter_mut()
            .chain([&mut self.about])
            .chain(inputs)
            .chain(plan)
            .chain(steps)
    }
}

/// What a step of a workflow is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkflowStepKind {
    Agent,
    Command,
    /// It asks the owner.
    Ask,
    /// The steps below it run one after another.
    Group,
    /// The steps below it run together.
    Together,
    /// Another workflow runs, whose steps are below it.
    Workflow,
    /// One that this build does not know.
    #[serde(other)]
    Unknown,
}

/// A step as the file of its workflow has it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PlannedStep {
    /// How deep in groups it is.
    pub depth: u32,
    pub name: String,
    pub kind: WorkflowStepKind,
    /// What one entry is called that it runs for, when it runs for each of several.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub each: Option<String>,
    /// Whether it runs again until something holds, or a number of times.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub repeats: bool,
    /// What makes it more than one start of one thing, in a few words each.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// The task, the command line, or the question, with names in `{{ }}`. Empty for a group.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
}

impl PlannedStep {
    #[must_use]
    pub fn new(depth: u32, name: impl Into<String>, kind: WorkflowStepKind) -> Self {
        Self {
            depth,
            name: name.into(),
            kind,
            each: None,
            repeats: false,
            notes: Vec::new(),
            text: String::new(),
        }
    }

    with_fields!(
        with_each => each: Option<String>,
        with_repeats => repeats: bool,
        with_notes => notes: Vec<String>,
        with_text => text: String,
    );

    /// Every text of it, which all come from the file.
    pub fn texts_mut(&mut self) -> impl Iterator<Item = &mut String> {
        let texts = [&mut self.name, &mut self.text];
        texts.into_iter().chain(&mut self.notes)
    }
}

/// How far a step of a run is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkflowStepState {
    /// It has not started.
    Waiting,
    Running,
    /// It was cut off, and starts again when the run goes on.
    Interrupted,
    Finished,
    Failed,
    /// It does not run, because its condition does not hold or the owner said so.
    Skipped,
    /// It did not run, or was stopped, because what it is part of had ended.
    LeftOut,
    /// One that this build does not know.
    #[serde(other)]
    Unknown,
}

/// How many of several entries have ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkflowEntries {
    pub ended: u64,
    pub all: u64,
}

impl WorkflowEntries {
    #[must_use]
    pub const fn new(ended: u64, all: u64) -> Self {
        Self { ended, all }
    }
}

/// A step of a run as it stands. One that runs for several entries has a row that counts them,
/// with one for each of them below it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct RunStep {
    pub depth: u32,
    /// Names it for [`ReadWorkflowStep`] and [`RepairWorkflowStep`]. Absent while it has not
    /// started, and for one that counts entries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub name: String,
    pub kind: WorkflowStepKind,
    pub state: WorkflowStepState,
    /// The entry that it works on, in a few words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<String>,
    /// Of a row that counts its entries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entries: Option<WorkflowEntries>,
    /// How many entries this one row stands for, when there are too many for one each.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub many: Option<u64>,
    /// The number of its agent, as the session has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at_ms: Option<u64>,
    /// What it gave or why it failed, in a few words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub says: Option<String>,
    /// Whether it failed and waits for a [`RepairWorkflowStep`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub needs_repair: bool,
}

impl RunStep {
    #[must_use]
    pub fn new(
        depth: u32,
        name: impl Into<String>,
        kind: WorkflowStepKind,
        state: WorkflowStepState,
    ) -> Self {
        Self {
            depth,
            id: None,
            name: name.into(),
            kind,
            state,
            input: None,
            entries: None,
            many: None,
            agent: None,
            started_at_ms: None,
            ended_at_ms: None,
            says: None,
            needs_repair: false,
        }
    }

    with_fields!(
        with_id => id: Option<String>,
        with_input => input: Option<String>,
        with_entries => entries: Option<WorkflowEntries>,
        with_many => many: Option<u64>,
        with_agent => agent: Option<String>,
        with_started_at_ms => started_at_ms: Option<u64>,
        with_ended_at_ms => ended_at_ms: Option<u64>,
        with_says => says: Option<String>,
        with_needs_repair => needs_repair: bool,
    );
}

/// Read one step of the newest run in full.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadWorkflowStep {
    /// The [`RunStep::id`].
    pub step: String,
}

impl ReadWorkflowStep {
    #[must_use]
    pub fn new(step: impl Into<String>) -> Self {
        Self { step: step.into() }
    }
}

/// One step of a run in full.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkflowStepDetail {
    /// What its agent was told to do.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    /// The command line that it ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<String>,
    /// The end of what its command printed or its agent did, so far or before it ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tail: Option<String>,
    /// What it gave.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gave: Option<String>,
    /// Why it failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// The branch that has its commits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
}

impl WorkflowStepDetail {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    with_fields!(
        with_task => task: Option<String>,
        with_line => line: Option<String>,
        with_tail => tail: Option<String>,
        with_gave => gave: Option<String>,
        with_why => why: Option<String>,
        with_branch => branch: Option<String>,
    );

    /// Every text of it.
    pub fn texts_mut(&mut self) -> impl Iterator<Item = &mut String> {
        let texts = [
            &mut self.task,
            &mut self.line,
            &mut self.tail,
            &mut self.gave,
            &mut self.why,
            &mut self.branch,
        ];
        texts.into_iter().flatten()
    }
}

/// Do something about a step that failed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct RepairWorkflowStep {
    /// The [`RunStep::id`].
    pub step: String,
    /// Go on without it, in place of having it run again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub skip: bool,
}

impl RepairWorkflowStep {
    #[must_use]
    pub fn new(step: impl Into<String>) -> Self {
        Self {
            step: step.into(),
            skip: false,
        }
    }

    with_fields!(with_skip => skip: bool);
}

/// Keep the workflow of the newest run.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SaveWorkflow {
    /// For every project of the owner, and not only the one of the session.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub global: bool,
}

impl SaveWorkflow {
    #[must_use]
    pub const fn new(global: bool) -> Self {
        Self { global }
    }
}

/// A workflow is kept.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SavedWorkflow {
    /// Its folder.
    pub folder: String,
}

impl SavedWorkflow {
    #[must_use]
    pub fn new(folder: impl Into<String>) -> Self {
        Self {
            folder: folder.into(),
        }
    }
}
