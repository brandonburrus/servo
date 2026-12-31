//! What a loaded configuration holds: the settings types, the sources they are
//! read from, and the questions a [`Config`] answers about its own values.

use std::time::{Duration, Instant};

use servo_agent_sdk::{BrowserLink, GivenServers, SiteRule};

use super::*;
use crate::store::is_in_chats;

/// The encoder a provider uses when it names none: the OpenAI-compatible Chat
/// Completions wire format.
pub const DEFAULT_API: &str = "chat_completions";

/// The Anthropic Messages API.
pub(crate) const MESSAGES_API: &str = "messages";

/// The OpenAI Responses API.
pub(crate) const RESPONSES_API: &str = "responses";

/// Google's Generate Content API.
pub(crate) const GENERATE_CONTENT_API: &str = "generate_content";

/// Google's Interactions API.
pub(crate) const INTERACTIONS_API: &str = "interactions";

/// The API of decision models, which answer questions with probabilities and hold no
/// conversation.
pub const SYSTEMONE_API: &str = "systemone";

/// The unconfined sandbox mode.
pub const DEFAULT_SANDBOX_MODE: &str = "none";

/// The sandbox mode used when the platform has a built-in confined executor.
pub const MACOS_SANDBOX_MODE: &str = "macos";

/// The sandbox mode on Linux, which needs a program that not every computer has.
pub const LINUX_SANDBOX_MODE: &str = "linux";

static LINUX_SANDBOX_RUNS: std::sync::OnceLock<fn() -> bool> = std::sync::OnceLock::new();

/// Have `sandbox.mode` be `linux` by default where `runs` says that a command can start under
/// it. Until a program calls this, the default is `none` there.
pub fn check_linux_sandbox(runs: fn() -> bool) {
    if cfg!(target_os = "linux") {
        let _ = LINUX_SANDBOX_RUNS.set(runs);
    }
}

/// Whether this computer would have a sandbox by default, and cannot run it.
#[must_use]
pub fn is_sandbox_missing() -> bool {
    LINUX_SANDBOX_RUNS.get().is_some_and(|runs| !runs())
}

/// The sandbox mode a config that names none runs under:
/// `macos` on macOS, `linux` on Linux where the program said with [`check_linux_sandbox`] how
/// to find out that it runs there and it does, and `none` elsewhere.
#[must_use]
pub fn default_sandbox_mode() -> &'static str {
    if cfg!(target_os = "macos") {
        MACOS_SANDBOX_MODE
    } else if LINUX_SANDBOX_RUNS.get().is_some_and(|runs| runs()) {
        LINUX_SANDBOX_MODE
    } else {
        DEFAULT_SANDBOX_MODE
    }
}

/// The output limit for a model the catalog does not list, on an API that
/// requires one. Every current model allows it.
pub(crate) const DEFAULT_OUTPUT_LIMIT: u64 = 8_192;

/// What a `model` string may name as its encoder.
pub const AVAILABLE_APIS: &[&str] = &[
    DEFAULT_API,
    MESSAGES_API,
    RESPONSES_API,
    GENERATE_CONTENT_API,
    INTERACTIONS_API,
    SYSTEMONE_API,
];

/// Headers that frame the connection. They belong to the transport, so no
/// provider may be configured with one. An encoder reserves its own on top of
/// these ([`crate::provider::reserved_headers`]).
pub(crate) const TRANSPORT_HEADERS: &[&str] =
    &["connection", "content-length", "host", "transfer-encoding"];

/// Where to declare reasoning levels when a model's effort is unsupported.
pub const REASONING_CAPABILITIES_HINT: &str = "declare the accepted levels in providers.<name>.capabilities.reasoning.efforts, or \
     per model in providers.<name>.models.<id>.capabilities.reasoning.efforts";

/// Where to declare the kinds of input a model accepts.
pub const PARTS_CAPABILITIES_HINT: &str = "declare the accepted kinds in providers.<name>.capabilities.parts, or per model in \
     providers.<name>.models.<id>.capabilities.parts (any of: text, image, pdf, audio)";

/// Reasoning capability declared for a provider or model.
///
/// Each part resolves on its own, model over provider, so a model that declares
/// only an `echo` keeps the provider's levels and the other way around.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReasoningCapabilities {
    /// The effort levels this provider or model accepts, in declared order. Absent
    /// is undeclared, which is not an empty list: only a declaration can say a
    /// model accepts no level.
    pub efforts: Option<Vec<ReasoningEffort>>,
    /// The shape a stored reasoning is sent back in, when declared.
    pub echo: Option<ReasoningEcho>,
}

/// A kind of content a person can put in a message.
///
/// `Text` is always accepted whatever a config declares, since a session cannot
/// run without it; it is a part only so a declaration can spell the full list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Part {
    Text,
    Image,
    Pdf,
    Audio,
}

impl Part {
    /// The tokens a config may use, in the order an error lists them.
    pub const TOKENS: [&'static str; 4] = ["text", "image", "pdf", "audio"];

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Image => "image",
            Self::Pdf => "pdf",
            Self::Audio => "audio",
        }
    }

    #[must_use]
    pub fn parse(token: &str) -> Option<Self> {
        match token {
            "text" => Some(Self::Text),
            "image" => Some(Self::Image),
            "pdf" => Some(Self::Pdf),
            "audio" => Some(Self::Audio),
            _ => None,
        }
    }
}

/// Provider capability declarations read by this build.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProviderCapabilities {
    /// Endpoint-level reasoning capability, if declared.
    pub reasoning: Option<ReasoningCapabilities>,
    /// The kinds of input every model on this endpoint accepts, if declared.
    pub parts: Option<BTreeSet<Part>>,
    /// The role the first message of a request carries, if declared.
    pub system_role: Option<SystemRole>,
    /// The request knobs every model on this endpoint accepts, if declared. An
    /// empty set declares that none is, which is not the same as undeclared.
    pub request_params: Option<BTreeSet<RequestParam>>,
}

/// Model capability declarations read by this build.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelCapabilities {
    /// Model-level reasoning capability, overriding the provider's when present.
    pub reasoning: Option<ReasoningCapabilities>,
    /// The kinds of input this model accepts, overriding the provider's when
    /// present.
    pub parts: Option<BTreeSet<Part>>,
    /// The role the first message carries, overriding the provider's when present.
    pub system_role: Option<SystemRole>,
    /// The request knobs this model accepts, replacing the provider's when present.
    pub request_params: Option<BTreeSet<RequestParam>>,
}

/// How an endpoint's prompt cache is fed, declared by the person who configures
/// the endpoint and never guessed per request.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CacheMode {
    /// The provider caches the longest shared prefix by itself: nothing extra is
    /// sent. The default, and what every endpoint that caches automatically wants.
    #[default]
    Prefix,
    /// The provider caches only where it is told to, so the encoder marks the
    /// request with `cache_control` breakpoints.
    Markers,
    /// The endpoint has no prompt cache worth reasoning about: no markers, and
    /// nothing Servo says about what a change does to a cache.
    None,
}

impl CacheMode {
    /// The value this mode is written as in config.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Prefix => "prefix",
            Self::Markers => "markers",
            Self::None => "none",
        }
    }

    /// Every mode, in the order the config error lists them.
    pub const ALL: [Self; 3] = [Self::Prefix, Self::Markers, Self::None];

    /// The mode a config value names, or `None` for anything else.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.as_str() == value)
    }
}

/// One configured model profile.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelProfile {
    /// What a person reads in place of its ID.
    pub display_name: Option<String>,
    /// Default reasoning effort for new sessions using this model.
    pub default_reasoning_effort: Option<ReasoningEffort>,
    /// Model-level capability overrides.
    pub capabilities: Option<ModelCapabilities>,
    /// The model's context window in tokens.
    pub context_window: Option<u64>,
    /// What the model charges, overriding its provider's price.
    pub pricing: Option<Pricing>,
    /// What this model's cache reads and writes charge, overriding its provider's.
    pub cache_rates: CacheRates,
    /// How this model's prompt cache is fed, overriding the endpoint's.
    pub caching: Option<CacheMode>,
    /// How long this model's marked cache entries are kept, overriding the
    /// endpoint's.
    pub cache_ttl: Option<CacheTtl>,
    /// The request knobs sent with every request to this model. There is no
    /// provider-level form: a seed or a response format is a property of one
    /// model's use, not of an endpoint.
    pub request: RequestKnobs,
    /// The probability from which a decision model's answer counts as a yes.
    pub flag_above: Option<Cutoff>,
    /// The models to go on with when this one's provider is down, as they are
    /// written, instead of `model.backup`.
    pub backup: Option<Vec<String>>,
}

/// The probability from which a decision model's answer to a question that raises a
/// concern counts as a yes: above 0 and at most 0.5. One that excuses something
/// counts from one minus it.
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
pub struct Cutoff(f64);

/// It is never NaN.
impl Eq for Cutoff {}

impl Cutoff {
    /// For Jev, from one published test on an older version of it.
    const JEV: Self = Self(0.22);
    /// For a decision model nobody has measured.
    const UNKNOWN: Self = Self(0.2);

    /// `None` for a value out of range.
    #[must_use]
    pub fn new(value: f64) -> Option<Self> {
        (value > 0.0 && value <= 0.5).then_some(Self(value))
    }

    /// The estimate Servo ships for a model that the config sets none for.
    #[must_use]
    pub fn estimate(model: &str) -> Self {
        let name = model.rsplit('/').next().unwrap_or(model);
        if name.starts_with("jev") {
            Self::JEV
        } else {
            Self::UNKNOWN
        }
    }

    #[must_use]
    pub fn get(self) -> f64 {
        self.0
    }
}

/// What the config and the models.dev cache say about one resolved model: its
/// reasoning levels, its context window, how its prompt cache is fed, the kinds of
/// input it accepts, the wire dialect it speaks, and the request knobs it is sent.
///
/// All of it is read once per resolution and travels together everywhere a model
/// is resolved (start, switch, reload, child), which is why the window, the cache
/// mode, the parts, and the dialect ride here rather than in a second profile
/// type.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReasoningProfile {
    /// Levels the model is known to accept, in the order its source lists them.
    pub supported: Vec<ReasoningEffort>,
    /// Who listed `supported`, which may be a list of none. `None` is a model
    /// nobody lists levels for: any level is sent, because unknown is not refused.
    pub efforts_source: Option<FactSource>,
    /// Levels the endpoint rejected when it was probed, which are not sent even when
    /// nobody lists any. A declaration overrides them, so beside one this is empty.
    pub rejected_efforts: Vec<ReasoningEffort>,
    /// Configured default for the model, if any.
    pub default: Option<ReasoningEffort>,
    /// The model's context window in tokens, when anything states it. There
    /// is no built-in guess: an unstated window is unknown.
    pub context_window: Option<u64>,
    /// Who stated `context_window`.
    pub context_window_source: Option<FactSource>,
    /// How the model's prompt cache is fed: the model's own setting, else its
    /// endpoint's, else what its API needs, which is [`CacheMode::Prefix`] for
    /// one that caches by itself.
    pub caching: CacheMode,
    /// How long marked cache entries are kept, when the config says.
    pub cache_ttl: Option<CacheTtl>,
    /// Whether a session may ask for an hour by itself once it is worth it: at Anthropic
    /// itself, when the config says nothing. Who else takes that is not known.
    pub adapts_cache_ttl: bool,
    /// Whether a request names the conversation its prompt cache belongs to, which
    /// some providers use to find the cache again.
    pub cache_key: bool,
    /// The most tokens a reply may hold, for an API that requires a limit: what
    /// the catalog lists, else 8,192. A configured
    /// `request.max_completion_tokens` is in `request` and wins over it.
    pub max_output_tokens: Option<u64>,
    /// The kinds of input the model accepts, when the config declares them or a
    /// source rules one out. `None` is not empty: an endpoint is never assumed to
    /// refuse what nobody said it refuses.
    pub parts: Option<BTreeSet<Part>>,
    /// Who ruled out each kind that `parts` leaves out, when it was not the config.
    /// A refusal names the source, and says that a declaration overrides it.
    pub refused_parts: BTreeMap<Part, FactSource>,
    /// The wire dialect the encoder speaks to this model: each choice is the
    /// config's declaration, else the catalog's fact, else the original behavior
    /// (ADR-0041). It is copied onto every request, so it is recorded and a replay
    /// does not ask the catalog again.
    pub dialect: Dialect,
    /// The model's request knobs under their wire names, ready to merge into a
    /// request's `params`. `strict_tools` is not here: it is in the dialect.
    pub request: Map<String, Value>,
}

