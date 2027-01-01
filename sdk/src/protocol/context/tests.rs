use super::*;
use crate::protocol::{ContextEdit, ContextOp, MsgId};

#[test]
fn a_full_context_report_round_trips() {
    let info = ContextInfo {
        entries: vec![ContextEntry {
            id: MsgId::new("m1"),
            role: String::from("assistant").into(),
            bytes: 12,
            output_bytes: 5,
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
        serde_json::json!({"id": "m1", "role": "assistant", "bytes": 12, "output_bytes": 5, "steered": false, "tool_calls": true})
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

/// The count is of the last request, so an edit after it makes it one of something else.
#[test]
fn a_prompt_is_split_by_who_wrote_each_part() {
    let shares = prompt_shares([
        ("core.base", 400),
        ("core.index", 90),
        ("skills.index", 80),
        ("agents.definitions", 70),
        ("workflows.workflows", 60),
        ("context_files.files", 50),
        ("context_files.rules", 5),
        ("agent.skills", 8),
        ("agent.about", 20),
        ("my-notes.recent", 3),
        ("empty.block", 0),
        ("core.environment", 30),
        ("", 1),
    ]);
    let shares: Vec<_> = shares.iter().map(|(name, n)| (name.as_str(), *n)).collect();
    assert_eq!(
        shares,
        [
            ("System prompt", 451),
            ("Commands", 90),
            ("Skills", 88),
            ("Agents", 70),
            ("Workflows", 60),
            ("Context files", 55),
            ("My notes", 3),
        ]
    );
    assert!(prompt_shares([]).is_empty());
}

#[test]
fn what_commands_printed_is_counted_while_it_is_held() {
    let printed =
        |id: &str, bytes| ContextEntry::new(id, "assistant", 900).with_output_bytes(bytes);
    let info = ContextInfo::default().with_entries(vec![printed("m1", 400), printed("m2", 80)]);
    assert_eq!(info.output_tokens(), 120);
    let dropped = ContextEdit::new(ContextOp::Drop, vec![MsgId::new("m1")], None);
    assert_eq!(info.with_edits(vec![dropped]).output_tokens(), 20);
}

#[test]
fn a_count_from_before_an_edit_is_not_of_what_is_in_use() {
    let mut info = ContextInfo::default()
        .with_last_input_tokens(Some(42_000))
        .with_limit(Some(200_000));
    assert_eq!(info.in_use().used, Some(42_000));
    info.edits = vec![ContextEdit::summarize(vec!["msg_2".into()], "short")];
    assert_eq!(info.in_use().used, None);
    assert_eq!(info.in_use().window, Some(200_000));
    info.measured_edits = 1;
    assert_eq!(info.in_use().used, Some(42_000));
}
