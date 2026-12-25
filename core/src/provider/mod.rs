//! The encoders for the built-in endpoints: the OpenAI-compatible Chat Completions
//! dialect, the Anthropic Messages API, the OpenAI Responses API, and Google's
//! Generate Content and Interactions APIs.

mod chat_completions;
mod generate_content;
#[cfg(test)]
mod golden;
mod http;
mod interactions;
mod messages;
mod responses;
mod systemone;

use std::collections::BTreeMap;
use std::sync::Arc;

use servo_agent_sdk::{
    DecisionFactory, Error, Provider, ProviderEndpoint, ProviderFactory, Result, SecretError,
    SecretStore, SecretValue,
};

use crate::config::{
    CacheMode, Config, Cutoff, Endpoint, GENERATE_CONTENT_API, INTERACTIONS_API, KeySource,
    MESSAGES_API, RESPONSES_API, ReviewerModel, SYSTEMONE_API,
};
use crate::decision::{Judge, JudgeKind};
use crate::plugins::RedactionBoundary;
use crate::retry::RetryPolicy;
use crate::session::{ModelChoice, Providers, ResolvedProvider, ResolvedProviderWithRedaction};

pub use chat_completions::ChatCompletions;
pub use systemone::SystemOneFactory;

/// The headers `api`'s encoder sets on every request, which config may
/// therefore not set, and what to say when it tries. Only the built-ins answer
/// here: a plugin's provider is handed the configured headers and refuses its
/// own when it is built.
pub(crate) fn reserved_headers(api: &str) -> (&'static [&'static str], &'static str) {
    match api {
        crate::config::DEFAULT_API => (
            chat_completions::OWN_HEADERS,
            chat_completions::OWN_HEADERS_HINT,
        ),
        MESSAGES_API => (messages::OWN_HEADERS, messages::OWN_HEADERS_HINT),
        RESPONSES_API | SYSTEMONE_API => (
            chat_completions::OWN_HEADERS,
            chat_completions::OWN_HEADERS_HINT,
        ),
        GENERATE_CONTENT_API => (
            generate_content::OWN_HEADERS,
            generate_content::OWN_HEADERS_HINT,
        ),
        INTERACTIONS_API => (interactions::OWN_HEADERS, interactions::OWN_HEADERS_HINT),
        _ => (&[], "it belongs to the HTTP connection"),
    }
}

/// How the prompt cache of an endpoint that speaks `api` is fed when the config
/// does not say. Anthropic caches only where a request asks it to.
pub(crate) fn default_cache_mode(api: &str) -> CacheMode {
    if api == MESSAGES_API {
        CacheMode::Markers
    } else {
        CacheMode::Prefix
    }
}

/// Whether `api` refuses a request that states no output limit.
pub(crate) fn requires_output_limit(api: &str) -> bool {
    api == MESSAGES_API
}

/// Whether the API takes a key that names the conversation a prompt cache belongs to.
pub(crate) fn takes_cache_key(api: &str) -> bool {
    api == RESPONSES_API
}

/// Whether the endpoint takes Google's newer form of a structured answer. Only
/// Google's own hosts are known to: gateways may offer just the older one.
pub(crate) fn takes_google_response_format(api: &str, base_url: &str) -> bool {
    api == GENERATE_CONTENT_API
        && reqwest::Url::parse(base_url).is_ok_and(|url| {
            url.host_str()
                .is_some_and(|host| host == "googleapis.com" || host.ends_with(".googleapis.com"))
        })
}

/// Which replies' thinking a request may send back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ThinkingRule {
    /// Those that still follow exactly what they were made from.
    Conversation,
    /// Those the same model of the same provider entry made.
    Model,
    /// Those any model of the same provider entry made.
    Provider,
}

/// The rule for thinking on `api`, or `None` for an API whose thinking is neither
/// signed nor encrypted.
pub(crate) fn thinking_rule(api: &str) -> Option<ThinkingRule> {
    match api {
        MESSAGES_API => Some(ThinkingRule::Conversation),
        RESPONSES_API | GENERATE_CONTENT_API => Some(ThinkingRule::Model),
        INTERACTIONS_API => Some(ThinkingRule::Provider),
        _ => None,
    }
}

