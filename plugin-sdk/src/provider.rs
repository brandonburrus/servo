//! What a model endpoint implements.

use crate::protocol::{ModelDelta, ModelRequest, ReasoningEffort, WireRequest};
use async_trait::async_trait;
use futures::stream::BoxStream;
use tokio_util::sync::CancellationToken;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use crate::Result;

/// One endpoint a provider factory is asked to serve.
///
/// The host resolves keys and config into this type so a plugin never depends on
/// the host's configuration types.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProviderEndpoint {
    /// The configured `api` dialect id this endpoint speaks.
    pub api: String,
    /// The base URL, without the client's trailing path.
    pub base_url: Option<String>,
    /// The resolved API key, when the endpoint requires one.
    pub api_key: Option<String>,
    /// Provider-specific knobs passed through to the wire body.
    pub extra_body: Map<String, Value>,
    /// Additional request headers.
    pub headers: BTreeMap<String, String>,
}

impl ProviderEndpoint {
    /// An endpoint speaking `api` with defaults for the rest.
    #[must_use]
    pub fn new(api: impl Into<String>) -> Self {
        Self {
            api: api.into(),
            base_url: None,
            api_key: None,
            extra_body: Map::new(),
            headers: BTreeMap::new(),
        }
    }

    with_fields!(
        with_base_url => base_url: Option<String>,
        with_api_key => api_key: Option<String>,
        with_extra_body => extra_body: Map<String, Value>,
        with_headers => headers: BTreeMap<String, String>,
    );
}

const REDACTED: &str = "[redacted]";

/// `url` as it may be printed: its userinfo, query, and fragment can each hold a
/// credential, so only the scheme, host, and path survive.
#[doc(hidden)]
#[must_use]
pub fn redacted_url(url: &str) -> String {
    let (scheme, rest) = url.split_at(url.find("://").map_or(0, |at| at + 3));
    let (authority, path) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    let authority = match authority.rsplit_once('@') {
        Some((_, host)) => format!("{REDACTED}@{host}"),
        None => authority.to_owned(),
    };
    let path = match path.find(['?', '#']) {
        Some(at) => format!("{}{REDACTED}", &path[..=at]),
        None => path.to_owned(),
    };
    format!("{scheme}{authority}{path}")
}

/// Request headers whose values name a client, a session, or an API version and
/// never authenticate anyone. An everyday name in one, such as a project's, stays
/// readable in the paths and replies that also use it.
const PUBLIC_HEADERS: [&str; 11] = [
    "accept",
    "accept-language",
    "anthropic-beta",
    "api-revision",
    "content-type",
    "http-referer",
    "openai-beta",
    "referer",
    "user-agent",
    "x-opencode-session",
    "x-title",
];

/// The values of `headers` that may be credentials: every one, except those of the
/// few headers known never to carry any.
#[doc(hidden)]
pub fn secret_header_values(headers: &BTreeMap<String, String>) -> impl Iterator<Item = &str> {
    headers
        .iter()
        .filter(|(name, _)| {
            !PUBLIC_HEADERS
                .iter()
                .any(|public| name.eq_ignore_ascii_case(public))
        })
        .map(|(_, value)| value.as_str())
}

/// Every credential an endpoint can expose, derived once for error, log, and
/// session redaction.
///
/// The derivation covers URL userinfo, query, and fragment tails, the resolved
/// API key, header values, and the strings in `extra_body` that a name there calls a
/// credential or that look like one. The other strings there are settings, such as a
/// provider to route to, and stay readable. Values shorter than the shared thresholds
/// are ignored so ordinary words are not mangled.
#[derive(Clone, Debug, Default)]
pub struct EndpointSecrets {
    replacements: Vec<(String, String)>,
    values: Vec<String>,
}

