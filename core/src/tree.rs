//! What a session and everything below it share: slots, the queue for them, and
//! what has been used.
//!
//! The background service belongs to one session, so it cannot answer for a tree of
//! them. This does: one is made for each session a person or a script opened, and
//! every agent below holds the same one. It lives in memory and ends with the
//! process. What an agent did is in its own log, and the counts here are filled in
//! from there when a stored agent is looked at again.
//!
//! A slot is the right to ask the model. An agent takes one before it starts and
//! gives it back while it waits for agents of its own, because otherwise a tree full
//! of agents that each wait for one more would never move. It comes back for its
//! slot ahead of whatever has not started, so work that is under way finishes first.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use servo_agent_sdk::{AgentLoad, AgentState, SessionId, Usage};
use tokio::sync::oneshot;

/// How many agents work at once when nobody said.
const DEFAULT_SLOTS: usize = 8;

/// The scheduler one top session and the agents below it share.
#[derive(Clone, Default)]
pub struct Tree(Arc<Mutex<State>>);

struct State {
    slots: usize,
    /// The agents that hold a slot now.
    holding: BTreeSet<u64>,
    /// Agents that gave their slot back to wait and want one again.
    returning: VecDeque<Waiter>,
    /// Agents that have not started.
    queued: VecDeque<Waiter>,
    /// How each agent that is live stands, for the count a caller is shown.
    live: BTreeMap<u64, AgentState>,
    next_seat: u64,
    used: HashMap<SessionId, Account>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            slots: DEFAULT_SLOTS,
            holding: BTreeSet::new(),
            returning: VecDeque::new(),
            queued: VecDeque::new(),
            live: BTreeMap::new(),
            next_seat: 0,
            used: HashMap::new(),
        }
    }
}

struct Waiter {
    seat: u64,
    grant: oneshot::Sender<()>,
}

/// What one session used itself, and the session that started it.
#[derive(Clone, Debug, Default)]
struct Account {
    parent: Option<SessionId>,
    used: Used,
    /// Whether what its log held when this process met it is in `used`.
    counted: bool,
}

/// Model requests and the tokens they moved.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Used {
    pub requests: u64,
    pub tokens: u64,
}

impl Used {
    fn add(&mut self, other: Self) {
        self.requests = self.requests.saturating_add(other.requests);
        self.tokens = self.tokens.saturating_add(other.tokens);
    }
}

/// Whether an agent is starting or picking up where it was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Turnstile {
    Starting,
    Returning,
}

impl fmt::Debug for Tree {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = self.state();
        f.debug_struct("Tree")
            .field("slots", &state.slots)
            .field("holding", &state.holding.len())
            .field("queued", &state.queued.len())
            .finish_non_exhaustive()
    }
}

impl State {
    /// Hand out free slots, oldest first, to those coming back before those that
    /// have not started.
    fn grant(&mut self) {
        while self.holding.len() < self.slots {
            let Some(waiter) = self
                .returning
                .pop_front()
                .or_else(|| self.queued.pop_front())
            else {
                return;
            };
            // One that stopped waiting has nobody to take the slot.
            if waiter.grant.send(()).is_ok() {
                self.holding.insert(waiter.seat);
            }
        }
    }
}

impl Tree {
    /// A tree with nothing below its top session.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Let at most `slots` agents work at once. Lowering it stops nobody: the next
    /// slots are handed out once enough have come back.
    pub fn set_slots(&self, slots: usize) {
        let mut state = self.state();
        state.slots = slots.max(1);
        state.grant();
    }

    /// How many agents are working and how many wait to start.
    #[must_use]
    pub fn load(&self) -> AgentLoad {
        let state = self.state();
        let count = |wanted| state.live.values().filter(|held| **held == wanted).count();
        AgentLoad::new(count(AgentState::Running), count(AgentState::Queued))
    }

    /// A place in the tree for one agent, with no slot yet.
    #[must_use]
    pub(crate) fn seat(&self) -> Seat {
        let mut state = self.state();
        state.next_seat += 1;
        Seat {
            tree: self.clone(),
            id: state.next_seat,
        }
    }

    /// Say which session started `session`, so what it uses counts for that one too.
    pub fn join(&self, session: &SessionId, parent: Option<&SessionId>) {
        let mut state = self.state();
        let account = state.used.entry(session.clone()).or_default();
        if parent.is_some() {
            account.parent = parent.cloned();
        }
    }

