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
mod tests {
    use super::*;

    fn read(settings: serde_json::Value) -> Result<Settings> {
        let serde_json::Value::Object(map) = settings else {
            panic!("settings are an object");
        };
        Settings::read(&PluginConfig::new(map))
    }

    #[test]
    fn nothing_configured_means_auto_off_at_eighty_percent() {
        assert_eq!(
            read(serde_json::json!({})).unwrap(),
            Settings {
                auto: false,
                auto_threshold_percent: 80
            }
        );
    }

    #[test]
    fn auto_and_the_threshold_are_read() {
        let settings = read(serde_json::json!({"auto": true, "auto_threshold_percent": 60}));
        assert_eq!(
            settings.unwrap(),
            Settings {
                auto: true,
                auto_threshold_percent: 60
            }
        );
    }

    #[test]
    fn the_threshold_is_a_percentage_from_one_to_one_hundred() {
        for edge in [1, 100] {
            assert!(read(serde_json::json!({"auto_threshold_percent": edge})).is_ok());
        }
        for bad in [0, 101, 255] {
            let error = read(serde_json::json!({"auto_threshold_percent": bad})).unwrap_err();
            assert!(error.to_string().contains("1 to 100"), "{bad}: {error}");
        }
    }

    #[test]
    fn a_wrong_type_or_an_unknown_key_is_refused() {
        for bad in [
            serde_json::json!({"auto": "yes"}),
            serde_json::json!({"auto_threshold_percent": "80"}),
            serde_json::json!({"auto_threshold_percent": -1}),
            serde_json::json!({"threshold": 80}),
        ] {
            assert!(read(bad.clone()).is_err(), "{bad}");
        }
    }
}
