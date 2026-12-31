//! What changed in the session's files, for a screen that shows it.
//!
//! A plugin that can compare two states of the files contributes a [`ChangeSource`], and
//! a surface reads it through the session
//! ([`SessionDriver::changes`](crate::SessionDriver::changes)). Nothing here changes a
//! file. [`git`] has the comparison itself, for a source that keeps its states in a git
//! repository.

pub mod git;

use std::path::PathBuf;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::Result;
use crate::protocol::TurnId;
use crate::session::SessionOps;

/// The longest file whose lines are shown, in bytes.
pub const MOST_BYTES: u64 = 1024 * 1024;

/// The most changed lines of one file that are shown.
pub const MOST_LINES: u64 = 20_000;

/// How many unchanged lines come before and after each change when nobody asks for another
/// number.
pub const AROUND: u32 = 3;

/// Two states of the files that can be compared.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ChangeView {
    /// From when the last turn started until it ended, or until now while it runs.
    Turn,
    /// The same for one turn, whatever started since. A source keeps it for the last few
    /// turns only, and offers it in no list.
    OneTurn { turn_id: TurnId },
    /// From before the session's first turn until now.
    Session,
    /// From the last commit until now, new files included.
    Uncommitted,
    /// From where this branch left the default branch until now.
    Branch,
    /// What an agent did in the worktree it has of its own.
    Agent {
        /// As the session names it, which is [`AgentInfo::id`](crate::AgentInfo::id).
        id: String,
    },
}

impl ChangeView {
    /// The view of what agent `id` did in its own worktree.
    #[must_use]
    pub fn agent(id: impl Into<String>) -> Self {
        Self::Agent { id: id.into() }
    }
}

/// How a file differs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ChangeStatus {
    Added,
    Modified,
    Deleted,
    /// It has another name, and may have other lines too.
    Renamed,
}

/// How many lines a file gained and lost.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct LineCounts {
    pub added: u64,
    pub removed: u64,
}

impl std::iter::Sum for LineCounts {
    fn sum<I: Iterator<Item = Self>>(counts: I) -> Self {
        counts.fold(Self::default(), |sum, counts| {
            Self::new(
                sum.added.saturating_add(counts.added),
                sum.removed.saturating_add(counts.removed),
            )
        })
    }
}

impl LineCounts {
    #[must_use]
    pub fn new(added: u64, removed: u64) -> Self {
        Self { added, removed }
    }
}

/// What a file was changed by, as far as the session recorded it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ChangeCause {
    /// What the command was for, in the model's words. Empty for a change that no command
    /// of the session made.
    pub label: String,
    /// When it was recorded, in milliseconds since the Unix epoch.
    pub at_ms: u64,
    /// The call that made it. Absent for a change that no command of the session made.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call: Option<String>,
}

impl ChangeCause {
    #[must_use]
    pub fn new(label: impl Into<String>, at_ms: u64, call: Option<String>) -> Self {
        Self {
            label: label.into(),
            at_ms,
            call,
        }
    }
}

/// One file that differs.
///
/// Names that are not valid text have a replacement character where they are not.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ChangedFile {
    /// Where it is, from the top of the checkout, or where it was when it is deleted.
    pub path: String,
    /// Where it was, when it has another name now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renamed_from: Option<String>,
    pub status: ChangeStatus,
    /// Absent for a file that has no lines to count: a binary one, or a filtered one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub counts: Option<LineCounts>,
    /// Its size in bytes before and after, where there is such a file and its size is
    /// known.
    pub sizes: (Option<u64>, Option<u64>),
    /// What the source reads its content by, before and after. Only the source knows what
    /// they mean.
    pub content: (Option<String>, Option<String>),
    /// Whether a git filter stands between the file and what git keeps of it, as for a
    /// file in Git LFS. The filter is a program and is not run, so the two sides do not
    /// compare.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub filtered: bool,
    /// What changed it during the session, oldest first. Empty when nothing did. Absent
    /// when nothing recorded it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub causes: Option<Vec<ChangeCause>>,
}

impl ChangedFile {
    #[must_use]
    pub fn new(path: impl Into<String>, status: ChangeStatus) -> Self {
        Self {
            path: path.into(),
            renamed_from: None,
            status,
            counts: None,
            sizes: (None, None),
            content: (None, None),
            filtered: false,
            causes: None,
        }
    }

    /// The same file, with the lines it gained and lost.
    #[must_use]
    pub fn with_counts(mut self, added: u64, removed: u64) -> Self {
        self.counts = Some(LineCounts::new(added, removed));
        self
    }

    /// The same file, with its size before and after.
    #[must_use]
    pub fn with_sizes(mut self, before: Option<u64>, after: Option<u64>) -> Self {
        self.sizes = (before, after);
        self
    }

    /// The same file, with what changed it during the session.
    #[must_use]
    pub fn with_causes(mut self, causes: Vec<ChangeCause>) -> Self {
        self.causes = Some(causes);
        self
    }
}