impl ReasoningProfile {
    /// Whether the model takes `part`. Text always is, and anything is when the
    /// config declares nothing.
    #[must_use]
    pub fn accepts(&self, part: Part) -> bool {
        part == Part::Text
            || self
                .parts
                .as_ref()
                .is_none_or(|declared| declared.contains(&part))
    }

    /// Whether the config itself lists the kinds, rather than another source having
    /// ruled one out or nobody saying.
    #[must_use]
    pub fn declares_parts(&self) -> bool {
        self.parts.is_some() && self.refused_parts.is_empty()
    }

    /// Why a kind of input the model does not take is refused, as a sentence that
    /// leaves the way out to [`part_refusal_hint`](Self::part_refusal_hint).
    #[must_use]
    pub fn part_refusal_problem(&self, provider: &str, model: &str, part: Part) -> String {
        match self.refused_parts.get(&part) {
            None => format!(
                "provider {provider} model {model} is declared not to accept {} input",
                part.as_str()
            ),
            Some(source) => format!(
                "provider {provider} model {model} is listed without {} input in {source}",
                part.as_str()
            ),
        }
    }

    /// Where to declare the kinds a model accepts; for a refusal that rests on
    /// another source it adds that a declaration overrides that source.
    #[must_use]
    pub fn part_refusal_hint(&self, part: Part) -> String {
        match self.refused_parts.get(&part) {
            None => PARTS_CAPABILITIES_HINT.to_owned(),
            Some(source) => format!(
                "{PARTS_CAPABILITIES_HINT}; a declaration overrides {source}, so naming {} \
                 sends it",
                part.as_str()
            ),
        }
    }

    /// Why a kind of input the model does not take is refused.
    #[must_use]
    pub fn part_refusal(&self, provider: &str, model: &str, part: Part) -> String {
        format!(
            "{}; {}",
            self.part_refusal_problem(provider, model, part),
            self.part_refusal_hint(part)
        )
    }

    /// Whether anything says which levels the model takes, none included.
    #[must_use]
    pub fn knows_efforts(&self) -> bool {
        self.efforts_source.is_some() || !self.supported.is_empty()
    }

    /// Whether `effort` may be sent: it is a listed level, or nothing lists any and
    /// no probe found it rejected.
    #[must_use]
    pub fn supports(&self, effort: &ReasoningEffort) -> bool {
        if self.knows_efforts() {
            self.supported.contains(effort)
        } else {
            !self.rejected_efforts.contains(effort)
        }
    }

    /// Why an effort the model does not list is refused, as a sentence that leaves
    /// the way out to [`REASONING_CAPABILITIES_HINT`].
    #[must_use]
    pub fn refusal_problem(&self, provider: &str, model: &str, effort: &ReasoningEffort) -> String {
        if self.rejected_efforts.contains(effort) {
            return format!(
                "provider {provider} model {model} rejected reasoning effort {effort} when it \
                 was probed"
            );
        }
        if self.supported.is_empty() {
            return match self.efforts_source {
                None | Some(FactSource::Declared) => format!(
                    "provider {provider} model {model} declares no reasoning levels, so \
                     {effort} cannot be selected"
                ),
                Some(source) => format!(
                    "provider {provider} model {model} has no reasoning levels according to \
                     {source}, so {effort} cannot be selected"
                ),
            };
        }
        let supported: Vec<&str> = self.supported.iter().map(ReasoningEffort::as_str).collect();
        let from = self
            .efforts_source
            .map(|source| format!(" (from {source})"))
            .unwrap_or_default();
        format!(
            "provider {provider} model {model} does not support reasoning effort {effort}; \
             supported: {}{from}",
            supported.join(", ")
        )
    }

    /// Why an effort the model does not list is refused, and where to override it.
    #[must_use]
    pub fn refusal(&self, provider: &str, model: &str, effort: &ReasoningEffort) -> String {
        format!(
            "{}; {REASONING_CAPABILITIES_HINT}",
            self.refusal_problem(provider, model, effort)
        )
    }

    /// Refuse a configured `default_reasoning_effort` that a source other than the
    /// config rules out. A config that lists levels settled this when it loaded;
    /// the other sources are only asked once the model is known.
    ///
    /// # Errors
    ///
    /// The level, who rules it out, and the two keys that settle it.
    pub fn check_default(&self, provider: &str, model: &str) -> Result<(), (String, String)> {
        match &self.default {
            Some(effort) if !self.supports(effort) => Err((
                format!(
                    "default_reasoning_effort cannot be used: {}",
                    self.refusal_problem(provider, model, effort)
                ),
                format!(
                    "change providers.{provider}.models.{model}.default_reasoning_effort, or \
                     {REASONING_CAPABILITIES_HINT}"
                ),
            )),
            _ => Ok(()),
        }
    }
}

/// One configured endpoint, as written.
///
/// `base_url`, `api_key_env`, and `api_key_secret` are optional because the
/// environment can supply a base url and key source, and an unset key source
/// defaults to the keychain name `provider/<name>`.
#[derive(Clone, PartialEq, Eq)]
pub struct ProviderConfig {
    /// The provider Servo ships defaults for that this entry takes them from: the one
    /// `preset` names, or the one at `base_url` when the entry says no `api` either.
    pub preset: Option<&'static Preset>,
    /// What a person reads in place of its name in the config.
    pub display_name: Option<String>,
    /// The encoder that speaks this endpoint's dialect, for a model nothing below
    /// says otherwise about.
    pub api: String,
    /// Whether the entry states `api` itself, over what the preset would choose.
    pub api_stated: bool,
    /// The API of the models a glob matches, over `api`.
    pub api_by_model: BTreeMap<String, String>,
    /// The API the models.dev catalog records for a model, for a gateway that decides
    /// it model by model.
    pub(super) cataloged_apis: BTreeMap<String, String>,
    /// The models that the provider's own list marks as decision models.
    pub(super) listed_decisions: BTreeSet<String>,
    /// Where requests go, without the trailing path a client adds.
    pub base_url: Option<String>,
    /// Where they go instead, by API.
    pub base_url_by_api: BTreeMap<String, String>,
    /// The environment variable holding the key. Never the key itself: the value
    /// is read when a request is sent, so it cannot end up in a log or a `Debug`
    /// dump of the config.
    pub api_key_env: Option<String>,
    /// The logical secret name holding the key, overriding the default
    /// `provider/<name>`. Mutually exclusive with `api_key_env`.
    pub api_key_secret: Option<String>,
    /// Merged into every request body, for endpoint-specific parameters.
    pub extra_body: Map<String, Value>,
    /// Extra headers on every request to this endpoint, for gateways that route
    /// or cache on one. Values can be credentials, so `Debug` prints only names.
    pub headers: BTreeMap<String, String>,
    /// Explicit capability declarations for this provider.
    pub capabilities: ProviderCapabilities,
    /// What every model of this provider charges unless its profile says otherwise.
    pub pricing: Option<Pricing>,
    /// What every model of this provider charges for cache reads and writes unless
    /// its profile says otherwise.
    pub cache_rates: CacheRates,
    /// Per-model profiles keyed by wire model id.
    pub models: BTreeMap<String, ModelProfile>,
    /// How this endpoint's prompt cache is fed, unless a model says otherwise.
    pub caching: Option<CacheMode>,
    /// How long this endpoint keeps marked cache entries, unless a model says
    /// otherwise.
    pub cache_ttl: Option<CacheTtl>,
}

// A header value, a body value, or a base URL may carry a session token, so the
// derived `Debug` would put it back in a dump of the config that `api_key_env`
// deliberately avoids.
impl fmt::Debug for ProviderConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let base_url_by_api: BTreeMap<_, _> = self
            .base_url_by_api
            .iter()
            .map(|(api, url)| (api, redacted_url(url)))
            .collect();
        f.debug_struct("ProviderConfig")
            .field("preset", &self.preset.map(|preset| preset.name))
            .field("display_name", &self.display_name)
            .field("api", &self.api)
            .field("api_stated", &self.api_stated)
            .field("api_by_model", &self.api_by_model)
            .field("base_url", &self.base_url.as_deref().map(redacted_url))
            .field("base_url_by_api", &base_url_by_api)
            .field("api_key_env", &self.api_key_env)
            .field("api_key_secret", &self.api_key_secret)
            .field("extra_body", &self.extra_body.keys().collect::<Vec<_>>())
            .field("headers", &self.headers.keys().collect::<Vec<_>>())
            .field("capabilities", &self.capabilities)
            .field("pricing", &self.pricing)
            .field("cache_rates", &self.cache_rates)
            .field("models", &self.models)
            .field("caching", &self.caching)
            .field("cache_ttl", &self.cache_ttl)
            .finish()
    }
}

impl Default for ProviderConfig {
    fn default() -> Self {
        Self {
            preset: None,
            display_name: None,
            api: DEFAULT_API.to_owned(),
            api_stated: false,
            api_by_model: BTreeMap::new(),
            cataloged_apis: BTreeMap::new(),
            listed_decisions: BTreeSet::new(),
            base_url: None,
            base_url_by_api: BTreeMap::new(),
            api_key_env: None,
            api_key_secret: None,
            extra_body: Map::new(),
            headers: BTreeMap::new(),
            capabilities: ProviderCapabilities::default(),
            pricing: None,
            cache_rates: CacheRates::default(),
            models: BTreeMap::new(),
            caching: None,
            cache_ttl: None,
        }
    }
}

impl ProviderConfig {
    /// The API `model` is asked over: that of the most specific glob in
    /// `api_by_model` that matches it, else the one for decision models when the provider
    /// lists it as one, else the stated `api`, else what the preset chooses for it. Two
    /// globs that tie choose nothing.
    #[must_use]
    pub fn api_for(&self, model: &str) -> &str {
        if let Ok(Some(api)) = by_glob(&self.api_by_model, model) {
            return api;
        }
        if self.listed_decisions.contains(model) {
            return SYSTEMONE_API;
        }
        match self.preset {
            Some(preset) if !self.api_stated && preset.decides(model) => SYSTEMONE_API,
            Some(preset) if !self.api_stated => self
                .cataloged_apis
                .get(model)
                .map_or_else(|| preset.api_for(model), String::as_str),
            _ => &self.api,
        }
    }

    /// Where the key of this entry, `name`, is read from. With both an `api_key_env` and
    /// an `api_key_secret` it is the first, which loading a config refuses.
    #[must_use]
    pub fn key_source(&self, name: &str) -> KeySource {
        match (&self.api_key_env, &self.api_key_secret) {
            (Some(env), _) => KeySource::Env(env.clone()),
            (None, Some(secret)) => KeySource::Secret(secret.clone()),
            (None, None) if self.preset.is_some_and(|preset| !preset.needs_key()) => {
                KeySource::Unneeded
            }
            (None, None) => KeySource::Secret(format!("provider/{name}")),
        }
    }

    /// Whether its models cost nothing when no price is stated: it is one of the servers
    /// Servo knows that run on a person's own machine. One elsewhere that takes a key can
    /// be a paid service, which must not slip past a cost limit.
    pub(super) fn is_free(&self) -> bool {
        self.preset.is_some_and(Preset::is_local)
            && (self.key_source("") == KeySource::Unneeded
                || self.urls().all(crate::provider::is_loopback_url))
    }

