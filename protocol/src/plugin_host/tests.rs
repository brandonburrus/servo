use std::fmt::Debug;

use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::*;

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
            METHOD_SESSION_WARN,
            METHOD_UI_WARN,
            METHOD_UI_SUBMIT,
            METHOD_UI_ASK,
            METHOD_UI_PICK,
        ],
        ["session.warn", "ui.warn", "ui.submit", "ui.ask", "ui.pick",]
    );
}

#[test]
fn a_warning_names_its_session() {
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
fn each_result_has_its_wire_shape() {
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
