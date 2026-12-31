//! What an app does with stored sessions beside opening them: find, name, keep, archive,
//! delete, export, and fork them.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::SessionRow;
use crate::library::{Deletion, ExportFormat, FoundLine, Skipped};
use crate::manager::{ForkFiles, ForkStart};
use crate::protocol::{ForkedFiles, ReasoningEffort, SessionId};

/// Look for sessions by what was said in them. Another search ends this one, so an app can ask
/// at each key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SearchSessions {
    /// The words that a message has to hold, all of them, in any order and in any case.
    /// Quotes keep words together.
    pub text: String,
    /// Only the sessions of the project that this folder is in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<PathBuf>,
    /// Only what was said on this day of UTC or later, as `YYYY-MM-DD`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
    /// How many sessions to find at most, which is 50 when it is left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

impl SearchSessions {
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            project: None,
            since: None,
            limit: None,
        }
    }

    with_fields!(
        with_project => project: Option<PathBuf>,
        with_since => since: Option<String>,
        with_limit => limit: Option<usize>,
    );
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FoundSessions {
    /// The last used first.
    pub sessions: Vec<FoundRow>,
    /// The sessions that could not be read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<Skipped>,
    /// Whether another search ended it, so that there can be more.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cut: bool,
}

impl FoundSessions {
    #[must_use]
    pub fn new(sessions: Vec<FoundRow>) -> Self {
        Self {
            sessions,
            ..Self::default()
        }
    }

    with_fields!(
        with_skipped => skipped: Vec<Skipped>,
        with_cut => cut: bool,
    );
}

/// A session in which something matches.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FoundRow {
    pub session: SessionRow,
    /// The title when that matches, then the newest lines first, at most three.
    pub matches: Vec<FoundLine>,
    /// How many more lines match.
    pub more: usize,
}

impl FoundRow {
    #[must_use]
    pub fn new(session: SessionRow, matches: Vec<FoundLine>, more: usize) -> Self {
        Self {
            session,
            matches,
            more,
        }
    }
}

/// Give a session a name, also while it runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct RenameSession {
    pub id: SessionId,
    pub name: String,
}

impl RenameSession {
    #[must_use]
    pub fn new(id: SessionId, name: impl Into<String>) -> Self {
        Self {
            id,
            name: name.into(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SessionRenamed {
    /// The name as it is kept.
    pub title: String,
}

impl SessionRenamed {
    #[must_use]
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
        }
    }
}

/// Whether a session was not already as it was to be.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SessionMarked {
    /// Left out by a Servo that did not say it yet, whose word is that it was done.
    #[serde(default = "done")]
    pub changed: bool,
}

impl SessionMarked {
    #[must_use]
    pub fn new(changed: bool) -> Self {
        Self { changed }
    }
}

fn done() -> bool {
    true
}

/// Remember that the owner has seen what the work in a session came to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SeeSession {
    pub id: SessionId,
}

impl SeeSession {
    #[must_use]
    pub fn new(id: SessionId) -> Self {
        Self { id }
    }
}

/// Keep the files of a session and its agents from every cleanup, or stop that.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct KeepSession {
    pub id: SessionId,
    pub kept: bool,
}

impl KeepSession {
    #[must_use]
    pub fn new(id: SessionId, kept: bool) -> Self {
        Self { id, kept }
    }
}

/// Pin a session, or stop that. It only says that lists show it first: what keeps its files is
/// [`KeepSession`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PinSession {
    pub id: SessionId,
    pub pinned: bool,
}

impl PinSession {
    #[must_use]
    pub fn new(id: SessionId, pinned: bool) -> Self {
        Self { id, pinned }
    }
}

/// Say that a session was started from a pull request, which is then its own. Only the app knows
/// that, and the session has to be stored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct StartFromPull {
    pub id: SessionId,
    /// The branch of the pull request.
    pub branch: String,
}