    /// `name`, the name of this entry, when its preset chose the API and not the config.
    pub(crate) fn unchosen<'a>(&self, name: &'a str) -> Option<&'a str> {
        (self.preset.is_some() && !self.api_stated).then_some(name)
    }

    /// Every address of the entry.
    pub(super) fn urls(&self) -> impl Iterator<Item = &str> {
        self.base_url
            .iter()
            .chain(self.base_url_by_api.values())
            .map(String::as_str)
    }

    /// The credentials its addresses, headers, and extra body hold.
    pub(super) fn secrets(&self) -> Vec<String> {
        let held = EndpointSecrets::derive(
            None,
            None,
            servo_agent_sdk::secret_header_values(&self.headers),
            &self.extra_body,
        );
        let in_urls = self.urls().flat_map(|url| {
            EndpointSecrets::derive(Some(url), None, std::iter::empty::<&str>(), &Map::new())
                .values()
                .to_vec()
        });
        held.values().iter().cloned().chain(in_urls).collect()
    }

    /// Every API a model of this provider can be asked over.
    #[must_use]
    pub fn possible_apis(&self) -> BTreeSet<&str> {
        let chosen = self
            .preset
            .filter(|_| !self.api_stated)
            .map(Preset::apis)
            .unwrap_or_default();
        self.stated_apis().chain(chosen).collect()
    }

    /// Every API the entry itself names, each once.
    pub fn stated_apis(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.api.as_str()).chain(
            self.api_by_model
                .values()
                .map(String::as_str)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .filter(|api| *api != self.api),
        )
    }

    /// Where a request over `api` goes.
    #[must_use]
    pub fn url_for(&self, api: &str) -> Option<&str> {
        self.base_url_by_api
            .get(api)
            .or(self.base_url.as_ref())
            .map(String::as_str)
    }

    /// How the prompt cache of `model` is fed over `api` when nothing states a mode
    /// for the model itself. A provider with several APIs can state `markers` for
    /// those that have them, which says nothing about the others.
    #[must_use]
    pub(crate) fn cache_mode(&self, api: &str, model: &str) -> CacheMode {
        self.caching
            .filter(|mode| *mode != CacheMode::Markers || crate::provider::takes_cache_markers(api))
            .unwrap_or_else(|| match self.preset {
                Some(preset) => preset.cache_mode(api, model),
                None => crate::provider::default_cache_mode(api),
            })
    }

    /// Whether a request over `api` can name the conversation its prompt cache belongs to.
    #[must_use]
    pub(crate) fn takes_cache_key(&self, api: &str) -> bool {
        crate::provider::takes_cache_key(api)
            || (api == DEFAULT_API && self.preset.is_some_and(|preset| preset.chat_cache_key))
    }

    /// What the models.dev catalog calls the provider this entry, `name`, reaches.
    #[must_use]
    pub fn catalog_name<'a>(&self, name: &'a str) -> &'a str {
        self.preset
            .and_then(|preset| preset.catalog)
            .unwrap_or(name)
    }

    /// Where the provider lists its models, for one served from `endpoint`. A gateway
    /// has one list, whichever API each of its models is asked over.
    pub(crate) fn list_endpoint(&self, endpoint: &Endpoint) -> Endpoint {
        let base_url = if self.url_for(&endpoint.api) == Some(&endpoint.base_url) {
            self.url_for(&self.api).unwrap_or(&endpoint.base_url)
        } else {
            &endpoint.base_url
        };
        Endpoint {
            api: self.api.clone(),
            base_url: base_url.to_owned(),
            ..endpoint.clone()
        }
    }

    /// Take the API of each model from `catalog`, for a gateway whose own choice it
    /// records.
    pub(super) fn with_cataloged_apis(mut self, catalog: &super::ModelCatalog) -> Self {
        if let Some(preset) = self.preset.filter(|preset| preset.by_maker)
            && let Some(name) = preset.catalog
        {
            self.cataloged_apis = catalog.apis(name);
        }
        self
    }

    /// Take which models are decision models from what the provider last listed, or leave
    /// that as it is when it never was asked.
    pub(crate) fn with_listed_decisions(mut self, listing: Option<&ModelListing>) -> Self {
        if let Some(models) = listing.and_then(ModelListing::models) {
            let decisions = models.iter().filter(|model| model.decides);
            self.listed_decisions = decisions.map(|model| model.id.clone()).collect();
        }
        // A gateway can have an address of its own for them, which an entry that states its
        // `api` took none of.
        if !self.listed_decisions.is_empty()
            && let Some(preset) = self.base_url.as_deref().and_then(Preset::at)
            && let Some((api, url)) = preset
                .base_url_by_api
                .iter()
                .find(|(api, _)| *api == SYSTEMONE_API)
        {
            self.base_url_by_api
                .entry((*api).to_owned())
                .or_insert_with(|| (*url).to_owned());
        }
        self
    }

    /// The models that the provider's own list marks as decision models.
    pub fn listed_decisions(&self) -> impl Iterator<Item = &str> {
        self.listed_decisions.iter().map(String::as_str)
    }
}

/// Where a provider's key comes from.
#[derive(Clone, PartialEq, Eq)]
pub enum KeySource {
    /// None is needed, as by a server on this machine.
    Unneeded,
    /// An environment variable, read when a request is sent.
    Env(String),
    /// A logical secret name in the configured secret store, e.g. `provider/openai`.
    Secret(String),
}

impl KeySource {
    /// The environment variable, when this source is one.
    #[must_use]
    pub fn env_var(&self) -> Option<&str> {
        match self {
            Self::Env(name) => Some(name),
            Self::Secret(_) | Self::Unneeded => None,
        }
    }

    /// The logical secret name, when this source is one.
    #[must_use]
    pub fn secret_name(&self) -> Option<&str> {
        match self {
            Self::Secret(name) => Some(name),
            Self::Env(_) | Self::Unneeded => None,
        }
    }
}

impl fmt::Debug for KeySource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unneeded => f.write_str("Unneeded"),
            Self::Env(name) => f.debug_tuple("Env").field(name).finish(),
            Self::Secret(name) => f.debug_tuple("Secret").field(name).finish(),
        }
    }
}

/// The resolved endpoint: everything a request needs, with no options left.
#[derive(Clone, PartialEq, Eq)]
pub struct Endpoint {
    /// The `api` value naming the encoder.
    pub api: String,
    /// Where requests go.
    pub base_url: String,
    /// Where the key is read from.
    pub key: KeySource,
    /// Merged into every request body.
    pub extra_body: Map<String, Value>,
    /// Sent with every request, in addition to the ones the encoder sets.
    pub headers: BTreeMap<String, String>,
}

impl fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Endpoint")
            .field("api", &self.api)
            .field("base_url", &redacted_url(&self.base_url))
            .field("key", &self.key)
            .field("extra_body", &self.extra_body.keys().collect::<Vec<_>>())
            .field("headers", &self.headers.keys().collect::<Vec<_>>())
            .finish()
    }
}

/// How confined a command runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SandboxConfig {
    /// The executor id to use, matching `Executor::id`.
    pub mode: String,
    /// Whether no config named the mode.
    pub mode_is_default: bool,
    /// The network policy the selected executor enforces.
    pub network: NetworkPolicy,
    /// Paths under the user's home denied to sandboxed reads.
    pub read_deny: Vec<String>,
    /// Environment variable names a sandboxed command may inherit.
    pub env_allow: Vec<String>,
}

impl Default for SandboxConfig {
    fn default() -> Self {
        Self {
            mode: default_sandbox_mode().to_owned(),
            mode_is_default: true,
            network: NetworkPolicy::default().with_mode(NetworkMode::Open),
            read_deny: servo_agent_sdk::default_read_deny(),
            env_allow: servo_agent_sdk::default_env_allow(),
        }
    }
}

/// `tui.max_width` until config sets it.
pub(super) const DEFAULT_MAX_WIDTH: u16 = 120;
/// `tui.max_completions` until config sets it.
pub(super) const DEFAULT_MAX_COMPLETIONS: u8 = 8;
/// The most `tui.max_completions` can ask for.
pub(super) const MOST_COMPLETIONS: u8 = 32;
/// The fewest columns `tui.max_width` can ask for.
pub(super) const MIN_MAX_WIDTH: u64 = 60;

/// How much of a command the terminal surface shows without being asked.
///
/// The one key core reads for a surface, and it reads it because the setting has
/// to reach both surfaces from one place: what `servo run` prints and what the
/// TUI draws are the same block at the same level.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TuiConfig {
    /// `description`, `command`, or `output`.
    pub bash_verbosity: CommandLevel,
    /// `full` or `condensed`.
    pub transcript_verbosity: TranscriptVerbosity,
    /// `steer` or `queue`. User-only: it decides what a typed line does to a turn
    /// that is running, which a repository has no business choosing.
    pub submit_while_running: SubmitWhileRunning,
    /// `default` or `vim`. User-only: it is how a person types.
    pub editing_mode: EditingMode,
    /// Whether `/diff` fills changed lines with a color. User-only: it is how a person
    /// reads.
    pub diff_tint: bool,
    /// What plain `servo` opens. User-only: a repository has no say in where a person starts.
    pub start: TuiStart,
    /// `line` or `block`: how much of a thought shows while the model has it.
    pub thinking_verbosity: ThinkingVerbosity,
    /// The most columns the conversation takes, or `None` for the whole terminal.
    /// User-only: it is how a person reads.
    pub max_width: Option<u16>,
    /// Whether an empty conversation shows a tip. User-only.
    pub tips: bool,
    /// Whether new text fades in, and what is only news fades out. User-only.
    pub motion: bool,
    /// Whether the terminal's tab says how the session stands. User-only.
    pub tab_status: bool,
    /// Whether misspelled words of a message are marked. User-only.
    pub spelling: bool,
    /// The lights around the prompt. User-only.
    pub prompt_lights: PromptLights,
    /// The most options the completion list shows at once, or 0 for no list. User-only.
    pub max_completions: u8,
    /// `auto`, `symbols` or `words`: how keys are named. User-only: it is how a person
    /// reads.
    pub key_names: KeyNames,
    /// What an empty conversation has behind it.
    pub logo: Logo,
    /// What the title line and the status line show. A project may arrange them, and
    /// only the user names a program.
    pub components: Rows,
    /// What the owner is told while they look elsewhere, and how. User-only: a
    /// repository has no say in what appears on their screen.
    pub notifications: Notifications,
    /// What tells the owner about a session that no terminal shows. User-only too.
    pub notify_detached: NotifyDetached,
    /// The theme every terminal surface draws with: `-c theme`, else
    /// `$SERVO_THEME`, else the `theme` key, else `dark`. User-only, because a
    /// theme file is read from the user's own directory by name.
    pub theme: Theme,
}

impl Default for TuiConfig {
    fn default() -> Self {
        Self {
            bash_verbosity: CommandLevel::default(),
            transcript_verbosity: TranscriptVerbosity::default(),
            submit_while_running: SubmitWhileRunning::default(),
            editing_mode: EditingMode::default(),
            diff_tint: true,
            start: TuiStart::default(),
            thinking_verbosity: ThinkingVerbosity::default(),
            max_width: Some(DEFAULT_MAX_WIDTH),
            tips: true,
            motion: true,
            tab_status: true,
            spelling: true,
            prompt_lights: PromptLights::default(),
            max_completions: DEFAULT_MAX_COMPLETIONS,
            key_names: KeyNames::default(),
            logo: Logo::default(),
            components: Rows::default(),
            notifications: Notifications::default(),
            notify_detached: NotifyDetached::default(),
            theme: Theme::default(),
        }
    }
}

/// How much of a conversation an app shows, which its owner alone says.
///
/// Each is as the setting of the same name in `tui` is for the terminal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct AppConfig {
    /// `description`, `command`, or `output`.
    pub bash_verbosity: CommandLevel,
    /// `full` or `condensed`.
    pub transcript_verbosity: TranscriptVerbosity,
}

/// `tui.start`: what `servo` with nothing after it opens.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TuiStart {
    /// A new session.
    #[default]
    New,
    /// The list of sessions.
    Sessions,
}

/// `tui.notifications.detached`: how the owner is told about a session that no terminal
/// shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NotifyDetached {
    /// By a notification of the operating system.
    #[default]
    System,
    /// By none.
    Off,
}

impl NotifyDetached {
    pub(crate) const ALL: [Self; 2] = [Self::System, Self::Off];

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Off => "off",
        }
    }

    pub(crate) fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|way| way.as_str() == text)
    }
}

/// Timeouts and truncation for the `bash` tool.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BashConfig {
    /// Seconds a command gets when the model names no timeout. It then goes on as a
    /// background job, or is killed when the `jobs` plugin is off.
    pub default_timeout_s: u64,
    /// The ceiling every requested timeout is clamped to.
    pub max_timeout_s: u64,
    /// How much of a command's output is returned inline.
    pub inline_output_bytes: usize,
    /// How many lines of a command's output are returned inline.
    pub inline_output_lines: usize,
    /// Most bytes a spilled output saves; output past this is still counted.
    pub max_output_bytes: usize,
    /// Variables removed from every command's environment, so a key exported in
    /// a shell profile does not reach a command the model wrote.
    pub env_strip: Vec<String>,
}

impl Default for BashConfig {
    fn default() -> Self {
        Self {
            default_timeout_s: 120,
            max_timeout_s: 3600,
            inline_output_bytes: 16384,
            inline_output_lines: 400,
            max_output_bytes: 64 * 1024 * 1024,
            env_strip: Vec::new(),
        }
    }
}

/// Token budgets and soft warning limits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BudgetsConfig {
    /// The size past which the system prompt is reported as too large, in
    /// estimated tokens. Soft: over budget is a warning naming the largest
    /// contributors, not a startup failure.
    pub system_prompt_warn_limit: u64,
}

impl Default for BudgetsConfig {
    fn default() -> Self {
        Self {
            system_prompt_warn_limit: crate::prompt::SYSTEM_PROMPT_WARN_LIMIT,
        }
    }
}

/// The resolved model for each configured role. Omitted roles fall back to the
/// resolved default model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelRoles {
    pub default: ResolvedModel,
    pub summarizer: ResolvedModel,
    pub decision: ResolvedModel,
}

