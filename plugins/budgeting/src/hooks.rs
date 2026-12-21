//! The hooks that keep a session inside its limits.
//!
//! Three points matter. A turn is refused where it starts, a request where it is
//! about to be sent, and a reply is where the spend becomes known. The totals live
//! in the session's plugin state, rebuilt once from the session's own log so a cap
//! holds across a resume.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use async_trait::async_trait;
use servo_agent_sdk::protocol::TurnId;
use servo_agent_sdk::{
    Hook, HookEvent, HookOutcome, HookPoint, PriceTable, Pricing, Result, SessionCtx,
};

use crate::UNCHECKABLE_PREFIX;
use crate::UNPRICED_COST_PREFIX;
use crate::UNPRICED_COST_SUFFIX;
use crate::ledger;
use crate::settings::Limits;
use crate::totals::{self, Totals};

/// The next registration's generation: every `register` of the plugin takes one.
static GENERATIONS: AtomicU64 = AtomicU64::new(1);

/// A number no other registration of the plugin in this process has.
pub(crate) fn next_generation() -> u64 {
    GENERATIONS.fetch_add(1, Ordering::Relaxed)
}

/// What the hooks were registered with: fixed for the life of the plugin set.
#[derive(Clone, Debug)]
pub(crate) struct Config {
    /// Which registration these hooks belong to. A reload registers the plugin
    /// again and keeps the session's plugin state, which a plugin that registered
    /// no hook for a while did not keep up, so the state says which registration
    /// it was built under and is rebuilt from the log under any other.
    pub generation: u64,
    pub limits: Limits,
    pub predictive_stopping: bool,
    /// The prices in force (the config's, else the models.dev catalog's), taken when
    /// the plugin registered.
    pub prices: PriceTable,
    /// Where sessions are kept, when the host knows.
    pub servo_home: Option<PathBuf>,
}

/// What the plugin keeps for a session.
#[derive(Debug)]
struct Budget {
    /// The registration the totals were rebuilt from the log under, if any.
    seeded: Option<u64>,
    totals: Totals,
    /// The turn the last `TurnStart` announced.
    turn: Option<TurnId>,
    /// The turn already counted in `totals.turns`.
    counted: Option<TurnId>,
    /// The provider and model pairs already warned about as reporting no usage.
    warned_no_usage: BTreeSet<(String, String)>,
    /// How the byte estimate has compared with the provider's count, 1.0 until a
    /// reply measures it.
    ratio: f64,
    /// The estimate recorded for the request still waiting on its reply.
    last_estimate: Option<u64>,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            seeded: None,
            totals: Totals::default(),
            turn: None,
            counted: None,
            warned_no_usage: BTreeSet::new(),
            ratio: 1.0,
            last_estimate: None,
        }
    }
}

