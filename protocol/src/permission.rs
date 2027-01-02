//! The vocabulary of a permission check: what a line would run or touch, what
//! was decided about each part of it, and what a session remembers.
//!
//! These are separate from the approval types on purpose. An approval is about
//! rerunning a command the sandbox refused; a permission is about whether a
//! command may run at all (`spec/tech/permissions.md`).

use serde::{Deserialize, Serialize};

use crate::{AgentProgram, WorkflowStart, id_type};

id_type! {
    /// Identifies one permission question, so an answer applies to that question
    /// and no other.
    PermissionId
}

/// The `permission_request` hook kind for a command that would be asked about.
pub const COMMAND_PERMISSION_KIND: &str = "command.permission";

/// The name a refused command's `tool.vetoed` and a stop on a refusal carry in
/// place of a plugin's.
pub const PERMISSIONS_ID: &str = "permissions";

/// What happens to a command that no entry decides.
///
/// Ordered from loosest to strictest, so the stricter of two is their maximum.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PermissionMode {
    /// It runs.
    #[default]
    All,
    /// A model reviews it, and the owner is asked about what it keeps flagging.
    Auto,
    /// The owner is asked.
    Manual,
}

impl PermissionMode {
    /// Every mode, in the order a surface steps through them.
    pub const MODES: [Self; 3] = [Self::All, Self::Auto, Self::Manual];

    /// The mode spelled by a flag or a config value.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        Self::MODES.into_iter().find(|mode| mode.as_str() == value)
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        crate::wire_name(&self)
    }

    /// The mode after this one, going round.
    #[must_use]
    pub fn next(self) -> Self {
        let at = Self::MODES.iter().position(|mode| *mode == self);
        Self::MODES[at.map_or(0, |at| (at + 1) % Self::MODES.len())]
    }
}

/// What an entry says about what it matches.
///
/// Ordered from loosest to strictest: the strictest match wins, whatever order
/// the entries were written in.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PermissionVerdict {
    Allow,
    Ask,
    Deny,
}

impl PermissionVerdict {
    /// The verdict spelled in config.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "allow" => Some(Self::Allow),
            "ask" => Some(Self::Ask),
            "deny" => Some(Self::Deny),
            _ => None,
        }
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        crate::wire_name(&self)
    }
}

/// What a pattern or an item is about.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PermissionKind {
    Command,
    File,
}

impl PermissionKind {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        crate::wire_name(&self)
    }
}

/// What would be done to a file.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PermissionAccess {
    Read,
    Write,
}

impl PermissionAccess {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        crate::wire_name(&self)
    }
}

/// One entry in force, and where it was written.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PermissionEntry {
    pub pattern: PermissionPattern,
    pub verdict: PermissionVerdict,
    /// The file that holds it, or `-c`. Absent when it is known only to this
    /// session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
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

/// A glob the owner allowed, for a command or for one kind of access to a file.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub struct PermissionPattern {
    pub kind: PermissionKind,
    pub pattern: String,
    /// Set for a file, absent for a command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access: Option<PermissionAccess>,
}

impl PermissionPattern {
    #[must_use]
    pub fn command(pattern: impl Into<String>) -> Self {
        Self {
            kind: PermissionKind::Command,
            pattern: pattern.into(),
            access: None,
        }
    }

    #[must_use]
    pub fn file(pattern: impl Into<String>, access: PermissionAccess) -> Self {
        Self {
            kind: PermissionKind::File,
            pattern: pattern.into(),
            access: Some(access),
        }
    }
}

/// Why an item was decided the way it was.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum PermissionCause {
    /// An entry in config matched it.
    #[non_exhaustive]
    Entry {
        /// The glob, as it is written.
        entry: String,
        /// The file that holds the entry, or `-c`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<String>,
    },
    /// No entry matched it, and the mode decided.
    #[non_exhaustive]
    Mode {
        mode: PermissionMode,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<String>,
    },
    /// Servo refuses it whatever the entries say, for the reason given.
    #[non_exhaustive]
    Guard { reason: String },
    /// The command begins work of its own, such as a workflow, which the owner is asked
    /// about in every mode.
    #[non_exhaustive]
    Start {
        /// What they are asked.
        question: String,
        /// What would begin, a line each.
        about: Vec<String>,
        /// The same in parts, when it is a workflow.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        workflow: Option<Box<WorkflowStart>>,
    },
    /// The mode is `auto`, and the reviewer did not let it run.
    #[non_exhaustive]
    Reviewer {
        /// Why it was flagged, or what went wrong with the review.
        reason: String,
        /// How many commands were flagged since the owner's last message, this one
        /// included.
        flagged: u32,
        /// There was no answer to the review, so nothing says the command is risky.
        failed: bool,
    },
}

