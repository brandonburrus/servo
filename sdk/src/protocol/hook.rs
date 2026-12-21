//! Where in a session a plugin's hook, or a configured handler, can be asked to
//! act.
//!
//! The names are wire values: `plugin.error`, `hook.completed`, and configured
//! handler payloads all spell the point as one of these, so renaming a variant
//! breaks stored logs and configured handlers.

use serde::{Deserialize, Serialize};

/// The points a session offers a plugin a hook at.
///
/// The order is the order a session reaches them in: session boundaries first
/// and last, turn and tool points inside a turn, and the operation points where
/// the operation happens. `SessionStart` and `SessionEnd` happen once per
/// session; every other point happens when its operation does, which can be once
/// per session, once per turn, or once per call.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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
    /// A headless session is starting without a person to ask.
    Headless,
    /// Instructions were loaded for the model.
    InstructionsLoaded,
    /// A turn ended, however it ended.
    TurnEnd,
    /// A running turn was interrupted.
    Interrupt,
    /// A compaction is about to summarize the transcript.
    PreCompaction,
    /// A compaction committed.
    PostCompaction,
    /// An approval request is about to be offered.
    PermissionRequest,
    /// A worktree is about to be created.
    WorktreeCreate,
    /// A worktree is about to be removed.
    WorktreeRemove,
    /// A model switch is about to commit.
    PreModelSwitch,
    /// A model switch committed.
    PostModelSwitch,
    /// An MCP server asked for elicitation.
    McpElicitation,
    /// An MCP elicitation was resolved.
    McpElicitationResult,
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
            Self::Headless => "headless",
            Self::InstructionsLoaded => "instructions_loaded",
            Self::TurnEnd => "turn_end",
            Self::Interrupt => "interrupt",
            Self::PreCompaction => "pre_compaction",
            Self::PostCompaction => "post_compaction",
            Self::PermissionRequest => "permission_request",
            Self::WorktreeCreate => "worktree_create",
            Self::WorktreeRemove => "worktree_remove",
            Self::PreModelSwitch => "pre_model_switch",
            Self::PostModelSwitch => "post_model_switch",
            Self::McpElicitation => "mcp_elicitation",
            Self::McpElicitationResult => "mcp_elicitation_result",
        }
    }
}

impl std::fmt::Display for HookPoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The wire names are part of the log, so they are pinned rather than spelled
    /// where they are used.
    #[test]
    fn the_point_names_are_pinned() {
        let names: Vec<&str> = [
            HookPoint::SessionStart,
            HookPoint::SessionEnd,
            HookPoint::TurnStart,
            HookPoint::UserMessage,
            HookPoint::ModelRequest,
            HookPoint::ModelResponse,
            HookPoint::ToolBefore,
            HookPoint::ToolAfter,
            HookPoint::Headless,
            HookPoint::InstructionsLoaded,
            HookPoint::TurnEnd,
            HookPoint::Interrupt,
            HookPoint::PreCompaction,
            HookPoint::PostCompaction,
            HookPoint::PermissionRequest,
            HookPoint::WorktreeCreate,
            HookPoint::WorktreeRemove,
            HookPoint::PreModelSwitch,
            HookPoint::PostModelSwitch,
            HookPoint::McpElicitation,
            HookPoint::McpElicitationResult,
        ]
        .iter()
        .map(|point| point.as_str())
        .collect();
        assert_eq!(
            names,
            [
                "session_start",
                "session_end",
                "turn_start",
                "user_message",
                "model_request",
                "model_response",
                "tool_before",
                "tool_after",
                "headless",
                "instructions_loaded",
                "turn_end",
                "interrupt",
                "pre_compaction",
                "post_compaction",
                "permission_request",
                "worktree_create",
                "worktree_remove",
                "pre_model_switch",
                "post_model_switch",
                "mcp_elicitation",
                "mcp_elicitation_result",
            ]
        );
        assert_eq!(
            serde_json::to_value(HookPoint::ToolBefore).unwrap(),
            serde_json::json!("tool_before")
        );
    }
}
