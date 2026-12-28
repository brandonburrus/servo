//! `packages` in the user config: which packages are off, and what of the environment their
//! programs may have.

use std::collections::BTreeMap;

use serde_json::Value;

use servo_agent_sdk::packages::is_variable;

/// For how many days a version has to have been known when no setting says so. Most that
/// were published by a thief are found and taken back within that.
const MIN_AGE_DAYS: u16 = 7;
const MOST_DAYS: u16 = 365;

/// The `packages` settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackagesConfig {
    /// Whether packages update by themselves.
    pub auto_update: bool,
    /// For how many days Servo has to have known a version before a package gets it.
    pub min_age_days: u16,
    /// By the name of the package.
    pub overrides: BTreeMap<String, PackageOverride>,
}

impl Default for PackagesConfig {
    fn default() -> Self {
        Self {
            auto_update: false,
            min_age_days: MIN_AGE_DAYS,
            overrides: BTreeMap::new(),
        }
    }
}

/// What the owner says of one package.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PackageOverride {
    pub disabled: bool,
    /// What counts for it instead of what counts for all.
    pub auto_update: Option<bool>,
    pub min_age_days: Option<u16>,
    /// The variables that its programs get.
    pub env: BTreeMap<String, Grant>,
}

/// Where the value of a variable comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Grant {
    Value(String),
    /// The secret stored under this name.
    Secret(String),
    /// This variable of Servo's own environment.
    Env(String),
}

