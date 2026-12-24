use super::*;
use crate::protocol::{ChildSpawnSpec, EventPayload, Message, WakeTrigger};

fn round_trip(line: &str) -> EventPayload {
    let payload: EventPayload = serde_json::from_str(line).expect("a known event");
    assert_eq!(serde_json::to_string(&payload).expect("json"), line);
    payload
}

#[test]
fn every_state_spells_itself_as_the_log_does() {
    for state in [
        AgentState::Queued,
        AgentState::Running,
        AgentState::Finished,
        AgentState::Failed,
        AgentState::Limited,
        AgentState::Stopped,
        AgentState::Interrupted,
    ] {
        assert_eq!(
            serde_json::to_value(state).expect("json"),
            serde_json::json!(state.as_str())
        );
        assert_eq!(
            state.is_live(),
            matches!(state, AgentState::Queued | AgentState::Running),
            "{state}"
        );
    }
}

#[test]
fn an_agent_that_ended_records_its_session_and_whether_it_was_told() {
    let ended = round_trip(
        r#"{"type":"agent.ended","id":"3","state":"stopped","child_id":"sess_a","turn":"turn_2","reported":true}"#,
    );
    assert!(matches!(
        ended,
        EventPayload::AgentEnded {
            state: AgentState::Stopped,
            reported: true,
            ..
        }
    ));
}

#[test]
fn an_agent_that_never_started_has_no_session_or_turn_to_name() {
    let ended = round_trip(r#"{"type":"agent.ended","id":"3","state":"failed","reported":false}"#);
    assert!(matches!(
        ended,
        EventPayload::AgentEnded {
            child_id: None,
            turn: None,
            ..
        }
    ));
    round_trip(
        r#"{"type":"agent.report","msg_id":"msg_4","content":"none","agents":[{"id":"3"}]}"#,
    );
}

#[test]
fn a_queued_agent_keeps_its_whole_setup() {
    let mut spec = ChildSpawnSpec::new("read the diff");
    spec.definition = Some(AgentDefinition::new(
        "reviewer",
        Sha256Hex::new("0".repeat(64)),
    ));
    spec.read_only = true;
    spec.limits = SpendLimits::default().with_requests(Some(40));
    spec.worktree = Some(AgentWorktree::new("/w", "agents/reviewer", "4be1c02", None));
    let queued = EventPayload::AgentQueued {
        id: "1".to_owned(),
        label: "reviewer".to_owned(),
        spec,
    };
    let line = serde_json::to_string(&queued).expect("json");
    assert_eq!(round_trip(&line), queued);
}

/// A spec that sets none of what an agent adds writes the line it always did.
#[test]
fn a_plain_child_spec_writes_nothing_new() {
    assert_eq!(
        serde_json::to_string(&ChildSpawnSpec::new("go")).expect("json"),
        r#"{"task":"go","commands":"all","max_depth":2}"#
    );
}

#[test]
fn a_report_is_a_role_of_its_own() {
    let report = Message::report("the answer");
    let json = serde_json::to_value(&report).expect("json");
    assert_eq!(
        json,
        serde_json::json!({"role": "report", "content": "the answer"})
    );
    assert_eq!(
        serde_json::from_value::<Message>(json).expect("a message"),
        report
    );
    assert_eq!(report.text(), "the answer");
    assert_eq!(report.name(), None);
    assert!(serde_json::from_value::<Message>(serde_json::json!({"role": "report"})).is_err());
}

#[test]
fn a_wake_for_agents_keeps_its_wire_shape() {
    let line = r#"{"kind":"agents","count":2}"#;
    let trigger: WakeTrigger = serde_json::from_str(line).expect("a trigger");
    assert_eq!(trigger, WakeTrigger::Agents { count: 2 });
    assert_eq!(serde_json::to_string(&trigger).expect("json"), line);
    assert!(serde_json::from_str::<WakeTrigger>(r#"{"kind":"agents"}"#).is_err());
}

#[test]
fn a_limit_left_out_comes_from_the_next_one() {
    let own = SpendLimits::default().with_requests(Some(5));
    let default = SpendLimits::default()
        .with_requests(Some(50))
        .with_cost_micros(Some(1_000_000));
    assert_eq!(
        own.or(default),
        SpendLimits::default()
            .with_requests(Some(5))
            .with_cost_micros(Some(1_000_000))
    );
    assert!(SpendLimits::default().is_empty());
    assert!(!own.is_empty());
}

#[test]
fn a_count_option_is_a_whole_number_of_at_least_one() {
    assert_eq!(SpendLimits::parse_count("--max-requests", "1"), Ok(1));
    assert_eq!(
        SpendLimits::parse_count("--max-tokens", "18446744073709551615"),
        Ok(u64::MAX)
    );
    for bad in ["0", "-1", "1.5", "1k", "", "18446744073709551616"] {
        assert_eq!(
            SpendLimits::parse_count("--max-requests", bad),
            Err(format!(
                "--max-requests is {bad}, which is not a whole number of at least 1"
            ))
        );
    }
}

#[test]
fn a_cost_option_is_read_in_dollars_and_kept_in_millionths() {
    let cost = |value| SpendLimits::parse_cost("--max-cost", value);
    assert_eq!(cost("2"), Ok(2_000_000));
    assert_eq!(cost("0.5"), Ok(500_000));
    assert_eq!(cost("0.0000001"), Ok(1), "never a limit of nothing");
    assert_eq!(cost("1e300"), Ok(u64::MAX));
    for bad in ["0", "-1", "inf", "NaN", "$5", ""] {
        assert_eq!(
            cost(bad),
            Err(format!(
                "--max-cost is {bad}, which is not an amount of US dollars above 0"
            ))
        );
    }
}

#[test]
fn an_amount_too_small_to_count_is_not_a_limit_of_nothing() {
    assert_eq!(SpendLimits::micros_from_usd(1.5), Some(1_500_000));
    assert_eq!(SpendLimits::micros_from_usd(0.000_000_1), Some(1));
    assert_eq!(SpendLimits::micros_from_usd(1e300), Some(u64::MAX));
    for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert_eq!(SpendLimits::micros_from_usd(bad), None, "{bad}");
    }
}
