use servo_agent_plugin_sdk::{
    AssistantBlock, ChildKind, CommittedPayload, FinishReason, MsgId, ReportedAgent, ReqId, Usage,
};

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
            .map(|id| ReportedAgent::new(*id, None, Some(TurnId::from("turn_1"))))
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
    assert_eq!(agent.owed.len(), 1);
    assert_eq!(agent.state, Some(AgentState::Finished));
    assert_eq!(agent.session, Some(SessionId::from("sess_a")));
    assert_eq!(agent.spec.granted, Some(vec!["job".to_owned()]));
    assert_eq!(
        agent.ended_at_ms.map(|end| end - agent.started_at_ms),
        Some(2_000)
    );

    events.push(told(&["1"]));
    assert!(recorded(&log(events))[&1].owed.is_empty());
}

#[test]
fn one_that_was_told_as_it_ended_is_owed_nothing() {
    let events = log(vec![
        queued("1", "a"),
        ended("1", AgentState::Stopped, true),
    ]);
    assert!(recorded(&events)[&1].owed.is_empty());
}

#[test]
fn one_with_no_ending_was_cut_off() {
    let events = log(vec![queued("1", "a"), spawned("1", "sess_a")]);
    let agent = &recorded(&events)[&1];
    assert_eq!(agent.state, None);
    assert!(agent.owed.is_empty());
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
    assert_eq!(recorded(&log(events))[&1].owed.len(), 1);
}

fn ended_with(turn: Option<&str>, state: AgentState) -> CommittedPayload {
    CommittedPayload::AgentEnded {
        id: "1".to_owned(),
        state,
        child_id: None,
        turn: turn.map(TurnId::from),
        reported: false,
    }
}

fn told_turn(turn: Option<&str>) -> CommittedPayload {
    CommittedPayload::AgentReport {
        msg_id: MsgId::from("msg_1"),
        content: String::new(),
        agents: vec![ReportedAgent::new("1", None, turn.map(TurnId::from))],
    }
}

/// An agent can end again before the answer it gave first is read.
#[test]
fn each_ending_is_owed_until_a_message_names_its_own_turn() {
    let mut events = vec![
        queued("1", "a"),
        ended_with(Some("turn_1"), AgentState::Finished),
        queued("1", "b"),
        ended_with(Some("turn_2"), AgentState::Failed),
    ];
    let owed = |events: &[CommittedPayload]| -> Vec<(Option<String>, bool)> {
        recorded(&log(events.to_vec()))[&1]
            .owed
            .iter()
            .map(|owed| (owed.turn.as_ref().map(ToString::to_string), owed.continued))
            .collect()
    };
    let (first, second) = (
        (Some("turn_1".to_owned()), true),
        (Some("turn_2".to_owned()), false),
    );
    assert_eq!(owed(&events), [first, second.clone()]);
    // The message for the first was on its way when the second ended.
    events.push(told_turn(Some("turn_1")));
    assert_eq!(owed(&events), std::slice::from_ref(&second));
    // One that names neither takes nothing away.
    events.push(told_turn(None));
    assert_eq!(owed(&events), [second]);
    events.push(told_turn(Some("turn_2")));
    assert_eq!(owed(&events), []);
}

/// Two that never had a turn cannot be told apart, and one message answers for one.
#[test]
fn a_message_answers_for_one_ending_without_a_turn() {
    let events = log(vec![
        queued("1", "a"),
        ended_with(None, AgentState::Failed),
        queued("1", "b"),
        ended_with(None, AgentState::Failed),
        told_turn(None),
    ]);
    let owed = &recorded(&events)[&1].owed;
    assert_eq!(owed.len(), 1);
    assert!(!owed[0].continued, "the first to end was told first");
}

fn turn(id: &str, says: Option<&str>) -> Vec<CommittedPayload> {
    let mut payloads = vec![CommittedPayload::TurnStarted {
        turn_id: TurnId::from(id),
    }];
    payloads.extend(says.map(|says| CommittedPayload::ModelResponse {
        blocks: vec![AssistantBlock::text(says.to_owned())],
        reply_blob: None,
        reply_sha256: None,
        req_id: ReqId::from("req_1"),
        msg_id: MsgId::from(id),
        finish_reason: FinishReason::new(FinishReason::STOP),
        usage: Usage::default(),
        latency_ms: 0,
        thought_ms: None,
        interrupted: false,
        reasoning_details: None,
        served: None,
        reasoning_field: None,
    }));
    payloads
}

#[test]
fn each_ending_has_the_words_of_its_own_turns() {
    let events = log([
        turn("t1", Some("one")),
        turn("t2", None),
        turn("t3", Some("three")),
        turn("t4", None),
    ]
    .concat());
    let words = |after: Option<&str>, turn: Option<&str>| {
        words_for(
            &events,
            &Owed {
                state: AgentState::Finished,
                turn: turn.map(TurnId::from),
                after: after.map(TurnId::from),
                continued: false,
            },
        )
    };
    let said = |text: &str| Some(text.to_owned());
    assert_eq!(words(None, Some("t1")), said("one"));
    assert_eq!(words(Some("t1"), Some("t2")), None, "it said nothing new");
    assert_eq!(words(Some("t1"), Some("t4")), said("three"));
    assert_eq!(words(Some("t3"), None), None, "no turn ran");
    assert_eq!(words(None, Some("gone")), None);

    let last = |ended: Option<&str>| {
        turn_since(&events, ended.map(TurnId::from).as_ref()).map(|turn| turn.to_string())
    };
    assert_eq!(last(Some("t2")), said("t4"));
    assert_eq!(last(Some("t4")), None);
}

