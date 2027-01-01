use super::*;
use crate::CommandFilter;

#[test]
fn reasoning_info_defaults_to_no_effort_and_no_levels() {
    let info = ReasoningInfo::default();
    assert_eq!(info.effort, None);
    assert!(info.supported.is_empty());
}

#[test]
fn all_lets_every_command_through() {
    assert!(CommandFilter::All.allows("hello"));
}

#[test]
fn only_names_the_commands_it_lets_through() {
    let filter = CommandFilter::Only(vec!["hello".to_owned()]);
    assert!(filter.allows("hello"));
    assert!(!filter.allows("job"));
}

#[test]
fn except_names_the_commands_it_holds_back() {
    let filter = CommandFilter::Except(vec!["job".to_owned()]);
    assert!(!filter.allows("job"));
    assert!(filter.allows("hello"));
}

#[test]
fn globs_let_through_what_a_pattern_names_and_a_bang_takes_away() {
    let filter = |globs: &[&str]| {
        CommandFilter::Globs(globs.iter().map(|glob| (*glob).to_owned()).collect())
    };
    for (globs, name, allowed) in [
        (vec!["mcp-*"], "mcp-github", true),
        (vec!["mcp-*"], "job", false),
        (vec!["job", "context"], "context", true),
        (vec!["*"], "agent", true),
        (vec!["*", "!agent"], "agent", false),
        (vec!["!agent", "*"], "job", true),
        (vec!["!mcp-*"], "job", false),
        (vec!["*-git*"], "mcp-github", true),
        (vec!["a*bc*c"], "abc", false),
        (vec!["a*bc*c"], "abcc", true),
        (vec!["mcp"], "mcp-github", false),
        (vec![], "job", false),
    ] {
        assert_eq!(filter(&globs).allows(name), allowed, "{globs:?} {name}");
    }
}

#[test]
fn a_turn_outcome_names_no_plugin_until_told_one_stopped_it() {
    let outcome = TurnOutcome::new(TurnId::from("turn_1"), TurnReason::Completed, "done");
    assert_eq!(outcome.turn_id, TurnId::from("turn_1"));
    assert_eq!(outcome.reason, TurnReason::Completed);
    assert_eq!(outcome.text, "done");
    assert_eq!(outcome.stopped_by, None);
}

#[test]
fn a_turn_outcome_says_which_plugin_stopped_it_and_why() {
    let stopped_by = StoppedBy::new(
        "budgeting".to_owned(),
        "budget reached: 2 of 2 requests".to_owned(),
    );
    let outcome = TurnOutcome::new(TurnId::from("turn_1"), TurnReason::Stopped, "")
        .with_stopped_by(stopped_by.clone());
    assert_eq!(outcome.reason, TurnReason::Stopped);
    assert_eq!(outcome.stopped_by, Some(stopped_by));
}

fn streamed() -> Event {
    Event::transient(crate::TransientPayload::ModelDelta {
        req_id: crate::ReqId::from("req_1"),
        block: None,
        reasoning: None,
        text: Some("hi".to_owned()),
        tool_call_delta: None,
        opaque: None,
    })
}

#[test]
fn a_live_stream_item_crosses_as_data_with_the_time_it_was_queued() {
    let item = StreamItem::Event {
        event: Box::new(streamed()),
        queued_at_unix_us: Some(1_700_000_000_000_001),
    };

    let wire = serde_json::to_value(&item).unwrap();

    assert_eq!(wire["type"], "event");
    assert_eq!(wire["event"], serde_json::to_value(streamed()).unwrap());
    assert_eq!(wire["queued_at_unix_us"], 1_700_000_000_000_001_u64);
    match serde_json::from_value::<StreamItem>(wire).unwrap() {
        StreamItem::Event {
            event,
            queued_at_unix_us,
        } => {
            assert_eq!(*event, streamed());
            assert_eq!(queued_at_unix_us, Some(1_700_000_000_000_001));
        }
        other @ StreamItem::Lagged { .. } => panic!("read back as {other:?}"),
    }
}

#[test]
fn a_replayed_stream_item_says_nothing_about_a_queue() {
    let item = StreamItem::Event {
        event: Box::new(streamed()),
        queued_at_unix_us: None,
    };

    let wire = serde_json::to_value(&item).unwrap();

    assert!(
        !wire.as_object().unwrap().contains_key("queued_at_unix_us"),
        "{wire}"
    );
    assert!(matches!(
        serde_json::from_value::<StreamItem>(wire).unwrap(),
        StreamItem::Event {
            queued_at_unix_us: None,
            ..
        }
    ));
}

#[test]
fn a_lagged_stream_item_is_tagged_and_an_unknown_tag_is_refused() {
    let wire = serde_json::to_value(StreamItem::Lagged { dropped: 3 }).unwrap();
    assert_eq!(wire, serde_json::json!({"type": "lagged", "dropped": 3}));

    let error =
        serde_json::from_value::<StreamItem>(serde_json::json!({"type": "paused"})).unwrap_err();

    assert!(error.to_string().contains("paused"), "{error}");
}

fn reload_report() -> ReloadReport {
    let hash = "a".repeat(64);
    ReloadReport::new(
        crate::Sha256Hex::new(hash.clone()),
        crate::BlobRef::new(format!("sha256:{hash}")),
    )
}

#[test]
fn a_reload_report_is_data_that_round_trips() {
    let report = reload_report()
        .with_plugins(vec![crate::PluginRef::new("core".into(), "1.0.0".into())])
        .with_slash_commands(vec!["reload".to_owned()])
        .with_warnings(vec![crate::Warning::new("a warning", "do this")]);

    let wire = serde_json::to_value(&report).unwrap();

    assert_eq!(wire["system_prompt_sha256"], "a".repeat(64));
    assert_eq!(wire["plugins"][0]["id"], "core");
    assert_eq!(wire["slash_commands"], serde_json::json!(["reload"]));
    assert_eq!(
        wire["warnings"],
        serde_json::json!([{"message": "a warning", "hint": "do this"}])
    );
    let back: ReloadReport = serde_json::from_value(wire).unwrap();
    assert_eq!(format!("{back:?}"), format!("{report:?}"));
}

#[test]
fn a_new_reload_report_reports_nothing_beyond_its_prompt() {
    let report = reload_report();

    assert!(report.plugins.is_empty());
    assert!(report.slash_commands.is_empty());
    assert!(report.warnings.is_empty());
}

#[test]
fn a_reload_report_without_a_prompt_hash_is_refused() {
    let mut wire = serde_json::to_value(reload_report()).unwrap();
    wire.as_object_mut().unwrap().remove("system_prompt_sha256");

    let error = serde_json::from_value::<ReloadReport>(wire).unwrap_err();

    assert!(
        error.to_string().contains("system_prompt_sha256"),
        "{error}"
    );
}
