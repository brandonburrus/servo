//! The answers to a permission question, and what a session reports about its permissions.

use serde::{Deserialize, Serialize};
use std::ops::Range;

use crate::{
    PermissionAccess, PermissionCause, PermissionEntry, PermissionMode, PermissionPattern,
    PermissionVerdict, ReviewAnswer, ReviewContext, ReviewResult,
};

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
