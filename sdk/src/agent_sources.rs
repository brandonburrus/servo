//! The agent definitions of a project, for a plugin that suggests one.
//!
//! The `agents` plugin knows them and how one is written, and contributes an
//! [`AgentSources`]. The others reach it through [`AgentSourcesHandle`], which is empty when
//! that plugin is off. The contract is `spec/tech/reflection.md`.

use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

/// A definition that a session here can start an agent from.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct KnownAgent {
    pub name: String,
    pub description: String,
    /// Its file and the text of it, when that is the project's own.
    pub file: Option<(PathBuf, String)>,
}

impl KnownAgent {
    #[must_use]
    pub fn new(name: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            file: None,
        }
    }

    with_fields!(with_file => file: Option<(PathBuf, String)>);
}

/// What a definition says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct AgentDraft {
    pub name: String,
    pub description: String,
    pub instructions: String,
    pub read_only: bool,
    /// The names of its other fields, such as `model`.
    pub others: Vec<String>,
}

impl AgentDraft {
    #[must_use]
    pub fn new(name: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            ..Self::default()
        }
    }

    with_fields!(
        with_instructions => instructions: String,
        with_read_only => read_only: bool,
        with_others => others: Vec<String>,
    );
}

/// What knows the agent definitions of a project. It reads the disk, so it is not called where
/// that holds something up.
pub trait AgentSources: Send + Sync + 'static {
    /// Those that there are now, the project's and the owner's.
    fn find(&self) -> Vec<KnownAgent>;

    /// The folder of the project that a new one goes into, by its whole path. `None` without a
    /// project that is trusted.
    fn folder(&self) -> Option<PathBuf>;

    /// The text of a file that says what `draft` does, made from `old`, whose other fields
    /// stay. Those of the draft are not looked at.
    ///
    /// # Errors
    ///
    /// What is wrong with the draft, or an `old` that only an editor can change.
    fn write(&self, old: Option<&str>, draft: &AgentDraft) -> Result<String, String>;

    /// What `text` says as a definition.
    ///
    /// # Errors
    ///
    /// What is wrong with it.
    fn check(&self, text: &str) -> Result<AgentDraft, String>;
}

/// Where a plugin finds the [`AgentSources`] once every plugin has registered.
#[derive(Clone, Default)]
pub struct AgentSourcesHandle(Arc<OnceLock<Option<Arc<dyn AgentSources>>>>);

impl AgentSourcesHandle {
    /// A handle that already has `sources` behind it.
    #[cfg(any(feature = "host", test))]
    #[must_use]
    pub fn of(sources: Arc<dyn AgentSources>) -> Self {
        let handle = Self::default();
        handle.provide(Some(sources));
        handle
    }

    /// The sources, or `None` when no plugin starts agents.
    #[must_use]
    pub fn sources(&self) -> Option<Arc<dyn AgentSources>> {
        self.0.get().cloned().flatten()
    }

    /// Fill it. The host does this once, when every plugin has registered.
    #[cfg(any(feature = "host", test))]
    pub fn provide(&self, sources: Option<Arc<dyn AgentSources>>) {
        let _ = self.0.set(sources);
    }
}

/// Two handles are the same when they were cloned from one.
impl PartialEq for AgentSourcesHandle {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for AgentSourcesHandle {}

impl fmt::Debug for AgentSourcesHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AgentSourcesHandle")
            .field("provided", &self.sources().is_some())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_handle_is_empty_until_the_host_fills_it() {
        let handle = AgentSourcesHandle::default();
        assert!(handle.sources().is_none());
        let shown = "AgentSourcesHandle { provided: false }";
        assert_eq!(format!("{handle:?}"), shown);
        handle.provide(None);
        assert_eq!(handle, handle.clone());
        assert_ne!(handle, AgentSourcesHandle::default());
    }
}
