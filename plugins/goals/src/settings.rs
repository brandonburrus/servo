//! What `goals` is configured with.

#[cfg(feature = "schema")]
use schemars::JsonSchema;
use serde::Deserialize;
use servo_agent_plugin_sdk::{Error, NarrowRule, PluginConfig, Result};

/// The plugin id, which is also the config entry it is switched off under.
pub const ID: &str = "goals";

/// They say how much of the owner's money is spent without them, which no project decides.
pub(crate) const NARROW: &[NarrowRule] = &[NarrowRule::user_only("limits")];

/// How far a goal goes before Servo asks whether to go on. `/goal` can say otherwise for one.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Limits {
    /// What a goal may cost, its agents included, in US dollars.
    #[cfg_attr(feature = "schema", schemars(range(min = 0)))]
    pub(crate) cost: f64,
    /// How many turns Servo starts for it.
    #[cfg_attr(feature = "schema", schemars(range(min = 1)))]
    pub(crate) turns: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            cost: 5.0,
            turns: 50,
        }
    }
}

/// The block as written.
#[derive(Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Raw {
    /// How far a goal goes before Servo asks you whether to go on.
    limits: Limits,
}

impl Limits {
    /// # Errors
    ///
    /// A setting that the plugin does not have, or a value that it cannot have.
    pub(crate) fn read(config: &PluginConfig) -> Result<Self> {
        let Raw { limits } = config.parse()?;
        if micros(limits.cost).is_none() {
            return Err(Error::Invalid(format!(
                "{ID}.limits.cost is {}, and has to be above 0",
                limits.cost
            )));
        }
        if limits.turns == 0 {
            return Err(Error::Invalid(format!(
                "{ID}.limits.turns is 0, and has to be 1 or more"
            )));
        }
        Ok(limits)
    }
}

/// Dollars in millionths. `None` for what is no amount to spend.
pub(crate) fn micros(dollars: f64) -> Option<u64> {
    let micros = (dollars * 1_000_000.0).round();
    // Above this a price in dollars is a slip of the finger.
    (1.0..=1e15).contains(&micros).then_some(micros as u64)
}

#[cfg(test)]
mod tests;
