//! The agent definitions of a project, for a plugin that suggests one.
//!
//! The `agents` plugin knows them and how one is written, and contributes an
//! [`AgentSources`]. The others reach it through [`ServiceHandle`](crate::ServiceHandle), which is empty when
//! that plugin is off. The contract is `spec/tech/reflection.md`.

use std::path::PathBuf;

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

crate::service::services!(dyn AgentSources => "a finder of agent definitions");
