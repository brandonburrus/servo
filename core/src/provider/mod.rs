//! The encoders for the built-in endpoints. The first one is the only one: the
//! OpenAI-compatible Chat Completions dialect.

mod chat_completions;

use std::collections::BTreeMap;
use std::sync::Arc;

use servo_agent_sdk::{
    Error, Provider, ProviderEndpoint, ProviderFactory, Result, SecretStore, SecretValue,
};

use crate::config::{Config, Endpoint, KeySource};
use crate::session::{ModelChoice, Providers, ResolvedProvider, ResolvedProviderWithRedaction};

pub use chat_completions::ChatCompletions;

/// The built-in factory for the OpenAI-compatible Chat Completions dialect.
#[derive(Clone, Copy, Debug, Default)]
pub struct ChatCompletionsFactory;

impl ProviderFactory for ChatCompletionsFactory {
    fn api(&self) -> &str {
        crate::config::DEFAULT_API
    }

    fn create(&self, endpoint: &ProviderEndpoint, model: &str) -> Result<Arc<dyn Provider>> {
        let resolved = Endpoint {
            api: endpoint.api.clone(),
            base_url: endpoint
                .base_url
                .clone()
                .unwrap_or_else(|| "https://api.openai.com/v1".to_owned()),
            key: KeySource::Env("OPENAI_API_KEY".to_owned()),
            extra_body: endpoint.extra_body.clone(),
            headers: endpoint.headers.clone(),
        };
        let provider = ChatCompletions::with_key(
            &resolved,
            model,
            endpoint.api_key.clone().unwrap_or_default(),
        )?;
        Ok(Arc::new(provider))
    }
}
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
    store: Option<Arc<dyn SecretStore>>,
    factories: BTreeMap<String, Arc<dyn ProviderFactory>>,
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
            .field("secret_store", &self.store.as_ref().map(|store| store.id()))
            .field("providers", &self.factories.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl ConfiguredProviders {
    /// Providers resolved against `config`, with `env` the environment a key and
    /// an endpoint may come from, and the secret store a keychain-backed key is
    /// read from.
    #[must_use]
    pub fn new(
        config: Config,
        env: BTreeMap<String, String>,
        store: Option<Arc<dyn SecretStore>>,
    ) -> Self {
        Self {
            config,
            env,
            store,
            factories: BTreeMap::new(),
        }
    }

    /// Replace the provider factories with the enabled plugins' registrations.
    #[must_use]
    pub fn with_factories(
        mut self,
        factories: impl IntoIterator<Item = Arc<dyn ProviderFactory>>,
    ) -> Self {
        self.factories = factories
            .into_iter()
            .map(|factory| (factory.api().to_owned(), factory))
            .collect();
        self
    }

    /// The registered factories keyed by api id.
    #[must_use]
    pub fn factories(&self) -> &BTreeMap<String, Arc<dyn ProviderFactory>> {
        &self.factories
    }
}

/// Read the provider key `endpoint` names, from the environment snapshot or the
/// secret store.
///
/// The error is the same two-line shape every other missing prerequisite uses:
/// what is missing, and the command or setting that fixes it. No value is ever
/// part of it.
pub fn resolve_key(
    endpoint: &Endpoint,
    env: &BTreeMap<String, String>,
    store: Option<&dyn SecretStore>,
) -> Result<SecretValue> {
    match &endpoint.key {
        KeySource::Env(name) => env
            .get(name)
            .filter(|value| !value.is_empty())
            .map(SecretValue::new)
            .ok_or_else(|| Error::Secret {
                problem: format!(
                    "the environment variable `{name}` is not set, so the provider has no key"
                ),
                hint: format!(
                    "export {name} with your key, or configure providers.<name>.api_key_secret"
                ),
            }),
        KeySource::Secret(name) => {
            let Some(store) = store else {
                return Err(Error::Secret {
                    problem: format!(
                        "the key for this provider is the secret `{name}`, but no secret store is enabled"
                    ),
                    hint: "enable the `secrets` plugin, or set an `api_key_env` for this provider"
                        .to_owned(),
                });
            };
            store.get(name)?.ok_or_else(|| Error::Secret {
                problem: format!("the secret `{name}` is not in the keychain"),
                hint: format!("store it with `servo secret set {name}`"),
            })
        }
    }
}

impl ConfiguredProviders {
    fn resolve_with_values(&self, spec: &str) -> Result<ResolvedProviderWithRedaction> {
        let (model, endpoint) = self
            .config
            .resolve_again(spec, &self.env, "the model you asked for")
            .map_err(|error| Error::Invalid(error.to_string()))?;
        let key = resolve_key(&endpoint, &self.env, self.store.as_deref())?;
        let values = redaction_values_for(&endpoint, &self.env, Some(key.expose_secret()));
        let Some(factory) = self.factories.get(&endpoint.api) else {
            let known: Vec<&str> = self.factories.keys().map(String::as_str).collect();
            return Err(Error::Invalid(format!(
                "provider `{0}` uses api `{1}`, which no enabled plugin implements (registered: {2})",
                model.provider,
                endpoint.api,
                known.join(", ")
            )));
        };
        let provider = factory
            .create(
                &ProviderEndpoint {
                    api: endpoint.api.clone(),
                    base_url: Some(endpoint.base_url.clone()),
                    api_key: Some(key.expose_secret().to_owned()),
                    extra_body: endpoint.extra_body.clone(),
                    headers: endpoint.headers.clone(),
                },
                &model.id,
            )
            .map_err(|error| Error::Invalid(error.to_string()))?;
        let reasoning = self.config.reasoning_profile(&model);
        Ok((
            provider,
            ModelChoice {
                provider: model.provider,
                model: model.id,
                api: endpoint.api,
            },
            reasoning,
            values,
        ))
    }
}

fn redaction_values_for(
    endpoint: &Endpoint,
    env: &BTreeMap<String, String>,
    key: Option<&str>,
) -> Vec<String> {
    let mut values: Vec<String> = endpoint.headers.values().cloned().collect();
    if let KeySource::Env(name) = &endpoint.key
        && let Some(value) = env.get(name)
    {
        values.push(value.clone());
    }
    if let Some(key) = key {
        values.push(key.to_owned());
    }
    values.retain(|value| !value.is_empty());
    values.sort();
    values.dedup();
    values
}

impl Providers for ConfiguredProviders {
    fn resolve(&self, spec: &str) -> Result<ResolvedProvider> {
        let (provider, choice, reasoning, _) = self.resolve_with_values(spec)?;
        Ok((provider, choice, reasoning))
    }

    fn redaction_values(&self, spec: &str) -> Vec<String> {
        let Ok((_, endpoint)) = self.config.resolve_again(spec, &self.env, "redaction") else {
            return Vec::new();
        };
        let key = resolve_key(&endpoint, &self.env, self.store.as_deref())
            .ok()
            .map(|key| key.expose_secret().to_owned());
        redaction_values_for(&endpoint, &self.env, key.as_deref())
    }

    fn resolve_with_redaction(&self, spec: &str) -> Result<ResolvedProviderWithRedaction> {
        self.resolve_with_values(spec)
    }
}
#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};

    use servo_agent_sdk::{
        Error, Provider, ProviderEndpoint, ProviderFactory, Result, SecretEntry, SecretStore,
        SecretValue,
    };

    use crate::config::{KeySource, Sources, load};
    use crate::session::Providers;

    use super::{ChatCompletionsFactory, ConfiguredProviders, resolve_key};

    #[derive(Default)]
    struct MemoryStore {
        entries: Mutex<BTreeMap<String, String>>,
        gets: std::sync::atomic::AtomicUsize,
    }

    impl MemoryStore {
        fn with(name: &str, value: &str) -> Self {
            Self {
                entries: Mutex::new(BTreeMap::from([(name.to_owned(), value.to_owned())])),
                gets: std::sync::atomic::AtomicUsize::new(0),
            }
        }
    }

    impl SecretStore for MemoryStore {
        fn id(&self) -> &'static str {
            "memory"
        }

        fn get(&self, name: &str) -> Result<Option<SecretValue>> {
            self.gets.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(self
                .entries
                .lock()
                .expect("store lock")
                .get(name)
                .map(SecretValue::new))
        }

        fn set(&self, name: &str, value: &SecretValue) -> Result<()> {
            self.entries
                .lock()
                .expect("store lock")
                .insert(name.to_owned(), value.expose_secret().to_owned());
            Ok(())
        }

        fn remove(&self, name: &str) -> Result<bool> {
            Ok(self
                .entries
                .lock()
                .expect("store lock")
                .remove(name)
                .is_some())
        }

        fn list(&self) -> Result<Vec<SecretEntry>> {
            Ok(self
                .entries
                .lock()
                .expect("store lock")
                .keys()
                .cloned()
                .map(|name| SecretEntry {
                    name,
                    updated_at: None,
                })
                .collect())
        }
    }

    #[test]
    fn a_secret_source_reads_the_named_entry_and_never_prints_its_value() {
        let endpoint = load(
            &Sources::new(std::env::temp_dir()).with_env("SERVO_BASE_URL", "http://127.0.0.1:1/v1"),
            Some("local/qwen3"),
        )
        .expect("loads")
        .endpoint;
        assert_eq!(endpoint.key, KeySource::Secret("provider/local".to_owned()));

        let store = MemoryStore::with("provider/local", "sk-from-keychain");
        let key = resolve_key(&endpoint, &BTreeMap::new(), Some(&store)).expect("found");
        assert_eq!(key.expose_secret(), "sk-from-keychain");
        assert_eq!(format!("{key:?}"), "<redacted>");

        let missing = MemoryStore::default();
        let error = resolve_key(&endpoint, &BTreeMap::new(), Some(&missing)).unwrap_err();
        assert!(error.to_string().contains("provider/local"), "{error}");
        assert!(!error.to_string().contains("sk-from-keychain"));
    }

    #[test]
    fn a_secret_source_without_a_store_names_the_plugin() {
        let endpoint = load(
            &Sources::new(std::env::temp_dir()).with_env("SERVO_BASE_URL", "http://127.0.0.1:1/v1"),
            Some("local/qwen3"),
        )
        .expect("loads")
        .endpoint;
        let error = resolve_key(&endpoint, &BTreeMap::new(), None).unwrap_err();
        let Error::Secret { problem, hint } = error else {
            panic!("expected a secret error");
        };
        assert!(problem.contains("no secret store"), "{problem}");
        assert!(hint.contains("secrets"), "{hint}");
    }

    #[test]
    fn a_model_switch_resolves_a_keychain_backed_provider() {
        let mut sources = Sources::new(std::env::temp_dir());
        sources = sources.with_env("SERVO_BASE_URL", "http://127.0.0.1:1/v1");
        let config = load(&sources, Some("local/qwen3")).expect("loads");
        let store: Arc<dyn SecretStore> = Arc::new(MemoryStore::with("provider/local", "k"));
        let providers = ConfiguredProviders::new(config, sources.env, Some(store))
            .with_factories([Arc::new(ChatCompletionsFactory) as Arc<dyn ProviderFactory>]);
        let (_, choice, _) = providers
            .resolve("local/qwen3")
            .expect("the stored key is found");
        assert_eq!(choice.model, "qwen3");
    }

    /// The levels come from config, so a switch reports them whichever factory
    /// serves the endpoint's api.
    #[test]
    fn a_switch_through_a_plugin_factory_reports_the_declared_levels() {
        struct PluginDialect;
        impl ProviderFactory for PluginDialect {
            fn api(&self) -> &str {
                "plugin_dialect"
            }

            fn create(&self, _: &ProviderEndpoint, model: &str) -> Result<Arc<dyn Provider>> {
                ChatCompletionsFactory.create(&ProviderEndpoint::new(self.api()), model)
            }
        }

        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("config.json");
        std::fs::write(
            &path,
            r#"{
                "model": {"default": "mine/m"},
                "providers": {"mine": {
                    "api": "plugin_dialect",
                    "base_url": "http://127.0.0.1:1/v1",
                    "api_key_env": "K",
                    "capabilities": {"reasoning": {"efforts": ["low", "high"]}},
                    "models": {"m": {"default_reasoning_effort": "high"}}
                }}
            }"#,
        )
        .expect("write the config");
        let sources = Sources::new(dir.path())
            .with_user_config(path)
            .with_env("K", "k");
        let config = load(&sources, None).expect("loads");
        let providers = ConfiguredProviders::new(config, sources.env, None)
            .with_factories([Arc::new(PluginDialect) as Arc<dyn ProviderFactory>]);

        let (_, choice, reasoning) = providers.resolve("mine/m").expect("resolves");

        assert_eq!(choice.api, "plugin_dialect");
        assert_eq!(reasoning.supported.len(), 2);
        assert_eq!(reasoning.default.expect("a default").as_str(), "high");
    }

    #[test]
    fn a_model_switch_without_the_secret_reports_it_without_a_value() {
        let mut sources = Sources::new(std::env::temp_dir());
        sources = sources.with_env("SERVO_BASE_URL", "http://127.0.0.1:1/v1");
        let config = load(&sources, Some("local/qwen3")).expect("loads");
        let store: Arc<dyn SecretStore> = Arc::new(MemoryStore::default());
        let providers = ConfiguredProviders::new(config, sources.env, Some(store))
            .with_factories([Arc::new(ChatCompletionsFactory) as Arc<dyn ProviderFactory>]);
        let error = match providers.resolve("local/qwen3") {
            Err(error) => error,
            Ok(_) => panic!("an empty store has no key"),
        };
        assert!(error.to_string().contains("provider/local"), "{error}");
    }

    const KEY_VAR: &str = "SERVO_TEST_SWITCH_KEY";

    /// A config resolved from `env` alone, with its endpoint on `local`.
    fn providers(env: &[(&str, &str)]) -> ConfiguredProviders {
        let mut sources = Sources::new(std::env::temp_dir());
        for (name, value) in env {
            sources = sources.with_env(name, value);
        }
        let config =
            load(&sources, Some("local/qwen3")).expect("the environment defines an endpoint");
        ConfiguredProviders::new(config, sources.env, None)
            .with_factories([Arc::new(ChatCompletionsFactory) as Arc<dyn ProviderFactory>])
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

        let (_, choice, _) = providers
            .resolve("local/qwen3")
            .expect("the snapshot's key is enough, though the process has none");

        assert_eq!(choice.model, "qwen3");
    }

    /// Redaction seeded from a provider table covers headers and the key whether
    /// it came from the environment or the keychain, not the endpoint URL.
    #[test]
    fn redaction_values_cover_environment_and_stored_keys() {
        let env_providers = providers(&[
            ("SERVO_BASE_URL", "http://127.0.0.1:1/v1"),
            ("SERVO_API_KEY_ENV", KEY_VAR),
            (KEY_VAR, "sk-from-env"),
        ]);
        let values = env_providers.redaction_values("local/qwen3");
        assert!(
            !values.contains(&"http://127.0.0.1:1/v1".to_owned()),
            "the endpoint URL is diagnostic context, not a credential: {values:?}"
        );
        assert!(values.contains(&"sk-from-env".to_owned()), "{values:?}");

        let mut sources = Sources::new(std::env::temp_dir());
        sources = sources.with_env("SERVO_BASE_URL", "http://127.0.0.1:1/v1");
        let config = load(&sources, Some("local/qwen3")).expect("loads");
        let store: Arc<dyn SecretStore> =
            Arc::new(MemoryStore::with("provider/local", "sk-stored"));
        let stored = ConfiguredProviders::new(config, sources.env, Some(store))
            .with_factories([Arc::new(ChatCompletionsFactory) as Arc<dyn ProviderFactory>]);
        let values = stored.redaction_values("local/qwen3");
        assert!(values.contains(&"sk-stored".to_owned()), "{values:?}");
    }

    #[test]
    fn resolving_for_redaction_reads_a_stored_key_once() {
        let mut sources = Sources::new(std::env::temp_dir());
        sources = sources.with_env("SERVO_BASE_URL", "http://127.0.0.1:1/v1");
        let config = load(&sources, Some("local/qwen3")).expect("loads");
        let store = Arc::new(MemoryStore::with("provider/local", "sk-stored"));
        let providers = ConfiguredProviders::new(
            config,
            sources.env,
            Some(Arc::clone(&store) as Arc<dyn SecretStore>),
        )
        .with_factories([Arc::new(ChatCompletionsFactory) as Arc<dyn ProviderFactory>]);

        let (_, choice, _, values) = providers
            .resolve_with_redaction("local/qwen3")
            .expect("the stored key is found");

        assert_eq!(choice.model, "qwen3");
        assert!(values.contains(&"sk-stored".to_owned()), "{values:?}");
        assert_eq!(
            store.gets.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "redaction reuses the key resolved for the provider"
        );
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
