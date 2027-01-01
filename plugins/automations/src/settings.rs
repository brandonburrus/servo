//! The `automations` config entry.

#[cfg(feature = "schema")]
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;
use servo_agent_plugin_sdk::{Error, PluginConfig, Result, SpendLimits};

use crate::PLUGIN_ID;

/// What all automations together may cost in a day, in US dollars.
const DEFAULT_DAY_COST: u32 = 25;

/// The block as written.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Raw {
    /// What all automations together may cost in a day, in USD.
    #[cfg_attr(feature = "schema", schemars(with = "Option<f64>", extend("default" = DEFAULT_DAY_COST, "exclusiveMinimum" = 0)))]
    day_cost: Option<Value>,
}

/// The limit of a day for all automations, in millionths of a US dollar.
pub(crate) fn day_cost_micros(config: &PluginConfig) -> Result<u64> {
    let raw: Raw = config.parse()?;
    let cost = raw
        .day_cost
        .unwrap_or_else(|| Value::from(DEFAULT_DAY_COST));
    let micros = cost.as_f64().and_then(SpendLimits::micros_from_usd);
    micros.ok_or_else(|| {
        Error::Invalid(format!(
            "{PLUGIN_ID}.day_cost is {cost}, and must be an amount of US dollars above 0"
        ))
    })
}
