//! What `checkpoints` is configured with.

use serde::Deserialize;
use serde_json::Value;
use servo_agent_sdk::{Error, PluginConfig, Result};

/// The plugin's id: its top-level config key and the name its session state
/// directory takes under `plugins/`.
pub const ID: &str = "checkpoints";

/// How many restore points a session keeps when the config does not say.
pub(crate) const DEFAULT_MAX_HISTORY: usize = 50;

/// The most a config may ask for: past this the picker is a scroll, not a choice,
/// and the shadow repository grows with every row it keeps.
pub(crate) const MAX_HISTORY_LIMIT: usize = 1000;

/// The `checkpoints` block of the config, less the keys the host owns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Settings {
    /// The restore points kept for a session. A new one past this drops the oldest.
    pub max_history: usize,
    /// Gitignore-style patterns a checkpoint skips on top of what the checkout
    /// already ignores: neither captured nor put back.
    pub exclude: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            max_history: DEFAULT_MAX_HISTORY,
            exclude: Vec::new(),
        }
    }
}

/// The block as written, so a value of the wrong type can be refused by key name:
/// a typed field would only say what it expected, not which setting it was.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Raw {
    max_history: Option<Value>,
    exclude: Option<Value>,
}

impl Settings {
    /// Read and check the plugin's settings.
    ///
    /// # Errors
    ///
    /// A setting the plugin does not have, a `max_history` that is not a whole
    /// number from 1 to 1000, or an `exclude` that is not a list of patterns. The
    /// message names the key.
    pub(crate) fn read(config: &PluginConfig) -> Result<Self> {
        let raw: Raw = config.parse()?;
        let max_history = match raw.max_history {
            None => DEFAULT_MAX_HISTORY,
            Some(Value::Number(number)) => number
                .as_u64()
                .and_then(|value| usize::try_from(value).ok())
                .filter(|value| (1..=MAX_HISTORY_LIMIT).contains(value))
                .ok_or_else(|| bad_max_history(&Value::Number(number.clone())))?,
            Some(other) => return Err(bad_max_history(&other)),
        };
        let exclude = exclude_patterns(raw.exclude)?;
        Ok(Self {
            max_history,
            exclude,
        })
    }
}

fn exclude_patterns(value: Option<Value>) -> Result<Vec<String>> {
    let items = match value {
        None => return Ok(Vec::new()),
        Some(Value::Array(items)) => items,
        Some(other) => {
            return Err(Error::Invalid(format!(
                "{ID}.exclude is {other}, which is not a list of gitignore-style patterns"
            )));
        }
    };
    items
        .into_iter()
        .map(|item| match item {
            Value::String(pattern) if is_pattern(&pattern) => Ok(pattern),
            other => Err(Error::Invalid(format!(
                "{ID}.exclude holds {other}, but each entry is a non-empty pattern on one line that does not start with `!` or `#`"
            ))),
        })
        .collect()
}

/// Whether `text` is one pattern that only ever adds to what is skipped.
///
/// The list is written into an ignore file a line per entry, so a line break would
/// add a second pattern, a leading `#` would be a comment that silently does
/// nothing, and a leading `!` would capture something the checkout ignores.
fn is_pattern(text: &str) -> bool {
    !text.trim().is_empty() && !text.starts_with(['!', '#']) && !text.chars().any(char::is_control)
}

fn bad_max_history(value: &Value) -> Error {
    Error::Invalid(format!(
        "{ID}.max_history is {value}, which is not a whole number from 1 to {MAX_HISTORY_LIMIT}"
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
    fn nothing_configured_keeps_fifty_restore_points() {
        assert_eq!(read(serde_json::json!({})).unwrap(), Settings::default());
    }

    #[test]
    fn a_configured_history_is_read() {
        assert_eq!(
            read(serde_json::json!({"max_history": 7})).unwrap(),
            Settings {
                max_history: 7,
                ..Settings::default()
            }
        );
    }

    #[test]
    fn the_history_is_a_whole_number_from_one_to_one_thousand() {
        for edge in [1, 1000] {
            assert!(
                read(serde_json::json!({"max_history": edge})).is_ok(),
                "{edge}"
            );
        }
        for bad in [0, 1001, 100_000] {
            let error = read(serde_json::json!({"max_history": bad})).unwrap_err();
            assert!(
                error.to_string().contains("checkpoints.max_history"),
                "{bad}: {error}"
            );
        }
    }

    #[test]
    fn a_wrong_type_is_refused_by_key_name() {
        for bad in [
            serde_json::json!("ten"),
            serde_json::json!(-1),
            serde_json::json!(2.5),
            serde_json::json!(true),
            serde_json::json!(null),
            serde_json::json!([50]),
        ] {
            let result = read(serde_json::json!({"max_history": bad.clone()}));
            // An explicit `null` is the same as the key being absent, which the
            // config layers already treat as unset; everything else is refused.
            if bad.is_null() {
                assert_eq!(result.unwrap(), Settings::default());
                continue;
            }
            let error = result.unwrap_err();
            assert!(
                error.to_string().contains("checkpoints.max_history"),
                "{bad}: {error}"
            );
        }
    }

    #[test]
    fn excluded_patterns_are_read_in_the_order_given() {
        let settings =
            read(serde_json::json!({"exclude": ["data/", "*.sqlite", " lead"]})).unwrap();
        assert_eq!(settings.exclude, ["data/", "*.sqlite", " lead"]);
    }

    #[test]
    fn no_patterns_is_the_same_as_an_empty_list_or_null() {
        for value in [serde_json::json!([]), serde_json::json!(null)] {
            let settings = read(serde_json::json!({"exclude": value})).unwrap();
            assert_eq!(settings, Settings::default());
        }
        assert!(Settings::default().exclude.is_empty());
    }

    #[test]
    fn a_value_that_is_not_a_list_of_patterns_is_refused_by_key_name() {
        for bad in [
            serde_json::json!("data/"),
            serde_json::json!(3),
            serde_json::json!({"a": 1}),
            serde_json::json!([1]),
            serde_json::json!(["ok", ""]),
            serde_json::json!(["   "]),
            serde_json::json!(["!keep"]),
            serde_json::json!(["# comment"]),
            serde_json::json!(["a\nb"]),
            serde_json::json!(["a\tb"]),
        ] {
            let error = read(serde_json::json!({"exclude": bad.clone()})).unwrap_err();
            assert!(
                error.to_string().contains("checkpoints.exclude"),
                "{bad}: {error}"
            );
        }
    }

    #[test]
    fn an_unknown_key_is_refused_and_the_message_names_the_key_it_has() {
        let error = read(serde_json::json!({"history": 5})).unwrap_err();
        let message = error.to_string();
        assert!(message.contains("history"), "{message}");
        assert!(message.contains("max_history"), "{message}");
    }
}
