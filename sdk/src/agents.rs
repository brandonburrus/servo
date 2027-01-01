//! The agents a session started, as the plugin that starts them and the surface that
//! shows them see one.
//!
//! An agent is a child session the background service holds. Where
//! [`spawn`](crate::SessionOps::spawn) waits for a child's first turn,
//! [`start_child`](crate::SessionOps::start_child) returns at once, the agent works
//! beside the session that started it, and its answer reaches that session by
//! itself. A [`ChildHandle`] is how it is followed, redirected, and stopped
//! meanwhile.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::assignment::Assignment;
use crate::protocol::{AgentState, Event, ProgramInfo, RunOfWorkflow, SessionId, SpendLimits};
use crate::session::{EventStream, HistoryPage, Viewed, WatchFrom, Watched};
use crate::{ReasoningEffort, Result};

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

/// What an agent is and how far it has come.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AgentInfo {
    /// How the asking session names it: `3`, or `3.1` for an agent agent 3 started.
    pub id: String,
    /// The short name listings show.
    pub label: String,
    pub state: AgentState,
    /// Why it failed, was limited, or was stopped, when there is a reason to give.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// What it was last told to do.
    pub task: String,
    /// The definition it was started from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub definition: Option<String>,
    /// Its session, once it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
    /// How far below the top session it is.
    pub depth: u8,
    /// Its model, as `provider/model`, once it has a session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The effort it was started with, when one was named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<ReasoningEffort>,
    /// Model requests, by it and everything below it.
    pub requests: u64,
    /// Input and output tokens, by it and everything below it.
    pub tokens: u64,
    /// Millionths of a US dollar, by it and everything below it. Absent when a
    /// model it asked has no known price.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_micros: Option<u64>,
    /// Its own limits.
    #[serde(default, skip_serializing_if = "SpendLimits::is_empty")]
    pub limits: SpendLimits,
    /// When it was started, in milliseconds since the Unix epoch.
    pub started_at_ms: u64,
    /// When it last ended, in milliseconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at_ms: Option<u64>,
    /// What it is doing now, in a few words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<String>,
    /// Whether it was started without write access to the project.
    pub read_only: bool,
    /// Whether the sandbox holds it to that. Always `true` unless `read_only`.
    pub enforced: bool,
    /// The branch its worktree is on, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The program that it is, in place of a session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<ProgramInfo>,
    /// The run of a workflow that it does a step of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow: Option<RunOfWorkflow>,
    /// That step, as `Test#3`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
}

impl AgentInfo {
    /// The agent `id`, called `label` and told `task`, in `state`.
    #[must_use]
    pub fn new(
        id: impl Into<String>,
        label: impl Into<String>,
        task: impl Into<String>,
        state: AgentState,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            state,
            reason: None,
            task: task.into(),
            definition: None,
            session_id: None,
            depth: 1,
            model: None,
            effort: None,
            requests: 0,
            tokens: 0,
            cost_micros: None,
            limits: SpendLimits::default(),
            started_at_ms: 0,
            ended_at_ms: None,
            activity: None,
            read_only: false,
            enforced: true,
            branch: None,
            program: None,
            workflow: None,
            step: None,
        }
    }

    with_fields!(
        with_reason => reason: Option<String>,
        with_definition => definition: Option<String>,
        with_session_id => session_id: Option<SessionId>,
        with_depth => depth: u8,
        with_model => model: Option<String>,
        with_effort => effort: Option<ReasoningEffort>,
        with_requests => requests: u64,
        with_tokens => tokens: u64,
        with_cost_micros => cost_micros: Option<u64>,
        with_limits => limits: SpendLimits,
        with_started_at_ms => started_at_ms: u64,
        with_ended_at_ms => ended_at_ms: Option<u64>,
        with_activity => activity: Option<String>,
        with_read_only => read_only: bool,
        with_enforced => enforced: bool,
        with_branch => branch: Option<String>,
        with_program => program: Option<ProgramInfo>,
        with_workflow => workflow: Option<RunOfWorkflow>,
        with_step => step: Option<String>,
    );
}

/// How many agents of a tree are working and how many wait for a slot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AgentLoad {
    /// Agents that have started and not ended, across the whole tree.
    pub running: usize,
    /// Agents waiting for a slot.
    pub queued: usize,
}

impl AgentLoad {
    #[must_use]
    pub fn new(running: usize, queued: usize) -> Self {
        Self { running, queued }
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

/// What a message to an agent did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum AgentSent {
    /// It was waiting for a slot, and the message joined its task.
    Queued,
    /// It is working, and reads the message before its next model request.
    Delivered,
    /// It had ended, and works again.
    Continued,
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
