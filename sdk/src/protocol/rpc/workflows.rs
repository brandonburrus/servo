//! The workflows that the owner can start, for the page of an app that lists them.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::inputs::FormInput;
use crate::protocol::{SessionId, WorkflowState};
use crate::workflow_runs::{PlannedStep, WorkflowLimits};

/// Ask which workflows there are.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ListWorkflows {
    /// Folders in the projects to look in, besides the owner's own. One that is not trusted is
    /// passed over.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cwds: Vec<PathBuf>,
}

impl ListWorkflows {
    #[must_use]
    pub fn new(cwds: Vec<PathBuf>) -> Self {
        Self { cwds }
    }
}

/// The workflows of the owner and of their projects.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct OwnWorkflows {
    /// The owner's own first, then those of each project in the order that was asked, and each
    /// part by name.
    pub workflows: Vec<OwnWorkflow>,
}

impl OwnWorkflows {
    #[must_use]
    pub fn new(workflows: Vec<OwnWorkflow>) -> Self {
        Self { workflows }
    }
}

/// One workflow that can be started.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct OwnWorkflow {
    /// What it is started by.
    pub name: String,
    /// What it does. Empty for one that can't be read.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub about: String,
    /// The folder that was asked about, for one of a project. The owner's own are for all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
    /// Its folder.
    pub folder: String,
    /// What its agents, commands, and questions are called, in the order of the file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<String>,
    /// What a run is given.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<FormInput>,
    #[serde(default)]
    pub limits: WorkflowLimits,
    /// Why it can't be used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trouble: Option<String>,
    /// When it last started, in milliseconds since 1970. Runs of sessions that are deleted are
    /// not known any more.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_at_ms: Option<u64>,
}

impl OwnWorkflow {
    #[must_use]
    pub fn new(name: impl Into<String>, folder: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            about: String::new(),
            cwd: None,
            folder: folder.into(),
            steps: Vec::new(),
            inputs: Vec::new(),
            limits: WorkflowLimits::new(),
            trouble: None,
            used_at_ms: None,
        }
    }

    with_fields!(
        with_about => about: String,
        with_cwd => cwd: Option<PathBuf>,
        with_steps => steps: Vec<String>,
        with_inputs => inputs: Vec<FormInput>,
        with_limits => limits: WorkflowLimits,
        with_trouble => trouble: Option<String>,
        with_used_at_ms => used_at_ms: Option<u64>,
    );

    /// Every text of it that comes from its file.
    pub fn texts_mut(&mut self) -> impl Iterator<Item = &mut String> {
        let inputs = self.inputs.iter_mut();
        let inputs =
            inputs.flat_map(|input| [&mut input.about].into_iter().chain(&mut input.default));
        [&mut self.about]
            .into_iter()
            .chain(&mut self.steps)
            .chain(inputs)
            .chain(&mut self.trouble)
    }
}

/// Read one workflow whole.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadWorkflow {
    pub name: String,
    /// The [`OwnWorkflow::cwd`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
}

impl ReadWorkflow {
    #[must_use]
    pub fn new(name: impl Into<String>, cwd: Option<PathBuf>) -> Self {
        Self {
            name: name.into(),
            cwd,
        }
    }
}

/// One workflow whole.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkflowDetail {
    pub workflow: OwnWorkflow,
    /// Its steps, those in a group below it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub plan: Vec<PlannedStep>,
    /// What is in its folder, its own file first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<WorkflowFile>,
    /// Its last runs, the newest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub runs: Vec<WorkflowRan>,
}

impl WorkflowDetail {
    #[must_use]
    pub fn new(workflow: OwnWorkflow) -> Self {
        Self {
            workflow,
            plan: Vec::new(),
            files: Vec::new(),
            runs: Vec::new(),
        }
    }

    with_fields!(
        with_plan => plan: Vec<PlannedStep>,
        with_files => files: Vec<WorkflowFile>,
        with_runs => runs: Vec<WorkflowRan>,
    );

    /// Every text of it that comes from its files.
    pub fn texts_mut(&mut self) -> impl Iterator<Item = &mut String> {
        let plan = self.plan.iter_mut().flat_map(PlannedStep::texts_mut);
        let files = self.files.iter_mut().filter_map(|file| file.text.as_mut());
        self.workflow.texts_mut().chain(plan).chain(files)
    }
}

/// A file in the folder of a workflow.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkflowFile {
    /// Its path in the folder.
    pub name: String,
    /// Absent when it can't be shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Why it can't be shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trouble: Option<String>,
}

impl WorkflowFile {
    #[must_use]
    pub fn new(name: impl Into<String>, text: Result<String, String>) -> Self {
        let (text, trouble) = match text {
            Ok(text) => (Some(text), None),
            Err(why) => (None, Some(why)),
        };
        Self {
            name: name.into(),
            text,
            trouble,
        }
    }
}

/// A run of a workflow in some session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WorkflowRan {
    pub session: SessionId,
    pub started_at_ms: u64,
    pub state: WorkflowState,
    pub lasted_ms: u64,
    /// In millionths of a dollar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_micros: Option<u64>,
}

impl WorkflowRan {
    #[must_use]
    pub fn new(
        session: SessionId,
        started_at_ms: u64,
        state: WorkflowState,
        lasted_ms: u64,
        cost_micros: Option<u64>,
    ) -> Self {
        Self {
            session,
            started_at_ms,
            state,
            lasted_ms,
            cost_micros,
        }
    }
}
