//! What a tree of sessions spent, read from their logs and asked about by their hooks.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    CommittedPayload, Error, Event, EventPayload, LimitReached, LimitSource, ModelRef, Result,
    SessionId, Spend, SpendLimit, Spending, counts_as_request,
};

use crate::child::ChildHost;
use crate::clock::millis_of;
use crate::events::Emitter;
use crate::metering::left_out;
use crate::session::Identity;
use crate::tree::{Bill, History, Tree};

/// The account of a tree, as one session of it asks.
pub(crate) struct SessionSpending {
    tree: Tree,
    session: SessionId,
}

impl SessionSpending {
    pub(crate) fn new(tree: Tree, session: SessionId) -> Self {
        Self { tree, session }
    }
}

impl fmt::Debug for SessionSpending {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionSpending")
            .field("session", &self.session)
            .finish_non_exhaustive()
    }
}

#[async_trait]
impl Spending for SessionSpending {
    fn limits(&self) -> Vec<SpendLimit> {
        self.tree.limits(&self.session)
    }

    async fn restore(&self) -> Result<()> {
        count_limited(&self.tree, &self.session).await
    }

    fn cost_micros(&self) -> Option<u64> {
        self.tree.used(&self.session).cost_micros
    }

    fn reached(&self) -> Option<LimitReached> {
        self.tree.limit_reached(&self.session)
    }

    fn reserve(&self, next: Option<Spend>) -> Option<LimitReached> {
        self.tree.reserve(&self.session, next)
    }
}

/// The cost limit that the person sets for a session, and its place in the log.
#[derive(Clone, Debug)]
pub(crate) struct Budget {
    pub(crate) tree: Tree,
    pub(crate) session: SessionId,
    pub(crate) identity: Identity,
    pub(crate) emitter: Emitter,
}

impl Budget {
    /// One of a session that nothing keeps to a limit.
    #[cfg(test)]
    pub(crate) fn nowhere() -> Self {
        Self {
            tree: Tree::new(),
            session: SessionId::from("sess_1"),
            identity: Identity::created(),
            emitter: Emitter::new(Arc::new(servo_agent_plugin_sdk::DiscardEvents)),
        }
    }

    /// Hold the session and everything below it to `cost_micros`, from the next request on.
    /// `None` is no limit.
    pub(crate) fn set(&self, cost_micros: Option<u64>) -> Result<()> {
        if !self.tree.choose_cost(&self.session, cost_micros) {
            return Err(Error::NotAvailable(
                "nothing here keeps a session to a budget: the budgeting plugin is off".to_owned(),
            ));
        }
        // One set before the first message waits for the record that names the session.
        if self.identity.written() {
            self.settle();
        }
        match self.emitter.failure() {
            Some(error) => Err(Error::Other(format!(
                "the session log could not be written: {error}"
            ))),
            None => Ok(()),
        }
    }

    /// Record what was set before the session had a log.
    pub(crate) fn settle(&self) {
        self.identity.in_order(|| {
            if let Some(cost_micros) = self.tree.take_unrecorded(&self.session) {
                self.emitter
                    .commit(CommittedPayload::BudgetChanged { cost_micros });
            }
        });
    }
}

/// The cost limit that the log says the person set last. What a fork copied is not the
/// fork's.
pub(crate) fn chosen(events: &[Event]) -> Option<Option<u64>> {
    let copied_through = crate::session::copied_through(events);
    events
        .iter()
        .rev()
        .take_while(|event| event.seq().is_none_or(|seq| seq > copied_through))
        .find_map(|event| match event.payload {
            EventPayload::BudgetChanged { cost_micros } => Some(cost_micros),
            _ => None,
        })
}

/// A session's stored log, read off the threads that drive sessions.
pub(crate) async fn stored_events(
    host: &Arc<dyn ChildHost>,
    session: &SessionId,
) -> Result<Vec<Event>> {
    let (host, session) = (Arc::clone(host), session.clone());
    tokio::task::spawn_blocking(move || host.stored(&session))
        .await
        .map_err(|error| Error::Other(format!("the session log could not be read: {error}")))?
}

