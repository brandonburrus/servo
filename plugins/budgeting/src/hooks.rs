//! The hooks that keep a session inside its limits.
//!
//! Three points matter. A turn is refused where it starts, a request where it is
//! about to be sent, and a reply is where the spend becomes known.
//!
//! Requests, tokens, and cost are judged from the account the host keeps for the
//! whole tree of sessions, against the session's own limits, those of each session
//! above it, and those of the run. Turns are the session's alone, so they are counted
//! here, in the session's plugin state, which is rebuilt once from the session's own log
//! so a cap holds across a resume. The other totals kept beside them are what is judged
//! where a host keeps no account.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use async_trait::async_trait;
use servo_agent_sdk::protocol::TurnId;
use servo_agent_sdk::{
    LimitReached, LimitSource, ModelRequestAnswer, ModelRequestHook, ModelRequestInput,
    ModelResponseAnswer, ModelResponseHook, ModelResponseInput, PriceTable, Pricing, Result,
    SessionCtx, SpendKind, SpendLimit, Spending, StopKind, TurnStartAnswer, TurnStartHook,
    TurnStartInput,
};

use crate::UNCHECKABLE_PREFIX;
use crate::UNPRICED_CHOSEN_SUFFIX;
use crate::UNPRICED_COST_PREFIX;
use crate::UNPRICED_COST_SUFFIX;
use crate::UNPRICED_GIVEN_SUFFIX;
use crate::UNPRICED_RUN_SUFFIX;
use crate::ledger;
use crate::settings::Limits;
use crate::totals;
use crate::usage::Tally;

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

/// What one session is held to, as its hooks ask about it.
struct Bounds {
    /// The account the session shares with its tree, when the host keeps one.
    shared: Option<Arc<dyn Spending>>,
    /// The limits judged from the plugin's own totals: every one of the config's, or
    /// only the turns when the rest are the shared account's to judge.
    own: Limits,
    /// Every limit on what a request may use, whoever judges it.
    spend: Vec<SpendLimit>,
}

impl Bounds {
    /// The bounds of `ctx`'s session with everything used so far counted, or the
    /// words to stop with when that cannot be known.
    async fn of(config: &Config, ctx: &SessionCtx) -> Result<Self, String> {
        // With the host's account, only the turns are counted from the log here.
        let counts_here = match ctx.spending() {
            Some(_) => config.limits.turns.is_some(),
            None => config.limits.any(),
        };
        if counts_here {
            seed(config, ctx).await?;
        }
        let Some(shared) = ctx.spending() else {
            return Ok(Self {
                shared: None,
                own: config.limits,
                spend: vec![totals::own(&config.limits)],
            });
        };
        shared
            .restore()
            .await
            .map_err(|error| format!("{UNCHECKABLE_PREFIX} {error}"))?;
        Ok(Self {
            own: Limits {
                turns: config.limits.turns,
                ..Limits::default()
            },
            spend: shared.limits(),
            shared: Some(shared),
        })
    }

    fn reached(&self) -> Option<LimitReached> {
        self.shared.as_ref()?.reached()
    }
}

/// Whether how large a request is decides if it fits `limits`.
fn limit_size(limits: &[SpendLimit]) -> bool {
    limits.iter().any(|limit| limit.cap.limits_size())
}

/// What to call the ones of `limits` that a reply with no usage does not count toward,
/// when there are any. The config's keys, when one of them is from the config.
fn uncounted(limits: &[SpendLimit]) -> Option<&'static str> {
    let mut sized = limits.iter().filter(|limit| limit.cap.limits_size());
    let first = sized.clone().next()?;
    let source = if sized.any(|limit| limit.source == LimitSource::Config) {
        LimitSource::Config
    } else {
        first.source
    };
    Some(match source {
        LimitSource::Config => "budgeting.limits.tokens and budgeting.limits.cost",
        LimitSource::Given => "the limits the agent was started with",
        LimitSource::Run => "--max-tokens and --max-cost",
        LimitSource::Chosen => "the session's budget",
    })
}

