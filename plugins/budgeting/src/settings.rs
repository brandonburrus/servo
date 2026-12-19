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
    /// Spend in USD, at the prices the config states.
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

/// How often the model is told what is left, when it is told at all.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Reminder {
    /// Model requests between one reminder and the next.
    pub every: u64,
}

/// The `budgeting` block of the config, less the keys the host owns.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Settings {
    pub limits: Limits,
    /// `None` leaves the model unreminded, which is what an unset block means.
    pub reminder: Option<Reminder>,
    /// Refuse a request whose own input would cross a token or cost cap, instead
    /// of sending it and stopping afterwards.
    pub predictive_stopping: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            limits: Limits::default(),
            reminder: None,
            predictive_stopping: true,
        }
    }
}

/// The block as written. Limits stay raw JSON until they are checked, so the
/// error names the key and the value the owner wrote rather than a serde type.
#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Raw {
    limits: RawLimits,
    reminder: Option<Value>,
    predictive_stopping: bool,
}

impl Default for Raw {
    fn default() -> Self {
        Self {
            limits: RawLimits::default(),
            reminder: None,
            predictive_stopping: Settings::default().predictive_stopping,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RawLimits {
    turns: Option<Value>,
    requests: Option<Value>,
    tokens: Option<Value>,
    cost: Option<Value>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct RawReminder {
    every: Option<Value>,
}

impl Settings {
    /// Read and check the plugin's settings.
    ///
    /// # Errors
    ///
    /// A setting of the wrong type, a key the plugin does not have, a limit that
    /// is not a whole number of at least 1 (`cost`: a finite number above 0), or a
    /// reminder cadence that is not a whole number of at least 1.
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
            reminder: reminder(raw.reminder)?,
            limits: Limits {
                turns: whole("turns", raw.limits.turns)?,
                requests: whole("requests", raw.limits.requests)?,
                tokens: whole("tokens", raw.limits.tokens)?,
                cost: amount(raw.limits.cost)?,
            },
            predictive_stopping: raw.predictive_stopping,
        })
    }
}

/// The reminder block: absent for none, and `{}` for a reminder on every request.
fn reminder(value: Option<Value>) -> Result<Option<Reminder>> {
    let Some(value) = value.filter(|value| !value.is_null()) else {
        return Ok(None);
    };
    // As with `limits`, an array would otherwise be read by position.
    if !value.is_object() {
        return Err(Error::Invalid(format!(
            "budgeting.reminder is {value}, which is not an object; use {{}} to remind on every \
             request, or {{\"every\": 5}} to remind every 5 requests"
        )));
    }
    let raw: RawReminder = serde_json::from_value(value)
        .map_err(|error| Error::Invalid(format!("budgeting.reminder: {error}")))?;
    let every = match raw.every.filter(|every| !every.is_null()) {
        None => 1,
        Some(value) => match value.as_u64() {
            Some(every) if every >= 1 => every,
            _ => {
                return Err(Error::Invalid(format!(
                    "budgeting.reminder.every is {value}, which is not a cadence; use a whole \
                     number of at least 1"
                )));
            }
        },
    };
    Ok(Some(Reminder { every }))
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

    #[test]
    fn no_reminder_block_leaves_the_model_unreminded() {
        for settings in [
            serde_json::json!({}),
            serde_json::json!({"limits": {"requests": 5}}),
            serde_json::json!({"reminder": null}),
        ] {
            assert_eq!(read(settings.clone()).unwrap().reminder, None, "{settings}");
        }
    }

    #[test]
    fn an_empty_reminder_block_turns_it_on_for_every_request() {
        for settings in [
            serde_json::json!({"reminder": {}}),
            serde_json::json!({"reminder": {"every": null}}),
        ] {
            assert_eq!(
                read(settings.clone()).unwrap().reminder,
                Some(Reminder { every: 1 }),
                "{settings}"
            );
        }
    }

    #[test]
    fn every_sets_the_cadence_in_model_requests() {
        for every in [1, 5, 1_000] {
            let settings = read(serde_json::json!({"reminder": {"every": every}})).unwrap();
            assert_eq!(settings.reminder, Some(Reminder { every }));
        }
    }

    #[test]
    fn a_reminder_sits_beside_the_limits_without_changing_them() {
        let settings = read(serde_json::json!({
            "limits": {"requests": 40, "cost": 2.0},
            "reminder": {"every": 5},
        }))
        .unwrap();
        assert_eq!(settings.limits.requests, Some(40));
        assert_eq!(settings.limits.cost, Some(2.0));
        assert_eq!(settings.reminder, Some(Reminder { every: 5 }));
    }

    #[test]
    fn an_every_that_is_not_a_whole_number_of_one_or_more_is_refused() {
        for bad in [
            serde_json::json!(0),
            serde_json::json!(-3),
            serde_json::json!(2.5),
            serde_json::json!(5.0),
            serde_json::json!("5"),
            serde_json::json!(true),
            serde_json::json!([5]),
        ] {
            let error = read(serde_json::json!({"reminder": {"every": bad.clone()}})).unwrap_err();
            assert_eq!(
                error.to_string(),
                format!(
                    "Invalid: budgeting.reminder.every is {bad}, which is not a cadence; use a \
                     whole number of at least 1"
                )
            );
        }
    }

    #[test]
    fn an_unknown_key_inside_the_reminder_is_refused() {
        let error = read(serde_json::json!({"reminder": {"evry": 5}})).unwrap_err();
        assert!(
            error
                .to_string()
                .starts_with("Invalid: budgeting.reminder: "),
            "{error}"
        );
        assert!(error.to_string().contains("evry"), "{error}");
    }

    #[test]
    fn a_reminder_that_is_not_an_object_is_refused_naming_the_key() {
        for bad in [
            serde_json::json!(true),
            serde_json::json!(5),
            serde_json::json!("every"),
            serde_json::json!([5]),
        ] {
            let error = read(serde_json::json!({"reminder": bad.clone()})).unwrap_err();
            assert!(
                error
                    .to_string()
                    .starts_with(&format!("Invalid: budgeting.reminder is {bad},")),
                "{bad}: {error}"
            );
        }
    }
}
