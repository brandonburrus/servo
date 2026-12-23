use super::*;
use crate::NoticeKind;
use crate::protocol::{TurnId, TurnReason};

#[test]
fn a_folded_tool_result_carries_the_annotations_of_its_record() {
    let annotations =
        serde_json::json!([{ "plugin": "p", "kind": "attached", "data": { "paths": [] } }]);
    let finished = serde_json::from_value::<EventPayload>(serde_json::json!({
        "type": "tool.finished",
        "call_id": "call_1",
        "duration_ms": 1,
        "exit_code": 0,
        "timed_out": false,
        "interrupted": false,
        "output_inline": "out",
        "output_bytes": 3,
        "output_lines": 1,
        "binary": false,
        "shell_reset": false,
        "annotations": annotations,
    }))
    .unwrap();
    let mut transcript = Transcript::new();

    transcript.apply(&finished);

    let message = serde_json::to_value(&transcript.snapshot().messages[0]).unwrap();
    assert_eq!(message["annotations"], annotations);
}

#[test]
fn the_turns_are_read_without_a_snapshot() {
    let mut transcript = Transcript::new();
    assert!(transcript.turns().is_empty(), "nothing has run");

    transcript.apply(&EventPayload::TurnStarted {
        turn_id: TurnId::from("t1".to_owned()),
    });
    assert_eq!(
        transcript.turns().last().and_then(|turn| turn.reason),
        None,
        "a running turn has no reason yet"
    );
    transcript.apply(&EventPayload::TurnFinished {
        turn_id: TurnId::from("t1".to_owned()),
        reason: TurnReason::Stopped,
        stopped_by: None,
    });

    assert_eq!(transcript.turns(), transcript.snapshot().turns);
    assert_eq!(
        transcript.turns().last().and_then(|turn| turn.reason),
        Some(TurnReason::Stopped)
    );
}

#[test]
fn an_owner_question_is_held_without_its_direction_overrides() {
    let mut transcript = Transcript::new();
    transcript.apply(&EventPayload::QuestionRequested {
        question_id: crate::protocol::QuestionId::from("q_1"),
        call_id: crate::protocol::CallId::from("call_1"),
        question: "delete \u{202e}it?".to_owned(),
        title: Some("\u{2066}Confirm".to_owned()),
        choices: vec!["\u{202e}No".to_owned()],
        multiple: false,
        allow_blank: false,
    });

    let asked = &transcript.snapshot().questions[0];
    assert_eq!(asked.question, "delete it?");
    assert_eq!(asked.title.as_deref(), Some("Confirm"));
    assert_eq!(asked.choices, ["No"]);
}

#[test]
fn a_notice_enters_no_transcript_or_snapshot() {
    let mut transcript = Transcript::new();
    let before = transcript.snapshot();
    transcript.apply(&EventPayload::Notice {
        kind: NoticeKind::Compaction,
        message: "compacted".to_owned(),
    });
    assert!(transcript.is_empty());
    assert_eq!(transcript.snapshot().warnings, before.warnings);
}
