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
        ]
    );
    assert_eq!(
        serde_json::to_value(HookPoint::ToolBefore).unwrap(),
        serde_json::json!("tool_before")
    );
}
