//! What `compaction` is configured with.

use serde::Deserialize;
use servo_agent_sdk::{Error, PluginConfig, Result};

/// The percentage of the model's window at which auto compaction starts.
pub(crate) const DEFAULT_THRESHOLD_PERCENT: u8 = 80;

/// The `compaction` block of the config, less the keys the host owns.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Settings {
    /// Compact on its own when the context nears the window. Off by default: a
    /// build that never asked for it never compacts without being told to.
    pub auto: bool,
    /// How full the window may get, as a percentage, before an automatic
    /// compaction; read only when `auto` is on.
    pub auto_threshold_percent: u8,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            auto: false,
            auto_threshold_percent: DEFAULT_THRESHOLD_PERCENT,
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
}

#[cfg(test)]
mod tests;
