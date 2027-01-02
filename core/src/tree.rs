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

mod accounts;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use servo_agent_plugin_sdk::{
    AgentLoad, AgentState, LimitReached, ModelRef, PriceTable, SessionId, Spend, SpendCap,
    SpendLimit, StatusContribution,
};
use tokio::sync::oneshot;

use crate::attached_env::AttachedEnv;
use crate::attention::Attention;
use crate::child::ChildHost;
use crate::sealed::Sealed;
use crate::storage::Room;
use accounts::Accounts;
pub(crate) use accounts::{Bill, History};

/// How many agents work at once when nobody said.
const DEFAULT_SLOTS: usize = 8;

/// The scheduler one top session and the agents below it share.
#[derive(Clone, Default)]
pub struct Tree(Sealed<Mutex<State>>);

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
    accounts: Accounts,
    /// What reads a stored session's log, known once a log named another session.
    reader: Option<Arc<dyn ChildHost>>,
    /// Where all of them reach the owner.
    attention: Attention,
    /// What all of them together may store.
    room: Option<Arc<Room>>,
    /// The surfaces that all of their commands reach the owner at.
    attached: AttachedEnv,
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
            accounts: Accounts::default(),
            reader: None,
            attention: Attention::default(),
            room: None,
            attached: AttachedEnv::default(),
        }
    }
}

struct Waiter {
    seat: u64,
    grant: oneshot::Sender<()>,
}