impl PermissionCause {
    #[must_use]
    pub fn entry(entry: impl Into<String>, source: Option<String>) -> Self {
        Self::Entry {
            entry: entry.into(),
            source,
        }
    }

    #[must_use]
    pub fn mode(mode: PermissionMode, source: Option<String>) -> Self {
        Self::Mode { mode, source }
    }

    #[must_use]
    pub fn start(question: impl Into<String>, about: Vec<String>) -> Self {
        Self::Start {
            question: question.into(),
            about,
            workflow: None,
        }
    }

    /// The same, about a workflow in parts.
    #[must_use]
    pub fn start_workflow(
        question: impl Into<String>,
        about: Vec<String>,
        workflow: Option<Box<WorkflowStart>>,
    ) -> Self {
        Self::Start {
            question: question.into(),
            about,
            workflow,
        }
    }

    #[must_use]
    pub fn guard(reason: impl Into<String>) -> Self {
        Self::Guard {
            reason: reason.into(),
        }
    }

    #[must_use]
    pub fn reviewer(reason: impl Into<String>, flagged: u32, failed: bool) -> Self {
        Self::Reviewer {
            reason: reason.into(),
            flagged,
            failed,
        }
    }
}

/// How a reviewer answered one question about a line.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ReviewAnswer {
    /// Names the question, such as `harm.rewrites_history`.
    pub id: String,
    pub yes: bool,
    /// How likely a yes is, from 0 to 1, when the model says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probability: Option<f64>,
}

impl ReviewAnswer {
    #[must_use]
    pub fn new(id: impl Into<String>, yes: bool, probability: Option<f64>) -> Self {
        Self {
            id: id.into(),
            yes,
            probability,
        }
    }
}

/// What came of a review.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ReviewResult {
    /// The line may run.
    Allow,
    /// The line is held back.
    Flag,
    /// There was no answer to act on.
    Failed,
}

impl ReviewResult {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        crate::wire_name(&self)
    }
}

/// How much a reviewer is shown.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ReviewContext {
    /// The line, what the owner typed, and facts about the project.
    Minimal,
    /// The earlier commands of the session as well.
    #[default]
    Commands,
    /// The text of a script that the line runs as well.
    Scripts,
}

impl ReviewContext {
    /// Every level, from the least shown to the most.
    pub const LEVELS: [Self; 3] = [Self::Minimal, Self::Commands, Self::Scripts];

    /// The level spelled by a config value.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        Self::LEVELS
            .into_iter()
            .find(|level| level.as_str() == value)
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        crate::wire_name(&self)
    }
}

/// What let a line run.
///
/// A line can hold commands that ran for different reasons. The last of these that holds for
/// one of them is what let the line run, since the ones before it would not have been enough.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum AllowedBy {
    /// It only reads, or changes nothing but the session.
    ReadOnly,
    /// An `allow` entry in config covers it.
    Entry,
    /// The owner allowed it for the session.
    Session,
    /// No entry decides it, and the mode lets it run.
    Mode,
    /// It only edits the project's own files, and the edit can be undone.
    ProjectEdit,
    /// The reviewer of the mode `auto` let it run.
    Reviewer,
    /// The owner was asked, and said yes.
    Owner,
}

/// Why a line was let run.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Allowance {
    pub by: AllowedBy,
    /// The mode the line was held against.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<PermissionMode>,
    /// The glob that covers it, for an entry or an answer for the session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    /// The file that holds the entry or sets the mode, or `-c`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

impl Allowance {
    #[must_use]
    pub fn new(by: AllowedBy, mode: PermissionMode) -> Self {
        Self {
            by,
            mode: Some(mode),
            entry: None,
            source: None,
        }
    }

    #[must_use]
    pub fn with_entry(mut self, entry: impl Into<String>) -> Self {
        self.entry = Some(entry.into());
        self
    }

    #[must_use]
    pub fn with_source(mut self, source: Option<String>) -> Self {
        self.source = source;
        self
    }
}