/// Whether the provider data on a reply's text vouches for its words. On
/// `responses` it is the message's `phase`, a label that has to go back even when
/// the words have changed.
pub(crate) fn signs_text(api: &str) -> bool {
    api != RESPONSES_API
}

/// How long the TCP/TLS connection may take to establish.
pub(crate) const CONNECT_TIMEOUT_S: u64 = 15;

static SHARED_HTTP_CLIENT: std::sync::OnceLock<std::result::Result<reqwest::Client, String>> =
    std::sync::OnceLock::new();

/// The one HTTP client of every provider, sharing connection pools and TLS sessions
/// across rebuilds, model switches, and background requests.
///
/// Only construction is shared; the connect timeout is fixed here and each
/// request keeps its own response deadlines.
pub(crate) fn shared_http_client() -> Result<reqwest::Client, String> {
    SHARED_HTTP_CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .connect_timeout(std::time::Duration::from_secs(CONNECT_TIMEOUT_S))
                .redirect(same_origin_redirects())
                .build()
                .map_err(|error| error.to_string())
        })
        .clone()
}

/// The most redirects one request follows.
const MAX_REDIRECTS: usize = 10;

/// Follow only a 307 or 308 that stays on the origin the config names.
///
/// On a change of host reqwest removes `authorization` but not `x-api-key` or a
/// configured header, so another origin would be sent the key and the conversation.
/// The other statuses would turn the request into a GET with no body.
fn same_origin_redirects() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        let keeps_the_body = matches!(attempt.status().as_u16(), 307 | 308);
        let same_origin = attempt
            .previous()
            .first()
            .is_some_and(|original| original.origin() == attempt.url().origin());
        if !keeps_the_body || !same_origin {
            attempt.stop()
        } else if attempt.previous().len() > MAX_REDIRECTS {
            attempt.error(format!("followed more than {MAX_REDIRECTS} redirects"))
        } else {
            attempt.follow()
        }
    })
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
        Some(chat_completions::ENCODER_VERSION)
    }
}

/// The built-in factory for the Anthropic Messages API.
#[derive(Clone, Copy, Debug, Default)]
pub struct MessagesFactory;

impl ProviderFactory for MessagesFactory {
    fn api(&self) -> &str {
        MESSAGES_API
    }

    fn create(&self, endpoint: &ProviderEndpoint, model: &str) -> Result<Arc<dyn Provider>> {
        let resolved = Endpoint {
            api: endpoint.api.clone(),
            base_url: endpoint
                .base_url
                .clone()
                .unwrap_or_else(|| "https://api.anthropic.com/v1".to_owned()),
            key: KeySource::Env("ANTHROPIC_API_KEY".to_owned()),
            extra_body: endpoint.extra_body.clone(),
            headers: endpoint.headers.clone(),
        };
        let key = endpoint.api_key.clone().unwrap_or_default();
        Ok(Arc::new(messages::Messages::with_key(
            &resolved, model, key,
        )?))
    }

    fn known_encoder_version(&self) -> Option<u32> {
        Some(messages::encoder::ENCODER_VERSION)
    }
}

/// The built-in factory for the OpenAI Responses API.
#[derive(Clone, Copy, Debug, Default)]
pub struct ResponsesFactory;

impl ProviderFactory for ResponsesFactory {
    fn api(&self) -> &str {
        RESPONSES_API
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
        let key = endpoint.api_key.clone().unwrap_or_default();
        Ok(Arc::new(responses::Responses::with_key(
            &resolved, model, key,
        )?))
    }

    fn known_encoder_version(&self) -> Option<u32> {
        Some(responses::encoder::ENCODER_VERSION)
    }
}

/// The built-in factory for Google's Generate Content API.
#[derive(Clone, Copy, Debug, Default)]
pub struct GenerateContentFactory;

impl ProviderFactory for GenerateContentFactory {
    fn api(&self) -> &str {
        GENERATE_CONTENT_API
    }

