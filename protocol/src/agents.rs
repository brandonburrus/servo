//! What is known about the agents of a session.

use serde::{Deserialize, Serialize};

use crate::{AgentState, ProgramInfo, ReasoningEffort, RunOfWorkflow, SessionId, SpendLimits};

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