/// Rebuild the totals from the session's own log, once per registration.
///
/// Hook state is in memory, so a resumed session would otherwise start from zero
/// and a cap would hold only for one process. The log is the record of every
/// request the session sent, and it is read here, not asked of the host, because
/// the host's state ends with the process too.
///
/// Once per registration and not once per session: a `/reload` swaps the hooks and
/// keeps the plugin's state, so a reload that took the limits out and one that put
/// them back would otherwise judge the cap from totals that stopped counting at the
/// first, and price what was spent at the prices of the registration before. A
/// reload also forgets a request counted live that the loop then refused, which is
/// in no log.
///
/// A log that cannot be read is an `Err` with the words to stop the turn with: a
/// spend cap that lapses because its input was unreadable is worse than a turn that
/// stops. Nothing is marked seeded then, so the next call reads it again. The read
/// and parse run on the blocking pool, so a long log does not hold the runtime
/// thread and stall the surface.
async fn seed(config: &Config, ctx: &SessionCtx) -> Result<(), String> {
    if ctx.with_state(|budget: &mut Budget| budget.seeded == Some(config.generation)) {
        return Ok(());
    }
    // A host with no servo home keeps no sessions, so there is no log to read.
    let totals = match &config.servo_home {
        None => Totals::default(),
        Some(home) => {
            let path = ledger::log_path(home, ctx.session_id().as_str());
            let read_path = path.clone();
            let prices = config.prices.clone();
            let read = tokio::task::spawn_blocking(move || match ledger::read(&read_path) {
                Ok(ledger) => Ok(Totals::from_ledger(&ledger, &prices)),
                // No file is a session that has not written anything yet.
                Err(error) if error.is_missing() => Ok(Totals::default()),
                Err(error) => Err(format!(
                    "{UNCHECKABLE_PREFIX} could not read {}: {error}",
                    read_path.display()
                )),
            })
            .await;
            match read {
                Ok(Ok(totals)) => totals,
                Ok(Err(reason)) => return Err(reason),
                Err(error) => {
                    return Err(format!(
                        "{UNCHECKABLE_PREFIX} could not read {}: {error}",
                        path.display()
                    ));
                }
            }
        }
    };
    ctx.with_state(|budget: &mut Budget| {
        budget.totals = totals;
        budget.seeded = Some(config.generation);
        // What the live count knew about the turn in flight is not the log's, and the
        // next `TurnStart` says which turn is running. Counting the turn again is
        // the error that stops sooner.
        budget.turn = None;
        budget.counted = None;
    });
    Ok(())
}

/// What the session's current model charges, when the config or the catalog says.
fn price_of(config: &Config, ctx: &SessionCtx) -> Option<Pricing> {
    let model = ctx.model()?;
    config.prices.get(&model.provider, &model.model)
}

/// Why a cost cap cannot be enforced for the session's current model, when it
/// cannot: the cap requires a known price, including an explicit zero.
fn uncheckable_cost(config: &Config, ctx: &SessionCtx) -> Option<String> {
    if config.limits.cost.is_none() || price_of(config, ctx).is_some() {
        return None;
    }
    Some(match ctx.model() {
        Some(model) => format!(
            "{UNPRICED_COST_PREFIX}{}/{} has no known price {UNPRICED_COST_SUFFIX}",
            model.provider, model.model
        ),
        None => {
            format!("{UNPRICED_COST_PREFIX}no session model is known {UNPRICED_COST_SUFFIX}")
        }
    })
}

fn stop(reason: String) -> Result<HookOutcome> {
    Ok(HookOutcome::Stop { reason })
}

/// Refuses a turn once a limit is used up.
#[derive(Clone, Debug)]
pub(crate) struct CheckTurn(pub(crate) Arc<Config>);

#[async_trait]
impl Hook for CheckTurn {
    fn point(&self) -> HookPoint {
        HookPoint::TurnStart
    }

    async fn call(&self, event: &mut HookEvent<'_>, ctx: &SessionCtx) -> Result<HookOutcome> {
        let HookEvent::TurnStart { turn, .. } = event else {
            return Ok(HookOutcome::Continue);
        };
        if let Err(reason) = seed(&self.0, ctx).await {
            return stop(reason);
        }
        let totals = ctx.with_state(|budget: &mut Budget| {
            budget.turn = Some((*turn).clone());
            budget.totals
        });
        if let Some(reason) = totals.reached(&self.0.limits, true) {
            return stop(reason);
        }
        if let Some(reason) = uncheckable_cost(&self.0, ctx) {
            return stop(reason);
        }
        Ok(HookOutcome::Continue)
    }
}

/// Refuses a request once a limit is used up, or its own input would cross one,
/// and counts the ones it lets through.
#[derive(Clone, Debug)]
pub(crate) struct GateRequest(pub(crate) Arc<Config>);

#[async_trait]
impl Hook for GateRequest {
    fn point(&self) -> HookPoint {
        HookPoint::ModelRequest
    }

    /// Runs after the hooks that rewrite the request (see [`priority`]), so what it
    /// measures is what will be sent.
    ///
    /// [`priority`]: Hook::priority
    fn priority(&self) -> i32 {
        900
    }

