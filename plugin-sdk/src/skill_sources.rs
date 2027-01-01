//! The skills of a project, for a plugin that suggests one.
//!
//! The `skills` plugin knows them and how one is written, and contributes a [`SkillSources`].
//! The others reach it through [`ServiceHandle`](crate::ServiceHandle), which is empty when that plugin is off.
//! The contract is `spec/tech/reflection.md`.

use std::path::PathBuf;

/// A skill that a session here can load.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct KnownSkill {
    pub name: String,
    pub description: String,
    /// Its `SKILL.md` and the text of it, when that is the project's own.
    pub file: Option<(PathBuf, String)>,
}

impl KnownSkill {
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

/// What a `SKILL.md` says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct SkillDraft {
    pub name: String,
    pub description: String,
    pub instructions: String,
    /// The names of its other fields, such as `disable-model-invocation`.
    pub others: Vec<String>,
}

impl SkillDraft {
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
        with_others => others: Vec<String>,
    );
}

/// What knows the skills of a project. It reads the disk, so it is not called where that holds
/// something up.
pub trait SkillSources: Send + Sync + 'static {
    /// Those that a session can load now, the project's and the owner's.
    fn find(&self) -> Vec<KnownSkill>;

    /// The folder of the project that the folder of a new one goes into, by its whole path.
    /// `None` without a project that is trusted.
    fn folder(&self) -> Option<PathBuf>;

    /// The `SKILL.md` that says what `draft` does, made from `old`, whose other fields stay.
    /// Those of the draft are not looked at.
    ///
    /// # Errors
    ///
    /// What is wrong with the draft, or an `old` that only an editor can change.
    fn write(&self, old: Option<&str>, draft: &SkillDraft) -> Result<String, String>;

    /// What `text` says as a `SKILL.md`.
    ///
    /// # Errors
    ///
    /// What is wrong with it.
    fn check(&self, text: &str) -> Result<SkillDraft, String>;
}

crate::service::services!(dyn SkillSources => "a finder of skills");
