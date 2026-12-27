use serde_json::{Map, json};

use super::{OnAsk, RunTerms};
use crate::protocol::{
    AnswerResult, ApprovalPolicy, CommittedPayload, Event, EventPayload, SpendLimits, StopKind,
    StoppedBy, TurnId, TurnReason,
};

fn written(payload: CommittedPayload) -> serde_json::Value {
    serde_json::to_value(Event::committed(1, "2026-08-30T12:00:00.000Z", payload)).expect("writes")
}

fn read_back(payload: &CommittedPayload) -> EventPayload {
    let line = serde_json::to_string(&Event::committed(
        1,
        "2026-08-30T12:00:00.000Z",
        payload.clone(),
    ))
    .expect("writes");
    serde_json::from_str::<Event>(&line).expect("reads").payload
}

fn schema() -> Map<String, serde_json::Value> {
    json!({"type": "object"})
        .as_object()
        .expect("an object")
        .clone()
}

#[test]
fn a_run_records_every_term_it_was_given() {
    let limits = SpendLimits {
        requests: Some(3),
        ..SpendLimits::default()
    };
    let terms = RunTerms::default()
        .with_limits(limits)
        .with_max_time_ms(Some(60_000))
        .with_output_schema(Some(schema()))
        .with_on_ask(Some(OnAsk::Fail))
        .with_approve(Some(ApprovalPolicy::Always))
        .with_from(Some("nightly".to_owned()));
    let started = CommittedPayload::RunStarted { terms };

    assert_eq!(
        written(started.clone()),
        json!({
            "seq": 1,
            "ts": "2026-08-30T12:00:00.000Z",
            "type": "run.started",
            "limits": {"requests": 3},
            "max_time_ms": 60_000,
            "output_schema": {"type": "object"},
            "on_ask": "fail",
            "approve": "always",
            "from": "nightly",
        })
    );
    assert_eq!(read_back(&started), started.into());
}

#[test]
fn a_run_without_terms_records_none() {
    let started = CommittedPayload::RunStarted {
        terms: RunTerms::default(),
    };

    assert_eq!(
        written(started.clone()),
        json!({"seq": 1, "ts": "2026-08-30T12:00:00.000Z", "type": "run.started"})
    );
    assert_eq!(read_back(&started), started.into());
}

#[test]
fn the_end_of_a_run_says_how_it_went() {
    let mut stopped_by = StoppedBy::new("budgeting".to_owned(), "3 requests are used".to_owned());
    stopped_by.kind = Some(StopKind::new(StopKind::LIMIT));
    let ended = CommittedPayload::RunEnded {
        turn_id: Some(TurnId::new("t_2")),
        reason: TurnReason::Stopped,
        stopped_by: Some(stopped_by),
        result: None,
    };
    let answered = CommittedPayload::RunEnded {
        turn_id: Some(TurnId::new("t_2")),
        reason: TurnReason::Completed,
        stopped_by: None,
        // An answer of `null` is one too.
        result: Some(AnswerResult::fits(json!(null))),
    };

    assert_eq!(written(ended.clone())["stopped_by"]["kind"], "limit");
    assert_eq!(read_back(&ended), ended.into());
    assert_eq!(
        written(answered.clone())["result"],
        json!({"valid": true, "value": null})
    );
    assert_eq!(read_back(&answered), answered.into());
}

#[test]
fn only_the_spellings_of_the_flag_are_a_choice() {
    assert_eq!(OnAsk::parse("wait"), Some(OnAsk::Wait));
    assert_eq!(OnAsk::parse("refuse"), Some(OnAsk::Refuse));
    assert_eq!(OnAsk::parse("fail"), Some(OnAsk::Fail));
    assert_eq!(OnAsk::parse("Fail"), None);
}
