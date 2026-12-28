//! What a session came to, by its log.
//!
//! This is the one place that decides it, however a wait got here: a session that is
//! finished in its host, one whose host has ended, and one whose host crashed.

use std::collections::BTreeSet;

use serde::Serialize;
use servo_agent_core::HeldRun;
use servo_agent_core::connection::Waited;
use servo_agent_sdk::protocol::AnswerResult;
use servo_agent_sdk::{
    AssistantBlock, Event, EventPayload, QueueId, SessionId, StoppedBy, TurnId, TurnReason,
};

use crate::run::{MISFIT, exit_code, stop_lines};
use crate::sink::turn_failure;
use crate::style;
use crate::table::printable_json;

/// The exit code of a wait that gave up, as `timeout` has it.
const TIMED_OUT: u8 = 124;

/// How a session ended, and how `servo run` would have.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(super) struct Ending {
    pub(super) reason: &'static str,
    pub(super) exit_code: u8,
    /// What the last turn said last, unless it said nothing or failed.
    pub(super) answer: Option<String>,
    /// What became of an answer that was held to a schema.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) result: Option<AnswerResult>,
    /// Why its last turn failed, if it did.
    #[serde(skip)]
    pub(super) failure: Option<String>,
    /// What else there is to say of it on stderr.
    #[serde(skip)]
    pub(super) lines: Vec<String>,
}

impl Ending {
    /// The end of a wait that was given up.
    pub(super) fn timed_out() -> Self {
        Self::without_answer("timeout", TIMED_OUT)
    }

    fn without_answer(reason: &'static str, exit_code: u8) -> Self {
        Self {
            reason,
            exit_code,
            answer: None,
            result: None,
            failure: None,
            lines: Vec::new(),
        }
    }

    /// The end of a session that was cut off in the middle of its work.
    fn cut_off(session: &SessionId) -> Self {
        let lines = vec![
            style::error(format!("session {session} ended before it was finished")),
            style::hint(format!(
                "servo session resume {session} shows how far it came"
            )),
        ];
        Self {
            lines,
            ..Self::without_answer("error", 1)
        }
    }

    /// The one object `--json` prints.
    pub(super) fn json(&self, session: &SessionId) -> String {
        #[derive(Serialize)]
        struct Whole<'a> {
            session_id: &'a SessionId,
            #[serde(flatten)]
            ending: &'a Ending,
        }
        let whole = Whole {
            session_id: session,
            ending: self,
        };
        printable_json(serde_json::to_string(&whole).expect("it holds nothing but JSON"))
    }
}

/// What `session` came to by its `log`, once a wait for it came to `waited`. One without a
/// host has `Ended`.
///
/// A run that records its own end is asked for that first: only the run knows what a turn
/// after which it went on was to it, or that its time was up.
pub(super) fn of(session: &SessionId, log: &[Event], waited: &Waited) -> Ending {
    let through = match waited {
        Waited::Finished(Some(turn)) => through(log, turn),
        _ => log,
    };
    if let Some((before, reason, stopped_by, result)) = run_over(through) {
        return earned(last_turn(before).0, reason, stopped_by, result);
    }
    let gone = matches!(waited, Waited::Ended if cut_off(log)) || *waited == Waited::Lost;
    if gone {
        return Ending::cut_off(session);
    }
    let (turn, after) = last_turn(through);
    let Some(EventPayload::TurnFinished {
        reason, stopped_by, ..
    }) = after.first().map(|event| &event.payload)
    else {
        return Ending::without_answer("completed", 0);
    };
    let result = after.iter().find_map(|event| match &event.payload {
        EventPayload::RunResult { result } => Some(result),
        _ => None,
    });
    earned(turn, *reason, stopped_by.as_ref(), result)
}

/// How a session ends whose last events before the end of a turn are `turn`.
fn earned(
    turn: &[Event],
    reason: TurnReason,
    stopped_by: Option<&StoppedBy>,
    result: Option<&AnswerResult>,
) -> Ending {
    let turn = turn
        .iter()
        .rev()
        .take_while(|event| !matches!(event.payload, EventPayload::TurnStarted { .. }));
    if reason == TurnReason::Error {
        let why = { turn }.find_map(turn_failure);
        return Ending {
            failure: Some(why.unwrap_or("the turn failed").to_owned()),
            ..Ending::without_answer("error", 1)
        };
    }
    let misfit = result.is_some_and(|result| !result.valid);
    Ending {
        reason: match reason {
            TurnReason::Completed => "completed",
            TurnReason::Stopped => "stopped",
            TurnReason::Interrupted => "interrupted",
            _ => "error",
        },
        exit_code: match exit_code(reason, stopped_by) {
            0 if misfit => MISFIT,
            code => code,
        },
        answer: said(turn).filter(|answer| !answer.is_empty()),
        result: result.cloned(),
        failure: None,
        lines: stop_lines(reason, stopped_by, true),
    }
}

