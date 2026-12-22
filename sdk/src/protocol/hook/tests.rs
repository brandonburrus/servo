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