impl EndpointSecrets {
    /// Derive the secrets carried by one configured endpoint.
    #[must_use]
    pub fn derive<'a, I>(
        base_url: Option<&str>,
        api_key: Option<&str>,
        header_values: I,
        extra_body: &Map<String, Value>,
    ) -> Self
    where
        I: IntoIterator<Item = &'a str>,
    {
        let mut map = BTreeMap::<String, String>::new();
        let mut put = |secret: &str, floor: usize, replacement: &str| {
            if secret.is_empty() || secret == REDACTED || secret == "[redacted-url]" {
                return;
            }
            if secret.chars().count() < floor {
                return;
            }
            map.entry(secret.to_owned())
                .or_insert_with(|| replacement.to_owned());
        };
        if let Some(url) = base_url {
            let redacted = redacted_url(url);
            if redacted != url {
                put(url, 1, &redacted);
            }
            let (before_fragment, fragment) = url
                .split_once('#')
                .map_or((url, None), |(before, fragment)| (before, Some(fragment)));
            if let Some(fragment) = fragment {
                put(fragment, 8, REDACTED);
            }
            let (before_query, query) = before_fragment
                .split_once('?')
                .map_or((before_fragment, None), |(before, query)| {
                    (before, Some(query))
                });
            if let Some(query) = query {
                put(query, 8, REDACTED);
                for pair in query.split('&') {
                    if let Some((_, value)) = pair.split_once('=') {
                        put(value, 8, REDACTED);
                    }
                }
            }
            let rest = before_query
                .split_once("://")
                .map_or(before_query, |(_, rest)| rest);
            let authority = rest
                .split_once('/')
                .map_or(rest, |(authority, _)| authority);
            if let Some((userinfo, _)) = authority.rsplit_once('@') {
                put(userinfo, 1, REDACTED);
                if let Some((_, password)) = userinfo.split_once(':') {
                    put(password, 4, REDACTED);
                }
            }
        }
        if let Some(key) = api_key {
            put(key, 1, REDACTED);
        }
        for value in header_values {
            put(value, 4, REDACTED);
        }
        for (name, value) in extra_body {
            collect_credentials(value, names_a_credential(name), &mut |value| {
                put(value, 8, REDACTED);
            });
        }
        let mut replacements: Vec<(String, String)> = map.into_iter().collect();
        replacements.sort_by(|a, b| {
            b.0.chars()
                .count()
                .cmp(&a.0.chars().count())
                .then_with(|| a.0.cmp(&b.0))
        });
        let values = replacements
            .iter()
            .map(|(value, _)| value.clone())
            .collect();
        Self {
            replacements,
            values,
        }
    }

    /// Derive the secrets carried by a provider endpoint.
    #[must_use]
    pub fn from_endpoint(endpoint: &ProviderEndpoint) -> Self {
        Self::derive(
            endpoint.base_url.as_deref(),
            endpoint.api_key.as_deref(),
            secret_header_values(&endpoint.headers),
            &endpoint.extra_body,
        )
    }

    /// Derive only what signs a request to the endpoint in: its key and the
    /// credentials in its URL, not what else is configured beside them.
    #[must_use]
    pub fn of_sign_in(endpoint: &ProviderEndpoint) -> Self {
        Self::derive(
            endpoint.base_url.as_deref(),
            endpoint.api_key.as_deref(),
            std::iter::empty(),
            &Map::new(),
        )
    }

    /// Replace every credential occurrence in `text`.
    #[must_use]
    pub fn scrub(&self, text: &str) -> String {
        if self.replacements.is_empty() || text.is_empty() {
            return text.to_owned();
        }
        let pattern = self
            .replacements
            .iter()
            .map(|(secret, _)| regex::escape(secret))
            .collect::<Vec<_>>()
            .join("|");
        let regex = regex::Regex::new(&pattern).expect("escaped secret alternation is valid");
        regex
            .replace_all(text, |caps: &regex::Captures<'_>| {
                let matched = &caps[0];
                self.replacements
                    .iter()
                    .find(|(secret, _)| secret == matched)
                    .map_or_else(
                        || matched.to_owned(),
                        |(_, replacement)| replacement.clone(),
                    )
            })
            .into_owned()
    }

    /// The raw credential values, longest first, for session and log redaction.
    #[must_use]
    pub fn values(&self) -> &[String] {
        &self.values
    }
}

/// Every string in `value` that may be a credential: each one under a name that says so,
/// and elsewhere those that look like one.
fn collect_credentials(value: &Value, named: bool, visit: &mut impl FnMut(&str)) {
    match value {
        Value::String(text) if named || crate::redaction::looks_like_a_credential(text) => {
            visit(text);
        }
        Value::Array(items) => {
            for item in items {
                collect_credentials(item, named, visit);
            }
        }
        Value::Object(object) => {
            for (name, item) in object {
                collect_credentials(item, named || names_a_credential(name), visit);
            }
        }
        _ => {}
    }
}

