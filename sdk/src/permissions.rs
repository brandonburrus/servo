//! Permission entries as the host, a surface, and an executor share them.
//!
//! The matchers live here because three places have to agree on them: the check
//! that runs before a command, the box that shows whether an edited glob still
//! covers it, and the sandbox that guards the same files while it runs. The
//! contract is `spec/tech/permissions.md`.

mod command_glob;
mod path_glob;

use crate::protocol::{
    PermissionAccess, PermissionMode, PermissionPattern, PermissionVerdict, ReviewAnswer,
    ReviewContext, ReviewResult,
};

pub use command_glob::CommandGlob;
pub use path_glob::{PathGlob, PathMatcher, PathPlaces};

/// Whether names on this system's usual file system ignore case, so that `RM`
/// runs `rm`. A case-sensitive volume is then held to rules a little stricter
/// than it needs, never looser.
pub const NAMES_IGNORE_CASE: bool = cfg!(any(target_os = "macos", target_os = "windows"));

/// What one entry says about one kind of access to the files its glob names.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct FileRule {
    pub pattern: PathGlob,
    pub access: PermissionAccess,
    pub verdict: PermissionVerdict,
}

impl FileRule {
    #[must_use]
    pub fn new(pattern: PathGlob, access: PermissionAccess, verdict: PermissionVerdict) -> Self {
        Self {
            pattern,
            access,
            verdict,
        }
    }
}

/// How the file rules an executor was built with apply to one spawn.
///
/// It is not part of a [`Grant`](crate::Grant), because a grant ends the
/// command's whole process group with its shell, and allowing a file must not
/// change how a command that leaves a server running behaves.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FileAccess {
    /// Every file rule holds, except `ask` rules on the files the owner allowed.
    /// Each entry of `approved` has the verdict [`PermissionVerdict::Allow`]. A
    /// `deny` rule holds whatever is listed.
    #[non_exhaustive]
    Enforced { approved: Vec<FileRule> },
    /// No file rule applies. Only a command the owner typed runs this way.
    Unrestricted,
}

impl FileAccess {
    /// The rules hold, apart from `ask` rules on `approved`.
    #[must_use]
    pub fn enforced(approved: Vec<FileRule>) -> Self {
        Self::Enforced { approved }
    }
}

impl Default for FileAccess {
    fn default() -> Self {
        Self::enforced(Vec::new())
    }
}

/// How the owner answered a permission question.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PermissionAnswer {
    /// Do not run it, and tell the model why when there is a reason.
    #[non_exhaustive]
    Deny { reason: Option<String> },
    /// Run this line.
    Once,
    /// Run it, and remember these for the session.
    Session(Vec<PermissionPattern>),
    /// Run it. The caller has written an `allow` entry for each of these to the
    /// user config, and the session applies them from now on.
    Always(Vec<PermissionPattern>),
}

impl PermissionAnswer {
    #[must_use]
    pub fn deny(reason: Option<String>) -> Self {
        Self::Deny { reason }
    }
}

/// Where a session's mode came from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum PermissionModeSource {
    /// Nothing set one.
    #[default]
    Default,
    /// The config file named, or `-c`.
    Config(String),
    /// The owner chose it for this session.
    Session,
    /// The session that started this one.
    Parent,
}

/// One entry in force, and where it was written.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PermissionEntry {
    pub pattern: PermissionPattern,
    pub verdict: PermissionVerdict,
    /// The file that holds it, or `-c`. Absent when it is known only to this
    /// session.
    pub source: Option<String>,
}

impl PermissionEntry {
    #[must_use]
    pub fn new(
        pattern: PermissionPattern,
        verdict: PermissionVerdict,
        source: Option<String>,
    ) -> Self {
        Self {
            pattern,
            verdict,
            source,
        }
    }
}

/// What decides a session's commands right now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PermissionReport {
    pub mode: PermissionMode,
    pub mode_source: PermissionModeSource,
    /// The mode a project file asks for and the file, when the owner chose
    /// another.
    pub project_mode: Option<(PermissionMode, String)>,
    pub entries: Vec<PermissionEntry>,
    /// What the owner allowed for this session.
    pub answers: Vec<PermissionPattern>,
    /// The built-in commands that run without a question in `manual`, with the
    /// options that only read. Empty when the list is off.
    pub read_only_commands: Vec<String>,
    /// Whether the sandbox also holds the file rules while a command runs.
    /// Without it they are checked only where a command names a path.
    pub files_enforced: bool,
    /// The model that reviews commands in `auto`, whichever mode the session is in.
    pub reviewer: Option<ReviewerReport>,
}

/// The model that reviews commands, and what it goes by.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ReviewerReport {
    /// As `provider/model`.
    pub model: String,
    /// The setting that chose it, such as `model.permissions`.
    pub chosen_by: String,
    /// Why it cannot be used.
    pub problem: Option<String>,
    pub context: ReviewContext,
    /// The probability from which a decision model's answer counts as a yes, written
    /// as a number. Absent for an ordinary model.
    pub flag_above: Option<String>,
    /// The config sets that number. Otherwise it is an estimate that nobody measured.
    pub flag_above_set: bool,
    pub allow: Vec<PolicyEntry>,
    pub flag: Vec<PolicyEntry>,
    /// The last reviews, newest last.
    pub reviews: Vec<ReviewedLine>,
}

/// One entry of the policy a reviewer goes by, in the owner's words.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PolicyEntry {
    pub text: String,
    /// The file that holds it, or `-c`.
    pub source: Option<String>,
}

impl PolicyEntry {
    #[must_use]
    pub fn new(text: impl Into<String>, source: Option<String>) -> Self {
        Self {
            text: text.into(),
            source,
        }
    }
}

/// One review that was made.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ReviewedLine {
    pub line: String,
    pub result: ReviewResult,
    /// Why it was flagged, or what went wrong.
    pub reason: Option<String>,
    pub answers: Vec<ReviewAnswer>,
}

/// The probabilities in it are never NaN.
impl Eq for ReviewedLine {}

impl ReviewedLine {
    #[must_use]
    pub fn new(
        line: impl Into<String>,
        result: ReviewResult,
        reason: Option<String>,
        answers: Vec<ReviewAnswer>,
    ) -> Self {
        Self {
            line: line.into(),
            result,
            reason,
            answers,
        }
    }
}

#[cfg(test)]
mod tests;
