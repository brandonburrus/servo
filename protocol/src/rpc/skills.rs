//! The skills that an app lists and changes, for a settings page.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{ConfigScope, Sha256Hex, Warning};

/// List the skills that a session would find in folders, without those of Agent Plugins.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ListSkills {
    /// The folder that the session would be in. Left out, only the owner's are listed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
}

impl ListSkills {
    #[must_use]
    pub fn new(cwd: Option<PathBuf>) -> Self {
        Self { cwd }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct DefinedSkills {
    /// By name. Of two with one name, only the one that is used.
    pub skills: Vec<DefinedSkill>,
    /// The files that could not be read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<Warning>,
}

impl DefinedSkills {
    #[must_use]
    pub fn new(skills: Vec<DefinedSkill>, warnings: Vec<Warning>) -> Self {
        Self { skills, warnings }
    }
}

/// Who can start a skill.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SkillStarts {
    #[default]
    Both,
    /// Only a person, with `/<name>`.
    Owner,
    Model,
    Nobody,
}

impl SkillStarts {
    #[must_use]
    pub fn of(owner: bool, model: bool) -> Self {
        match (owner, model) {
            (true, true) => Self::Both,
            (true, false) => Self::Owner,
            (false, true) => Self::Model,
            (false, false) => Self::Nobody,
        }
    }

    #[must_use]
    pub fn is_both(&self) -> bool {
        *self == Self::Both
    }

    #[must_use]
    pub fn by_owner(self) -> bool {
        matches!(self, Self::Both | Self::Owner)
    }

    #[must_use]
    pub fn by_model(self) -> bool {
        matches!(self, Self::Both | Self::Model)
    }
}

/// What a `SKILL.md` says, but for its instructions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct DefinedSkill {
    pub name: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "SkillStarts::is_both")]
    pub starts: SkillStarts,
    /// What to type after `/<name>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub argument_hint: Option<String>,
    /// Its `SKILL.md`.
    pub path: PathBuf,
    /// How many other files its folder has.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub files: u32,
    pub scope: ConfigScope,
    /// Whether an app can change it. One in a folder of another tool it cannot.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub editable: bool,
}

impl DefinedSkill {
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        description: impl Into<String>,
        path: PathBuf,
        scope: ConfigScope,
    ) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            starts: SkillStarts::Both,
            argument_hint: None,
            path,
            files: 0,
            scope,
            editable: false,
        }
    }

    with_fields!(
        with_starts => starts: SkillStarts,
        with_argument_hint => argument_hint: Option<String>,
        with_files => files: u32,
        with_editable => editable: bool,
    );
}

/// Read one of the [`DefinedSkills`], to change it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadSkill {
    pub path: PathBuf,
    /// As it was listed with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
}

impl ReadSkill {
    #[must_use]
    pub fn new(path: PathBuf, cwd: Option<PathBuf>) -> Self {
        Self { path, cwd }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SkillText {
    pub skill: DefinedSkill,
    /// What the model reads, as Markdown.
    pub instructions: String,
    /// Of the file as it was read, for [`WriteSkill`] and [`DeleteSkill`].
    pub hash: Sha256Hex,
}

impl SkillText {
    #[must_use]
    pub fn new(skill: DefinedSkill, instructions: impl Into<String>, hash: Sha256Hex) -> Self {
        Self {
            skill,
            instructions: instructions.into(),
            hash,
        }
    }
}

/// Write the skill of this name in the owner's folder or a trusted project's. What the file
/// says beyond these fields stays as it is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WriteSkill {
    pub name: String,
    pub description: String,
    pub instructions: String,
    #[serde(default)]
    pub starts: SkillStarts,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub argument_hint: Option<String>,
    #[serde(default)]
    pub scope: ConfigScope,
    /// A folder of the project, for [`ConfigScope::Project`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
    /// Of the file that this changes. Left out for a new one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash: Option<Sha256Hex>,
}

impl WriteSkill {
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        description: impl Into<String>,
        instructions: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            instructions: instructions.into(),
            starts: SkillStarts::Both,
            argument_hint: None,
            scope: ConfigScope::User,
            cwd: None,
            hash: None,
        }
    }

    with_fields!(
        with_starts => starts: SkillStarts,
        with_argument_hint => argument_hint: Option<String>,
        with_scope => scope: ConfigScope,
        with_cwd => cwd: Option<PathBuf>,
        with_hash => hash: Option<Sha256Hex>,
    );
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SkillWritten {
    pub path: PathBuf,
    /// Of the file as it is now.
    pub hash: Sha256Hex,
}

impl SkillWritten {
    #[must_use]
    pub fn new(path: PathBuf, hash: Sha256Hex) -> Self {
        Self { path, hash }
    }
}

/// Delete the `SKILL.md` of a skill that an app can change, and its folder when nothing else is in it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct DeleteSkill {
    pub path: PathBuf,
    pub hash: Sha256Hex,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
}

impl DeleteSkill {
    #[must_use]
    pub fn new(path: PathBuf, hash: Sha256Hex, cwd: Option<PathBuf>) -> Self {
        Self { path, hash, cwd }
    }
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_zero(count: &u32) -> bool {
    *count == 0
}
