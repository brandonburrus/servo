//! Agent Plugins: folders of skills, commands, agents, MCP servers, and hooks that somebody
//! published for a coding agent. The code calls one a *package*, because a *plugin* extends
//! Servo itself.
//!
//! Nothing here trusts what it reads. A package is written to a private folder first
//! ([`files`]), read there without running any of it ([`contents`]), shown to the owner, and
//! moved into place only when they say yes ([`install`]). A start loads only a copy that is
//! still what was approved ([`load`]).
//!
//! The design is `spec/tech/agent-plugins.md`.

mod claude;
mod compare;
mod contents;
mod copilot;
mod fetching;
mod files;
mod frontmatter;
mod git;
mod harness;
mod hooks;
mod install;
mod list;
mod load;
mod names;
mod node;
mod record;
mod settings;
mod shelf;
mod source;
mod standard;
mod update;

#[cfg(feature = "fuzz")]
pub(crate) mod fuzz;
#[cfg(test)]
mod testing;

use std::fmt;

pub use compare::Compared;
pub use contents::{
    Agent, Approvable, Command, CommandText, Contents, Dependencies, Format, Http, Server, Skill,
    Skipped, Stdio, Transport,
};
pub use fetching::fetches_newest;
pub use files::{FileChanges, Findings};
pub use harness::{
    Harness, HarnessProgram, builds_in, harness_of_copilot, harness_of_python, plugin_id,
};
pub use hooks::Hook;
pub use install::{Candidate, Found, data_folder, find, remove};
pub use load::{LoadedHarness, State, Status, harnesses, load, missing_variables, states};
pub use names::is_valid_name;
pub use record::{At, Elsewhere, Installed, Listed, Origin, installed};
pub use settings::{Grant, PackageOverride, PackagesConfig};
pub use shelf::{Inside, Offer, Shelf};
pub use source::{Address, Ref, Source};
pub use update::{ByItself, Newer, Update, look, update_by_itself};

/// Why a package cannot be used, and what to do about it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageError {
    problem: String,
    hint: String,
}

impl PackageError {
    pub(crate) fn new(problem: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            problem: problem.into(),
            hint: hint.into(),
        }
    }

    pub fn problem(&self) -> &str {
        &self.problem
    }

    pub fn hint(&self) -> &str {
        &self.hint
    }
}

impl fmt::Display for PackageError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Error: {}\nHint: {}", self.problem, self.hint)
    }
}

impl std::error::Error for PackageError {}
