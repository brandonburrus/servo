use super::*;
use crate::protocol::{ContextEdit, ContextOp, MsgId};

#[test]
fn a_full_context_report_round_trips() {
    let info = ContextInfo {
        entries: vec![ContextEntry {
            id: MsgId::new("m1"),
            role: String::from("assistant").into(),
            bytes: 12,
            steered: false,
            tool_calls: true,
        }],
        last_input_tokens: Some(900),
        limit: Some(200_000),
        limit_source: Some("your config".into()),
        summarizer_limit: Some(8_000),
        edits: vec![ContextEdit::new(
            ContextOp::Drop,
            vec![MsgId::new("m0")],
            None,
        )],
        prompt_cache: true,
        rejected_for_length: true,
        measured_edits: 1,
    };

    let wire = serde_json::to_value(&info).unwrap();

    assert_eq!(
        wire["entries"][0],
        serde_json::json!({"id": "m1", "role": "assistant", "bytes": 12, "steered": false, "tool_calls": true})
    );
    assert_eq!(serde_json::from_value::<ContextInfo>(wire).unwrap(), info);
}

#[test]
fn an_entry_without_a_role_is_refused() {
    let wire = serde_json::json!({"id": "m1", "bytes": 12, "steered": false});

    let error = serde_json::from_value::<ContextEntry>(wire).unwrap_err();

    assert!(error.to_string().contains("role"), "{error}");
}

#[test]
fn an_empty_context_report_round_trips() {
    let text = serde_json::to_string(&ContextInfo::default()).unwrap();

    assert_eq!(
        serde_json::from_str::<ContextInfo>(&text).unwrap(),
        ContextInfo::default()
    );
}
