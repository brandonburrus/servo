//! What an agent may spend, as config and a definition each write it.

use serde_json::Value;
use servo_agent_plugin_sdk::SpendLimits;

/// Read `requests`, `tokens`, and `cost` from the object found at `key`. A limit that
/// is null is one left out, as it is for `budgeting`.
pub(crate) fn read(key: &str, value: &Value) -> Result<SpendLimits, String> {
    let Value::Object(entries) = value else {
        return Err(format!(
            "{key} is {value}, which is not an object of limits"
        ));
    };
    let mut limits = SpendLimits::default();
    for (name, value) in entries.iter().filter(|(_, value)| !value.is_null()) {
        let key = format!("{key}.{name}");
        match name.as_str() {
            "requests" => limits.requests = Some(count(&key, value)?),
            "tokens" => limits.tokens = Some(count(&key, value)?),
            "cost" => {
                let micros = value.as_f64().and_then(SpendLimits::micros_from_usd);
                limits.cost_micros = Some(micros.ok_or_else(|| {
                    format!("{key} is {value}, which is not a limit; use a number above 0")
                })?);
            }
            _ => {
                return Err(format!(
                    "{key} is not a limit an agent has; the limits are requests, tokens, and cost"
                ));
            }
        }
    }
    Ok(limits)
}

/// A count limit: a whole number of at least 1.
pub(crate) fn count(key: &str, value: &Value) -> Result<u64, String> {
    value.as_u64().filter(|count| *count >= 1).ok_or_else(|| {
        format!("{key} is {value}, which is not a limit; use a whole number of at least 1")
    })
}

#[cfg(test)]
mod tests;
