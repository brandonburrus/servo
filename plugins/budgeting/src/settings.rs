//! What `budgeting` is configured with.

#[cfg(feature = "schema")]
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;
use servo_agent_plugin_sdk::{Error, PluginConfig, Result, SpendCap};

use crate::cost;

/// The caps the owner set. A dimension left unset is unbounded.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Limits {
    /// Servo turns that sent at least one model request.
    pub turns: Option<u64>,
    /// Model requests: one per round, however many attempts it took.
    pub requests: Option<u64>,
    /// Input plus output tokens, as the providers report them.
    pub tokens: Option<u64>,
    /// Spend in USD, at the prices in force: the ones the config states, else the
    /// models.dev catalog's.
    pub cost: Option<f64>,
}

impl Limits {
    /// The limits that cover everything below the session too, with the cost in the
    /// units the spend is counted in, so that reaching it is a comparison of whole
    /// numbers.
    pub(crate) fn cap(&self) -> SpendCap {
        SpendCap::new(self.requests, self.tokens, self.cost.map(cost::from_usd))
    }

    /// Whether any dimension is capped. With none, the plugin has nothing to watch.
    pub(crate) fn any(&self) -> bool {
        self.turns.is_some()
            || self.requests.is_some()
            || self.tokens.is_some()
            || self.cost.is_some()
    }
}

/// The `budgeting` block of the config, less the keys the host owns.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Settings {
    pub limits: Limits,
    /// Refuse a request whose own input would cross a token or cost cap, instead
    /// of sending it and stopping afterwards.
    pub predictive_stopping: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            limits: Limits::default(),
            predictive_stopping: true,
        }
    }
}

/// The block as written. Limits stay raw JSON until they are checked, so the
/// error names the key and the value the owner wrote rather than a serde type.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Raw {
    /// Caps on the whole session. A key left out is unbounded.
    limits: RawLimits,
    // `null` is the default, as it is for a limit: core lets a trusted project set
    // it over a user's `true` on that footing, since the default is on.
    /// Refuse a request whose own input would cross `tokens` or `cost`, instead of
    /// stopping after it. Default: true.
    predictive_stopping: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[serde(default, deny_unknown_fields)]
struct RawLimits {
    /// Turns that sent at least one model request.
    #[cfg_attr(feature = "schema", schemars(with = "Option<u64>", range(min = 1)))]
    turns: Option<Value>,
    /// Model requests, one per round.
    #[cfg_attr(feature = "schema", schemars(with = "Option<u64>", range(min = 1)))]
    requests: Option<Value>,
    /// Input plus output tokens, as the providers report them.
    #[cfg_attr(feature = "schema", schemars(with = "Option<u64>", range(min = 1)))]
    tokens: Option<Value>,
    /// Spend in USD.
    #[cfg_attr(feature = "schema", schemars(with = "Option<f64>", extend("exclusiveMinimum" = 0)))]
    cost: Option<Value>,
}

impl Settings {
    /// Read and check the plugin's settings.
    ///
    /// # Errors
    ///
    /// A setting of the wrong type, a key the plugin does not have, or a limit that
    /// is not a whole number of at least 1 (`cost`: a finite number above 0).
    pub(crate) fn read(config: &PluginConfig) -> Result<Self> {
        // A derived struct also reads a JSON array, by position, so `"limits": [5]`
        // would silently cap `turns`. A spend cap is not the place for a typo to land.
        if let Some(limits) = config.settings().get("limits")
            && !limits.is_object()
        {
            return Err(Error::Invalid(format!(
                "budgeting.limits is {limits}, which is not an object of limits"
            )));
        }
        let raw: Raw = config.parse()?;
        Ok(Self {
            limits: Limits {
                turns: whole("turns", raw.limits.turns)?,
                requests: whole("requests", raw.limits.requests)?,
                tokens: whole("tokens", raw.limits.tokens)?,
                cost: amount(raw.limits.cost)?,
            },
            predictive_stopping: raw
                .predictive_stopping
                .unwrap_or(Settings::default().predictive_stopping),
        })
    }
}

/// A count limit: a whole number of at least 1, or absent.
fn whole(key: &str, value: Option<Value>) -> Result<Option<u64>> {
    let Some(value) = value else {
        return Ok(None);
    };
    match value.as_u64() {
        Some(count) if count >= 1 => Ok(Some(count)),
        _ => Err(Error::Invalid(format!(
            "budgeting.limits.{key} is {value}, which is not a limit; use a whole number of at \
             least 1, or remove the key for no limit"
        ))),
    }
}

/// The cost limit: a finite number above 0, or absent.
fn amount(value: Option<Value>) -> Result<Option<f64>> {
    let Some(value) = value else {
        return Ok(None);
    };
    match value.as_f64() {
        Some(usd) if usd.is_finite() && usd > 0.0 => Ok(Some(usd)),
        _ => Err(Error::Invalid(format!(
            "budgeting.limits.cost is {value}, which is not a limit; use a number above 0, or \
             remove the key for no limit"
        ))),
    }
}

#[cfg(test)]
mod tests;
