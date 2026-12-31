//! Every session there is, for a surface that lets a person choose among them: the ones that
//! run, each in a process of its own, and the stored ones.

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use futures::stream::BoxStream;
use serde::{Deserialize, Serialize};

use crate::attention::AttentionKind;
use crate::manager::Listing;
use crate::protocol::{SessionId, SessionMeta, Usage};
use crate::session::{HistoryPage, SessionHandle};
use crate::{Estimated, Input, NewSession, Result};

/// What a running session does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RunningState {
    /// Something waits for the owner's answer.
    NeedsYou,
    Working,
    /// It is open and has nothing to do.
    Idle,
}

/// How the work in a session ended while no surface showed it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Ended {
    /// When, as RFC 3339 UTC.
    pub at: String,
    /// [`AttentionKind::Finished`] or [`AttentionKind::Error`].
    pub kind: AttentionKind,
    /// The first words of the last reply, or what went wrong. It holds no secret and
    /// nothing a terminal would act on, and is empty when nothing was said.
    pub line: String,
}

impl Ended {
    #[must_use]
    pub fn new(at: impl Into<String>, kind: AttentionKind, line: impl Into<String>) -> Self {
        Self {
            at: at.into(),
            kind,
            line: line.into(),
        }
    }
}

/// A session that runs in a process of its own.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct RunningSession {
    pub id: SessionId,
    pub title: Option<String>,
    /// The folder it works in, as it is: clean it before you draw it.
    pub cwd: PathBuf,
    pub state: RunningState,
    /// Since when it is in `state`, as RFC 3339 UTC.
    pub since: String,
    /// What it asks, does, or said last. It holds no secret.
    pub line: Option<String>,
    /// How many of its agents are at work.
    pub agents: u32,
    /// How many surfaces show it.
    pub surfaces: u32,
    /// What its work came to, until the owner has seen that.
    pub ended: Option<Ended>,
}

impl RunningSession {
    /// The session `id`, which works in `cwd` and is in `state` since `since`.
    #[must_use]
    pub fn new(
        id: SessionId,
        cwd: impl Into<PathBuf>,
        state: RunningState,
        since: impl Into<String>,
    ) -> Self {
        Self {
            id,
            title: None,
            cwd: cwd.into(),
            state,
            since: since.into(),
            line: None,
            agents: 0,
            surfaces: 0,
            ended: None,
        }
    }

    with_fields!(
        with_title => title: Option<String>,
        with_line => line: Option<String>,
        with_agents => agents: u32,
        with_surfaces => surfaces: u32,
        with_ended => ended: Option<Ended>,
    );
}

/// Every stored session, those that run included.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct StoredList {
    /// The sessions, newest activity first, and what could not be read.
    pub listing: Listing,
    /// What the work in some of them came to that the owner has not seen, for at most seven
    /// days.
    pub ended: Vec<(SessionId, Ended)>,
    /// The ones that are archived, which are out of sight until someone looks for them.
    pub archived: Vec<SessionId>,
    /// The ones whose files the owner keeps from every cleanup.
    pub kept: Vec<SessionId>,
    /// The project that each is part of, for sessions of another machine, where a surface
    /// cannot look itself.
    pub roots: Option<BTreeMap<SessionId, PathBuf>>,
}

impl StoredList {
    /// The sessions of `listing`, with nothing in them that is still to be seen, and none
    /// archived or kept.
    #[must_use]
    pub fn new(listing: Listing) -> Self {
        Self {
            listing,
            ..Self::default()
        }
    }

    with_fields!(
        with_ended => ended: Vec<(SessionId, Ended)>,
        with_archived => archived: Vec<SessionId>,
        with_kept => kept: Vec<SessionId>,
        with_roots => roots: Option<BTreeMap<SessionId, PathBuf>>,
    );
}

/// A session as it is seen from another one.
#[derive(Clone)]
#[non_exhaustive]
pub enum Preview {
    /// It runs. What is sent and answered through this reaches it, but nobody counts as
    /// being there for it: it goes on, waits, and ends as if nobody looked. Only a time
    /// limit of `session.on_ask_detached` does not run out meanwhile. Drop it to stop
    /// looking.
    Running(Arc<dyn SessionHandle>),
    /// It does not run, and these are its last events.
    Stored(HistoryPage),
}

impl fmt::Debug for Preview {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Running(session) => f.debug_tuple("Running").field(&session.id()).finish(),
            Self::Stored(page) => f.debug_tuple("Stored").field(&page.events.len()).finish(),
        }
    }
}

/// What to look for in the sessions.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SessionQuery {
    /// The words that a message has to hold, all of them, in any order and in any case.
    /// Quotes keep words together.
    pub text: String,
    /// Only the sessions of the project that this folder is in.
    pub project: Option<PathBuf>,
    /// Only what was said on this day of UTC or later, as `YYYY-MM-DD`.
    pub since: Option<String>,
    /// How many sessions to find at most.
    pub limit: usize,
}

impl SessionQuery {
    /// Look for `text` in every project, for at most 50 sessions.
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            project: None,
            since: None,
            limit: 50,
        }
    }

    with_fields!(
        with_project => project: Option<PathBuf>,
        with_since => since: Option<String>,
        with_limit => limit: usize,
    );
}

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

