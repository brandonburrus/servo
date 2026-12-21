//! Where in the loop a plugin's hook can be asked to act.
//!
//! The names are wire values: a `plugin.error` records the point that faulted as
//! one of these, so renaming a variant breaks stored logs.

use serde::{Deserialize, Serialize};

/// The eight points a session offers a plugin a hook at.
///
/// The order is the order the loop reaches them in within one turn, which is what
/// makes it useful in a log. `SessionStart` and `SessionEnd` happen once; every
/// other point happens once per turn, or once per tool call.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum HookPoint {
    /// Before the session's first turn.
    SessionStart,
    /// After the last one, however the session ended.
    SessionEnd,
    /// The turn's record is open and its user message is about to be committed.
    TurnStart,
    /// The input about to be committed as the turn's `user.message`.
    UserMessage,
    /// The request about to be encoded and sent.
    ModelRequest,
    /// The reply that came back, before its tool calls run.
    ModelResponse,
    /// A `bash` call that is about to run.
    ToolBefore,
    /// The output of a `bash` call that ran.
    ToolAfter,
}

impl HookPoint {
    /// The wire name, as the log spells it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SessionStart => "session_start",
            Self::SessionEnd => "session_end",
            Self::TurnStart => "turn_start",
            Self::UserMessage => "user_message",
            Self::ModelRequest => "model_request",
            Self::ModelResponse => "model_response",
            Self::ToolBefore => "tool_before",
            Self::ToolAfter => "tool_after",
        }
    }
}

impl std::fmt::Display for HookPoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests;
