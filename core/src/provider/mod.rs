//! The encoders for the built-in endpoints. The first one is the only one: the
//! OpenAI-compatible Chat Completions dialect.

mod chat_completions;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use futures::FutureExt;
use futures::future::{BoxFuture, Shared};
use servo_agent_sdk::{
    Error, Provider, ProviderEndpoint, ProviderFactory, Result, SecretError, SecretStore,
    SecretValue,
};

use crate::config::{Config, Endpoint, KeySource};
use crate::plugins::RedactionBoundary;
use crate::session::{ModelChoice, Providers, ResolvedProvider, ResolvedProviderWithRedaction};

pub use chat_completions::ChatCompletions;

/// The headers `api`'s encoder sets on every request, which config may
/// therefore not set, and what to say when it tries. Only the built-in answers
/// here: a plugin's provider is handed the configured headers and refuses its
/// own when it is built.
pub(crate) fn reserved_headers(api: &str) -> (&'static [&'static str], &'static str) {
    match api {
        crate::config::DEFAULT_API => (
            chat_completions::OWN_HEADERS,
            chat_completions::OWN_HEADERS_HINT,
        ),
        _ => (&[], "it belongs to the HTTP connection"),
    }
}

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

    fn known_encoder_version(&self) -> Option<u32> {
        Some(ENCODER_VERSION)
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
    factory.create(endpoint, model).map_err(|error| {
        // `Error::Invalid` prints its own prefix, so a refusal is unwrapped
        // before it is wrapped again rather than reported as `Invalid: Invalid:`.
        let message = match error {
            Error::Invalid(message) => message,
            other => other.to_string(),
        };
        Error::Invalid(scrub(message, endpoint))
    })
}

/// The factory error with every credential `endpoint` carries replaced.
fn scrub(message: String, endpoint: &ProviderEndpoint) -> String {
    servo_agent_sdk::EndpointSecrets::from_endpoint(endpoint).scrub(&message)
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
                Error::from(SecretError::new(
                    format!(
                        "the environment variable {name} is not set, so the provider has no key"
                    ),
                    format!(
                        "export {name} with your key, or configure providers.<name>.api_key_secret"
                    ),
                ))
            }),
        KeySource::Secret(name) => {
            let Some(store) = store else {
                return Err(Error::from(SecretError::new(
                    format!(
                        "the key for this provider is the secret {name}, but no secret store is enabled"
                    ),
                    "enable the secrets plugin, or set an api_key_env for this provider".to_owned(),
                )));
            };
            store.get(name)?.ok_or_else(|| {
                Error::from(SecretError::new(
                    format!("the secret {name} is not in the keychain"),
                    format!("store it with servo secret set {name}"),
                ))
            })
        }
    }
}

