//! The cheap index entry for a stored session: `meta.json`, and one line of
//! `session ls --json`.
//!
//! A session directory answers "what is in here" from this file alone, without
//! reading the event log. The log stays the source of truth: anything wrong or
//! missing here is rebuilt from it.

use serde::{Deserialize, Serialize};

use crate::protocol::SessionId;

/// Where a session stands, as far as its last turn says.
///
/// This is a convenience for a listing, not a lock: a process that dies mid-turn
/// leaves `active` behind, and opening the session is what corrects it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SessionStatus {
    /// A turn is in flight.
    Active,
    /// The last turn finished.
    Idle,
    /// The last turn was interrupted.
    Interrupted,
    /// The last turn ended in a model or store failure.
    Error,
}

/// One session, as `meta.json` records it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SessionMeta {
    pub id: SessionId,
    /// The directory the session was started in; `session resume` with no id
    /// picks the newest session a person started with this cwd.
    pub cwd: String,
    /// The first line of the first user message, shortened for a listing. Absent
    /// until the session has been given something to do.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// RFC 3339 UTC with millisecond precision, like every timestamp servo writes.
    pub created_at: String,
    pub updated_at: String,
    pub model: String,
    pub provider: String,
    /// The encoder serving `provider`.
    pub api: String,
    /// Set for a session a plugin spawned under another one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<SessionId>,
    /// How many spawns separate a session a plugin started from one a person did:
    /// `0` for a session someone started, `1` for its children, and so on. This is
    /// what a spawn's `max_depth` is checked against, so a resumed child cannot
    /// start deeper than the process it runs in would allow. Absent in a meta
    /// written before child sessions existed, and read as `0`.
    #[serde(default)]
    pub depth: u8,
    /// Set for a session copied from another one at a finished turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forked_from: Option<ForkedFrom>,
    pub status: SessionStatus,
    pub servo_version: String,
    /// Where it was started. Absent for a session from before this was recorded, and for an
    /// agent's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<SessionSource>,
    /// Whether it is a chat, which belongs to no project. One that was moved is none.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub chat: bool,
    /// The session whose `/handoff` wrote the first message of this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handed_off_from: Option<SessionId>,
}

impl SessionMeta {
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: SessionId,
        cwd: String,
        title: Option<String>,
        created_at: String,
        updated_at: String,
        model: String,
        provider: String,
        api: String,
        parent_id: Option<SessionId>,
        depth: u8,
        forked_from: Option<ForkedFrom>,
        status: SessionStatus,
        servo_version: String,
    ) -> Self {
        Self {
            id,
            cwd,
            title,
            created_at,
            updated_at,
            model,
            provider,
            api,
            parent_id,
            depth,
            forked_from,
            status,
            servo_version,
            source: None,
            chat: false,
            handed_off_from: None,
        }
    }

    #[must_use]
    pub fn as_chat(mut self, chat: bool) -> Self {
        self.chat = chat;
        self
    }

    #[must_use]
    pub fn with_handed_off_from(mut self, from: Option<SessionId>) -> Self {
        self.handed_off_from = from;
        self
    }

    #[must_use]
    pub fn with_source(mut self, source: Option<SessionSource>) -> Self {
        self.source = source;
        self
    }
}

/// Where a session was started.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SessionSource {
    /// An app, over `servo rpc`.
    App,
    Terminal,
    /// `servo run`.
    Run,
    Automation,
    /// One that this version does not know.
    #[serde(other)]
    Unknown,
}

/// Where a fork was cut from: the session it copied and the turn it ends on.
///
/// The fork holds its own copy of everything before the cut, so this is lineage
/// to show a person, not a reference a resume follows: a fork whose source is
/// gone still resumes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ForkedFrom {
    /// The session the fork was copied from.
    pub session_id: SessionId,
    /// The turn the fork ends on, counted from 1 in the source's log.
    pub turn: u32,
    /// The `seq` of the last record copied from the source.
    pub seq: u64,
    /// The session the whole line of forks began with, when the source is a fork too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first: Option<SessionId>,
    /// Where the fork works and what its files started as. Absent for a fork made
    /// before Servo recorded it, and for an agent that began as a copy of its parent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<ForkWorkspace>,
}

/// What became of the changes of a fork, for the log of that fork.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum ForkTake {
    /// They were brought into the files the fork was made from, as `fork.taken` says.
    Taken {
        snapshot: String,
        to: String,
        files: Vec<String>,
    },
    /// The take of `snapshot` was reversed, as `fork.untaken` says.
    Untaken { snapshot: String },
}

impl ForkedFrom {
    #[must_use]
    pub fn new(session_id: SessionId, turn: u32, seq: u64) -> Self {
        Self {
            session_id,
            turn,
            seq,
            first: None,
            workspace: None,
        }
    }

    with_fields!(
        with_first => first: Option<SessionId>,
        with_workspace => workspace: Option<ForkWorkspace>,
    );