/// One command in a line, or one file it names, and what was decided about it.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct PermissionItem {
    pub kind: PermissionKind,
    /// The command's words with quotes removed. A word that is only known when
    /// the line runs, such as `$X`, is `null`. Empty for a file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub words: Vec<Option<String>>,
    /// The file, absolute. Absent for a command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access: Option<PermissionAccess>,
    /// Where the part that raised it starts in the recorded line, in bytes.
    /// Absent when the part is not in the line as written, such as a command
    /// inside a quoted `bash -c`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<usize>,
    /// Where that part ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<usize>,
    pub verdict: PermissionVerdict,
    pub cause: PermissionCause,
    /// The glob offered for "this session" and "always". Absent when no glob can
    /// describe the item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested: Option<String>,
}

impl PermissionItem {
    /// A command made of `words`.
    #[must_use]
    pub fn command(
        words: Vec<Option<String>>,
        verdict: PermissionVerdict,
        cause: PermissionCause,
    ) -> Self {
        Self {
            kind: PermissionKind::Command,
            words,
            path: None,
            access: None,
            start: None,
            end: None,
            verdict,
            cause,
            suggested: None,
        }
    }

    /// A file at `path`.
    #[must_use]
    pub fn file(
        path: impl Into<String>,
        access: PermissionAccess,
        verdict: PermissionVerdict,
        cause: PermissionCause,
    ) -> Self {
        Self {
            kind: PermissionKind::File,
            words: Vec::new(),
            path: Some(path.into()),
            access: Some(access),
            start: None,
            end: None,
            verdict,
            cause,
            suggested: None,
        }
    }

    /// The same item, found at `start..end` in the recorded line.
    #[must_use]
    pub fn at(mut self, start: usize, end: usize) -> Self {
        self.start = Some(start);
        self.end = Some(end);
        self
    }

    /// The same item, offering `pattern` to be remembered.
    #[must_use]
    pub fn suggesting(mut self, pattern: impl Into<String>) -> Self {
        self.suggested = Some(pattern.into());
        self
    }

    /// Whether "always" can settle it. An `ask` entry still wins over an `allow`
    /// one, and only commands are written to config.
    #[must_use]
    pub fn can_be_always(&self) -> bool {
        self.kind == PermissionKind::Command
            && self.suggested.is_some()
            && matches!(
                self.cause,
                PermissionCause::Mode { .. }
                    | PermissionCause::Reviewer { .. }
                    | PermissionCause::Start { .. }
            )
    }
}

/// The agent a permission question comes from.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct AskingAgent {
    /// Its number as the session that records the question calls it, such as `2`, or
    /// `2.1` for an agent of that one.
    pub id: String,
    /// What it is called: a name and never a sentence, since a model chose it.
    pub label: String,
    /// The folder the line runs in, as the one any link leads to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
    /// The other program that it is. What it asks is its own question, about something that
    /// Servo does not run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<AgentProgram>,
}

impl AskingAgent {
    #[must_use]
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            dir: None,
            program: None,
        }
    }

    #[must_use]
    pub fn with_program(mut self, program: Option<AgentProgram>) -> Self {
        self.program = program;
        self
    }

    /// The same agent, asking about a line that runs in `dir`.
    #[must_use]
    pub fn in_dir(mut self, dir: impl Into<String>) -> Self {
        self.dir = Some(dir.into());
        self
    }
}

/// The named shell a line in a permission question runs in. A variable an earlier
/// command left there can change what the line does, so the question names them.
/// Their values are not said, since they can be secrets.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct AskingShell {
    pub name: String,
    /// The folder the line runs in.
    pub dir: String,
    /// The variables its earlier commands changed or removed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changed: Vec<String>,
}

impl AskingShell {
    #[must_use]
    pub fn new(name: impl Into<String>, dir: impl Into<String>, changed: Vec<String>) -> Self {
        Self {
            name: name.into(),
            dir: dir.into(),
            changed,
        }
    }
}

/// The view of an MCP server that asks for a line, and not the model. A page can press its own
/// buttons, so nobody has to have pressed one.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct AskingView {
    pub title: String,
    pub server: String,
}

impl AskingView {
    #[must_use]
    pub fn new(title: impl Into<String>, server: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            server: server.into(),
        }
    }
}

/// How a permission question was answered.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PermissionDecision {
    /// The line does not run.
    Deny,
    /// This line runs.
    Once,
    /// It runs, and the session remembers what was allowed.
    Session,
    /// It runs, and the user config holds an `allow` entry for it.
    Always,
}

impl PermissionDecision {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        crate::wire_name(&self)
    }
}

#[cfg(test)]
mod tests;