/// The endpoints a [`Config`] names, built on demand for a model named after the
/// session started.
///
/// `/model` has to answer before anything is sent, so resolution re-runs the same
/// code startup used: the same spec form, the same api check, the same "is the key
/// set". A switch that would fail on its first request fails at the switch instead.
#[derive(Clone)]
pub struct ConfiguredProviders {
    config: Arc<Config>,
    env: Arc<BTreeMap<String, String>>,
    store: Option<Arc<dyn SecretStore>>,
    factories: Arc<BTreeMap<String, Arc<dyn ProviderFactory>>>,
    redaction: RedactionBoundary,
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
        let redaction = RedactionBoundary::new(None, store.clone());
        redaction.add_seeds(config.credential_values_from_env(&env));
        redaction.withhold(config.secret_env_names());
        Self {
            config: Arc::new(config),
            env: Arc::new(env),
            store,
            factories: Arc::new(BTreeMap::new()),
            redaction,
        }
    }

    /// Use `redaction` as the shared boundary this table seeds as credentials
    /// resolve. Metadata seeds and withheld variable names are added without
    /// reading the secret store.
    #[must_use]
    pub fn with_redaction(mut self, redaction: RedactionBoundary) -> Self {
        redaction.add_seeds(self.config.credential_values_from_env(&self.env));
        redaction.withhold(self.config.secret_env_names());
        self.redaction = redaction;
        self
    }

    /// The shared redaction boundary for this table.
    #[must_use]
    pub fn redaction(&self) -> RedactionBoundary {
        self.redaction.clone()
    }

    /// Replace the provider factories with the enabled plugins' registrations.
    #[must_use]
    pub fn with_factories(
        mut self,
        factories: impl IntoIterator<Item = Arc<dyn ProviderFactory>>,
    ) -> Self {
        self.factories = Arc::new(
            factories
                .into_iter()
                .map(|factory| (factory.api().to_owned(), factory))
                .collect(),
        );
        self
    }

    /// The registered factories keyed by api id.
    #[must_use]
    pub fn factories(&self) -> &BTreeMap<String, Arc<dyn ProviderFactory>> {
        self.factories.as_ref()
    }

    fn resolve_with_values(&self, spec: &str) -> Result<ResolvedProviderWithRedaction> {
        let (model, endpoint) = self
            .config
            .resolve_again(spec, &self.env, "the model you asked for")
            .map_err(|error| Error::Invalid(error.to_string()))?;
        let factory = self.factory_for(&model, &endpoint)?;
        let known_encoder_version = factory.known_encoder_version();
        let choice = ModelChoice {
            provider: model.provider.clone(),
            model: model.id.clone(),
            api: endpoint.api.clone(),
        };
        let reasoning = self.config.reasoning_profile(&model);
        let provider = Arc::new(LazyProvider {
            providers: self.clone(),
            id: endpoint.api.clone(),
            target: LazyTarget {
                model: model.id,
                endpoint: endpoint.clone(),
                factory,
            },
            known_encoder_version,
            reading: Mutex::default(),
        });
        let values = redaction_values_for(&endpoint, &self.env, None);
        Ok((provider, choice, reasoning, values))
    }

    /// The factory for `endpoint`, once the refusals that need no credential are
    /// made. Building the provider waits for the first request, so they are made
    /// here, where a session starts and a model switch is validated.
    fn factory_for(
        &self,
        model: &crate::config::ResolvedModel,
        endpoint: &Endpoint,
    ) -> Result<Arc<dyn ProviderFactory>> {
        if endpoint.api == crate::config::DEFAULT_API {
            chat_completions::refuse_discarded_answers(&endpoint.extra_body)?;
        }
        self.factories.get(&endpoint.api).cloned().ok_or_else(|| {
            let known: Vec<&str> = self.factories.keys().map(String::as_str).collect();
            Error::Invalid(format!(
                "provider {0} uses api {1}, which no enabled plugin implements (registered: {2})",
                model.provider,
                endpoint.api,
                known.join(", ")
            ))
        })
    }

    fn build_lazy_provider(&self, target: &LazyTarget) -> Result<Arc<dyn Provider>> {
        let key = resolve_key(&target.endpoint, &self.env, self.store.as_deref())?;
        self.redaction.add_seeds([key.expose_secret()]);
        create_provider(
            target.factory.as_ref(),
            &ProviderEndpoint::new(target.endpoint.api.clone())
                .with_base_url(Some(target.endpoint.base_url.clone()))
                .with_api_key(Some(key.expose_secret().to_owned()))
                .with_extra_body(target.endpoint.extra_body.clone())
                .with_headers(target.endpoint.headers.clone()),
            &target.model,
        )
    }

    fn lazy_provider(
        &self,
        model: crate::config::ResolvedModel,
        endpoint: Endpoint,
    ) -> Result<Arc<dyn Provider>> {
        let factory = self.factory_for(&model, &endpoint)?;
        let known_encoder_version = factory.known_encoder_version();
        let provider = LazyProvider {
            providers: self.clone(),
            id: endpoint.api.clone(),
            target: LazyTarget {
                model: model.id,
                endpoint,
                factory,
            },
            known_encoder_version,
            reading: Mutex::default(),
        };
        Ok(Arc::new(provider))
    }

    /// A primary provider that resolves its key and factory on first use.
    ///
    /// Building this reads only config and the environment snapshot, so a
    /// session starts without an unlocked keychain.
    ///
    /// # Errors
    ///
    /// The configured api has no enabled factory.
    pub fn lazy_primary(&self) -> Result<Arc<dyn Provider>> {
        self.lazy_provider(self.config.model.clone(), self.config.endpoint.clone())
    }

    /// A summarizer provider that resolves its role endpoint on first use.
    ///
    /// # Errors
    ///
    /// The summarizer role endpoint is invalid or its api has no enabled
    /// factory.
    pub fn lazy_summarizer(&self) -> Result<ResolvedProvider> {
        let (model, mut endpoint) = self
            .config
            .resolve_role(servo_agent_sdk::ModelRole::Summarizer, &self.env)
            .map_err(|error| Error::Invalid(error.to_string()))?;
        // It is asked with no tool, and an endpoint rejects these without one.
        for knob in ["tool_choice", "parallel_tool_calls"] {
            endpoint.extra_body.remove(knob);
        }
        let reasoning = self.config.reasoning_profile(&model);
        let choice = ModelChoice {
            provider: model.provider.clone(),
            model: model.id.clone(),
            api: endpoint.api.clone(),
        };
        let provider = self.lazy_provider(model, endpoint)?;
        Ok((provider, choice, reasoning))
    }
}