    /// The session that the conversation began in, which its forks share a provider's
    /// prompt cache with.
    #[must_use]
    pub fn began_in(&self) -> &SessionId {
        self.first.as_ref().unwrap_or(&self.session_id)
    }
}

/// Which files a fork started with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum ForkedFiles {
    /// A copy of its source's as the turn it was forked at left them.
    Turn,
    /// A copy of its source's as they were when the fork was made.
    Now,
    /// None of its own: it works in its source's folder.
    Here,
}

/// Where a fork works, and what its files started as.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ForkWorkspace {
    /// The folder its source worked in, absolute.
    pub source: String,
    /// The root of the git worktree that was made for it, absolute. The session itself
    /// can work in a folder below it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<String>,
    /// The branch of that worktree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The commit that branch started at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<String>,
    /// The source's `HEAD`, when `start` is a commit Servo made of the changes that were not
    /// committed there. Absent when the branch started at `HEAD`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// Which files it started with.
    pub files: ForkedFiles,
    /// The files that git ignores and that were copied all the same, or the folders they are
    /// in when they are many.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub included: Vec<String>,
}

impl ForkWorkspace {
    /// A fork that works in `source`, the folder of the session it was copied from.
    #[must_use]
    pub fn here(source: impl Into<String>) -> Self {
        Self {
            source: source.into(),
            worktree: None,
            branch: None,
            start: None,
            base: None,
            files: ForkedFiles::Here,
            included: Vec::new(),
        }
    }

    /// A fork with a worktree of its own, on `branch`, which starts at the commit
    /// `start` with `files`.
    #[must_use]
    pub fn own(
        source: impl Into<String>,
        worktree: impl Into<String>,
        branch: impl Into<String>,
        start: impl Into<String>,
        files: ForkedFiles,
    ) -> Self {
        Self {
            source: source.into(),
            worktree: Some(worktree.into()),
            branch: Some(branch.into()),
            start: Some(start.into()),
            base: None,
            files,
            included: Vec::new(),
        }
    }

    with_fields!(
        with_base => base: Option<String>,
        with_included => included: Vec<String>,
    );
}

/// How deep children may go by default: a session, its child, and that child's
/// child. The bound exists so a plugin that spawns on every turn cannot fork the
/// process into a tree.
pub const DEFAULT_MAX_DEPTH: u8 = 2;

/// Which of the session's commands a child may see.
///
/// The filter applies to both the index line in the prompt and the `PATH` shim, so
/// a child cannot run a command it was not told about. A name the session does not
/// host is ignored rather than an error: a filter is a wish, and the session it is
/// handed to is the one that knows what it hosts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CommandFilter {
    /// Every command the session hosts.
    #[default]
    All,
    /// Only the named ones.
    Only(Vec<String>),
    /// Every one but the named.
    Except(Vec<String>),
    /// The ones a pattern names, where `*` stands for any run of characters. A
    /// pattern that starts with `!` takes names away, whatever the others allow.
    Globs(Vec<String>),
}

impl CommandFilter {
    /// Whether a command by this name is visible to the child.
    #[must_use]
    pub fn allows(&self, name: &str) -> bool {
        match self {
            Self::All => true,
            Self::Only(only) => only.iter().any(|allowed| allowed == name),
            Self::Except(except) => !except.iter().any(|denied| denied == name),
            Self::Globs(globs) => {
                let named = |negated: bool| {
                    globs
                        .iter()
                        .filter_map(move |glob| match glob.strip_prefix('!') {
                            Some(rest) => negated.then_some(rest),
                            None => (!negated).then_some(glob.as_str()),
                        })
                        .any(|glob| glob_matches(glob, name))
                };
                named(false) && !named(true)
            }
        }
    }
}

/// Whether `glob`, where `*` stands for any run of characters, is the whole of `name`.
fn glob_matches(glob: &str, name: &str) -> bool {
    let Some((head, rest)) = glob.split_once('*') else {
        return glob == name;
    };
    let Some(mut name) = name.strip_prefix(head) else {
        return false;
    };
    let mut pieces: Vec<&str> = rest.split('*').collect();
    let tail = pieces.pop().unwrap_or_default();
    for piece in pieces {
        // The earliest match leaves the most for the pieces after it.
        let Some(at) = name.find(piece) else {
            return false;
        };
        name = &name[at + piece.len()..];
    }
    name.ends_with(tail)
}

/// Which of the configured model roles a child asks, when its spec names no model.
///
/// A role is the config's own: `model.summarizer` is the model for summarizing,
/// and falls back to the default role when the config does not set one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ModelRole {
    /// The model the spawning session asks.
    #[default]
    Default,
    /// The `model.summarizer` role.
    Summarizer,
}

impl ModelRole {
    /// The name the config and the log spell the role with.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Summarizer => "summarizer",
        }
    }
}
