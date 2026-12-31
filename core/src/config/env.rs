//! The `SERVO_*` variables that stand in for a setting.
//!
//! Each one beats every file and yields to a `-c` of a key it stands in for. A new one is
//! added here, and whatever reads, shows, or checks a config takes it from here.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use super::OVERRIDE_SOURCE;
use super::files::{KeyPath, Origins};

/// A variable that stands in for a setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Variable {
    Model,
    /// The address of the provider of the owner's default model.
    BaseUrl,
    /// The variable that holds the key of the same provider.
    KeyEnv,
    LogLevel,
    Theme,
}

impl Variable {
    pub(super) const ALL: [Self; 5] = [
        Self::Model,
        Self::BaseUrl,
        Self::KeyEnv,
        Self::LogLevel,
        Self::Theme,
    ];

    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Model => "SERVO_MODEL",
            Self::BaseUrl => "SERVO_BASE_URL",
            Self::KeyEnv => "SERVO_API_KEY_ENV",
            Self::LogLevel => "SERVO_LOG_LEVEL",
            Self::Theme => "SERVO_THEME",
        }
    }

    /// Where a message says that a value came from.
    pub(super) fn source(self) -> String {
        format!("${}", self.name())
    }

    /// The keys it stands in for, the one it sets first. `provider` is the one that
    /// [`BaseUrl`](Self::BaseUrl) and [`KeyEnv`](Self::KeyEnv) describe.
    pub(super) fn keys(self, provider: &str) -> Vec<KeyPath> {
        let of = |field: &str| vec!["providers".into(), provider.to_owned(), field.to_owned()];
        match self {
            Self::Model => vec![vec!["model".into(), "default".into()]],
            Self::BaseUrl => vec![of("base_url")],
            // It stands in for either way of naming a key.
            Self::KeyEnv => vec![of("api_key_env"), of("api_key_secret")],
            Self::LogLevel => vec![vec!["logging".into(), "level".into()]],
            Self::Theme => vec![vec!["theme".into()]],
        }
    }

    /// What it is set to in `env`, whether or not a `-c` outranks it. An empty one counts as
    /// unset.
    pub(super) fn set(self, env: &BTreeMap<String, String>) -> Option<&str> {
        let value = env.get(self.name()).map(String::as_str);
        value.filter(|value| !value.is_empty())
    }

    /// Its value where it is in force: it is set, and no `-c` sets a key it stands in for.
    pub(super) fn get<'a>(
        self,
        env: &'a BTreeMap<String, String>,
        pinned: &impl Pinned,
        provider: &str,
    ) -> Option<&'a str> {
        self.set(env)
            .filter(|_| !self.keys(provider).iter().any(|key| pinned.has(key)))
    }
}

/// The keys that a `-c` override set.
pub(super) trait Pinned {
    fn has(&self, key: &KeyPath) -> bool;
}

impl Pinned for Origins {
    fn has(&self, key: &KeyPath) -> bool {
        self.get(key)
            .is_some_and(|origin| origin.as_path() == Path::new(OVERRIDE_SOURCE))
    }
}

impl Pinned for BTreeSet<KeyPath> {
    fn has(&self, key: &KeyPath) -> bool {
        self.contains(key)
    }
}

/// Whether the environment can define a provider that no file does.
pub(super) fn describes_a_provider(env: &BTreeMap<String, String>) -> bool {
    [Variable::BaseUrl, Variable::KeyEnv]
        .iter()
        .any(|variable| variable.set(env).is_some())
}

/// `env` without the variables here: a check of a file on its own leaves them out, because a
/// bad one is the environment's problem and must not stop the file from being written.
pub(super) fn without_overrides(env: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let mut env = env.clone();
    for variable in Variable::ALL {
        env.remove(variable.name());
    }
    env
}
