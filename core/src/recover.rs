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
//! that a live interrupt would have committed. A plugin command the dead process
//! was hosting is closed the same way, before the call that hosted it.

use servo_agent_sdk::{
    ApprovalBy, ApprovalDecision, ApprovalId, CallId, Event, EventPayload, InvocationId, MsgId,
    TurnId, TurnReason,
};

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

/// What opening the session found of the command the dead process was running.
///
/// This is the one thing about that turn the log cannot answer, and the one thing
/// a resumed model needs before it decides to run the command again: the result
/// it reads says only that the turn was interrupted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Leftover {
    /// It was still running, and was stopped at the resume.
    Stopped,
    /// It could not be confirmed stopped, so it may still be running: the process
    /// table could not be read, the recorded leader was gone, or a signalled group
    /// did not visibly exit. A record read this way was not signalled, and is kept
    /// for the next resume.
    LeftAlone,
    /// Its group was already gone: it ended while nothing was watching.
    Ended,
}

impl Leftover {
    fn note(self) -> &'static str {
        match self {
            Self::Stopped => {
                "servo was killed while this command ran. It was still running at the \
                 resume and was stopped, so whatever it did up to that point happened."
            }
            Self::LeftAlone => {
                "servo was killed while this command ran. It could not be confirmed \
                 stopped at the resume and may still be running, so what it did is unknown."
            }
            Self::Ended => {
                "servo was killed while this command ran. Its process was gone at the \
                 resume, so it may have finished."
            }
        }
    }
}

/// What a call reads when servo ended while asking whether to rerun it.
const UNANSWERED_APPROVAL_NOTE: &str = "The sandbox refused part of this command. servo ended \
    before the request to rerun it was answered, so it was not rerun. What it did \
    before the refusal happened.";

/// The note for a command the log says started, when opening the session found no
/// verdict about it at all: no record survived, or the record could not be
/// reconciled. Silence would read as "nothing happened" and invite a second run.
const NO_VERDICT_NOTE: &str = "servo was killed while this command ran. Its outcome is \
     unknown: it may have finished and it may still be running, so check before running \
     it again.";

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
    recovery_with(events, None)
}

/// The same repair, with what opening the session found of the command the dead
/// process was running. The log alone cannot say, so a caller that has asked the
/// executor passes the answer in, and the one call it can belong to says so.
///
/// A command a person ran is outside every turn, so it is closed whatever state
/// the last turn was in, after the turn's own repair.
#[must_use]
pub fn recovery_with(events: &[Event], leftover: Option<Leftover>) -> Recovery {
    let mut recovery = turn_recovery(events, leftover);
    close_shells(events, leftover, &mut recovery);
    recovery
}

