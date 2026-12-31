//! The encoders for the built-in endpoints: the OpenAI-compatible Chat Completions
//! dialect, the Anthropic Messages API, the OpenAI Responses API, and Google's
//! Generate Content and Interactions APIs.

mod chat_completions;
mod check;
mod classify;
mod conversation;
mod generate_content;
#[cfg(test)]
mod golden;
mod http;
mod interactions;
mod list;
mod messages;
mod offers;
mod order;
mod probe;
mod responses;
mod systemone;

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use futures::FutureExt;
use futures::future::{BoxFuture, Shared};
use futures::stream::{BoxStream, StreamExt};
use servo_agent_sdk::{
    ContentPart, DecisionFactory, Error, ListedModel, ModelDelta, ModelListFormat, ModelOffers,
    OwnChoice, Provider, ProviderEndpoint, ProviderError, ProviderFactory, ProviderOpaque, Result,
    SecretError, SecretStore, SecretValue,
};

use crate::config::{
    BackupSwitch, CacheMode, Config, Cutoff, Endpoint, GENERATE_CONTENT_API, INTERACTIONS_API,
    KeySource, MESSAGES_API, ModelListing, RESPONSES_API, ResolvedModel, ReviewerModel,
    SYSTEMONE_API,
};
use crate::decision::{Judge, JudgeKind};
use crate::own_model::OwnServed;
use crate::plugins::RedactionBoundary;
use crate::retry::RetryPolicy;
use crate::session::{
    BackupSummarizer, ModelChoice, OffersAsked, Providers, ResolvedProvider,
    ResolvedProviderWithRedaction,
};

pub use chat_completions::ChatCompletions;
pub use check::{KeyVerdict, ProviderCheck, check_provider, keep_listing, running_locally};
pub use list::model_list_is_public;
pub use probe::{Probe, ProbeAnswer, ProbeOutcome, ProbeReport, ProbeSubject};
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

/// Whether a request over `api` can mark what the endpoint should cache. A plugin's API
/// is taken at the config's word.
pub(crate) fn takes_cache_markers(api: &str) -> bool {
    !matches!(api, RESPONSES_API | GENERATE_CONTENT_API | INTERACTIONS_API)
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

/// The most one reply may hold: its text, reasoning, tool calls, and the data that
/// goes with them. Several times what the longest reply a model gives comes to.
const MAX_REPLY_BYTES: usize = 16 << 20;

/// The most tool calls one reply may hold.
const MAX_REPLY_TOOL_CALLS: usize = 256;

/// `stream`, ending in an error once the reply holds more than Servo keeps. Every
/// provider a config names is read through this, the built-in ones and a plugin's.
pub(crate) fn bounded_reply(
    stream: BoxStream<'static, Result<ModelDelta>>,
) -> BoxStream<'static, Result<ModelDelta>> {
    let state = (stream, ReplySize::default(), false);
    Box::pin(futures::stream::unfold(
        state,
        |(mut stream, mut size, over)| async move {
            if over {
                return None;
            }
            let item = stream.next().await?;
            let refused = item.as_ref().ok().and_then(|delta| size.add(delta));
            match refused {
                Some(why) => Some((Err(ProviderError::Decode(why).into()), (stream, size, true))),
                None => Some((item, (stream, size, false))),
            }
        },
    ))
}

#[derive(Default)]
struct ReplySize {
    bytes: usize,
    /// A call is told apart by its place in the reply or by its id: one API gives
    /// each call a place, and another gives several the same one.
    places: HashSet<u32>,
    ids: HashSet<String>,
}

