//! The encoders for the built-in endpoints. The first one is the only one: the
//! OpenAI-compatible Chat Completions dialect.

mod chat_completions;

use std::collections::BTreeMap;
use std::sync::Arc;

use servo_agent_sdk::{
    Error, Provider, ProviderEndpoint, ProviderFactory, Result, SecretError, SecretStore,
    SecretValue,
};

use crate::config::{Config, Endpoint, KeySource};
use crate::session::{ModelChoice, Providers, ResolvedProvider, ResolvedProviderWithRedaction};

pub use chat_completions::ChatCompletions;

/// How long the TCP/TLS connection may take to establish.
pub(crate) const CONNECT_TIMEOUT_S: u64 = 15;

static SHARED_HTTP_CLIENT: std::sync::OnceLock<std::result::Result<reqwest::Client, String>> =
    std::sync::OnceLock::new();

/// The process's one HTTP client, sharing connection pools and TLS sessions across
/// provider rebuilds, model switches, and background requests.
///
/// Only construction is shared; the connect timeout is fixed here and each
/// request keeps its own response deadlines.
pub(crate) fn shared_http_client() -> Result<reqwest::Client, String> {
    SHARED_HTTP_CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .connect_timeout(std::time::Duration::from_secs(CONNECT_TIMEOUT_S))
                .build()
                .map_err(|error| error.to_string())
        })
        .clone()
}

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
pub(crate) use chat_completions::{
    ENCODER_VERSION, EncodeError, SUPPORTED_ENCODER_VERSIONS, encode_body_at, supports_version,
};

/// Run a plugin provider factory against `endpoint` for `model`.
///
/// # Errors
///
/// The factory's own refusal, as [`Error::Invalid`] with the credentials
/// replaced.
pub fn create_provider(
    factory: &dyn ProviderFactory,
    endpoint: &ProviderEndpoint,
    model: &str,
) -> Result<Arc<dyn Provider>> {
    factory
        .create(endpoint, model)
        .map_err(|error| Error::Invalid(scrub(error.to_string(), endpoint)))
}

/// The factory error with every credential `endpoint` carries replaced.
fn scrub(message: String, endpoint: &ProviderEndpoint) -> String {
    servo_agent_sdk::EndpointSecrets::from_endpoint(endpoint).scrub(&message)
}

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
    /// Keys already read from their source for this config, such as the one
    /// startup resolved, so building another view of the same provider does not
    /// read the keychain a second time.
    known_keys: BTreeMap<String, SecretValue>,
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
            .field("known_keys", &self.known_keys.len())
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
            known_keys: BTreeMap::new(),
        }
    }

    /// Seed a key already resolved from `source`, so creating a provider that
    /// names it does not read the environment or keychain again.
    #[must_use]
    pub fn with_resolved_key(mut self, source: KeySource, key: SecretValue) -> Self {
        self.known_keys.insert(key_source_id(&source), key);
        self
    }

    fn resolved_key(&self, endpoint: &Endpoint) -> Result<SecretValue> {
        if let Some(key) = self.known_keys.get(&key_source_id(&endpoint.key)) {
            return Ok(key.clone());
        }
        resolve_key(endpoint, &self.env, self.store.as_deref())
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
            .ok_or_else(|| {
                Error::from(SecretError {
                    problem: format!(
                        "the environment variable `{name}` is not set, so the provider has no key"
                    ),
                    hint: format!(
                        "export {name} with your key, or configure providers.<name>.api_key_secret"
                    ),
                })
            }),
        KeySource::Secret(name) => {
            let Some(store) = store else {
                return Err(Error::from(SecretError {
                    problem: format!(
                        "the key for this provider is the secret `{name}`, but no secret store is enabled"
                    ),
                    hint: "enable the `secrets` plugin, or set an `api_key_env` for this provider"
                        .to_owned(),
                }));
            };
            store.get(name)?.ok_or_else(|| {
                Error::from(SecretError {
                    problem: format!("the secret `{name}` is not in the keychain"),
                    hint: format!("store it with `servo secret set {name}`"),
                })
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
        self.build(model, endpoint)
    }

    /// The provider that serves `model` from `endpoint`, with its key resolved.
    fn build(
        &self,
        model: crate::config::ResolvedModel,
        endpoint: Endpoint,
    ) -> Result<ResolvedProviderWithRedaction> {
        let key = self.resolved_key(&endpoint)?;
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
        let provider = create_provider(
            factory.as_ref(),
            &ProviderEndpoint {
                api: endpoint.api.clone(),
                base_url: Some(endpoint.base_url.clone()),
                api_key: Some(key.expose_secret().to_owned()),
                extra_body: endpoint.extra_body.clone(),
                headers: endpoint.headers.clone(),
            },
            &model.id,
        )?;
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

fn key_source_id(source: &KeySource) -> String {
    match source {
        KeySource::Env(name) => format!("env:{name}"),
        KeySource::Secret(name) => format!("secret:{name}"),
    }
}

fn redaction_values_for(
    endpoint: &Endpoint,
    env: &BTreeMap<String, String>,
    key: Option<&str>,
) -> Vec<String> {
    let derived = servo_agent_sdk::EndpointSecrets::derive(
        Some(&endpoint.base_url),
        key,
        endpoint.headers.values().map(String::as_str),
        &endpoint.extra_body,
    );
    let mut values: Vec<String> = derived.values().to_vec();
    if let KeySource::Env(name) = &endpoint.key
        && let Some(value) = env.get(name)
    {
        values.push(value.clone());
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
        let key = self
            .resolved_key(&endpoint)
            .ok()
            .map(|key| key.expose_secret().to_owned());
        redaction_values_for(&endpoint, &self.env, key.as_deref())
    }

    fn resolve_with_redaction(&self, spec: &str) -> Result<ResolvedProviderWithRedaction> {
        self.resolve_with_values(spec)
    }

    fn resolve_summarizer(&self) -> Result<ResolvedProvider> {
        let (model, endpoint) = self
            .config
            .resolve_role(servo_agent_sdk::ModelRole::Summarizer, &self.env)
            .map_err(|error| Error::Invalid(error.to_string()))?;
        let (provider, choice, reasoning, _) = self.build(model, endpoint)?;
        Ok((provider, choice, reasoning))
    }
}
#[cfg(feature = "fuzz")]
pub(crate) fn fuzz_sse(buffer: &[u8]) -> (Option<usize>, Option<String>) {
    (
        chat_completions::event_end(buffer),
        chat_completions::data_of(buffer),
    )
}

#[cfg(test)]
mod tests;