impl StartFromPull {
    #[must_use]
    pub fn new(id: SessionId, branch: String) -> Self {
        Self { id, branch }
    }
}

/// Read what a card about a session says beyond its row. It starts no host and does not mark
/// the session as seen.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadCard {
    pub id: SessionId,
}

impl ReadCard {
    #[must_use]
    pub fn new(id: SessionId) -> Self {
        Self { id }
    }
}

/// What a card about a session says beyond its row. What is not known is left out.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SessionCard {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<CardText>,
    /// As `provider/model`.
    pub model: String,
    /// Left out for the model's own default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<ReasoningEffort>,
    /// How full its context is, in percent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<u8>,
    /// What the session and its agents cost, in trillionths of a US dollar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<u64>,
    /// How its files differ from when it began. Only a session that runs knows that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changes: Option<CardChanges>,
    /// How many of its background jobs run.
    pub jobs: u32,
}

impl SessionCard {
    #[must_use]
    pub fn new(model: impl Into<String>) -> Self {
        Self {
            text: None,
            model: model.into(),
            effort: None,
            context: None,
            cost: None,
            changes: None,
            jobs: 0,
        }
    }

    with_fields!(
        with_text => text: Option<CardText>,
        with_effort => effort: Option<ReasoningEffort>,
        with_context => context: Option<u8>,
        with_cost => cost: Option<u64>,
        with_changes => changes: Option<CardChanges>,
        with_jobs => jobs: u32,
    );
}

/// The start of the last thing said in a session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CardText {
    pub from: CardFrom,
    /// As it was written, which for the agent is Markdown.
    pub text: String,
}

impl CardText {
    #[must_use]
    pub fn new(from: CardFrom, text: impl Into<String>) -> Self {
        Self {
            from,
            text: text.into(),
        }
    }
}

/// Who said it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CardFrom {
    User,
    Assistant,
}

/// How much the files of a session differ.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CardChanges {
    pub files: usize,
    pub added: u64,
    pub removed: u64,
}

impl CardChanges {
    #[must_use]
    pub fn new(files: usize, added: u64, removed: u64) -> Self {
        Self {
            files,
            added,
            removed,
        }
    }
}

/// Archive a session with its agents, or bring it back. One that runs cannot be archived, and
/// going on in one brings it back.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ArchiveSession {
    pub id: SessionId,
    pub archived: bool,
}

impl ArchiveSession {
    #[must_use]
    pub fn new(id: SessionId, archived: bool) -> Self {
        Self { id, archived }
    }
}

/// Ask what deleting a session with its agents would remove, and what stays. It changes
/// nothing. One that runs cannot be deleted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadDeletion {
    pub id: SessionId,
}

impl ReadDeletion {
    #[must_use]
    pub fn new(id: SessionId) -> Self {
        Self { id }
    }
}

/// Delete a session for good, as the person agreed to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct DeleteSession {
    /// What the person was shown, as it was given. When something else would go now, nothing
    /// is deleted.
    pub agreed: Deletion,
}

impl DeleteSession {
    #[must_use]
    pub fn new(agreed: Deletion) -> Self {
        Self { agreed }
    }
}

/// Write a session down in a new file that only the owner can read. Secrets that Servo knows
/// are taken out. Others can still be in it, which the app has to say.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ExportSession {
    pub id: SessionId,
    #[serde(default)]
    pub format: ExportFormat,
    /// Whether Markdown has what the model thought. The log always has it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub thinking: bool,
    /// The file, which must not exist. One that is not absolute is in the exports of Servo's
    /// home. Left out, it is named after the title, there too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub out: Option<PathBuf>,
}

impl ExportSession {
    #[must_use]
    pub fn new(id: SessionId, format: ExportFormat) -> Self {
        Self {
            id,
            format,
            thinking: false,
            out: None,
        }
    }

