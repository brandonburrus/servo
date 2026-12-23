//! What each session of a tree used, and what it may use.
//!
//! A session's own use is kept once, on its own account, and what a session is
//! accountable for is added up from there: its own and that of everything below it.
//! There is no second total to fall out of step.

use std::collections::HashMap;

use servo_agent_sdk::{
    LimitReached, ModelRef, PriceTable, Pricing, SessionId, Spend, SpendCap, SpendLimit, Usage,
};

/// As many sessions as can sit one below another. The bound keeps a log that names
/// its own descendant as its parent from looping.
const DEEPEST: usize = 256;

/// The accounts of a tree.
#[derive(Debug, Default)]
pub(super) struct Accounts(HashMap<SessionId, Account>);

#[derive(Debug, Default)]
struct Account {
    /// The session that started this one.
    parent: Option<SessionId>,
    /// What it was started with.
    given: SpendCap,
    /// What its config sets.
    configured: SpendCap,
    /// What its config says models charge. A session nobody opened here has none,
    /// and what it used is priced by the ones above it.
    prices: PriceTable,
    /// What its requests came to, at the prices in force.
    spent: Spend,
    /// Whether some of that has no known price.
    unpriced: bool,
    /// What each reply used: the price of one depends on its size, so other prices
    /// cannot be applied to a sum.
    bills: Vec<Bill>,
    /// Its request that has no reply yet, as its estimated input. It is one request
    /// until it is sent, and none after, because `spent` has it then.
    open: Option<Spend>,
    /// Whether what its log held when this process met it is in `spent`.
    counted: bool,
    /// Whether a log named it and nothing has read its own.
    unread: bool,
}

/// What one reply used, and the model that wrote it.
#[derive(Clone, Debug)]
pub(crate) struct Bill {
    pub(crate) model: ModelRef,
    pub(crate) usage: Usage,
}

/// What a session's log says it used.
#[derive(Clone, Debug, Default)]
pub(crate) struct History {
    pub(crate) requests: u64,
    pub(crate) bills: Vec<Bill>,
}

/// What a session and everything below it came to.
#[derive(Debug, Default)]
pub(super) struct Total {
    /// Of requests that were sent.
    pub(super) spent: Spend,
    pub(super) unpriced: bool,
    /// Of requests with no reply yet: the ones reserved and not sent, and the
    /// estimated input of all of them.
    open: Spend,
}

impl Total {
    /// What a limit is judged against: a reserved request is a used one.
    fn held(&self) -> Spend {
        let mut held = self.spent;
        held += Spend::new(self.open.requests, 0, 0);
        held
    }

    fn with_open(&self) -> Spend {
        let mut all = self.spent;
        all += self.open;
        all
    }
}

impl Accounts {
    /// Say which session started `session`, and with which limits.
    pub(super) fn join(
        &mut self,
        session: &SessionId,
        parent: Option<&SessionId>,
        given: SpendCap,
    ) {
        let account = self.account(session);
        account.given = given;
        if let Some(parent) = parent {
            account.parent = Some(parent.clone());
            self.account(parent);
        }
    }

    /// [`join`](Self::join) for a session that a log names, whose own log is still to
    /// be read unless this process had it open.
    pub(super) fn found(&mut self, session: &SessionId, parent: &SessionId, given: SpendCap) {
        self.join(session, Some(parent), given);
        let account = self.account(session);
        account.unread = !account.counted;
    }

    /// Set what `session`'s config limits it to and what it says models charge.
    pub(super) fn configure(&mut self, session: &SessionId, cap: SpendCap, prices: PriceTable) {
        let account = self.account(session);
        account.configured = cap;
        account.prices = prices;
        let below: Vec<SessionId> = self
            .0
            .keys()
            .filter(|id| self.is_below(id, session))
            .cloned()
            .collect();
        for id in below {
            let account = self.account(&id);
            account.spent = Spend::new(account.spent.requests, 0, 0);
            account.unpriced = false;
            for bill in std::mem::take(&mut account.bills) {
                self.charge(&id, bill);
            }
        }
    }

    /// Add what `session`'s log says it had used before this process opened it, once.
    pub(super) fn restore(&mut self, session: &SessionId, history: History) {
        let account = self.account(session);
        account.unread = false;
        if std::mem::replace(&mut account.counted, true) {
            return;
        }
        account.spent += Spend::new(history.requests, 0, 0);
        for bill in history.bills {
            self.charge(session, bill);
        }
    }

