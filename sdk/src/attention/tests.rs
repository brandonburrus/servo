use serde_json::json;

use super::{AttentionKind, OwnerNeed, OwnerNews, Standing};
use crate::protocol::{Event, EventPayload, TransientPayload};

/// Reads `payload` back after checking that it is written as `wire`.
fn round_trip(payload: TransientPayload, wire: serde_json::Value) {
    let event = Event::transient(payload.clone());
    assert_eq!(serde_json::to_value(&event).expect("it encodes"), wire);
    let read: Event = serde_json::from_value(wire).expect("it decodes");
    assert_eq!(read.payload, EventPayload::Transient(payload));
    assert_eq!(read.payload.event_type(), "session.attention");
    assert_eq!(read.seq(), None, "it is never part of the log");
}

#[test]
fn finished_work_carries_how_long_it_took_and_how_many_agents_ran() {
    round_trip(
        TransientPayload::Attention {
            kind: AttentionKind::Finished,
            line: "Finished in 4m 12s".to_owned(),
            work_ms: Some(252_000),
            agents: Some(3),
        },
        json!({
            "type": "session.attention",
            "kind": "finished",
            "line": "Finished in 4m 12s",
            "work_ms": 252_000,
            "agents": 3,
        }),
    );
}

#[test]
fn a_need_and_an_error_leave_the_numbers_out() {
    for (kind, name, line) in [
        (AttentionKind::NeedsYou, "needs_you", "Needs you: question"),
        (AttentionKind::Error, "error", "Stopped: error"),
    ] {
        round_trip(
            TransientPayload::Attention {
                kind,
                line: line.to_owned(),
                work_ms: None,
                agents: None,
            },
            json!({ "type": "session.attention", "kind": name, "line": line }),
        );
    }
}

/// A client older than its host must not lose the stream over a kind it has never
/// heard of.
#[test]
fn a_kind_from_a_newer_build_is_kept() {
    round_trip(
        TransientPayload::Attention {
            kind: AttentionKind::new("limit_near"),
            line: "Near a limit".to_owned(),
            work_ms: None,
            agents: None,
        },
        json!({ "type": "session.attention", "kind": "limit_near", "line": "Near a limit" }),
    );
}

#[test]
fn an_event_without_a_line_is_refused() {
    let short = json!({ "type": "session.attention", "kind": "error" });
    let error = serde_json::from_value::<Event>(short).expect_err("the line is required");
    assert!(error.to_string().contains("line"), "{error}");
}

#[test]
fn each_need_has_one_fixed_line() {
    assert_eq!(OwnerNeed::Permission.line(), "Needs you: permission");
    assert_eq!(OwnerNeed::Question.line(), "Needs you: question");
    assert_eq!(OwnerNeed::Keychain.line(), "Needs you: keychain");
}

#[test]
fn a_goal_that_waits_for_the_owner_needs_them() {
    let news = OwnerNews::GoalNeedsYou;
    assert_eq!(news.line(), "Needs you: the goal needs input");
    assert_eq!(news.kind(), AttentionKind::NeedsYou);
}

/// Nobody may take a session that cannot say for one that has nothing left to do.
#[test]
fn a_standing_nobody_filled_in_claims_nothing() {
    let standing = Standing::default();
    assert!(!standing.finished);
    assert!(!standing.empty);
    assert!(!standing.used);
    let known = standing
        .with_finished(true)
        .with_empty(true)
        .with_used(true);
    assert!(known.finished && known.empty && known.used);
}