    fn create(&self, endpoint: &ProviderEndpoint, model: &str) -> Result<Arc<dyn Provider>> {
        let resolved = Endpoint {
            api: endpoint.api.clone(),
            base_url: endpoint
                .base_url
                .clone()
                .unwrap_or_else(|| "https://generativelanguage.googleapis.com/v1beta".to_owned()),
            key: KeySource::Env("GEMINI_API_KEY".to_owned()),
            extra_body: endpoint.extra_body.clone(),
            headers: endpoint.headers.clone(),
        };
        let key = endpoint.api_key.clone().unwrap_or_default();
        Ok(Arc::new(generate_content::GenerateContent::with_key(
            &resolved, model, key,
        )?))
    }

    fn known_encoder_version(&self) -> Option<u32> {
        Some(generate_content::encoder::ENCODER_VERSION)
    }
}

/// The built-in factory for the Google Interactions API.
#[derive(Clone, Copy, Debug, Default)]
pub struct InteractionsFactory;

impl ProviderFactory for InteractionsFactory {
    fn api(&self) -> &str {
        INTERACTIONS_API
    }

    fn create(&self, endpoint: &ProviderEndpoint, model: &str) -> Result<Arc<dyn Provider>> {
        let resolved = Endpoint {
            api: endpoint.api.clone(),
            base_url: endpoint
                .base_url
                .clone()
                .unwrap_or_else(|| "https://generativelanguage.googleapis.com/v1".to_owned()),
            key: KeySource::Env("GEMINI_API_KEY".to_owned()),
            extra_body: endpoint.extra_body.clone(),
            headers: endpoint.headers.clone(),
        };
        let key = endpoint.api_key.clone().unwrap_or_default();
        Ok(Arc::new(interactions::Interactions::with_key(
            &resolved, model, key,
        )?))
    }

    fn known_encoder_version(&self) -> Option<u32> {
        Some(interactions::encoder::ENCODER_VERSION)
    }
}

pub(crate) use chat_completions::EncodeError;
#[cfg(test)]
pub(crate) use chat_completions::{SUPPORTED_ENCODER_VERSIONS, encode_body_at};

/// Encode a request with one historical version of an API's encoder.
pub(crate) type EncodeAt = fn(
    u32,
    &str,
    &serde_json::Map<String, serde_json::Value>,
    &servo_agent_sdk::ModelRequest,
) -> std::result::Result<servo_agent_sdk::WireRequest, EncodeError>;

/// The frozen encoders this build has for one API.
#[derive(Clone, Copy)]
pub(crate) struct FrozenEncoders {
    /// The version new requests are written with.
    pub(crate) current: u32,
    pub(crate) supported: &'static [u32],
    pub(crate) encode_at: EncodeAt,
}

/// The encoders that can rebuild a stored request `api` wrote. A plugin's
/// provider has none here.
pub(crate) fn frozen_encoders(api: &str) -> Option<FrozenEncoders> {
    match api {
        crate::config::DEFAULT_API => Some(FrozenEncoders {
            current: chat_completions::ENCODER_VERSION,
            supported: chat_completions::SUPPORTED_ENCODER_VERSIONS,
            encode_at: chat_completions::encode_body_at,
        }),
        MESSAGES_API => Some(FrozenEncoders {
            current: messages::encoder::ENCODER_VERSION,
            supported: messages::encoder::SUPPORTED_ENCODER_VERSIONS,
            encode_at: messages::encoder::encode_body_at,
        }),
        RESPONSES_API => Some(FrozenEncoders {
            current: responses::encoder::ENCODER_VERSION,
            supported: responses::encoder::SUPPORTED_ENCODER_VERSIONS,
            encode_at: responses::encoder::encode_body_at,
        }),
        GENERATE_CONTENT_API => Some(FrozenEncoders {
            current: generate_content::encoder::ENCODER_VERSION,
            supported: generate_content::encoder::SUPPORTED_ENCODER_VERSIONS,
            encode_at: generate_content::encoder::encode_body_at,
        }),
        INTERACTIONS_API => Some(FrozenEncoders {
            current: interactions::encoder::ENCODER_VERSION,
            supported: interactions::encoder::SUPPORTED_ENCODER_VERSIONS,
            encode_at: interactions::encoder::encode_body_at,
        }),
        _ => None,
    }
}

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
    decision_factories: Arc<BTreeMap<String, Arc<dyn DecisionFactory>>>,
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