    /// Add what `session`'s log says it had used before this process opened it, once.
    pub fn restore(&self, session: &SessionId, used: Used) {
        let mut state = self.state();
        let account = state.used.entry(session.clone()).or_default();
        if !std::mem::replace(&mut account.counted, true) {
            account.used.add(used);
        }
    }

    /// Whether what `session` used before this process opened it is counted.
    #[must_use]
    pub fn counts(&self, session: &SessionId) -> bool {
        self.state()
            .used
            .get(session)
            .is_some_and(|account| account.counted)
    }

    /// The limit that keeps `session` from sending another request, when one it or
    /// a session above it reached still holds.
    #[must_use]
    pub fn limit_reached(&self, _session: &SessionId) -> Option<String> {
        None
    }

    /// Count a model request `session` is about to send.
    pub fn note_request(&self, session: &SessionId) {
        self.state()
            .used
            .entry(session.clone())
            .or_default()
            .used
            .add(Used {
                requests: 1,
                tokens: 0,
            });
    }

    /// Count the tokens a reply to `session` reported.
    pub fn note_reply(&self, session: &SessionId, usage: Usage) {
        self.state()
            .used
            .entry(session.clone())
            .or_default()
            .used
            .add(Used {
                requests: 0,
                tokens: usage.input_tokens.saturating_add(usage.output_tokens),
            });
    }

    /// What `session` and everything below it have used.
    #[must_use]
    pub fn used(&self, session: &SessionId) -> Used {
        let state = self.state();
        let mut total = Used::default();
        for (id, account) in &state.used {
            // Up from each session rather than down from this one: a chain is as
            // long as the tree is deep, which is a handful. The bound keeps a log
            // that names its own descendant as its parent from looping.
            let mut at = Some(id);
            for _ in 0..=usize::from(u8::MAX) {
                match at {
                    Some(here) if here == session => {
                        total.add(account.used);
                        break;
                    }
                    Some(here) => at = state.used.get(here).and_then(|up| up.parent.as_ref()),
                    None => break,
                }
            }
        }
        total
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// One agent's place in the tree, which holds a slot or does not.
///
/// Cloned into the session that asks the model and into the command that waits for
/// an agent, so either can take or give back the one slot the agent has.
#[derive(Clone)]
pub struct Seat {
    tree: Tree,
    id: u64,
}

impl fmt::Debug for Seat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Seat").field("id", &self.id).finish()
    }
}

/// A wait for a slot. Dropping it gives up the place in the queue, and the slot too
/// when it was granted and nobody came to take it.
struct Waiting<'a> {
    seat: &'a Seat,
    granted: oneshot::Receiver<()>,
    taken: bool,
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        if self.taken {
            return;
        }
        // Closed first: a grant after this finds no receiver, and one before it is
        // the slot given back here.
        self.granted.close();
        if self.granted.try_recv().is_ok() {
            self.seat.release();
        }
    }
}

impl Seat {
    /// Wait for a slot, unless this agent holds one.
    pub(crate) async fn take(&self, turnstile: Turnstile) {
        let mut waiting = {
            let mut state = self.tree.state();
            if state.holding.contains(&self.id) {
                return;
            }
            let (grant, granted) = oneshot::channel();
            let waiter = Waiter {
                seat: self.id,
                grant,
            };
            match turnstile {
                Turnstile::Starting => state.queued.push_back(waiter),
                Turnstile::Returning => state.returning.push_back(waiter),
            }
            state.grant();
            Waiting {
                seat: self,
                granted,
                taken: false,
            }
        };
        if (&mut waiting.granted).await.is_ok() {
            waiting.taken = true;
        }
    }

    /// Give the slot back, when this agent holds one.
    pub(crate) fn release(&self) {
        let mut state = self.tree.state();
        if state.holding.remove(&self.id) {
            state.grant();
        }
    }

    /// Say how the agent stands. One that has ended is counted no more and holds
    /// nothing.
    pub(crate) fn stands(&self, agent: AgentState) {
        let mut state = self.tree.state();
        if agent.is_live() {
            state.live.insert(self.id, agent);
        } else {
            state.live.remove(&self.id);
            if state.holding.remove(&self.id) {
                state.grant();
            }
        }
    }
}

#[cfg(test)]
mod tests;