/// How to write a session down, and where.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ExportRequest {
    pub format: ExportFormat,
    /// Whether Markdown has what the model thought. The log always has it.
    pub thinking: bool,
    /// The file to write. One that is not absolute is in the exports of this Servo home, and
    /// `None` names it after the title there. A file that exists is never written over.
    pub file: Option<PathBuf>,
}

impl ExportRequest {
    /// Markdown without thinking, in a file named after the title.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    with_fields!(
        with_format => format: ExportFormat,
        with_thinking => thinking: bool,
        with_file => file: Option<PathBuf>,
    );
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

/// A session in which something matches.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct FoundSession {
    pub meta: SessionMeta,
    /// The title when that matches, then the newest lines first.
    pub matches: Vec<FoundLine>,
    /// How many more lines match.
    pub more: usize,
    /// Whether it is archived.
    pub archived: bool,
}

impl FoundSession {
    #[must_use]
    pub fn new(meta: SessionMeta, matches: Vec<FoundLine>, more: usize) -> Self {
        Self {
            meta,
            matches,
            more,
            archived: false,
        }
    }

    with_fields!(
        with_archived => archived: bool,
    );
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

/// What a search comes upon.
#[expect(
    clippy::large_enum_variant,
    reason = "nearly every item is a found session, and each is handed over once"
)]
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum SearchItem {
    Found(FoundSession),
    Unread(Skipped),
}

/// What a search comes upon, as it does. Dropping it ends the search.
pub type SearchStream = BoxStream<'static, Result<SearchItem>>;

/// Whose use to add up.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct UsageQuery {
    /// Only the sessions of the project that this folder is in, and those of its worktrees.
    pub project: Option<PathBuf>,
}

impl UsageQuery {
    /// Add up every session.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    with_fields!(with_project => project: Option<PathBuf>);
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

/// How far the adding up is.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum UsageNews {
    /// This many sessions are read, of this many.
    Read { done: usize, of: usize },
    /// All of them are, which is the last there is to tell.
    Report(UsageReport),
}

/// How far the adding up is, and then what it came to. Dropping it ends the reading.
pub type UsageStream = BoxStream<'static, Result<UsageNews>>;

/// The sessions of this Servo home, whichever process has them.
#[async_trait]
pub trait SessionLibrary: Send + Sync + 'static {
    /// The sessions that run now. None of them is asked, so one that hangs holds nothing up,
    /// and this is quick enough to be asked every second.
    async fn running(&self) -> Result<Vec<RunningSession>>;
    /// The stored sessions of every project. It takes longer the more there are, so ask
    /// beside a loop, and again only when one has changed.
    async fn stored(&self) -> Result<StoredList>;
    /// Remember that the owner has seen the session as it is now. Opening one does this too.
    async fn mark_seen(&self, id: &SessionId) -> Result<()>;
    /// Give the session a name, also while it runs, and return the name as it is kept.
    async fn rename(&self, id: &SessionId, name: &str) -> Result<String>;
    /// Archive a session with its agents, or bring it back, and say whether that changed
    /// anything. One that runs cannot be archived, and going on in one brings it back.
    async fn archive(&self, id: &SessionId, archived: bool) -> Result<bool>;
    /// Write a session down in a file that only the owner can read, and return where it is.
    /// One that runs is written down as far as it has come. Secrets that Servo knows are
    /// taken out, and others can still be in it, which a surface has to say.
    async fn export(&self, id: &SessionId, request: ExportRequest) -> Result<PathBuf>;
    /// What deleting a session with its agents would remove and what stays. It changes
    /// nothing. One that runs cannot be deleted.
    async fn deletion(&self, id: &SessionId) -> Result<Deletion>;
    /// Delete what `deletion` is about, for good. Refused if the session has changed since
    /// the person saw it.
    async fn delete(&self, deletion: &Deletion) -> Result<Deleted>;
    /// End a session that runs. One that does not is left as it is.
    async fn stop(&self, id: &SessionId) -> Result<()>;
    /// Look at a session without opening it. A host that does not answer is an error, after
    /// some seconds.
    async fn preview(&self, id: &SessionId) -> Result<Preview>;
    /// Send a message to a session without opening it. One that does not run is started for
    /// it, so its project has to be settled first, as for one that is opened.
    async fn send(&self, id: &SessionId, input: Input) -> Result<()>;
    /// Look for sessions by what was said in them: this project's first, then the last used.
    /// Each comes as soon as it is found.
    async fn search(&self, query: SessionQuery) -> Result<SearchStream>;
    /// Add up what sessions used, day by day, from their logs. It takes longer the more there
    /// are. Fails when the plugin that keeps count is off.
    async fn usage(&self, query: UsageQuery) -> Result<UsageStream>;
    /// The messages of a session around its event `seq`, as they are stored, also while it
    /// runs. A long session has more before them, and can have more after them.
    async fn around(&self, id: &SessionId, seq: u64) -> Result<HistoryPage>;
    /// Start the session `new`, which names its folder, on `task` with nobody there, and return
    /// once it has begun. The project of that folder has to be settled first, as for one that is
    /// opened. It has the config of that folder, and nothing of the session that is open.
    async fn start(&self, new: NewSession, task: &str) -> Result<SessionId>;
}
