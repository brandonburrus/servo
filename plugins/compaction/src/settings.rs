//! What `compaction` is configured with.

#[cfg(feature = "schema")]
use schemars::JsonSchema;
use serde::de::Error as _;
use serde::{Deserialize, Deserializer};
use servo_agent_plugin_sdk::{Error, PluginConfig, Result};

use crate::strategy::{Choice, Strategy};

/// The percentage of the model's window at which auto compaction starts. The
/// `context` plugin warns the model at 85%, so it gets to choose what goes first.
pub(crate) const DEFAULT_THRESHOLD_PERCENT: u8 = 90;

/// The `compaction` block of the config, less the keys the host owns.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Settings {
    /// Compact on its own when the context nears the window. Off by default: a
    /// build that never asked for it never compacts without being told to.
    #[cfg_attr(feature = "schema", schemars(extend("default" = false)))]
    pub auto: bool,
    /// How full the window may get, as a percentage, before an automatic
    /// compaction. A `/compact` reads it too, to tell whether summarizing the work
    /// alone would free enough.
    #[cfg_attr(
        feature = "schema",
        schemars(
            range(min = 1, max = 100),
            extend("default" = DEFAULT_THRESHOLD_PERCENT)
        )
    )]
    pub auto_threshold_percent: u8,
    /// What a compaction replaces when nobody names a strategy.
    #[serde(deserialize_with = "strategy")]
    #[cfg_attr(feature = "schema", schemars(extend("default" = "per_message")))]
    pub strategy: Strategy,
}

/// Read the strategy, naming its key when the value is not one: the error for an
/// unknown name says only which names there are.
fn strategy<'de, D: Deserializer<'de>>(value: D) -> std::result::Result<Strategy, D::Error> {
    Strategy::deserialize(value)
        .map_err(|error| D::Error::custom(format!("compaction.strategy: {error}")))
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            auto: false,
            auto_threshold_percent: DEFAULT_THRESHOLD_PERCENT,
            strategy: Strategy::default(),
        }
    }
}

impl Settings {
    /// Read and check the plugin's settings.
    ///
    /// # Errors
    ///
    /// A setting of the wrong type, one the plugin does not have, or a threshold
    /// outside 1 to 100.
    pub(crate) fn read(config: &PluginConfig) -> Result<Self> {
        let settings: Self = config.parse()?;
        if !(1..=100).contains(&settings.auto_threshold_percent) {
            return Err(Error::Invalid(format!(
                "compaction.auto_threshold_percent is {}, which is not a percentage from 1 to 100",
                settings.auto_threshold_percent
            )));
        }
        Ok(settings)
    }

    /// The configured strategy, as a compaction nobody named one for uses it.
    pub(crate) fn choice(self) -> Choice {
        Choice::Configured {
            strategy: self.strategy,
            threshold_percent: self.auto_threshold_percent,
        }
    }
}

#[cfg(test)]
mod tests;
