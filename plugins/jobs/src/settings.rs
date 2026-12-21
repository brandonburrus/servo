//! What `jobs` is configured with.

use serde::Deserialize;
use serde_json::Value;
use servo_agent_sdk::{DEFAULT_BACKGROUND_LOG_CAP, Error, PluginConfig, Result};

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
#[serde(default, deny_unknown_fields)]
struct Raw {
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
mod tests {
    use super::*;

    fn read(settings: serde_json::Value) -> Result<Settings> {
        let serde_json::Value::Object(map) = settings else {
            panic!("settings are an object");
        };
        Settings::read(&PluginConfig::new(map))
    }

    #[test]
    fn an_absent_limit_keeps_the_default_cap() {
        assert_eq!(
            read(serde_json::json!({})).unwrap().max_log_bytes,
            DEFAULT_MAX_LOG_BYTES
        );
        assert_eq!(
            read(serde_json::json!({"max_log_bytes": null}))
                .unwrap()
                .max_log_bytes,
            DEFAULT_MAX_LOG_BYTES
        );
    }

    #[test]
    fn a_whole_number_of_bytes_including_zero_is_accepted() {
        for value in [0, 1, 1024, u64::MAX] {
            assert_eq!(
                read(serde_json::json!({"max_log_bytes": value}))
                    .unwrap()
                    .max_log_bytes,
                value
            );
        }
    }

    #[test]
    fn a_limit_that_is_not_a_whole_non_negative_number_is_refused_by_key() {
        for bad in [
            serde_json::json!(-1),
            serde_json::json!(1.5),
            serde_json::json!("10"),
            serde_json::json!(true),
            serde_json::json!([]),
            serde_json::json!({}),
        ] {
            let error = read(serde_json::json!({"max_log_bytes": bad})).unwrap_err();
            assert!(error.to_string().contains("jobs.max_log_bytes"), "{error}");
        }
    }

    #[test]
    fn an_unknown_setting_stops_registration() {
        let error = read(serde_json::json!({"unknown": 1})).unwrap_err();
        assert!(error.to_string().contains("max_log_bytes"), "{error}");
    }
}
