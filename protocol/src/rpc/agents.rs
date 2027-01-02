//! The definitions that agents are started from, for a settings page.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{AgentProgram, ConfigScope, ReasoningEffort, Sha256Hex, SpendLimits, Warning};

/// List the definitions that a session would find.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ListAgents {
    /// The folder that the session would be in. Left out, only the owner's are listed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
}

impl ListAgents {
    #[must_use]
    pub fn new(cwd: Option<PathBuf>) -> Self {
        Self { cwd }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct DefinedAgents {
    /// By name. Of two with one name, only the one that is used.
    pub agents: Vec<DefinedAgent>,
    /// The other programs that can be agents there.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub programs: Vec<DefinedProgram>,
    /// The files that could not be read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<Warning>,
}

impl DefinedAgents {
    #[must_use]
    pub fn new(agents: Vec<DefinedAgent>, warnings: Vec<Warning>) -> Self {
        Self {
            agents,
            programs: Vec::new(),
            warnings,
        }
    }

    #[must_use]
    pub fn with_programs(mut self, programs: Vec<DefinedProgram>) -> Self {
        self.programs = programs;
        self
    }
}

/// A program of the owner that is started as an agent is, by its name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct DefinedProgram {
    pub name: AgentProgram,
    /// What a list says of it.
    pub description: String,
}

impl DefinedProgram {
    #[must_use]
    pub fn new(name: AgentProgram, description: impl Into<String>) -> Self {
        Self {
            name,
            description: description.into(),
        }
    }
}

/// What a definition file says, but for its instructions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct DefinedAgent {
    pub name: String,
    pub description: String,
    /// As it is written, so it may be a short name. Absent for the model of the session
    /// that starts it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<ReasoningEffort>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub read_only: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub worktree: bool,
    #[serde(default, skip_serializing_if = "SpendLimits::is_empty")]
    pub limits: SpendLimits,
    pub path: PathBuf,
    pub scope: ConfigScope,
    /// Whether an app can change it. One in a folder of another tool it cannot.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub editable: bool,
}

impl DefinedAgent {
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
            model: None,
            effort: None,
            read_only: false,
            worktree: false,
            limits: SpendLimits::default(),
            path,
            scope,
            editable: false,
        }
    }

    with_fields!(
        with_model => model: Option<String>,
        with_effort => effort: Option<ReasoningEffort>,
        with_read_only => read_only: bool,
        with_worktree => worktree: bool,
        with_limits => limits: SpendLimits,
        with_editable => editable: bool,
    );
}

/// Read one of the [`DefinedAgents`], to change it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadAgent {
    pub path: PathBuf,
    /// As it was listed with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
}

impl ReadAgent {
    #[must_use]
    pub fn new(path: PathBuf, cwd: Option<PathBuf>) -> Self {
        Self { path, cwd }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AgentText {
    pub agent: DefinedAgent,
    /// What it is told, as Markdown.
    pub instructions: String,
    /// Of the file as it was read, for [`WriteAgent`] and [`DeleteAgent`].
    pub hash: Sha256Hex,
}

impl AgentText {
    #[must_use]
    pub fn new(agent: DefinedAgent, instructions: impl Into<String>, hash: Sha256Hex) -> Self {
        Self {
            agent,
            instructions: instructions.into(),
            hash,
        }
    }
}

/// Write the definition of this name in the owner's folder or a trusted project's. What the
/// file says beyond these fields stays as it is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct WriteAgent {
    pub name: String,
    pub description: String,
    pub instructions: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<ReasoningEffort>,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub worktree: bool,
    #[serde(default)]
    pub limits: SpendLimits,
    #[serde(default)]
    pub scope: ConfigScope,
    /// A folder of the project, for [`ConfigScope::Project`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
    /// Of the file that this changes. Left out for a new one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash: Option<Sha256Hex>,
}

impl WriteAgent {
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
            model: None,
            effort: None,
            read_only: false,
            worktree: false,
            limits: SpendLimits::default(),
            scope: ConfigScope::User,
            cwd: None,
            hash: None,
        }
    }

    with_fields!(
        with_model => model: Option<String>,
        with_effort => effort: Option<ReasoningEffort>,
        with_read_only => read_only: bool,
        with_worktree => worktree: bool,
        with_limits => limits: SpendLimits,
        with_scope => scope: ConfigScope,
        with_cwd => cwd: Option<PathBuf>,
        with_hash => hash: Option<Sha256Hex>,
    );
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AgentWritten {
    pub path: PathBuf,
    /// Of the file as it is now.
    pub hash: Sha256Hex,
}

impl AgentWritten {
    #[must_use]
    pub fn new(path: PathBuf, hash: Sha256Hex) -> Self {
        Self { path, hash }
    }
}

/// Delete a definition that an app can change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct DeleteAgent {
    pub path: PathBuf,
    pub hash: Sha256Hex,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
}

impl DeleteAgent {
    #[must_use]
    pub fn new(path: PathBuf, hash: Sha256Hex, cwd: Option<PathBuf>) -> Self {
        Self { path, hash, cwd }
    }
}
