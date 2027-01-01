//! What each session of a tree used, and what it may use.
//!
//! A session's own use is kept once, on its own account, and what a session is
//! accountable for is added up from there: its own and that of everything below it.
//! There is no second total to fall out of step.
//!
//! What this process spent is kept apart from what a log says was used before, because
//! a limit on one run covers only the first, and with it what the log has of a run that
//! was cut off and goes on here. Which of the two something is was known
//! when it was counted: a session's log is counted once, at the latest as the session is
//! opened here and so before it can spend anything here. A total noted when the run
//! began would not tell them apart, since the logs of old agents are read later than
//! that.

use std::collections::HashMap;

use servo_agent_plugin_sdk::{
    CacheTtl, LimitReached, LimitSource, ModelRef, PriceTable, Pricing, SessionId, Spend, SpendCap,
    SpendLimit, Usage, cost_of_reply,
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
    /// What this process may spend on it.
    run: SpendCap,
    /// When the run under that cap began, if that was in another process. What the logs
    /// have since then counts as spent live.
    run_since: Option<u64>,
    /// What it was started with.
    given: SpendCap,
    /// Whether a plugin keeps it to its limits.
    kept: bool,
    /// What its config sets.
    configured: SpendCap,
    /// The cost limit that the person set for it, in millionths of a US dollar and `None`
    /// for no limit, which takes the place of the one in `configured`.
    chosen: Option<Option<u64>>,
    /// Whether `chosen` is still to be written to its log.
    unrecorded: bool,
    /// What its config says models charge. A session nobody opened here has none,
    /// and what it used is priced by the ones above it.
    prices: PriceTable,
    /// What its log held when this process met it.
    stored: Share,
    /// What it used in this process, since the run that began last here.
    live: Share,
    /// Whether some of either has no known price.
    unpriced: bool,
    /// What else counts for it and for none above it, and whether some of that has no price.
    carried: (Spend, bool),
    /// Its request that has no reply yet, as its estimated input. It is one request
    /// until it is sent, and none after, because `live` has it then.
    open: Option<Spend>,
    /// Whether what its log held when this process met it is in `stored`.
    counted: bool,
    /// Whether a log named it and nothing has read its own.
    unread: bool,
}

impl Account {
    fn share(&mut self, origin: Origin) -> &mut Share {
        match origin {
            Origin::Stored => &mut self.stored,
            Origin::Live => &mut self.live,
        }
    }
}

/// Part of what a session used.
#[derive(Debug, Default)]
struct Share {
    /// What its requests came to, at the prices in force.
    spent: Spend,
    /// What each reply used: the price of one depends on its size, so other prices
    /// cannot be applied to a sum.
    bills: Vec<Bill>,
}

/// Which share of an account something belongs to.
#[derive(Clone, Copy, Debug)]
enum Origin {
    Stored,
    Live,
}

/// What one try of a request used, and the model it went to.
#[derive(Clone, Debug)]
pub(crate) struct Bill {
    pub(crate) model: ModelRef,
    pub(crate) usage: Usage,
    /// How long the provider was asked to keep what the request wrote to its cache.
    pub(crate) cache_ttl: Option<CacheTtl>,
}

/// What a session's log says it used.
#[derive(Clone, Debug, Default)]
pub(crate) struct History {
    pub(crate) before: Spent,
    /// Since the run began that goes on now, when there is one.
    pub(crate) in_run: Spent,
    /// The cost limit that the person set last, as [`Accounts::choose`] takes it.
    pub(crate) chosen: Option<Option<u64>>,
}

/// What some requests in a log used.
#[derive(Clone, Debug, Default)]
pub(crate) struct Spent {
    pub(crate) requests: u64,
    pub(crate) bills: Vec<Bill>,
}

/// What a session and everything below it came to.
#[derive(Debug, Default)]
pub(super) struct Total {
    /// Of requests that were sent.
    pub(super) spent: Spend,
    /// The part of `spent` that this process sent.
    live: Spend,
    pub(super) unpriced: bool,
    /// Of requests with no reply yet: the ones reserved and not sent, and the
    /// estimated input of all of them.
    open: Spend,
}

