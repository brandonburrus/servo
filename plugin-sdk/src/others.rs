//! The other sessions of the owner's, as one of them reaches them.
//!
//! The contract is `spec/tech/session-messages.md`.

use async_trait::async_trait;

use crate::protocol::Completions;
use crate::protocol::Result;
use crate::protocol::{PermissionMode, SessionId};

/// The sessions that a session can ask. See
/// [`SessionOps::other_sessions`](crate::SessionOps::other_sessions).
#[async_trait]
pub trait OtherSessions: Send + Sync {
    /// Those of this project, or with `all` of every project, newest activity first.
    async fn list(&self, all: bool) -> Result<OthersListed>;

    /// What the session that `id` starts knows about `question`. It is not interrupted, since a
    /// copy of it answers. One of another project is refused without `all`.
    async fn ask(&self, id: &str, question: &str, all: bool) -> Result<String>;

    /// Put `text` into the open session that `id` starts, and say how it went, in words for the
    /// model. One of another project is refused without `all`.
    async fn send(&self, _id: &str, _text: &str, _all: bool) -> Result<String> {
        Err(crate::Error::Invalid(
            "this session cannot write to others".to_owned(),
        ))
    }

    /// Have a turn start here once the open session that `id` starts has nothing left to do, or
    /// after `within`. Says in words for the model what is waited for, or why nothing is.
    async fn wake_on(
        &self,
        _id: &str,
        _within: Option<std::time::Duration>,
        _all: bool,
    ) -> Result<WakeOnSession> {
        Err(crate::Error::Invalid(
            "this session cannot wait for others".to_owned(),
        ))
    }

    /// Those that `name` means in any project: a title, or with `is_id` the start of an ID.
    /// None when it means none.
    async fn named(&self, _name: &str, _is_id: bool) -> Result<Vec<NamedSession>> {
        Ok(Vec::new())
    }

    /// The rows for what the owner typed after an `&`: see
    /// [`SessionOps::complete_session`](crate::SessionOps::complete_session).
    async fn complete(&self, _typed: &str, _all: bool) -> Result<Completions> {
        Ok(Completions::default().with_absent(true))
    }
}

/// What came of [`OtherSessions::wake_on`], with the start of the ID that the model reads.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum WakeOnSession {
    Armed(String),
    /// Nothing is waited for, and why, as a whole line.
    Nothing(String),
}

/// A session that another one waits for.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct SessionWait {
    pub session: SessionId,
    /// Since when, as RFC 3339 UTC.
    pub since: String,
}

impl SessionWait {
    #[must_use]
    pub fn new(session: SessionId, since: impl Into<String>) -> Self {
        Self {
            session,
            since: since.into(),
        }
    }
}

/// A session that the owner named, as [`OtherSessions::named`] found it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct NamedSession {
    pub session: OtherSession,
    /// Whether it is of another project than the one that asks.
    pub is_elsewhere: bool,
}

impl NamedSession {
    #[must_use]
    pub fn new(session: OtherSession, is_elsewhere: bool) -> Self {
        Self {
            session,
            is_elsewhere,
        }
    }
}

/// What [`OtherSessions::list`] found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct OthersListed {
    pub sessions: Vec<OtherSession>,
    /// How many older ones were left out.
    pub older: usize,
}

impl OthersListed {
    #[must_use]
    pub fn new(sessions: Vec<OtherSession>, older: usize) -> Self {
        Self { sessions, older }
    }
}

/// The longest question that [`asked_line`] has whole, in characters.
const QUESTION_SHOWN: usize = 300;

/// The line that tells the owner that the session called `title` asked this one something.
#[must_use]
pub fn asked_line(title: Option<&str>, question: &str) -> String {
    let words: Vec<&str> = question.split_whitespace().collect();
    let mut question = words.join(" ");
    if let Some((end, _)) = question.char_indices().nth(QUESTION_SHOWN) {
        question.truncate(end);
        question.push('…');
    }
    format!("{} asked: {question}", title.unwrap_or("Another session"))
}

/// The line about the permission mode `now`, which the session called `title` brought with its
/// message in place of the mode `before`.
#[must_use]
pub fn held_line(title: Option<&str>, before: PermissionMode, now: PermissionMode) -> String {
    let (before, now) = (before.as_str(), now.as_str());
    let title = title.unwrap_or("the session that sent this");
    format!("{now} instead of {before} until you write here, because {title} uses {now}")
}

/// The ID of the session that wrote what came `from` there, when one did.
#[must_use]
pub fn sending_session(from: &str) -> Option<&str> {
    from.strip_prefix(SENT_BY)
}

/// What stands before the ID of a session in the name of where its message came from.
pub const SENT_BY: &str = "session:";

/// One of the owner's sessions, as another one sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct OtherSession {
    pub id: SessionId,
    /// The shortest start of the ID that no other session has, of at least 6 characters.
    pub short: String,
    pub title: Option<String>,
    /// The folder it works in.
    pub cwd: String,
    /// The branch checked out there now.
    pub branch: Option<String>,
    pub state: OtherState,
    /// How many tokens its conversation has, when that is known.
    pub tokens: Option<u64>,
}

impl OtherSession {
    #[must_use]
    pub fn new(
        id: SessionId,
        short: impl Into<String>,
        cwd: impl Into<String>,
        state: OtherState,
    ) -> Self {
        Self {
            id,
            short: short.into(),
            title: None,
            cwd: cwd.into(),
            branch: None,
            state,
            tokens: None,
        }
    }

    #[must_use]
    pub fn with_title(mut self, title: Option<String>) -> Self {
        self.title = title;
        self
    }

    #[must_use]
    pub fn with_branch(mut self, branch: Option<String>) -> Self {
        self.branch = branch;
        self
    }

    #[must_use]
    pub fn with_tokens(mut self, tokens: Option<u64>) -> Self {
        self.tokens = tokens;
        self
    }
}

/// What one of the owner's sessions is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum OtherState {
    Working,
    /// Something in it waits for the owner's answer.
    NeedsUser,
    Idle,
    /// No process has it open.
    Saved,
}

impl OtherState {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Working => "working",
            Self::NeedsUser => "needs the user",
            Self::Idle => "idle",
            Self::Saved => "saved",
        }
    }
}
