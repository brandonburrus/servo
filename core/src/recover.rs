//! Closing a turn the process died in the middle of.
//!
//! A session that was killed, or lost its terminal, leaves the log with an
//! unfinished turn: a model reply whose calls have no results, or a command
//! whose `tool.started` never got a `tool.finished`. Providers reject a
//! conversation like that, so before the next request the log is repaired with
//! the events the dead process would have written.
//!
//! The repair is a pure function of the log, which is what makes it testable and
//! what keeps it in agreement with [`crate::fold`]: the same events are appended
//! that a live interrupt would have committed.

use servo_protocol::{CallId, Event, EventPayload, TurnId, TurnReason};

/// The log as a store found it on disk, which is what a resume is built from.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StoredLog {
    pub events: Vec<Event>,
    /// Bytes dropped from a torn tail, so a reader can say a line was lost.
    pub dropped_bytes: u64,
}

impl StoredLog {
    #[must_use]
    pub fn new(events: Vec<Event>) -> Self {
        Self {
            events,
            dropped_bytes: 0,
        }
    }

    #[must_use]
    pub fn from_slice(events: &[Event]) -> Self {
        Self::new(events.to_vec())
    }
}

/// What the log needs appended to be resumable.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Recovery {
    /// The turn that never finished, if there was one.
    pub turn_id: Option<TurnId>,
    /// Payloads to commit, in order, to close it.
    pub repair: Vec<EventPayload>,
    /// The highest `seq` the log already used.
    pub last_seq: u64,
    /// The number the next minted id must be above.
    pub last_counter: u64,
}

impl Recovery {
    /// Whether the log needed anything appended.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.repair.is_empty()
    }
}

/// Read the events and say what closes the last turn.
///
/// Only the last turn is considered. An earlier turn without a `turn.finished`
/// is not recoverable — its calls ran or did not, and nothing in the log can say
/// which — but it also cannot be repaired by inventing results now, because the
/// conversation has moved past it.
#[must_use]
pub fn recovery(events: &[Event]) -> Recovery {
    let last_seq = events
        .iter()
        .filter_map(|event| event.seq)
        .max()
        .unwrap_or(0);
    let last_counter = events.iter().map(counter_of).max().unwrap_or(0);

    // The turn in flight is the last `turn.started`; if it was finished, there is
    // nothing to repair and the next turn is the whole story.
    let Some((turn_id, at)) =
        events
            .iter()
            .enumerate()
            .rev()
            .find_map(|(index, event)| match &event.payload {
                EventPayload::TurnStarted { turn_id } => Some((turn_id.clone(), index)),
                _ => None,
            })
    else {
        return Recovery {
            turn_id: None,
            repair: Vec::new(),
            last_seq,
            last_counter,
        };
    };

    let in_flight: Vec<&Event> = events[at..].iter().collect();
    let finished = in_flight.iter().any(|event| {
        matches!(
            &event.payload,
            EventPayload::TurnFinished { turn_id: id, .. } if *id == turn_id
        )
    });

    let mut recovery = Recovery {
        turn_id: Some(turn_id.clone()),
        repair: Vec::new(),
        last_seq,
        last_counter,
    };
    if finished {
        return recovery;
    }

    // The results the turn already has, in the order they were written. A
    // provider may reuse a call id within one turn, so a result answers one
    // occurrence of that id, not every occurrence: matching it against the
    // whole turn would close the turn with an unmatched call.
    let mut answered: Vec<&CallId> = in_flight
        .iter()
        .filter_map(|event| match &event.payload {
            EventPayload::ToolFinished { call_id, .. } => Some(call_id),
            _ => None,
        })
        .collect();

    // In the order the model asked for them, which is the order the live loop
    // would have answered them in.
    for call in calls(&in_flight) {
        if let Some(index) = answered.iter().position(|answered| **answered == call) {
            answered.remove(index);
            continue;
        }
        // Whether the command had started does not change the answer. It may have
        // produced output the dead process was holding, and a call that never
        // started produced none; either way the result is the same synthesized
        // interrupt the live path writes, which is what keeps the conversation
        // valid without claiming what happened in the shell.
        recovery.repair.push(EventPayload::ToolFinished {
            call_id: call.clone(),
            exit_code: None,
            signal: None,
            timed_out: false,
            interrupted: true,
            shell_reset: false,
            cwd: None,
            duration_ms: 0,
            output_inline: String::new(),
            output_path: None,
            output_bytes: 0,
            output_lines: 0,
            binary: false,
        });
    }

    recovery.repair.push(EventPayload::TurnFinished {
        turn_id,
        reason: TurnReason::Interrupted,
        stopped_by: None,
    });
    recovery
}

/// The tool calls the turn's replies announced, in order, with every repeat kept
/// so each occurrence is paired with its own result.
fn calls(events: &[&Event]) -> Vec<CallId> {
    let mut calls = Vec::new();
    for event in events {
        if let EventPayload::ModelResponse { tool_calls, .. } = &event.payload {
            calls.extend(tool_calls.iter().map(|call| call.call_id.clone()));
        }
    }
    calls
}