/// The model that reviews commands in the permission mode `auto`, as the owner's own
/// config chooses it. What a project file says about models does not reach it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewerModel {
    pub model: ResolvedModel,
    /// What chose it: `model.permissions`, `model.decision`, `model.default`,
    /// `--model`, `$SERVO_MODEL`, or [`CHOSEN_BY_SERVO`].
    pub chosen_by: String,
    /// The model sessions start on, when Servo chose a small one of its provider in its
    /// place. It reviews when that one cannot.
    pub stands_in_for: Option<ResolvedModel>,
}

/// What chose the reviewer when the config names none.
pub const CHOSEN_BY_SERVO: &str = "Servo";

/// Which wire protocol carries OTLP trace export.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OtlpProtocol {
    /// OTLP over gRPC.
    Grpc,
    /// OTLP over HTTP.
    Http,
}

impl OtlpProtocol {
    /// The configuration spelling of this protocol.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Grpc => "grpc",
            Self::Http => "http",
        }
    }
}

/// Tracing export settings, as resolved from config.
#[derive(Clone, PartialEq, Eq)]
pub struct OtlpConfig {
    /// The collector endpoint. HTTP endpoints are used verbatim; gRPC endpoints
    /// are authority roots with no path, query, or fragment.
    pub endpoint: String,
    /// The selected OTLP transport.
    pub protocol: OtlpProtocol,
    /// Whether interaction content is allowed in span attributes.
    pub include_content: bool,
}

// The endpoint can carry a token in its query or user portion, so a `Debug`
// dump of the config must not put it in logs.
impl fmt::Debug for OtlpConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OtlpConfig")
            .field("endpoint", &"<configured>")
            .field("protocol", &self.protocol)
            .field("include_content", &self.include_content)
            .finish()
    }
}

/// Trace export configuration. An absent `otlp` disables tracing.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct TelemetryConfig {
    /// OTLP export, when configured.
    pub otlp: Option<OtlpConfig>,
}

/// The verbosity of the local diagnostic log.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LogLevel {
    /// Problems that stop or fail an operation.
    Error,
    /// Recoverable problems and interrupted work.
    Warn,
    /// Session and operation lifecycle.
    #[default]
    Info,
    /// Additional structural detail.
    Debug,
    /// Every committed structural detail.
    Trace,
    /// Write no local log record.
    Off,
}

/// The levels `logging.level` and `SERVO_LOG_LEVEL` accept.
pub const AVAILABLE_LOG_LEVELS: &[&str] = &["error", "warn", "info", "debug", "trace", "off"];

impl LogLevel {
    /// The configuration spelling of this level.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warn => "warn",
            Self::Info => "info",
            Self::Debug => "debug",
            Self::Trace => "trace",
            Self::Off => "off",
        }
    }

    /// Parse one configured level spelling, case-insensitively.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "error" => Some(Self::Error),
            "warn" => Some(Self::Warn),
            "info" => Some(Self::Info),
            "debug" => Some(Self::Debug),
            "trace" => Some(Self::Trace),
            "off" => Some(Self::Off),
            _ => None,
        }
    }

    /// Whether a record at `level` is written at this threshold.
    #[must_use]
    pub const fn allows(self, level: Self) -> bool {
        const fn rank(level: LogLevel) -> u8 {
            match level {
                LogLevel::Error => 0,
                LogLevel::Warn => 1,
                LogLevel::Info => 2,
                LogLevel::Debug => 3,
                LogLevel::Trace => 4,
                LogLevel::Off => 5,
            }
        }
        !matches!(self, Self::Off) && rank(level) <= rank(self)
    }
}

/// Local diagnostic log settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoggingConfig {
    /// The minimum level written locally, after `SERVO_LOG_LEVEL`.
    pub level: LogLevel,
    /// Whether interaction content may be included in the local log.
    pub include_content: bool,
}

impl Default for LoggingConfig {
    fn default() -> Self {
        Self {
            level: LogLevel::Info,
            include_content: false,
        }
    }
}

/// Session behavior settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionConfig {
    /// Whether a new session is titled from its first message by the summarizer
    /// role. On unless `session.auto_title` says otherwise.
    pub auto_title: bool,
    /// What stored sessions may take on disk.
    pub storage: StorageConfig,
    /// What becomes of a session in a process of its own when the last terminal that
    /// shows it is lost.
    pub on_disconnect: OnDisconnect,
    /// What becomes of a question for the owner while no terminal shows the session.
    pub on_ask_detached: OnAskDetached,
    /// What the system prompt says last about how to write a reply, in place of the
    /// default line. An empty text says nothing.
    pub output_instructions: Option<String>,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            auto_title: true,
            storage: StorageConfig::default(),
            on_disconnect: OnDisconnect::default(),
            on_ask_detached: OnAskDetached::default(),
            output_instructions: None,
        }
    }
}

/// What a session does when its terminal is lost rather than left, and no other shows it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OnDisconnect {
    /// Go on, as when the person leaves it.
    #[default]
    Detach,
    /// End once the turn that runs is over.
    FinishTurn,
    /// End at once.
    Stop,
}

impl OnDisconnect {
    /// The value spelled in config.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Detach => "detach",
            Self::FinishTurn => "finish_turn",
            Self::Stop => "stop",
        }
    }
}

/// What becomes of a question for the owner while nobody is there to answer it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OnAskDetached {
    /// It waits until somebody is.
    #[default]
    Wait,
    /// It is refused.
    Refuse,
    /// It waits this long, and is refused then.
    After(Duration),
}

impl OnAskDetached {
    /// The value spelled in config: `wait`, `refuse`, or a time such as `90s`, `10m`, or `2h`.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "wait" => return Some(Self::Wait),
            "refuse" => return Some(Self::Refuse),
            _ => {}
        }
        let (count, seconds) = [("s", 1), ("m", 60), ("h", 60 * 60)]
            .into_iter()
            .find_map(|(unit, seconds)| Some((value.strip_suffix(unit)?, seconds)))?;
        // A number is also read with a sign.
        if !count.bytes().all(|digit| digit.is_ascii_digit()) {
            return None;
        }
        let seconds = count.parse::<u64>().ok()?.checked_mul(seconds)?;
        (seconds > 0).then(|| Self::After(Duration::from_secs(seconds)))
    }
}

/// What stored sessions may take on disk, and what goes to keep them there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorageConfig {
    /// The most that all of them may take together, in bytes. `None` is no limit.
    pub limit: Option<u64>,
    /// The most that the extras of one session and its agents may take while it is open.
    /// `None` is no limit.
    pub session_limit: Option<u64>,
    /// What a pass does over the limit.
    pub over_limit: OverLimit,
    /// The kinds that may be removed, in the order they go, each once. Which kinds there
    /// are depends on the plugins of the build: see [`Kinds`](crate::storage::Kinds).
    pub trim: Vec<String>,
    /// How many days a session goes unused before those kinds go from it. `None`
    /// keeps them whatever their age.
    pub trim_after_days: Option<u64>,
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            limit: Some(16 * 1024 * 1024 * 1024),
            session_limit: Some(1024 * 1024 * 1024),
            over_limit: OverLimit::Trim,
            trim: ["checkpoints", "snapshots", "outputs", "jobs"]
                .map(str::to_owned)
                .to_vec(),
            trim_after_days: Some(30),
        }
    }
}

/// What happens to stored sessions that no person asked to trim.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OverLimit {
    /// Remove what may go, by age and then by size.
    #[default]
    Trim,
    /// The same, and when that is not enough delete whole sessions, those used longest
    /// ago first.
    Delete,
    /// Remove nothing, and say when the limit is passed.
    Warn,
}

/// What the TUI does after the user declines to trust a project.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TrustDenyBehavior {
    /// Exit the TUI.
    #[default]
    Quit,
    /// Continue without the trust-gated project config and show what was skipped.
    NoConfig,
}

impl TrustDenyBehavior {
    /// The value spelled in config.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Quit => "quit",
            Self::NoConfig => "no_config",
        }
    }
}

/// User-only settings for looking for a newer Servo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UpdateConfig {
    /// `update.check`: whether a terminal looks once a day.
    pub check: bool,
    /// `update.auto`: whether what it finds is installed without being asked for.
    pub auto: bool,
}

/// User-only project-trust preferences.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TrustConfig {
    /// What the TUI does when the user declines to trust a project.
    pub deny_behavior: TrustDenyBehavior,
}

/// Who answers a refused command, and which commands need permission to run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PermissionsConfig {
    /// `permissions.approval.headless`: how a request is answered when there is
    /// nobody to ask.
    pub headless: ApprovalPolicy,
    /// `permissions.approval.roots`: folders a headless `always` may grant
    /// writes under. Empty disables automatic writes.
    pub roots: Vec<PathBuf>,
    /// `permissions.approval.hosts`: hosts a headless `always` may grant
    /// network access to. Empty disables automatic network access.
    pub hosts: Vec<String>,
    /// `permissions.mode`, with a project's stricter one already applied.
    pub mode: PermissionMode,
    pub mode_source: PermissionModeSource,
    /// The strictest mode a project file asks for, and that file, whether or not
    /// it is the one in force.
    pub project_mode: Option<(PermissionMode, String)>,
    /// `permissions.commands`, every layer's entries. A project's stand beside
    /// the owner's rather than replacing them, so it can never loosen one.
    pub commands: Vec<CommandRule>,
    /// `permissions.files`, on the same terms.
    pub files: Vec<GuardedFile>,
    /// `permissions.read_only_commands`: whether the built-in list runs without
    /// a question in `manual`.
    pub read_only_commands: bool,
    /// `permissions.auto`: what the reviewer is shown and told.
    pub auto: AutoConfig,
    /// `browser.sites`, every layer's entries. A project's can only deny.
    pub sites: Vec<SiteRule>,
}

/// How the permission mode `auto` reviews.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AutoConfig {
    pub context: ReviewContext,
    /// What the owner says is fine, in their words.
    pub allow: Vec<ReviewPolicy>,
    /// What to be careful about. A project's entries stand beside the owner's.
    pub flag: Vec<ReviewPolicy>,
}

/// One entry of the policy a reviewer is given.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewPolicy {
    pub text: String,
    /// The file that holds it, or `-c`.
    pub source: Option<String>,
    /// A project file holds it.
    pub from_project: bool,
}

impl PermissionsConfig {
    /// The mode of an owner who set none.
    pub const DEFAULT_MODE: PermissionMode = PermissionMode::Auto;

    /// Whether the mode is the one that holds when nobody sets one.
    #[must_use]
    pub fn mode_is_default(&self) -> bool {
        self.mode_source == PermissionModeSource::Default
    }

    /// Run commands without a review when nobody set a mode and no enabled plugin can
    /// review: whoever turned it off did not ask for questions in its place.
    pub fn without_reviewer(&mut self) {
        if self.mode_is_default() && self.mode == PermissionMode::Auto {
            self.mode = PermissionMode::All;
        }
    }
}

/// What nothing is refused or asked about by. A config that was read and says nothing
/// has [`DEFAULT_MODE`](PermissionsConfig::DEFAULT_MODE).
impl Default for PermissionsConfig {
    fn default() -> Self {
        Self {
            headless: ApprovalPolicy::default(),
            roots: Vec::new(),
            hosts: Vec::new(),
            mode: PermissionMode::default(),
            mode_source: PermissionModeSource::Default,
            project_mode: None,
            commands: Vec::new(),
            files: Vec::new(),
            read_only_commands: true,
            auto: AutoConfig::default(),
            sites: Vec::new(),
        }
    }
}

/// One `permissions.commands` entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandRule {
    pub glob: CommandGlob,
    pub verdict: PermissionVerdict,
    /// The file that holds it, or `-c`. Absent for one the owner just added.
    pub source: Option<String>,
    /// A project's file holds it, so it can only tighten.
    pub from_project: bool,
}

/// One kind of access in a `permissions.files` entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GuardedFile {
    pub rule: FileRule,
    pub source: Option<String>,
}

/// How a load treats trust-gated project config for an untrusted root.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ProjectConfigPolicy {
    /// Refuse with a typed trust error.
    #[default]
    RequireTrust,
    /// Skip the gated keys and report them as a notice.
    SkipUntrusted,
    /// Skip every project layer for an untrusted root and report its keys.
    IgnoreUntrusted,
    /// Read only what the person configured: their config file, the environment, and `-c`.
    ///
    /// For what has to be ready before the project's trust is known, such as a surface's
    /// first frame. No file of the project is opened and its trust is not decided, so it
    /// is never walked and need not exist.
    ///
    /// Nothing is reported as skipped, because the read did not look. That does not say
    /// there is nothing to trust: read again under another policy to learn that, or to
    /// act on the project at all.
    UserOnly,
}