/// `log` up to the end of its last turn, and from there on.
fn last_turn(log: &[Event]) -> (&[Event], &[Event]) {
    let ends = |event: &Event| matches!(event.payload, EventPayload::TurnFinished { .. });
    log.split_at(log.iter().rposition(ends).unwrap_or(log.len()))
}

/// How a run came out: what came before its end, why it ended, and its checked answer.
type RunOver<'a> = (
    &'a [Event],
    TurnReason,
    Option<&'a StoppedBy>,
    Option<&'a AnswerResult>,
);

/// The run that recorded its end in `log`, unless the session went on after it.
fn run_over(log: &[Event]) -> Option<RunOver<'_>> {
    let (at, last) = log.iter().enumerate().rev().find(|(_, event)| {
        matches!(
            event.payload,
            EventPayload::RunStarted { .. }
                | EventPayload::RunEnded { .. }
                | EventPayload::TurnStarted { .. }
        )
    })?;
    match &last.payload {
        EventPayload::RunEnded {
            reason,
            stopped_by,
            result,
            ..
        } => Some((&log[..at], *reason, stopped_by.as_ref(), result.as_ref())),
        _ => None,
    }
}

/// `log` up to the turn after `turn`.
fn through<'a>(log: &'a [Event], turn: &TurnId) -> &'a [Event] {
    let ends = |event: &Event| matches!(&event.payload, EventPayload::TurnFinished { turn_id, .. } if turn_id == turn);
    let starts = |event: &Event| matches!(event.payload, EventPayload::TurnStarted { .. });
    let Some(ended) = log.iter().position(ends) else {
        return log;
    };
    let next = log[ended..].iter().position(starts);
    next.map_or(log, |next| &log[..ended + next])
}

/// What the model said last in the `turn` that is given backwards, if that was an answer.
fn said<'a>(mut turn: impl Iterator<Item = &'a Event>) -> Option<String> {
    turn.find_map(|event| match &event.payload {
        EventPayload::ModelResponse { blocks, .. } => Some(Some(
            blocks
                .iter()
                .filter_map(|block| match block {
                    AssistantBlock::Text(block) => Some(block.text.as_str()),
                    _ => None,
                })
                .collect(),
        )),
        // What was said last was not answered.
        EventPayload::UserMessage { .. }
        | EventPayload::OutsideMessage { .. }
        | EventPayload::DeveloperMessage { .. }
        | EventPayload::AgentReport { .. }
        | EventPayload::HookContext { .. }
        | EventPayload::AgentDirections { .. } => Some(None),
        _ => None,
    })?
}

/// Whether the log of a session that no host has leaves something undone: a run, a turn, a
/// message that waited, or an agent. The next host to open it settles that, and records that it did.
fn cut_off(log: &[Event]) -> bool {
    let mut turn = false;
    let mut queued: BTreeSet<&QueueId> = BTreeSet::new();
    let mut agents: BTreeSet<&str> = BTreeSet::new();
    for event in log {
        match &event.payload {
            EventPayload::SessionResumed { .. } => {
                turn = false;
                queued.clear();
                agents.clear();
            }
            EventPayload::TurnStarted { .. } => turn = true,
            EventPayload::TurnFinished { reason, .. } => {
                turn = false;
                // As a stop does it. What waited is for the owner to send.
                if *reason == TurnReason::Interrupted {
                    queued.clear();
                }
            }
            EventPayload::MessageQueued { queue_id, .. } => drop(queued.insert(queue_id)),
            EventPayload::MessageWithdrawn { queue_id, .. }
            | EventPayload::UserMessage {
                queue_id: Some(queue_id),
                ..
            }
            | EventPayload::OutsideMessage {
                queue_id: Some(queue_id),
                ..
            } => drop(queued.remove(queue_id)),
            EventPayload::AgentQueued { id, .. } => drop(agents.insert(id)),
            EventPayload::AgentEnded {
                id, reported: true, ..
            } => drop(agents.remove(id.as_str())),
            EventPayload::AgentReport { agents: named, .. } => {
                for agent in named {
                    agents.remove(agent.id.as_str());
                }
            }
            _ => {}
        }
    }
    // The run says itself when it is over, also of what no other record tells, such as a wake.
    turn || !queued.is_empty() || !agents.is_empty() || HeldRun::left_open(log).is_some()
}

#[cfg(test)]
mod tests;
