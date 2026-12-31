use super::*;
use crate::protocol::{
    ApprovalId, ApprovalRecord, CallId, Escalation, QuestionId, QuestionOutcome,
};

#[test]
fn a_snapshot_of_a_used_session_round_trips() {
    let call = CallId::new("call_1");
    let snapshot = SessionSnapshot::new(
        Some(SessionInfo::new(
            SessionId::new("sess_1"),
            "/repo".to_owned(),
            "claude".to_owned(),
            "anthropic".to_owned(),
            "anthropic-messages".to_owned(),
            "host".to_owned(),
            "0.0.0".to_owned(),
            Sha256Hex::new("abc"),
            None,
        )),
        vec![
            Message::user("hi"),
            Message::tool_text(call.clone(), "done"),
        ],
        vec![Some(MsgId::new("m1")), None],
        vec![TurnRecord::new(
            TurnId::new("turn_1"),
            Some(TurnReason::Completed),
        )],
        Some(MsgId::new("m1")),
        vec!["warned".to_owned()],
        vec!["overloaded: busy".to_owned()],
        vec!["overloaded after attempt 1".to_owned()],
        vec![ReapedRecord::new(7, ReapOutcome::Stopped, None, None)],
        vec![ContextEdit::new(
            ContextOp::Pin,
            vec![MsgId::new("m1")],
            None,
        )],
        vec![ApprovalRecord::new(
            ApprovalId::new("appr_1"),
            call.clone(),
            Escalation::new(Some(1), Vec::new(), None),
            None,
        )],
        vec![QuestionRecord::new(
            QuestionId::new("q_1"),
            call,
            "which?".to_owned(),
            None,
            vec!["a".to_owned()],
            false,
            Some(QuestionOutcome::Declined),
        )],
    );

    let text = serde_json::to_string(&snapshot).unwrap();

    assert_eq!(
        serde_json::from_str::<SessionSnapshot>(&text).unwrap(),
        snapshot
    );
}

#[test]
fn a_snapshot_whose_messages_are_not_a_list_is_refused() {
    let mut wire = serde_json::to_value(SessionSnapshot::default()).unwrap();
    wire["messages"] = serde_json::json!("hi");

    let error = serde_json::from_value::<SessionSnapshot>(wire).unwrap_err();

    assert!(error.to_string().contains("sequence"), "{error}");
}

#[test]
fn an_empty_snapshot_round_trips() {
    let text = serde_json::to_string(&SessionSnapshot::default()).unwrap();

    assert_eq!(
        serde_json::from_str::<SessionSnapshot>(&text).unwrap(),
        SessionSnapshot::default()
    );
}