/// The owner's own `extra_body` by provider. It can hold a credential.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct OwnerExtraBody(pub(crate) BTreeMap<String, Map<String, Value>>);

impl std::fmt::Debug for OwnerExtraBody {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let keys = self
            .0
            .iter()
            .map(|(name, body)| (name, body.keys().collect::<Vec<_>>()));
        f.debug_map().entries(keys).finish()
    }
}

/// The merged, validated, resolved configuration.
#[derive(Clone, Debug)]
pub struct Config {
    /// Which endpoint to use, and what to send it.
    pub model: ResolvedModel,
    /// The endpoint `model` resolved to, complete enough to send a request.
    pub endpoint: Endpoint,
    /// Every endpoint defined anywhere, including the resolved one.
    pub providers: BTreeMap<String, ProviderConfig>,
    /// Which executor runs commands.
    pub sandbox: SandboxConfig,
    /// Timeouts and truncation for `bash`.
    pub bash: BashConfig,
    /// All resolved model roles.
    pub model_roles: ModelRoles,
    /// The models to go on with when a provider is down.
    pub backups: Backups,
    /// Who reviews commands in the permission mode `auto`. `None` when only a project
    /// file names a model.
    pub reviewer: Option<ReviewerModel>,
    /// The `model.summarizer` that the owner's own files name.
    pub own_summarizer: Option<ResolvedModel>,
    /// The `extra_body` of each provider without what a project file adds, which is
    /// what a review sends.
    pub(crate) owner_extra_body: OwnerExtraBody,
    /// Token budgets and soft warning limits.
    pub budgets: BudgetsConfig,
    /// What the terminal surface shows for a command.
    pub tui: TuiConfig,
    /// Per-plugin settings, keyed by plugin id. A plugin validates its own keys;
    /// core only owns `disabled` and `hook_timeout_s`.
    pub plugins: BTreeMap<String, Map<String, Value>>,
    /// Opt-in operational trace export.
    pub telemetry: TelemetryConfig,
    /// Local diagnostic log settings.
    pub logging: LoggingConfig,
    /// How a session behaves: whether it is titled from its first message.
    pub session: SessionConfig,
    /// User-only project-trust preferences.
    pub trust: TrustConfig,
    /// The context windows, prices, and per-model facts the models.dev cache
    /// knows, read from the servo home. They only fill in what the config leaves
    /// unset: a model whose `context_window` it does not state, one it states no
    /// `pricing` for, and a capability it does not declare.
    pub catalog: ModelCatalog,
    /// The model lists endpoints have published, read from the servo home.
    pub listings: ModelListings,
    /// Which commands and files need permission, and who answers when nobody can.
    pub permissions: PermissionsConfig,
    /// The key paths a `-c` override set, which the `SERVO_*` variables yield to.
    pub overridden: BTreeSet<Vec<String>>,
    /// The variable `SERVO_API_KEY_ENV` names, kept even when a `-c` of the key
    /// source made the endpoint ignore it: it still holds a key, and commands
    /// must not see it.
    pub key_env_named: Option<String>,
    /// The provider `SERVO_BASE_URL` and `SERVO_API_KEY_ENV` describe, which is the
    /// owner's own default whatever the session runs on.
    pub(super) env_provider: Option<String>,
}

impl Config {
    /// The model this config resolved to, as `provider/model`.
    ///
    /// The selector form round-trips through [`load`], which is what a child session
    /// needs: what its parent asked, named the way `-m` names it.
    #[must_use]
    pub fn model_selector(&self) -> String {
        format!("{}/{}", self.model.provider, self.model.id)
    }

    /// The context window the config itself states for `model`, leaving out what
    /// the models.dev cache would fill in.
    #[must_use]
    pub fn configured_context_window(&self, model: &ResolvedModel) -> Option<u64> {
        self.providers
            .get(&model.provider)?
            .models
            .get(&model.id)?
            .context_window
    }

    /// Whether the config itself settles the price of `model`, its own, its
    /// provider's, or none to pay on a local server, leaving out what the models.dev
    /// cache would fill in. Such a price replaces the cache's whole, so a model with
    /// one never needs it.
    #[must_use]
    pub fn configured_pricing(&self, model: &ResolvedModel) -> bool {
        self.providers.get(&model.provider).is_some_and(|provider| {
            provider.pricing.is_some()
                || provider.is_free()
                || provider
                    .models
                    .get(&model.id)
                    .is_some_and(|profile| profile.pricing.is_some())
        })
    }

    /// Whether the config itself states everything the models.dev catalog has a
    /// fact about that `model` would otherwise take from it: the effort levels, the
    /// reasoning echo, the input parts, and, for each configured request knob a fact could refuse,
    /// a `request_params` list that names it. A model with all of them stated
    /// never needs the cache's facts.
    #[must_use]
    pub fn configured_capabilities(&self, model: &ResolvedModel) -> bool {
        let Some(provider) = self.providers.get(&model.provider) else {
            return false;
        };
        let profile = provider.models.get(&model.id);
        let declared = profile.and_then(|profile| profile.capabilities.as_ref());
        let reasoning = [
            declared.and_then(|capabilities| capabilities.reasoning.as_ref()),
            provider.capabilities.reasoning.as_ref(),
        ];
        let reasoning = || reasoning.into_iter().flatten();
        let echo = reasoning().any(|reasoning| reasoning.echo.is_some());
        let efforts = reasoning().any(|reasoning| reasoning.efforts.is_some());
        let parts = declared.is_some_and(|capabilities| capabilities.parts.is_some())
            || provider.capabilities.parts.is_some();
        let request_params = declared
            .and_then(|capabilities| capabilities.request_params.as_ref())
            .or(provider.capabilities.request_params.as_ref());
        let knobs = profile.is_none_or(|profile| {
            profile.request.configured().into_iter().all(|knob| {
                let has_fact = knob.needs_tool_calling() || knob == RequestParam::ResponseFormat;
                !has_fact || request_params.is_some_and(|declared| declared.contains(&knob))
            })
        });
        let output_limit = !crate::provider::requires_output_limit(provider.api_for(&model.id))
            || profile.is_some_and(|profile| profile.request.max_completion_tokens.is_some());
        echo && efforts && parts && knobs && output_limit
    }

    /// Whether `model` takes a JSON Schema in `response_format`: what its
    /// `request_params` declares, else yes when its endpoint's list or the models.dev
    /// catalog says so, else no when one of them says that. `None` is a model neither
    /// speaks of.
    #[must_use]
    pub fn structured_output(&self, model: &ResolvedModel) -> Option<bool> {
        self.structured_output_source(model).map(|(takes, _)| takes)
    }

    /// [`structured_output`](Self::structured_output), with who says so.
    #[must_use]
    pub fn structured_output_source(&self, model: &ResolvedModel) -> Option<(bool, FactSource)> {
        let provider = self.providers.get(&model.provider);
        let declared = provider
            .and_then(|provider| provider.models.get(&model.id))
            .and_then(|profile| profile.capabilities.as_ref())
            .and_then(|capabilities| capabilities.request_params.as_ref())
            .or_else(|| {
                provider.and_then(|provider| provider.capabilities.request_params.as_ref())
            });
        match declared {
            Some(declared) => Some((
                declared.contains(&RequestParam::ResponseFormat),
                FactSource::Declared,
            )),
            None => self
                .known_facts(model, self.endpoint_of(model).as_ref())
                .structured_output(),
        }
    }

    /// What every model costs: the prices and cache rates the config states, zero for
    /// a local server it states none for, and the models.dev cache's for any other
    /// model the config does not price, for plugins to cost a session by.
    #[must_use]
    pub fn price_table(&self) -> PriceTable {
        price_table(&self.providers, self.catalog.price_catalog())
    }

    /// The model a role resolved to, as `provider/model`.
    #[must_use]
    pub fn role_selector(&self, role: servo_agent_sdk::ModelRole) -> String {
        let model = match role {
            servo_agent_sdk::ModelRole::Default => &self.model_roles.default,
            servo_agent_sdk::ModelRole::Summarizer => &self.model_roles.summarizer,
            _ => &self.model_roles.default,
        };
        format!("{}/{}", model.provider, model.id)
    }

    /// Resolve a model named after the session started, e.g. by `/model` or
    /// `set_model`.
    ///
    /// `env` is the environment the key is read from and the second place a
    /// provider can be defined. A switch checks the endpoint's structure now; its
    /// key is resolved on first use, so an unset variable or locked keychain does
    /// not block selecting the model.
    pub fn resolve_again(
        &self,
        spec: &str,
        env: &BTreeMap<String, String>,
        source: &str,
    ) -> Result<(ResolvedModel, Endpoint), ConfigError> {
        let mut providers = self.providers.clone();
        let env_provides = ["SERVO_BASE_URL", "SERVO_API_KEY_ENV"]
            .iter()
            .any(|name| env.get(*name).is_some_and(|value| !value.is_empty()));
        let model = model::resolve(spec, &providers, env_provides, source)?;
        let endpoint = extract::endpoint_for(
            (&model.provider, Some(&model.id)),
            &mut providers,
            env,
            self.env_describes(&model.provider),
            &self.overridden,
        )?;
        Ok((model, endpoint))
    }

    /// Whether `SERVO_BASE_URL` and `SERVO_API_KEY_ENV` describe `provider`.
    fn env_describes(&self, provider: &str) -> bool {
        self.env_provider.as_deref() == Some(provider)
    }

    /// The model a role resolved to and the endpoint it is served from.
    ///
    /// `SERVO_BASE_URL` and `SERVO_API_KEY_ENV` apply to a role on the provider
    /// of the owner's own default model. One on another provider keeps its
    /// provider's endpoint and key source: sending another provider's request to
    /// that address with that key would be a leak.
    pub fn resolve_role(
        &self,
        role: servo_agent_sdk::ModelRole,
        env: &BTreeMap<String, String>,
    ) -> Result<(ResolvedModel, Endpoint), ConfigError> {
        let model = match role {
            servo_agent_sdk::ModelRole::Default => &self.model_roles.default,
            servo_agent_sdk::ModelRole::Summarizer => &self.model_roles.summarizer,
            _ => &self.model_roles.default,
        }
        .clone();
        let overrides = self.env_describes(&model.provider);
        let mut providers = self.providers.clone();
        let endpoint = extract::endpoint_for(
            (&model.provider, Some(&model.id)),
            &mut providers,
            env,
            overrides,
            &self.overridden,
        )?;
        Ok((model, endpoint))
    }

    /// The endpoint `model` is served from.
    ///
    /// `SERVO_BASE_URL` and `SERVO_API_KEY_ENV` apply only to the provider of the
    /// owner's own default model, as they do for a role.
    pub fn model_endpoint(
        &self,
        model: &ResolvedModel,
        env: &BTreeMap<String, String>,
    ) -> Result<Endpoint, ConfigError> {
        let overrides = self.env_describes(&model.provider);
        let mut providers = self.providers.clone();
        extract::endpoint_for(
            (&model.provider, Some(&model.id)),
            &mut providers,
            env,
            overrides,
            &self.overridden,
        )
    }

    /// The endpoint the provider named `provider` is served from, for work that is
    /// about the provider and not about a model.
    ///
    /// `SERVO_BASE_URL` and `SERVO_API_KEY_ENV` apply only to the provider of the
    /// owner's own default model, as they do for a role.
    pub fn provider_endpoint(
        &self,
        provider: &str,
        env: &BTreeMap<String, String>,
    ) -> Result<Endpoint, ConfigError> {
        let overrides = self.env_describes(provider);
        let mut providers = self.providers.clone();
        extract::endpoint_for(
            (provider, None),
            &mut providers,
            env,
            overrides,
            &self.overridden,
        )
    }

    /// Resolve another role's provider endpoint without applying the
    /// default-only `SERVO_BASE_URL` and `SERVO_API_KEY_ENV` overrides.
    pub fn endpoint_for_role(
        &self,
        role: &ResolvedModel,
        env: &BTreeMap<String, String>,
    ) -> Result<Endpoint, ConfigError> {
        let mut providers = self.providers.clone();
        extract::endpoint_for(
            (&role.provider, Some(&role.id)),
            &mut providers,
            env,
            false,
            &self.overridden,
        )
    }

    /// The reviewer and the endpoint it is served from.
    ///
    /// `SERVO_BASE_URL` and `SERVO_API_KEY_ENV` describe the owner's default model,
    /// so they apply only to a reviewer on the same provider.
    pub fn resolve_reviewer(
        &self,
        reviewer: &ReviewerModel,
        env: &BTreeMap<String, String>,
    ) -> Result<Endpoint, ConfigError> {
        let mut providers = self.providers.clone();
        if let Some(provider) = providers.get_mut(&reviewer.model.provider) {
            *provider = self.provider_as_listed(&reviewer.model.provider, env);
            provider.extra_body = self
                .owner_extra_body
                .0
                .get(&reviewer.model.provider)
                .cloned()
                .unwrap_or_default();
        }
        extract::endpoint_for(
            (&reviewer.model.provider, Some(&reviewer.model.id)),
            &mut providers,
            env,
            self.env_describes(&reviewer.model.provider),
            &self.overridden,
        )
    }