/// Every file that differs in one view, as it was when the source looked.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ChangeSet {
    pub view: ChangeView,
    /// What is compared, in one sentence for the person.
    pub about: String,
    /// The folder that the paths of the files start from, where the newer side of each can
    /// be opened. Absent when there is none, as for an agent whose worktree is gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<PathBuf>,
    /// In the order of their paths.
    pub files: Vec<ChangedFile>,
    /// What else the person has to know to read them, such as a turn whose end was not
    /// seen.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

impl ChangeSet {
    #[must_use]
    pub fn new(view: ChangeView, about: impl Into<String>, files: Vec<ChangedFile>) -> Self {
        Self {
            view,
            about: about.into(),
            root: None,
            files,
            notes: Vec::new(),
        }
    }

    /// The same set, with the folder that its files are in.
    #[must_use]
    pub fn with_root(mut self, root: Option<PathBuf>) -> Self {
        self.root = root;
        self
    }

    /// The same set, with one more thing to know about it.
    #[must_use]
    pub fn with_note(mut self, note: impl Into<String>) -> Self {
        self.notes.push(note.into());
        self
    }

    /// The set with `file` alone in it, which is all a source needs to read that file.
    #[must_use]
    pub fn only(&self, file: usize) -> Option<Self> {
        let file = self.files.get(file)?.clone();
        Some(Self {
            files: vec![file],
            notes: Vec::new(),
            ..self.clone()
        })
    }
}

/// Which side of a comparison a line is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum LineSide {
    /// Both, as context.
    Both,
    /// Only the older one: the line is gone.
    Before,
    /// Only the newer one: the line is new.
    After,
}

/// One line of a comparison.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct DiffLine {
    pub side: LineSide,
    /// Without its line break, and otherwise as it is in the file.
    pub text: String,
    /// Whether the file ends here without a line break.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unended: bool,
}

impl DiffLine {
    #[must_use]
    pub fn new(side: LineSide, text: impl Into<String>) -> Self {
        Self {
            side,
            text: text.into(),
            unended: false,
        }
    }
}

/// Lines that changed close to each other, with a few that did not around them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Hunk {
    /// The number of its first line in the older file, counted from one.
    pub before: u64,
    /// The number of its first line in the newer file.
    pub after: u64,
    /// The line the change is under, such as the head of a function. Empty when there is
    /// none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub under: String,
    pub lines: Vec<DiffLine>,
}

impl Hunk {
    #[must_use]
    pub fn new(before: u64, after: u64, under: impl Into<String>, lines: Vec<DiffLine>) -> Self {
        Self {
            before,
            after,
            under: under.into(),
            lines,
        }
    }
}

/// How one file differs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum FileDiff {
    /// By these lines. None when only its name or its permissions changed.
    Hunks { hunks: Vec<Hunk> },
    /// It has no lines to compare.
    Binary,
    /// Its [filter](ChangedFile::filtered) is not run.
    Filtered,
    /// It is longer than [`MOST_BYTES`], or more than [`MOST_LINES`] of it changed.
    TooLarge,
}

/// Something that can compare states of a session's files.
///
/// Every method is asked for one session, which can be in another checkout than the one
/// the plugin was registered in.
#[async_trait]
pub trait ChangeSource: Send + Sync {
    /// The source's name inside its plugin, such as `turns`.
    fn id(&self) -> &str;

    /// The views it can give of this session now, without [`ChangeView::Agent`]. Empty
    /// outside what it knows how to compare.
    async fn views(&self, session: &dyn SessionOps) -> Vec<ChangeView>;

    /// Whether it answers for `view`. An agent's is asked for by its id and is in no list.
    async fn has(&self, session: &dyn SessionOps, view: &ChangeView) -> bool {
        self.views(session).await.contains(view)
    }

    /// The files that differ in `view` now.
    ///
    /// # Errors
    ///
    /// The view cannot be given. The error says why, for the person to read.
    async fn files(&self, session: &dyn SessionOps, view: &ChangeView) -> Result<ChangeSet>;

    /// How the file at index `file` of `set` differs, as it was when the set was made, with
    /// up to `around` unchanged lines before and after each change.
    ///
    /// The set may come back from another process with [that file alone](ChangeSet::only)
    /// in it, so what it says is checked before it is used.
    ///
    /// # Errors
    ///
    /// The file's content cannot be read any more.
    async fn hunks(
        &self,
        session: &dyn SessionOps,
        set: &ChangeSet,
        file: usize,
        around: u32,
    ) -> Result<FileDiff>;

    /// What changed each of `paths` during the session, for a source that records it.
    ///
    /// `None` when it does not. Otherwise one entry for each path, empty for one that
    /// nothing changed, and `None` for one that it cannot tell about.
    async fn causes(
        &self,
        session: &dyn SessionOps,
        paths: &[String],
    ) -> Option<Vec<Option<Vec<ChangeCause>>>> {
        let _ = (session, paths);
        None
    }
}