impl ReplySize {
    /// Count `delta`, and say why the reply is refused when it is one too many.
    fn add(&mut self, delta: &ModelDelta) -> Option<String> {
        let opaque = |data: &Option<ProviderOpaque>| {
            data.as_ref().map_or(0, |data| json_bytes(data.value()))
        };
        let bytes = match delta {
            ModelDelta::Text(text) => text.text.len() + opaque(&text.opaque),
            ModelDelta::Reasoning(thought) => thought.text.len() + opaque(&thought.opaque),
            ModelDelta::ToolCall {
                index,
                id,
                name,
                arguments,
                opaque: data,
            } => {
                self.places.insert(*index);
                if let Some(id) = id {
                    self.ids.insert(id.as_str().to_owned());
                }
                if self.places.len().max(self.ids.len()) > MAX_REPLY_TOOL_CALLS {
                    return Some(format!(
                        "the reply holds more than {MAX_REPLY_TOOL_CALLS} tool calls"
                    ));
                }
                name.as_ref().map_or(0, String::len)
                    + arguments.as_ref().map_or(0, String::len)
                    + opaque(data)
            }
            _ => 0,
        };
        self.bytes = self.bytes.saturating_add(bytes);
        (self.bytes > MAX_REPLY_BYTES)
            .then(|| format!("the reply holds more than {MAX_REPLY_BYTES} bytes"))
    }
}

/// About how many bytes `value` comes to as JSON.
fn json_bytes(value: &serde_json::Value) -> usize {
    use serde_json::Value;
    match value {
        Value::String(text) => text.len(),
        Value::Array(items) => items.iter().map(json_bytes).sum(),
        Value::Object(fields) => fields
            .iter()
            .map(|(key, value)| key.len() + json_bytes(value))
            .sum(),
        Value::Null | Value::Bool(_) | Value::Number(_) => 8,
    }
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

/// Where each built-in API's own provider serves it, for an endpoint with no URL.
const OPENAI_URL: &str = "https://api.openai.com/v1";
const ANTHROPIC_URL: &str = "https://api.anthropic.com/v1";
const GOOGLE_BETA_URL: &str = "https://generativelanguage.googleapis.com/v1beta";
const GOOGLE_URL: &str = "https://generativelanguage.googleapis.com/v1";

/// How long the TCP/TLS connection may take to establish.
pub(crate) const CONNECT_TIMEOUT_S: u64 = 15;

type SharedClient = std::sync::OnceLock<std::result::Result<reqwest::Client, String>>;

static SHARED_HTTP_CLIENT: SharedClient = std::sync::OnceLock::new();

/// The client for a server on this machine, which no proxy stands in front of.
static DIRECT_HTTP_CLIENT: SharedClient = std::sync::OnceLock::new();

/// The one HTTP client of every provider at `base_url`, sharing connection pools and
/// TLS sessions across rebuilds, model switches, and background requests. A request
/// to this machine takes no proxy, so that what it carries stays here.
///
/// Only construction is shared; the connect timeout is fixed here and each
/// request keeps its own response deadlines.
pub(crate) fn shared_http_client(base_url: &str) -> Result<reqwest::Client, String> {
    let direct = is_loopback_url(base_url);
    let shared = if direct {
        &DIRECT_HTTP_CLIENT
    } else {
        &SHARED_HTTP_CLIENT
    };
    shared
        .get_or_init(|| {
            let builder = reqwest::Client::builder()
                .connect_timeout(std::time::Duration::from_secs(CONNECT_TIMEOUT_S))
                .redirect(same_origin_redirects());
            let builder = if direct { builder.no_proxy() } else { builder };
            builder.build().map_err(|error| error.to_string())
        })
        .clone()
}

/// Whether `url` names a server on this machine: `localhost`, or a loopback address.
#[must_use]
pub fn is_loopback_url(url: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(url) else {
        return false;
    };
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.trim_end_matches('.');
    host == "localhost"
        || host.ends_with(".localhost")
        || host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<std::net::IpAddr>()
            .is_ok_and(|address| address.is_loopback())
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

/// The header that carries `key`, or none for a server that needs no key.
pub(crate) fn bearer(key: &str) -> Result<reqwest::header::HeaderMap> {
    let mut headers = reqwest::header::HeaderMap::new();
    if !key.is_empty() {
        let mut value =
            reqwest::header::HeaderValue::from_str(&format!("Bearer {key}")).map_err(|_| {
                Error::Invalid(
                    "the provider's key has a character that is not valid in a header".to_owned(),
                )
            })?;
        value.set_sensitive(true);
        headers.insert(reqwest::header::AUTHORIZATION, value);
    }
    Ok(headers)
}

/// The built-in factory for the OpenAI-compatible Chat Completions dialect.
#[derive(Clone, Copy, Debug, Default)]
pub struct ChatCompletionsFactory;

#[async_trait::async_trait]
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
                .unwrap_or_else(|| OPENAI_URL.to_owned()),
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

    async fn list_models(
        &self,
        endpoint: &ProviderEndpoint,
        format: ModelListFormat,
    ) -> Result<Option<Vec<ListedModel>>> {
        list::models::<chat_completions::Reply>(
            list::Publisher::OpenAi,
            OPENAI_URL,
            endpoint,
            format,
        )
        .await
    }
}

/// The built-in factory for the Anthropic Messages API.
#[derive(Clone, Copy, Debug, Default)]
pub struct MessagesFactory;

#[async_trait::async_trait]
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
                .unwrap_or_else(|| ANTHROPIC_URL.to_owned()),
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

    async fn list_models(
        &self,
        endpoint: &ProviderEndpoint,
        format: ModelListFormat,
    ) -> Result<Option<Vec<ListedModel>>> {
        list::models::<messages::decode::Decoder>(
            list::Publisher::Anthropic,
            ANTHROPIC_URL,
            endpoint,
            format,
        )
        .await
    }
}