impl Total {
    /// What `limit` covers of the requests that were sent.
    fn covered(&self, limit: &SpendLimit) -> Spend {
        if limit.source == LimitSource::Run {
            self.live
        } else {
            self.spent
        }
    }

    /// What `limit` is judged against: a reserved request is a used one.
    fn held(&self, limit: &SpendLimit) -> Spend {
        let mut held = self.covered(limit);
        held += Spend::new(self.open.requests, 0, 0);
        held
    }

    fn with_open(&self, limit: &SpendLimit) -> Spend {
        let mut all = self.covered(limit);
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

    /// Limit what is spent live on `session` and everything below it.
    pub(super) fn limit_run(&mut self, session: &SessionId, cap: SpendCap, since: Option<u64>) {
        let account = self.account(session);
        account.run = cap;
        account.run_since = since;
    }

    /// Limit what is spent from here on, by a run that begins in a session which has spent
    /// something in this process already. That is what was used before the run, so it goes
    /// with what the logs had.
    pub(super) fn limit_next_run(&mut self, session: &SessionId, cap: SpendCap) {
        let all: Vec<SessionId> = self
            .0
            .keys()
            .filter(|id| self.is_below(id, session))
            .cloned()
            .collect();
        for id in all {
            let account = self.account(&id);
            let live = std::mem::take(&mut account.live);
            account.stored.spent += live.spent;
            account.stored.bills.extend(live.bills);
        }
        self.limit_run(session, cap, None);
    }

    /// When the run began that `session` is part of, if another process began it.
    pub(super) fn run_since(&self, session: &SessionId) -> Option<u64> {
        self.up(session).find_map(|(_, account)| account.run_since)
    }

    /// Set what `session`'s config limits it to and what it says models charge.
    pub(super) fn configure(
        &mut self,
        session: &SessionId,
        cap: Option<SpendCap>,
        prices: PriceTable,
    ) {
        let account = self.account(session);
        account.kept = cap.is_some();
        account.configured = cap.unwrap_or_default();
        account.prices = prices;
        let below: Vec<SessionId> = self
            .0
            .keys()
            .filter(|id| self.is_below(id, session))
            .cloned()
            .collect();
        for id in below {
            self.account(&id).unpriced = false;
            for origin in [Origin::Stored, Origin::Live] {
                let share = self.account(&id).share(origin);
                share.spent = Spend::new(share.spent.requests, 0, 0);
                for bill in std::mem::take(&mut share.bills) {
                    self.charge(&id, bill, origin);
                }
            }
        }
    }

    /// Hold `session` and everything below it to this cost, in millionths of a US dollar,
    /// in place of what its config says. `None` is no limit. False when nothing would keep it
    /// to that.
    pub(super) fn choose(&mut self, session: &SessionId, cost_micros: Option<u64>) -> bool {
        let account = self.account(session);
        if !account.kept {
            return false;
        }
        if account.chosen != Some(cost_micros) {
            account.chosen = Some(cost_micros);
            account.unrecorded = true;
        }
        true
    }

    /// What was chosen and is in no log yet, for whoever writes it down now.
    pub(super) fn take_unrecorded(&mut self, session: &SessionId) -> Option<Option<u64>> {
        let account = self.account(session);
        let chosen = account.chosen;
        std::mem::take(&mut account.unrecorded)
            .then_some(chosen)
            .flatten()
    }

    /// Add what `session`'s log says it had used before this process opened it, once.
    pub(super) fn restore(&mut self, session: &SessionId, history: History) {
        let account = self.account(session);
        account.unread = false;
        if std::mem::replace(&mut account.counted, true) {
            return;
        }
        account.chosen = account.chosen.or(history.chosen);
        let shares = [
            (Origin::Stored, history.before),
            (Origin::Live, history.in_run),
        ];
        for (origin, spent) in shares {
            self.account(session).share(origin).spent += Spend::new(spent.requests, 0, 0);
            for bill in spent.bills {
                self.charge(session, bill, origin);
            }
        }
    }

    /// Count `before` for `session`, and for none above it.
    pub(super) fn carry(&mut self, session: &SessionId, before: Spend, is_unpriced: bool) {
        self.account(session).carried = (before, is_unpriced);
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
                limit.exceeded(self.total(on).with_open(limit), next)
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
        account.live.spent += Spend::new(1, 0, 0);
        if let Some(open) = &mut account.open {
            open.requests = 0;
        }
    }

    /// Add what a reply used, and take its request off the ones that wait for one.
    pub(super) fn answered(&mut self, session: &SessionId, bill: Bill) {
        self.close(session);
        self.charge(session, bill, Origin::Live);
    }

    /// Count a request made beside `session`'s conversation, which is answered already.
    /// The one its conversation may be waiting on stays as it is.
    pub(super) fn beside(&mut self, session: &SessionId, bill: Bill) {
        self.account(session).live.spent += Spend::new(1, 0, 0);
        self.charge(session, bill, Origin::Live);
    }

    /// Count what `session` used, and no request.
    pub(super) fn charge_live(&mut self, session: &SessionId, bill: Bill) {
        self.charge(session, bill, Origin::Live);
    }

    /// `session` waits for no reply. A request that was not sent is not counted.
    pub(super) fn close(&mut self, session: &SessionId) {
        self.account(session).open = None;
    }

    /// Every limit on `session`, its own first and then those of each session above
    /// it. The one on this run comes first for each, then what it was started with.
    pub(super) fn limits(&self, session: &SessionId) -> Vec<SpendLimit> {
        self.up(session)
            .flat_map(|(id, account)| {
                let above = (id != session).then_some(id);
                let mut configured = account.configured;
                let chosen = account.chosen.map(SpendCap::cost_micros);
                if chosen.is_some() {
                    configured.cost = None;
                }
                [
                    SpendLimit::for_run(above.cloned(), account.run),
                    SpendLimit::new(above.cloned(), true, account.given),
                    SpendLimit::new(above.cloned(), false, configured),
                    SpendLimit::chosen(above.cloned(), chosen.unwrap_or_default()),
                ]
                .into_iter()
                .filter(|limit| !limit.cap.is_empty())
            })
            .collect()
    }

    /// The first of those limits that is used up.
    pub(super) fn reached(&self, session: &SessionId) -> Option<LimitReached> {
        self.limits(session).iter().find_map(|limit| {
            let on = limit.above.as_ref().unwrap_or(session);
            limit.reached(self.total(on).held(limit))
        })
    }

    pub(super) fn total(&self, top: &SessionId) -> Total {
        let mut total = Total::default();
        if let Some(account) = self.0.get(top) {
            let (spent, is_unpriced) = account.carried;
            total.spent += spent;
            total.unpriced |= is_unpriced;
        }
        for (id, account) in &self.0 {
            // Up from each session rather than down from this one: a chain is as
            // long as the tree is deep, which is a handful.
            if self.is_below(id, top) {
                total.spent += account.stored.spent;
                total.spent += account.live.spent;
                total.live += account.live.spent;
                total.unpriced |= account.unpriced;
                total.open += account.open.unwrap_or_default();
            }
        }
        total
    }

    fn charge(&mut self, session: &SessionId, bill: Bill, origin: Origin) {
        let Usage {
            input_tokens,
            output_tokens,
            ..
        } = bill.usage;
        // A reply that says it used nothing did not say what it used, so it has no
        // cost to miss either.
        if input_tokens == 0 && output_tokens == 0 && bill.usage.charged_nano_usd.is_none() {
            return;
        }
        let price = self.price(session, &bill.model);
        let cost = cost_of_reply(bill.usage, bill.cache_ttl, price.as_ref());
        let account = self.account(session);
        account.unpriced |= cost.is_none();
        let cost = cost.unwrap_or_default();
        let share = account.share(origin);
        share.spent += Spend::new(0, input_tokens.saturating_add(output_tokens), cost);
        share.bills.push(bill);
    }

    /// What `model` charges `session`: what its own config says, else what that of
    /// the nearest session above it does.
    pub(super) fn price(&self, session: &SessionId, model: &ModelRef) -> Option<Pricing> {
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