    /// The sessions at or below `top` whose logs are still to be read.
    pub(super) fn unread(&self, top: &SessionId) -> Vec<SessionId> {
        self.0
            .iter()
            .filter(|(id, account)| account.unread && self.is_below(id, top))
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// Count a request, unless a limit on `session` or on one above it leaves no
    /// room for it.
    pub(super) fn reserve(
        &mut self,
        session: &SessionId,
        next: Option<Spend>,
    ) -> Option<LimitReached> {
        let refused = self.reached(session).or_else(|| {
            let next = next?;
            self.limits(session).iter().find_map(|limit| {
                let on = limit.above.as_ref().unwrap_or(session);
                limit.exceeded(self.total(on).with_open(), next)
            })
        });
        if refused.is_none() {
            let estimate = next.unwrap_or_default();
            self.account(session).open = Some(Spend::new(1, estimate.tokens, estimate.cost));
        }
        refused
    }

    /// `session`'s request is on its way, whether or not anything reserved it.
    pub(super) fn sent(&mut self, session: &SessionId) {
        let account = self.account(session);
        account.spent += Spend::new(1, 0, 0);
        if let Some(open) = &mut account.open {
            open.requests = 0;
        }
    }

    /// Add what a reply used, and take its request off the ones that wait for one.
    pub(super) fn answered(&mut self, session: &SessionId, bill: Bill) {
        self.close(session);
        self.charge(session, bill);
    }

    /// Count a request made beside `session`'s conversation, which is answered already.
    /// The one its conversation may be waiting on stays as it is.
    pub(super) fn beside(&mut self, session: &SessionId, bill: Bill) {
        self.account(session).spent += Spend::new(1, 0, 0);
        self.charge(session, bill);
    }

    /// `session` waits for no reply. A request that was not sent is not counted.
    pub(super) fn close(&mut self, session: &SessionId) {
        self.account(session).open = None;
    }

    /// Every limit on `session`, its own first and then those of each session above
    /// it.
    pub(super) fn limits(&self, session: &SessionId) -> Vec<SpendLimit> {
        self.up(session)
            .flat_map(|(id, account)| {
                let above = (id != session).then_some(id);
                [(true, account.given), (false, account.configured)]
                    .into_iter()
                    .filter(|(_, cap)| !cap.is_empty())
                    .map(move |(given, cap)| SpendLimit::new(above.cloned(), given, cap))
            })
            .collect()
    }

    /// The first of those limits that is used up.
    pub(super) fn reached(&self, session: &SessionId) -> Option<LimitReached> {
        self.limits(session).iter().find_map(|limit| {
            let on = limit.above.as_ref().unwrap_or(session);
            limit.reached(self.total(on).held())
        })
    }

    pub(super) fn total(&self, top: &SessionId) -> Total {
        let mut total = Total::default();
        for (id, account) in &self.0 {
            // Up from each session rather than down from this one: a chain is as
            // long as the tree is deep, which is a handful.
            if self.is_below(id, top) {
                total.spent += account.spent;
                total.unpriced |= account.unpriced;
                total.open += account.open.unwrap_or_default();
            }
        }
        total
    }

    fn charge(&mut self, session: &SessionId, bill: Bill) {
        let Usage {
            input_tokens,
            output_tokens,
            ..
        } = bill.usage;
        // A reply that says it used nothing did not say what it used, so it has no
        // cost to miss either.
        if input_tokens == 0 && output_tokens == 0 {
            return;
        }
        let price = self.price(session, &bill.model);
        let cost = price.as_ref().map_or(0, |price| price.cost_of(bill.usage));
        let account = self.account(session);
        account.spent += Spend::new(0, input_tokens.saturating_add(output_tokens), cost);
        account.unpriced |= price.is_none();
        account.bills.push(bill);
    }

    /// What `model` charges `session`: what its own config says, else what that of
    /// the nearest session above it does.
    fn price(&self, session: &SessionId, model: &ModelRef) -> Option<Pricing> {
        self.up(session)
            .find_map(|(_, account)| account.prices.get(&model.provider, &model.model))
    }

    /// Whether `session` is `top` or below it.
    fn is_below(&self, session: &SessionId, top: &SessionId) -> bool {
        self.up(session).any(|(id, _)| id == top)
    }

    /// `session` and each session above it.
    fn up(&self, session: &SessionId) -> impl Iterator<Item = (&SessionId, &Account)> {
        let mut at = self.0.get_key_value(session);
        std::iter::from_fn(move || {
            let here = at?;
            at = here
                .1
                .parent
                .as_ref()
                .and_then(|parent| self.0.get_key_value(parent));
            Some(here)
        })
        .take(DEEPEST)
    }

    fn account(&mut self, session: &SessionId) -> &mut Account {
        self.0.entry(session.clone()).or_default()
    }
}
