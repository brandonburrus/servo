//! Permission entries as the host, a surface, and an executor share them.
//!
//! The matchers live here because three places have to agree on them: the check
//! that runs before a command, the box that shows whether an edited glob still
//! covers it, and the sandbox that guards the same files while it runs. The
//! contract is `spec/tech/permissions.md`.

mod command_glob;
mod path_glob;

use std::ops::Range;

use serde::{Deserialize, Serialize};

use crate::protocol::{
    PermissionAccess, PermissionCause, PermissionMode, PermissionPattern, PermissionVerdict,
    ReviewAnswer, ReviewContext, ReviewResult,
};

pub use command_glob::CommandGlob;
pub use path_glob::{PathGlob, PathMatcher, PathPlaces};

/// The argument a tool call gives to ask for more than its sandbox lets it do.
pub const ASKED_FOR: &str = "asked_for";
/// The setting that names a model to review commands.
pub const CHOSEN_BY_PERMISSIONS: &str = "model.permissions";
/// What [`ReviewerReport::chosen_by`] says when no setting named the reviewer.
pub const CHOSEN_BY_SERVO: &str = "Servo";

/// Whether names on this system's usual file system ignore case, so that `RM`
/// runs `rm`. A case-sensitive volume is then held to rules a little stricter
/// than it needs, never looser.
pub const NAMES_IGNORE_CASE: bool = cfg!(any(target_os = "macos", target_os = "windows"));

/// `letter` in the form command names are compared in where case is ignored.
/// The fold is the full one, as a file system that ignores case makes it, so one
/// letter can come to several.
fn folded_case(letter: char) -> impl Iterator<Item = char> {
    letter
        .to_lowercase()
        .flat_map(char::to_uppercase)
        .flat_map(char::to_lowercase)
}

/// `name` as two names are compared where the file system ignores case, and as
/// written where it does not.
#[must_use]
pub fn folded_name(name: &str) -> String {
    if NAMES_IGNORE_CASE {
        name.chars().flat_map(folded_case).collect()
    } else {
        name.to_owned()
    }
}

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
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PermissionAnswer {
    /// Do not run it, and tell the model why when there is a reason.
    #[non_exhaustive]
    Deny {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        /// Which bytes of `reason` came from the owner's keyboard: see
        /// [`Input::keyed`](crate::Input::keyed).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        keyed: Vec<Range<usize>>,
    },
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
        Self::Deny {
            reason,
            keyed: Vec::new(),
        }
    }

    /// No, for a `reason` of which the bytes at `keyed` were typed by hand.
    #[must_use]
    pub fn deny_typed(reason: String, keyed: Vec<Range<usize>>) -> Self {
        Self::Deny {
            reason: Some(reason),
            keyed,
        }
    }
}

/// Where a session's mode came from.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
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
    /// A session that wrote to this one. It holds until the owner writes here.
    Sender,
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

/// The mode a project asks for, and where.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ProjectMode {
    pub mode: PermissionMode,
    /// The project's file that asks for it.
    pub file: String,
}

impl ProjectMode {
    #[must_use]
    pub fn new(mode: PermissionMode, file: impl Into<String>) -> Self {
        Self {
            mode,
            file: file.into(),
        }
    }
}

/// What decides a session's commands right now.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PermissionReport {
    pub mode: PermissionMode,
    pub mode_source: PermissionModeSource,
    /// The mode a project file asks for, when the owner chose another.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_mode: Option<ProjectMode>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entries: Vec<PermissionEntry>,
    /// What the owner allowed for this session.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub answers: Vec<PermissionPattern>,
    /// The built-in commands that run without a question in `manual`, with the
    /// options that only read. Empty when the list is off.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub read_only_commands: Vec<String>,
    /// What Servo refuses by itself in every mode, one kind of command each.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub always_refused: Vec<String>,
    /// Whether the sandbox also holds the file rules while a command runs.
    /// Without it they are checked only where a command names a path.
    pub files_enforced: bool,
    /// Local ports the owner allowed for this session or for this project.
    #[serde(default, skip_serializing_if = "LocalPortGrants::is_empty")]
    pub local_ports: LocalPortGrants,
    /// The sites that a browser may open for the model, and those that it may not.
    #[serde(default, skip_serializing_if = "SiteGrants::is_empty")]
    pub sites: SiteGrants,
    /// The model that reviews commands in `auto`, whichever mode the session is in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewer: Option<ReviewerReport>,
}

/// Local ports the owner allowed jobs to listen on.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct LocalPortGrants {
    /// Ports allowed for this session, in the order they were given.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub session: Vec<u16>,
    /// Ports allowed for this project, from `grants.json`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub project: Vec<u16>,
}

impl LocalPortGrants {
    /// The grants for one session and one project.
    #[must_use]
    pub fn new(session: Vec<u16>, project: Vec<u16>) -> Self {
        Self { session, project }
    }

