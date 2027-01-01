//! Deleted, found, and counted sessions.

use serde::{Deserialize, Serialize};

use crate::{Estimated, SessionId, Usage};

/// What a session is written down as.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ExportFormat {
    /// The conversation, for reading.
    #[default]
    Markdown,
    /// The session's log, one event on each line.
    Json,
}

/// Something that is still there once a session is deleted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Stays {
    /// What it is and why it stays, such as "Its worktree, with uncommitted work".
    pub what: String,
    /// Where it is, when it is a folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
}

impl Stays {
    #[must_use]
    pub fn new(what: impl Into<String>) -> Self {
        Self {
            what: what.into(),
            place: None,
        }
    }

    with_fields!(
        with_place => place: Option<String>,
    );
}

/// What goes with a session that is deleted, for the person to agree to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Deletion {
    pub id: SessionId,
    /// What a listing calls it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// How many messages the person and the model wrote in it, without its agents.
    pub messages: usize,
    /// How many agents go with it.
    pub agents: usize,
    /// What it takes on disk with its agents.
    pub bytes: u64,
    /// When it or an agent of it was last used, as RFC 3339 UTC.
    pub last_used: String,
    /// Whether the person keeps it.
    pub kept: bool,
    /// Whether the only copy of some uncommitted work goes with it, or may.
    pub only_copy: bool,
    pub stays: Vec<Stays>,
}

impl Deletion {
    #[must_use]
    pub fn new(id: SessionId, last_used: impl Into<String>) -> Self {
        Self {
            id,
            title: None,
            messages: 0,
            agents: 0,
            bytes: 0,
            last_used: last_used.into(),
            kept: false,
            only_copy: false,
            stays: Vec::new(),
        }
    }

    with_fields!(
        with_title => title: Option<String>,
        with_messages => messages: usize,
        with_agents => agents: usize,
        with_bytes => bytes: u64,
        with_kept => kept: bool,
        with_only_copy => only_copy: bool,
        with_stays => stays: Vec<Stays>,
    );
}

/// A session that is deleted.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Deleted {
    /// What could not be removed, and is tried again at the next start.
    pub left: Vec<String>,
    /// What stays for good, though it was to go: a hook blocked its removal.
    pub kept: Vec<Kept>,
}

impl Deleted {
    #[must_use]
    pub fn new(left: Vec<String>) -> Self {
        Self {
            left,
            kept: Vec::new(),
        }
    }

    with_fields!(
        with_kept => kept: Vec<Kept>,
    );
}

/// A worktree of a deleted session that a `worktree_remove` hook kept.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Kept {
    /// Where the worktree is.
    pub place: String,
    /// Why the hook blocked its removal.
    pub reason: String,
}

impl Kept {
    #[must_use]
    pub fn new(place: impl Into<String>, reason: impl Into<String>) -> Self {
        Self {
            place: place.into(),
            reason: reason.into(),
        }
    }
}

/// What a line that was found is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum FoundKind {
    /// The title of the session.
    Title,
    /// What the owner typed, or the task an agent was given.
    Prompt,
    /// What the model said.
    Reply,
    /// A command, or its description.
    Command,
}

/// A line of a session that matches.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FoundLine {
    /// The session that it was said in, which is an agent's when an agent said it.
    pub session: SessionId,
    /// The number of its event in the log of `session`. It is 0 for a title.
    pub seq: u64,
    /// When it was said, as RFC 3339 UTC.
    pub at: String,
    pub kind: FoundKind,
    /// The words around the match, on one line. They hold no secret that is known, and
    /// nothing a terminal would act on.
    pub text: String,
}

impl FoundLine {
    #[must_use]
    pub fn new(
        session: SessionId,
        seq: u64,
        at: impl Into<String>,
        kind: FoundKind,
        text: impl Into<String>,
    ) -> Self {
        Self {
            session,
            seq,
            at: at.into(),
            kind,
            text: text.into(),
        }
    }
}

/// A stored session that could not be read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Skipped {
    pub id: SessionId,
    pub why: String,
}

impl Skipped {
    #[must_use]
    pub fn new(id: SessionId, why: impl Into<String>) -> Self {
        Self {
            id,
            why: why.into(),
        }
    }
}

/// What was used of one model on one day.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct UsageRow {
    /// A day of UTC, as `YYYY-MM-DD`.
    pub day: String,
    /// As `provider/model`.
    pub model: String,
    /// The turns that asked it for something that day.
    pub turns: u64,
    /// How many requests were sent. A permission review is none, though what it used counts.
    pub requests: u64,
    pub usage: Usage,
    /// What that cost, in trillionths of a US dollar
    /// ([`COST_UNITS_PER_USD`](crate::COST_UNITS_PER_USD)). Absent when the model has no
    /// known price.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<u64>,
    /// What of all this is an estimate.
    pub estimated: Estimated,
}

impl UsageRow {
    /// A row with nothing counted yet.
    #[must_use]
    pub fn new(day: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            day: day.into(),
            model: model.into(),
            turns: 0,
            requests: 0,
            usage: Usage::default(),
            cost: None,
            estimated: Estimated::default(),
        }
    }

    with_fields!(
        with_turns => turns: u64,
        with_requests => requests: u64,
        with_usage => usage: Usage,
        with_cost => cost: Option<u64>,
        with_estimated => estimated: Estimated,
    );
}

/// What sessions used, their agents included.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct UsageReport {
    /// How many sessions were read.
    pub sessions: usize,
    /// How many deleted sessions are counted beside them, from what was kept of each.
    pub deleted: usize,
    /// By day, the earliest first, and then by model.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rows: Vec<UsageRow>,
    /// The sessions whose log could not be read, which count for nothing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unread: Vec<Skipped>,
    /// How many sessions were left out because their folder is gone, so that nobody can tell
    /// which project they are of.
    pub unplaced: usize,
}

impl UsageReport {
    #[must_use]
    pub fn new(sessions: usize, rows: Vec<UsageRow>) -> Self {
        Self {
            sessions,
            rows,
            ..Self::default()
        }
    }

    with_fields!(
        with_deleted => deleted: usize,
        with_unread => unread: Vec<Skipped>,
        with_unplaced => unplaced: usize,
    );
}