/// What is wrong with a setting: its key below `packages`, and the problem that follows the
/// key in a sentence.
pub(crate) type Wrong = (Vec<String>, &'static str);

impl PackagesConfig {
    /// Read the `packages` block of a config.
    pub(crate) fn read(block: &Value) -> Result<Self, Wrong> {
        let own = |key: &str| vec![key.to_owned()];
        let mut config = Self {
            auto_update: read_auto_update(block, own)?.unwrap_or(false),
            min_age_days: read_min_age(block, own)?.unwrap_or(MIN_AGE_DAYS),
            ..Self::default()
        };
        let overrides = block.get("overrides").and_then(Value::as_object);
        for (name, entry) in overrides.into_iter().flatten() {
            let key = |rest: &[&str]| -> Vec<String> {
                ["overrides", name]
                    .iter()
                    .chain(rest)
                    .map(|part| (*part).to_owned())
                    .collect()
            };
            let disabled = match entry.get("disabled") {
                None => false,
                Some(Value::Bool(disabled)) => *disabled,
                Some(_) => return Err((key(&["disabled"]), "must be true or false")),
            };
            let mut env = BTreeMap::new();
            let grants = match entry.get("env") {
                None => None,
                Some(Value::Object(grants)) => Some(grants),
                Some(_) => return Err((key(&["env"]), "must be an object of variables")),
            };
            for (variable, grant) in grants.into_iter().flatten() {
                if !is_variable(variable) || is_own(variable) {
                    return Err((
                        key(&["env", variable]),
                        "is not a variable that a package can be given",
                    ));
                }
                let grant = Grant::read(grant).ok_or_else(|| {
                    (
                        key(&["env", variable]),
                        "must be text, { \"secret\": \"name\" } or { \"env\": \"NAME\" }",
                    )
                })?;
                env.insert(variable.clone(), grant);
            }
            config.overrides.insert(
                name.clone(),
                PackageOverride {
                    disabled,
                    auto_update: read_auto_update(entry, |it| key(&[it]))?,
                    min_age_days: read_min_age(entry, |it| key(&[it]))?,
                    env,
                },
            );
        }
        Ok(config)
    }

    #[must_use]
    pub fn is_disabled(&self, name: &str) -> bool {
        self.overrides.get(name).is_some_and(|it| it.disabled)
    }

    /// Whether the package `name` updates without being asked to.
    #[must_use]
    pub fn updates_by_itself(&self, name: &str) -> bool {
        let given = self.overrides.get(name).and_then(|it| it.auto_update);
        given.unwrap_or(self.auto_update)
    }

    /// How long a version has to have been known before the package `name` gets it.
    #[must_use]
    pub fn min_age_days(&self, name: &str) -> u16 {
        let given = self.overrides.get(name).and_then(|it| it.min_age_days);
        given.unwrap_or(self.min_age_days)
    }

    /// The variables that the programs of the package `name` get.
    pub(crate) fn grants(&self, name: &str) -> BTreeMap<String, Grant> {
        let given = self.overrides.get(name);
        given.map(|it| it.env.clone()).unwrap_or_default()
    }
}

fn read_auto_update(
    block: &Value,
    key: impl Fn(&str) -> Vec<String>,
) -> Result<Option<bool>, Wrong> {
    match block.get("auto_update") {
        None => Ok(None),
        Some(Value::Bool(given)) => Ok(Some(*given)),
        Some(_) => Err((key("auto_update"), "must be true or false")),
    }
}

fn read_min_age(block: &Value, key: impl Fn(&str) -> Vec<String>) -> Result<Option<u16>, Wrong> {
    let Some(given) = block.get("min_age_days") else {
        return Ok(None);
    };
    let days = given.as_u64().and_then(|days| u16::try_from(days).ok());
    match days.filter(|days| *days <= MOST_DAYS) {
        Some(days) => Ok(Some(days)),
        None => Err((
            key("min_age_days"),
            "must be a whole number of days from 0 to 365",
        )),
    }
}

/// Whether `name` is a variable that Servo sets for the programs of a package.
fn is_own(name: &str) -> bool {
    matches!(name, "PLUGIN_ROOT" | "PLUGIN_DATA") || super::claude::OWN_VARIABLES.contains(&name)
}

impl Grant {
    fn read(value: &Value) -> Option<Self> {
        let object = match value {
            Value::String(text) => return Some(Self::Value(text.clone())),
            Value::Object(object) if object.len() == 1 => object,
            _ => return None,
        };
        let (kind, name) = object.iter().next()?;
        let name = name.as_str().filter(|name| !name.is_empty())?.to_owned();
        match kind.as_str() {
            "secret" => Some(Self::Secret(name)),
            "env" if is_variable(&name) => Some(Self::Env(name)),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn each_kind_of_grant_is_read() {
        let config = PackagesConfig::read(&json!({ "overrides": {
            "a": { "disabled": true, "env": {
                "PORT": "1", "KEY": { "secret": "k" }, "HERE": { "env": "THERE" },
            } },
            "b": {},
        } }))
        .unwrap();
        assert!(config.is_disabled("a"));
        assert!(!config.is_disabled("b") && !config.is_disabled("c"));
        let grants = config.grants("a");
        assert_eq!(grants["PORT"], Grant::Value("1".to_owned()));
        assert_eq!(grants["KEY"], Grant::Secret("k".to_owned()));
        assert_eq!(grants["HERE"], Grant::Env("THERE".to_owned()));
        assert!(config.grants("c").is_empty());
    }

    #[test]
    fn what_is_said_of_one_package_counts_before_what_is_said_of_all() {
        let config = PackagesConfig::read(&json!({
            "auto_update": true, "min_age_days": 3,
            "overrides": { "a": { "auto_update": false, "min_age_days": 0 } },
        }))
        .unwrap();
        assert_eq!(
            (config.updates_by_itself("a"), config.min_age_days("a")),
            (false, 0)
        );
        assert_eq!(
            (config.updates_by_itself("b"), config.min_age_days("b")),
            (true, 3)
        );
        let unset = PackagesConfig::default();
        assert_eq!(
            (unset.updates_by_itself("a"), unset.min_age_days("a")),
            (false, 7)
        );
        let (wrong, _) = PackagesConfig::read(&json!({ "min_age_days": -1 })).unwrap_err();
        assert_eq!(wrong, ["min_age_days"]);
    }

    #[test]
    fn a_wrong_setting_is_named() {
        for (block, key) in [
            (json!({ "disabled": 1 }), "overrides.a.disabled"),
            (json!({ "auto_update": 1 }), "overrides.a.auto_update"),
            (json!({ "min_age_days": 366 }), "overrides.a.min_age_days"),
            (json!({ "min_age_days": 1.5 }), "overrides.a.min_age_days"),
            (json!({ "env": [] }), "overrides.a.env"),
            (json!({ "env": { "X": 1 } }), "overrides.a.env.X"),
            (
                json!({ "env": { "X": { "env": "a b" } } }),
                "overrides.a.env.X",
            ),
            (
                json!({ "env": { "X": { "secret": "" } } }),
                "overrides.a.env.X",
            ),
            (json!({ "env": { "a-b": "" } }), "overrides.a.env.a-b"),
            (
                json!({ "env": { "PLUGIN_ROOT": "/" } }),
                "overrides.a.env.PLUGIN_ROOT",
            ),
        ] {
            let (wrong, _) =
                PackagesConfig::read(&json!({ "overrides": { "a": block } })).unwrap_err();
            assert_eq!(wrong.join("."), key);
        }
    }
}