    /// The cutoff for a decision model, and whether the config sets it.
    #[must_use]
    pub fn flag_above(&self, model: &ResolvedModel) -> (Cutoff, bool) {
        let set = self
            .providers
            .get(&model.provider)
            .and_then(|provider| provider.models.get(&model.id))
            .and_then(|profile| profile.flag_above);
        (
            set.unwrap_or_else(|| Cutoff::estimate(&model.id)),
            set.is_some(),
        )
    }

    /// The endpoint `model` is served from when nothing else names one: the session's
    /// own for that model, else what the config states.
    fn endpoint_of(&self, model: &ResolvedModel) -> Option<Endpoint> {
        if *model == self.model {
            return Some(self.endpoint.clone());
        }
        // The providers hold what the environment said about the session's own already.
        let mut providers = self.providers.clone();
        let mut endpoint = extract::endpoint_for(
            (&model.provider, Some(&model.id)),
            &mut providers,
            &BTreeMap::new(),
            false,
            &self.overridden,
        )
        .ok()?;
        if model.provider == self.model.provider {
            endpoint.key = self.endpoint.key.clone();
        }
        Some(endpoint)
    }

    /// What the config says about `provider`, or nothing for one only the environment
    /// supplies.
    pub(crate) fn provider(&self, provider: &str) -> std::borrow::Cow<'_, ProviderConfig> {
        self.providers.get(provider).map_or_else(
            || std::borrow::Cow::Owned(ProviderConfig::default()),
            std::borrow::Cow::Borrowed,
        )
    }

    /// What the config says about `provider`, with the decision models of the list that is
    /// kept now, which can be newer than this config.
    pub(crate) fn provider_as_listed(
        &self,
        provider: &str,
        env: &BTreeMap<String, String>,
    ) -> ProviderConfig {
        let endpoint = self.provider_endpoint(provider, env).ok();
        let listing = endpoint.and_then(|endpoint| self.listings.read(&endpoint));
        self.provider(provider)
            .into_owned()
            .with_listed_decisions(listing.as_deref())
    }

    /// What the endpoint's own list and the models.dev catalog say about `model`,
    /// served from `endpoint`, whatever the config declares.
    #[must_use]
    pub fn known_facts(&self, model: &ResolvedModel, endpoint: Option<&Endpoint>) -> KnownFacts {
        super::facts::known(
            &self.catalog,
            &self.listings,
            (&model.provider, &self.provider(&model.provider)),
            endpoint,
            &model.id,
        )
    }

    /// The effective reasoning capability and default for `model`.
    #[must_use]
    pub fn reasoning_profile(&self, model: &ResolvedModel) -> ReasoningProfile {
        self.reasoning_profile_at(model, self.endpoint_of(model).as_ref())
    }

    /// [`reasoning_profile`](Self::reasoning_profile) for a model served from
    /// `endpoint`, which the environment can move away from what the config states.
    #[must_use]
    pub fn reasoning_profile_at(
        &self,
        model: &ResolvedModel,
        endpoint: Option<&Endpoint>,
    ) -> ReasoningProfile {
        let facts = self.known_facts(model, endpoint);
        // An endpoint only the environment supplies has no block to declare in.
        let provider = self.provider(&model.provider);
        let api = endpoint.map_or_else(|| provider.api_for(&model.id), |endpoint| &endpoint.api);
        let profile = provider.models.get(&model.id);
        let model_capabilities = profile.and_then(|profile| profile.capabilities.as_ref());
        let model_reasoning =
            model_capabilities.and_then(|capabilities| capabilities.reasoning.as_ref());
        let provider_reasoning = provider.capabilities.reasoning.as_ref();
        // Each reasoning capability resolves on its own, so a model that declares
        // only an echo keeps its provider's levels.
        let declared_efforts = model_reasoning
            .and_then(|reasoning| reasoning.efforts.clone())
            .or_else(|| provider_reasoning.and_then(|reasoning| reasoning.efforts.clone()));
        let rejected_efforts = match declared_efforts {
            Some(_) => Vec::new(),
            None => facts.rejected_efforts,
        };
        let (supported, efforts_source) = declared_efforts
            .map(|declared| (declared, FactSource::Declared))
            .or(facts.efforts)
            .map_or_else(Default::default, |(levels, source)| (levels, Some(source)));
        let default = profile.and_then(|profile| profile.default_reasoning_effort.clone());
        let window = profile
            .and_then(|profile| profile.context_window)
            .map(|window| (window, FactSource::Declared))
            .or(facts.context_window);
        let caching = profile
            .and_then(|profile| profile.caching)
            .unwrap_or_else(|| provider.cache_mode(api, &model.id));
        let cache_ttl = profile
            .and_then(|profile| profile.cache_ttl)
            .or(provider.cache_ttl)
            .filter(|_| api == MESSAGES_API);
        let adapts_cache_ttl = cache_ttl.is_none()
            && api == MESSAGES_API
            && endpoint
                .and_then(|endpoint| super::Preset::at(&endpoint.base_url))
                .is_some_and(|preset| preset.name == "anthropic");
        let max_output_tokens = crate::provider::requires_output_limit(api).then(|| {
            facts
                .max_output_tokens
                .map_or(DEFAULT_OUTPUT_LIMIT, |(limit, _)| limit)
        });
        // A declaration wins, so nothing else rules a kind out beside one.
        let declared_parts = model_capabilities
            .and_then(|capabilities| capabilities.parts.clone())
            .or_else(|| provider.capabilities.parts.clone());
        let refused_parts = match declared_parts {
            Some(_) => BTreeMap::new(),
            None => facts.refused_parts,
        };
        let parts = declared_parts.or_else(|| {
            (!refused_parts.is_empty()).then(|| {
                [Part::Text, Part::Image, Part::Pdf, Part::Audio]
                    .into_iter()
                    .filter(|part| !refused_parts.contains_key(part))
                    .collect()
            })
        });
        let system_role = model_capabilities
            .and_then(|capabilities| capabilities.system_role)
            .or(provider.capabilities.system_role)
            .unwrap_or_default();
        // A declaration wins; the catalog only fills an echo nobody declared, and
        // only with a shape it names. It never speaks for the system role or for
        // strict tool schemas, which it publishes nothing about.
        let reasoning_echo = model_reasoning
            .and_then(|reasoning| reasoning.echo)
            .or_else(|| provider_reasoning.and_then(|reasoning| reasoning.echo))
            .or(facts.reasoning_field)
            .unwrap_or_default();
        let knobs = profile.map(|profile| &profile.request);
        ReasoningProfile {
            supported,
            efforts_source,
            rejected_efforts,
            default,
            context_window: window.map(|(window, _)| window),
            context_window_source: window.map(|(_, source)| source),
            caching,
            cache_ttl,
            adapts_cache_ttl,
            cache_key: provider.takes_cache_key(api),
            max_output_tokens,
            parts,
            refused_parts,
            dialect: Dialect::default()
                .with_system_role(system_role)
                .with_reasoning_echo(reasoning_echo)
                .with_strict_tools(knobs.is_some_and(|knobs| knobs.strict_tools == Some(true)))
                .with_google_response_format(provider.url_for(api).is_some_and(|base_url| {
                    crate::provider::takes_google_response_format(api, base_url)
                })),
            request: knobs.map(RequestKnobs::params).unwrap_or_default(),
        }
    }

    /// Every environment variable a provider named as its key, sorted and deduped.
    ///
    /// The shell manager withholds these from every command: a key servo was given
    /// is not the model's to read. The resolved endpoint's variable is included so
    /// an environment-only provider or a `SERVO_API_KEY_ENV` override is withheld
    /// even when no provider config names it.
    #[must_use]
    pub fn secret_env_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .providers
            .values()
            .filter_map(|provider| provider.api_key_env.clone())
            .collect();
        if let Some(name) = self.endpoint.key.env_var() {
            names.push(name.to_owned());
        }
        names.extend(self.key_env_named.clone());
        names.sort();
        names.dedup();
        names
    }

    /// Configured endpoints, header values, and resolved keys that must never
    /// appear in exported trace content.
    #[must_use]
    pub fn sensitive_values(&self) -> Vec<String> {
        let env: BTreeMap<String, String> = crate::env::vars().collect();
        self.sensitive_values_from_env(&env)
    }

    /// Configured endpoints, header values, and keys present in `env`, for
    /// callers with a captured environment instead of the process variables.
    #[must_use]
    pub fn sensitive_values_from_env(&self, env: &BTreeMap<String, String>) -> Vec<String> {
        let mut values = Vec::new();
        let push = |values: &mut Vec<String>, value: &str| {
            if !value.is_empty() {
                values.push(value.to_owned());
            }
        };
        push(&mut values, &self.endpoint.base_url);
        for value in servo_agent_sdk::secret_header_values(&self.endpoint.headers) {
            push(&mut values, value);
        }
        let endpoint_secrets = EndpointSecrets::derive(
            Some(&self.endpoint.base_url),
            None,
            servo_agent_sdk::secret_header_values(&self.endpoint.headers),
            &self.endpoint.extra_body,
        );
        for value in endpoint_secrets.values() {
            push(&mut values, value);
        }
        for provider in self.providers.values() {
            for url in provider.urls() {
                push(&mut values, url);
            }
            for value in servo_agent_sdk::secret_header_values(&provider.headers) {
                push(&mut values, value);
            }
            for value in provider.secrets() {
                push(&mut values, &value);
            }
        }
        for name in self.secret_env_names() {
            if let Some(value) = env.get(&name) {
                push(&mut values, value);
            }
        }
        if let Some(otlp) = &self.telemetry.otlp {
            push(&mut values, &otlp.endpoint);
            let secrets = EndpointSecrets::derive(
                Some(&otlp.endpoint),
                None,
                std::iter::empty::<&str>(),
                &serde_json::Map::new(),
            );
            for value in secrets.values() {
                push(&mut values, value);
            }
        }
        values.sort();
        values.dedup();
        values
    }

    /// [`sensitive_values_from_env`](Self::sensitive_values_from_env), plus
    /// resolved keychain values the caller read for this session.
    #[must_use]
    pub fn sensitive_values_with_secrets(
        &self,
        env: &BTreeMap<String, String>,
        secrets: &[String],
    ) -> Vec<String> {
        let mut values = self.sensitive_values_from_env(env);
        values.extend(secrets.iter().filter(|value| !value.is_empty()).cloned());
        values.sort();
        values.dedup();
        values
    }

    /// Header values and environment credentials that must not cross the
    /// model-facing redaction boundary. Plain endpoint URLs are diagnostic
    /// context, not credentials, and stay readable in provider errors.
    #[must_use]
    pub fn credential_values_from_env(&self, env: &BTreeMap<String, String>) -> Vec<String> {
        let mut values = Vec::new();
        let push = |values: &mut Vec<String>, value: &str| {
            if !value.is_empty() {
                values.push(value.to_owned());
            }
        };
        for value in servo_agent_sdk::secret_header_values(&self.endpoint.headers) {
            push(&mut values, value);
        }
        let endpoint_secrets = EndpointSecrets::derive(
            Some(&self.endpoint.base_url),
            None,
            servo_agent_sdk::secret_header_values(&self.endpoint.headers),
            &self.endpoint.extra_body,
        );
        for value in endpoint_secrets.values() {
            push(&mut values, value);
        }
        for provider in self.providers.values() {
            for value in servo_agent_sdk::secret_header_values(&provider.headers) {
                push(&mut values, value);
            }
            for value in provider.secrets() {
                push(&mut values, &value);
            }
        }
        if let Some(otlp) = &self.telemetry.otlp {
            let secrets = EndpointSecrets::derive(
                Some(&otlp.endpoint),
                None,
                std::iter::empty::<&str>(),
                &serde_json::Map::new(),
            );
            for value in secrets.values() {
                push(&mut values, value);
            }
        }
        for name in self.secret_env_names() {
            if let Some(value) = env.get(&name) {
                push(&mut values, value);
            }
        }
        values.sort();
        values.dedup();
        values
    }

    /// [`credential_values_from_env`](Self::credential_values_from_env), plus
    /// resolved keychain values the caller read for this session.
    #[must_use]
    pub fn credential_values_with_secrets(
        &self,
        env: &BTreeMap<String, String>,
        secrets: &[String],
    ) -> Vec<String> {
        let mut values = self.credential_values_from_env(env);
        values.extend(secrets.iter().filter(|value| !value.is_empty()).cloned());
        values.sort();
        values.dedup();
        values
    }
}

