//! What the plugin that runs workflows gets from the host, because it is about other
//! plugins or about the project's trust.

use std::fmt;
use std::ops::Deref;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;

use crate::protocol::ReasoningEffort;
use crate::{ChildSpec, Result};

/// The agent that a step asks for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct StepAgent {
    /// The definition it is started from.
    pub definition: Option<String>,
    /// The model, by its whole name or a short one from the config.
    pub model: Option<String>,
    pub effort: Option<ReasoningEffort>,
    pub read_only: bool,
    /// The skills it has read when it starts.
    pub skills: Vec<String>,
    /// The folder of the workflow. Its `agents/` and `skills/` come before all others.
    pub folder: Option<PathBuf>,
    /// The folder of the workflow that has that one in its own, if one does. Its come next.
    pub holder: Option<PathBuf>,
}

impl StepAgent {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    with_fields!(
        with_definition => definition: Option<String>,
        with_model => model: Option<String>,
        with_effort => effort: Option<ReasoningEffort>,
        with_read_only => read_only: bool,
        with_skills => skills: Vec<String>,
        with_folder => folder: Option<PathBuf>,
        with_holder => holder: Option<PathBuf>,
    );
}

/// What a host does for workflows.
#[async_trait]
pub trait WorkflowHost: Send + Sync {
    /// How an agent for `step` is set up, with no task.
    ///
    /// # Errors
    ///
    /// A definition, model, or skill that there is none of.
    async fn agent(&self, step: &StepAgent) -> Result<ChildSpec>;

    /// The files outside its folder that an agent for `step` is made from: its definition and
    /// its skills. One that is not there is left out.
    fn files(&self, step: &StepAgent) -> Vec<PathBuf> {
        let _ = step;
        Vec::new()
    }

    /// How many agents the config lets work at once.
    fn at_once(&self) -> usize;

    /// Whether the project was trusted with a workflow of this name.
    fn is_trusted(&self, name: &str) -> bool;

    /// Trust the project's workflow `name` from here on, as the owner just said.
    ///
    /// # Errors
    ///
    /// The trust store could not be changed.
    fn trust(&self, name: &str) -> Result<()>;

    /// The `sandbox.mode` of this machine that keeps an agent from writing to the project, when
    /// there is one.
    fn sandbox(&self) -> Option<&str> {
        None
    }

    /// Set `sandbox.mode` to [`sandbox`](Self::sandbox) in the owner's config, as they just
    /// said. The session has to take that in afterwards.
    ///
    /// # Errors
    ///
    /// There is none, or the config could not be written.
    fn turn_sandbox_on(&self) -> Result<()> {
        Err(crate::Error::Invalid(
            "this machine has no sandbox to turn on".to_owned(),
        ))
    }
}

/// A [`WorkflowHost`], as an [extension](crate::HostContext::extension) of the host.
#[derive(Clone)]
pub struct WorkflowSupport(Arc<dyn WorkflowHost>);

impl WorkflowSupport {
    #[must_use]
    pub fn new(host: Arc<dyn WorkflowHost>) -> Self {
        Self(host)
    }
}

impl Deref for WorkflowSupport {
    type Target = dyn WorkflowHost;

    fn deref(&self) -> &Self::Target {
        self.0.as_ref()
    }
}

impl fmt::Debug for WorkflowSupport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("WorkflowSupport")
    }
}

impl PartialEq for WorkflowSupport {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
