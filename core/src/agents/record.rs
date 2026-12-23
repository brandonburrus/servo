//! What a session's log says about the agents it started.

use std::collections::BTreeMap;

use servo_agent_sdk::{AgentState, ChildSpawnSpec, Event, EventPayload, SessionId, TurnId};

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
    /// It ended and no message has carried its answer yet.
    pub(crate) owed: bool,
    pub(crate) started_at_ms: u64,
    pub(crate) ended_at_ms: Option<u64>,
}

impl Recorded {
    /// Whether it ended because its worktree could not be made. Its branch holds what
    /// it was to start from, so it stays.
    pub(crate) fn unmade(&self) -> bool {
        self.state == Some(AgentState::Failed)
            && self.session.is_none()
            && self.spec.worktree.is_some()
    }
}

/// The agents `events` started, by number.
///
/// Records a fork copied are its source's history: the agents they name are the
/// source's, so they are passed over.
pub(crate) fn recorded(events: &[Event]) -> BTreeMap<u64, Recorded> {
    let copied_through = events
        .iter()
        .find_map(|event| match &event.payload {
            EventPayload::SessionCreated { forked_from, .. } => {
                Some(forked_from.as_ref().map_or(0, |from| from.seq))
            }
            _ => None,
        })
        .unwrap_or(0);
    let mut agents: BTreeMap<u64, Recorded> = BTreeMap::new();
    let own = events
        .iter()
        .filter(|event| event.seq().is_none_or(|seq| seq > copied_through));
    for event in own {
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
                    owed: false,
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
                    agent.state = Some(*state);
                    agent.turn.clone_from(turn);
                    agent.owed = !reported;
                    agent.ended_at_ms = at;
                }
            }
            EventPayload::AgentReport { agents: told, .. } => {
                for told in told {
                    if let Some(agent) = known(&mut agents, &told.id) {
                        agent.owed = false;
                    }
                }
            }
            _ => {}
        }
    }
    agents
}

fn known<'a>(agents: &'a mut BTreeMap<u64, Recorded>, id: &str) -> Option<&'a mut Recorded> {
    agents.get_mut(&id.parse().ok()?)
}

#[cfg(test)]
mod tests;