/// Where configuration comes from.
///
/// The process environment and the working directory are read once, so a test can
/// substitute both instead of mutating global state.
#[derive(Clone, Debug)]
pub struct Sources {
    /// The user layer, already resolved from `SERVO_CONFIG`, `SERVO_HOME`, or
    /// `$HOME/.servo/config.json`.
    pub user_config: Option<PathBuf>,
    /// The directory the project layers are discovered from.
    pub cwd: PathBuf,
    /// The environment, both for the `SERVO_*` overrides and for the
    /// variable named by `api_key_env` when the key is resolved on first use.
    pub env: BTreeMap<String, String>,
    /// How to treat trust-gated project config for an untrusted root.
    pub project_config: ProjectConfigPolicy,
    /// The `-c key=value` overrides, applied above the environment and below the
    /// dedicated flags, in the order given.
    pub overrides: Vec<Override>,
    /// What `servo run --trust` trusts, for this run alone.
    pub run_trust: Option<RunTrust>,
    /// The MCP servers that clients gave the sessions these are read for, which are no config.
    pub given_servers: GivenServers,
    /// The browser that a client offered them, which is no config either.
    pub browser: BrowserLink,
    /// The trust review one operation shares (see [`Sources::review`]).
    pub(super) held: Option<Arc<Held>>,
    /// What the process that began this start found (see [`Sources::with_walk`]).
    pub(super) walk: ProjectWalk,
    /// Whether the next review may use what an earlier start found (see
    /// [`Sources::of_a_start`]).
    pub(super) start: Start,
    /// What says whether the plugins of this build take a config.
    pub(super) plugins_check: Option<PluginsCheck>,
    /// A project file that is read as this text, whatever is on the disk.
    pub(super) instead: Option<(PathBuf, String)>,
    /// Whether these are of a `--simple` start.
    pub(super) simple: bool,
}

/// Whether a read is of the start of a terminal, and what its trust review may use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Start {
    #[default]
    Not,
    /// The files that an earlier start found.
    FromKnown,
    /// A search of the whole project alone.
    InFull,
    /// The same, and no list is made of it, because config has a plugin look elsewhere.
    WithoutList,
}

/// One `-c key=value` from the command line: a value for this invocation only.
///
/// It is the person's own command line, so it may set any key user config may,
/// including the ones a project file may not.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Override {
    /// The key path, as [`parse_key`] reads it. Empty for what `-m` named.
    pub key: Vec<String>,
    /// The value, as [`parse_value`] reads it.
    pub value: Value,
}

impl Override {
    /// The model that `-m` named. It is no setting, because a session can go on to
    /// another model, but it stays the owner's choice of who reviews commands when
    /// their config names nobody for that.
    #[must_use]
    pub fn model_flag(spec: &str) -> Self {
        Self {
            key: Vec::new(),
            value: Value::String(spec.to_owned()),
        }
    }

    /// Read one `key=value`.
    pub fn parse(text: &str) -> Result<Self, ConfigError> {
        let (key, value) = keys::split_assignment(text).map_err(|problem| {
            ConfigError::global(
                format!("-c {problem}"),
                "write it as -c key=value, such as -c tui.bash_verbosity=output",
            )
        })?;
        Ok(Self {
            key,
            value: keys::parse_value(value),
        })
    }
}

/// What every error and origin names the `-c` layer by.
pub(crate) const OVERRIDE_SOURCE: &str = "-c";

/// Read a key as a person types it: `tui.bash_verbosity`, with a segment that
/// holds a dot quoted (`models."gpt-4.1"`) or bracketed (`models[gpt-4.1]`).
pub fn parse_key(text: &str) -> Result<Vec<String>, ConfigError> {
    keys::parse(text).map_err(|problem| {
        ConfigError::global(
            problem,
            "write a key as dot-separated names, quoting a name that holds a dot: \
             providers.openai.models.\"gpt-4.1\".context_window",
        )
    })
}

impl Sources {
    /// Sources with no user layer and an empty environment, for tests.
    pub fn new(cwd: impl Into<PathBuf>) -> Self {
        Self {
            user_config: None,
            cwd: cwd.into(),
            env: BTreeMap::new(),
            project_config: ProjectConfigPolicy::RequireTrust,
            overrides: Vec::new(),
            run_trust: None,
            given_servers: GivenServers::default(),
            browser: BrowserLink::default(),
            held: None,
            walk: ProjectWalk::default(),
            start: Start::default(),
            plugins_check: None,
            instead: None,
            simple: false,
        }
    }

    /// Read the real environment and working directory.
    ///
    /// The command line's `-c` overrides are not part of the process: whoever
    /// parsed them adds them with [`Sources::with_overrides`].
    pub fn from_process() -> Result<Self, ConfigError> {
        let cwd = std::env::current_dir().map_err(|error| {
            ConfigError::global(
                format!("could not read the working directory: {error}"),
                "run servo from a directory that exists",
            )
        })?;
        Ok(Self::from_process_in(cwd))
    }

    /// Read the real environment, for a process that works in `cwd`.
    #[must_use]
    pub fn from_process_in(cwd: PathBuf) -> Self {
        let env: BTreeMap<String, String> = crate::env::vars().collect();
        Self {
            user_config: files::user_config_path(&env),
            cwd,
            env,
            project_config: ProjectConfigPolicy::RequireTrust,
            overrides: Vec::new(),
            run_trust: None,
            given_servers: GivenServers::default(),
            browser: BrowserLink::default(),
            held: None,
            walk: ProjectWalk::default(),
            start: Start::default(),
            plugins_check: None,
            instead: None,
            simple: false,
        }
    }

    /// Where sessions live: `SERVO_HOME`, else `~/.servo`.
    ///
    /// `None` means neither variable is set, which is a machine with no home
    /// directory: there is nowhere to store a session and nothing to resume.
    #[must_use]
    pub fn servo_home(&self) -> Option<PathBuf> {
        files::servo_home(&self.env)
    }

    /// The files that make up the user's own config, whether or not they exist, lowest
    /// first: the one tools share, which Servo never writes, then `user_config`.
    #[must_use]
    pub fn user_files(&self) -> Vec<PathBuf> {
        let shared = files::shared_config_path(&self.env)
            .filter(|shared| Some(shared) != self.user_config.as_ref());
        shared.into_iter().chain(self.user_config.clone()).collect()
    }

    /// Use `path` as the user layer.
    pub fn with_user_config(mut self, path: impl Into<PathBuf>) -> Self {
        self.user_config = Some(path.into());
        self
    }

    /// Add one environment variable.
    pub fn with_env(mut self, name: &str, value: &str) -> Self {
        self.env.insert(name.to_owned(), value.to_owned());
        self
    }

    /// Ask `check` whether this build's plugins take what is set under `experimental`.
    /// Without it only core's own checks decide, and a plugin can still refuse a setting.
    #[must_use]
    pub fn with_plugins_check(mut self, check: PluginsCheck) -> Self {
        self.plugins_check = Some(check);
        self
    }

    /// Choose how untrusted trust-gated project config is treated.
    pub fn with_project_config(mut self, policy: ProjectConfigPolicy) -> Self {
        self.project_config = policy;
        self
    }

    /// Add one `-c` override after the ones already given.
    pub fn with_override(mut self, item: Override) -> Self {
        self.overrides.push(item);
        self
    }

    /// Add `-c` overrides after the ones already given, in their order.
    #[must_use]
    pub fn with_overrides(mut self, items: &[Override]) -> Self {
        self.overrides.extend_from_slice(items);
        self
    }

    /// Look for the project's trust files where `walk` found them rather than walk it again.
    ///
    /// Of the files added since, only those are noticed that a start opens without being told
    /// where: config down to its directory, and what is below a dot name of the root. Config
    /// that has a plugin look elsewhere needs a walk of its own.
    pub fn with_walk(mut self, walk: ProjectWalk) -> Self {
        self.walk = walk;
        self
    }

    /// What the review these sources hold was made of, for [`with_walk`](Self::with_walk) in
    /// another process.
    #[must_use]
    pub fn walk(&self) -> ProjectWalk {
        let Some(held) = &self.held else {
            return ProjectWalk::default();
        };
        match &held.outcome {
            Ok(review) => ProjectWalk::from(&**review).kept(held.is_kept),
            // The project was walked, and it was the store that could not be read.
            Err(error) if error.project().is_some() => ProjectWalk::default(),
            Err(error) => ProjectWalk::refused(&held.root, error.clone()),
        }
    }

    /// Read these for the first session of a terminal or for one that an app opens, which may
    /// look for the project's trust files where an earlier start found them ([ADR-0134]). The
    /// review a read leaves held can then have a [`PendingSearch`], which is to be finished once
    /// the session is ready.
    ///
    /// It counts for one review, and not when a config has a plugin look in directories of the
    /// project that it does not look in by default.
    ///
    /// [ADR-0134]: https://github.com/brandonburrus/servo/blob/main/spec/adr/0134-a-start-checks-the-files-it-knows-first.md
    #[must_use]
    pub fn of_a_start(mut self) -> Self {
        self.start = Start::FromKnown;
        self
    }

    /// The same, with nothing taken from an earlier start: what a person answered to the
    /// trust question is about the whole project as it is.
    #[must_use]
    pub fn searched_in_full(mut self) -> Self {
        if self.start == Start::FromKnown {
            self.start = Start::InFull;
        }
        self
    }

    /// The search of the whole project that the held review still needs, or that is to find
    /// its files for the next start.
    #[must_use]
    pub fn pending_search(&self) -> Option<PendingSearch> {
        self.held.as_ref()?.search.clone()
    }

    /// Say that these are read for a `--simple` start.
    #[must_use]
    pub fn with_simple(mut self, simple: bool) -> Self {
        self.simple = simple;
        self
    }

    /// Whether these are read for a `--simple` start.
    #[must_use]
    pub fn simple(&self) -> bool {
        self.simple
    }

    /// Trust what `trust` covers for the run these are read in.
    #[must_use]
    pub fn with_run_trust(mut self, trust: Option<RunTrust>) -> Self {
        self.run_trust = trust;
        self.held = None;
        self
    }

    /// Whether `cwd` is the folder of a chat, where no project is and nothing is read from.
    #[must_use]
    pub fn in_chats(&self) -> bool {
        let home = self.servo_home();
        home.is_some_and(|home| is_in_chats(&home, &self.cwd))
    }

    #[must_use]
    pub fn with_given_servers(mut self, given: GivenServers) -> Self {
        self.given_servers = given;
        self
    }

    #[must_use]
    pub fn with_browser(mut self, browser: BrowserLink) -> Self {
        self.browser = browser;
        self
    }

    /// The project files a read of these looks at, in merge order.
    pub(super) fn project_files(&self) -> Vec<PathBuf> {
        if self.in_chats() {
            return Vec::new();
        }
        match self.project_config {
            ProjectConfigPolicy::UserOnly => Vec::new(),
            ProjectConfigPolicy::RequireTrust
            | ProjectConfigPolicy::SkipUntrusted
            | ProjectConfigPolicy::IgnoreUntrusted => {
                let mut files = files::project_files(&self.cwd);
                // One that is about to be made is the root's, which comes first.
                if let Some((instead, _)) = &self.instead
                    && !files.contains(instead)
                {
                    files.insert(0, instead.clone());
                }
                files
            }
        }
    }

    /// What the trust store says of the project `cwd` is in: the review these sources
    /// hold, or else one made now.
    ///
    /// [`LoadedConfig::read_reviewed`] and [`diagnose()`] leave one held, so everything
    /// decided from the sources after it comes from one walk of the project. Keep such
    /// sources for a single start, reload, or command: a later decision has to see the
    /// project as it then is. A review that failed is held as the failure it is, and
    /// refuses each time it is asked for.
    ///
    /// [`LoadedConfig::read`] of sources that hold one trusts the project as it was before
    /// that read. Where what it says will be acted on, use [`LoadedConfig::read_reviewed`].
    ///
    /// `cwd` and `env` can be changed after a review was held, so a held one answers only
    /// for the root and the store it was made from. Under
    /// [`ProjectConfigPolicy::UserOnly`] this refuses, held or not.
    pub fn review(&self) -> Result<Arc<TrustReview>, TrustError> {
        self.current()?.outcome.clone()
    }

    /// Hold a [`review`](Self::review) from here on. Only what reads the config may, once
    /// it has read the files: a review held before that would answer for a file written
    /// after it, so holding one is not public.
    pub(super) fn hold_review(&mut self) {
        let held = match std::mem::take(&mut self.start) {
            start if start != Start::Not && self.held.is_none() => self.of_known_files(start),
            _ => None,
        };
        // A directory that is gone has no project to hold anything about.
        self.held = held.or_else(|| self.current().ok());
    }

