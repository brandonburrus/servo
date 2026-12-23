use std::fmt::Debug;

use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::*;
use crate::protocol::{ContextOp, ModelRef};

/// Asserts that `value` is written as `wire` and read back unchanged.
fn shaped<T: Serialize + DeserializeOwned + PartialEq + Debug>(value: &T, wire: Value) {
    assert_eq!(serde_json::to_value(value).unwrap(), wire);
    assert_eq!(&serde_json::from_value::<T>(wire).unwrap(), value);
}

fn session() -> SessionId {
    SessionId::new("sess_1")
}

#[test]
fn the_method_names_are_pinned() {
    assert_eq!(
        [
            METHOD_SESSION_CONTEXT,
            METHOD_SESSION_CONTEXT_TEXT,
            METHOD_SESSION_EDIT_CONTEXT,
            METHOD_SESSION_WARN,
            METHOD_UI_WARN,
            METHOD_UI_SUBMIT,
            METHOD_UI_ASK,
            METHOD_UI_PICK,
            METHOD_HOOK_CALL,
        ],
        [
            "session.context",
            "session.context_text",
            "session.edit_context",
            "session.warn",
            "ui.warn",
            "ui.submit",
            "ui.ask",
            "ui.pick",
            "hook.call",
        ]
    );
}

#[test]
fn session_operations_name_their_session_and_arguments() {
    shaped(
        &SessionContextParams::new(session()),
        json!({"session_id": "sess_1"}),
    );
    shaped(
        &ContextTextParams::new(session(), vec![MsgId::new("m1")]),
        json!({"session_id": "sess_1", "msg_ids": ["m1"]}),
    );
    shaped(
        &EditContextParams::new(
            session(),
            ContextEdit::new(ContextOp::Drop, vec![MsgId::new("m1")], None),
        ),
        json!({"session_id": "sess_1", "edit": {"op": "drop", "msg_ids": ["m1"]}}),
    );
    shaped(
        &WarnParams::new(session(), "careful", "check the config"),
        json!({"session_id": "sess_1", "message": "careful", "hint": "check the config"}),
    );
}

#[test]
fn surface_operations_name_their_session_and_arguments() {
    shaped(
        &SubmitParams::new(session(), "go on"),
        json!({"session_id": "sess_1", "text": "go on"}),
    );
    shaped(
        &AskParams::new(session(), "which?"),
        json!({"session_id": "sess_1", "question": "which?"}),
    );
    shaped(
        &PickParams::new(session(), "Model", vec![PickItem::new("Opus")]),
        json!({
            "session_id": "sess_1",
            "title": "Model",
            "items": [{"label": "Opus", "detail": null, "trailing": null}],
        }),
    );
}

#[test]
fn a_hook_call_carries_the_point_the_event_and_the_session_view() {
    let view = SessionView {
        model: Some(ModelRef {
            provider: "anthropic".to_owned(),
            model: "claude".to_owned(),
        }),
        ..SessionView::default()
    };

    shaped(
        &HookCallParams::new(
            session(),
            HookPoint::ToolBefore,
            json!({"command": "ls"}),
            view,
        ),
        json!({
            "session_id": "sess_1",
            "point": "tool_before",
            "event": {"command": "ls"},
            "view": {
                "model": {"provider": "anthropic", "model": "claude"},
                "api": null,
                "context_window": null,
                "last_usage": null,
                "depth": 0,
            },
        }),
    );
}

#[test]
fn each_result_has_its_wire_shape() {
    let context = serde_json::to_value(ContextInfo::default()).unwrap();
    shaped(
        &ContextResult::new(ContextInfo::default()),
        json!({ "context": context }),
    );
    shaped(
        &ContextTextResult::new("what was said"),
        json!({"text": "what was said"}),
    );
    shaped(&AskResult::new("yes"), json!({"answer": "yes"}));
    shaped(&PickResult::new(Some(2)), json!({"index": 2}));
    shaped(&EmptyResult::new(), json!({}));
}

#[test]
fn params_without_a_session_are_refused() {
    let wire = json!({"message": "careful", "hint": "check the config"});

    let error = serde_json::from_value::<WarnParams>(wire).unwrap_err();

    assert!(error.to_string().contains("session_id"), "{error}");
}

#[test]
fn a_hook_point_this_host_does_not_know_is_refused() {
    let wire =
        json!({"session_id": "sess_1", "point": "tool_during", "event": {}, "view": {"depth": 0}});

    let error = serde_json::from_value::<HookCallParams>(wire).unwrap_err();

    assert!(error.to_string().contains("tool_during"), "{error}");
}

#[test]
fn a_picker_backed_out_of_has_no_index() {
    shaped(&PickResult::new(None), json!({}));
}

#[test]
fn a_pick_over_no_rows_round_trips() {
    shaped(
        &PickParams::new(session(), "", Vec::new()),
        json!({"session_id": "sess_1", "title": "", "items": []}),
    );
}
