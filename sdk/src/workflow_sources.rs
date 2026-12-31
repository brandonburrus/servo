//! The workflows of a project, for a plugin that suggests one.
//!
//! The `workflows` plugin knows them and how one is written, and contributes a
//! [`WorkflowSources`]. The others reach it through [`WorkflowSourcesHandle`], which is empty
//! when that plugin is off. The contract is `spec/tech/reflection.md`.

use std::fmt;
use std::sync::{Arc, OnceLock};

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

/// Where a plugin finds the [`WorkflowSources`] once every plugin has registered.
#[derive(Clone, Default)]
pub struct WorkflowSourcesHandle(Arc<OnceLock<Option<Arc<dyn WorkflowSources>>>>);

impl WorkflowSourcesHandle {
    /// A handle that already has `sources` behind it.
    #[cfg(any(feature = "host", test))]
    #[must_use]
    pub fn of(sources: Arc<dyn WorkflowSources>) -> Self {
        let handle = Self::default();
        handle.provide(Some(sources));
        handle
    }

    /// The sources, or `None` when no plugin runs workflows.
    #[must_use]
    pub fn sources(&self) -> Option<Arc<dyn WorkflowSources>> {
        self.0.get().cloned().flatten()
    }

    /// Fill it. The host does this once, when every plugin has registered.
    #[cfg(any(feature = "host", test))]
    pub fn provide(&self, sources: Option<Arc<dyn WorkflowSources>>) {
        let _ = self.0.set(sources);
    }
}

/// Two handles are the same when they were cloned from one.
impl PartialEq for WorkflowSourcesHandle {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for WorkflowSourcesHandle {}

impl fmt::Debug for WorkflowSourcesHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorkflowSourcesHandle")
            .field("provided", &self.sources().is_some())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_handle_is_empty_until_the_host_fills_it() {
        let handle = WorkflowSourcesHandle::default();
        assert!(handle.sources().is_none());
        let shown = "WorkflowSourcesHandle { provided: false }";
        assert_eq!(format!("{handle:?}"), shown);
        handle.provide(None);
        assert_eq!(handle, handle.clone());
        assert_ne!(handle, WorkflowSourcesHandle::default());
    }
}
