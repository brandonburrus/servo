//! What `jobs` is configured with.

#[cfg(feature = "schema")]
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;
use servo_agent_plugin_sdk::{DEFAULT_BACKGROUND_LOG_CAP, Error, PluginConfig, Result};

/// The plugin's id: its top-level config key and the name its session state
/// directory takes under `plugins/`.
pub const ID: &str = "jobs";

/// The largest log a background job may keep when the config does not say.
pub(crate) const DEFAULT_MAX_LOG_BYTES: u64 = DEFAULT_BACKGROUND_LOG_CAP;

/// The `jobs` block of the config, less the keys the host owns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Settings {
    /// The largest log each background job keeps, in bytes.
    pub max_log_bytes: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            max_log_bytes: DEFAULT_MAX_LOG_BYTES,
        }
    }
}

/// The block as written, so a value of the wrong type can be refused by key name:
/// a typed field would only say what it expected, not which setting it was.
#[derive(Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Raw {
    /// The largest log each background job keeps, in bytes.
    #[cfg_attr(
        feature = "schema",
        schemars(
            with = "Option<u64>",
            extend("default" = DEFAULT_MAX_LOG_BYTES)
        )
    )]
    max_log_bytes: Option<Value>,
}

impl Settings {
    /// Read and check the plugin's settings.
    ///
    /// # Errors
    ///
    /// A setting the plugin does not have, or a `max_log_bytes` that is not a
    /// whole non-negative number of bytes. The message names the key.
    pub(crate) fn read(config: &PluginConfig) -> Result<Self> {
        let raw: Raw = config.parse()?;
        let max_log_bytes = match raw.max_log_bytes {
            None => DEFAULT_MAX_LOG_BYTES,
            Some(Value::Number(number)) => number
                .as_u64()
                .ok_or_else(|| bad_max_log_bytes(&Value::Number(number.clone())))?,
            Some(other) => return Err(bad_max_log_bytes(&other)),
        };
        Ok(Self { max_log_bytes })
    }
}

fn bad_max_log_bytes(value: &Value) -> Error {
    Error::Invalid(format!(
        "{ID}.max_log_bytes is {value}, which is not a whole number of bytes from 0 upwards"
    ))
}

#[cfg(test)]
mod tests;