/// Whether the field `name` of a request body says that it holds a credential. A name such
/// as `prompt_cache_key` or `max_tokens` does not.
fn names_a_credential(name: &str) -> bool {
    let name: String = name
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|ch| ch.to_ascii_lowercase())
        .collect();
    let holds = [
        "secret",
        "password",
        "passwd",
        "passphrase",
        "credential",
        "authorization",
        "authentication",
        "bearer",
        "cookie",
        "signature",
        "apikey",
        "accesskey",
        "privatekey",
    ];
    let ends = ["token", "tokens", "auth", "jwt"];
    matches!(name.as_str(), "key" | "keys")
        || holds.iter().any(|part| name.contains(part))
        || ends.iter().any(|end| name.ends_with(end))
}

/// The key, the base URL, header values, and body values can all carry
/// credentials, so a plugin that logs an endpoint shows only what names them.
impl fmt::Debug for ProviderEndpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProviderEndpoint")
            .field("api", &self.api)
            .field("base_url", &self.base_url.as_deref().map(redacted_url))
            .field("api_key", &self.api_key.as_ref().map(|_| REDACTED))
            .field(
                "extra_body",
                &self
                    .extra_body
                    .keys()
                    .map(|name| (name, REDACTED))
                    .collect::<BTreeMap<_, _>>(),
            )
            .field(
                "headers",
                &self
                    .headers
                    .keys()
                    .map(|name| (name, REDACTED))
                    .collect::<BTreeMap<_, _>>(),
            )
            .finish()
    }
}

/// The shape an endpoint's model list comes in.
///
/// Gateways that speak the same API still publish different facts about their
/// models, so the shape is chosen for the endpoint and not only for its API.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum ModelListFormat {
    /// The list the endpoint's own API documents.
    #[default]
    Api,
    /// OpenRouter's list, which adds token limits, input kinds, and effort levels.
    OpenRouter,
}

/// One model an endpoint lists, with the facts the endpoint states about it.
///
/// A fact the endpoint does not state is `None`, which means unknown and never no.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[non_exhaustive]
pub struct ListedModel {
    /// The id a request names the model by.
    pub id: String,
    /// What the endpoint calls the model where a person reads it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The most tokens a conversation may hold.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    /// The most tokens one reply may hold.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u64>,
    /// The effort levels the model takes. An empty list says that it has none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub efforts: Option<Vec<ReasoningEffort>>,
    /// Whether the model reads images.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_input: Option<bool>,
    /// Whether the model reads PDF documents.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pdf_input: Option<bool>,
    /// Whether the model hears audio.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_input: Option<bool>,
    /// Whether the model can be held to a JSON schema.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub structured_output: Option<bool>,
    /// Whether the endpoint says that the model only answers questions with probabilities,
    /// and so holds no conversation.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub decides: bool,
}

impl ListedModel {
    /// A model known only by its id.
    #[must_use]
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            ..Self::default()
        }
    }

    with_fields!(
        with_name => name: Option<String>,
        with_context_window => context_window: Option<u64>,
        with_max_output_tokens => max_output_tokens: Option<u64>,
        with_efforts => efforts: Option<Vec<ReasoningEffort>>,
        with_image_input => image_input: Option<bool>,
        with_pdf_input => pdf_input: Option<bool>,
        with_audio_input => audio_input: Option<bool>,
        with_structured_output => structured_output: Option<bool>,
        with_decides => decides: bool,
    );
}

/// A plugin-supplied encoder implementation selected by `providers.*.api`.
#[async_trait]
pub trait ProviderFactory: Send + Sync {
    /// The `api` value this factory implements.
    fn api(&self) -> &str;

    /// Build a provider serving one configured endpoint and model.
    fn create(&self, endpoint: &ProviderEndpoint, model: &str) -> Result<Arc<dyn Provider>>;

    /// The encoder version this factory produces, when it can say without
    /// reading any secret or building a provider.
    fn known_encoder_version(&self) -> Option<u32> {
        None
    }

    /// Whether the provider this factory makes can ask for `effort` on the wire,
    /// answered without reading any secret or building a provider.
    fn accepts_reasoning_effort(&self, _effort: &ReasoningEffort) -> Result<()> {
        Ok(())
    }

