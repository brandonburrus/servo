//! The workflows of a project, for a plugin that suggests one.
//!
//! The `workflows` plugin knows them and how one is written, and contributes a
//! [`WorkflowSources`]. The others reach it through [`ServiceHandle`](crate::ServiceHandle), which is empty
//! when that plugin is off. The contract is `spec/tech/reflection.md`.

use crate::PlannedStep;

/// A workflow that a session here could start.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct KnownWorkflow {
    pub name: String,
    pub description: String,
    /// The text of its file, when that is the project's and all that there is of it.
    pub text: Option<String>,
}

impl KnownWorkflow {
    #[must_use]
    pub fn new(name: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            text: None,
        }
    }

    with_fields!(with_text => text: Option<String>);
}

/// What the text of a workflow comes to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkflowDraft {
    pub name: String,
    pub description: String,
    /// Its steps, one line for each, with those of a group further in.
    pub outline: Vec<String>,
    /// What a run may use, in words.
    pub limits: String,
    /// The lines that it runs without a model.
    pub commands: Vec<String>,
    /// Its steps, for a surface that draws them.
    pub plan: Vec<PlannedStep>,
}

impl WorkflowDraft {
    #[must_use]
    pub fn new(name: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            ..Self::default()
        }
    }

    with_fields!(
        with_outline => outline: Vec<String>,
        with_limits => limits: String,
        with_commands => commands: Vec<String>,
        with_plan => plan: Vec<PlannedStep>,
    );
}

/// What knows the workflows of a project. It reads the disk, so it is not called where that
/// holds something up.
pub trait WorkflowSources: Send + Sync + 'static {
    /// How a workflow is written, for a model.
    fn guide(&self) -> &str;

    /// Those that there are now, the project's and the owner's.
    fn find(&self) -> Vec<KnownWorkflow>;

    /// Whether `text` is a workflow that works and is complete by itself: it needs no other
    /// file, no preparation, no definition, and no other workflow.
    ///
    /// # Errors
    ///
    /// Everything that is wrong with it, one line for each.
    fn check(&self, text: &str) -> Result<WorkflowDraft, String>;
}

crate::service::services!(dyn WorkflowSources => "a finder of workflows");