/// The number in `msg_7`/`req_7`/`turn_7`, so a resumed session does not reissue
/// an id it already used.
fn counter_of(event: &Event) -> u64 {
    let id = match &event.payload {
        EventPayload::UserMessage { msg_id, .. } | EventPayload::ModelResponse { msg_id, .. } => {
            msg_id.as_str()
        }
        EventPayload::TurnStarted { turn_id } | EventPayload::TurnFinished { turn_id, .. } => {
            turn_id.as_str()
        }
        EventPayload::ModelRequest { req_id, .. } => req_id.as_str(),
        EventPayload::ModelError { req_id, .. }
        | EventPayload::ModelRetry { req_id, .. }
        | EventPayload::ModelDelta { req_id, .. } => req_id.as_str(),
        _ => return 0,
    };
    id.rsplit('_')
        .next()
        .and_then(|n| n.parse().ok())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use servo_protocol::{
        BlobRef, ContentPart, FinishReason, Message, MsgId, ReqId, SessionId, Sha256Hex, ToolCall,
        Usage,
    };

    use super::*;

    fn committed(seq: u64, payload: EventPayload) -> Event {
        Event::committed(seq, "2026-12-09T10:00:00.000Z", payload)
    }

    fn started(turn: &str) -> EventPayload {
        EventPayload::TurnStarted {
            turn_id: TurnId::from(turn),
        }
    }

    fn finished(turn: &str, reason: TurnReason) -> EventPayload {
        EventPayload::TurnFinished {
            turn_id: TurnId::from(turn),
            reason,
            stopped_by: None,
        }
    }

    fn user(msg_id: &str) -> EventPayload {
        EventPayload::UserMessage {
            msg_id: MsgId::from(msg_id),
            content: vec![ContentPart::Text {
                text: "run it".to_owned(),
            }],
        }
    }

    fn reply(req_id: &str, msg_id: &str, calls: &[&str]) -> EventPayload {
        EventPayload::ModelResponse {
            req_id: ReqId::from(req_id),
            msg_id: MsgId::from(msg_id),
            text: String::new(),
            tool_calls: calls
                .iter()
                .map(|call_id| ToolCall {
                    call_id: CallId::from(*call_id),
                    name: "bash".to_owned(),
                    arguments_raw: r#"{"command":"ls","description":"list"}"#.to_owned(),
                })
                .collect(),
            finish_reason: FinishReason::new(FinishReason::TOOL_CALLS),
            usage: Usage::default(),
            latency_ms: 5,
            raw_blob: BlobRef::new("sha256:raw"),
            interrupted: false,
        }
    }

    fn tool_started(call_id: &str) -> EventPayload {
        EventPayload::ToolStarted {
            call_id: CallId::from(call_id),
            description: "list".to_owned(),
            command: "ls".to_owned(),
            timeout_s: 30,
            shell: None,
        }
    }

    fn tool_finished(call_id: &str) -> EventPayload {
        EventPayload::ToolFinished {
            call_id: CallId::from(call_id),
            exit_code: Some(0),
            signal: None,
            timed_out: false,
            interrupted: false,
            shell_reset: false,
            cwd: None,
            duration_ms: 3,
            output_inline: "a".to_owned(),
            output_path: None,
            output_bytes: 1,
            output_lines: 1,
            binary: false,
        }
    }

    fn created() -> EventPayload {
        EventPayload::SessionCreated {
            schema_version: 1,
            session_id: SessionId::from("sess_1"),
            parent_id: None,
            cwd: "/work".to_owned(),
            model: "m".to_owned(),
            provider: "p".to_owned(),
            api: "chat-completions".to_owned(),
            executor: "none".to_owned(),
            servo_version: "0.0.0".to_owned(),
            plugins: Vec::new(),
            system_prompt_sha256: Sha256Hex::new("abc"),
            system_prompt_blob: BlobRef::new("sha256:abc"),
        }
    }

    fn call_ids(repair: &[EventPayload]) -> Vec<String> {
        repair
            .iter()
            .filter_map(|payload| match payload {
                EventPayload::ToolFinished { call_id, .. } => Some(call_id.to_string()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_finished_turn_needs_nothing() {
        let events = vec![
            committed(1, created()),
            committed(2, user("msg_1")),
            committed(3, started("turn_2")),
            committed(4, reply("req_3", "msg_4", &[])),
            committed(5, finished("turn_2", TurnReason::Completed)),
        ];
        let recovery = recovery(&events);
        assert!(recovery.is_empty());
        assert_eq!(recovery.last_seq, 5);
    }

    #[test]
    fn a_log_without_a_turn_needs_nothing() {
        let events = vec![committed(1, created()), committed(2, user("msg_1"))];
        assert!(recovery(&events).is_empty());
    }

    #[test]
    fn an_unanswered_call_gets_an_interrupted_result() {
        let events = vec![
            committed(1, created()),
            committed(2, user("msg_1")),
            committed(3, started("turn_2")),
            committed(4, reply("req_3", "msg_4", &["call_a", "call_b"])),
            committed(5, tool_started("call_a")),
            committed(6, tool_finished("call_a")),
        ];
        let recovery = recovery(&events);

        assert!(!recovery.is_empty());
        assert_eq!(call_ids(&recovery.repair), ["call_b"]);
        assert_eq!(
            recovery.repair.last(),
            Some(&finished("turn_2", TurnReason::Interrupted))
        );
        // Every result is an interrupt, whether the command had started or not.
        for payload in &recovery.repair {
            if let EventPayload::ToolFinished { interrupted, .. } = payload {
                assert!(interrupted);
            }
        }
    }

    #[test]
    fn a_reused_call_id_gets_one_result_per_unanswered_occurrence() {
        let events = vec![
            committed(1, started("turn_1")),
            committed(2, reply("req_2", "msg_3", &["call_a"])),
            committed(3, tool_finished("call_a")),
            // A second reply in the same turn that reuses the id and asks for
            // one more call before the process died.
            committed(4, reply("req_4", "msg_5", &["call_a", "call_b"])),
        ];
        let recovery = recovery(&events);
        // The earlier result answers only the earlier occurrence of `call_a`.
        assert_eq!(call_ids(&recovery.repair), ["call_a", "call_b"]);
    }

    #[test]
    fn a_reused_call_id_answered_each_time_needs_no_result() {
        let events = vec![
            committed(1, started("turn_1")),
            committed(2, reply("req_2", "msg_3", &["call_a"])),
            committed(3, tool_finished("call_a")),
            committed(4, reply("req_4", "msg_5", &["call_a"])),
            committed(5, tool_finished("call_a")),
        ];
        let repair = recovery(&events).repair;
        assert_eq!(repair, vec![finished("turn_1", TurnReason::Interrupted)]);
    }

    #[test]
    fn a_reused_call_id_is_consumed_one_result_at_a_time() {
        let events = vec![
            committed(1, started("turn_1")),
            committed(2, reply("req_2", "msg_3", &["call_a"])),
            committed(3, tool_finished("call_a")),
            committed(4, reply("req_4", "msg_5", &["call_a"])),
            committed(5, tool_finished("call_a")),
            // A third reuse that never got a result.
            committed(6, reply("req_6", "msg_7", &["call_a"])),
        ];
        let recovery = recovery(&events);
        assert_eq!(call_ids(&recovery.repair), ["call_a"]);
    }

    #[test]
    fn only_the_last_turn_is_repaired() {
        let events = vec![
            committed(1, started("turn_1")),
            committed(2, reply("req_2", "msg_3", &["call_a"])),
            committed(3, started("turn_4")),
            committed(4, reply("req_5", "msg_6", &[])),
        ];
        let repair = recovery(&events).repair;
        assert!(call_ids(&repair).is_empty());
        assert_eq!(
            repair,
            vec![finished("turn_4", TurnReason::Interrupted)],
            "the earlier turn is left as it is"
        );
    }

    #[test]
    fn no_call_the_log_answers_is_answered_again() {
        let events = vec![
            committed(1, started("turn_1")),
            committed(2, reply("req_2", "msg_3", &["call_a", "call_b"])),
            committed(3, tool_started("call_a")),
            committed(4, tool_finished("call_a")),
            committed(5, tool_started("call_b")),
            committed(6, tool_finished("call_b")),
        ];
        let repair = recovery(&events).repair;
        assert_eq!(repair, vec![finished("turn_1", TurnReason::Interrupted)]);
    }

    #[test]
    fn the_folded_transcript_pairs_every_call_with_one_result() {
        // The invariant the whole repair exists for.
        let mut events = vec![
            committed(1, user("msg_1")),
            committed(2, started("turn_2")),
            committed(3, reply("req_3", "msg_4", &["call_a", "call_b"])),
            committed(4, tool_started("call_a")),
        ];
        let recovery = recovery(&events);
        assert_eq!(recovery.last_counter, 4);
        for payload in recovery.repair {
            let seq = events.len() as u64 + 1;
            events.push(committed(seq, payload));
        }

        let snapshot = crate::fold::fold(events);
        let calls: Vec<CallId> = snapshot
            .messages
            .iter()
            .flat_map(|message| match message {
                Message::Assistant { tool_calls, .. } => tool_calls
                    .iter()
                    .map(|call| call.call_id.clone())
                    .collect::<Vec<_>>(),
                _ => Vec::new(),
            })
            .collect();
        let results: Vec<CallId> = snapshot
            .messages
            .iter()
            .filter_map(|message| match message {
                Message::Tool { tool_call_id, .. } => Some(tool_call_id.clone()),
                _ => None,
            })
            .collect();

        assert_eq!(calls.len(), 2);
        assert_eq!(results.len(), calls.len());
        for call in &calls {
            assert_eq!(results.iter().filter(|result| *result == call).count(), 1);
        }
        assert_eq!(snapshot.turns[0].reason, Some(TurnReason::Interrupted));
    }
}