    async fn call(&self, event: &mut HookEvent<'_>, ctx: &SessionCtx) -> Result<HookOutcome> {
        let HookEvent::ModelRequest { request } = event else {
            return Ok(HookOutcome::Continue);
        };
        let config = &self.0;
        if let Err(reason) = seed(config, ctx).await {
            return stop(reason);
        }
        let (totals, opens_turn) = ctx.with_state(|budget: &mut Budget| {
            // With no `TurnStart` seen there is no way to say the turn was counted,
            // so it counts again: the error that stops sooner.
            let opens = budget.turn.is_none() || budget.counted != budget.turn;
            (budget.totals, opens)
        });
        // Turns are judged where a turn starts. Here the turn is under way, and a
        // used-up turn limit means it is the last one allowed.
        if let Some(reason) = totals.reached(&config.limits, false) {
            return stop(reason);
        }
        if let Some(reason) = uncheckable_cost(config, ctx) {
            return stop(reason);
        }
        let price = price_of(config, ctx);
        let predicts = config.predictive_stopping
            && (config.limits.tokens.is_some() || config.limits.cost.is_some());
        let estimate = predicts.then(|| totals::estimate_input_tokens(request));
        if let Some(estimate) = estimate {
            let ratio = ctx.with_state(|budget: &mut Budget| budget.ratio);
            // Only the input is known before the reply. The output is whatever the
            // model decides to write, so a request that fits can still overshoot,
            // and the check after that reply is what stops the one after it.
            let input = totals::scaled(estimate, ratio);
            if let Some(reason) = totals.would_exceed(&config.limits, input, price.as_ref()) {
                return stop(reason);
            }
        }
        ctx.with_state(|budget: &mut Budget| {
            budget.totals.add_request(opens_turn);
            if opens_turn {
                budget.counted = budget.turn.clone();
            }
            budget.last_estimate = estimate;
        });
        Ok(HookOutcome::Continue)
    }
}

/// Adds what a reply used to the totals.
#[derive(Clone, Debug)]
pub(crate) struct RecordReply(pub(crate) Arc<Config>);

#[async_trait]
impl Hook for RecordReply {
    fn point(&self) -> HookPoint {
        HookPoint::ModelResponse
    }

    async fn call(&self, event: &mut HookEvent<'_>, ctx: &SessionCtx) -> Result<HookOutcome> {
        let HookEvent::ModelResponse { reply } = event else {
            return Ok(HookOutcome::Continue);
        };
        let price = price_of(&self.0, ctx);
        // An endpoint that ignores `stream_options.include_usage` says zero, and a
        // real reply always read at least its prompt. Nothing else shows that the
        // `tokens` and `cost` caps are counting nothing, so say so, once per model.
        let limits = &self.0.limits;
        if reply.usage.input_tokens == 0
            && reply.usage.output_tokens == 0
            && (limits.tokens.is_some() || limits.cost.is_some())
            && let Some(model) = ctx.model()
        {
            let first = ctx.with_state(|budget: &mut Budget| {
                budget
                    .warned_no_usage
                    .insert((model.provider.clone(), model.model.clone()))
            });
            if first {
                ctx.warn(&format!(
                    "{provider}/{model} reported no token usage, so budgeting.limits.tokens and \
                     budgeting.limits.cost cannot count its replies; turns and requests are \
                     still enforced",
                    provider = model.provider,
                    model = model.model,
                ));
            }
        }
        ctx.with_state(|budget: &mut Budget| {
            budget.totals.add_reply(reply.usage, price.as_ref());
            // The estimate belongs to the request this reply answers, and is spent
            // by it. A reply that reports no input tokens measured nothing.
            if let Some(estimate) = budget.last_estimate.take()
                && let Some(ratio) = totals::calibration(reply.usage.input_tokens, estimate)
            {
                budget.ratio = ratio;
            }
        });
        Ok(HookOutcome::Continue)
    }
}

#[cfg(test)]
mod tests;