    /// List the models `endpoint` publishes, or `None` when it cannot say.
    ///
    /// The host calls this only when the owner does something that needs the list,
    /// and never to start a session or to run a turn. It must not send a request
    /// that costs money. The host bounds how much of the answer it keeps and
    /// removes the endpoint's credentials from it. Dropping the future stops it.
    ///
    /// # Errors
    ///
    /// The endpoint could not be reached or refused the request, as the same
    /// errors [`Provider::send`] reports.
    async fn list_models(
        &self,
        _endpoint: &ProviderEndpoint,
        _format: ModelListFormat,
    ) -> Result<Option<Vec<ListedModel>>> {
        Ok(None)
    }
}

/// One endpoint dialect, encoding the canonical transcript for the wire.
///
/// A provider is a thin encoder plus a transport. It does not decide the
/// conversation, does not retry (the harness wraps `send` for that), and holds no
/// session state: the canonical transcript belongs to servo, and the provider
/// only ever sees the [`ModelRequest`] it is handed.
///
/// The same implementation serves many endpoints. `providers.<name>.api` in the
/// config picks the implementation, and `id` returns the `api` value, so two
/// configured endpoints sharing a dialect share an `id` but not a `base_url`.
///
/// # Canonical content
///
/// The request is dialect-neutral: a user or tool message is a list of
/// [`crate::protocol::ContentPart`]s, an assistant message is an ordered list of
/// [`crate::protocol::AssistantBlock`]s, and blocks can carry
/// [`crate::protocol::ProviderOpaque`] metadata. A provider encodes what its
/// dialect supports and returns an error rather than dropping a part it cannot
/// send; it returns familiar opaque metadata unchanged on later requests. A
/// dialect without an error flag or multi-part tool result still accepts the
/// canonical request, flattening text parts and ignoring the flag only when its
/// wire format has no place for them.
///
/// # Usage normalization
///
/// A provider reports [`crate::protocol::Usage`] on one rule across dialects:
/// `input_tokens` is the whole prompt, including `cached_tokens` and
/// `cache_write_tokens` rather than in addition to them; `output_tokens` is all
/// output tokens, including `reasoning_tokens` when reported. A provider that
/// reports a separate reasoning count sets `reasoning_tokens`; one that reports
/// no split leaves it `None`, never zero.
#[async_trait]
pub trait Provider: Send + Sync {
    /// The `api` value this implementation answers to, e.g. `chat_completions`.
    fn id(&self) -> &str;

    /// Encode the canonical request into wire bytes.
    ///
    /// Deterministic: the same request and `encoder_version` must produce
    /// identical bytes, so a stored `body_sha256` can be checked by re-encoding.
    /// That rules out unordered maps and timestamps in anything this touches.
    fn encode(&self, req: &ModelRequest) -> Result<WireRequest>;

    /// Bumped whenever `encode` output changes. Bump it in the same commit as any
    /// change that would alter bytes, so stored hashes stay interpretable.
    fn encoder_version(&self) -> u32;

    /// The encoder version when it is known without resolving the provider's
    /// credentials. Providers that defer resolution return a factory hint or
    /// `None`.
    fn known_encoder_version(&self) -> Option<u32> {
        Some(self.encoder_version())
    }

    /// Whether this dialect can ask for `effort` on the wire.
    ///
    /// The default accepts every level: a model's configured capabilities
    /// decide what is offered, and a dialect that has no such knob refuses
    /// before the request is built.
    fn accepts_reasoning_effort(&self, _effort: &ReasoningEffort) -> Result<()> {
        Ok(())
    }

    /// Resolve anything the provider needs before encoding or sending, such as
    /// credentials held by a secret store. The host awaits this off the session
    /// task before the first request so a locked store can be surfaced without
    /// blocking interrupts or redraws. Failure is retryable.
    async fn prepare(&self) -> Result<()> {
        Ok(())
    }

    /// Send an encoded request and stream deltas back.
    ///
    /// The stream ends after a [`ModelDelta::Finish`]. Cancelling the token must
    /// stop the request promptly, and a stream that is simply dropped must not
    /// leave a task running. `'static` on the stream lets the caller hold it
    /// across turns without borrowing the provider.
    ///
    /// Reasoning and tool-call deltas carry any provider metadata for that
    /// chunk in `opaque`; the harness records it on the corresponding block and
    /// hands it back on a later encode. A provider that emits opaque metadata
    /// without text must still emit the reasoning or tool-call delta it belongs
    /// to, so the block exists to attach it to.
    async fn send(
        &self,
        wire: WireRequest,
        cancel: CancellationToken,
    ) -> Result<BoxStream<'static, Result<ModelDelta>>>;
}

#[cfg(test)]
mod tests;