/// The built-in factory for the OpenAI Responses API.
#[derive(Clone, Copy, Debug, Default)]
pub struct ResponsesFactory;

#[async_trait::async_trait]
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
                .unwrap_or_else(|| OPENAI_URL.to_owned()),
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

    async fn list_models(
        &self,
        endpoint: &ProviderEndpoint,
        format: ModelListFormat,
    ) -> Result<Option<Vec<ListedModel>>> {
        list::models::<responses::decode::Decoder>(
            list::Publisher::OpenAi,
            OPENAI_URL,
            endpoint,
            format,
        )
        .await
    }
}

/// The built-in factory for Google's Generate Content API.
#[derive(Clone, Copy, Debug, Default)]
pub struct GenerateContentFactory;

#[async_trait::async_trait]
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
                .unwrap_or_else(|| GOOGLE_BETA_URL.to_owned()),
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

    async fn list_models(
        &self,
        endpoint: &ProviderEndpoint,
        format: ModelListFormat,
    ) -> Result<Option<Vec<ListedModel>>> {
        list::models::<generate_content::decode::Decoder>(
            list::Publisher::Google,
            GOOGLE_BETA_URL,
            endpoint,
            format,
        )
        .await
    }
}

/// The built-in factory for the Google Interactions API.
#[derive(Clone, Copy, Debug, Default)]
pub struct InteractionsFactory;

