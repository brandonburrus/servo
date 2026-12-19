//! What `budgeting` is configured with.

use serde::Deserialize;
use serde_json::Value;
use servo_agent_sdk::{Error, PluginConfig, Result};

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
    /// The cost cap in the units the spend is counted in, so that reaching it is a
    /// comparison of whole numbers.
    pub(crate) fn cost_units(&self) -> Option<u128> {
        self.cost.map(cost::from_usd)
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
#[serde(default, deny_unknown_fields)]
struct Raw {
    limits: RawLimits,
    /// `null` is the default, as it is for a limit: core lets a trusted project set
    /// it over a user's `true` on that footing, since the default is on.
    predictive_stopping: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RawLimits {
    turns: Option<Value>,
    requests: Option<Value>,
    tokens: Option<Value>,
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
mod tests {
    use super::*;

    fn read(settings: serde_json::Value) -> Result<Settings> {
        let serde_json::Value::Object(map) = settings else {
            panic!("settings are an object");
        };
        Settings::read(&PluginConfig::new(map))
    }

    #[test]
    fn nothing_configured_means_no_limits_and_predictive_stopping_on() {
        let settings = read(serde_json::json!({})).unwrap();
        assert_eq!(settings.limits, Limits::default());
        assert!(!settings.limits.any(), "no limit set");
        assert!(settings.predictive_stopping);
    }

    #[test]
    fn every_limit_and_predictive_stopping_are_read() {
        let settings = read(serde_json::json!({
            "limits": {"turns": 10, "requests": 200, "tokens": 2_000_000, "cost": 5.0},
            "predictive_stopping": false,
        }))
        .unwrap();
        assert_eq!(
            settings.limits,
            Limits {
                turns: Some(10),
                requests: Some(200),
                tokens: Some(2_000_000),
                cost: Some(5.0),
            }
        );
        assert!(settings.limits.any());
        assert!(!settings.predictive_stopping);
    }

    #[test]
    fn one_limit_alone_is_enough_to_be_limited() {
        for one in ["turns", "requests", "tokens", "cost"] {
            let settings = read(serde_json::json!({"limits": {one: 3}})).unwrap();
            assert!(settings.limits.any(), "{one}");
        }
    }

    #[test]
    fn a_null_limit_is_the_same_as_leaving_the_key_out() {
        let settings =
            read(serde_json::json!({"limits": {"turns": null, "requests": 4, "cost": null}}))
                .unwrap();
        assert_eq!(
            settings.limits,
            Limits {
                requests: Some(4),
                ..Limits::default()
            }
        );
    }

    /// Core lets a trusted project set it to `null` over a user's `true` because `null`
    /// is the default, which is on, so the plugin has to read it the same way.
    #[test]
    fn a_null_predictive_stopping_is_the_default_which_is_on() {
        let settings = read(serde_json::json!({"predictive_stopping": null})).unwrap();
        assert!(settings.predictive_stopping);
    }

    #[test]
    fn predictive_stopping_reads_a_flag_and_nothing_else() {
        let on = read(serde_json::json!({"predictive_stopping": true})).unwrap();
        let off = read(serde_json::json!({"predictive_stopping": false})).unwrap();
        assert!(on.predictive_stopping);
        assert!(!off.predictive_stopping);

        for bad in [
            serde_json::json!("no"),
            serde_json::json!("true"),
            serde_json::json!(1),
            serde_json::json!(0),
            serde_json::json!([]),
            serde_json::json!({}),
        ] {
            let error = read(serde_json::json!({"predictive_stopping": bad})).unwrap_err();
            assert!(error.to_string().contains("invalid type"), "{bad}: {error}");
        }
    }

    #[test]
    fn a_limit_of_one_is_the_smallest_whole_limit() {
        let settings =
            read(serde_json::json!({"limits": {"turns": 1, "requests": 1, "tokens": 1}})).unwrap();
        assert_eq!(settings.limits.turns, Some(1));
        assert_eq!(settings.limits.requests, Some(1));
        assert_eq!(settings.limits.tokens, Some(1));
    }

    #[test]
    fn a_zero_limit_names_its_full_key_and_what_to_do() {
        let error = read(serde_json::json!({"limits": {"turns": 0}})).unwrap_err();
        assert_eq!(
            error.to_string(),
            "Invalid: budgeting.limits.turns is 0, which is not a limit; use a whole number \
             of at least 1, or remove the key for no limit"
        );
    }

    #[test]
    fn a_whole_number_limit_that_is_not_a_whole_number_of_one_or_more_is_refused() {
        for key in ["turns", "requests", "tokens"] {
            for bad in [
                serde_json::json!(0),
                serde_json::json!(-3),
                serde_json::json!(2.5),
                serde_json::json!(5.0),
                serde_json::json!("10"),
                serde_json::json!(true),
            ] {
                let error = read(serde_json::json!({"limits": {key: bad.clone()}})).unwrap_err();
                let message = error.to_string();
                assert!(
                    message.starts_with(&format!("Invalid: budgeting.limits.{key} is {bad},")),
                    "{key}: {bad}: {message}"
                );
                assert!(message.contains("whole number of at least 1"), "{message}");
            }
        }
    }

    #[test]
    fn a_cost_limit_is_a_finite_number_above_zero() {
        for good in [
            serde_json::json!(0.01),
            serde_json::json!(5),
            serde_json::json!(1e9),
        ] {
            let settings = read(serde_json::json!({"limits": {"cost": good.clone()}})).unwrap();
            assert!(settings.limits.cost.is_some(), "{good}");
        }
        for bad in [
            serde_json::json!(0),
            serde_json::json!(0.0),
            serde_json::json!(-1.5),
            serde_json::json!("5"),
            serde_json::json!(false),
        ] {
            let error = read(serde_json::json!({"limits": {"cost": bad.clone()}})).unwrap_err();
            assert_eq!(
                error.to_string(),
                format!(
                    "Invalid: budgeting.limits.cost is {bad}, which is not a limit; use a \
                     number above 0, or remove the key for no limit"
                )
            );
        }
    }

    #[test]
    fn an_unknown_key_is_refused_at_every_level() {
        for bad in [
            serde_json::json!({"typo": true}),
            serde_json::json!({"limits": {"turn": 3}}),
        ] {
            assert!(read(bad.clone()).is_err(), "{bad}");
        }
    }

    /// Budgets are for the owner, not the model: no setting tells the model what it
    /// has left, so `reminder` is refused like any other key the plugin does not have.
    #[test]
    fn a_reminder_is_an_unknown_key_however_it_is_written() {
        for settings in [
            serde_json::json!({"reminder": {"every": 5}}),
            serde_json::json!({"reminder": {}}),
            serde_json::json!({"reminder": null}),
            serde_json::json!({"reminder": true}),
            serde_json::json!({"limits": {"requests": 40}, "reminder": {"every": 5}}),
            serde_json::json!({"limits": {"requests": 40}, "reminder": {}}),
        ] {
            let error = read(settings.clone()).unwrap_err();
            assert!(
                error.to_string().contains("unknown field `reminder`"),
                "{settings}: {error}"
            );
        }
    }

    #[test]
    fn a_wrong_type_for_the_blocks_is_refused() {
        for bad in [
            serde_json::json!({"predictive_stopping": "yes"}),
            serde_json::json!({"limits": 5}),
            serde_json::json!({"limits": [1, 2]}),
        ] {
            assert!(read(bad.clone()).is_err(), "{bad}");
        }
    }
}
