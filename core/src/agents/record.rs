//! What a session's log says about the agents it started.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use servo_agent_plugin_sdk::{
    AgentState, ChildSpawnSpec, Event, EventPayload, Message, SessionId, TurnId, TurnReason,
};

use super::mail::Directed;
use crate::clock::millis_of;

/// One agent as the log leaves it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Recorded {
    pub(crate) number: u64,
    pub(crate) label: String,
    /// What it may do, with `task` as it was last told.
    pub(crate) spec: ChildSpawnSpec,
    pub(crate) session: Option<SessionId>,
    /// How it ended. `None` for one a crash cut off.
    pub(crate) state: Option<AgentState>,
    pub(crate) turn: Option<TurnId>,
    /// Its endings whose answer no message has carried yet, the oldest first. One that
    /// is continued before its answer is read can have several.
    pub(crate) owed: Vec<Owed>,
    pub(crate) started_at_ms: u64,
    pub(crate) ended_at_ms: Option<u64>,
}

/// An ending whose answer has not been told.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Owed {
    pub(crate) state: AgentState,
    pub(crate) turn: Option<TurnId>,
    /// The turn the ending before it was for, which this one's words come after.
    pub(crate) after: Option<TurnId>,
    /// It was given more to do since.
    pub(crate) continued: bool,
}

impl Recorded {
    /// Whether it ended because its worktree could not be made. Its branch holds what
    /// it was to start from, so it stays.
    pub(crate) fn unmade(&self) -> bool {
        self.state == Some(AgentState::Failed)
            && self.session.is_none()
            // A program has none, and ran when it had a turn.
            && self.turn.is_none()
            && self.spec.worktree.is_some()
    }
}

/// Where `path` is once the folder `from` is at `to`, or `None` when it is not in it.
#[must_use]
pub fn moved_path(path: &str, from: &str, to: &str) -> Option<String> {
    let below = Path::new(path).strip_prefix(from).ok()?;
    // `join` leaves a separator behind when there is nothing to add.
    Some(match below.as_os_str().is_empty() {
        true => to.to_owned(),
        false => Path::new(to).join(below).display().to_string(),
    })
}

fn follow(path: &mut String, from: &str, to: &str) {
    if let Some(there) = moved_path(path, from, to) {
        *path = there;
    }
}

/// Whether `events`, the log of a session that no process has open, leaves an agent undone:
/// one that was still at work, or one with an answer that no message has carried.
///
/// Whoever opens a session settles what was left before, so only what came after that counts.
/// A stop is no crash: what an agent had when a stop of the whole turn ended it is not owed.
#[must_use]
pub fn leaves_agents(events: &[Event]) -> bool {
    let events = own(events);
    let opened = events
        .iter()
        .rposition(|event| matches!(event.payload, EventPayload::SessionResumed { .. }));
    let since = &events[opened.unwrap_or(0)..];
    let was_stopped = since
        .iter()
        .rev()
        .find_map(|event| match &event.payload {
            EventPayload::TurnFinished { reason, .. } => Some(*reason == TurnReason::Interrupted),
            _ => None,
        })
        .unwrap_or(false);
    fold(since).values().any(|agent| {
        let is_owed = |owed: &Owed| !(was_stopped && owed.state == AgentState::Stopped);
        agent.state.is_none() || agent.owed.iter().any(is_owed)
    })
}

/// The agents `events` started, by number.
///
/// Records a fork copied are its source's history: the agents they name are the
/// source's, so they are passed over.
pub(crate) fn recorded(events: &[Event]) -> BTreeMap<u64, Recorded> {
    fold(own(events))
}

