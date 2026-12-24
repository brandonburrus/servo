use serde_json::json;

use super::*;
use crate::protocol::{CommittedPayload, EventPayload};

fn event(result: AnswerResult) -> Value {
    serde_json::to_value(CommittedPayload::RunResult { result }).expect("serializes")
}

fn read_back(result: &AnswerResult) -> EventPayload {
    serde_json::from_value(event(result.clone())).expect("reads")
}

#[test]
fn a_fitting_answer_is_its_value_alone() {
    let result = AnswerResult::fits(json!({"severity": "low"}));
    assert_eq!(
        event(result.clone()),
        json!({"type": "run.result", "valid": true, "value": {"severity": "low"}})
    );
    assert_eq!(read_back(&result), EventPayload::RunResult { result });
}

#[test]
fn a_misfit_is_its_reasons_and_what_was_said() {
    let errors = vec![AnswerError::new("/severity", "want string, but got number")];
    let result = AnswerResult::misfit(errors, "{\"severity\":1}");
    assert_eq!(
        event(result.clone()),
        json!({
            "type": "run.result",
            "valid": false,
            "errors": [{"path": "/severity", "message": "want string, but got number"}],
            "answer": "{\"severity\":1}",
        })
    );
    assert_eq!(read_back(&result), EventPayload::RunResult { result });
}

#[test]
fn an_answer_of_null_is_kept_as_a_value() {
    let result = AnswerResult::fits(Value::Null);
    assert_eq!(event(result.clone())["value"], Value::Null);
    assert_eq!(read_back(&result), EventPayload::RunResult { result });
}

#[test]
fn a_reason_names_its_place_unless_it_is_about_the_whole() {
    assert_eq!(
        AnswerError::new("/a/0", "is wrong").to_string(),
        "at /a/0: is wrong"
    );
    assert_eq!(AnswerError::new("", "is wrong").to_string(), "is wrong");
}