    /// Whether nothing is allowed for this session or project.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.session.is_empty() && self.project.is_empty()
    }
}

/// The sites that the owner settled for the browser of an app.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SiteGrants {
    /// Allowed for this session, in the order they were given.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub session: Vec<String>,
    /// Allowed for this project, from `grants.json`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub project: Vec<String>,
    /// What the config allows and denies.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub config: Vec<SiteRule>,
}

impl SiteGrants {
    #[must_use]
    pub fn new(session: Vec<String>, project: Vec<String>, config: Vec<SiteRule>) -> Self {
        Self {
            session,
            project,
            config,
        }
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.session.is_empty() && self.project.is_empty() && self.config.is_empty()
    }
}

/// What the config says of a site.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SiteRule {
    /// Such as `example.com`, `*.example.com`, or `localhost:3000`.
    pub site: String,
    pub is_allowed: bool,
}

impl SiteRule {
    #[must_use]
    pub fn new(site: impl Into<String>, is_allowed: bool) -> Self {
        Self {
            site: site.into(),
            is_allowed,
        }
    }
}

/// The model that reviews commands, and what it goes by.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReviewerReport {
    /// As `provider/model`.
    pub model: String,
    /// The setting that chose it, such as `model.permissions`.
    pub chosen_by: String,
    /// Why it cannot be used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    pub context: ReviewContext,
    /// The probability from which a decision model's answer counts as a yes, written
    /// as a number. Absent for an ordinary model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flag_above: Option<String>,
    /// The config sets that number. Otherwise it is an estimate that nobody measured.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub flag_above_set: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow: Vec<PolicyEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flag: Vec<PolicyEntry>,
    /// The last reviews, newest last.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reviews: Vec<ReviewedLine>,
}

/// One entry of the policy a reviewer goes by, in the owner's words.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PolicyEntry {
    pub text: String,
    /// The file that holds it, or `-c`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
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
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReviewedLine {
    pub line: String,
    pub result: ReviewResult,
    /// Why it was flagged, or what went wrong.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub answers: Vec<ReviewAnswer>,
    /// When it was made, in milliseconds since 1970. Absent when that is not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_unix_ms: Option<u64>,
    /// The glob an entry for its command would have. Absent for a line of several
    /// commands, and for one that no glob names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested: Option<String>,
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
            at_unix_ms: None,
            suggested: None,
        }
    }

    with_fields!(
        with_at_unix_ms => at_unix_ms: Option<u64>,
        with_suggested => suggested: Option<String>,
    );
}

/// What a session would make of a line, which it is told without running it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PermissionCheck {
    /// The strictest of its parts.
    pub verdict: PermissionVerdict,
    /// The mode is `auto`, and the reviewer would decide.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reviewed: bool,
    /// Why the line cannot be read, when it would be asked about for that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unreadable: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<PermissionCheckPart>,
}

impl PermissionCheck {
    #[must_use]
    pub fn new(verdict: PermissionVerdict, parts: Vec<PermissionCheckPart>) -> Self {
        Self {
            verdict,
            reviewed: false,
            unreadable: None,
            parts,
        }
    }

    with_fields!(
        with_reviewed => reviewed: bool,
        with_unreadable => unreadable: Option<String>,
    );
}

/// How a glob stands to one item of a permission question.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct GlobCheck {
    /// Whether the item would run without a question once the glob is allowed. A glob that
    /// does not cover it can still be remembered, for other commands.
    pub covers: bool,
    /// Why it is not a glob that an answer takes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

impl GlobCheck {
    #[must_use]
    pub fn new(covers: bool) -> Self {
        Self {
            covers,
            problem: None,
        }
    }

    /// A glob that no answer takes.
    #[must_use]
    pub fn invalid(problem: impl Into<String>) -> Self {
        Self {
            covers: false,
            problem: Some(problem.into()),
        }
    }
}

/// One command of a line, or one file it names.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PermissionCheckPart {
    /// The command's words, with `...` for one known only when it runs. For a file, its
    /// absolute path.
    pub text: String,
    /// How a file is used. Absent for a command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access: Option<PermissionAccess>,
    pub verdict: PermissionVerdict,
    /// What decided it. An entry with no source is something the owner allowed for the
    /// session. Absent for a command that runs because it only reads, or only touches
    /// the session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<PermissionCause>,
}

impl PermissionCheckPart {
    #[must_use]
    pub fn new(
        text: impl Into<String>,
        access: Option<PermissionAccess>,
        verdict: PermissionVerdict,
        cause: Option<PermissionCause>,
    ) -> Self {
        Self {
            text: text.into(),
            access,
            verdict,
            cause,
        }
    }
}

#[cfg(test)]
mod tests;
