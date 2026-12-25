//! What a session came to, by its log.
//!
//! This is the one place that decides it, however a wait got here: a session that is
//! finished in its host, one whose host has ended, and one whose host crashed.

use std::collections::BTreeSet;

use serde::Serialize;
use servo_agent_core::connection::Waited;
use servo_agent_sdk::protocol::AnswerResult;
use servo_agent_sdk::{
    AssistantBlock, Event, EventPayload, QueueId, SessionId, TurnId, TurnReason,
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
/// A run that records its own end is to be asked for that first, and by nobody but this.
pub(super) fn of(session: &SessionId, log: &[Event], waited: &Waited) -> Ending {
    let log = match waited {
        Waited::Finished(Some(turn)) => through(log, turn),
        Waited::Finished(None) => log,
        Waited::Ended if !cut_off(log) => log,
        Waited::Ended | Waited::Lost => return Ending::cut_off(session),
    };
    let last = log.iter().enumerate().rev();
    let last = last.map(|(at, event)| (at, &event.payload));
    let ended = last.filter_map(|(at, payload)| match payload {
        EventPayload::TurnFinished {
            reason, stopped_by, ..
        } => Some((at, *reason, stopped_by.as_ref())),
        _ => None,
    });
    let Some((at, reason, stopped_by)) = { ended }.next() else {
        return Ending::without_answer("completed", 0);
    };
    let (turn, after) = log.split_at(at);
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
    let result = after.iter().find_map(|event| match &event.payload {
        EventPayload::RunResult { result } => Some(result.clone()),
        _ => None,
    });
    let misfit = result.as_ref().is_some_and(|result| !result.valid);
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
        result,
        failure: None,
        lines: stop_lines(reason, stopped_by, true),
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
        | EventPayload::AgentReport { .. } => Some(None),
        _ => None,
    })?
}

/// Whether the log of a session that no host has leaves something undone: a turn, a message
/// that waited, or an agent. The next host to open it settles that, and records that it did.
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
    turn || !queued.is_empty() || !agents.is_empty()
}

#[cfg(test)]
mod tests;