/// What a session and everything below it have used, as a listing shows it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Used {
    /// Model requests that were sent.
    pub requests: u64,
    /// Input and output tokens together.
    pub tokens: u64,
    /// Millionths of a US dollar. Absent when some of it has no known price.
    pub cost_micros: Option<u64>,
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

    /// Ask `statuses` whether they wait for the owner, instead of any set before.
    pub fn watch_statuses(&self, statuses: Vec<Arc<dyn StatusContribution>>) {
        self.attention().watch_statuses(statuses);
    }

    /// What tells the owner that something here wants their attention.
    pub(crate) fn attention(&self) -> Attention {
        self.state().attention.clone()
    }

    /// What the commands of all of them have of the surfaces that are attached.
    pub(crate) fn attached_env(&self) -> AttachedEnv {
        self.state().attached.clone()
    }

    /// Hold what all of them together store to what `room` answers.
    pub fn set_room(&self, room: Room) {
        self.state().room = Some(Arc::new(room));
    }

    /// Count what `session` stores too.
    pub fn stores(&self, session: &SessionId) {
        if let Some(room) = self.room() {
            room.joined(session);
        }
    }

    /// What all of them together may store, when their host limits that.
    pub(crate) fn room(&self) -> Option<Arc<Room>> {
        self.state().room.clone()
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

    /// Say which session started `session`, so what it uses counts for that one too,
    /// and which limits it was started with.
    pub fn join(&self, session: &SessionId, parent: Option<&SessionId>, given: SpendCap) {
        self.state().accounts.join(session, parent, given);
    }

    /// [`join`](Self::join) for a session that `parent`'s log names. What it used is
    /// unknown until its own log is read, which waits until someone asks.
    pub(crate) fn found(&self, session: &SessionId, parent: &SessionId, given: SpendCap) {
        self.state().accounts.found(session, parent, given);
    }

    /// Set what `session`'s config limits it and everything below it to, and what
    /// models charge. What was spent already is priced again. The cap is `None` when no
    /// plugin keeps the session to one.
    pub fn configure(
        &self,
        session: &SessionId,
        cap: impl Into<Option<SpendCap>>,
        prices: PriceTable,
    ) {
        self.state().accounts.configure(session, cap.into(), prices);
    }

    /// Hold `session` and everything below it to a cost that the person set for it, in
    /// millionths of a US dollar, in place of the one in its config. `None` is no limit.
    /// The answer is false, and nothing is held to it, when no plugin keeps the session to
    /// a limit.
    #[must_use]
    pub(crate) fn choose_cost(&self, session: &SessionId, cost_micros: Option<u64>) -> bool {
        self.state().accounts.choose(session, cost_micros)
    }

    /// The cost that was chosen and is in no log yet, once.
    pub(crate) fn take_unrecorded(&self, session: &SessionId) -> Option<Option<u64>> {
        self.state().accounts.take_unrecorded(session)
    }

    /// Limit what `session` and everything below it spend in this process to `cap`.
    /// What their logs say they had used before does not count toward it, so it is a
    /// limit on one run and not on the session.
    pub fn limit_run(&self, session: &SessionId, cap: SpendCap) {
        self.state().accounts.limit_run(session, cap, None);
    }

    /// [`limit_run`](Self::limit_run) for a run that begins now, whatever this process has
    /// spent on `session` before.
    pub(crate) fn limit_next_run(&self, session: &SessionId, cap: SpendCap) {
        self.state().accounts.limit_next_run(session, cap);
    }

    /// [`limit_run`](Self::limit_run) for a run that began at `since`, in milliseconds
    /// since the Unix epoch, and was cut off. What the logs say was used since then counts
    /// toward `cap` too, so it has to be set before any log is counted.
    pub(crate) fn limit_run_since(&self, session: &SessionId, cap: SpendCap, since: u64) {
        self.state().accounts.limit_run(session, cap, Some(since));
    }

    /// When the run began that `session` is part of, if another process began it.
    pub(crate) fn run_since(&self, session: &SessionId) -> Option<u64> {
        self.state().accounts.run_since(session)
    }

    /// Say what was used before for the work that `session` stands for. It counts toward the
    /// limits of `session` alone, because the logs of whoever used it are counted above it.
    pub(crate) fn carry(
        &self,
        session: &SessionId,
        requests: u64,
        tokens: u64,
        cost_micros: Option<u64>,
    ) {
        let cost = SpendCap::cost_micros(Some(cost_micros.unwrap_or_default()));
        let before = Spend::new(requests, tokens, cost.cost.unwrap_or_default());
        let is_unpriced = tokens > 0 && cost_micros.is_none();
        self.state().accounts.carry(session, before, is_unpriced);
    }

    /// Add what `session`'s log says it had used before this process opened it, once.
    pub(crate) fn restore(&self, session: &SessionId, history: History) {
        self.state().accounts.restore(session, history);
    }

    /// The sessions at or below `top` that a log names and whose own logs are still
    /// to be read.
    pub(crate) fn unread(&self, top: &SessionId) -> Vec<SessionId> {
        self.state().accounts.unread(top)
    }

    /// Read stored sessions through `host` from here on.
    pub(crate) fn read_with(&self, host: &Arc<dyn ChildHost>) {
        self.state().reader.get_or_insert_with(|| Arc::clone(host));
    }

    pub(crate) fn reader(&self) -> Option<Arc<dyn ChildHost>> {
        self.state().reader.clone()
    }

    /// Every limit a request of `session` has to fit: its own, then those of each
    /// session above it, nearest first.
    #[must_use]
    pub fn limits(&self, session: &SessionId) -> Vec<SpendLimit> {
        self.state().accounts.limits(session)
    }

    /// The limit that keeps `session` from sending another request, when one it or
    /// a session above it reached still holds.
    #[must_use]
    pub fn limit_reached(&self, session: &SessionId) -> Option<LimitReached> {
        self.state().accounts.reached(session)
    }

    /// Whether what `model` costs `session` can be counted, or need not be, because
    /// nothing limits it.
    pub(crate) fn counts_cost(&self, session: &SessionId, model: &ModelRef) -> bool {
        let accounts = &self.state().accounts;
        accounts.price(session, model).is_some()
            || accounts
                .limits(session)
                .iter()
                .all(|limit| limit.cap.cost.is_none())
    }

    /// Count a request `session` is about to send, or say which limit leaves no room
    /// for it. One step under the tree's one lock, so sessions that ask at once
    /// cannot pass a limit together.
    pub(crate) fn reserve(&self, session: &SessionId, next: Option<Spend>) -> Option<LimitReached> {
        self.state().accounts.reserve(session, next)
    }

    /// Follow one request of `session`, from before anything can reserve it.
    pub(crate) fn request<'a>(&'a self, session: &'a SessionId) -> OpenRequest<'a> {
        self.state().accounts.close(session);
        OpenRequest {
            tree: self,
            session,
        }
    }

    /// Count what `session` used in a request that is not counted as one of its own, such
    /// as a review of a command, or that is counted already.
    pub(crate) fn charge(&self, session: &SessionId, bill: Bill) {
        self.state().accounts.charge_live(session, bill);
    }

    /// Count a request made beside `session`'s conversation, such as a compaction
    /// summary, once it is answered. No limit is asked first.
    pub(crate) fn beside(&self, session: &SessionId, bill: Bill) {
        self.state().accounts.beside(session, bill);
    }

    /// What `session` and everything below it have used.
    #[must_use]
    pub fn used(&self, session: &SessionId) -> Used {
        let total = self.state().accounts.total(session);
        Used {
            requests: total.spent.requests,
            tokens: total.spent.tokens,
            // Before a first reply nothing says whether its model has a price.
            cost_micros: (total.spent.tokens > 0 && !total.unpriced)
                .then(|| total.spent.cost_micros()),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// One request, until its reply is in or it is given up.
///
/// Dropping it gives back a request that was reserved and never sent. No hook runs for
/// one of those, so the plugin that reserved it cannot.
pub(crate) struct OpenRequest<'a> {
    tree: &'a Tree,
    session: &'a SessionId,
}

impl OpenRequest<'_> {
    /// It is in the log and about to leave, so it counts from here on.
    pub(crate) fn sent(&self) {
        self.tree.state().accounts.sent(self.session);
    }

    /// Its reply is in, whole or cut short, and says what it used.
    pub(crate) fn answered(&self, bill: Bill) {
        self.tree.state().accounts.answered(self.session, bill);
    }
}

impl Drop for OpenRequest<'_> {
    fn drop(&mut self) {
        self.tree.state().accounts.close(self.session);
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