/// The first record of a session that copied the records up to `seq` from another.
fn forked_at(seq: u64) -> Event {
    serde_json::from_value(serde_json::json!({
        "seq": 1, "ts": "2026-12-23T10:00:00.000Z", "type": "session.created",
        "schema_version": 5, "session_id": "sess_b", "cwd": "/w", "model": "m",
        "provider": "p", "api": "a", "executor": "none", "servo_version": "0",
        "plugins": [], "system_prompt_sha256": "", "system_prompt_blob": "",
        "forked_from": {"session_id": "sess_a", "turn": 1, "seq": seq},
    }))
    .expect("a created record")
}

/// An agent that starts with a copy of a conversation did not say what is in it.
#[test]
fn what_an_agent_was_given_a_copy_of_is_not_what_it_said() {
    let mut events = log([turn("first", None), turn("t1", Some("the source's"))].concat());
    events[0] = forked_at(3);
    assert_eq!(turn_since(&events, None), None);
    let owed = Owed {
        state: AgentState::Interrupted,
        turn: Some(TurnId::from("t1")),
        after: None,
        continued: false,
    };
    assert_eq!(words_for(&events, &owed), None);
}

#[test]
fn what_a_fork_copied_is_not_its_own() {
    let mut events = log(vec![
        CommittedPayload::TurnStarted {
            turn_id: TurnId::from("turn_1"),
        },
        queued("1", "the source's"),
        queued("2", "its own"),
    ]);
    events[0] = forked_at(2);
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

#[test]
fn where_an_agent_works_is_read_through_its_parents_later_moves() {
    let queued = |number: u64, cwd: Option<&str>| {
        let mut spec = ChildSpawnSpec::new("t");
        spec.cwd = cwd.map(str::to_owned);
        (number, spec)
    };
    let events: Vec<Event> = [
        queued(1, Some("/a")),
        queued(2, Some("/a/sub")),
        queued(3, Some("/ab")),
        queued(4, None),
    ]
    .into_iter()
    .map(|(number, spec)| CommittedPayload::AgentQueued {
        id: number.to_string(),
        label: "work".to_owned(),
        spec,
    })
    .chain(
        [("/a", "/b"), ("/b", "/c")].map(|(from, to)| CommittedPayload::SessionMoved {
            from: from.to_owned(),
            to: to.to_owned(),
            fork: None,
        }),
    )
    .enumerate()
    .map(|(seq, payload)| Event::committed(seq as u64 + 1, "2026-12-18T10:00:00.000Z", payload))
    .collect();

    let folders: Vec<Option<String>> = recorded(&events)
        .into_values()
        .map(|agent| agent.spec.cwd)
        .collect();

    assert_eq!(
        folders,
        [
            Some("/c".to_owned()),
            Some("/c/sub".to_owned()),
            Some("/ab".to_owned()),
            None
        ]
    );
}

#[test]
fn an_ending_with_no_turn_leaves_the_last_turn_the_last_one() {
    let stopped = CommittedPayload::AgentEnded {
        id: "1".to_owned(),
        state: AgentState::Stopped,
        child_id: None,
        turn: None,
        reported: true,
    };
    let events = log(vec![
        queued("1", "a"),
        ended("1", AgentState::Finished, true),
        queued("1", "b"),
        stopped,
        queued("1", "c"),
    ]);
    assert_eq!(recorded(&events)[&1].turn, Some(TurnId::from("turn_1")));
}

fn ended_in(id: &str, turn: &str, state: AgentState, reported: bool) -> CommittedPayload {
    CommittedPayload::AgentEnded {
        id: id.to_owned(),
        state,
        child_id: None,
        turn: Some(TurnId::from(turn)),
        reported,
    }
}

fn read(id: &str, turn: &str) -> CommittedPayload {
    CommittedPayload::AgentReport {
        msg_id: MsgId::from("msg_1"),
        content: "dug".to_owned(),
        agents: vec![ReportedAgent::new(id, None, Some(TurnId::from(turn)))],
    }
}

/// Whoever waits for a session goes by this once its process is gone.
#[test]
fn a_log_leaves_an_agent_until_each_of_its_answers_is_read() {
    let done = |turn| ended_in("1", turn, AgentState::Finished, false);
    let begun = || queued("1", "dig");
    for (what, leaves, payloads) in [
        ("it is at work", true, vec![begun()]),
        ("nobody read it", true, vec![begun(), done("t1")]),
        (
            "it was read",
            false,
            vec![begun(), done("t1"), read("1", "t1")],
        ),
        (
            "it works again, and the first answer was read",
            true,
            vec![begun(), done("t1"), begun(), read("1", "t1")],
        ),
        (
            "one of two answers was read",
            true,
            vec![begun(), done("t1"), begun(), done("t2"), read("1", "t1")],
        ),
    ] {
        assert_eq!(leaves_agents(&log(payloads)), leaves, "{what}");
    }
}

/// A stop is no crash, so what it ended is not work that was cut off.
#[test]
fn an_agent_that_a_stop_ended_is_not_left() {
    let over = |reason| CommittedPayload::TurnFinished {
        turn_id: TurnId::from("turn_1"),
        reason,
        stopped_by: None,
    };
    let stopped = || ended_in("1", "t1", AgentState::Stopped, false);
    let ending = |reason| log(vec![queued("1", "dig"), stopped(), over(reason)]);
    assert!(!leaves_agents(&ending(TurnReason::Interrupted)));
    assert!(leaves_agents(&ending(TurnReason::Completed)));
    let running = log(vec![queued("1", "dig"), over(TurnReason::Interrupted)]);
    assert!(leaves_agents(&running));
}
