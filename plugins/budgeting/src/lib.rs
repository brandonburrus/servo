//! Session budgets: stop further turns and model requests once a limit the owner set
//! is reached.
//!
//! A limit on requests, tokens, or cost covers the session and everything below it, so
//! an agent is held to its own limits and to those of each session above it. Turns are
//! counted for each session alone. A resumed session carries what it had used, because
//! the totals are rebuilt from the event logs. A limit on one run counts only what that
//! run spends, so a session it resumes brings nothing toward it.
//!
//! The reply recorder runs even with no limit configured, so live usage and cache counts
//! stay recorded and a surface can read them. The request and turn-start gates are
//! registered only when the config sets a limit, and otherwise only for the sessions a
//! host asks them for: every one that another session started, because a limit above it
//! can come with a reload while it runs, and one whose run is limited. Without a limit
//! the gates let everything through and read no log.
//!
//! The model is never told its budget: budgets are the owner's concern, and a stop
//! ends the turn without adding anything to the conversation.

mod cost;
mod hooks;
mod ledger;
mod settings;
mod spending;
mod totals;
pub mod usage;

use std::sync::Arc;

use servo_agent_sdk::{Manifest, NarrowRule, Plugin, PluginConfig, PriceTable, Registry, Result};

use hooks::{CheckTurn, Config, GateRequest, RecordReply};
use settings::Settings;

/// The manifest id, which is also the top-level config key.
pub const PLUGIN_ID: &str = "budgeting";

/// How a stop reason opens when the budget could not be checked, as opposed to
/// being reached: the log could not be read, or a cost cap has no known price to
/// enforce.
const UNCHECKABLE_PREFIX: &str = "budget cannot be checked:";

/// How a stop reason opens specifically when a cost cap needs a price the
/// session's model does not have.
const UNPRICED_COST_PREFIX: &str = "budget cannot be checked: ";

/// How a stop reason ends when a cost cap cannot be priced.
const UNPRICED_COST_SUFFIX: &str = "for budgeting.limits.cost";

/// The same, when the cap is one an agent was started with.
const UNPRICED_GIVEN_SUFFIX: &str = "for the cost limit the agent was started with";

/// The same, when the cap is on the run.
const UNPRICED_RUN_SUFFIX: &str = "for --max-cost";

/// Settings a project layer may only keep or tighten.
const NARROW_RULES: &[NarrowRule] = &[
    NarrowRule::limit("limits.turns"),
    NarrowRule::limit("limits.requests"),
    NarrowRule::limit("limits.tokens"),
    NarrowRule::limit("limits.cost"),
    NarrowRule::default_on("predictive_stopping"),
];

/// The plugin handle for the composition root.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    Arc::new(Budgeting)
}

#[derive(Clone, Copy, Debug, Default)]
struct Budgeting;

#[async_trait::async_trait]
impl Plugin for Budgeting {
    fn manifest(&self) -> Manifest {
        // No `hook_timeout_s`: the first hook of a session reads its event log, but
        // that read is synchronous and never yields, so no timeout could interrupt it
        // (see `hooks::seed`), and a long one would only look like it covered the read.
        Manifest::new(
            PLUGIN_ID,
            env!("CARGO_PKG_VERSION"),
            "Session budgets: stops further turns and model requests at the turns, requests, \
             tokens, or cost limits the owner sets",
        )
        .with_narrow(NARROW_RULES)
    }

    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        let settings = Settings::read(config)?;
        let host = config.host();
        let shared = Arc::new(Config {
            generation: hooks::next_generation(),
            limits: settings.limits,
            predictive_stopping: settings.predictive_stopping,
            // Taken now: a price change reaches a session with a reload, like every
            // other setting.
            prices: host.extension::<PriceTable>().cloned().unwrap_or_default(),
            servo_home: host.servo_home().map(ToOwned::to_owned),
        });
        registry.limit_spending(shared.limits.cap());
        registry.spending_source(Arc::new(spending::Logs::new(Arc::clone(&shared))));
        let gates = |registry: &mut Registry| {
            registry.hook_turn_start(Arc::new(CheckTurn(Arc::clone(&shared))));
            registry.hook_model_request(Arc::new(GateRequest(Arc::clone(&shared))));
        };
        if shared.limits.any() {
            gates(registry);
        } else {
            registry.in_children(gates);
        }
        registry.hook_model_response(Arc::new(RecordReply(shared)));
        Ok(())
    }

    #[cfg(feature = "schema")]
    fn config_schema(&self) -> Option<serde_json::Value> {
        Some(servo_agent_sdk::settings_schema::<settings::Raw>())
    }
}

#[cfg(test)]
mod tests;
