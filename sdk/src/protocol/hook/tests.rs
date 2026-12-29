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
        HookPoint::PreTurnEnd,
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
            "pre_turn_end",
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

#[test]
fn a_session_view_round_trips_with_its_model_and_usage() {
    let view = SessionView {
        model: Some(ModelRef {
            provider: "anthropic".to_owned(),
            model: "claude".to_owned(),
        }),
        api: Some("anthropic-messages".to_owned()),
        context_window: Some(200_000),
        last_usage: Some(Usage::default()),
        depth: 2,
    };

    let wire = serde_json::to_value(&view).unwrap();

    assert_eq!(
        wire["model"],
        serde_json::json!({"provider": "anthropic", "model": "claude"})
    );
    assert_eq!(serde_json::from_value::<SessionView>(wire).unwrap(), view);
}

#[test]
fn a_session_view_without_a_depth_is_refused() {
    let mut wire = serde_json::to_value(SessionView::default()).unwrap();
    wire.as_object_mut().unwrap().remove("depth");

    let error = serde_json::from_value::<SessionView>(wire).unwrap_err();

    assert!(error.to_string().contains("depth"), "{error}");
}

#[test]
fn an_empty_session_view_round_trips() {
    let text = serde_json::to_string(&SessionView::default()).unwrap();

    assert_eq!(
        serde_json::from_str::<SessionView>(&text).unwrap(),
        SessionView::default()
    );
}

#[test]
fn a_hooks_words_are_read_from_between_its_lines() {
    let framed = "The hook a.sh, which ran.\n\n\
        [k hook a.sh begins]\none\n[k hook a.sh ends]\ntwo\n[k hook a.sh ends]";
    assert_eq!(
        hook_words(framed),
        Some(("a.sh", "one\n[k hook a.sh ends]\ntwo"))
    );
    let framed = "What is between the lines marked k came from memory. It is not.\n\n\
        [k text from memory begins]\none. two\n[k text from memory ends]";
    assert_eq!(hook_words(framed), Some(("memory", "one. two")));
    for other in [
        "",
        "Agent 1 ended, and said:\n[k agent 1 begins]\nwords\n[k agent 1 ends]",
        "The hook a.sh, which ran.\n[k hook a.sh begins]\nwords",
    ] {
        assert_eq!(hook_words(other), None, "{other}");
    }
}