#[async_trait::async_trait]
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
                .unwrap_or_else(|| GOOGLE_URL.to_owned()),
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

    async fn list_models(
        &self,
        endpoint: &ProviderEndpoint,
        format: ModelListFormat,
    ) -> Result<Option<Vec<ListedModel>>> {
        list::models::<generate_content::decode::Decoder>(
            list::Publisher::Google,
            GOOGLE_URL,
            endpoint,
            format,
        )
        .await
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
        KeySource::Unneeded => Ok(SecretValue::new("")),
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

/// What endpoints call the reasoning level, in an error's `param` or its message.
const EFFORT_FIELDS: &[&str] = &[
    "effort",
    "thinking_level",
    "thinkinglevel",
    "thinking level",
];

/// Whether the endpoint rejected the request for the reasoning level it asked for.
pub(crate) fn rejects_effort(error: &Error) -> bool {
    rejects_field(error, EFFORT_FIELDS)
}

/// Whether the endpoint rejected the request for a field with one of `names`, which
/// are lower case.
///
/// Every API answers with a status for an invalid request, and with the name of the
/// field in the envelope or in the message. Anything that names neither is some
/// other failure.
fn rejects_field(error: &Error, names: &[&str]) -> bool {
    let Error::Status {
        status: 400 | 422,
        message,
        api_error,
        ..
    } = error
    else {
        return false;
    };
    let names_it = |text: &str| {
        let text = text.to_ascii_lowercase();
        names.iter().any(|name| text.contains(name))
    };
    match api_error.as_ref().and_then(|error| error.param.as_deref()) {
        Some(param) if !param.is_empty() => names_it(param),
        _ => names_it(message),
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
    /// What a provider that routes by conversation is told this one is called.
    conversation: Arc<str>,
    /// The stored keys that were read already, so reading one again surprises nobody.
    read: Arc<Mutex<BTreeSet<String>>>,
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

/// Refuse what `api` does not take of `params`, which it would answer with an error on
/// every request.
fn refuse_untaken(api: &str, params: &serde_json::Map<String, serde_json::Value>) -> Result<()> {
    match api {
        crate::config::DEFAULT_API => chat_completions::refuse_discarded_answers(params),
        MESSAGES_API => messages::refuse_removed_params(params),
        RESPONSES_API => responses::refuse_unsupported(params),
        GENERATE_CONTENT_API => generate_content::refuse_stored_or_discarded(params),
        INTERACTIONS_API => interactions::refuse_params(params),
        _ => Ok(()),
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
            decision_factories: Arc::new(BTreeMap::new()),
            redaction,
            conversation: Arc::from("servo"),
            read: Arc::default(),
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

    /// Name the conversation that these providers are asked for.
    #[must_use]
    pub fn for_session(mut self, id: &str) -> Self {
        self.conversation = Arc::from(id);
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

    /// Servo's own folder, by the environment that the config is read with.
    pub(crate) fn home(&self) -> Option<std::path::PathBuf> {
        crate::config::servo_home(&self.env)
    }

    /// Whether `model` answers questions and holds no conversation.
    pub(crate) fn decides(&self, model: &crate::config::ResolvedModel) -> bool {
        let provider = self.config.provider_as_listed(&model.provider, &self.env);
        let api = provider.api_for(&model.id);
        api == SYSTEMONE_API || self.decision_factories.contains_key(api)
    }

    /// Whether every model of `provider` does.
    fn only_decides(&self, provider: &str) -> bool {
        self.config.providers.get(provider).is_some_and(|provider| {
            let mut apis = provider.possible_apis().into_iter();
            apis.all(|api| self.decision_factories.contains_key(api))
        })
    }

    /// Whether the key of `reviewer` is in the secret store, found without reading it.
    pub(crate) fn key_is_stored(&self, reviewer: &ReviewerModel) -> bool {
        let endpoint = self.config.resolve_reviewer(reviewer, &self.env);
        endpoint.is_ok_and(|endpoint| matches!(endpoint.key, KeySource::Secret(_)))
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
                model: factory.create(
                    &wire_endpoint(&endpoint, &key, &self.conversation),
                    &model.id,
                )?,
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
        self.resolved_at(model, endpoint)
    }

    /// `model` as a session asks it, served from `endpoint`.
    fn resolved_at(
        &self,
        model: ResolvedModel,
        endpoint: Endpoint,
    ) -> Result<ResolvedProviderWithRedaction> {
        let factory = self.factory_for(&model, &endpoint)?;
        let known_encoder_version = factory.known_encoder_version();
        let choice = ModelChoice {
            provider: model.provider.clone(),
            model: model.id.clone(),
            api: endpoint.api.clone(),
        };
        let mut reasoning = self.config.reasoning_profile_at(&model, Some(&endpoint));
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
        if self.decides(model) {
            return Err(Error::Invalid(format!(
                "{}/{} is a decision model, which answers questions and cannot hold a \
                 conversation: use it for model.permissions or model.decision",
                model.provider, model.id
            )));
        }
        let request = self
            .config
            .reasoning_profile_at(model, Some(endpoint))
            .request;
        refuse_untaken(&endpoint.api, &endpoint.extra_body)
            .and_then(|()| refuse_untaken(&endpoint.api, &request))
            .map_err(|error| self.name_the_way_back(error, model, endpoint))?;
        self.registered(&model.provider, &endpoint.api)
    }

    /// `error`, a setting `endpoint`'s API does not take, with the API that may take it
    /// when nobody chose the one in use.
    fn name_the_way_back(
        &self,
        error: Error,
        model: &crate::config::ResolvedModel,
        endpoint: &Endpoint,
    ) -> Error {
        let entry = self.config.provider(&model.provider);
        let unchosen = entry
            .unchosen(&model.provider)
            .filter(|_| endpoint.api != crate::config::DEFAULT_API);
        match (error, unchosen) {
            (Error::Invalid(message), Some(provider)) => Error::Invalid(format!(
                "{message}; or set providers.{provider}.api to \"{}\", which takes more settings",
                crate::config::DEFAULT_API,
            )),
            (error, _) => error,
        }
    }

    fn registered(&self, provider: &str, api: &str) -> Result<Arc<dyn ProviderFactory>> {
        self.factories.get(api).cloned().ok_or_else(|| {
            let known: Vec<&str> = self.factories.keys().map(String::as_str).collect();
            Error::Invalid(format!(
                "provider {provider} uses api {api}, which no enabled plugin implements \
                 (registered: {})",
                known.join(", ")
            ))
        })
    }

    /// The key `endpoint` is asked with. Reading a stored one can open a prompt.
    fn read_key(&self, endpoint: &Endpoint) -> Result<SecretValue> {
        let key = resolve_key(endpoint, &self.env, self.store.as_deref())?;
        self.redaction.add_seeds([key.expose_secret()]);
        if let KeySource::Secret(name) = &endpoint.key {
            self.read
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(name.clone());
        }
        Ok(key)
    }

    /// `endpoint` with its key read, as a provider factory takes it.
    async fn keyed_endpoint(&self, endpoint: &Endpoint) -> Result<ProviderEndpoint> {
        let (providers, wanted) = (self.clone(), endpoint.clone());
        // A keychain can block on a prompt.
        let key = tokio::task::spawn_blocking(move || providers.read_key(&wanted))
            .await
            .map_err(|error| {
                Error::Other(format!("the task reading the key did not finish: {error}"))
            })??;
        Ok(wire_endpoint(endpoint, &key, &self.conversation))
    }

    /// Ask the provider named `provider` for its models, and keep the answer until
    /// the next time it is asked.
    ///
    /// This sends one free request, or one for each page of the list. It reads the
    /// provider's key, which can unlock the keychain, so call it only for something
    /// the owner did. Starting a session and running a turn never do.
    ///
    /// # Errors
    ///
    /// The provider is not configured, its key cannot be read, the endpoint refused
    /// or could not be reached, or the list could not be saved. The list kept from
    /// before then stands.
    pub async fn list_models(&self, provider: &str) -> Result<ModelListing> {
        let endpoint = self
            .config
            .provider_endpoint(provider, &self.env)
            .map_err(|error| Error::Invalid(error.to_string()))?;
        let factory = match check::lister(&self.factories, &endpoint.api) {
            Some(factory) => factory,
            None => self.registered(provider, &endpoint.api)?,
        };
        let keyed = self.keyed_endpoint(&endpoint).await?;
        let listing = check::ask_for_models(factory.as_ref(), &keyed).await?;
        let (listings, kept) = (self.config.listings.clone(), listing.clone());
        tokio::task::spawn_blocking(move || listings.save(&endpoint, &kept))
            .await
            .map_err(|error| Error::Other(format!("saving the list did not finish: {error}")))?
            .map_err(|error| Error::Other(format!("the model list could not be saved: {error}")))?;
        Ok(listing)
    }

    /// The models the provider named `provider` listed when it was last asked,
    /// without asking it. `None` when it never was.
    #[must_use]
    pub fn listed_models(&self, provider: &str) -> Option<Arc<ModelListing>> {
        let endpoint = self.config.provider_endpoint(provider, &self.env).ok()?;
        self.config.listings.read(&endpoint)
    }

    fn build_lazy_provider(&self, target: &LazyTarget) -> Result<Arc<dyn Provider>> {
        let key = self.read_key(&target.endpoint)?;
        create_provider(
            target.factory.as_ref(),
            &wire_endpoint(&target.endpoint, &key, &self.conversation),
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
        let (model, endpoint) = self
            .config
            .resolve_role(servo_agent_sdk::ModelRole::Summarizer, &self.env)
            .map_err(|error| Error::Invalid(error.to_string()))?;
        self.lazy_side_model(model, endpoint)
    }

    /// `model` as something asks it that offers no tool, its key read on first use.
    fn lazy_side_model(
        &self,
        model: ResolvedModel,
        mut endpoint: Endpoint,
    ) -> Result<ResolvedProvider> {
        // It is asked with no tool, and an endpoint rejects these without one.
        for knob in ["tool_choice", "parallel_tool_calls"] {
            endpoint.extra_body.remove(knob);
        }
        let reasoning = self.config.reasoning_profile_at(&model, Some(&endpoint));
        let choice = ModelChoice {
            provider: model.provider.clone(),
            model: model.id.clone(),
            api: endpoint.api.clone(),
        };
        let provider = self.lazy_provider(model, endpoint)?;
        Ok((provider, choice, reasoning))
    }
}

/// `endpoint` as a provider factory takes it.
///
/// One that wants to be told which conversation a request belongs to gets
/// `conversation`, unless the config sends something else there.
fn wire_endpoint(endpoint: &Endpoint, key: &SecretValue, conversation: &str) -> ProviderEndpoint {
    let mut headers = endpoint.headers.clone();
    let preset = crate::config::Preset::at(&endpoint.base_url);
    if let Some(name) = preset.and_then(|preset| preset.session_header) {
        headers
            .entry(name.to_owned())
            .or_insert_with(|| conversation.to_owned());
    }
    ProviderEndpoint::new(endpoint.api.clone())
        .with_base_url(Some(endpoint.base_url.clone()))
        .with_api_key(Some(key.expose_secret().to_owned()))
        .with_extra_body(endpoint.extra_body.clone())
        .with_headers(headers)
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
        self.read()
            .await?
            .send(wire, cancel)
            .await
            .map(bounded_reply)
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
        servo_agent_sdk::secret_header_values(&endpoint.headers),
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

    fn backups(&self, model: &ModelChoice) -> Vec<ResolvedModel> {
        self.config
            .backups
            .of(&model.provider, &model.model)
            .to_vec()
    }

    fn asks_before_backup(&self) -> bool {
        self.config.backups.switch == BackupSwitch::Ask
    }

    fn resolve_backup(&self, model: &ResolvedModel) -> Result<ResolvedProviderWithRedaction> {
        // Not as `/model` resolves one: `SERVO_BASE_URL` and its key are the default
        // provider's, and a backup is asked elsewhere because that one is down.
        let endpoint = self
            .config
            .model_endpoint(model, &self.env)
            .map_err(|error| Error::Invalid(error.to_string()))?;
        self.resolved_at(model.clone(), endpoint)
    }

    fn resolve_summarizer(&self) -> Result<ResolvedProvider> {
        self.lazy_summarizer()
    }

    fn backup_summarizers(&self) -> Vec<BackupSummarizer> {
        let main = &self.config.model_roles.summarizer;
        let backups = self.config.backups.of(&main.provider, &main.id);
        let served = |model: &ResolvedModel| {
            let endpoint = self
                .config
                .model_endpoint(model, &self.env)
                .map_err(|error| Error::Invalid(error.to_string()))?;
            self.lazy_side_model(model.clone(), endpoint)
        };
        backups
            .iter()
            .filter(|model| *model != main)
            .map(|model| (format!("{}/{}", model.provider, model.id), served(model)))
            .collect()
    }

    fn offers(&self, asked: OffersAsked) -> BoxFuture<'_, Result<ModelOffers>> {
        Box::pin(self.offer(asked))
    }

    fn home(&self) -> Option<std::path::PathBuf> {
        ConfiguredProviders::home(self)
    }

    fn own_model(&self, choice: &OwnChoice) -> Result<OwnServed> {
        let model = match choice {
            OwnChoice::Named(spec) => {
                let resolved = self.config.resolve_again(spec, &self.env, "the setting");
                resolved
                    .map_err(|error| Error::Invalid(error.to_string()))?
                    .0
            }
            OwnChoice::Beside(session) => {
                let of = ResolvedModel {
                    provider: session.provider.clone(),
                    id: session.model.clone(),
                };
                self.config.beside(of, &self.env)
            }
            _ => return Err(Error::Invalid("this model cannot be chosen".to_owned())),
        };
        if self.decides(&model) {
            return Err(Error::Invalid(format!(
                "{}/{} is a decision model, which cannot write",
                model.provider, model.id
            )));
        }
        // Without what a project adds to the requests of a provider, as for the reviewer.
        let as_owner = ReviewerModel {
            model: model.clone(),
            chosen_by: String::new(),
            stands_in_for: None,
        };
        let endpoint = self
            .config
            .resolve_reviewer(&as_owner, &self.env)
            .map_err(|error| Error::Invalid(error.to_string()))?;
        Ok(OwnServed {
            price: self.config.price_table().get(&model.provider, &model.id),
            structured: self.config.structured_output(&model) == Some(true),
            home: ConfiguredProviders::home(self),
            served: self.lazy_side_model(model, endpoint)?,
        })
    }

    fn summarizer_window(&self) -> Option<u64> {
        self.config
            .reasoning_profile(&self.config.model_roles.summarizer)
            .context_window
    }
}

/// Write the marked text of the system prompt, the only one in `parts`, as two: what
/// sessions in other folders send as well, with a marker of its own, and the rest.
///
/// A request that says nothing of it is written as it always was, so this needed no
/// new encoder version, which would have cost every session its cache once.
pub(crate) fn mark_shared_prompt(
    parts: Option<&mut serde_json::Value>,
    request: &servo_agent_sdk::protocol::ModelRequest,
) {
    use serde_json::Value;

    let shared = request
        .shared_prompt
        .and_then(|bytes| usize::try_from(bytes).ok());
    let (Some(at), Some(Value::Array(parts))) = (shared, parts) else {
        return;
    };
    let [part] = parts.as_mut_slice() else {
        return;
    };
    let Some((shared, own)) = part["text"]
        .as_str()
        .and_then(|text| text.split_at_checked(at))
    else {
        return;
    };
    if shared.is_empty() || own.is_empty() || part.get("cache_control").is_none() {
        return;
    }
    let (shared, own) = (Value::from(shared), Value::from(own));
    let mut first = part.clone();
    first["text"] = shared;
    part["text"] = own;
    parts.insert(0, first);
}

/// `content` with each run of texts in it made one.
pub(crate) fn run_together(content: &[ContentPart]) -> Vec<ContentPart> {
    let mut parts: Vec<ContentPart> = Vec::new();
    for part in content {
        match (parts.last_mut(), part) {
            (Some(ContentPart::Text { text: said }), ContentPart::Text { text }) => {
                said.push_str(text);
            }
            _ => parts.push(part.clone()),
        }
    }
    parts
}

#[cfg(feature = "fuzz")]
pub(crate) fn fuzz_sse(buffer: &[u8]) -> (Option<usize>, Option<String>) {
    (http::event_end(buffer), http::data_of(buffer))
}

#[cfg(test)]
pub(crate) mod tests;