    with_fields!(
        with_thinking => thinking: bool,
        with_out => out: Option<PathBuf>,
    );
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SessionExported {
    pub path: PathBuf,
    pub bytes: u64,
}

impl SessionExported {
    #[must_use]
    pub fn new(path: PathBuf, bytes: u64) -> Self {
        Self { path, bytes }
    }
}

/// Copy a session up to a turn that finished into a new one, with a worktree of its own where
/// there can be one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ForkSession {
    pub id: SessionId,
    /// The turn it ends on, counted from 1. Left out, it is the latest that finished.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<u32>,
    /// Which files it starts with, once the person has chosen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<ForkFiles>,
    /// Work in the same folder, and make no worktree.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub here: bool,
}

impl ForkSession {
    #[must_use]
    pub fn new(id: SessionId) -> Self {
        Self {
            id,
            turn: None,
            files: None,
            here: false,
        }
    }

    with_fields!(
        with_turn => turn: Option<u32>,
        with_files => files: Option<ForkFiles>,
        with_here => here: bool,
    );
}

/// What came of asking for a fork.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ForkAnswer {
    Made(NewFork),
    /// Nothing was made. The files are not those of that turn, so the person chooses, and the
    /// app asks again with `files`.
    Choose(ForkStart),
}

/// A session that was made by forking another.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct NewFork {
    pub id: SessionId,
    /// The turn that it ends on.
    pub turn: u32,
    /// The root of its worktree, unless it works in the folder of its source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub files: ForkedFiles,
    /// What the person should know, such as why it has no worktree.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

impl NewFork {
    #[must_use]
    pub fn new(id: SessionId, turn: u32, files: ForkedFiles) -> Self {
        Self {
            id,
            turn,
            worktree: None,
            branch: None,
            files,
            notes: Vec::new(),
        }
    }

    with_fields!(
        with_worktree => worktree: Option<PathBuf>,
        with_branch => branch: Option<String>,
        with_notes => notes: Vec<String>,
    );
}

/// Ask what is new in a fork that has a worktree of its own.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadForkChanges {
    pub id: SessionId,
}

impl ReadForkChanges {
    #[must_use]
    pub fn new(id: SessionId) -> Self {
        Self { id }
    }
}

/// Read how one of the files of a fork differs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadForkFile {
    pub id: SessionId,
    /// What the changes were `seen` as. When they are others now, it is refused.
    pub seen: String,
    /// The `path` of the file, as the changes have it.
    pub path: String,
}

impl ReadForkFile {
    #[must_use]
    pub fn new(id: SessionId, seen: impl Into<String>, path: impl Into<String>) -> Self {
        Self {
            id,
            seen: seen.into(),
            path: path.into(),
        }
    }
}

/// Bring what is new in a fork into the files of the checkout it was forked from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct TakeFork {
    pub id: SessionId,
    /// What the person was shown it as. When it is something else now, nothing is taken.
    pub seen: String,
}

impl TakeFork {
    #[must_use]
    pub fn new(id: SessionId, seen: impl Into<String>) -> Self {
        Self {
            id,
            seen: seen.into(),
        }
    }
}

/// Put back what was last taken from a fork.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct UntakeFork {
    pub id: SessionId,
}

impl UntakeFork {
    #[must_use]
    pub fn new(id: SessionId) -> Self {
        Self { id }
    }
}

/// The files that were taken from a fork, or put back.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ForkTaken {
    /// The branch of the fork.
    pub branch: String,
    /// The checkout they are in, or were.
    pub to: String,
    pub files: Vec<String>,
    /// What else the person should know, such as what was left out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

impl ForkTaken {
    #[must_use]
    pub fn new(branch: impl Into<String>, to: impl Into<String>, files: Vec<String>) -> Self {
        Self {
            branch: branch.into(),
            to: to.into(),
            files,
            notes: Vec::new(),
        }
    }

    with_fields!(with_notes => notes: Vec<String>);
}