    /// The review of a start: of the files an earlier one found if it kept any, or else of the
    /// whole project, noting what is left to search. `None` leaves it to
    /// [`Self::current`], which says what is wrong.
    fn of_known_files(&self, start: Start) -> Option<Arc<Held>> {
        if self.project_config == ProjectConfigPolicy::UserOnly || self.in_chats() {
            return None;
        }
        let root = ProjectRoot::resolve(&self.cwd).ok()?;
        let store = TrustStore::for_env(&self.env).ok()?;
        let known = KnownFiles::beside(&store);
        if start == Start::FromKnown
            && let Some((walk, claim)) = known.claim(&root)
            && let Some(held) = self.of_kept(&root, &walk)
        {
            return Some(Arc::new(Held {
                search: Some(PendingSearch::of(store, root, claim)),
                ..held
            }));
        }
        let started = Instant::now();
        let mut held = self.of_walk(root.clone(), &ProjectWalk::default());
        let is_slow = started.elapsed() >= SLOW_SEARCH;
        match &held.outcome {
            Ok(review) if review.is_settled() => {
                if is_slow && start != Start::WithoutList {
                    held.search = Some(PendingSearch::anew(store, root, review.roots()));
                }
            }
            // The next start is to ask as well, whatever a list or a search under way says.
            _ => known.forget(&root),
        }
        Some(Arc::new(held))
    }

    /// The review of the project at `root` through `walk`, which an earlier start left. `None`
    /// unless it says that the project is trusted.
    fn of_kept(&self, root: &ProjectRoot, walk: &ProjectWalk) -> Option<Held> {
        let held = self.of_walk(root.clone(), walk);
        let is_settled = held
            .outcome
            .as_ref()
            .is_ok_and(|review| review.is_settled());
        is_settled.then_some(Held {
            is_kept: true,
            ..held
        })
    }

    /// The review of the project at `root` through `walk`.
    fn of_walk(&self, root: ProjectRoot, walk: &ProjectWalk) -> Held {
        let store = TrustStore::for_env(&self.env);
        match walk.content(root.clone(), &self.cwd) {
            Ok(content) => Held::of(store, content, walk, self.run_trust.as_ref()),
            Err(error) => Held {
                root,
                store: store_path(&store),
                outcome: Err(error),
                is_kept: false,
                search: None,
            },
        }
    }

    fn current(&self) -> Result<Arc<Held>, TrustError> {
        // Plugins are registered on what this answers, so a review would let a trusted
        // project's own content in beside a config that left the project out.
        if self.in_chats() {
            return Err(TrustError::new(
                "a chat has no project to trust",
                "make it a project first, or run this in the folder of one",
            ));
        }
        if self.project_config == ProjectConfigPolicy::UserOnly {
            return Err(TrustError::new(
                "the project's trust was not checked, because only the user's config was read",
                "this is a bug in servo",
            ));
        }
        let root = ProjectRoot::resolve(&self.cwd)?;
        let path = store_path(&TrustStore::for_env(&self.env));
        if let Some(held) = &self.held
            && held.root == root
            && held.store == path
        {
            return Ok(Arc::clone(held));
        }
        let held = match self.walk.is_kept() {
            true => self
                .of_kept(&root, &self.walk)
                .unwrap_or_else(|| self.of_walk(root, &ProjectWalk::default())),
            false => self.of_walk(root, &self.walk),
        };
        Ok(Arc::new(held))
    }
}

/// How a review came out, with what it is an answer about.
#[derive(Debug)]
pub(super) struct Held {
    root: ProjectRoot,
    /// `None` when the environment names no home, which fails every review.
    store: Option<PathBuf>,
    outcome: Result<Arc<TrustReview>, TrustError>,
    /// Whether it was made of the files an earlier start found.
    is_kept: bool,
    /// The search that is left to do for it.
    search: Option<PendingSearch>,
}

impl Held {
    fn of(
        store: Result<TrustStore, TrustError>,
        content: ProjectContent,
        walk: &ProjectWalk,
        run: Option<&RunTrust>,
    ) -> Self {
        let root = content.root().clone();
        Self {
            store: store_path(&store),
            outcome: store
                .and_then(|store| store.review_for(content, walk, run))
                .map(Arc::new)
                .map_err(|error| error.of_project(root.clone())),
            root,
            is_kept: false,
            search: None,
        }
    }
}

fn store_path(store: &Result<TrustStore, TrustError>) -> Option<PathBuf> {
    store.as_ref().ok().map(|store| store.path().to_path_buf())
}

/// A provider in use whose key is read from the secret store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredKey {
    /// The provider's configured name.
    pub provider: String,
    /// The logical name of the secret holding its key.
    pub secret: String,
}

/// What the settings select at run time, readable without a model or a
/// credential.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeSelection {
    pub(super) providers: BTreeMap<String, ProviderConfig>,
    pub(super) default_provider: Option<String>,
    /// The provider `SERVO_BASE_URL` and `SERVO_API_KEY_ENV` describe.
    pub(super) env_provider: Option<String>,
    /// The model a session starts on, when the config or environment names one.
    pub(super) default_model: Option<ResolvedModel>,
    /// The models the other roles and `model.backup` name.
    pub(super) role_models: Vec<ResolvedModel>,
    pub(super) env_provides: bool,
    /// Whether `SERVO_API_KEY_ENV` is set, to name the key of `env_provider`.
    pub(super) env_key: bool,
    /// The providers the summarizer and decision roles name.
    pub(super) role_providers: Vec<String>,
    pub(super) sandbox_mode: String,
}

impl RuntimeSelection {
    /// The provider api selected by `model`, or by the configured default when
    /// `model` is `None`. Returns `None` when the model does not resolve.
    #[must_use]
    pub fn provider_api(&self, model: Option<&str>) -> Option<String> {
        let model = self.resolved(model)?;
        // A resolved provider that no file defines is the environment's.
        Some(self.providers.get(&model.provider).map_or_else(
            || DEFAULT_API.to_owned(),
            |configured| configured.api_for(&model.id).to_owned(),
        ))
    }

    /// The model `model` names, or the configured default when it names none.
    fn resolved(&self, model: Option<&str>) -> Option<ResolvedModel> {
        match model.map(str::trim) {
            Some(spec) if !spec.is_empty() => {
                model::resolve(spec, &self.providers, self.env_provides, "model").ok()
            }
            _ => self.default_model.clone(),
        }
    }

    /// The provider `model` names, or the configured default's when it names none.
    fn provider_name(&self, model: Option<&str>) -> Option<String> {
        self.resolved(model).map(|model| model.provider)
    }

    /// Every model the config names, as `provider/model`: the default first, then the
    /// roles', then each provider's profiles. Nothing is asked of a provider.
    #[must_use]
    pub fn named_models(&self) -> Vec<String> {
        let selected = self.default_model.iter().chain(&self.role_models);
        let profiled = self.providers.iter().flat_map(|(provider, config)| {
            config
                .models
                .keys()
                .map(move |model| format!("{provider}/{model}"))
        });
        let mut named: Vec<String> = Vec::new();
        for model in selected
            .map(|model| format!("{}/{}", model.provider, model.id))
            .chain(profiled)
        {
            if !named.contains(&model) {
                named.push(model);
            }
        }
        named
    }

    /// What the config says of the provider called `name`.
    #[must_use]
    pub fn provider_config(&self, name: &str) -> Option<&ProviderConfig> {
        self.providers.get(name)
    }

    /// The provider `SERVO_BASE_URL` and `SERVO_API_KEY_ENV` describe.
    #[must_use]
    pub fn env_provider(&self) -> Option<&str> {
        self.env_provider.as_deref()
    }

    /// The model a session starts on, when the config or environment names one.
    #[must_use]
    pub fn default_model(&self) -> Option<&ResolvedModel> {
        self.default_model.as_ref()
    }

    /// Every provider the config names.
    pub fn named_providers(&self) -> impl Iterator<Item = &str> {
        self.providers.keys().map(String::as_str)
    }

    /// The reasoning levels declared for `model`, or for the configured default when
    /// it is `None`. Empty when the model does not resolve or declares none.
    #[must_use]
    pub fn efforts(&self, model: Option<&str>) -> Vec<ReasoningEffort> {
        let Some(resolved) = self.resolved(model) else {
            return Vec::new();
        };
        let Some(provider) = self.providers.get(&resolved.provider) else {
            return Vec::new();
        };
        provider
            .models
            .get(&resolved.id)
            .and_then(|profile| profile.capabilities.as_ref())
            .and_then(|capabilities| capabilities.reasoning.as_ref())
            .and_then(|reasoning| reasoning.efforts.clone())
            .or_else(|| {
                let reasoning = provider.capabilities.reasoning.as_ref()?;
                reasoning.efforts.clone()
            })
            .unwrap_or_default()
    }

    /// The provider api the configured default model selects.
    #[must_use]
    pub fn default_provider_api(&self) -> Option<String> {
        self.provider_api(None)
    }

    /// The first provider in use that reads its key from the secret store.
    ///
    /// In use means the one `model` selects, the configured default, and the
    /// summarizer and decision roles, whose keys are all resolved by a run.
    /// `SERVO_API_KEY_ENV` stands in for the key of the one provider it describes.
    #[must_use]
    pub fn stored_key(&self, model: Option<&str>) -> Option<StoredKey> {
        let selected = self.provider_name(model);
        let named_by_env = |name: &String| self.env_key && self.env_provider.as_ref() == Some(name);
        let overridable = selected
            .iter()
            .chain(&self.default_provider)
            .filter(|name| !named_by_env(name));
        // A role on the default provider is covered by the check above only
        // while that provider is the selected one.
        let default_selected = selected == self.default_provider;
        let roles = self
            .role_providers
            .iter()
            .filter(|role| !default_selected || Some(*role) != self.default_provider.as_ref());
        overridable.chain(roles).find_map(|name| {
            let secret = match self.providers.get(name) {
                Some(provider) => match provider.key_source(name) {
                    KeySource::Secret(secret) => Some(secret),
                    KeySource::Env(_) | KeySource::Unneeded => return None,
                },
                None if self.env_provides => None,
                None => return None,
            };
            Some(StoredKey {
                provider: name.clone(),
                secret: secret.unwrap_or_else(|| format!("provider/{name}")),
            })
        })
    }

    /// The configured `sandbox.mode` value.
    #[must_use]
    pub fn sandbox_mode(&self) -> &str {
        &self.sandbox_mode
    }

    /// Every configured provider's name and api, for validating the enabled
    /// plugins without resolving a model or reading credentials.
    pub fn configured_providers(&self) -> impl Iterator<Item = (&str, &str)> {
        self.providers.iter().flat_map(|(name, provider)| {
            provider.stated_apis().map(move |api| (name.as_str(), api))
        })
    }
}

/// The keys a rendered prompt depends on.
///
/// The prompt is the base contribution plus whatever the plugins contribute, so
/// the plugin table belongs here beside the budget: a surface that renders the
/// prompt without a model still has to load the same plugins a session would.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromptSetup {
    /// Core token budgets, including the system prompt warning limit.
    pub budgets: BudgetsConfig,
    /// What the prompt says last in place of the default line about how to write a reply.
    pub output_instructions: Option<String>,
    /// The top-level plugin/built-in settings, unvalidated: only the plugins know
    /// their keys.
    pub plugins: BTreeMap<String, Map<String, Value>>,
    /// Configured header values and environment credentials that must not reach
    /// an inspected prompt.
    pub sensitive_values: Vec<String>,
    /// User-only project-trust preferences.
    pub trust: TrustConfig,
    /// The provider and sandbox selections resolved without reading credentials.
    pub runtime: RuntimeSelection,
    /// The prices the config states and the models.dev cache fills in, the same
    /// table [`Config::price_table`] builds.
    pub pricing: PriceTable,
    /// The terminal surface settings, read from the same layers.
    pub tui: TuiConfig,
    /// What a `bash` call without a `timeout` gets, in seconds, which the tool states.
    pub default_timeout_s: u64,
}

/// The sandbox settings and plugin entries, read without resolving a model.
///
/// `servo sandbox status` answers on a machine with no endpoint configured, and
/// still reports the effective network policy and every plugin that could supply
/// an executor.
#[derive(Clone, Debug)]
pub struct SandboxSetup {
    /// The effective sandbox settings.
    pub sandbox: SandboxConfig,
    /// The top-level plugin/built-in settings, unvalidated by plugins.
    pub plugins: BTreeMap<String, Map<String, Value>>,
}