fn fold(events: &[Event]) -> BTreeMap<u64, Recorded> {
    let mut agents: BTreeMap<u64, Recorded> = BTreeMap::new();
    for event in events {
        let at = event.ts().and_then(millis_of);
        match &event.payload {
            EventPayload::AgentQueued { id, label, spec } => {
                let Ok(number) = id.parse() else { continue };
                let agent = agents.entry(number).or_insert_with(|| Recorded {
                    number,
                    label: label.clone(),
                    spec: spec.clone(),
                    session: None,
                    state: None,
                    turn: None,
                    owed: Vec::new(),
                    started_at_ms: at.unwrap_or_default(),
                    ended_at_ms: None,
                });
                let granted = agent.spec.granted.take();
                agent.spec = spec.clone();
                if agent.spec.granted.is_none() {
                    agent.spec.granted = granted;
                }
                agent.state = None;
                agent.ended_at_ms = None;
                for owed in &mut agent.owed {
                    owed.continued = true;
                }
            }
            EventPayload::ChildSpawned {
                child_id,
                spec,
                agent_id: Some(id),
                ..
            } => {
                if let Some(agent) = known(&mut agents, id) {
                    agent.session = Some(child_id.clone());
                    // What it was given rather than what it was asked for, which a
                    // continued agent is held to.
                    agent.spec.granted.clone_from(&spec.granted);
                }
            }
            EventPayload::AgentEnded {
                id,
                state,
                turn,
                reported,
                ..
            } => {
                if let Some(agent) = known(&mut agents, id) {
                    let after = agent.turn.clone();
                    // An ending with no turn leaves the last one that ran the last one.
                    if turn.is_some() {
                        agent.turn.clone_from(turn);
                    }
                    if !reported {
                        agent.owed.push(Owed {
                            state: *state,
                            turn: turn.clone(),
                            after,
                            continued: false,
                        });
                    }
                    agent.state = Some(*state);
                    agent.ended_at_ms = at;
                }
            }
            // What was recorded about where an agent works is read through the
            // parent's later moves.
            EventPayload::SessionMoved { from, to, .. } => {
                for agent in agents.values_mut() {
                    if let Some(cwd) = agent.spec.cwd.as_mut() {
                        follow(cwd, from, to);
                    }
                    if let Some(worktree) = agent.spec.worktree.as_mut() {
                        follow(&mut worktree.source, from, to);
                    }
                }
            }
            EventPayload::AgentReport { agents: told, .. } => {
                for told in told {
                    // It may have ended again between being read and this message.
                    if let Some(agent) = known(&mut agents, &told.id)
                        && let Some(at) = agent.owed.iter().position(|owed| owed.turn == told.turn)
                    {
                        agent.owed.remove(at);
                    }
                }
            }
            _ => {}
        }
    }
    agents
}

/// What a session wrote itself, without the records a fork copied from its source.
fn own(events: &[Event]) -> &[Event] {
    let copied_through = events
        .iter()
        .find_map(|event| match &event.payload {
            EventPayload::SessionCreated { forked_from, .. } => {
                Some(forked_from.as_ref().map_or(0, |from| from.seq))
            }
            _ => None,
        })
        .unwrap_or(0);
    let first = events
        .iter()
        .position(|event| event.seq().is_none_or(|seq| seq > copied_through));
    &events[first.unwrap_or(events.len())..]
}

/// What the owner told agents that no message has told the model of `events` yet.
pub(crate) fn undelivered(events: &[Event]) -> Vec<Directed> {
    let events = own(events);
    let told: BTreeSet<u64> = events
        .iter()
        .filter_map(|event| match &event.payload {
            EventPayload::AgentDirections { directed, .. } => Some(directed),
            _ => None,
        })
        .flatten()
        .copied()
        .collect();
    events
        .iter()
        .filter_map(|event| match &event.payload {
            EventPayload::AgentDirected {
                id,
                label,
                started,
                text,
            } => Some(Directed {
                seq: event.seq().filter(|seq| !told.contains(seq))?,
                id: id.clone(),
                label: label.clone(),
                started: *started,
                words: text.clone(),
            }),
            _ => None,
        })
        .collect()
}

/// The turn a session was in last, unless that is `ended`, whose ending is written down.
pub(crate) fn turn_since(events: &[Event], ended: Option<&TurnId>) -> Option<TurnId> {
    own(events)
        .iter()
        .rev()
        .find_map(started)
        .filter(|turn| Some(*turn) != ended)
        .cloned()
}

/// The last thing the model said for the ending `owed`.
pub(crate) fn words_for(events: &[Event], owed: &Owed) -> Option<String> {
    let events = own(events);
    let first = owed.after.as_ref().map_or(0, |turn| end_of(events, turn));
    let last = end_of(events, owed.turn.as_ref()?);
    servo_agent_plugin_sdk::Transcript::from_events_ref(events.get(first..last)?)
        .entries()
        .iter()
        .rev()
        .find_map(|entry| match &entry.message {
            Message::Assistant { .. } => Some(entry.message.text()),
            _ => None,
        })
        .filter(|text| !text.trim().is_empty())
}

/// Where `turn` is over: at the start of the next one, or at the end of the log. A turn
/// that is not there is over before the log begins.
fn end_of(events: &[Event], turn: &TurnId) -> usize {
    let mut starts = events
        .iter()
        .enumerate()
        .filter_map(|(at, event)| started(event).map(|started| (at, started)));
    if !starts.any(|(_, started)| started == turn) {
        return 0;
    }
    starts.next().map_or(events.len(), |(at, _)| at)
}

fn started(event: &Event) -> Option<&TurnId> {
    match &event.payload {
        EventPayload::TurnStarted { turn_id } => Some(turn_id),
        _ => None,
    }
}

fn known<'a>(agents: &'a mut BTreeMap<u64, Recorded>, id: &str) -> Option<&'a mut Recorded> {
    agents.get_mut(&id.parse().ok()?)
}

#[cfg(test)]
mod tests;
