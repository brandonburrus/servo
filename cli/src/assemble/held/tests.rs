use serde_json::json;
use servo_agent_plugin_sdk::RunTerms;

use super::*;

fn schema() -> Map<String, Value> {
    let Value::Object(schema) = json!({"type": "object", "required": ["done"]}) else {
        unreachable!("it is an object");
    };
    schema
}

fn terms() -> RunTerms {
    let mut limits = SpendLimits::default();
    limits.requests = Some(3);
    RunTerms::default()
        .with_limits(limits)
        .with_output_schema(Some(schema()))
        .with_approve(Some(ApprovalPolicy::Always))
        .with_on_ask(Some(OnAsk::Fail))
}

/// A log whose run has not ended.
fn log(terms: &RunTerms) -> Vec<Event> {
    let mut started = json!({"type": "run.started", "seq": 2, "ts": "2026-12-25T10:00:00.000Z"});
    let Ok(Value::Object(terms)) = serde_json::to_value(terms) else {
        unreachable!("terms are an object");
    };
    started.as_object_mut().expect("an object").extend(terms);
    vec![serde_json::from_value(started).expect("an event")]
}

#[test]
fn a_session_opened_again_takes_the_terms_of_its_run() {
    let mut said = Said::default();
    let run = said.over(&log(&terms()), false).expect("a run");
    assert_eq!(said.limits.requests, Some(3));
    assert_eq!(said.output_schema, Some(schema()));
    assert_eq!(said.approve, Some(ApprovalPolicy::Always));
    assert_eq!(run.terms(), &terms());
}

#[test]
fn what_is_said_when_it_is_opened_is_not_the_runs_to_take_back() {
    let mut limits = SpendLimits::default();
    limits.tokens = Some(9);
    let mut said = Said {
        limits,
        output_schema: Some(Map::new()),
        approve: Some(ApprovalPolicy::Never),
        on_ask: Some(OnAsk::Refuse),
    };
    let run = said.over(&log(&terms()), false).expect("a run");
    assert_eq!(
        (said.limits, said.approve),
        (limits, Some(ApprovalPolicy::Never))
    );
    assert_eq!(said.output_schema, Some(Map::new()));
    let left = RunTerms::default().with_on_ask(Some(OnAsk::Refuse));
    assert_eq!(run.terms(), &left);
}

/// A command of an agent may not pass `--approve always`, and gets it from no log either.
#[test]
fn an_agents_command_does_not_take_over_that_every_rerun_is_approved() {
    let mut said = Said::default();
    let run = said.over(&log(&terms()), true).expect("a run");
    assert_eq!((said.approve, run.terms().approve), (None, None));
    assert_eq!(said.limits.requests, Some(3), "the rest holds");

    let mut said = Said::default();
    let never = terms().with_approve(Some(ApprovalPolicy::Never));
    let run = said.over(&log(&never), true).expect("a run");
    assert_eq!(said.approve, Some(ApprovalPolicy::Never));
    assert_eq!(run.terms(), &never);
}

#[test]
fn a_log_without_an_open_run_holds_a_session_to_nothing() {
    let mut said = Said::default();
    assert!(said.over(&[], false).is_none());
    assert!(said.limits.is_empty() && said.approve.is_none());
}

fn reply(text: &str) -> LastReply {
    LastReply::new(text, false)
}

#[test]
fn an_answer_is_checked_against_the_schema_of_the_run() {
    let check = check(&schema());
    let fits = check(&reply("{\"done\": true}"), None);
    assert_eq!(
        (fits.valid, fits.value),
        (true, Some(json!({"done": true})))
    );
    let misses = check(&reply("{}"), None);
    assert!(!misses.valid && !misses.errors.is_empty(), "{misses:?}");
    let cut = check(&reply("{\"done\": true}"), Some("it was cut off"));
    assert_eq!(cut.errors, [AnswerError::new("", "it was cut off")]);
}

/// Such a log was written by another version, and its answers must not count as checked.
#[test]
fn a_schema_that_cannot_be_read_any_more_fits_no_answer() {
    let Value::Object(broken) = json!({"type": "no such type"}) else {
        unreachable!("it is an object");
    };
    let result = check(&broken)(&reply("{}"), None);
    assert!(!result.valid, "{result:?}");
    assert!(result.errors[0].message.contains("the schema of this run"));
}
