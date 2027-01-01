//! What a session's log says about the agents it started.
//!
//! The parent's log is the only record of its agents: `agent.queued` when one is
//! started or continued, `child.spawned` once its session exists, `agent.ended` when
//! it stops working, and `agent.report` for the message that carried its answer. A
//! reader folds those in order, so nothing here repeats what the agent's own log says.

use serde::{Deserialize, Serialize};

use super::{SessionId, Sha256Hex, TurnId};

/// Where an agent is in its life.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum AgentState {
    /// Waiting for a slot.
    Queued,
    /// Working, or waiting on work of its own.
    Running,
    /// Its last turn completed and nothing below it is live or unread.
    Finished,
    /// A turn ended on an error, or it could not be started.
    Failed,
    /// A limit stopped it.
    Limited,
    /// Its parent or the owner stopped it.
    Stopped,
    /// Servo exited while it worked.
    Interrupted,
}

impl AgentState {
    /// The word a listing, a report, and the log spell the state with.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        crate::protocol::wire_name(&self)
    }

    /// Whether the agent still has work to do.
    #[must_use]
    pub fn is_live(self) -> bool {
        matches!(self, Self::Queued | Self::Running)
    }
}

impl std::fmt::Display for AgentState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One agent named by a message that carried its answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReportedAgent {
    /// The agent's id in the session that started it.
    pub id: String,
    /// Its session. Absent for an agent that failed before it had one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_id: Option<SessionId>,
    /// The turn that ended. Absent when none ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<TurnId>,
    /// The name of the workflow, when this is a run of one and not an agent. Then `id` is
    /// the number of the run among the session's jobs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow: Option<String>,
}

impl ReportedAgent {
    /// The agent `id`, whose `turn` in the session `child_id` ended.
    #[must_use]
    pub fn new(id: impl Into<String>, child_id: Option<SessionId>, turn: Option<TurnId>) -> Self {
        Self {
            id: id.into(),
            child_id,
            turn,
            workflow: None,
        }
    }

    /// The run `id` of the workflow `name`.
    #[must_use]
    pub fn run(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            child_id: None,
            turn: None,
            workflow: Some(name.into()),
        }
    }

    /// What it is, in the lines that mark its words in the message that carries them.
    #[must_use]
    pub fn word(&self) -> &'static str {
        match self.workflow {
            Some(_) => "workflow",
            None => "agent",
        }
    }
}

/// The run of a workflow that an agent was started for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct RunOfWorkflow {
    /// What the workflow is started by.
    pub name: String,
    /// Which run of the session it is, counted from 1.
    pub number: u32,
}

impl RunOfWorkflow {
    #[must_use]
    pub fn new(name: impl Into<String>, number: u32) -> Self {
        Self {
            name: name.into(),
            number,
        }
    }
}

/// The definition an agent was started from, as it read then.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AgentDefinition {
    pub name: String,
    /// The hash of the file's text.
    pub sha256: Sha256Hex,
}

impl AgentDefinition {
    #[must_use]
    pub fn new(name: impl Into<String>, sha256: Sha256Hex) -> Self {
        Self {
            name: name.into(),
            sha256,
        }
    }
}

/// The git worktree an agent works in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AgentWorktree {
    /// The checkout it was made from, as an absolute path to its root.
    pub source: String,
    /// The branch it is on. Servo removes a branch by this name and never by its
    /// shape, so one the owner made is left alone.
    pub branch: String,
    /// The commit its work starts after.
    pub start: String,
    /// The source's `HEAD`, when `start` is a commit Servo made of the changes the
    /// source had not committed. Absent when the agent started at `HEAD`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// Whether it belongs to a run of a plugin, whose agents and commands share it. None of
    /// them removes it when it ends.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shared: bool,
}

impl AgentWorktree {
    #[must_use]
    pub fn new(
        source: impl Into<String>,
        branch: impl Into<String>,
        start: impl Into<String>,
        base: Option<String>,
    ) -> Self {
        Self {
            source: source.into(),
            branch: branch.into(),
            start: start.into(),
            base,
            shared: false,
        }
    }

    /// Say whom it belongs to.
    #[must_use]
    pub fn with_shared(mut self, shared: bool) -> Self {
        self.shared = shared;
        self
    }
}

/// How much one session, with everything below it, may spend.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SpendLimits {
    /// Model requests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requests: Option<u64>,
    /// Input and output tokens together.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<u64>,
    /// Millionths of a US dollar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_micros: Option<u64>,
}

impl SpendLimits {
    /// Whether nothing is limited.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// These limits, with each one left out taken from `other`.
    #[must_use]
    pub fn or(self, other: Self) -> Self {
        Self {
            requests: self.requests.or(other.requests),
            tokens: self.tokens.or(other.tokens),
            cost_micros: self.cost_micros.or(other.cost_micros),
        }
    }

    /// Read the count limit written as the option `name`.
    ///
    /// # Errors
    ///
    /// Anything but a whole number of at least 1, in words for whoever typed it.
    pub fn parse_count(name: &str, value: &str) -> Result<u64, String> {
        value
            .parse()
            .ok()
            .filter(|count| *count >= 1)
            .ok_or_else(|| format!("{name} is {value}, which is not a whole number of at least 1"))
    }

    /// Read the cost limit written as the option `name` in US dollars, as the
    /// millionths it is kept in.
    ///
    /// # Errors
    ///
    /// Anything but an amount above 0, in words for whoever typed it.
    pub fn parse_cost(name: &str, value: &str) -> Result<u64, String> {
        value
            .parse()
            .ok()
            .and_then(Self::micros_from_usd)
            .ok_or_else(|| {
                format!("{name} is {value}, which is not an amount of US dollars above 0")
            })
    }

    /// US dollars as the millionths a limit is kept in, or `None` for what is not an
    /// amount above 0. Never 0: an amount too small to count still means that something
    /// may be spent.
    #[must_use]
    pub fn micros_from_usd(usd: f64) -> Option<u64> {
        // A float cast saturates, and nothing here is negative or NaN.
        (usd.is_finite() && usd > 0.0).then(|| ((usd * 1e6).round() as u64).max(1))
    }

    #[must_use]
    pub fn with_requests(mut self, requests: Option<u64>) -> Self {
        self.requests = requests;
        self
    }

    #[must_use]
    pub fn with_tokens(mut self, tokens: Option<u64>) -> Self {
        self.tokens = tokens;
        self
    }

    #[must_use]
    pub fn with_cost_micros(mut self, cost_micros: Option<u64>) -> Self {
        self.cost_micros = cost_micros;
        self
    }
}

#[cfg(test)]
mod tests;