fn turn_recovery(events: &[Event], leftover: Option<Leftover>) -> Recovery {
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
    // A command the dead process was hosting was written down with no account of
    // how it ended. Those close first: the call that hosted one gets its own
    // result below, and a result must not sit above the command it is about.
    //
    // This runs whether or not the turn was finished. A command the session ran
    // in the background outlives the call that started it, so a turn can be over
    // while the command is not, and a resume has to close it either way.
    let mut open: Vec<InvocationId> = Vec::new();
    for event in &in_flight {
        match &event.payload {
            EventPayload::CommandInvoked { invocation_id, .. } => open.push(invocation_id.clone()),
            EventPayload::CommandFinished { invocation_id, .. } => {
                if let Some(index) = open.iter().position(|id| id == invocation_id) {
                    open.remove(index);
                }
            }
            _ => {}
        }
    }
    for invocation_id in open {
        // The same exit code a live stop earns: it did not finish on its own.
        recovery.repair.push(EventPayload::CommandFinished {
            invocation_id,
            exit_code: 1,
            duration_ms: 0,
        });
    }

    if finished {
        return recovery;
    }

    // An approval nobody answered granted nothing, and the log says so before
    // the call it was about is closed.
    let mut pending: Vec<(&ApprovalId, &CallId)> = Vec::new();
    for event in &in_flight {
        match &event.payload {
            EventPayload::ApprovalRequested {
                approval_id,
                call_id,
                ..
            } => pending.push((approval_id, call_id)),
            EventPayload::ApprovalResolved { approval_id, .. } => {
                pending.retain(|(id, _)| *id != approval_id);
            }
            _ => {}
        }
    }
    for (approval_id, _) in &pending {
        recovery.repair.push(EventPayload::ApprovalResolved {
            approval_id: (*approval_id).clone(),
            decision: ApprovalDecision::Deny,
            by: ApprovalBy::Policy,
        });
    }

    // The results the turn already has, in the order they were written. A
    // provider may reuse a call id within one turn, so a result answers one
    // occurrence of that id, not every occurrence: matching it against the
    // whole turn would close the turn with an unmatched call.
    // A refused call counts: a `tool.vetoed` is the answer it got, and the
    // resumed turn must not answer it a second time.
    let mut answered: Vec<&CallId> = in_flight
        .iter()
        .filter_map(|event| match &event.payload {
            EventPayload::ToolFinished { call_id, .. }
            | EventPayload::ToolVetoed { call_id, .. } => Some(call_id),
            _ => None,
        })
        .collect();

    // In the order the model asked for them, which is the order the live loop
    // would have answered them in.
    let mut unanswered: Vec<CallId> = Vec::new();
    for call in calls(&in_flight) {
        if let Some(index) = answered.iter().position(|answered| **answered == call) {
            answered.remove(index);
            continue;
        }
        unanswered.push(call);
    }

    // The call the dead process was running, if it was running one: the last
    // thing the log says about the shell. Only that call can a record belong to,
    // because the loop starts one command at a time.
    let running = in_flight
        .iter()
        .rev()
        .find_map(|event| match &event.payload {
            EventPayload::ToolStarted { call_id, .. } => Some(Some(call_id.clone())),
            // A refused call never started, and a finished one is over: either way
            // the shell is not running anything.
            EventPayload::ToolFinished { .. } | EventPayload::ToolVetoed { .. } => Some(None),
            _ => None,
        })
        .flatten();
    // What became of it. A leftover is a verdict about the group; when there is
    // none, the log still says the command started, and that alone is worth
    // saying: it may have finished, and the resumed model must not assume it did
    // not.
    let note = running.as_ref().map(|running| {
        // Waiting on an answer, the command had already exited.
        if pending.iter().any(|(_, call)| *call == running) {
            UNANSWERED_APPROVAL_NOTE
        } else {
            leftover.map_or(NO_VERDICT_NOTE, Leftover::note)
        }
    });
    // The first unanswered occurrence of that id, not the last: the loop starts
    // one command at a time in the order the reply listed them, so a reply that
    // announced the same id twice ran the earlier occurrence first, and a crash
    // during it leaves both unanswered.
    let noted = note
        .and(running.as_ref())
        .and_then(|running| unanswered.iter().position(|call| call == running));

    for (index, call) in unanswered.into_iter().enumerate() {
        // A call that never started produced nothing, and a call the log says
        // started but nobody can settle gets the note above instead of an empty
        // result. Everything else is the same synthesized interrupt the live path
        // writes: it may have produced output the dead process was holding.
        let note = if Some(index) == noted { note } else { None };
        recovery.repair.push(EventPayload::ToolFinished {
            call_id: call.clone(),
            exit_code: None,
            signal: None,
            timed_out: false,
            interrupted: true,
            shell_reset: false,
            cwd: None,
            duration_ms: 0,
            output_bytes: note.map_or(0, |note| note.len() as u64),
            output_lines: u64::from(note.is_some()),
            output_inline: note.unwrap_or_default().to_owned(),
            output_path: None,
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

fn payloads(events: &[Event]) -> impl Iterator<Item = &EventPayload> {
    events.iter().map(|event| &event.payload)
}

/// What the log, or the repair so far, already says ended.
struct Settled<'a> {
    payloads: Vec<&'a EventPayload>,
}

impl Settled<'_> {
    fn invocation(&self, id: &InvocationId) -> bool {
        self.payloads.iter().any(|payload| {
            matches!(payload, EventPayload::CommandFinished { invocation_id, .. } if invocation_id == id)
        })
    }

    fn approval(&self, id: &ApprovalId) -> bool {
        self.payloads.iter().any(|payload| {
            matches!(payload, EventPayload::ApprovalResolved { approval_id, .. } if approval_id == id)
        })
    }
}

/// Close every command a person ran that the log started and never finished.
///
/// The result is the one a live interrupt writes, with the note a model's command
/// would get: the executor's verdict on the process group when there is one, which
/// can only belong to the last command the log started. Anything the command had
/// open is closed ahead of it: the plugin commands it was hosting, unless the
/// turn's repair already closed them, and a request to rerun it, which granted
/// nothing. The message a result becomes gets an id above everything the log used.
fn close_shells(events: &[Event], leftover: Option<Leftover>, recovery: &mut Recovery) {
    let open: Vec<(&CallId, &str)> = payloads(events)
        .filter_map(|payload| match payload {
            EventPayload::ShellStarted {
                shell_id, command, ..
            } if !payloads(events).any(|later| {
                matches!(later, EventPayload::ShellFinished { shell_id: done, .. } if done == shell_id)
            }) =>
            {
                Some((shell_id, command.as_str()))
            }
            _ => None,
        })
        .collect();

    for (index, (shell_id, command)) in open.iter().enumerate() {
        let (closing, waiting) = {
            let settled = Settled {
                payloads: payloads(events).chain(&recovery.repair).collect(),
            };
            let mut closing = Vec::new();
            let mut waiting = false;
            for payload in payloads(events) {
                match payload {
                    EventPayload::CommandInvoked {
                        call_id: Some(call_id),
                        invocation_id,
                        ..
                    } if call_id == *shell_id && !settled.invocation(invocation_id) => {
                        closing.push(EventPayload::CommandFinished {
                            invocation_id: invocation_id.clone(),
                            exit_code: 1,
                            duration_ms: 0,
                        });
                    }
                    EventPayload::ApprovalRequested {
                        approval_id,
                        call_id,
                        ..
                    } if call_id == *shell_id && !settled.approval(approval_id) => {
                        waiting = true;
                        closing.push(EventPayload::ApprovalResolved {
                            approval_id: approval_id.clone(),
                            decision: ApprovalDecision::Deny,
                            by: ApprovalBy::Policy,
                        });
                    }
                    _ => {}
                }
            }
            (closing, waiting)
        };
        recovery.repair.extend(closing);

        // A verdict is about one group, and the record it came from names no
        // command: it is the newest command's, since each one is closed or
        // reconciled before the next begins.
        let note = if waiting {
            UNANSWERED_APPROVAL_NOTE
        } else if index + 1 == open.len() {
            leftover.map_or(NO_VERDICT_NOTE, Leftover::note)
        } else {
            NO_VERDICT_NOTE
        };
        recovery.last_counter += 1;
        recovery.repair.push(EventPayload::ShellFinished {
            shell_id: (*shell_id).clone(),
            msg_id: MsgId::from(format!("msg_{}", recovery.last_counter)),
            command: (*command).to_owned(),
            exit_code: None,
            signal: None,
            timed_out: false,
            interrupted: true,
            duration_ms: 0,
            output_inline: note.to_owned(),
            output_path: None,
            output_bytes: note.len() as u64,
            output_lines: 1,
            binary: false,
        });
    }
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

/// The number in `msg_7`/`req_7`/`turn_7`/`shell_7`, so a resumed session does not reissue
/// an id it already used.
fn counter_of(event: &Event) -> u64 {
    // The one event that carries two ids: the command's own and the message it
    // became.
    if let EventPayload::ShellFinished {
        shell_id, msg_id, ..
    } = &event.payload
    {
        return number_in(shell_id.as_str()).max(number_in(msg_id.as_str()));
    }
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
        EventPayload::ApprovalRequested { approval_id, .. } => approval_id.as_str(),
        EventPayload::ShellStarted { shell_id, .. } => shell_id.as_str(),
        _ => return 0,
    };
    number_in(id)
}

fn number_in(id: &str) -> u64 {
    id.rsplit('_')
        .next()
        .and_then(|n| n.parse().ok())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use servo_agent_sdk::{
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
            steered: false,
        }
    }

    fn reply(req_id: &str, msg_id: &str, calls: &[&str]) -> EventPayload {
        EventPayload::ModelResponse {
            req_id: ReqId::from(req_id),
            msg_id: MsgId::from(msg_id),
            reasoning: None,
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
            thought_ms: None,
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
            depth: 0,
            cwd: "/work".to_owned(),
            model: "m".to_owned(),
            provider: "p".to_owned(),
            api: "chat_completions".to_owned(),
            executor: "none".to_owned(),
            servo_version: "0.0.0".to_owned(),
            plugins: Vec::new(),
            system_prompt_sha256: Sha256Hex::new("abc"),
            system_prompt_blob: BlobRef::new("sha256:abc"),
            reasoning_effort: None,
            forked_from: None,
        }
    }

    #[test]
    fn a_pending_approval_is_denied_and_its_call_says_what_happened() {
        let requested = EventPayload::ApprovalRequested {
            approval_id: ApprovalId::from("apr_7"),
            call_id: CallId::from("call_1"),
            kind: servo_agent_sdk::ESCALATION_KIND.to_owned(),
            detail: servo_agent_sdk::Escalation {
                exit_code: Some(1),
                denials: Vec::new(),
                grant: None,
            },
        };
        let events: Vec<Event> = [
            created(),
            started("turn_1"),
            user("msg_2"),
            reply("req_3", "msg_4", &["call_1"]),
            tool_started("call_1"),
            requested,
        ]
        .into_iter()
        .enumerate()
        .map(|(seq, payload)| committed(seq as u64 + 1, payload))
        .collect();

        let recovery = recovery(&events);

        assert_eq!(
            recovery.repair[0],
            EventPayload::ApprovalResolved {
                approval_id: ApprovalId::from("apr_7"),
                decision: ApprovalDecision::Deny,
                by: ApprovalBy::Policy,
            }
        );
        let EventPayload::ToolFinished { output_inline, .. } = &recovery.repair[1] else {
            panic!(
                "the call is answered after the approval: {:?}",
                recovery.repair
            );
        };
        assert_eq!(output_inline, UNANSWERED_APPROVAL_NOTE);
        assert_eq!(recovery.last_counter, 7, "the id is not minted again");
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

    /// A vetoed call is answered by its veto, so a crash after one leaves the
    /// model's call accounted for and nothing to re-answer.
    #[test]
    fn a_vetoed_call_is_not_answered_a_second_time() {
        let events = vec![
            committed(1, started("turn_1")),
            committed(2, reply("req_2", "msg_3", &["call_a"])),
            committed(
                3,
                EventPayload::ToolVetoed {
                    call_id: CallId::from("call_a"),
                    plugin: "guard".to_owned(),
                    reason: "no".to_owned(),
                },
            ),
        ];
        let recovery = recovery(&events);

        // Only the turn is left open; the call itself needs no repair.
        assert_eq!(recovery.repair.len(), 1, "{:?}", recovery.repair);
        assert!(call_ids(&recovery.repair).is_empty());
        assert_eq!(
            recovery.repair.last(),
            Some(&finished("turn_1", TurnReason::Interrupted))
        );
    }

    /// A plugin command the dead process was hosting has a `command.invoked` and
    /// no `command.finished`. Left that way, the resumed log keeps an invocation
    /// open forever, and the result of the call hosting it sits above a command
    /// that never ended.
    #[test]
    fn an_invocation_the_dead_process_was_hosting_is_closed_before_its_call() {
        let events = vec![
            committed(1, started("turn_1")),
            committed(2, reply("req_2", "msg_3", &["call_a"])),
            committed(3, tool_started("call_a")),
            committed(
                4,
                EventPayload::CommandInvoked {
                    call_id: Some(CallId::from("call_a")),
                    invocation_id: InvocationId::from("inv_1"),
                    name: "hello".to_owned(),
                    argv: Vec::new(),
                },
            ),
        ];
        let repair = recovery(&events).repair;

        assert_eq!(
            repair.first(),
            Some(&EventPayload::CommandFinished {
                invocation_id: InvocationId::from("inv_1"),
                exit_code: 1,
                duration_ms: 0,
            })
        );
        assert!(matches!(
            repair.get(1),
            Some(EventPayload::ToolFinished { call_id, .. }) if call_id.as_str() == "call_a"
        ));
        assert_eq!(
            repair.last(),
            Some(&finished("turn_1", TurnReason::Interrupted))
        );
    }

    /// A command the session ran in the background outlives the call that started
    /// it, so a turn can be over while its invocation is not. A resume after that
    /// has to close the invocation even though the turn needs no repair at all.
    #[test]
    fn an_invocation_a_finished_turn_left_open_is_closed() {
        let events = vec![
            committed(1, started("turn_1")),
            committed(2, reply("req_2", "msg_3", &["call_a"])),
            committed(3, tool_started("call_a")),
            committed(4, tool_finished("call_a")),
            committed(
                5,
                EventPayload::CommandInvoked {
                    call_id: None,
                    invocation_id: InvocationId::from("inv_1"),
                    name: "hello".to_owned(),
                    argv: Vec::new(),
                },
            ),
            committed(6, finished("turn_1", TurnReason::Completed)),
        ];
        let repair = recovery(&events).repair;

        // Nothing about the turn: it was finished, and a finished turn is not
        // repaired. Only the command is closed.
        assert_eq!(
            repair,
            vec![EventPayload::CommandFinished {
                invocation_id: InvocationId::from("inv_1"),
                exit_code: 1,
                duration_ms: 0,
            }]
        );
    }

    /// An invocation that did close needs nothing, and closing one twice would
    /// give the log two accounts of the same command.
    #[test]
    fn an_invocation_that_finished_is_not_closed_again() {
        let events = vec![
            committed(1, started("turn_1")),
            committed(2, reply("req_2", "msg_3", &["call_a"])),
            committed(3, tool_started("call_a")),
            committed(
                4,
                EventPayload::CommandInvoked {
                    call_id: Some(CallId::from("call_a")),
                    invocation_id: InvocationId::from("inv_1"),
                    name: "hello".to_owned(),
                    argv: Vec::new(),
                },
            ),
            committed(
                5,
                EventPayload::CommandFinished {
                    invocation_id: InvocationId::from("inv_1"),
                    exit_code: 0,
                    duration_ms: 3,
                },
            ),
        ];
        let repair = recovery(&events).repair;

        assert!(
            !repair
                .iter()
                .any(|payload| matches!(payload, EventPayload::CommandFinished { .. })),
            "{repair:?}"
        );
        assert!(matches!(
            repair.first(),
            Some(EventPayload::ToolFinished { call_id, .. }) if call_id.as_str() == "call_a"
        ));
    }

    fn result_of(repair: &[EventPayload], call_id: &str) -> (String, u64, u64) {
        repair
            .iter()
            .find_map(|payload| match payload {
                EventPayload::ToolFinished {
                    call_id: id,
                    output_inline,
                    output_bytes,
                    output_lines,
                    ..
                } if id.as_str() == call_id => {
                    Some((output_inline.clone(), *output_bytes, *output_lines))
                }
                _ => None,
            })
            .expect("the call has a result")
    }

    /// The log says the command started and never finished, and the executor
    /// says it was still running: the result the resumed model reads has to say
    /// so, or it will run the command a second time.
    #[test]
    fn the_command_that_was_still_running_says_it_was_stopped() {
        let events = vec![
            committed(1, started("turn_1")),
            committed(2, reply("req_2", "msg_3", &["call_a"])),
            committed(3, tool_started("call_a")),
        ];
        let repair = recovery_with(&events, Some(Leftover::Stopped)).repair;

        let (note, bytes, lines) = result_of(&repair, "call_a");
        assert!(note.contains("was stopped"), "{note}");
        assert_eq!(bytes, note.len() as u64);
        assert_eq!(lines, 1);
    }

    /// A verdict that could not be settled covers a failed process-table read and
    /// an exit that was never confirmed, so the note may not claim the command was
    /// running or that it was deliberately left alone. It says only that the stop
    /// could not be confirmed.
    #[test]
    fn a_command_that_could_not_be_confirmed_stopped_claims_no_more_than_that() {
        let events = vec![
            committed(1, started("turn_1")),
            committed(2, reply("req_2", "msg_3", &["call_a"])),
            committed(3, tool_started("call_a")),
        ];
        let repair = recovery_with(&events, Some(Leftover::LeftAlone)).repair;

        let (note, _, _) = result_of(&repair, "call_a");
        assert!(note.contains("could not be confirmed stopped"), "{note}");
        assert!(note.contains("may still be running"), "{note}");
        assert!(!note.contains("A process that may have been"), "{note}");
        assert!(!note.contains("left alone"), "{note}");
    }

    /// A call the turn never started produced nothing, so there is nothing to
    /// report even when a record was found.
    #[test]
    fn a_call_that_never_started_is_not_given_the_note() {
        let events = vec![
            committed(1, started("turn_1")),
            committed(2, reply("req_2", "msg_3", &["call_a"])),
        ];
        let repair = recovery_with(&events, Some(Leftover::Ended)).repair;

        let (note, bytes, lines) = result_of(&repair, "call_a");
        assert_eq!(note, "");
        assert_eq!((bytes, lines), (0, 0));
    }

    /// A record can outlive its own call: the command finished and the process
    /// was killed before the record was deleted. Nothing was running, so the
    /// result claims nothing.
    #[test]
    fn a_result_the_log_already_answered_is_not_given_the_note() {
        let events = vec![
            committed(1, started("turn_1")),
            committed(2, reply("req_2", "msg_3", &["call_a", "call_b"])),
            committed(3, tool_started("call_a")),
            committed(4, tool_finished("call_a")),
        ];
        let repair = recovery_with(&events, Some(Leftover::Ended)).repair;

        let (note, _, _) = result_of(&repair, "call_b");
        assert_eq!(note, "", "the log does not say call_b started");
    }

    /// One reply can announce the same id twice, and the loop runs them in order,
    /// so a crash during the first leaves both occurrences unanswered. The note
    /// belongs to the first, which is the one that actually started.
    #[test]
    fn the_note_goes_to_the_first_unanswered_occurrence_of_the_running_call() {
        let events = vec![
            committed(1, started("turn_1")),
            committed(2, reply("req_2", "msg_3", &["call_a", "call_a"])),
            committed(3, tool_started("call_a")),
        ];
        let repair = recovery_with(&events, Some(Leftover::Stopped)).repair;

        let notes: Vec<String> = repair
            .iter()
            .filter_map(|payload| match payload {
                EventPayload::ToolFinished {
                    call_id,
                    output_inline,
                    ..
                } if call_id.as_str() == "call_a" => Some(output_inline.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(notes.len(), 2);
        assert!(notes[0].contains("was stopped"), "{}", notes[0]);
        assert_eq!(notes[1], "", "the second occurrence never started");
    }

    /// The log says the command started, and nothing that outlived the process
    /// says what became of it: no record was written, or the record could not be
    /// reconciled. The result has to admit that rather than read as "nothing ran".
    #[test]
    fn a_started_call_with_no_verdict_says_its_outcome_is_unknown() {
        let events = vec![
            committed(1, started("turn_1")),
            committed(2, reply("req_2", "msg_3", &["call_a", "call_b"])),
            committed(3, tool_started("call_a")),
        ];
        let repair = recovery(&events).repair;

        let (note, bytes, lines) = result_of(&repair, "call_a");
        assert!(note.contains("outcome is unknown"), "{note}");
        assert!(note.contains("check before running it again"), "{note}");
        assert_eq!(bytes, note.len() as u64);
        assert_eq!(lines, 1);

        let (unstarted, bytes, lines) = result_of(&repair, "call_b");
        assert_eq!(unstarted, "", "a call that never started claims nothing");
        assert_eq!((bytes, lines), (0, 0));
    }

    /// A verdict still wins over the no-verdict note: the note is only for the
    /// case where nobody could settle the call.
    #[test]
    fn a_verdict_is_preferred_to_the_no_verdict_note() {
        let events = vec![
            committed(1, started("turn_1")),
            committed(2, reply("req_2", "msg_3", &["call_a"])),
            committed(3, tool_started("call_a")),
        ];
        let repair = recovery_with(&events, Some(Leftover::Ended)).repair;

        let (note, _, _) = result_of(&repair, "call_a");
        assert!(note.contains("may have finished"), "{note}");
        assert!(!note.contains("outcome is"), "{note}");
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

    fn shell_started(shell_id: &str, command: &str) -> EventPayload {
        EventPayload::ShellStarted {
            shell_id: CallId::from(shell_id),
            command: command.to_owned(),
            timeout_s: 120,
        }
    }

    fn shell_finished(shell_id: &str, msg_id: &str) -> EventPayload {
        EventPayload::ShellFinished {
            shell_id: CallId::from(shell_id),
            msg_id: MsgId::from(msg_id),
            command: "make".to_owned(),
            exit_code: Some(0),
            signal: None,
            timed_out: false,
            interrupted: false,
            duration_ms: 3,
            output_inline: "ok".to_owned(),
            output_path: None,
            output_bytes: 2,
            output_lines: 1,
            binary: false,
        }
    }

    /// A person's command between two turns, which the process died in.
    fn a_command_the_process_died_in() -> Vec<Event> {
        vec![
            committed(1, created()),
            committed(2, user("msg_1")),
            committed(3, started("turn_2")),
            committed(4, reply("req_3", "msg_4", &[])),
            committed(5, finished("turn_2", TurnReason::Completed)),
            committed(6, shell_started("shell_5", "make")),
        ]
    }

    /// The command a person ran has no turn to be closed with, so a log whose last
    /// turn is over still has an open start. It gets the result a live interrupt
    /// would have written, so the model does not read a conversation in which the
    /// person's command never ended, and the id it is given is one nothing used.
    #[test]
    fn a_persons_command_the_process_died_in_is_closed_as_interrupted() {
        let recovery = recovery(&a_command_the_process_died_in());

        assert_eq!(recovery.repair.len(), 1, "{:?}", recovery.repair);
        let EventPayload::ShellFinished {
            shell_id,
            msg_id,
            command,
            exit_code,
            signal,
            timed_out,
            interrupted,
            output_inline,
            output_bytes,
            output_lines,
            ..
        } = &recovery.repair[0]
        else {
            panic!("a result for the command: {:?}", recovery.repair);
        };
        assert_eq!(shell_id.as_str(), "shell_5");
        assert_eq!(command, "make");
        assert_eq!((*exit_code, *signal, *timed_out), (None, None, false));
        assert!(interrupted);
        assert_eq!(output_inline.as_str(), NO_VERDICT_NOTE);
        assert_eq!(*output_bytes, NO_VERDICT_NOTE.len() as u64);
        assert_eq!(*output_lines, 1);
        assert_eq!(msg_id.as_str(), "msg_6", "the next id above shell_5");
        assert_eq!(recovery.last_counter, 6, "and nothing mints it again");
    }

    /// What the executor found of the command's group is what the result says, the
    /// way it is for a model's command.
    #[test]
    fn a_persons_command_reports_what_became_of_its_process_group() {
        for (leftover, said) in [
            (Leftover::Stopped, "was stopped"),
            (Leftover::LeftAlone, "could not be confirmed stopped"),
            (Leftover::Ended, "may have finished"),
        ] {
            let recovery = recovery_with(&a_command_the_process_died_in(), Some(leftover));
            let EventPayload::ShellFinished { output_inline, .. } = &recovery.repair[0] else {
                panic!("a result for the command: {:?}", recovery.repair);
            };
            assert!(
                output_inline.contains(said),
                "{leftover:?}: {output_inline}"
            );
        }
    }

    /// A command that ended needs nothing, and closing it again would give the log
    /// two accounts of one command.
    #[test]
    fn a_persons_command_that_finished_is_not_closed_again() {
        let mut events = a_command_the_process_died_in();
        events.push(committed(7, shell_finished("shell_5", "msg_6")));
        let recovery = recovery(&events);
        assert!(recovery.is_empty(), "{:?}", recovery.repair);
        assert_eq!(
            recovery.last_counter, 6,
            "the ids the command used are counted, so none is issued twice"
        );
    }

    /// A session that has not had a turn can still have run a command, and its log
    /// has no `turn.started` to hang a repair on.
    #[test]
    fn a_persons_command_in_a_session_with_no_turn_is_closed() {
        let events = vec![
            committed(1, created()),
            committed(2, shell_started("shell_1", "pwd")),
        ];
        let recovery = recovery(&events);
        assert!(matches!(
            recovery.repair.as_slice(),
            [EventPayload::ShellFinished { shell_id, interrupted: true, .. }] if shell_id.as_str() == "shell_1"
        ));
        assert_eq!(recovery.turn_id, None, "no turn was open");
    }

    /// A request to rerun the command was open when the process died: it granted
    /// nothing, and the log says so before the command's own result, which says
    /// it was not rerun.
    #[test]
    fn a_persons_command_waiting_on_an_approval_is_denied_and_says_it_was_not_rerun() {
        let mut events = a_command_the_process_died_in();
        events.push(committed(
            7,
            EventPayload::ApprovalRequested {
                approval_id: ApprovalId::from("apr_7"),
                call_id: CallId::from("shell_5"),
                kind: servo_agent_sdk::ESCALATION_KIND.to_owned(),
                detail: servo_agent_sdk::Escalation {
                    exit_code: Some(1),
                    denials: Vec::new(),
                    grant: None,
                },
            },
        ));
        let recovery = recovery(&events);

        assert_eq!(
            recovery.repair[0],
            EventPayload::ApprovalResolved {
                approval_id: ApprovalId::from("apr_7"),
                decision: ApprovalDecision::Deny,
                by: ApprovalBy::Policy,
            }
        );
        let EventPayload::ShellFinished {
            output_inline,
            msg_id,
            ..
        } = &recovery.repair[1]
        else {
            panic!(
                "the command is closed after the approval: {:?}",
                recovery.repair
            );
        };
        assert_eq!(output_inline.as_str(), UNANSWERED_APPROVAL_NOTE);
        assert_eq!(msg_id.as_str(), "msg_8", "above apr_7");
    }

    /// A plugin command the person's command was hosting is closed once, before the
    /// result of the command that hosted it, whether or not a turn ever started to
    /// scan for it.
    #[test]
    fn an_invocation_a_persons_command_was_hosting_is_closed_once() {
        let invoked = EventPayload::CommandInvoked {
            call_id: Some(CallId::from("shell_1")),
            invocation_id: InvocationId::from("inv_1"),
            name: "context".to_owned(),
            argv: Vec::new(),
        };
        let closed = EventPayload::CommandFinished {
            invocation_id: InvocationId::from("inv_1"),
            exit_code: 1,
            duration_ms: 0,
        };
        for (name, turns) in [("with no turn", false), ("after a turn", true)] {
            let mut events = vec![committed(1, created())];
            if turns {
                events.push(committed(2, started("turn_2")));
                events.push(committed(3, finished("turn_2", TurnReason::Completed)));
            }
            let at = events.len() as u64;
            events.push(committed(at + 1, shell_started("shell_1", "context")));
            events.push(committed(at + 2, invoked.clone()));

            let repair = recovery(&events).repair;
            assert_eq!(repair.len(), 2, "{name}: {repair:?}");
            assert_eq!(repair[0], closed, "{name}");
            assert!(
                matches!(&repair[1], EventPayload::ShellFinished { .. }),
                "{name}: {repair:?}"
            );
        }
    }

    /// The repaired log folds to the message the live interrupt would have, so the
    /// resumed model is told what became of a command the person ran.
    #[test]
    fn a_repaired_persons_command_folds_to_an_interrupted_user_message() {
        let mut events = a_command_the_process_died_in();
        for payload in recovery_with(&events, Some(Leftover::Stopped)).repair {
            let seq = events.len() as u64 + 1;
            events.push(committed(seq, payload));
        }
        let snapshot = crate::fold::fold(events);
        let last = snapshot.messages.last().expect("a message").text();
        assert!(
            last.starts_with("<shell command=\"make\">\ninterrupted by user\nservo was killed"),
            "{last}"
        );
        assert_eq!(snapshot.last_message_id, Some(MsgId::from("msg_6")));
    }

    /// A store that hands over a slice rather than a vector is read the same way,
    /// with nothing dropped.
    #[test]
    fn a_stored_log_built_from_a_slice_keeps_its_events() {
        let log = StoredLog::from_slice(&[committed(1, started("turn_1"))]);
        assert_eq!(log.events.len(), 1);
        assert_eq!(log.dropped_bytes, 0);
    }
}
