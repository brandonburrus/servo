//! The encoders for the built-in endpoints. The first one is the only one: the
//! OpenAI-compatible Chat Completions dialect.

mod chat_completions;

use std::collections::BTreeMap;
use std::sync::Arc;

use servo_agent_sdk::{Error, Provider, Result};

use crate::config::Config;
use crate::session::{ModelChoice, Providers};

pub use chat_completions::ChatCompletions;
pub(crate) use chat_completions::{ENCODER_VERSION, encode_body};

/// The endpoints a [`Config`] names, built on demand for a model named after the
/// session started.
///
/// `/model` has to answer before anything is sent, so resolution re-runs the same
/// code startup used: the same spec form, the same api check, the same "is the key
/// set". A switch that would fail on its first request fails at the switch instead.
pub struct ConfiguredProviders {
    config: Config,
    env: BTreeMap<String, String>,
}

/// A provider table holds the environment it resolves against, and that
/// environment holds API keys. The derived `Debug` would print every one of them,
/// and building the table is enough to make it reachable from a formatter, so it
/// names the variables and not their values.
impl std::fmt::Debug for ConfiguredProviders {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConfiguredProviders")
            .field("config", &self.config)
            .field("env", &format_args!("<{} variables>", self.env.len()))
            .finish()
    }
}

impl ConfiguredProviders {
    /// Providers resolved against `config`, with `env` the environment a key and
    /// an endpoint may come from.
    #[must_use]
    pub fn new(config: Config, env: BTreeMap<String, String>) -> Self {
        Self { config, env }
    }
}

impl Providers for ConfiguredProviders {
    fn resolve(&self, spec: &str) -> Result<(Arc<dyn Provider>, ModelChoice)> {
        let (model, endpoint) = self
            .config
            .resolve_again(spec, &self.env, "the model you asked for")
            .map_err(|error| Error::Invalid(error.to_string()))?;
        // The key `resolve_again` just approved, not the one the process has now:
        // the table was built against a fixed environment, and a switch must use
        // the value it was checked against or not happen at all.
        let api_key = self.env.get(&endpoint.api_key_env).ok_or_else(|| {
            Error::Invalid(format!(
                "{} is set to the key's variable but not to a value",
                endpoint.api_key_env
            ))
        })?;
        let provider = ChatCompletions::with_key(&endpoint, &model.id, api_key.clone())
            .map_err(|error| Error::Invalid(error.to_string()))?;
        Ok((
            Arc::new(provider),
            ModelChoice {
                provider: model.provider,
                model: model.id,
                api: endpoint.api,
            },
        ))
    }
}

#[cfg(test)]
mod tests {
    use crate::config::{Sources, load};
    use crate::session::Providers;

    use super::ConfiguredProviders;

    const KEY_VAR: &str = "SERVO_TEST_SWITCH_KEY";

    /// A config resolved from `env` alone, with its endpoint on `local`.
    fn providers(env: &[(&str, &str)]) -> ConfiguredProviders {
        let mut sources = Sources::new(std::env::temp_dir());
        for (name, value) in env {
            sources = sources.with_env(name, value);
        }
        let config =
            load(&sources, Some("local/qwen3")).expect("the environment defines an endpoint");
        ConfiguredProviders::new(config, sources.env)
    }

    /// The key a switch sends is the one the table was built against. Reading it
    /// from the process again would send a key the switch never checked, or fail
    /// on a variable startup had no use for.
    #[test]
    fn a_switch_sends_the_key_its_environment_holds() {
        let providers = providers(&[
            ("SERVO_BASE_URL", "http://127.0.0.1:1/v1"),
            ("SERVO_API_KEY_ENV", KEY_VAR),
            (KEY_VAR, "from-the-snapshot"),
        ]);

        let (_, choice) = providers
            .resolve("local/qwen3")
            .expect("the snapshot's key is enough, though the process has none");

        assert_eq!(choice.model, "qwen3");
    }

    /// The table holds the environment the keys came from, and it reaches a
    /// formatter through `SessionSettings`: the values must not come with it.
    #[test]
    fn a_provider_table_prints_its_variable_names_and_not_their_values() {
        let providers = providers(&[
            ("SERVO_BASE_URL", "http://127.0.0.1:1/v1"),
            ("SERVO_API_KEY_ENV", KEY_VAR),
            (KEY_VAR, "sk-a-secret"),
        ]);

        let printed = format!("{providers:?}");

        assert!(!printed.contains("sk-a-secret"), "{printed}");
        assert!(printed.contains("variables"), "{printed}");
    }
}
