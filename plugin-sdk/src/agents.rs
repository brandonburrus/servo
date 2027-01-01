//! The agents a session started, as the plugin that starts them and the surface that
//! shows them see one.
//!
//! An agent is a child session the background service holds. Where
//! [`spawn`](crate::SessionOps::spawn) waits for a child's first turn,
//! [`start_child`](crate::SessionOps::start_child) returns at once, the agent works
//! beside the session that started it, and its answer reaches that session by
//! itself. A [`ChildHandle`] is how it is followed, redirected, and stopped
//! meanwhile.

use crate::protocol::{AgentInfo, AgentSent};
use async_trait::async_trait;

use crate::Result;
use crate::assignment::Assignment;
use crate::protocol::Event;
use crate::protocol::HistoryPage;
use crate::session::{EventStream, Viewed, WatchFrom, Watched};

/// The folders whose `agents/` holds agent definitions, in precedence order: Servo's
/// own first, then the ones other tools keep them in. Trust in a project covers the
/// Markdown files directly in one, wherever in the project it is.
pub const AGENT_DEFINITION_PARENTS: [&str; 8] = [
    ".servo",
    ".agents",
    ".claude",
    ".gemini",
    ".opencode",
    ".github",
    ".copilot",
    ".cursor",
];

/// The folders of a project, and of the owner's home, whose `skills` are searched by default,
/// in order. The first is Servo's own, and the others belong to other harnesses, so a skill
/// written for one of them loads with no configuration.
///
/// A trust review looks these up by name, since a file system can open one under a name that
/// is not the listed one.
pub const SKILL_PARENTS: [&str; 9] = [
    ".servo", ".agents", ".claude", ".pi", ".codex", ".gemini", ".github", ".copilot", ".cursor",
];

/// How a list marks an agent that may not write to its project, and one that is only
/// asked not to.
#[must_use]
pub fn read_only_mark(read_only: bool, enforced: bool) -> Option<&'static str> {
    match (read_only, enforced) {
        (false, _) => None,
        (true, true) => Some("read-only"),
        (true, false) => Some("read-only (not enforced)"),
    }
}

/// How an agent's work ended, for the caller that waited for it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct AgentOutcome {
    pub info: AgentInfo,
    /// The last thing it said, when it said something.
    pub answer: Option<String>,
    /// Lines the host adds about the work, such as the command that takes a
    /// worktree's changes.
    pub notes: Vec<String>,
    /// The files it changed in its worktree. Commands named them, so they are shown as
    /// the agent's words are and not as the host's.
    pub files: Vec<String>,
}

impl AgentOutcome {
    #[must_use]
    pub fn new(info: AgentInfo, answer: Option<String>) -> Self {
        Self {
            info,
            answer,
            notes: Vec::new(),
            files: Vec::new(),
        }
    }

    with_fields!(
        with_notes => notes: Vec<String>,
        with_files => files: Vec<String>,
    );
}

/// One agent, as the session that asked for it can reach it.
///
/// The handle a command is given acts for the model, and the one a surface is given
/// acts for the owner: when the owner steps in, the session that started the agent
/// is told.
#[async_trait]
pub trait ChildHandle: Send + Sync {
    /// The agent as it stands.
    async fn info(&self) -> AgentInfo;

    /// What the host found while it started the agent and whoever started it should
    /// know, such as how many untracked files went into its worktree. Only the handle
    /// [`start_child`](crate::SessionOps::start_child) returned has them.
    fn start_notes(&self) -> Vec<String> {
        Vec::new()
    }

    /// Tell a working agent something, or continue one that has ended.
    ///
    /// Refused for an agent whose limit still holds, one that is open in another
    /// process, and one whose own parent has ended.
    async fn send(&self, message: &str) -> Result<AgentSent>;

    /// Say what an agent that has ended works for when it is sent a message next, and which
    /// hosted job its spending counts for. Without this it goes on for what it was started for,
    /// and after a restart for nobody.
    ///
    /// # Errors
    ///
    /// When it works, because that work is for somebody already.
    async fn assign(&self, _assignment: Assignment, _job: Option<String>) -> Result<()> {
        Err(crate::Error::Invalid(
            "this agent cannot be given other work".to_owned(),
        ))
    }

    /// Stop it and everything it started, and wait until they have. One that has
    /// ended is left as it is.
    async fn stop(&self) -> Result<AgentInfo>;

    /// Wait until it ends.
    ///
    /// The session that waits holds no slot meanwhile. The answer still reaches the
    /// session that started the agent as well.
    async fn wait(&self) -> Result<AgentOutcome>;

    /// Everything its session has committed, oldest first. Empty for an agent that
    /// has no session yet.
    async fn events(&self) -> Result<Vec<Event>>;

    /// Watch its events, as [`subscribe`](crate::SessionDriver::subscribe) does.
    /// Refused while it has no open session.
    async fn subscribe(&self, since: Option<u64>) -> Result<EventStream>;

    /// Its session at one moment, and everything that happens after it, as
    /// [`watch`](crate::SessionDriver::watch) gives them. Refused while it has no open
    /// session. The stream ends when the session closes.
    async fn watch(&self, _from: WatchFrom) -> Result<Watched> {
        Err(crate::Error::Invalid(
            "this agent cannot be watched".to_owned(),
        ))
    }

    /// The page of what its session committed that ends just before `before`, whether or
    /// not the session is open.
    async fn history(&self, _before: u64, _limit: usize) -> Result<HistoryPage> {
        Err(crate::Error::Invalid(
            "this agent's history cannot be read".to_owned(),
        ))
    }

    /// Its conversation as blocks, as [`SessionHandle::view`](crate::SessionHandle::view) gives
    /// it, whether or not its session is open. With no open session there are no changes.
    async fn view(&self, _limit: usize) -> Result<Viewed> {
        Err(crate::Error::Invalid(
            "this agent's conversation cannot be read as blocks".to_owned(),
        ))
    }

    /// What one of its commands printed, as
    /// [`read_output`](crate::SessionDriver::read_output) gives it, whether or not its session
    /// is open.
    async fn read_output(
        &self,
        _seq: u64,
        _offset: u64,
        _limit: Option<usize>,
    ) -> Result<crate::protocol::connection::OutputPart> {
        Err(crate::Error::Invalid(
            "this agent's saved output cannot be read".to_owned(),
        ))
    }
}