#[derive(Clone)]
struct LazyTarget {
    model: String,
    endpoint: Endpoint,
    factory: Arc<dyn ProviderFactory>,
}

struct LazyProvider {
    providers: ConfiguredProviders,
    id: String,
    target: LazyTarget,
    known_encoder_version: Option<u32>,
    /// The last read of the key, which may still be going on.
    reading: Mutex<Option<Reading>>,
}

/// One read of a provider's key, for everyone who waits for it.
type Reading = Shared<BoxFuture<'static, Result<Arc<dyn Provider>>>>;

fn setup_error(error: Error) -> Error {
    match error {
        Error::Invalid(message) => {
            Error::Invalid(format!("the provider could not be set up: {message}"))
        }
        other => other,
    }
}

impl LazyProvider {
    /// The provider, once its key has been read.
    fn resolved(&self) -> Option<Arc<dyn Provider>> {
        self.reading().as_ref()?.peek()?.as_ref().ok().cloned()
    }

    /// The read to wait for: the one that is going on or gave the key, or else a new one.
    fn read(&self) -> Reading {
        let mut last = self.reading();
        // A refusal is for those who waited for it. Whoever comes later asks again.
        let refused = |last: &&Reading| matches!(last.peek(), Some(Err(_)));
        if let Some(last) = last.as_ref().filter(|last| !refused(last)) {
            return last.clone();
        }
        let providers = self.providers.clone();
        let target = self.target.clone();
        let reading = async move {
            tokio::task::spawn_blocking(move || providers.build_lazy_provider(&target))
                .await
                .map_err(|error| {
                    Error::Other(format!(
                        "the task preparing the provider did not finish: {error}"
                    ))
                })?
                .map_err(setup_error)
        };
        let reading = reading.boxed().shared();
        // To its end, whoever still waits. The prompt that an interrupted turn raised goes
        // on standing, and a second one would ask for what the owner is about to give.
        tokio::spawn(reading.clone());
        last.insert(reading).clone()
    }

    fn reading(&self) -> MutexGuard<'_, Option<Reading>> {
        self.reading.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl std::fmt::Debug for LazyProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LazyProvider")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

#[async_trait::async_trait]
impl Provider for LazyProvider {
    fn id(&self) -> &str {
        &self.id
    }

    fn encode(&self, req: &servo_agent_sdk::ModelRequest) -> Result<servo_agent_sdk::WireRequest> {
        let provider = self.resolved().ok_or_else(|| {
            Error::Invalid(
                "the provider must be prepared before it can encode a request".to_owned(),
            )
        })?;
        provider.encode(req)
    }

    fn encoder_version(&self) -> u32 {
        self.resolved()
            .map_or(self.known_encoder_version.unwrap_or(0), |provider| {
                provider.encoder_version()
            })
    }

    fn known_encoder_version(&self) -> Option<u32> {
        self.known_encoder_version
    }

    fn accepts_reasoning_effort(&self, effort: &servo_agent_sdk::ReasoningEffort) -> Result<()> {
        match self.resolved() {
            Some(provider) => provider.accepts_reasoning_effort(effort),
            None => self.target.factory.accepts_reasoning_effort(effort),
        }
    }

    async fn prepare(&self) -> Result<()> {
        self.read().await.map(drop)
    }

    async fn send(
        &self,
        wire: servo_agent_sdk::WireRequest,
        cancel: servo_agent_sdk::CancellationToken,
    ) -> Result<servo_agent_sdk::BoxStream<'static, Result<servo_agent_sdk::ModelDelta>>> {
        self.read().await?.send(wire, cancel).await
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
        redaction_values_for(&endpoint, &self.env, None)
    }

    fn resolve_with_redaction(&self, spec: &str) -> Result<ResolvedProviderWithRedaction> {
        self.resolve_with_values(spec)
    }

    fn resolve_summarizer(&self) -> Result<ResolvedProvider> {
        self.lazy_summarizer()
    }

    fn summarizer_window(&self) -> Option<u64> {
        self.config
            .reasoning_profile(&self.config.model_roles.summarizer)
            .context_window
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
pub(crate) mod tests;