/// Tell `tree` what `events`, the log of `session`, says it used and which sessions it
/// started.
///
/// What a fork copied is left out: the session it was copied from paid for that and
/// started those.
pub(crate) fn count(tree: &Tree, host: &Arc<dyn ChildHost>, session: &SessionId, events: &[Event]) {
    tree.read_with(host);
    let since = tree.run_since(session);
    let mut copied_through = 0;
    let mut history = History::default();
    let mut asked = None;
    let mut last_in_run = false;
    for event in events {
        if let EventPayload::SessionCreated { forked_from, .. } = &event.payload {
            copied_through = forked_from.as_ref().map_or(0, |from| from.seq);
        }
        if event.seq().is_some_and(|seq| seq <= copied_through) {
            continue;
        }
        let in_run = since
            .zip(event.ts().and_then(millis_of))
            .is_some_and(|(since, at)| at >= since);
        last_in_run = in_run;
        let spent = if in_run {
            &mut history.in_run
        } else {
            &mut history.before
        };
        match &event.payload {
            EventPayload::ModelRequest {
                attempt,
                provider,
                model,
                cache_ttl,
                ..
            } => {
                // The retries of one round are one request.
                spent.requests += u64::from(*attempt == 1);
                asked = Some((ModelRef::new(provider, model), *cache_ttl));
            }
            EventPayload::ModelResponse { usage, .. } => {
                if let Some((model, cache_ttl)) = asked.clone() {
                    spent.bills.push(Bill {
                        model,
                        usage: *usage,
                        cache_ttl,
                    });
                }
            }
            EventPayload::ModelSideRequest {
                purpose,
                provider,
                model,
                usage,
                cache_ttl,
                ..
            } => {
                spent.requests += u64::from(counts_as_request(Some(purpose)));
                spent.bills.push(Bill {
                    model: ModelRef::new(provider, model),
                    usage: *usage,
                    cache_ttl: *cache_ttl,
                });
            }
            EventPayload::ModelUnfinished { .. } => {
                spent.bills.extend(unfinished(&event.payload));
            }
            EventPayload::BudgetChanged { cost_micros } => history.chosen = Some(*cost_micros),
            EventPayload::ChildSpawned { child_id, spec, .. } => {
                tree.found(child_id, session, spec.limits.into());
            }
            _ => {}
        }
    }
    // Nothing was recorded for a request that was out when its process was killed.
    let killed = left_out(events).and_then(|payload| unfinished(&payload.into()));
    if last_in_run {
        history.in_run.bills.extend(killed);
    } else {
        history.before.bills.extend(killed);
    }
    tree.restore(session, history);
}

/// What a try used that `payload` records as cut off.
fn unfinished(payload: &EventPayload) -> Option<Bill> {
    match payload {
        EventPayload::ModelUnfinished {
            provider,
            model,
            usage,
            cache_ttl,
            ..
        } => Some(Bill {
            model: ModelRef::new(provider, model),
            usage: *usage,
            cache_ttl: *cache_ttl,
        }),
        _ => None,
    }
}

/// Read the logs of the sessions at and below `top` that this process has not had
/// open, so `tree` knows what they used.
///
/// One that cannot be read does not keep the others from being counted, and is the
/// error once they are.
pub(crate) async fn count_unread(tree: &Tree, top: &SessionId) -> Result<()> {
    let Some(host) = tree.reader() else {
        return Ok(());
    };
    let mut unreadable = BTreeMap::new();
    while let Some(session) = tree
        .unread(top)
        .into_iter()
        .find(|session| !unreadable.contains_key(session))
    {
        match stored_events(&host, &session).await {
            Ok(events) => count(tree, &host, &session, &events),
            Err(error) => {
                unreadable.insert(session, error);
            }
        }
    }
    match unreadable.pop_first() {
        Some((session, error)) => Err(Error::Other(format!(
            "could not read what session {session} used: {error}"
        ))),
        None => Ok(()),
    }
}

/// [`count_unread`] for everything a limit on `session` covers. With no limit nothing
/// is read, and neither does a limit on a run that began here need a log: what one holds
/// from before the run is not the run's, so a log that cannot be read is no reason to stop
/// it.
pub(crate) async fn count_limited(tree: &Tree, session: &SessionId) -> Result<()> {
    let on = |limit: &SpendLimit| limit.above.clone().unwrap_or_else(|| session.clone());
    let needs_logs = |limit: &&SpendLimit| {
        limit.source != LimitSource::Run || tree.run_since(&on(limit)).is_some()
    };
    match tree.limits(session).iter().rfind(needs_logs) {
        Some(highest) => count_unread(tree, &on(highest)).await,
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests;
