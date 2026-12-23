use servo_agent_sdk::{ChildKind, CommittedPayload, MsgId, ReportedAgent};

use super::*;

fn log(payloads: Vec<CommittedPayload>) -> Vec<Event> {
    payloads
        .into_iter()
        .enumerate()
        .map(|(index, payload)| {
            Event::committed(
                index as u64 + 1,
                format!("2026-12-23T10:00:{index:02}.000Z"),
                payload,
            )
        })
        .collect()
}

fn queued(id: &str, task: &str) -> CommittedPayload {
    CommittedPayload::AgentQueued {
        id: id.to_owned(),
        label: "helper".to_owned(),
        spec: ChildSpawnSpec::new(task),
    }
}

fn spawned(id: &str, session: &str) -> CommittedPayload {
    CommittedPayload::ChildSpawned {
        child_id: SessionId::from(session),
        kind: ChildKind::Child,
        spec: ChildSpawnSpec::new("go").with_granted(vec!["job".to_owned()]),
        agent_id: Some(id.to_owned()),
    }
}

fn ended(id: &str, state: AgentState, reported: bool) -> CommittedPayload {
    CommittedPayload::AgentEnded {
        id: id.to_owned(),
        state,
        child_id: None,
        turn: Some(TurnId::from("turn_1")),
        reported,
    }
}

fn told(ids: &[&str]) -> CommittedPayload {
    CommittedPayload::AgentReport {
        msg_id: MsgId::from("msg_1"),
        content: String::new(),
        agents: ids
            .iter()
            .map(|id| ReportedAgent::new(*id, None, None))
            .collect(),
    }
}

#[test]
fn an_answer_is_owed_until_a_message_names_the_agent() {
    let mut events = vec![
        queued("1", "a"),
        spawned("1", "sess_a"),
        ended("1", AgentState::Finished, false),
    ];
    let agent = &recorded(&log(events.clone()))[&1];
    assert!(agent.owed);
    assert_eq!(agent.state, Some(AgentState::Finished));
    assert_eq!(agent.session, Some(SessionId::from("sess_a")));
    assert_eq!(agent.spec.granted, Some(vec!["job".to_owned()]));
    assert_eq!(
        agent.ended_at_ms.map(|end| end - agent.started_at_ms),
        Some(2_000)
    );

    events.push(told(&["1"]));
    assert!(!recorded(&log(events))[&1].owed);
}

#[test]
fn one_that_was_told_as_it_ended_is_owed_nothing() {
    let events = log(vec![
        queued("1", "a"),
        ended("1", AgentState::Stopped, true),
    ]);
    assert!(!recorded(&events)[&1].owed);
}

#[test]
fn one_with_no_ending_was_cut_off() {
    let events = log(vec![queued("1", "a"), spawned("1", "sess_a")]);
    let agent = &recorded(&events)[&1];
    assert_eq!(agent.state, None);
    assert!(!agent.owed);
}

#[test]
fn continuing_one_replaces_its_ending_and_keeps_its_session_and_grant() {
    let mut events = vec![
        queued("1", "a"),
        spawned("1", "sess_a"),
        ended("1", AgentState::Finished, false),
        told(&["1"]),
        queued("1", "and now this"),
    ];
    let agent = recorded(&log(events.clone())).remove(&1).expect("agent 1");
    assert_eq!(agent.state, None);
    assert_eq!(agent.spec.task, "and now this");
    assert_eq!(agent.session, Some(SessionId::from("sess_a")));

    events.push(ended("1", AgentState::Failed, false));
    assert!(recorded(&log(events))[&1].owed);
}

#[test]
fn what_a_fork_copied_is_not_its_own() {
    let created = |seq| {
        serde_json::from_value::<Event>(serde_json::json!({
            "seq": 1, "ts": "2026-12-23T10:00:00.000Z", "type": "session.created",
            "schema_version": 5, "session_id": "sess_b", "cwd": "/w", "model": "m",
            "provider": "p", "api": "a", "executor": "none", "servo_version": "0",
            "plugins": [], "system_prompt_sha256": "", "system_prompt_blob": "",
            "forked_from": {"session_id": "sess_a", "turn": 1, "seq": seq},
        }))
        .expect("a created record")
    };
    let mut events = log(vec![
        CommittedPayload::TurnStarted {
            turn_id: TurnId::from("turn_1"),
        },
        queued("1", "the source's"),
        queued("2", "its own"),
    ]);
    events[0] = created(2);
    assert_eq!(recorded(&events).keys().copied().collect::<Vec<_>>(), [2]);
}

#[test]
fn an_id_that_is_no_number_is_passed_over() {
    let events = log(vec![
        queued("one", "a"),
        ended("7", AgentState::Finished, false),
        told(&["one"]),
    ]);
    assert!(recorded(&events).is_empty());
}
