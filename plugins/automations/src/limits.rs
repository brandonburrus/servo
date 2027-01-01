//! What a run and a day of an automation may come to.

use std::time::Duration;

use serde_json::Value;
use servo_agent_plugin_sdk::SpendLimits;

use crate::schedule::duration;

/// The limits of an automation. There are always all of them, because nobody watches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Limits {
    /// For one run, in millionths of a US dollar.
    pub(crate) cost_micros: u64,
    pub(crate) day_cost_micros: u64,
    /// For a model that has no known price.
    pub(crate) tokens: Option<u64>,
    pub(crate) day_tokens: Option<u64>,
    pub(crate) day_runs: u64,
    /// Without the time that a run waits for the owner.
    pub(crate) time: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            cost_micros: 2_000_000,
            day_cost_micros: 10_000_000,
            tokens: None,
            day_tokens: None,
            day_runs: 20,
            time: Duration::from_secs(60 * 60),
        }
    }
}

impl Limits {
    /// Read the `limits` of a file. What it leaves out has its default.
    pub(crate) fn read(value: &Value) -> Result<Self, String> {
        let Value::Object(entries) = value else {
            return Err("limits must be a mapping, such as { cost: 2, day_cost: 10 }".to_owned());
        };
        let mut limits = Self::default();
        for (name, value) in entries {
            match name.as_str() {
                "cost" => limits.cost_micros = usd(name, value)?,
                "day_cost" => limits.day_cost_micros = usd(name, value)?,
                "tokens" => limits.tokens = Some(count(name, value)?),
                "day_tokens" => limits.day_tokens = Some(count(name, value)?),
                "day_runs" => limits.day_runs = count(name, value)?,
                "time" => {
                    limits.time = value.as_str().and_then(duration).ok_or_else(|| {
                        format!("limits.time is {value}, which is not a time such as 30m or 2h")
                    })?;
                }
                _ => {
                    return Err(format!(
                        "limits.{name} is not a limit; the limits are cost, day_cost, tokens, \
                         day_tokens, day_runs, and time"
                    ));
                }
            }
        }
        // A run sets its whole share of the day aside, so no run could ever start.
        if limits.cost_micros > limits.day_cost_micros {
            return Err(format!(
                "limits.cost is {} and limits.day_cost is {}, so no run could start",
                dollars(limits.cost_micros),
                dollars(limits.day_cost_micros)
            ));
        }
        match (limits.tokens, limits.day_tokens) {
            (Some(run), Some(day)) if run > day => Err(format!(
                "limits.tokens is {run} and limits.day_tokens is {day}, so no run could start"
            )),
            (None, Some(_)) => Err("limits.day_tokens needs limits.tokens as well".to_owned()),
            (Some(_), None) => Err("limits.tokens needs limits.day_tokens as well".to_owned()),
            _ => Ok(limits),
        }
    }

    /// What one run is held to, for a model that is `priced` or not.
    pub(crate) fn of_a_run(&self, priced: bool) -> SpendLimits {
        SpendLimits::default()
            .with_cost_micros(priced.then_some(self.cost_micros))
            .with_tokens(self.tokens)
    }
}

fn usd(name: &str, value: &Value) -> Result<u64, String> {
    let micros = value.as_f64().and_then(SpendLimits::micros_from_usd);
    micros.ok_or_else(|| {
        format!("limits.{name} is {value}, which is not an amount of US dollars above 0")
    })
}

fn count(name: &str, value: &Value) -> Result<u64, String> {
    let count = value.as_u64().filter(|count| *count >= 1);
    count.ok_or_else(|| {
        format!("limits.{name} is {value}, which is not a whole number of at least 1")
    })
}

/// An amount as it is shown, such as `$2.00`.
pub(crate) fn dollars(micros: u64) -> String {
    let cents = micros.saturating_add(5_000) / 10_000;
    if cents == 0 && micros > 0 {
        return "less than $0.01".to_owned();
    }
    format!("${}.{:02}", cents / 100, cents % 100)
}

#[cfg(test)]
mod tests;