/// Refuse a `tool_choice` that `model` rejects, for a model a session talks to. A
/// summarizer or a titler offers no tool, so its request carries no choice.
fn refuse_forced_call(
    model: &str,
    endpoint: &Endpoint,
    reasoning: &crate::config::ReasoningProfile,
) -> Result<()> {
    if endpoint.api != MESSAGES_API {
        return Ok(());
    }
    messages::refuse_forced_call(model, &reasoning.request, &endpoint.extra_body)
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
            decision_factories: Arc::new(BTreeMap::new()),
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

    /// Replace the decision APIs with the enabled plugins' registrations.
    #[must_use]
    pub fn with_decision_factories(
        mut self,
        factories: impl IntoIterator<Item = Arc<dyn DecisionFactory>>,
    ) -> Self {
        self.decision_factories = Arc::new(
            factories
                .into_iter()
                .map(|factory| (factory.api().to_owned(), factory))
                .collect(),
        );
        self
    }

    pub(crate) fn config(&self) -> &Config {
        &self.config
    }

    /// Whether the models of `provider` answer questions and hold no conversation.
    pub(crate) fn decides(&self, provider: &str) -> bool {
        self.config
            .providers
            .get(provider)
            .is_some_and(|provider| self.decision_factories.contains_key(&provider.api))
    }

    /// The model `reviewer` names, ready to be asked. Its key is read here, so that one
    /// that is missing is found before the first question.
    ///
    /// `cutoff` is one that was chosen elsewhere, and wins over the config's.
    pub(crate) fn judge(&self, reviewer: &ReviewerModel, cutoff: Option<Cutoff>) -> Result<Judge> {
        let model = &reviewer.model;
        let mut endpoint = self
            .config
            .resolve_reviewer(reviewer, &self.env)
            .map_err(|error| Error::Invalid(error.to_string()))?;
        let choice = ModelChoice {
            provider: model.provider.clone(),
            model: model.id.clone(),
            api: endpoint.api.clone(),
        };
        let kind = if let Some(factory) = self.decision_factories.get(&endpoint.api) {
            let key = resolve_key(&endpoint, &self.env, self.store.as_deref())?;
            self.redaction.add_seeds([key.expose_secret()]);
            let (configured, set) = self.config.flag_above(model);
            JudgeKind::Decision {
                model: factory.create(&wire_endpoint(&endpoint, &key), &model.id)?,
                cutoff: cutoff.unwrap_or(configured),
                cutoff_set: set || cutoff.is_some(),
                window: self.config.reasoning_profile(model).context_window,
            }
        } else {
            for knob in ["tool_choice", "parallel_tool_calls"] {
                endpoint.extra_body.remove(knob);
            }
            let factory = self.factory_for(model, &endpoint)?;
            let mut profile = self.config.reasoning_profile(model);
            profile.dialect.google_response_format =
                takes_google_response_format(&endpoint.api, &endpoint.base_url);
            let target = LazyTarget {
                model: model.id.clone(),
                endpoint,
                factory,
            };
            JudgeKind::Ordinary {
                provider: self.build_lazy_provider(&target)?,
                profile: Box::new(profile),
                structured: self.config.structured_output(model) == Some(true),
            }
        };
        Ok(Judge {
            choice,
            kind,
            retry: RetryPolicy::default(),
        })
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
        let mut reasoning = self.config.reasoning_profile(&model);
        // `SERVO_BASE_URL` can point a provider somewhere its config does not say.
        reasoning.dialect.google_response_format =
            takes_google_response_format(&endpoint.api, &endpoint.base_url);
        refuse_forced_call(&model.id, &endpoint, &reasoning)?;
        let provider = Arc::new(LazyProvider {
            providers: self.clone(),
            id: endpoint.api.clone(),
            target: LazyTarget {
                model: model.id,
                endpoint: endpoint.clone(),
                factory,
            },
            known_encoder_version,
            resolved: tokio::sync::OnceCell::new(),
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
        if endpoint.api == SYSTEMONE_API {
            return Err(Error::Invalid(format!(
                "{}/{} is a decision model, which answers questions and cannot hold a \
                 conversation: use it for model.permissions or model.decision",
                model.provider, model.id
            )));
        }
        if endpoint.api == crate::config::DEFAULT_API {
            chat_completions::refuse_discarded_answers(&endpoint.extra_body)?;
        }
        if endpoint.api == MESSAGES_API {
            messages::refuse_removed_params(&endpoint.extra_body)?;
        }
        if endpoint.api == RESPONSES_API {
            responses::refuse_unsupported(&endpoint.extra_body)?;
        }
        if endpoint.api == GENERATE_CONTENT_API {
            generate_content::refuse_stored_or_discarded(&endpoint.extra_body)?;
        }
        if endpoint.api == INTERACTIONS_API {
            interactions::refuse_params(&endpoint.extra_body)?;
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
            &wire_endpoint(&target.endpoint, &key),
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
            resolved: tokio::sync::OnceCell::new(),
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
    /// The configured api has no enabled factory, or the model rejects a setting.
    pub fn lazy_primary(&self) -> Result<Arc<dyn Provider>> {
        let (model, endpoint) = (&self.config.model, &self.config.endpoint);
        refuse_forced_call(&model.id, endpoint, &self.config.reasoning_profile(model))?;
        self.lazy_provider(model.clone(), endpoint.clone())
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

/// `endpoint` as a factory is given it.
fn wire_endpoint(endpoint: &Endpoint, key: &SecretValue) -> ProviderEndpoint {
    ProviderEndpoint::new(endpoint.api.clone())
        .with_base_url(Some(endpoint.base_url.clone()))
        .with_api_key(Some(key.expose_secret().to_owned()))
        .with_extra_body(endpoint.extra_body.clone())
        .with_headers(endpoint.headers.clone())
}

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
    resolved: tokio::sync::OnceCell<Arc<dyn Provider>>,
}

fn setup_error(error: Error) -> Error {
    match error {
        Error::Invalid(message) => {
            Error::Invalid(format!("the provider could not be set up: {message}"))
        }
        other => other,
    }
}

impl LazyProvider {
    async fn resolved(&self) -> Result<Arc<dyn Provider>> {
        let providers = self.providers.clone();
        let target = LazyTarget {
            model: self.target.model.clone(),
            endpoint: self.target.endpoint.clone(),
            factory: Arc::clone(&self.target.factory),
        };
        self.resolved
            .get_or_try_init(|| async move {
                tokio::task::spawn_blocking(move || providers.build_lazy_provider(&target))
                    .await
                    .map_err(|error| {
                        Error::Other(format!(
                            "the task preparing the provider did not finish: {error}"
                        ))
                    })?
                    .map_err(setup_error)
            })
            .await
            .map(Arc::clone)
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
        let provider = self.resolved.get().ok_or_else(|| {
            Error::Invalid(
                "the provider must be prepared before it can encode a request".to_owned(),
            )
        })?;
        provider.encode(req)
    }

    fn encoder_version(&self) -> u32 {
        self.resolved
            .get()
            .map_or(self.known_encoder_version.unwrap_or(0), |provider| {
                provider.encoder_version()
            })
    }

    fn known_encoder_version(&self) -> Option<u32> {
        self.known_encoder_version
    }

    fn accepts_reasoning_effort(&self, effort: &servo_agent_sdk::ReasoningEffort) -> Result<()> {
        match self.resolved.get() {
            Some(provider) => provider.accepts_reasoning_effort(effort),
            None => self.target.factory.accepts_reasoning_effort(effort),
        }
    }

    async fn prepare(&self) -> Result<()> {
        self.resolved().await.map(|_| ())
    }

    async fn send(
        &self,
        wire: servo_agent_sdk::WireRequest,
        cancel: servo_agent_sdk::CancellationToken,
    ) -> Result<servo_agent_sdk::BoxStream<'static, Result<servo_agent_sdk::ModelDelta>>> {
        self.resolved().await?.send(wire, cancel).await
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
    (http::event_end(buffer), http::data_of(buffer))
}

#[cfg(test)]
mod tests;