/// What the plugin keeps for a session.
#[derive(Debug)]
struct Budget {
    /// The registration the totals were rebuilt from the log under, if any.
    seeded: Option<u64>,
    totals: Tally,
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
            totals: Tally::default(),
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
        None => Tally::default(),
        Some(home) => {
            let path = ledger::log_path(home, ctx.session_id().as_str());
            let read_path = path.clone();
            let prices = config.prices.clone();
            let read = tokio::task::spawn_blocking(move || match ledger::read(&read_path) {
                Ok(ledger) => Ok(Tally::from_ledger(&ledger, &prices)),
                // No file is a session that has not written anything yet.
                Err(error) if error.is_missing() => Ok(Tally::default()),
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
    let model = ctx.info().model?;
    config.prices.get(&model.provider, &model.model)
}

/// Why a cost cap in `limits` cannot be enforced for the session's current model, and
/// how a person goes on, when it cannot: the cap requires a known price, including an
/// explicit zero.
fn uncheckable_cost(
    config: &Config,
    ctx: &SessionCtx,
    limits: &[SpendLimit],
) -> Option<(String, &'static str)> {
    let limit = limits.iter().find(|limit| limit.cap.cost.is_some())?;
    if price_of(config, ctx).is_some() {
        return None;
    }
    let (suffix, hint) = match limit.source {
        LimitSource::Run => (UNPRICED_RUN_SUFFIX, RERUN_PRICED),
        LimitSource::Given => (UNPRICED_GIVEN_SUFFIX, PRICE_GIVEN),
        LimitSource::Chosen => (UNPRICED_CHOSEN_SUFFIX, PRICE_CHOSEN),
        LimitSource::Config => (UNPRICED_COST_SUFFIX, PRICE),
    };
    let reason = match ctx.info().model {
        Some(model) => format!(
            "{UNPRICED_COST_PREFIX}{}/{} has no known price {suffix}",
            model.provider, model.model
        ),
        None => format!("{UNPRICED_COST_PREFIX}no session model is known {suffix}"),
    };
    Some((reason, hint))
}

/// How a person goes on after a limit that was reached.
const RAISE: &str = "raise or remove the limit under budgeting.limits in your config, then \
                     resume the session with servo run -r";
/// No config holds a limit an agent was started with, and it keeps that limit.
const RESTART: &str = "start another agent with a higher limit, or with none";
/// A limit on the run is an option of that run and in no config.
const RERUN_REQUESTS: &str = "run it again with a higher --max-requests, or without it";
const RERUN_TOKENS: &str = "run it again with a higher --max-tokens, or without it";
const RERUN_COST: &str = "run it again with a higher --max-cost, or without it";
/// [`PRICE`] for a limit on the run.
const RERUN_PRICED: &str = "set a price for the model under \
                            providers.<id>.models.<model>.pricing, or run it again without \
                            --max-cost";
/// A budget that the person set is in the session's log and in no config.
const RAISE_CHOSEN: &str = "give the session a higher budget, or none, in the app that set it";
/// [`PRICE`] for that budget.
const PRICE_CHOSEN: &str = "set a price for the model under \
                            providers.<id>.models.<model>.pricing, or take the budget off the \
                            session in the app that set it";
/// [`PRICE`] for a limit an agent was started with.
const PRICE_GIVEN: &str = "set a price for the model under \
                           providers.<id>.models.<model>.pricing, or start another agent with no \
                           cost limit";
/// Raising a cost cap does nothing for a model with no price.
const PRICE: &str = "set a price for the model under providers.<id>.models.<model>.pricing or \
                     remove budgeting.limits.cost, then resume the session with servo run -r";
/// Nor for a log that could not be read.
const CHECK_LOG: &str = "check that the session log is readable, or remove the limits under \
                         budgeting.limits, then resume the session with servo run -r";

/// How a person goes on after `reached`.
fn hint(reached: &LimitReached) -> &'static str {
    match reached.source {
        LimitSource::Config => RAISE,
        LimitSource::Given => RESTART,
        LimitSource::Chosen => RAISE_CHOSEN,
        LimitSource::Run => match reached.kind {
            SpendKind::Requests => RERUN_REQUESTS,
            SpendKind::Tokens => RERUN_TOKENS,
            _ => RERUN_COST,
        },
    }
}

/// Every stop here is a limit, whether reached or impossible to check: the owner
/// set it and nothing runs past it.
fn stop_turn(reason: String, hint: &str) -> TurnStartAnswer {
    TurnStartAnswer::stop_for(StopKind::new(StopKind::LIMIT), reason, hint)
}

/// [`stop_turn`] before a request.
fn stop_request(reason: String, hint: &str) -> ModelRequestAnswer {
    ModelRequestAnswer::stop_for(StopKind::new(StopKind::LIMIT), reason, hint)
}

/// Refuses a turn once a limit is used up.
#[derive(Clone, Debug)]
pub(crate) struct CheckTurn(pub(crate) Arc<Config>);

#[async_trait]
impl TurnStartHook for CheckTurn {
    async fn call(&self, input: TurnStartInput, ctx: &SessionCtx) -> Result<TurnStartAnswer> {
        let bounds = match Bounds::of(&self.0, ctx).await {
            Ok(bounds) => bounds,
            Err(reason) => return Ok(stop_turn(reason, CHECK_LOG)),
        };
        let totals = ctx.with_state(|budget: &mut Budget| {
            budget.turn = Some(input.turn);
            budget.totals.clone()
        });
        if let Some(reason) = totals.reached(&bounds.own, true) {
            return Ok(stop_turn(reason, RAISE));
        }
        if let Some(reached) = bounds.reached() {
            return Ok(stop_turn(totals::reason(&reached), hint(&reached)));
        }
        if let Some((reason, hint)) = uncheckable_cost(&self.0, ctx, &bounds.spend) {
            return Ok(stop_turn(reason, hint));
        }
        Ok(TurnStartAnswer::Continue)
    }
}

/// Refuses a request once a limit is used up, or its own input would cross one,
/// and counts the ones it lets through.
#[derive(Clone, Debug)]
pub(crate) struct GateRequest(pub(crate) Arc<Config>);

#[async_trait]
impl ModelRequestHook for GateRequest {
    /// Runs after the hooks that rewrite the request, so what it measures is what
    /// will be sent.
    fn phase(&self) -> servo_agent_sdk::HookPhase {
        servo_agent_sdk::HookPhase::Late
    }

    async fn call(&self, input: ModelRequestInput, ctx: &SessionCtx) -> Result<ModelRequestAnswer> {
        let request = input.request;
        let config = &self.0;
        let bounds = match Bounds::of(config, ctx).await {
            Ok(bounds) => bounds,
            Err(reason) => return Ok(stop_request(reason, CHECK_LOG)),
        };
        let (totals, opens_turn) = ctx.with_state(|budget: &mut Budget| {
            // With no `TurnStart` seen there is no way to say the turn was counted,
            // so it counts again: the error that stops sooner.
            let opens = budget.turn.is_none() || budget.counted != budget.turn;
            (budget.totals.clone(), opens)
        });
        // Turns are judged where a turn starts. Here the turn is under way, and a
        // used-up turn limit means it is the last one allowed.
        if let Some(reason) = totals.reached(&bounds.own, false) {
            return Ok(stop_request(reason, RAISE));
        }
        if let Some(reached) = bounds.reached() {
            return Ok(stop_request(totals::reason(&reached), hint(&reached)));
        }
        if let Some((reason, hint)) = uncheckable_cost(config, ctx, &bounds.spend) {
            return Ok(stop_request(reason, hint));
        }
        let price = price_of(config, ctx);
        let predicts = config.predictive_stopping && limit_size(&bounds.spend);
        let estimate = predicts.then(|| totals::estimate_input_tokens(&request));
        // Only the input is known before the reply. The output is whatever the
        // model decides to write, so a request that fits can still overshoot,
        // and the check after that reply is what stops the one after it.
        let input = estimate.map(|estimate| {
            let ratio = ctx.with_state(|budget: &mut Budget| budget.ratio);
            totals::scaled(estimate, ratio)
        });
        if let Some(input) = input
            && let Some(reason) = totals.would_exceed(&bounds.own, input, price.as_ref())
        {
            return Ok(stop_request(reason, RAISE));
        }
        // Last, because it counts the request: the host gives it back when something
        // after this hook keeps it from being sent.
        let next = input.map(|input| totals::next_request(input, price.as_ref()));
        if let Some(shared) = &bounds.shared
            && let Some(reached) = shared.reserve(next)
        {
            return Ok(stop_request(totals::reason(&reached), hint(&reached)));
        }
        ctx.with_state(|budget: &mut Budget| {
            budget.totals.add_request(opens_turn);
            if opens_turn {
                budget.counted = budget.turn.clone();
            }
            budget.last_estimate = estimate;
        });
        Ok(ModelRequestAnswer::unchanged())
    }
}

/// Adds what a reply used to the totals.
#[derive(Clone, Debug)]
pub(crate) struct RecordReply(pub(crate) Arc<Config>);

#[async_trait]
impl ModelResponseHook for RecordReply {
    async fn call(
        &self,
        input: ModelResponseInput,
        ctx: &SessionCtx,
    ) -> Result<ModelResponseAnswer> {
        let reply = input.reply;
        let price = price_of(&self.0, ctx);
        // An endpoint that ignores `stream_options.include_usage` says zero, and a
        // real reply always read at least its prompt. Nothing else shows that the
        // `tokens` and `cost` caps are counting nothing, so say so, once per model.
        let limits = || match ctx.spending() {
            Some(shared) => uncounted(&shared.limits()),
            None => uncounted(&[totals::own(&self.0.limits)]),
        };
        if reply.usage.input_tokens == 0
            && reply.usage.output_tokens == 0
            && let Some(limits) = limits()
            && let Some(model) = ctx.info().model
        {
            let first = ctx.with_state(|budget: &mut Budget| {
                budget
                    .warned_no_usage
                    .insert((model.provider.clone(), model.model.clone()))
            });
            if first {
                ctx.warn(
                    &format!(
                        "{provider}/{model} reported no token usage, so {limits} cannot count its \
                         replies; turns and requests are still enforced",
                        provider = model.provider,
                        model = model.model,
                    ),
                    "use an endpoint that reports usage for this model, or remove the token and \
                     cost limits and rely on turns or requests",
                );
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
        Ok(ModelResponseAnswer::Continue)
    }
}

#[cfg(test)]
mod shared_tests;
#[cfg(test)]
mod tests;
