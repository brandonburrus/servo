//! `packages` in the user config: which packages are off, and what of the environment their
//! programs may have.

use std::collections::BTreeMap;

use serde_json::Value;

use servo_agent_sdk::packages::is_variable;

/// The `packages` settings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PackagesConfig {
    /// By the name of the package.
    pub overrides: BTreeMap<String, PackageOverride>,
}

/// What the owner says of one package.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PackageOverride {
    pub disabled: bool,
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
        let mut config = Self::default();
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
            config
                .overrides
                .insert(name.clone(), PackageOverride { disabled, env });
        }
        Ok(config)
    }

    #[must_use]
    pub fn is_disabled(&self, name: &str) -> bool {
        self.overrides.get(name).is_some_and(|it| it.disabled)
    }

    /// The variables that the programs of the package `name` get.
    pub(crate) fn grants(&self, name: &str) -> BTreeMap<String, Grant> {
        let given = self.overrides.get(name);
        given.map(|it| it.env.clone()).unwrap_or_default()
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
    fn a_wrong_setting_is_named() {
        for (block, key) in [
            (json!({ "disabled": 1 }), "overrides.a.disabled"),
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
