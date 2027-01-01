//! What `checkpoints` is configured with.

#[cfg(feature = "schema")]
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;
use servo_agent_plugin_sdk::{Error, PluginConfig, Result, parse_size};

/// The plugin's id: its top-level config key and the name its session state
/// directory takes under `plugins/`.
pub const ID: &str = "checkpoints";

/// How many restore points a session keeps when the config does not say.
pub(crate) const DEFAULT_MAX_HISTORY: usize = 50;

/// The most a config may ask for: past this the picker is a scroll, not a choice,
/// and the shadow repository grows with every row it keeps.
pub(crate) const MAX_HISTORY_LIMIT: usize = 1000;

/// The size past which a file is left out when the config does not say.
pub(crate) const DEFAULT_MAX_FILE_SIZE: u64 = 50 * 1024 * 1024;

/// The `checkpoints` block of the config, less the keys the host owns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Settings {
    /// The restore points kept for a session. A new one past this drops the oldest.
    pub max_history: usize,
    /// The bytes past which a checkpoint leaves a file out.
    pub max_file_size: u64,
    /// Gitignore-style patterns a checkpoint skips on top of what the checkout
    /// already ignores: neither captured nor put back.
    pub exclude: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            max_history: DEFAULT_MAX_HISTORY,
            max_file_size: DEFAULT_MAX_FILE_SIZE,
            exclude: Vec::new(),
        }
    }
}

/// The block as written, so a value of the wrong type can be refused by key name:
/// a typed field would only say what it expected, not which setting it was.
#[derive(Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Raw {
    /// The restore points kept for a session. A new one past this drops the oldest.
    #[cfg_attr(feature = "schema", schemars(
        with = "Option<usize>",
        range(min = 1, max = MAX_HISTORY_LIMIT),
        extend("default" = DEFAULT_MAX_HISTORY)
    ))]
    max_history: Option<Value>,
    /// A file larger than this is left out of checkpoints, so `/undo` does not cover it. A
    /// size is a number with `KB`, `MB`, `GB`, `KiB`, `MiB`, or `GiB`.
    #[cfg_attr(feature = "schema", schemars(
        with = "Option<String>",
        extend("default" = "50MiB")
    ))]
    max_file_size: Option<Value>,
    /// Gitignore-style patterns a checkpoint skips, on top of what the checkout
    /// ignores: neither captured nor put back.
    #[cfg_attr(feature = "schema", schemars(with = "Option<Vec<String>>"))]
    exclude: Option<Value>,
}

impl Settings {
    /// Read and check the plugin's settings.
    ///
    /// # Errors
    ///
    /// A setting the plugin does not have, a `max_history` that is not a whole
    /// number from 1 to 1000, a `max_file_size` that is not a size, or an `exclude` that is not a list of patterns. The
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
        let max_file_size = match raw.max_file_size {
            None => DEFAULT_MAX_FILE_SIZE,
            Some(value) => value
                .as_str()
                .and_then(parse_size)
                .filter(|bytes| *bytes > 0)
                .ok_or_else(|| {
                    Error::Invalid(format!(
                        "{ID}.max_file_size is {value}, which is not a size such as \"50MiB\""
                    ))
                })?,
        };
        let exclude = exclude_patterns(raw.exclude)?;
        Ok(Self {
            max_history,
            max_file_size,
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
                "{ID}.exclude holds {other}, but each entry is a non-empty pattern on one line that does not start with ! or #"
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
mod tests;
