//! Layered JSON configuration, and the model string resolved against it.
//!
//! Layers, lowest first: the user file, every project `.servo.json` from the
//! repository root down to the working directory, the `SERVO_*` overrides, the
//! `-c key=value` overrides, and the dedicated flags such as `-m`. Objects merge key by key; scalars and arrays replace. The
//! full rules are in `spec/tech/config.md`.
//!
//! Two decisions are load-bearing and worth stating here:
//!
//! - **A project file cannot choose where the key goes.** `providers.*.base_url`,
//!   `providers.*.api_key_env`, `providers.*.api_key_secret`, `providers.*.api`,
//!   `providers.*.headers`, `sandbox.*`,
//!   `plugin.*.disabled`, `bash.env_strip`, and `telemetry.*` come only from user
//!   config, environment, or flags. A cloned repository could otherwise redirect the
//!   API key, send a header of its choosing, or weaken the sandbox.
//! - **Nothing fails late.** Every check runs here, at startup, so a missing key or
//!   an unset variable never turns into a failure on the first request.

mod apply;
mod diagnose;
mod error;
mod extract;
mod files;
mod keys;
mod model;
mod models_dev;
mod schema;
mod theme;
mod write;

pub(crate) use extract::PLUGIN_LAYERS_KEY;
pub(crate) use schema::{CORE_ROOTS, is_reserved_root};

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde_json::{Map, Value};
use servo_agent_sdk::palette::Theme;
use servo_agent_sdk::{
    CacheRates, CommandLevel, EndpointSecrets, HostPort, NetworkMode, NetworkPolicy, PriceCatalog,
    PriceTable, Pricing, ReasoningEffort, SubmitWhileRunning, TranscriptVerbosity, redacted_url,
};

use crate::trust::{ProjectRoot, ProjectTrust, TrustError, TrustStore};
pub use files::ConfigEdit;
use files::Origins;
use servo_agent_sdk::{ApprovalPolicy, ConfigScope, SettingChange, SettingEdit, SettingEditReport};

pub use apply::applies;
pub use diagnose::{
    ConfigDiagnosis, ConfigDiagnosisSettings, ConfigLayerDiagnosis, ConfigLayerState,
    ProviderDiagnosis, RoleDiagnosis, diagnose,
};
pub use error::{ConfigError, ProjectTrustGate};
pub use keys::{display as key_text, parse_value};
pub use model::ResolvedModel;
pub use models_dev::{
    DEFAULT_URL as MODELS_DEV_URL, MAX_AGE as MODELS_DEV_MAX_AGE, ModelCatalog,
    URL_VARIABLE as MODELS_DEV_URL_VARIABLE, refresh as refresh_models_dev,
};
pub use schema::{KeyOwner, locate as locate_key};
pub use theme::{list_themes, load_theme};

/// The only encoder this build ships: the OpenAI-compatible Chat Completions
/// wire format (`spec/adr/0004-chat-completions-only-core.md`).
pub const DEFAULT_API: &str = "chat_completions";

/// The unconfined sandbox mode.
pub const DEFAULT_SANDBOX_MODE: &str = "none";

/// The sandbox mode used when the platform has a built-in confined executor.
pub const MACOS_SANDBOX_MODE: &str = "macos";

/// The sandbox mode a config that names none runs under:
/// `macos` on macOS, `none` elsewhere.
#[must_use]
pub fn default_sandbox_mode() -> &'static str {
    if cfg!(target_os = "macos") {
        MACOS_SANDBOX_MODE
    } else {
        DEFAULT_SANDBOX_MODE
    }
}

/// What a `model` string may name as its encoder.
pub const AVAILABLE_APIS: &[&str] = &[DEFAULT_API];

/// The headers the encoder sets for itself, so a configured header may not
/// replace them. A request carries exactly one auth scheme and one media type;
/// letting config choose either would be a silent duplicate, and framing headers
/// belong to the transport.
pub(crate) const RESERVED_HEADERS: &[&str] = &[
    "accept",
    "authorization",
    "connection",
    "content-length",
    "content-type",
    "host",
    "transfer-encoding",
];

/// Where to declare reasoning levels when a model's effort is unsupported.
pub const REASONING_CAPABILITIES_HINT: &str = "declare the accepted levels in providers.<name>.capabilities.reasoning.efforts, or \
     per model in providers.<name>.models.<id>.capabilities.reasoning.efforts";

/// Where to declare the kinds of input a model accepts.
pub const PARTS_CAPABILITIES_HINT: &str = "declare the accepted kinds in providers.<name>.capabilities.parts, or per model in \
     providers.<name>.models.<id>.capabilities.parts (any of: text, image, pdf)";

/// Reasoning capability declared for a provider or model.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReasoningCapabilities {
    /// The effort levels this provider or model accepts, in declared order.
    pub efforts: Vec<ReasoningEffort>,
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
}

impl Part {
    /// The tokens a config may use, in the order an error lists them.
    pub const TOKENS: [&'static str; 3] = ["text", "image", "pdf"];

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Image => "image",
            Self::Pdf => "pdf",
        }
    }

    #[must_use]
    pub fn parse(token: &str) -> Option<Self> {
        match token {
            "text" => Some(Self::Text),
            "image" => Some(Self::Image),
            "pdf" => Some(Self::Pdf),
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
}

/// Model capability declarations read by this build.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelCapabilities {
    /// Model-level reasoning capability, overriding the provider's when present.
    pub reasoning: Option<ReasoningCapabilities>,
    /// The kinds of input this model accepts, overriding the provider's when
    /// present.
    pub parts: Option<BTreeSet<Part>>,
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
}

/// What the config says about one resolved model: its reasoning levels, its
/// context window, how its prompt cache is fed, and the kinds of input it accepts.
///
/// All of it is read once per resolution and travels together everywhere a model
/// is resolved (start, switch, reload, child), which is why the window, the cache
/// mode, and the parts ride here rather than in a second profile type.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReasoningProfile {
    /// Levels the model accepts, in declared order.
    pub supported: Vec<ReasoningEffort>,
    /// Configured default for the model, if any.
    pub default: Option<ReasoningEffort>,
    /// The model's context window in tokens, when the config states it. There
    /// is no built-in guess: an unstated window is unknown.
    pub context_window: Option<u64>,
    /// How the model's prompt cache is fed: the model's own setting, else its
    /// endpoint's, else [`CacheMode::Prefix`].
    pub caching: CacheMode,
    /// The kinds of input the model accepts, when the config declares them.
    /// Undeclared is `None`, not empty: an endpoint is never assumed to refuse
    /// what nobody said it refuses.
    pub parts: Option<BTreeSet<Part>>,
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

    /// Why a kind of input the model is declared not to take is refused.
    #[must_use]
    pub fn part_refusal(&self, provider: &str, model: &str, part: Part) -> String {
        format!(
            "provider `{provider}` model `{model}` is declared not to accept {} input; \
             {PARTS_CAPABILITIES_HINT}",
            part.as_str()
        )
    }

    /// Whether `effort` is among the declared levels.
    #[must_use]
    pub fn supports(&self, effort: &ReasoningEffort) -> bool {
        self.supported.contains(effort)
    }

    /// Why an effort the model does not declare is refused.
    #[must_use]
    pub fn refusal(&self, provider: &str, model: &str, effort: &ReasoningEffort) -> String {
        if self.supported.is_empty() {
            format!(
                "provider `{provider}` model `{model}` declares no reasoning levels, so \
                 `{effort}` cannot be selected; {REASONING_CAPABILITIES_HINT}"
            )
        } else {
            let supported: Vec<&str> = self.supported.iter().map(ReasoningEffort::as_str).collect();
            format!(
                "provider `{provider}` model `{model}` does not support reasoning effort \
                 `{effort}`; supported: {}",
                supported.join(", ")
            )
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
    /// The encoder that speaks this endpoint's dialect.
    pub api: String,
    /// Where requests go, without the trailing path a client adds.
    pub base_url: Option<String>,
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
}

// A header value, a body value, or a base URL may carry a session token, so the
// derived `Debug` would put it back in a dump of the config that `api_key_env`
// deliberately avoids.
impl fmt::Debug for ProviderConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProviderConfig")
            .field("api", &self.api)
            .field("base_url", &self.base_url.as_deref().map(redacted_url))
            .field("api_key_env", &self.api_key_env)
            .field("api_key_secret", &self.api_key_secret)
            .field("extra_body", &self.extra_body.keys().collect::<Vec<_>>())
            .field("headers", &self.headers.keys().collect::<Vec<_>>())
            .field("capabilities", &self.capabilities)
            .field("pricing", &self.pricing)
            .field("cache_rates", &self.cache_rates)
            .field("models", &self.models)
            .field("caching", &self.caching)
            .finish()
    }
}

impl Default for ProviderConfig {
    fn default() -> Self {
        Self {
            api: DEFAULT_API.to_owned(),
            base_url: None,
            api_key_env: None,
            api_key_secret: None,
            extra_body: Map::new(),
            headers: BTreeMap::new(),
            capabilities: ProviderCapabilities::default(),
            pricing: None,
            cache_rates: CacheRates::default(),
            models: BTreeMap::new(),
            caching: None,
        }
    }
}

/// Where a provider's key comes from.
#[derive(Clone, PartialEq, Eq)]
pub enum KeySource {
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
            Self::Secret(_) => None,
        }
    }

    /// The logical secret name, when this source is one.
    #[must_use]
    pub fn secret_name(&self) -> Option<&str> {
        match self {
            Self::Secret(name) => Some(name),
            Self::Env(_) => None,
        }
    }
}

impl fmt::Debug for KeySource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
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
            network: NetworkPolicy::default(),
            read_deny: servo_agent_sdk::default_read_deny(),
            env_allow: servo_agent_sdk::default_env_allow(),
        }
    }
}

/// How much of a command the terminal surface shows without being asked.
///
/// The one key core reads for a surface, and it reads it because the setting has
/// to reach both surfaces from one place: what `servo run` prints and what the
/// TUI draws are the same block at the same level.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TuiConfig {
    /// `description`, `command`, or `output`.
    pub bash_verbosity: CommandLevel,
    /// `full` or `condensed`.
    pub transcript_verbosity: TranscriptVerbosity,
    /// `steer` or `queue`. User-only: it decides what a typed line does to a turn
    /// that is running, which a repository has no business choosing.
    pub submit_while_running: SubmitWhileRunning,
    /// The theme every terminal surface draws with: `-c theme`, else
    /// `$SERVO_THEME`, else the `theme` key, else `dark`. User-only, because a
    /// theme file is read from the user's own directory by name.
    pub theme: Theme,
}

/// Timeouts and truncation for the `bash` tool.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BashConfig {
    /// Timeout when the model does not name one.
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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionConfig {
    /// Whether a new session is titled from its first message by the summarizer
    /// role. On unless `session.auto_title` says otherwise.
    pub auto_title: bool,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self { auto_title: true }
    }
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

/// User-only project-trust preferences.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TrustConfig {
    /// What the TUI does when the user declines to trust a project.
    pub deny_behavior: TrustDenyBehavior,
}

/// User-only approval preferences.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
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
}

/// How a load treats trust-gated project config for an untrusted root.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProjectConfigPolicy {
    /// Refuse with a typed trust error.
    #[default]
    RequireTrust,
    /// Skip the gated keys and report them as a notice.
    SkipUntrusted,
    /// Skip every project layer for an untrusted root and report its keys.
    IgnoreUntrusted,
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
    /// The context windows and prices the models.dev cache knows, read from the
    /// servo home. They only fill in what the config leaves unset: a model whose
    /// `context_window` it does not state, and one it states no `pricing` for.
    pub catalog: ModelCatalog,
    /// User-only answers for sessions with nobody to ask.
    pub permissions: PermissionsConfig,
    /// The key paths a `-c` override set, which the `SERVO_*` variables yield to.
    pub overridden: BTreeSet<Vec<String>>,
    /// The variable `SERVO_API_KEY_ENV` names, kept even when a `-c` of the key
    /// source made the endpoint ignore it: it still holds a key, and commands
    /// must not see it.
    pub key_env_named: Option<String>,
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

    /// Whether the config itself states a price for `model`, its own or its
    /// provider's, leaving out what the models.dev cache would fill in. A stated
    /// price replaces the cache's whole, so a model with one never needs it.
    #[must_use]
    pub fn configured_pricing(&self, model: &ResolvedModel) -> bool {
        self.providers.get(&model.provider).is_some_and(|provider| {
            provider.pricing.is_some()
                || provider
                    .models
                    .get(&model.id)
                    .is_some_and(|profile| profile.pricing.is_some())
        })
    }

    /// What every model costs: the prices and cache rates the config states, and
    /// the models.dev cache's for a model the config does not price, for plugins
    /// to cost a session by.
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
        };
        format!("{}/{}", model.provider, model.id)
    }

    /// Resolve a model named after the session started, e.g. by `/model` or
    /// `set_model`.
    ///
    /// `env` is the environment the key is read from and the second place a
    /// provider can be defined. A switch is checked now rather than at startup
    /// because the endpoint it lands on is not the one the process began with: its
    /// key has to be set, or the first request of the next turn fails instead of
    /// the switch.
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
        let endpoint =
            extract::endpoint_for(&model.provider, &mut providers, env, true, &self.overridden)?;
        Ok((model, endpoint))
    }

    /// The model a role resolved to and the endpoint it is served from.
    ///
    /// A role that lands on the provider the session's own model uses is served
    /// from the same endpoint, overrides included. One on another provider keeps
    /// its provider's endpoint and key source: `SERVO_BASE_URL` and
    /// `SERVO_API_KEY_ENV` describe the default role, and sending another
    /// provider's request to that address with that key would be a leak.
    pub fn resolve_role(
        &self,
        role: servo_agent_sdk::ModelRole,
        env: &BTreeMap<String, String>,
    ) -> Result<(ResolvedModel, Endpoint), ConfigError> {
        let model = match role {
            servo_agent_sdk::ModelRole::Default => &self.model_roles.default,
            servo_agent_sdk::ModelRole::Summarizer => &self.model_roles.summarizer,
        }
        .clone();
        let overrides = model.provider == self.model.provider;
        let mut providers = self.providers.clone();
        let endpoint = extract::endpoint_for(
            &model.provider,
            &mut providers,
            env,
            overrides,
            &self.overridden,
        )?;
        Ok((model, endpoint))
    }

    /// Resolve another role's provider endpoint without applying the
    /// default-only `SERVO_BASE_URL` and `SERVO_API_KEY_ENV` overrides.
    pub fn endpoint_for_role(
        &self,
        role: &ResolvedModel,
        env: &BTreeMap<String, String>,
    ) -> Result<Endpoint, ConfigError> {
        let mut providers = self.providers.clone();
        extract::endpoint_for(&role.provider, &mut providers, env, false, &self.overridden)
    }

    /// The effective reasoning capability and default for `model`.
    #[must_use]
    pub fn reasoning_profile(&self, model: &ResolvedModel) -> ReasoningProfile {
        let cataloged = || self.catalog.context_window(&model.provider, &model.id);
        let Some(provider) = self.providers.get(&model.provider) else {
            return ReasoningProfile {
                context_window: cataloged(),
                ..ReasoningProfile::default()
            };
        };
        let profile = provider.models.get(&model.id);
        let supported = profile
            .and_then(|profile| profile.capabilities.as_ref())
            .and_then(|capabilities| capabilities.reasoning.as_ref())
            .or(provider.capabilities.reasoning.as_ref())
            .map(|reasoning| reasoning.efforts.clone())
            .unwrap_or_default();
        let default = profile.and_then(|profile| profile.default_reasoning_effort.clone());
        // The config states the window; the cache only fills a gap it leaves.
        let context_window = profile
            .and_then(|profile| profile.context_window)
            .or_else(cataloged);
        let caching = profile
            .and_then(|profile| profile.caching)
            .or(provider.caching)
            .unwrap_or_default();
        let parts = profile
            .and_then(|profile| profile.capabilities.as_ref())
            .and_then(|capabilities| capabilities.parts.clone())
            .or_else(|| provider.capabilities.parts.clone());
        ReasoningProfile {
            supported,
            default,
            context_window,
            caching,
            parts,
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
        for value in self.endpoint.headers.values() {
            push(&mut values, value);
        }
        let endpoint_secrets = EndpointSecrets::derive(
            Some(&self.endpoint.base_url),
            None,
            self.endpoint.headers.values().map(String::as_str),
            &self.endpoint.extra_body,
        );
        for value in endpoint_secrets.values() {
            push(&mut values, value);
        }
        for provider in self.providers.values() {
            if let Some(base_url) = &provider.base_url {
                push(&mut values, base_url);
            }
            for value in provider.headers.values() {
                push(&mut values, value);
            }
            let secrets = EndpointSecrets::derive(
                provider.base_url.as_deref(),
                None,
                provider.headers.values().map(String::as_str),
                &provider.extra_body,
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
        for value in self.endpoint.headers.values() {
            push(&mut values, value);
        }
        let endpoint_secrets = EndpointSecrets::derive(
            Some(&self.endpoint.base_url),
            None,
            self.endpoint.headers.values().map(String::as_str),
            &self.endpoint.extra_body,
        );
        for value in endpoint_secrets.values() {
            push(&mut values, value);
        }
        for provider in self.providers.values() {
            for value in provider.headers.values() {
                push(&mut values, value);
            }
            let secrets = EndpointSecrets::derive(
                provider.base_url.as_deref(),
                None,
                provider.headers.values().map(String::as_str),
                &provider.extra_body,
            );
            for value in secrets.values() {
                push(&mut values, value);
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
    /// The environment, both for the `SERVO_*` overrides and to check that the
    /// variable named by `api_key_env` is set.
    pub env: BTreeMap<String, String>,
    /// How to treat trust-gated project config for an untrusted root.
    pub project_config: ProjectConfigPolicy,
    /// The `-c key=value` overrides, applied above the environment and below the
    /// dedicated flags, in the order given.
    pub overrides: Vec<Override>,
}

/// One `-c key=value` from the command line: a value for this invocation only.
///
/// It is the person's own command line, so it may set any key user config may,
/// including the ones a project file may not.
#[derive(Clone, Debug, PartialEq)]
pub struct Override {
    /// The key path, as [`parse_key`] reads it.
    pub key: Vec<String>,
    /// The value, as [`parse_value`] reads it.
    pub value: Value,
}

impl Override {
    /// Read one `key=value`.
    pub fn parse(text: &str) -> Result<Self, ConfigError> {
        let (key, value) = keys::split_assignment(text).map_err(|problem| {
            ConfigError::global(
                format!("-c {problem}"),
                "write it as `-c key=value`, such as `-c tui.bash_verbosity=output`",
            )
        })?;
        Ok(Self {
            key,
            value: keys::parse_value(value),
        })
    }
}

/// What every error and origin names the `-c` layer by.
pub(super) const OVERRIDE_SOURCE: &str = "-c";

/// This process's `-c` overrides, set once by the command line.
///
/// A process-wide value because `-c` is one per invocation by definition: every
/// [`Sources::from_process`] reads it (the surface, the run, a child session
/// started in-process, a `/reload`) without threading it through each caller,
/// and a command the session spawns is another process, so it never inherits it.
/// Tests build their sources with [`Sources::with_override`] instead.
static PROCESS_OVERRIDES: OnceLock<Vec<Override>> = OnceLock::new();

/// Record this process's `-c` overrides. Only the first call has an effect.
pub fn set_process_overrides(overrides: Vec<Override>) {
    let _ = PROCESS_OVERRIDES.set(overrides);
}

/// Read a key as a person types it: `tui.bash_verbosity`, with a segment that
/// holds a dot quoted (`models."gpt-4.1"`) or bracketed (`models[gpt-4.1]`).
pub fn parse_key(text: &str) -> Result<Vec<String>, ConfigError> {
    keys::parse(text).map_err(|problem| {
        ConfigError::global(
            problem,
            "write a key as dot-separated names, quoting a name that holds a dot: \
             `providers.openai.models.\"gpt-4.1\".context_window`",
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
        }
    }

    /// Read the real environment and working directory.
    pub fn from_process() -> Result<Self, ConfigError> {
        let env: BTreeMap<String, String> = crate::env::vars().collect();
        let cwd = std::env::current_dir().map_err(|error| {
            ConfigError::global(
                format!("could not read the working directory: {error}"),
                "run servo from a directory that exists",
            )
        })?;
        Ok(Self {
            user_config: files::user_config_path(&env),
            cwd,
            env,
            project_config: ProjectConfigPolicy::RequireTrust,
            overrides: PROCESS_OVERRIDES.get().cloned().unwrap_or_default(),
        })
    }

    /// Where sessions live: `SERVO_HOME`, else `~/.servo`.
    ///
    /// `None` means neither variable is set, which is a machine with no home
    /// directory: there is nowhere to store a session and nothing to resume.
    #[must_use]
    pub fn servo_home(&self) -> Option<PathBuf> {
        files::servo_home(&self.env)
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
}

/// The user config file as it stands, for reading and editing it as a whole.
#[derive(Clone, Debug, PartialEq)]
pub struct UserConfig {
    /// Where it is.
    pub path: PathBuf,
    /// The text it holds, or `None` when there is no file.
    pub text: Option<String>,
    /// What the text parses to; an empty object when there is no file.
    pub settings: Value,
}

impl UserConfig {
    /// The value the file sets at `key`, if it sets one.
    #[must_use]
    pub fn get(&self, key: &[String]) -> Option<&Value> {
        key.iter()
            .try_fold(&self.settings, |value, segment| value.get(segment))
    }

    /// Every leaf the file sets, in key order. An empty object is a leaf, so a
    /// block the person left empty is still listed.
    #[must_use]
    pub fn entries(&self) -> Vec<(Vec<String>, Value)> {
        let mut entries = Vec::new();
        collect_leaves(&self.settings, &mut Vec::new(), &mut entries);
        entries
    }
}

fn collect_leaves(value: &Value, path: &mut Vec<String>, out: &mut Vec<(Vec<String>, Value)>) {
    match value {
        Value::Object(map) if !map.is_empty() => {
            for (key, child) in map {
                path.push(key.clone());
                collect_leaves(child, path, out);
                path.pop();
            }
        }
        _ if !path.is_empty() => out.push((path.clone(), value.clone())),
        _ => {}
    }
}

/// The leaf keys whose value differs between two versions of a settings file,
/// in key order: what an edit of the whole file changed.
#[must_use]
pub fn changed_keys(before: &Value, after: &Value) -> Vec<Vec<String>> {
    let leaves = |value: &Value| {
        let mut entries = Vec::new();
        collect_leaves(value, &mut Vec::new(), &mut entries);
        entries.into_iter().collect::<BTreeMap<_, _>>()
    };
    let (before, after) = (leaves(before), leaves(after));
    let keys: BTreeSet<&Vec<String>> = before.keys().chain(after.keys()).collect();
    keys.into_iter()
        .filter(|key| before.get(*key) != after.get(*key))
        .cloned()
        .collect()
}

/// Read the user config file for `sources`.
pub fn read_user_config(sources: &Sources) -> Result<UserConfig, ConfigError> {
    let path = user_file(sources)?;
    let (text, settings) = write::read(path)?;
    Ok(UserConfig {
        path: path.to_path_buf(),
        text,
        settings,
    })
}

/// Set `key` to `value` in the user config, writing only when `check` accepts
/// the whole file the edit produces. Comments, trailing commas, key order, and
/// the file mode are kept; a missing file and its directories are created
/// privately (0600/0700).
pub fn set_user_key_if<E: From<ConfigError>>(
    sources: &Sources,
    key: &[String],
    value: &Value,
    check: impl FnOnce(&Value) -> Result<(), E>,
) -> Result<ConfigEdit, E> {
    write::edit_key_if(user_file(sources)?, key, Some(value), check)
}

/// Remove `key` from the user config, like [`set_user_key_if`]. The block it
/// was in stays, even when it is left empty.
pub fn unset_user_key_if<E: From<ConfigError>>(
    sources: &Sources,
    key: &[String],
    check: impl FnOnce(&Value) -> Result<(), E>,
) -> Result<ConfigEdit, E> {
    write::edit_key_if(user_file(sources)?, key, None, check)
}

/// Replace the whole user config with `text`, as long as the file still holds
/// `expected` (what an editor was started on; `None` for no file) and `check`
/// accepts what `text` parses to. `source` names `text` in a syntax error.
pub fn replace_user_config_if<E: From<ConfigError>>(
    sources: &Sources,
    expected: Option<&str>,
    text: &str,
    source: &Path,
    check: impl FnOnce(&Value) -> Result<(), E>,
) -> Result<ConfigEdit, E> {
    write::replace_if(user_file(sources)?, expected, text, source, check)
}

/// The `SERVO_*` variables that override a setting, which a check of a file on
/// its own leaves out: a bad variable is the environment's problem, and must not
/// stop the file from being written.
const ENV_OVERRIDES: &[&str] = &[
    "SERVO_MODEL",
    "SERVO_BASE_URL",
    "SERVO_API_KEY_ENV",
    "SERVO_LOG_LEVEL",
    "SERVO_THEME",
];

/// Validate `settings` as the whole user file at `source`, on its own.
///
/// It is checked as `load_prompt_config` checks a config, without resolving a
/// model or reading a key, and without the project files: a broken `.servo.json`
/// must not stop the person from fixing their own file. What it returns is what
/// the plugins are then checked against.
pub fn check_user_settings(
    sources: &Sources,
    source: &Path,
    settings: &Value,
) -> Result<PromptSetup, ConfigError> {
    schema::check_layer(settings, source, false)?;
    let mut origins = Origins::new();
    files::collect_origins(settings, &mut Vec::new(), source, &mut origins);
    let env: BTreeMap<String, String> = sources
        .env
        .iter()
        .filter(|(name, _)| !ENV_OVERRIDES.contains(&name.as_str()))
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    // The candidate file alone: no project layers, so its own block is the only layer.
    let only = [files::LayerSource {
        scope: ConfigScope::User,
        path: source.to_path_buf(),
        value: settings.clone(),
    }];
    prompt_setup(settings, &origins, &env, &only)
}

/// Whether the `-c` layer is what set `key`.
fn from_override(origins: &Origins, key: &[&str]) -> bool {
    let key: Vec<String> = key.iter().map(|segment| (*segment).to_owned()).collect();
    origins
        .get(&key)
        .is_some_and(|origin| origin.as_path() == Path::new(OVERRIDE_SOURCE))
}

/// Every key path the `-c` layer set.
fn overridden_keys(origins: &Origins) -> BTreeSet<Vec<String>> {
    origins
        .iter()
        .filter(|(_, origin)| origin.as_path() == Path::new(OVERRIDE_SOURCE))
        .map(|(key, _)| key.clone())
        .collect()
}

/// `SERVO_MODEL`, unless a `-c model.default` outranks it.
fn env_model<'a>(env: &'a BTreeMap<String, String>, origins: &Origins) -> Option<&'a String> {
    env.get("SERVO_MODEL")
        .filter(|_| !from_override(origins, &["model", "default"]))
}

/// The `-c` overrides as one layer, checked as user config is.
fn override_layer(overrides: &[Override]) -> Result<(Value, Origins), ConfigError> {
    let source = Path::new(OVERRIDE_SOURCE);
    let mut layer = Value::Object(Map::new());
    for item in overrides {
        insert_at(&mut layer, &item.key, item.value.clone());
    }
    schema::check_layer(&layer, source, false)?;
    let mut origins = Origins::new();
    files::collect_origins(&layer, &mut Vec::new(), source, &mut origins);
    Ok((layer, origins))
}

/// Put `value` at `key` inside the object `target`, replacing whatever stands in
/// the way: a later `-c a=1` after `-c a.b=2` means `a` is `1`.
fn insert_at(target: &mut Value, key: &[String], value: Value) {
    let Some((last, parents)) = key.split_last() else {
        return;
    };
    let mut at = target;
    for segment in parents {
        let Value::Object(map) = at else {
            return;
        };
        let entry = map
            .entry(segment.clone())
            .or_insert_with(|| Value::Object(Map::new()));
        if !entry.is_object() {
            *entry = Value::Object(Map::new());
        }
        at = entry;
    }
    if let Value::Object(map) = at {
        map.insert(last.clone(), value);
    }
}

/// Set or clear `<id>.disabled` in the user config file for `sources`.
///
/// Missing directories and files are created privately (0700/0600); existing
/// comments, formatting, and file modes are preserved.
pub fn set_plugin_disabled(
    sources: &Sources,
    id: &str,
    disabled: bool,
) -> Result<ConfigEdit, ConfigError> {
    files::set_plugin_disabled(user_file(sources)?, id, disabled)
}

/// [`set_plugin_disabled`], refusing when `check` does. `check` runs under the
/// lock the edit is made under.
pub(crate) fn set_plugin_disabled_if<E: From<ConfigError>>(
    sources: &Sources,
    id: &str,
    disabled: bool,
    check: impl FnOnce() -> Result<(), E>,
) -> Result<ConfigEdit, E> {
    files::set_plugin_disabled_if(user_file(sources)?, id, disabled, check)
}

/// Keys inside a plugin's block that a surface may not write: the host owns the
/// first two, and the others are reserved for the subprocess host.
const UNEDITABLE_PLUGIN_KEYS: &[&str] = &["disabled", "hook_timeout_s", "command", "args"];

/// Change one plugin's settings in the user config, or in the trusted project's.
///
/// `edit.path` is below the plugin's block. The write keeps the file's comments
/// and formatting, like [`set_plugin_disabled`]. A project edit needs a project
/// trust grant and a file the session's configuration reads: the project root's own
/// `.servo.json` when `edit.file` is absent, or one of the discovered files.
pub fn edit_plugin_setting(
    sources: &Sources,
    edit: &SettingEdit,
) -> Result<SettingEditReport, ConfigError> {
    let Some(first) = edit.path.first() else {
        return Err(ConfigError::global(
            "a setting edit names no key",
            "name the key below the plugin's block to change",
        ));
    };
    if UNEDITABLE_PLUGIN_KEYS.contains(&first.as_str()) {
        return Err(ConfigError::global(
            format!("`{}.{first}` cannot be changed this way", edit.plugin),
            "use `servo plugin enable|disable` for `disabled`; the other keys are the host's",
        ));
    }
    // A plugin's block is the only thing this writes. A core root named here would
    // put core settings into a file through the plugin door, and in a project file
    // leave one that the next load refuses.
    if !servo_agent_sdk::Manifest::is_valid_id(&edit.plugin)
        || schema::is_reserved_root(&edit.plugin)
    {
        return Err(ConfigError::global(
            format!(
                "`{}` is not a plugin whose settings can be edited",
                edit.plugin
            ),
            "name an installed plugin; core settings are changed in the config file directly",
        ));
    }
    let mut keys = vec![edit.plugin.clone()];
    keys.extend(edit.path.iter().cloned());
    let change = match &edit.change {
        SettingChange::Set(value) => files::Change::Set(value.clone()),
        SettingChange::Remove => files::Change::Remove,
    };
    let edited = match edit.scope {
        ConfigScope::User => {
            if edit.file.is_some() {
                return Err(ConfigError::global(
                    "a user setting edit names a file",
                    "leave the file out; the user config is the file",
                ));
            }
            files::edit_setting(user_file(sources)?, None, &keys, &change)?
        }
        ConfigScope::Project => {
            let store = TrustStore::for_env(&sources.env).map_err(trust_error)?;
            let trust = ProjectTrust::resolve(&sources.cwd, &store).map_err(trust_error)?;
            if !trust.is_trusted() {
                return Err(ConfigError::global(
                    format!(
                        "the project at {} is not trusted, so its config is not written",
                        trust.root().as_path().display()
                    ),
                    "run `servo trust grant` in the project first",
                ));
            }
            let discovered = files::project_files(&sources.cwd);
            let root_file = files::repository_root(&sources.cwd)
                .unwrap_or_else(|| sources.cwd.clone())
                .join(files::PROJECT_FILE);
            let file = match &edit.file {
                Some(file) if discovered.contains(file) || *file == root_file => file.clone(),
                Some(file) => {
                    return Err(ConfigError::global(
                        format!(
                            "{} is not a project file this session reads",
                            file.display()
                        ),
                        "name a `.servo.json` from the project root down to the working directory",
                    ));
                }
                None => root_file,
            };
            let lock_dir = store.path().parent().map(|home| home.join("locks"));
            files::edit_setting(&file, lock_dir.as_deref(), &keys, &change)?
        }
    };
    Ok(SettingEditReport {
        file: edited.path,
        changed: edited.changed,
    })
}

/// The user config file an edit for `sources` writes.
fn user_file(sources: &Sources) -> Result<&Path, ConfigError> {
    sources.user_config.as_deref().ok_or_else(|| {
        ConfigError::global(
            "there is no user config file to edit",
            "set SERVO_CONFIG or SERVO_HOME, or make sure HOME is set",
        )
    })
}

/// Load and validate the configuration for `sources`, with the `-m` value if given.
pub fn load(sources: &Sources, model_flag: Option<&str>) -> Result<Config, ConfigError> {
    load_with(sources, model_flag.map(|model| (model, "--model")))
}

/// [`load`], with the model's own label chosen by the caller.
///
/// A child session that names no model of its own uses its parent's, and an error
/// about it has to say where that came from rather than point at a `-m` the child
/// never got.
pub fn load_with(
    sources: &Sources,
    model_flag: Option<(&str, &str)>,
) -> Result<Config, ConfigError> {
    load_with_report(sources, model_flag).map(|(config, _)| config)
}

/// [`load_with`], also returning any trust-gated project config skipped under
/// [`ProjectConfigPolicy::SkipUntrusted`].
pub fn load_with_report(
    sources: &Sources,
    model_flag: Option<(&str, &str)>,
) -> Result<(Config, Vec<ProjectTrustGate>), ConfigError> {
    let layers = read_layers(sources)?;
    let (merged, origins) = (&layers.value, &layers.origins);
    let mut settings = extract::extract(merged, origins, &sources.env, &layers.sources)?;

    // `SERVO_BASE_URL` and `SERVO_API_KEY_ENV` can define an endpoint no file
    // mentions, so the resolver must not reject a provider name they supply.
    let env_provides = ["SERVO_BASE_URL", "SERVO_API_KEY_ENV"].iter().any(|name| {
        sources
            .env
            .get(*name)
            .is_some_and(|value| !value.is_empty())
    });

    // Precedence for the default role: user/project file, then SERVO_MODEL, then
    // the flag (or the inherited parent selector passed to load_with).
    let default = if let Some((value, source)) = model_flag {
        model::resolve(value, &settings.providers, env_provides, source)?
    } else if let Some(value) = env_model(&sources.env, origins) {
        model::resolve(value, &settings.providers, env_provides, "$SERVO_MODEL")
            .map_err(|error| error.with_source("$SERVO_MODEL"))?
    } else {
        let Some(value) = merged
            .get("model")
            .and_then(|model| model.get("default"))
            .and_then(Value::as_str)
        else {
            return Err(ConfigError::global(
                "model is not set",
                "set model.default in ~/.servo/config.json or a .servo.json, set $SERVO_MODEL, \
                 or pass -m <provider>/<model-id>",
            ));
        };
        resolve_file_role(
            "default",
            value,
            origins,
            &settings.providers,
            env_provides,
            None,
        )?
    };

    let summarizer_explicit = merged
        .get("model")
        .and_then(|model| model.get("summarizer"))
        .and_then(Value::as_str);
    let decision_explicit = merged
        .get("model")
        .and_then(|model| model.get("decision"))
        .and_then(Value::as_str);

    let summarizer = match summarizer_explicit {
        Some(value) => resolve_file_role(
            "summarizer",
            value,
            origins,
            &settings.providers,
            env_provides,
            Some(&default.provider),
        )?,
        None => default.clone(),
    };
    let decision = match decision_explicit {
        Some(value) => resolve_file_role(
            "decision",
            value,
            origins,
            &settings.providers,
            env_provides,
            Some(&default.provider),
        )?,
        None => default.clone(),
    };
    let roles = ModelRoles {
        default: default.clone(),
        summarizer,
        decision,
    };

    // Completeness and credential checks cover the default plus every role whose
    // provider was explicitly selected, deduplicated by provider.
    let mut checked = std::collections::BTreeSet::new();
    checked.insert(default.provider.clone());
    let overridden = overridden_keys(origins);
    let endpoint = extract::endpoint_for(
        &default.provider,
        &mut settings.providers,
        &sources.env,
        true,
        &overridden,
    )?;
    for (role_name, explicit, role) in [
        (
            "summarizer",
            summarizer_explicit.is_some(),
            &roles.summarizer,
        ),
        ("decision", decision_explicit.is_some(), &roles.decision),
    ] {
        if explicit && checked.insert(role.provider.clone()) {
            let origin = origins.get(&vec!["model".to_owned(), role_name.to_owned()]);
            extract::endpoint_for(
                &role.provider,
                &mut settings.providers,
                &sources.env,
                false,
                &overridden,
            )
            .map_err(|error| role_error(error, role_name, origin.map(PathBuf::as_path)))?;
        }
    }

    Ok((
        Config {
            model: default,
            model_roles: roles,
            endpoint,
            providers: settings.providers,
            sandbox: settings.sandbox,
            bash: settings.bash,
            budgets: settings.budgets,
            tui: settings.tui,
            plugins: settings.plugins,
            telemetry: settings.telemetry,
            logging: settings.logging,
            session: settings.session,
            trust: settings.trust,
            catalog: read_catalog(&sources.env),
            permissions: settings.permissions,
            overridden,
            key_env_named: sources
                .env
                .get("SERVO_API_KEY_ENV")
                .filter(|name| !name.is_empty())
                .cloned(),
        },
        layers.skipped,
    ))
}

/// Resolve a role value from config, attaching the file that supplied it.
///
/// An environment-only provider stands in only for the selected default; a
/// different role provider must be defined in config or supplied by an env key
/// variable that exists.
fn resolve_file_role(
    role: &str,
    value: &str,
    origins: &Origins,
    providers: &BTreeMap<String, ProviderConfig>,
    env_provides: bool,
    default_provider: Option<&str>,
) -> Result<ResolvedModel, ConfigError> {
    let path = vec!["model".to_owned(), role.to_owned()];
    let origin = origins.get(&path).cloned();
    let label = match &origin {
        Some(file) if role == "default" => file.display().to_string(),
        Some(file) => format!("{} (model.{role})", file.display()),
        None => format!("model.{role}"),
    };
    let resolve = |env_provides: bool| match role {
        "default" => model::resolve(value, providers, env_provides, &label),
        _ => model::resolve_role(value, providers, env_provides, &label),
    };
    let resolved = resolve(env_provides).map_err(|error| match &origin {
        Some(file) => ConfigError::file(file, error.problem(), error.hint()),
        None => error,
    })?;
    let env_accepts = match default_provider {
        None => env_provides,
        Some(default) => env_provides && resolved.provider == default,
    };
    if !providers.contains_key(&resolved.provider) && !env_accepts {
        let error = resolve(false).expect_err("undefined provider");
        return Err(match &origin {
            Some(file) => ConfigError::file(file, error.problem(), error.hint()),
            None => error,
        });
    }
    Ok(resolved)
}

/// Attach the role that selected a provider and the file that set the role to an
/// endpoint or credential error.
///
/// A credential error keeps its `$VAR` source, because that variable is what the
/// reader has to set, and names the role and file in the problem instead.
fn role_error(error: ConfigError, role: &str, origin: Option<&Path>) -> ConfigError {
    let role_key = format!("model.{role}");
    match (error.source(), origin) {
        (Some(source), Some(file)) => ConfigError::global(
            format!("{} ({role_key} in {})", error.problem(), file.display()),
            error.hint(),
        )
        .with_source(source),
        (Some(source), None) => {
            ConfigError::global(format!("{} ({role_key})", error.problem()), error.hint())
                .with_source(source)
        }
        (None, Some(file)) => ConfigError::file(
            file,
            format!("{role_key}: {}", error.problem()),
            error.hint(),
        ),
        (None, None) => {
            ConfigError::global(format!("{role_key}: {}", error.problem()), error.hint())
        }
    }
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
    providers: BTreeMap<String, ProviderConfig>,
    default_provider: Option<String>,
    env_provides: bool,
    /// Whether `SERVO_API_KEY_ENV` names the default provider's key.
    env_key: bool,
    /// The providers the summarizer and decision roles name.
    role_providers: Vec<String>,
    sandbox_mode: String,
}

impl RuntimeSelection {
    /// The provider api selected by `model`, or by the configured default when
    /// `model` is `None`. Returns `None` when the model does not resolve.
    #[must_use]
    pub fn provider_api(&self, model: Option<&str>) -> Option<String> {
        let provider = self.provider_name(model)?;
        // A resolved provider that no file defines is the environment's.
        Some(self.providers.get(&provider).map_or_else(
            || DEFAULT_API.to_owned(),
            |configured| configured.api.clone(),
        ))
    }

    /// The provider `model` names, or the configured default's when it names none.
    fn provider_name(&self, model: Option<&str>) -> Option<String> {
        match model.map(str::trim) {
            Some(spec) if !spec.is_empty() => {
                model::resolve(spec, &self.providers, self.env_provides, "model")
                    .ok()
                    .map(|resolved| resolved.provider)
            }
            _ => self.default_provider.clone(),
        }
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
    /// `SERVO_API_KEY_ENV` reaches the first two and never a separate role.
    #[must_use]
    pub fn stored_key(&self, model: Option<&str>) -> Option<StoredKey> {
        let selected = self.provider_name(model);
        let overridable = selected
            .iter()
            .chain(&self.default_provider)
            .filter(|_| !self.env_key);
        // A role on the default provider is covered by the check above only
        // while that provider is the selected one.
        let default_selected = selected == self.default_provider;
        let roles = self
            .role_providers
            .iter()
            .filter(|role| !default_selected || Some(*role) != self.default_provider.as_ref());
        overridable.chain(roles).find_map(|name| {
            let secret = match self.providers.get(name) {
                Some(provider) if provider.api_key_env.is_some() => return None,
                Some(provider) => provider.api_key_secret.clone(),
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
        self.providers
            .iter()
            .map(|(name, provider)| (name.as_str(), provider.api.as_str()))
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

/// Read and validate every setting needed to describe the sandbox, without a model.
pub fn load_sandbox_config(sources: &Sources) -> Result<SandboxSetup, ConfigError> {
    let layers = read_layers(sources)?;
    let settings = extract::extract(
        &layers.value,
        &layers.origins,
        &sources.env,
        &layers.sources,
    )?;
    Ok(SandboxSetup {
        sandbox: settings.sandbox,
        plugins: settings.plugins,
    })
}

/// Read and validate every non-model setting without resolving a model.
///
/// `servo session inspect --system-prompt` has to answer on a machine that has not been
/// pointed at an endpoint yet: the prompt is the same whichever model serves it,
/// and asking for its size should not cost an API key. Every other domain is still
/// validated, so a config that would fail a session fails inspection too.
pub fn load_prompt_config(sources: &Sources) -> Result<PromptSetup, ConfigError> {
    load_prompt_config_report(sources).map(|(setup, _)| setup)
}

/// Whether `cwd` sits inside a repository, identified by a `.git` entry at it
/// or an ancestor.
pub fn in_repository(cwd: &Path) -> bool {
    files::repository_root(cwd).is_some()
}

/// Every project `.servo.json` that applies to `cwd`, from the repository root
/// down to the working directory.
pub fn project_config_files(cwd: &Path) -> Vec<PathBuf> {
    files::project_files(cwd)
}

/// [`load_prompt_config`], also returning any skipped trust-gated project config.
pub fn load_prompt_config_report(
    sources: &Sources,
) -> Result<(PromptSetup, Vec<ProjectTrustGate>), ConfigError> {
    let layers = read_layers(sources)?;
    let setup = prompt_setup(
        &layers.value,
        &layers.origins,
        &sources.env,
        &layers.sources,
    )?;
    Ok((setup, layers.skipped))
}

/// Every price and cache rate the providers state, at the provider and at the
/// model, over the models.dev cache's prices for a model nothing states one for.
fn price_table(providers: &BTreeMap<String, ProviderConfig>, catalog: PriceCatalog) -> PriceTable {
    let mut table = PriceTable::new().with_catalog(catalog);
    for (name, provider) in providers {
        if let Some(pricing) = &provider.pricing {
            table = table.with_provider(name, pricing.clone());
        }
        if !provider.cache_rates.is_empty() {
            table = table.with_provider_cache(name, provider.cache_rates);
        }
        for (id, profile) in &provider.models {
            if let Some(pricing) = &profile.pricing {
                table = table.with_model(name, id, pricing.clone());
            }
            if !profile.cache_rates.is_empty() {
                table = table.with_model_cache(name, id, profile.cache_rates);
            }
        }
    }
    table
}

/// The models.dev cache under the servo home `env` names; none, or one that cannot
/// be read, is an empty catalog.
fn read_catalog(env: &BTreeMap<String, String>) -> ModelCatalog {
    files::servo_home(env)
        .map(|home| ModelCatalog::load(&ModelCatalog::cache_path(&home)))
        .unwrap_or_default()
}

/// The non-model settings of a merged config, validated.
fn prompt_setup(
    merged: &Value,
    origins: &Origins,
    env: &BTreeMap<String, String>,
    layer_sources: &[files::LayerSource],
) -> Result<PromptSetup, ConfigError> {
    let settings = extract::extract(merged, origins, env, layer_sources)?;
    let mut sensitive_values = Vec::new();
    let push = |values: &mut Vec<String>, value: &str| {
        if !value.is_empty() {
            values.push(value.to_owned());
        }
    };
    for provider in settings.providers.values() {
        for value in provider.headers.values() {
            push(&mut sensitive_values, value);
        }
        let secrets = EndpointSecrets::derive(
            provider.base_url.as_deref(),
            None,
            provider.headers.values().map(String::as_str),
            &provider.extra_body,
        );
        for value in secrets.values() {
            push(&mut sensitive_values, value);
        }
        if let Some(name) = &provider.api_key_env
            && let Some(value) = env.get(name)
        {
            push(&mut sensitive_values, value);
        }
    }
    if let Some(name) = env.get("SERVO_API_KEY_ENV")
        && let Some(value) = env.get(name)
    {
        push(&mut sensitive_values, value);
    }
    sensitive_values.sort();
    sensitive_values.dedup();
    let env_provides = ["SERVO_BASE_URL", "SERVO_API_KEY_ENV"]
        .iter()
        .any(|name| env.get(*name).is_some_and(|value| !value.is_empty()));
    let default_provider = if let Some(value) = env_model(env, origins) {
        model::resolve(value, &settings.providers, env_provides, "$SERVO_MODEL")
            .ok()
            .map(|resolved| resolved.provider)
    } else if let Some(value) = merged.pointer("/model/default").and_then(Value::as_str) {
        model::resolve(value, &settings.providers, env_provides, "model.default")
            .ok()
            .map(|resolved| resolved.provider)
    } else {
        None
    };
    let role_providers = ["/model/summarizer", "/model/decision"]
        .iter()
        .filter_map(|pointer| merged.pointer(pointer).and_then(Value::as_str))
        .filter_map(|spec| {
            model::resolve_role(spec, &settings.providers, env_provides, "model").ok()
        })
        .map(|resolved| resolved.provider)
        .collect();
    let env_key = env
        .get("SERVO_API_KEY_ENV")
        .is_some_and(|value| !value.is_empty());
    let pricing = price_table(&settings.providers, read_catalog(env).price_catalog());
    let runtime = RuntimeSelection {
        providers: settings.providers,
        default_provider,
        env_provides,
        env_key,
        role_providers,
        sandbox_mode: settings.sandbox.mode,
    };
    Ok(PromptSetup {
        budgets: settings.budgets,
        plugins: settings.plugins,
        sensitive_values,
        trust: settings.trust,
        runtime,
        pricing,
    })
}

/// Read the TUI settings after validating the rest of the config, without
/// resolving a model or endpoint.
pub fn load_tui_config(sources: &Sources) -> Result<TuiConfig, ConfigError> {
    let layers = read_layers(sources)?;
    Ok(extract::extract(
        &layers.value,
        &layers.origins,
        &sources.env,
        &layers.sources,
    )?
    .tui)
}

struct Layers {
    value: Value,
    origins: Origins,
    /// Each file that was merged, in merge order, for the plugins that need what
    /// one file said apart from the others.
    sources: Vec<files::LayerSource>,
    skipped: Vec<ProjectTrustGate>,
}

fn trust_error(error: TrustError) -> ConfigError {
    ConfigError::global(error.problem(), error.hint())
}

fn collect_leaf_keys(value: &Value, prefix: &str, keys: &mut Vec<String>) {
    match value {
        Value::Object(map) if !map.is_empty() => {
            for (name, child) in map {
                let path = if prefix.is_empty() {
                    name.clone()
                } else {
                    format!("{prefix}.{name}")
                };
                collect_leaf_keys(child, &path, keys);
            }
        }
        _ if !prefix.is_empty() => keys.push(prefix.to_owned()),
        _ => {}
    }
}

/// Read every layer, oldest first, merging values and tracking their sources.
///
/// Project plugin/built-in keys are gated by the trust store. Security-owned
/// keys and external plugin fields have already been refused by the schema, so
/// this layer only decides whether the remaining gated keys may load.
fn read_layers(sources: &Sources) -> Result<Layers, ConfigError> {
    let mut merged = Value::Object(Map::new());
    let mut origins = Origins::new();

    let mut merged_from = Vec::new();
    if let Some(path) = &sources.user_config
        && let Some((layer, layer_origins)) = files::read_layer(path, false)?
    {
        merged_from.push(files::LayerSource {
            scope: ConfigScope::User,
            path: path.clone(),
            value: layer.clone(),
        });
        files::merge_origins(&mut merged, layer, &mut origins, &layer_origins);
    }

    let mut project_layers = Vec::new();
    let mut gated_keys: Vec<String> = Vec::new();
    for path in files::project_files(&sources.cwd) {
        if let Some(layer) = files::read_project_layer(&path)? {
            for path in &layer.gated {
                let display = path.join(".");
                if !gated_keys.contains(&display) {
                    gated_keys.push(display);
                }
            }
            project_layers.push(layer);
        }
    }

    let mut skipped = Vec::new();
    let ignore_all = sources.project_config == ProjectConfigPolicy::IgnoreUntrusted;
    if !project_layers.is_empty() && (ignore_all || !gated_keys.is_empty()) {
        let root = ProjectRoot::resolve(&sources.cwd).map_err(trust_error)?;
        let store = TrustStore::for_env(&sources.env).map_err(trust_error)?;
        let trust = ProjectTrust::resolve(&sources.cwd, &store).map_err(trust_error)?;
        if trust.is_trusted() {
            for layer in &project_layers {
                schema::check_trusted_project(&layer.value, &layer.path, &layer.gated)?;
            }
        } else if ignore_all {
            let mut keys = Vec::new();
            for layer in &project_layers {
                collect_leaf_keys(&layer.value, "", &mut keys);
            }
            keys.sort();
            keys.dedup();
            project_layers.clear();
            skipped.push(ProjectTrustGate::new(root, keys));
        } else if sources.project_config == ProjectConfigPolicy::SkipUntrusted {
            for layer in &mut project_layers {
                files::strip_gated(layer);
            }
            skipped.push(ProjectTrustGate::new(root, gated_keys));
        } else {
            return Err(ConfigError::trust_required(ProjectTrustGate::new(
                root, gated_keys,
            )));
        }
    }

    for mut layer in project_layers {
        narrow_project_sandbox(&mut layer.value, &merged, &origins, &layer.path)?;
        narrow_project_bash(&mut layer.value, &merged, &layer.path)?;
        merged_from.push(files::LayerSource {
            scope: ConfigScope::Project,
            path: layer.path.clone(),
            value: layer.value.clone(),
        });
        files::merge_origins(&mut merged, layer.value, &mut origins, &layer.origins);
    }

    // `-c` is the person's own command line, above every file: it is not
    // narrowed as a project is, and it may set user-only keys.
    if !sources.overrides.is_empty() {
        let (layer, layer_origins) = override_layer(&sources.overrides)?;
        // Nearest of all, so a plugin that applies its own precedence between files
        // sees what the command line said as the last word.
        merged_from.push(files::LayerSource {
            scope: ConfigScope::User,
            path: PathBuf::from(OVERRIDE_SOURCE),
            value: layer.clone(),
        });
        files::merge_origins(&mut merged, layer, &mut origins, &layer_origins);
    }
    Ok(Layers {
        value: merged,
        origins,
        sources: merged_from,
        skipped,
    })
}

/// A project file may only lower the bash limits it shares with the user's
/// configuration and the defaults: a repository cannot give its agent more time or
/// a wider output window than the person allowed. `bash.env_strip` is refused
/// outright as user-only, and command-line overrides are applied after this check.
fn narrow_project_bash(layer: &mut Value, base: &Value, source: &Path) -> Result<(), ConfigError> {
    let Some(bash) = layer.get("bash").and_then(Value::as_object) else {
        return Ok(());
    };
    let defaults = BashConfig::default();
    let base_bash = base.get("bash");
    let limits = [
        ("default_timeout_s", defaults.default_timeout_s),
        ("max_timeout_s", defaults.max_timeout_s),
        ("inline_output_bytes", defaults.inline_output_bytes as u64),
        ("inline_output_lines", defaults.inline_output_lines as u64),
        ("max_output_bytes", defaults.max_output_bytes as u64),
    ];
    for (key, default) in limits {
        let Some(requested) = bash.get(key).and_then(Value::as_u64) else {
            continue;
        };
        let effective = base_bash
            .and_then(|block| block.get(key))
            .and_then(Value::as_u64)
            .unwrap_or(default);
        if requested > effective {
            return Err(ConfigError::file(
                source,
                format!(
                    "sets bash.{key} to {requested}, which raises the limit of {effective} already in effect"
                ),
                format!(
                    "remove bash.{key} from this project file, or set it in ~/.servo/config.json"
                ),
            ));
        }
    }
    Ok(())
}

/// Fold a project file's `sandbox` block into the effective one only where it
/// narrows it: a confined executor may replace `none`, the network mode may only
/// move toward `off`, an allow rule must sit inside a user allow rule, and a
/// project deny rule is added to the user's.
fn narrow_project_sandbox(
    layer: &mut Value,
    base: &Value,
    origins: &Origins,
    source: &Path,
) -> Result<(), ConfigError> {
    let Some(sandbox) = layer.get_mut("sandbox") else {
        return Ok(());
    };
    let Some(sandbox_map) = sandbox.as_object_mut() else {
        return Ok(());
    };
    let base = extract::extract_sandbox(base, origins)?;

    if let Some(mode) = sandbox_map.get("mode").and_then(Value::as_str)
        && mode != base.mode
    {
        if base.mode == DEFAULT_SANDBOX_MODE && mode != DEFAULT_SANDBOX_MODE {
            // Choosing containment where the user allowed none is narrower.
        } else if mode == DEFAULT_SANDBOX_MODE {
            return Err(ConfigError::file(
                source,
                format!(
                    "sets sandbox.mode from `{}` to `none`, which weakens the sandbox",
                    base.mode
                ),
                "remove sandbox.mode from this project file, or set it in ~/.servo/config.json",
            ));
        } else {
            return Err(ConfigError::file(
                source,
                format!(
                    "sets sandbox.mode to `{mode}`, which changes the user's confined executor `{}`",
                    base.mode
                ),
                "remove sandbox.mode from this project file, or set it in ~/.servo/config.json",
            ));
        }
    }

    if let Some(values) = sandbox_map.get("read_deny") {
        let mut combined = base.read_deny.clone();
        for value in parse_project_strings(values, source, "sandbox.read_deny")? {
            if !combined.contains(&value) {
                combined.push(value);
            }
        }
        sandbox_map.insert(
            "read_deny".to_owned(),
            Value::Array(combined.into_iter().map(Value::String).collect()),
        );
    }

    if let Some(values) = sandbox_map.get("env_allow") {
        for pattern in parse_project_strings(values, source, "sandbox.env_allow")? {
            let covered = if let Some(prefix) = pattern.strip_suffix('*') {
                base.env_allow.iter().any(|allowed| {
                    allowed
                        .strip_suffix('*')
                        .is_some_and(|allowed| prefix.starts_with(allowed))
                })
            } else {
                servo_agent_sdk::env_allowed(&pattern, &base.env_allow)
            };
            if !covered {
                return Err(ConfigError::file(
                    source,
                    format!(
                        "sets sandbox.env_allow to `{pattern}`, which is not inside the user allowlist"
                    ),
                    "remove it, or add it to sandbox.env_allow in ~/.servo/config.json",
                ));
            }
        }
    }

    let Some(network) = sandbox_map
        .get_mut("network")
        .and_then(Value::as_object_mut)
    else {
        return Ok(());
    };
    let requested = match network.get("mode").and_then(Value::as_str) {
        Some(text) => {
            let Some(mode) = NetworkMode::parse(text) else {
                return Err(ConfigError::file(
                    source,
                    format!("sandbox.network.mode is `{text}`, which is not a network mode"),
                    "use one of: off, allowlist, open",
                ));
            };
            Some((text.to_owned(), mode))
        }
        None => None,
    };
    if let Some((text, mode)) = &requested
        && network_rank(*mode) > network_rank(base.network.mode)
    {
        return Err(ConfigError::file(
            source,
            format!(
                "sets sandbox.network.mode to `{text}`, which is wider than `{}`",
                base.network.mode
            ),
            "remove sandbox.network.mode from this project file, or set it in ~/.servo/config.json",
        ));
    }

    if let Some(values) = network.get("allow") {
        let allow = parse_project_rules(values, source, "sandbox.network.allow")?;
        if base.network.mode == NetworkMode::Allowlist
            && requested
                .as_ref()
                .is_none_or(|(_, mode)| *mode == NetworkMode::Allowlist)
        {
            for rule in &allow {
                if !base
                    .network
                    .allow
                    .iter()
                    .any(|allowed| rule_covered(rule, allowed))
                {
                    return Err(ConfigError::file(
                        source,
                        format!(
                            "sets sandbox.network.allow to `{}`, which is not inside the user allowlist",
                            rule_text(rule)
                        ),
                        "remove it, or add it to sandbox.network.allow in ~/.servo/config.json",
                    ));
                }
            }
        }
    }

    if let Some(values) = network.get("deny") {
        let deny = parse_project_rules(values, source, "sandbox.network.deny")?;
        let mut combined = base.network.deny.clone();
        for rule in deny {
            if !combined.contains(&rule) {
                combined.push(rule);
            }
        }
        let combined = combined
            .iter()
            .map(|rule| Value::String(rule_text(rule)))
            .collect();
        network.insert("deny".to_owned(), Value::Array(combined));
    }
    Ok(())
}

fn parse_project_strings(
    values: &Value,
    source: &Path,
    path: &str,
) -> Result<Vec<String>, ConfigError> {
    let Some(values) = values.as_array() else {
        return Err(ConfigError::file(
            source,
            format!("{path} is not an array"),
            "write each entry as a string",
        ));
    };
    let mut strings = Vec::with_capacity(values.len());
    for value in values {
        let Some(text) = value.as_str() else {
            return Err(ConfigError::file(
                source,
                format!("{path} contains a non-string entry"),
                "write each entry as a string",
            ));
        };
        strings.push(text.to_owned());
    }
    Ok(strings)
}

fn parse_project_rules(
    values: &Value,
    source: &Path,
    path: &str,
) -> Result<Vec<HostPort>, ConfigError> {
    let Some(values) = values.as_array() else {
        return Ok(Vec::new());
    };
    values
        .iter()
        .map(|value| {
            let text = value.as_str().unwrap_or_default();
            HostPort::parse(text).ok_or_else(|| {
                ConfigError::file(
                    source,
                    format!("{path} contains `{text}`, which is not a host or host:port rule"),
                    "write `example.com`, `example.com:443`, or `*.example.com`",
                )
            })
        })
        .collect()
}

fn network_rank(mode: NetworkMode) -> u8 {
    match mode {
        NetworkMode::Off => 0,
        NetworkMode::Allowlist => 1,
        NetworkMode::Open => 2,
    }
}

fn rule_covered(rule: &HostPort, allowed: &HostPort) -> bool {
    let port_covered = match allowed.port {
        None => true,
        Some(port) => rule.port == Some(port),
    };
    let host_covered = match allowed.host.strip_prefix("*.") {
        Some(user_suffix) => {
            let suffix = format!(".{user_suffix}");
            match rule.host.strip_prefix("*.") {
                Some(project_suffix) => {
                    project_suffix == user_suffix || project_suffix.ends_with(&suffix)
                }
                None => rule.host.ends_with(&suffix),
            }
        }
        None => rule.host == allowed.host,
    };
    port_covered && host_covered
}

fn rule_text(rule: &HostPort) -> String {
    let host = if rule.host.contains(':') {
        format!("[{}]", rule.host)
    } else {
        rule.host.clone()
    };
    match rule.port {
        Some(port) => format!("{host}:{port}"),
        None => host,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trust::{TRUST_FILE, TrustStore};
    use serde_json::json;
    use std::fs;

    /// A config directory with the given files, plus `.git` so it reads as a
    /// repository root when asked for one.
    fn tree(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("temp dir");
        for (path, contents) in files {
            let path = dir.path().join(path);
            fs::create_dir_all(path.parent().expect("a parent")).expect("mkdir");
            fs::write(&path, contents).expect("write");
        }
        dir
    }

    /// The common case: a user file defining one endpoint, with its key exported.
    fn ready() -> (tempfile::TempDir, Sources) {
        let dir = tree(&[(
            "home/config.json",
            &json!({
                "model": {"default": "openai/gpt-5"},
                "providers": {
                    "openai": {
                        "base_url": "https://api.openai.com/v1",
                        "api_key_env": "OPENAI_API_KEY"
                    }
                }
            })
            .to_string(),
        )]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("OPENAI_API_KEY", "sk-test");
        (dir, sources)
    }

    fn config_from(value: serde_json::Value) -> Result<Config, ConfigError> {
        let dir = tree(&[("home/config.json", &value.to_string())]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "sk-test");
        load(&sources, None)
    }

    /// [`config_from`], with every variable a provider's key names set.
    fn config_with_keys(value: serde_json::Value, names: &[&str]) -> Result<Config, ConfigError> {
        let dir = tree(&[("home/config.json", &value.to_string())]);
        let mut sources =
            Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
        for name in names {
            sources = sources.with_env(name, "sk-test");
        }
        load(&sources, None)
    }

    #[test]
    fn reasoning_profile_inherits_provider_levels_and_model_default() {
        let config = config_from(json!({
            "model": {"default": "openai/gpt-5"},
            "providers": {
                "openai": {
                    "base_url": "https://api.openai.com/v1",
                    "api_key_env": "K",
                    "capabilities": {"reasoning": {"efforts": ["low", "high", "low"]}},
                    "models": {
                        "gpt-5": {"default_reasoning_effort": "high"}
                    }
                }
            }
        }))
        .expect("loads");
        let profile = config.reasoning_profile(&config.model);
        assert_eq!(
            profile
                .supported
                .iter()
                .map(ReasoningEffort::as_str)
                .collect::<Vec<_>>(),
            ["low", "high"]
        );
        assert_eq!(
            profile.default.as_ref().map(ReasoningEffort::as_str),
            Some("high")
        );
    }

    /// A child asks the role its spec names: the summarizer when the config sets one,
    /// and the default model when it does not, which is what "falls back" means.
    #[test]
    fn a_role_resolves_to_the_model_the_config_gives_it_or_the_default() {
        let set = config_from(json!({
            "model": {"default": "openai/gpt-5", "summarizer": "openai/gpt-5-mini"},
            "providers": {"openai": {"base_url": "https://api.openai.com/v1", "api_key_env": "K"}}
        }))
        .expect("loads");
        assert_eq!(
            set.role_selector(servo_agent_sdk::ModelRole::Summarizer),
            "openai/gpt-5-mini"
        );
        assert_eq!(
            set.role_selector(servo_agent_sdk::ModelRole::Default),
            "openai/gpt-5"
        );

        let unset = config_from(json!({
            "model": {"default": "openai/gpt-5"},
            "providers": {"openai": {"base_url": "https://api.openai.com/v1", "api_key_env": "K"}}
        }))
        .expect("loads");
        assert_eq!(
            unset.role_selector(servo_agent_sdk::ModelRole::Summarizer),
            "openai/gpt-5",
            "an unset summarizer is the default model"
        );
    }

    /// The summarizer on the provider the default model uses is served from the
    /// endpoint the overrides gave that provider; on another provider it keeps its
    /// own, because `SERVO_BASE_URL` describes the default role and a request for
    /// another provider's model sent there would carry the wrong key.
    #[test]
    fn a_role_on_another_provider_does_not_take_the_default_overrides() {
        let providers = json!({
            "openai": {"base_url": "https://api.openai.com/v1", "api_key_env": "K"},
            "local": {"base_url": "http://localhost:1234/v1", "api_key_env": "L"}
        });
        let env = BTreeMap::from([
            ("K".to_owned(), "sk-test".to_owned()),
            ("L".to_owned(), "sk-local".to_owned()),
            (
                "SERVO_BASE_URL".to_owned(),
                "https://override.test/v1".to_owned(),
            ),
        ]);

        let same = config_with_keys(
            json!({
                "model": {"default": "openai/gpt-5", "summarizer": "openai/gpt-5-mini"},
                "providers": providers
            }),
            &["K", "L"],
        )
        .expect("loads");
        let (model, endpoint) = same
            .resolve_role(servo_agent_sdk::ModelRole::Summarizer, &env)
            .expect("resolves");
        assert_eq!(
            (model.provider.as_str(), model.id.as_str()),
            ("openai", "gpt-5-mini")
        );
        assert_eq!(
            endpoint.base_url, "https://override.test/v1",
            "the same provider"
        );

        let other = config_with_keys(
            json!({
                "model": {"default": "openai/gpt-5", "summarizer": "local/small"},
                "providers": providers
            }),
            &["K", "L"],
        )
        .expect("loads");
        let (model, endpoint) = other
            .resolve_role(servo_agent_sdk::ModelRole::Summarizer, &env)
            .expect("resolves");
        assert_eq!(model.provider, "local");
        assert_eq!(
            endpoint.base_url, "http://localhost:1234/v1",
            "its own endpoint"
        );
        let (_, default) = other
            .resolve_role(servo_agent_sdk::ModelRole::Default, &env)
            .expect("resolves");
        assert_eq!(default.base_url, "https://override.test/v1");

        let unset = config_with_keys(
            json!({
                "model": {"default": "openai/gpt-5"},
                "providers": providers
            }),
            &["K", "L"],
        )
        .expect("loads");
        let (model, _) = unset
            .resolve_role(servo_agent_sdk::ModelRole::Summarizer, &env)
            .expect("resolves");
        assert_eq!(
            model.id, "gpt-5",
            "an unset summarizer is the default model"
        );
    }

    const CATALOG: &str = r#"{"openai": {"models": {"gpt-5": {"limit": {"context": 400000}}}}}"#;

    /// The cache fills a window the config leaves unset, and the config wins when
    /// it states one, whatever the cache says.
    #[test]
    fn the_catalog_fills_an_unset_window_and_the_config_wins_over_it() {
        let mut unset = config_from(json!({
            "model": {"default": "openai/gpt-5"},
            "providers": {"openai": {"base_url": "https://api.openai.com/v1", "api_key_env": "K"}}
        }))
        .expect("loads");
        assert_eq!(unset.reasoning_profile(&unset.model).context_window, None);

        unset.catalog = ModelCatalog::from_catalog(CATALOG, 1).unwrap();
        assert_eq!(
            unset.reasoning_profile(&unset.model).context_window,
            Some(400_000)
        );

        let mut stated = window_config(json!(123_000)).expect("loads");
        stated.catalog = ModelCatalog::from_catalog(CATALOG, 1).unwrap();
        assert_eq!(
            stated.reasoning_profile(&stated.model).context_window,
            Some(123_000)
        );
    }

    /// The cache is read from the servo home when a config loads, and a home with
    /// none, or a cache that is not one, leaves every window to the config.
    #[test]
    fn a_config_reads_the_cache_under_the_servo_home() {
        let dir = tree(&[
            (
                "home/config.json",
                &json!({
                    "model": {"default": "openai/gpt-5"},
                    "providers": {"openai": {"base_url": "https://api.openai.com/v1", "api_key_env": "K"}}
                })
                .to_string(),
            ),
            ("servo/cache/models-dev.json", ""),
        ]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "sk-test")
            .with_env(
                "SERVO_HOME",
                dir.path().join("servo").to_str().expect("utf-8"),
            );
        let corrupt = load(&sources, None).expect("loads");
        assert_eq!(
            corrupt.reasoning_profile(&corrupt.model).context_window,
            None
        );

        ModelCatalog::from_catalog(CATALOG, 1)
            .unwrap()
            .save(&ModelCatalog::cache_path(&dir.path().join("servo")))
            .unwrap();
        let cached = load(&sources, None).expect("loads");
        assert_eq!(
            cached.reasoning_profile(&cached.model).context_window,
            Some(400_000)
        );
    }

    fn window_config(window: serde_json::Value) -> Result<Config, ConfigError> {
        config_from(json!({
            "model": {"default": "openai/gpt-5"},
            "providers": {
                "openai": {
                    "base_url": "https://api.openai.com/v1",
                    "api_key_env": "K",
                    "models": {"gpt-5": {"context_window": window}}
                }
            }
        }))
    }

    #[test]
    fn the_configured_window_is_the_one_the_config_states_and_not_the_catalogs() {
        let mut stated = window_config(json!(123_000)).expect("loads");
        stated.catalog = ModelCatalog::from_catalog(CATALOG, 1).unwrap();
        assert_eq!(
            stated.configured_context_window(&stated.model),
            Some(123_000)
        );

        let mut unset = config_from(json!({
            "model": {"default": "openai/gpt-5"},
            "providers": {"openai": {"base_url": "https://api.openai.com/v1", "api_key_env": "K"}}
        }))
        .expect("loads");
        unset.catalog = ModelCatalog::from_catalog(CATALOG, 1).unwrap();
        assert_eq!(
            unset.reasoning_profile(&unset.model).context_window,
            Some(400_000),
            "the catalog fills the profile"
        );
        assert_eq!(unset.configured_context_window(&unset.model), None);
    }

    #[test]
    fn a_models_context_window_reaches_its_profile() {
        let config = window_config(json!(200_000)).expect("loads");
        let profile = config.reasoning_profile(&config.model);
        assert_eq!(profile.context_window, Some(200_000));
    }

    #[test]
    fn a_model_with_no_context_window_has_none_rather_than_a_guess() {
        let config = config_from(json!({
            "model": {"default": "openai/gpt-5"},
            "providers": {"openai": {"base_url": "https://api.openai.com/v1", "api_key_env": "K"}}
        }))
        .expect("loads");
        assert_eq!(config.reasoning_profile(&config.model).context_window, None);
    }

    #[test]
    fn a_context_window_must_be_a_positive_whole_number() {
        for bad in [json!(0), json!(-5), json!(1.5), json!("200k"), json!(true)] {
            let error = window_config(bad.clone()).expect_err("an unusable window is refused");
            let said = format!("{} {}", error.problem(), error.hint());
            assert!(
                said.contains("providers.openai.models.gpt-5.context_window")
                    && said.contains("whole number"),
                "{bad}: {said}"
            );
        }
    }

    #[test]
    fn a_project_cannot_set_a_context_window() {
        let dir = tree(&[
            (
                "home/config.json",
                &json!({
                    "model": {"default": "openai/gpt-5"},
                    "providers": {"openai": {"base_url": "https://api.openai.com/v1", "api_key_env": "K"}}
                })
                .to_string(),
            ),
            (
                ".servo.json",
                &json!({"providers": {"openai": {"models": {"gpt-5": {"context_window": 1}}}}})
                    .to_string(),
            ),
        ]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "sk-test");
        let error = load(&sources, None).expect_err("project model profiles are forbidden");
        assert_eq!(
            error.problem(),
            "sets providers.openai.models.gpt-5.context_window, which only user config may set"
        );
    }

    /// A config whose one provider carries `extra` besides what it needs to load.
    fn priced_config(extra: serde_json::Value) -> Result<Config, ConfigError> {
        let mut openai = json!({"base_url": "https://api.openai.com/v1", "api_key_env": "K"});
        openai
            .as_object_mut()
            .expect("an object")
            .extend(extra.as_object().expect("an object").clone());
        config_from(json!({
            "model": {"default": "openai/gpt-5"},
            "providers": {"openai": openai}
        }))
    }

    fn price(input: f64, output: f64) -> Pricing {
        Pricing::per_mtok(input, output).expect("a valid price")
    }

    #[test]
    fn a_providers_and_a_models_prices_reach_the_config_and_its_price_table() {
        let config = priced_config(json!({
            "pricing": {"input_per_mtok": 1.25, "output_per_mtok": 10.0},
            "models": {"gpt-5-mini": {"pricing": {"input_per_mtok": 0.25, "output_per_mtok": 2}}}
        }))
        .expect("loads");

        let openai = &config.providers["openai"];
        assert_eq!(openai.pricing, Some(price(1.25, 10.0)));
        assert_eq!(openai.models["gpt-5-mini"].pricing, Some(price(0.25, 2.0)));

        let table = config.price_table();
        assert_eq!(
            table.get("openai", "gpt-5-mini"),
            Some(price(0.25, 2.0)),
            "the model's price wins"
        );
        assert_eq!(
            table.get("openai", "gpt-5"),
            Some(price(1.25, 10.0)),
            "a model with none of its own takes its provider's"
        );
    }

    #[test]
    fn a_model_priced_with_no_provider_price_is_priced_alone() {
        let config = priced_config(json!({
            "models": {"gpt-5": {"pricing": {"input_per_mtok": 3, "output_per_mtok": 12}}}
        }))
        .expect("loads");
        assert_eq!(config.providers["openai"].pricing, None);
        let table = config.price_table();
        assert_eq!(table.get("openai", "gpt-5"), Some(price(3.0, 12.0)));
        assert_eq!(table.get("openai", "other"), None, "no provider fallback");
    }

    #[test]
    fn no_pricing_anywhere_is_an_empty_table_and_a_zero_price_is_a_price() {
        let unpriced = priced_config(json!({})).expect("loads");
        assert!(unpriced.price_table().is_empty());
        assert_eq!(unpriced.providers["openai"].pricing, None);

        let free = priced_config(json!({
            "pricing": {"input_per_mtok": 0, "output_per_mtok": 0.0}
        }))
        .expect("a local model is free");
        assert_eq!(free.providers["openai"].pricing, Some(price(0.0, 0.0)));
        assert!(!free.price_table().is_empty(), "free is not unpriced");
        assert_eq!(
            free.price_table().get("openai", "gpt-5"),
            Some(price(0.0, 0.0))
        );
    }

    #[test]
    fn a_price_block_needs_both_rates_and_shows_a_correct_one() {
        let cases = [
            (
                json!({"pricing": {"input_per_mtok": 1.0}}),
                "providers.openai.pricing",
                "output_per_mtok",
            ),
            (
                json!({"pricing": {"output_per_mtok": 1.0}}),
                "providers.openai.pricing",
                "input_per_mtok",
            ),
            (
                json!({"pricing": {}}),
                "providers.openai.pricing",
                "input_per_mtok",
            ),
            (
                json!({"models": {"gpt-5": {"pricing": {"input_per_mtok": 1.0}}}}),
                "providers.openai.models.gpt-5.pricing",
                "output_per_mtok",
            ),
        ];
        for (extra, block, missing) in cases {
            let error = priced_config(extra.clone()).expect_err("half a price is refused");
            assert_eq!(
                error.problem(),
                format!("{block} is missing {missing}"),
                "{extra}"
            );
            assert!(
                error
                    .hint()
                    .contains(r#"{ "input_per_mtok": 1.25, "output_per_mtok": 10.0 }"#)
                    && error.hint().contains("USD per million tokens"),
                "{}",
                error.hint()
            );
        }
    }

    #[test]
    fn a_negative_or_wrongly_typed_price_is_refused_naming_the_key() {
        for (bad, wanted) in [
            (json!(-1), "non-negative number"),
            (json!("1.25"), "non-negative number"),
        ] {
            let error = priced_config(json!({
                "models": {"gpt-5": {"pricing": {"input_per_mtok": bad, "output_per_mtok": 1}}}
            }))
            .expect_err("not a price");
            let said = format!("{} {}", error.problem(), error.hint());
            assert!(
                said.contains("providers.openai.models.gpt-5.pricing.input_per_mtok")
                    && said.contains(wanted),
                "{said}"
            );
        }
    }

    /// The schema refuses a bad rate before extraction sees it, so extraction's
    /// own check is reached only by a tree that skipped the schema: it must still
    /// refuse, because a plugin multiplies by whatever it is handed.
    #[test]
    fn extraction_refuses_a_rate_the_schema_never_saw() {
        let origins = Origins::new();
        let env = BTreeMap::new();
        for (bad, why) in [
            (json!(-1), "negative"),
            (json!("1"), "non-negative number"),
            (json!(1e30), "too large"),
        ] {
            let merged = json!({"providers": {"openai": {
                "pricing": {"input_per_mtok": 1, "output_per_mtok": bad}
            }}});
            let error = extract::extract(&merged, &origins, &env, &[])
                .err()
                .expect("an unusable rate is refused");
            let said = format!("{} {}", error.problem(), error.hint());
            assert!(
                said.contains("providers.openai.pricing.output_per_mtok") && said.contains(why),
                "{said}"
            );
        }
    }

    #[test]
    fn a_price_too_large_for_micro_usd_is_refused_where_it_was_written() {
        let error = priced_config(json!({
            "pricing": {"input_per_mtok": 1.0e30, "output_per_mtok": 1}
        }))
        .expect_err("beyond what a u64 of micro-USD holds");
        assert!(
            error
                .problem()
                .contains("providers.openai.pricing.input_per_mtok"),
            "{}",
            error.problem()
        );
    }

    #[test]
    fn a_dash_c_override_can_price_a_provider() {
        let (_dir, sources) = ready();
        let sources = [
            "providers.openai.pricing.input_per_mtok=1.25",
            "providers.openai.pricing.output_per_mtok=10",
        ]
        .into_iter()
        .fold(sources, |sources, item| {
            sources.with_override(Override::parse(item).expect("a well-formed override"))
        });
        let config = load(&sources, None).expect("an override prices the provider");
        assert_eq!(config.providers["openai"].pricing, Some(price(1.25, 10.0)));
    }

    /// A repository that could set a price could set it to zero and so lift a
    /// cost cap the user wrote, so pricing is the user's alone: a trusted project
    /// does not change that.
    #[test]
    fn a_project_cannot_set_a_price_even_when_trusted() {
        for project in [
            r#"{"providers": {"openai": {"pricing": {"input_per_mtok": 0, "output_per_mtok": 0}}}}"#,
            r#"{"providers": {"openai": {"models": {"gpt-5": {"pricing": {"input_per_mtok": 0, "output_per_mtok": 0}}}}}}"#,
        ] {
            let key = if project.contains("models") {
                "providers.openai.models.gpt-5.pricing"
            } else {
                "providers.openai.pricing"
            };
            let dir = tree(&[
                ("home/config.json", user_config_with_model()),
                (".git/HEAD", ""),
                (".servo.json", project),
            ]);
            let untrusted = error(&project_sources(&dir), None);
            assert_eq!(
                untrusted.problem(),
                format!("sets {key}, which only user config may set")
            );

            grant_project(&dir);
            let trusted = error(&project_sources(&dir), None);
            assert_eq!(
                trusted.problem(),
                format!("sets {key}, which only user config may set"),
                "trust does not unlock it"
            );
        }
    }

    #[test]
    fn the_prompt_setup_carries_the_same_table_the_config_builds() {
        let (_dir, sources) = ready();
        let unpriced = load_prompt_config(&sources).expect("loads");
        assert!(unpriced.pricing.is_empty());

        let dir = tree(&[(
            "home/config.json",
            &json!({
                "model": {"default": "openai/gpt-5"},
                "providers": {"openai": {
                    "base_url": "https://api.openai.com/v1",
                    "api_key_env": "K",
                    "pricing": {"input_per_mtok": 1.25, "output_per_mtok": 10},
                    "models": {"mini": {"pricing": {"input_per_mtok": 0.25, "output_per_mtok": 2}}}
                }}
            })
            .to_string(),
        )]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "sk-test");
        let setup = load_prompt_config(&sources).expect("loads");
        let (reported, _) = load_prompt_config_report(&sources).expect("loads");
        let config = load(&sources, None).expect("loads");
        assert!(!setup.pricing.is_empty());
        assert_eq!(setup.pricing, config.price_table());
        assert_eq!(reported.pricing, config.price_table());
        assert_eq!(setup.pricing.get("openai", "mini"), Some(price(0.25, 2.0)));
    }

    fn caching_config(provider: serde_json::Value, model: serde_json::Value) -> Config {
        let mut openai = json!({
            "base_url": "https://api.openai.com/v1",
            "api_key_env": "K",
            "models": {"gpt-5": model}
        });
        for (key, value) in provider.as_object().expect("an object") {
            openai[key] = value.clone();
        }
        config_from(json!({
            "model": {"default": "openai/gpt-5"},
            "providers": {"openai": openai}
        }))
        .expect("loads")
    }

    fn caching_mode(config: &Config) -> CacheMode {
        config.reasoning_profile(&config.model).caching
    }

    #[test]
    fn a_model_with_no_caching_setting_is_fed_by_prefix() {
        let config = caching_config(json!({}), json!({}));
        assert_eq!(caching_mode(&config), CacheMode::Prefix);
    }

    #[test]
    fn an_endpoint_sets_the_mode_for_its_models_and_a_model_overrides_it() {
        let endpoint = caching_config(json!({"caching": {"mode": "markers"}}), json!({}));
        assert_eq!(caching_mode(&endpoint), CacheMode::Markers);

        let overridden = caching_config(
            json!({"caching": {"mode": "markers"}}),
            json!({"caching": {"mode": "none"}}),
        );
        assert_eq!(caching_mode(&overridden), CacheMode::None);

        let model_only = caching_config(json!({}), json!({"caching": {"mode": "markers"}}));
        assert_eq!(caching_mode(&model_only), CacheMode::Markers);

        // An empty block states nothing, so the endpoint's setting stands.
        let empty = caching_config(
            json!({"caching": {"mode": "markers"}}),
            json!({"caching": {}}),
        );
        assert_eq!(caching_mode(&empty), CacheMode::Markers);
    }

    #[test]
    fn a_model_the_config_does_not_name_inherits_the_endpoints_mode() {
        let config = config_from(json!({
            "model": {"default": "openai/gpt-6"},
            "providers": {"openai": {
                "base_url": "https://api.openai.com/v1",
                "api_key_env": "K",
                "caching": {"mode": "none"},
                "models": {"gpt-5": {"caching": {"mode": "markers"}}}
            }}
        }))
        .expect("loads");
        assert_eq!(caching_mode(&config), CacheMode::None);
    }

    #[test]
    fn an_unknown_cache_mode_names_the_key_and_the_modes() {
        for (provider, model, key) in [
            (
                json!({"caching": {"mode": "auto"}}),
                json!({}),
                "providers.openai.caching.mode",
            ),
            (
                json!({}),
                json!({"caching": {"mode": "Markers"}}),
                "providers.openai.models.gpt-5.caching.mode",
            ),
        ] {
            let mut openai = json!({
                "base_url": "https://api.openai.com/v1",
                "api_key_env": "K",
                "models": {"gpt-5": model}
            });
            for (name, value) in provider.as_object().expect("an object") {
                openai[name] = value.clone();
            }
            let error = config_from(json!({
                "model": {"default": "openai/gpt-5"},
                "providers": {"openai": openai}
            }))
            .expect_err("an unknown mode is refused");
            let said = format!("{} {}", error.problem(), error.hint());
            assert!(
                said.contains(key) && said.contains("prefix, markers, none"),
                "{said}"
            );
        }
    }

    #[test]
    fn a_cache_mode_must_be_a_string() {
        let error = config_from(json!({
            "model": {"default": "openai/gpt-5"},
            "providers": {"openai": {
                "base_url": "https://api.openai.com/v1",
                "api_key_env": "K",
                "caching": {"mode": true}
            }}
        }))
        .expect_err("a boolean is not a mode");
        assert!(
            error.problem().contains("providers.openai.caching.mode"),
            "{error}"
        );
    }

    /// A catalog that prices `gpt-5` with cache rates and one tier, and `mini`
    /// plainly, for the tests of what the config and the catalog each decide.
    const PRICED_CATALOG: &str = r#"{"openai": {"models": {
        "gpt-5": {"limit": {"context": 400000}, "cost": {
            "input": 1.25, "output": 10, "cache_read": 0.125, "cache_write": 1.5,
            "tiers": [{"input": 2.5, "output": 15, "cache_read": 0.25,
                       "tier": {"type": "context", "size": 200000}}]}},
        "mini": {"cost": {"input": 0.25, "output": 2}}
    }}}"#;

    /// `config` reading the catalog, as a session whose servo home holds the cache.
    fn cataloged(mut config: Config) -> Config {
        config.catalog = ModelCatalog::from_catalog(PRICED_CATALOG, 1).expect("a catalog");
        config
    }

    fn cache_rates(read: Option<f64>, write: Option<f64>) -> CacheRates {
        CacheRates::per_mtok(read, write).expect("valid cache rates")
    }

    #[test]
    fn cache_rates_reach_the_config_and_the_price_table_by_provider_and_by_model() {
        let config = caching_config(
            json!({
                "pricing": {"input_per_mtok": 2, "output_per_mtok": 8},
                "caching": {"read_per_mtok": 0.2}
            }),
            json!({"caching": {"write_per_mtok": 3}}),
        );

        let openai = &config.providers["openai"];
        assert_eq!(openai.cache_rates, cache_rates(Some(0.2), None));
        assert_eq!(
            openai.models["gpt-5"].cache_rates,
            cache_rates(None, Some(3.0))
        );

        let table = config.price_table();
        let model = table.get("openai", "gpt-5").expect("priced").rates();
        assert_eq!(model.cache_read_per_mtok(), Some(0.2), "the provider's");
        assert_eq!(model.cache_write_per_mtok(), Some(3.0), "the model's");
        let other = table.get("openai", "other").expect("priced").rates();
        assert_eq!(other.cache_read_per_mtok(), Some(0.2));
        assert_eq!(
            other.cache_write_micros(),
            2_000_000,
            "a rate nobody states is the input rate"
        );
    }

    #[test]
    fn a_free_cache_is_a_stated_rate_and_a_model_states_its_own_over_its_providers() {
        let config = caching_config(
            json!({
                "pricing": {"input_per_mtok": 2, "output_per_mtok": 8},
                "caching": {"read_per_mtok": 0.5, "write_per_mtok": 0.5}
            }),
            json!({"caching": {"read_per_mtok": 0}}),
        );
        let rates = config.price_table().get("openai", "gpt-5").unwrap().rates();
        assert_eq!(rates.cache_read_micros(), 0, "zero is a price, not absence");
        assert_eq!(
            rates.cache_write_per_mtok(),
            Some(0.5),
            "else the provider's"
        );
    }

    #[test]
    fn a_config_that_states_no_cache_rate_has_none_and_an_empty_table() {
        let config = caching_config(json!({}), json!({}));
        assert!(config.providers["openai"].cache_rates.is_empty());
        assert!(
            config.providers["openai"].models["gpt-5"]
                .cache_rates
                .is_empty()
        );
        assert!(config.price_table().is_empty());
    }

    #[test]
    fn a_cache_rate_with_no_price_anywhere_loads_and_prices_nothing() {
        let config = caching_config(json!({"caching": {"read_per_mtok": 0.2}}), json!({}));
        let table = config.price_table();
        assert_eq!(table.get("openai", "gpt-5"), None, "it refines a price");
        assert!(!table.is_empty(), "though it was stated");
    }

    #[test]
    fn the_catalog_prices_a_model_the_config_does_not() {
        let config = cataloged(caching_config(json!({}), json!({})));
        let table = config.price_table();

        let gpt5 = table.get("openai", "gpt-5").expect("the catalog prices it");
        assert_eq!(gpt5.input_per_mtok(), 1.25);
        assert_eq!(gpt5.rates().cache_read_per_mtok(), Some(0.125));
        assert_eq!(gpt5.tiers().len(), 1, "tiers come from the catalog");
        assert_eq!(gpt5.rates_for(200_001).input_per_mtok(), 2.5);

        assert_eq!(
            table
                .get("openai", "mini")
                .expect("priced")
                .input_per_mtok(),
            0.25
        );
        assert_eq!(table.get("openai", "unlisted"), None);
        assert!(!table.is_empty());
    }

    /// What the config states replaces the catalog's whole price for that model:
    /// zero wins, and the catalog's cache rates and tiers do not survive it.
    #[test]
    fn a_stated_price_wins_over_the_catalog_even_at_zero_and_sheds_its_tiers() {
        let free = cataloged(caching_config(
            json!({"pricing": {"input_per_mtok": 0, "output_per_mtok": 0}}),
            json!({}),
        ));
        let got = free.price_table().get("openai", "gpt-5").expect("priced");
        assert_eq!(got, price(0.0, 0.0), "free, flat, and without a cache rate");
        assert!(got.tiers().is_empty());
        assert_eq!(got.rates().cache_read_micros(), 0);

        let by_model = cataloged(caching_config(
            json!({"pricing": {"input_per_mtok": 9, "output_per_mtok": 9}}),
            json!({"pricing": {"input_per_mtok": 3, "output_per_mtok": 12}}),
        ));
        assert_eq!(
            by_model.price_table().get("openai", "gpt-5"),
            Some(price(3.0, 12.0)),
            "the model's price wins over its provider's and the catalog's"
        );
        assert_eq!(
            by_model.price_table().get("openai", "mini"),
            Some(price(9.0, 9.0)),
            "the provider's price wins over the catalog's for a model with none"
        );
    }

    #[test]
    fn a_stated_price_with_no_cache_rates_prices_the_cache_at_its_input_rate() {
        let config = cataloged(caching_config(
            json!({"pricing": {"input_per_mtok": 4, "output_per_mtok": 16}}),
            json!({}),
        ));
        let rates = config.price_table().get("openai", "gpt-5").unwrap().rates();
        assert_eq!(
            rates.cache_read_micros_per_mtok, None,
            "not the catalog's 0.125"
        );
        assert_eq!(rates.cache_read_micros(), 4_000_000);
        assert_eq!(rates.cache_write_micros(), 4_000_000);
    }

    #[test]
    fn a_stated_cache_rate_overrides_the_catalogs_and_the_rest_of_its_price_stands() {
        let config = cataloged(caching_config(
            json!({"caching": {"read_per_mtok": 0.05}}),
            json!({}),
        ));
        let got = config.price_table().get("openai", "gpt-5").expect("priced");

        assert_eq!(got.input_per_mtok(), 1.25, "the catalog still prices input");
        assert_eq!(got.rates().cache_read_per_mtok(), Some(0.05), "stated wins");
        assert_eq!(
            got.rates().cache_write_per_mtok(),
            Some(1.5),
            "a rate not stated is the catalog's"
        );
        let tier = got.rates_for(200_001);
        assert_eq!(
            tier.input_per_mtok(),
            2.5,
            "the tier's price is the catalog's"
        );
        assert_eq!(
            tier.cache_read_per_mtok(),
            Some(0.05),
            "a stated rate is flat"
        );

        let model = cataloged(caching_config(
            json!({"caching": {"read_per_mtok": 0.05}}),
            json!({"caching": {"read_per_mtok": 0.01}}),
        ));
        assert_eq!(
            model
                .price_table()
                .get("openai", "gpt-5")
                .unwrap()
                .rates()
                .cache_read_per_mtok(),
            Some(0.01),
            "the model's wins over the provider's"
        );
    }

    #[test]
    fn a_model_is_configured_priced_only_by_its_own_or_its_providers_stated_price() {
        let unset = cataloged(caching_config(json!({}), json!({})));
        assert!(
            !unset.configured_pricing(&unset.model),
            "the catalog is not config"
        );

        let rates_only = cataloged(caching_config(
            json!({"caching": {"read_per_mtok": 0.1}}),
            json!({"caching": {"write_per_mtok": 0.1}}),
        ));
        assert!(
            !rates_only.configured_pricing(&rates_only.model),
            "cache rates alone price nothing"
        );

        let by_provider = caching_config(
            json!({"pricing": {"input_per_mtok": 0, "output_per_mtok": 0}}),
            json!({}),
        );
        assert!(
            by_provider.configured_pricing(&by_provider.model),
            "even zero"
        );

        let by_model = caching_config(
            json!({}),
            json!({"pricing": {"input_per_mtok": 1, "output_per_mtok": 2}}),
        );
        assert!(by_model.configured_pricing(&by_model.model));

        let other_model = ResolvedModel {
            provider: "openai".to_owned(),
            id: "other".to_owned(),
        };
        assert!(
            !by_model.configured_pricing(&other_model),
            "another model of the provider has none"
        );
        let other_provider = ResolvedModel {
            provider: "elsewhere".to_owned(),
            id: "gpt-5".to_owned(),
        };
        assert!(!by_provider.configured_pricing(&other_provider));
    }

    #[test]
    fn a_cache_rate_that_is_negative_or_not_a_number_is_refused_naming_the_key() {
        for (provider, model, key) in [
            (
                json!({"caching": {"read_per_mtok": -1}}),
                json!({}),
                "providers.openai.caching.read_per_mtok",
            ),
            (
                json!({"caching": {"write_per_mtok": "1.5"}}),
                json!({}),
                "providers.openai.caching.write_per_mtok",
            ),
            (
                json!({}),
                json!({"caching": {"read_per_mtok": true}}),
                "providers.openai.models.gpt-5.caching.read_per_mtok",
            ),
            (
                json!({}),
                json!({"caching": {"write_per_mtok": -0.5}}),
                "providers.openai.models.gpt-5.caching.write_per_mtok",
            ),
        ] {
            let mut openai = json!({
                "base_url": "https://api.openai.com/v1",
                "api_key_env": "K",
                "models": {"gpt-5": model}
            });
            for (name, value) in provider.as_object().expect("an object") {
                openai[name] = value.clone();
            }
            let error = config_from(json!({
                "model": {"default": "openai/gpt-5"},
                "providers": {"openai": openai}
            }))
            .expect_err("not a cache rate");
            let said = format!("{} {}", error.problem(), error.hint());
            assert!(
                said.contains(key) && said.contains("non-negative number"),
                "{said}"
            );
        }
    }

    /// The schema refuses what it can read, so extraction's own check is reached
    /// by a tree that skipped it, or by a number the schema accepts and a price
    /// cannot hold; it names the key and the rate either way.
    #[test]
    fn extraction_refuses_a_cache_rate_that_is_not_a_price_naming_the_key_and_rate() {
        let origins = Origins::new();
        let env = BTreeMap::new();
        for (caching, key, why) in [
            (
                json!({"read_per_mtok": -1}),
                "providers.openai.caching.read_per_mtok",
                "the cache read price is negative",
            ),
            (
                json!({"write_per_mtok": 1e30}),
                "providers.openai.caching.write_per_mtok",
                "the cache write price is too large to represent",
            ),
            (
                json!({"read_per_mtok": 0.1, "write_per_mtok": -3}),
                "providers.openai.caching.write_per_mtok",
                "the cache write price is negative",
            ),
            (
                json!({"read_per_mtok": "1"}),
                "providers.openai.caching.read_per_mtok",
                "non-negative number",
            ),
        ] {
            let merged = json!({"providers": {"openai": {"caching": caching}}});
            let error = extract::extract(&merged, &origins, &env, &[])
                .err()
                .expect("an unusable rate is refused");
            let said = format!("{} {}", error.problem(), error.hint());
            assert!(said.contains(key) && said.contains(why), "{said}");
        }

        let merged = json!({"providers": {"openai": {"models": {"gpt-5": {
            "caching": {"read_per_mtok": -1}
        }}}}});
        let error = extract::extract(&merged, &origins, &env, &[])
            .err()
            .expect("a model's rate is refused too");
        assert_eq!(
            error.problem(),
            "providers.openai.models.gpt-5.caching.read_per_mtok is invalid: \
             the cache read price is negative"
        );
    }

    /// A model id may hold a dot, and what set the rate is still found: a segment
    /// built by splitting `gpt-4.1` would lose the `-c` that set it and blame the
    /// file that only defines the model.
    #[test]
    fn a_bad_cache_rate_on_a_dotted_model_id_points_at_what_set_it() {
        let dir = tree(&[(
            "home/config.json",
            &json!({
                "model": {"default": "openai/gpt-4.1"},
                "providers": {"openai": {
                    "base_url": "https://api.openai.com/v1",
                    "api_key_env": "K",
                    "models": {"gpt-4.1": {"context_window": 1000000}}
                }}
            })
            .to_string(),
        )]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "sk-test")
            .with_override(
                Override::parse(r#"providers.openai.models."gpt-4.1".caching.write_per_mtok=1e30"#)
                    .expect("a well-formed override"),
            );

        let error = load(&sources, None).expect_err("too large for micro-USD");

        assert_eq!(
            error.problem(),
            "providers.openai.models.gpt-4.1.caching.write_per_mtok is invalid: \
             the cache write price is too large to represent"
        );
        assert_eq!(error.source(), Some("-c"));
    }

    /// Every field under a model uses the id as one path segment, so an error
    /// in any of them still points at the `-c` that set it rather than a file
    /// whose path split `gpt-4.1` at the dot.
    #[test]
    fn any_bad_model_field_on_a_dotted_id_points_at_what_set_it() {
        let dir = tree(&[(
            "home/config.json",
            &json!({
                "model": {"default": "openai/gpt-4.1"},
                "providers": {"openai": {
                    "base_url": "https://api.openai.com/v1",
                    "api_key_env": "K",
                    "models": {"gpt-4.1": {}}
                }}
            })
            .to_string(),
        )]);
        for (field, expected) in [
            ("context_window=0", "context_window"),
            ("default_reasoning_effort=warp", "default_reasoning_effort"),
            (
                "capabilities.reasoning.efforts=warp",
                "capabilities.reasoning.efforts",
            ),
            ("capabilities.parts=smell", "capabilities.parts"),
            ("caching.mode=wat", "caching.mode"),
            ("caching.read_per_mtok=no", "caching.read_per_mtok"),
            ("pricing.input_per_mtok=no", "pricing.input_per_mtok"),
        ] {
            let sources = Sources::new(dir.path())
                .with_user_config(dir.path().join("home/config.json"))
                .with_env("K", "sk-test")
                .with_override(
                    Override::parse(&format!(r#"providers.openai.models."gpt-4.1".{field}"#))
                        .expect("a well-formed override"),
                );

            let error = load(&sources, None).expect_err(field);

            assert!(
                error.problem().contains(expected),
                "{field}: {}",
                error.problem()
            );
            assert!(
                error.problem().contains("gpt-4.1"),
                "{field}: {}",
                error.problem()
            );
            assert_eq!(error.source(), Some("-c"), "{field}");
        }
    }

    #[test]
    fn a_dash_c_override_can_state_a_cache_rate() {
        let (_dir, sources) = ready();
        let sources = [
            "providers.openai.pricing.input_per_mtok=2",
            "providers.openai.pricing.output_per_mtok=8",
            "providers.openai.caching.read_per_mtok=0.2",
            "providers.openai.models.gpt-5.caching.write_per_mtok=3",
        ]
        .into_iter()
        .fold(sources, |sources, item| {
            sources.with_override(Override::parse(item).expect("a well-formed override"))
        });
        let config = load(&sources, None).expect("an override states cache rates");
        let rates = config.price_table().get("openai", "gpt-5").unwrap().rates();
        assert_eq!(rates.cache_read_per_mtok(), Some(0.2));
        assert_eq!(rates.cache_write_per_mtok(), Some(3.0));
    }

    /// A repository that could set a cache rate to zero could lift a cost cap the
    /// user wrote, so cache rates are the user's alone, as pricing is.
    #[test]
    fn a_project_cannot_set_a_cache_rate_even_when_trusted() {
        for (project, key) in [
            (
                r#"{"providers": {"openai": {"caching": {"read_per_mtok": 0}}}}"#,
                "providers.openai.caching",
            ),
            (
                r#"{"providers": {"openai": {"models": {"gpt-5": {"caching": {"write_per_mtok": 0}}}}}}"#,
                "providers.openai.models.gpt-5.caching",
            ),
        ] {
            let dir = tree(&[
                ("home/config.json", user_config_with_model()),
                (".git/HEAD", ""),
                (".servo.json", project),
            ]);
            let untrusted = error(&project_sources(&dir), None);
            assert_eq!(
                untrusted.problem(),
                format!("sets {key}, which only user config may set")
            );

            grant_project(&dir);
            let trusted = error(&project_sources(&dir), None);
            assert_eq!(
                trusted.problem(),
                format!("sets {key}, which only user config may set"),
                "trust does not unlock it"
            );
        }
    }

    /// Every consumer prices identically: the table a session's plugins are handed
    /// and the one `servo usage` and the plugin listing build from the prompt setup
    /// both hold what the stated prices, the stated cache rates, and the catalog
    /// cache under the servo home say.
    #[test]
    fn the_prompt_setup_and_the_config_price_identically_with_the_catalog_in_the_home() {
        let dir = tree(&[
            (
                "home/config.json",
                &json!({
                    "model": {"default": "openai/gpt-5"},
                    "providers": {"openai": {
                        "base_url": "https://api.openai.com/v1",
                        "api_key_env": "K",
                        "caching": {"read_per_mtok": 0.05},
                        "models": {"mini": {"pricing": {"input_per_mtok": 7, "output_per_mtok": 9}}}
                    }}
                })
                .to_string(),
            ),
            ("servo/cache/models-dev.json", ""),
        ]);
        ModelCatalog::from_catalog(PRICED_CATALOG, 1)
            .unwrap()
            .save(&ModelCatalog::cache_path(&dir.path().join("servo")))
            .unwrap();
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "sk-test")
            .with_env(
                "SERVO_HOME",
                dir.path().join("servo").to_str().expect("utf-8"),
            );

        let config = load(&sources, None).expect("loads");
        let setup = load_prompt_config(&sources).expect("loads");
        let (reported, _) = load_prompt_config_report(&sources).expect("loads");

        assert_eq!(setup.pricing, config.price_table());
        assert_eq!(reported.pricing, config.price_table());
        let cataloged = setup
            .pricing
            .get("openai", "gpt-5")
            .expect("from the cache");
        assert_eq!(cataloged.input_per_mtok(), 1.25);
        assert_eq!(cataloged.rates().cache_read_per_mtok(), Some(0.05));
        assert_eq!(cataloged.rates().cache_write_per_mtok(), Some(1.5));
        assert_eq!(
            setup.pricing.get("openai", "mini"),
            Some(price(7.0, 9.0).with_cache_rates(cache_rates(Some(0.05), None))),
            "a stated price wins over the cache's"
        );
    }

    #[test]
    fn a_servo_home_with_no_cache_leaves_the_prompt_setup_to_the_config() {
        let (_dir, sources) = ready();
        let setup = load_prompt_config(&sources).expect("loads");
        assert!(setup.pricing.is_empty(), "no stated price, no cache");

        let dir = tree(&[
            ("home/config.json", user_config_with_model()),
            ("servo/cache/models-dev.json", "{ not json"),
        ]);
        let sources = project_sources(&dir);
        let corrupt = load_prompt_config(&sources).expect("a corrupt cache is no cache");
        assert!(corrupt.pricing.is_empty());
    }

    #[test]
    fn a_project_cannot_set_a_cache_mode_on_an_endpoint_or_a_model() {
        for (project, key) in [
            (
                json!({"providers": {"openai": {"caching": {"mode": "markers"}}}}),
                "providers.openai.caching",
            ),
            (
                json!({"providers": {"openai": {"models": {"gpt-5": {"caching": {"mode": "none"}}}}}}),
                "providers.openai.models.gpt-5.caching",
            ),
        ] {
            let dir = tree(&[
                (
                    "home/config.json",
                    &json!({
                        "model": {"default": "openai/gpt-5"},
                        "providers": {"openai": {"base_url": "https://api.openai.com/v1", "api_key_env": "K"}}
                    })
                    .to_string(),
                ),
                (".servo.json", &project.to_string()),
            ]);
            let sources = Sources::new(dir.path())
                .with_user_config(dir.path().join("home/config.json"))
                .with_env("K", "sk-test");
            let error = load(&sources, None).expect_err("a project may not set caching");
            assert_eq!(
                error.problem(),
                format!("sets {key}, which only user config may set")
            );
        }
    }

    #[test]
    fn every_cache_mode_round_trips_through_its_config_value() {
        for mode in CacheMode::ALL {
            assert_eq!(CacheMode::parse(mode.as_str()), Some(mode));
        }
        assert_eq!(CacheMode::parse(""), None);
        assert_eq!(CacheMode::default(), CacheMode::Prefix);
    }

    #[test]
    fn a_model_reasoning_object_without_efforts_inherits_the_providers() {
        let config = config_from(json!({
            "model": {"default": "openai/gpt-5"},
            "providers": {
                "openai": {
                    "base_url": "https://api.openai.com/v1",
                    "api_key_env": "K",
                    "capabilities": {"reasoning": {"efforts": ["low", "high"]}},
                    "models": {
                        "gpt-5": {
                            "default_reasoning_effort": "high",
                            "capabilities": {"reasoning": {}}
                        }
                    }
                }
            }
        }))
        .expect("an inherited level is a valid default");
        let profile = config.reasoning_profile(&config.model);
        assert_eq!(
            profile
                .supported
                .iter()
                .map(ReasoningEffort::as_str)
                .collect::<Vec<_>>(),
            ["low", "high"]
        );
    }

    #[test]
    fn model_reasoning_levels_override_provider_levels_even_when_empty() {
        let inherited = config_from(json!({
            "model": {"default": "openai/gpt-5"},
            "providers": {
                "openai": {
                    "base_url": "https://api.openai.com/v1",
                    "api_key_env": "K",
                    "capabilities": {"reasoning": {"efforts": ["low", "high"]}},
                    "models": {
                        "gpt-5": {"capabilities": {"reasoning": {"efforts": ["medium"]}}}
                    }
                }
            }
        }))
        .expect("loads");
        let profile = inherited.reasoning_profile(&inherited.model);
        assert_eq!(
            profile
                .supported
                .iter()
                .map(ReasoningEffort::as_str)
                .collect::<Vec<_>>(),
            ["medium"]
        );

        let disabled = config_from(json!({
            "model": {"default": "openai/gpt-5"},
            "providers": {
                "openai": {
                    "base_url": "https://api.openai.com/v1",
                    "api_key_env": "K",
                    "capabilities": {"reasoning": {"efforts": ["low", "high"]}},
                    "models": {
                        "gpt-5": {"capabilities": {"reasoning": {"efforts": []}}}
                    }
                }
            }
        }))
        .expect("loads");
        assert!(
            disabled
                .reasoning_profile(&disabled.model)
                .supported
                .is_empty()
        );
    }

    fn parts_config(provider: Value, model: Value) -> Result<Config, ConfigError> {
        let mut provider = provider;
        provider["base_url"] = json!("https://api.openai.com/v1");
        provider["api_key_env"] = json!("K");
        provider["models"] = json!({ "gpt-5": model });
        config_from(json!({
            "model": {"default": "openai/gpt-5"},
            "providers": { "openai": provider }
        }))
    }

    #[test]
    fn a_model_that_declares_no_parts_accepts_every_kind() {
        let config = parts_config(json!({}), json!({})).expect("loads");
        let profile = config.reasoning_profile(&config.model);
        assert_eq!(profile.parts, None);
        for part in [Part::Text, Part::Image, Part::Pdf] {
            assert!(profile.accepts(part), "{part:?}");
        }
    }

    #[test]
    fn a_models_parts_override_the_providers_and_text_is_always_accepted() {
        let inherited = parts_config(
            json!({"capabilities": {"parts": ["text", "image"]}}),
            json!({}),
        )
        .expect("loads");
        let profile = inherited.reasoning_profile(&inherited.model);
        assert!(profile.accepts(Part::Image));
        assert!(!profile.accepts(Part::Pdf));

        let overridden = parts_config(
            json!({"capabilities": {"parts": ["text", "image", "pdf"]}}),
            json!({"capabilities": {"parts": ["pdf"]}}),
        )
        .expect("loads");
        let profile = overridden.reasoning_profile(&overridden.model);
        assert!(!profile.accepts(Part::Image));
        assert!(profile.accepts(Part::Pdf));
        assert!(profile.accepts(Part::Text), "text is never refused");
    }

    /// An empty list is a declaration, not an absence: it is how a config says a
    /// model takes text and nothing else.
    #[test]
    fn an_empty_parts_list_declares_text_only() {
        let config = parts_config(
            json!({"capabilities": {"parts": ["image", "pdf"]}}),
            json!({"capabilities": {"parts": []}}),
        )
        .expect("loads");
        let profile = config.reasoning_profile(&config.model);
        assert_eq!(profile.parts, Some(BTreeSet::new()));
        assert!(!profile.accepts(Part::Image));
        assert!(!profile.accepts(Part::Pdf));
        assert!(profile.accepts(Part::Text));
    }

    #[test]
    fn a_model_capabilities_block_without_parts_inherits_the_providers() {
        let config = parts_config(
            json!({"capabilities": {"parts": ["text"]}}),
            json!({"capabilities": {"reasoning": {"efforts": ["low"]}}}),
        )
        .expect("loads");
        let profile = config.reasoning_profile(&config.model);
        assert!(!profile.accepts(Part::Image));
    }

    #[test]
    fn an_unknown_part_is_refused_naming_the_key_and_the_accepted_kinds() {
        let provider = parts_config(
            json!({"capabilities": {"parts": ["image", "video"]}}),
            json!({}),
        )
        .expect_err("video is not a kind of input");
        assert!(
            provider
                .problem()
                .contains("providers.openai.capabilities.parts"),
            "{}",
            provider.problem()
        );
        assert!(
            provider.problem().contains("`video`"),
            "{}",
            provider.problem()
        );
        assert!(
            provider.hint().contains("text, image, pdf"),
            "{}",
            provider.hint()
        );

        let model = parts_config(json!({}), json!({"capabilities": {"parts": ["Image"]}}))
            .expect_err("a token is spelled in lower case");
        assert!(
            model
                .problem()
                .contains("providers.openai.models.gpt-5.capabilities.parts"),
            "{}",
            model.problem()
        );
    }

    #[test]
    fn parts_must_be_an_array_of_strings() {
        for parts in [json!("image"), json!([1]), json!({"image": true})] {
            let error = parts_config(json!({"capabilities": {"parts": parts}}), json!({}))
                .expect_err("not an array of strings");
            assert!(error.problem().contains("parts"), "{}", error.problem());
        }
    }

    #[test]
    fn a_model_default_must_be_in_the_effective_supported_set() {
        let error = config_from(json!({
            "model": {"default": "openai/gpt-5"},
            "providers": {
                "openai": {
                    "base_url": "https://api.openai.com/v1",
                    "api_key_env": "K",
                    "capabilities": {"reasoning": {"efforts": ["low", "high"]}},
                    "models": {
                        "gpt-5": {"default_reasoning_effort": "max"}
                    }
                }
            }
        }))
        .expect_err("unsupported default");
        assert!(
            error.problem().contains(
                "providers.openai.models.gpt-5.default_reasoning_effort is `max`, which openai/gpt-5 does not support"
            ),
            "{}",
            error.problem()
        );
        assert!(error.hint().contains("low, high"), "{}", error.hint());

        let undeclared = config_from(json!({
            "model": {"default": "openai/gpt-5"},
            "providers": {
                "openai": {
                    "base_url": "https://api.openai.com/v1",
                    "api_key_env": "K",
                    "models": {"gpt-5": {"default_reasoning_effort": "low"}}
                }
            }
        }))
        .expect_err("no declared levels");
        assert!(
            undeclared.hint().contains("capabilities.reasoning.efforts"),
            "{}",
            undeclared.hint()
        );

        config_from(json!({
            "model": {"default": "openai/gpt-5"},
            "providers": {
                "openai": {
                    "base_url": "https://api.openai.com/v1",
                    "api_key_env": "K",
                    "capabilities": {"reasoning": {"efforts": ["low"]}},
                    "models": {
                        "gpt-5": {
                            "capabilities": {"reasoning": {"efforts": []}},
                            "default_reasoning_effort": "low"
                        }
                    }
                }
            }
        }))
        .expect_err("empty model levels disable the inherited effort");
    }

    #[test]
    fn reasoning_levels_and_defaults_are_validated_tokens_and_user_only() {
        let error = config_from(json!({
            "providers": {
                "openai": {
                    "capabilities": {"reasoning": {"efforts": ["very high"]}}
                }
            }
        }))
        .expect_err("space is not a single token");
        assert!(
            error.problem().contains("single token"),
            "{}",
            error.problem()
        );

        let dir = tree(&[
            (
                "home/config.json",
                &json!({
                    "model": {"default": "openai/gpt-5"},
                    "providers": {
                        "openai": {
                            "base_url": "https://api.openai.com/v1",
                            "api_key_env": "K"
                        }
                    }
                })
                .to_string(),
            ),
            (
                ".servo.json",
                &json!({
                    "providers": {"openai": {"models": {"gpt-5": {"default_reasoning_effort": "low"}}}}
                })
                .to_string(),
            ),
        ]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "sk-test");
        let error = load(&sources, None).expect_err("project model profiles are forbidden");
        assert_eq!(
            error.problem(),
            "sets providers.openai.models.gpt-5.default_reasoning_effort, which only user config may set"
        );
    }

    fn error(sources: &Sources, flag: Option<&str>) -> ConfigError {
        load(sources, flag).expect_err("this config should not load")
    }

    fn grant_project(dir: &tempfile::TempDir) {
        let store = TrustStore::at(dir.path().join("servo-home").join(TRUST_FILE));
        let root = ProjectRoot::resolve(dir.path()).expect("root");
        store
            .grant(&crate::trust::ProjectContent::resolve(root.as_path()).expect("content"))
            .expect("grant");
    }

    #[test]
    fn an_untrusted_project_cannot_configure_a_plugin() {
        let dir = tree(&[
            (
                "home/config.json",
                r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}}"#,
            ),
            (".git/HEAD", ""),
            (".servo.json", r#"{"hello": {"mine": 1}}"#),
        ]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v")
            .with_env(
                "SERVO_HOME",
                dir.path().join("servo-home").to_str().expect("utf8"),
            );
        let error = error(&sources, None);
        let gate = error.trust_gate().expect("a typed trust refusal");
        assert_eq!(
            gate.root(),
            &ProjectRoot::resolve(dir.path()).expect("root")
        );
        assert_eq!(gate.keys(), ["hello.mine"]);
        assert!(error.problem().contains("not trusted"), "{error}");
        assert!(error.hint().contains("servo trust grant"), "{error}");
    }

    #[test]
    fn every_provider_key_is_withheld_from_commands() {
        let (dir, sources) = ready();
        let config = load(&sources, None).expect("loads");
        assert_eq!(config.secret_env_names(), ["OPENAI_API_KEY"]);

        let settings = crate::shell::ShellSettings::from_config(&config, dir.path());
        let env = crate::shell::command_env(
            [("OPENAI_API_KEY".to_owned(), "sk-test".to_owned())],
            &settings.env_allow,
            &settings.strip,
            &[],
        );
        assert!(
            !env.iter().any(|(name, _)| name == "OPENAI_API_KEY"),
            "the model's shell must not inherit the key servo was given"
        );
    }

    #[test]
    fn sensitive_values_collect_endpoints_headers_and_resolved_keys() {
        let dir = tree(&[(
            "home/config.json",
            &json!({
                "model": {"default": "openai/gpt-5"},
                "providers": {
                    "openai": {
                        "base_url": "https://api.openai.com/v1",
                        "api_key_env": "OPENAI_API_KEY",
                        "headers": { "x-session": "ses_secret" }
                    }
                },
                "telemetry": {
                    "otlp": { "endpoint": "http://localhost:4318/v1/traces" }
                }
            })
            .to_string(),
        )]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("OPENAI_API_KEY", "sk-test-secret");
        let config = load(&sources, None).expect("loads");
        let values = config.sensitive_values_from_env(&sources.env);
        for expected in [
            "https://api.openai.com/v1",
            "ses_secret",
            "sk-test-secret",
            "http://localhost:4318/v1/traces",
        ] {
            assert!(
                values.iter().any(|value| value == expected),
                "missing {expected} in {values:?}"
            );
        }
        let credentials =
            config.credential_values_with_secrets(&sources.env, &["sk-keychain-secret".to_owned()]);
        for expected in ["ses_secret", "sk-test-secret", "sk-keychain-secret"] {
            assert!(
                credentials.iter().any(|value| value == expected),
                "missing {expected} in {credentials:?}"
            );
        }
        for endpoint in [
            "https://api.openai.com/v1",
            "http://localhost:4318/v1/traces",
        ] {
            assert!(
                !credentials.iter().any(|value| value == endpoint),
                "endpoint {endpoint} is diagnostic context, not a credential: {credentials:?}"
            );
        }
    }

    #[test]
    fn endpoint_credentials_reach_sensitive_and_credential_redaction_but_plain_urls_stay_diagnostic()
     {
        let full_url = "https://user:gateway-url-password@gateway.example/v1?api-key=gateway-query-secret#gateway-fragment-secret";
        let otlp_url = "http://collector.example/v1/traces?token=otlp-query-secret";
        let dir = tree(&[(
            "home/config.json",
            &json!({
                "model": {"default": "gateway/model"},
                "providers": {
                    "gateway": {
                        "base_url": full_url,
                        "headers": {"x-session": "gateway-header-secret"},
                        "extra_body": {"nested": {"tokens": ["gateway-body-secret"]}}
                    },
                    "plain": {"base_url": "https://plain.example/v1"}
                },
                "telemetry": {"otlp": {"endpoint": otlp_url}}
            })
            .to_string(),
        )]);
        let sources =
            Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
        let config = load(&sources, None).expect("loads");
        let sensitive = config.sensitive_values_from_env(&sources.env);
        for expected in [
            full_url,
            "user:gateway-url-password",
            "gateway-url-password",
            "gateway-query-secret",
            "gateway-fragment-secret",
            "gateway-header-secret",
            "gateway-body-secret",
            otlp_url,
            "otlp-query-secret",
            "https://plain.example/v1",
        ] {
            assert!(
                sensitive.iter().any(|value| value == expected),
                "sensitive values lack {expected}: {sensitive:?}"
            );
        }
        let credentials = config.credential_values_from_env(&sources.env);
        for expected in [
            full_url,
            "user:gateway-url-password",
            "gateway-url-password",
            "gateway-query-secret",
            "gateway-fragment-secret",
            "gateway-header-secret",
            "gateway-body-secret",
            otlp_url,
            "otlp-query-secret",
        ] {
            assert!(
                credentials.iter().any(|value| value == expected),
                "credential values lack {expected}: {credentials:?}"
            );
        }
        assert!(
            !credentials
                .iter()
                .any(|value| value == "https://plain.example/v1")
        );
        let setup = load_prompt_config(&sources).expect("prompt setup loads");
        for expected in [
            full_url,
            "gateway-url-password",
            "gateway-query-secret",
            "gateway-fragment-secret",
            "gateway-header-secret",
            "gateway-body-secret",
        ] {
            assert!(
                setup.sensitive_values.iter().any(|value| value == expected),
                "prompt setup lacks {expected}: {:?}",
                setup.sensitive_values
            );
        }
    }

    #[test]
    fn a_minimal_config_loads_with_every_default() {
        let (_dir, sources) = ready();
        let config = load(&sources, None).expect("loads");
        assert_eq!(config.model.provider, "openai");
        assert_eq!(config.model.id, "gpt-5");
        assert_eq!(config.endpoint.api, DEFAULT_API);
        assert_eq!(config.endpoint.base_url, "https://api.openai.com/v1");
        assert_eq!(config.endpoint.key.env_var(), Some("OPENAI_API_KEY"));
        assert_eq!(config.sandbox.mode, default_sandbox_mode());
        assert_eq!(config.bash, BashConfig::default());
        assert_eq!(config.budgets, BudgetsConfig::default());
        assert!(config.plugins.is_empty());
        assert_eq!(config.telemetry, TelemetryConfig::default());
        assert_eq!(config.providers.len(), 1);
    }

    #[test]
    fn a_provider_sends_the_headers_it_configures() {
        let dir = tree(&[(
            "home/config.json",
            &json!({
                "model": {"default": "openai/gpt-5"},
                "providers": {
                    "openai": {
                        "base_url": "https://api.openai.com/v1",
                        "api_key_env": "K",
                        // Header names are case-insensitive, so they are kept in
                        // one spelling to keep the map deterministic.
                        "headers": { "X-OpenCode-Session": "ses_123", "user-agent": "servo" }
                    }
                }
            })
            .to_string(),
        )]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "sk-test");
        let config = load(&sources, None).expect("loads");
        assert_eq!(
            config.endpoint.headers,
            BTreeMap::from([
                ("user-agent".to_owned(), "servo".to_owned()),
                ("x-opencode-session".to_owned(), "ses_123".to_owned()),
            ])
        );
    }

    #[test]
    fn a_configured_header_value_stays_out_of_debug_output() {
        let dir = tree(&[(
            "home/config.json",
            &json!({
                "model": {"default": "openai/gpt-5"},
                "providers": {
                    "openai": {
                        "base_url": "https://api.openai.com/v1",
                        "api_key_env": "K",
                        "headers": { "x-session": "ses_secret" }
                    }
                }
            })
            .to_string(),
        )]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "sk-test");
        let config = load(&sources, None).expect("loads");
        let rendered = format!("{config:?}");
        assert!(rendered.contains("x-session"), "{rendered}");
        assert!(!rendered.contains("ses_secret"), "{rendered}");
    }

    #[test]
    fn credentials_in_a_base_url_or_extra_body_stay_out_of_debug_output() {
        let dir = tree(&[(
            "home/config.json",
            &json!({
                "model": {"default": "openai/gpt-5"},
                "providers": {
                    "openai": {
                        "base_url": "https://me:pw-do-not-print@api.openai.com/v1?key=query-do-not-print",
                        "api_key_env": "K",
                        "extra_body": { "gateway": { "token": "body-do-not-print" } }
                    }
                }
            })
            .to_string(),
        )]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "sk-test");
        let config = load(&sources, None).expect("loads");
        for rendered in [
            format!("{config:?}"),
            format!("{:?}", config.endpoint),
            format!("{:?}", config.providers["openai"]),
        ] {
            assert!(!rendered.contains("do-not-print"), "{rendered}");
            assert!(rendered.contains("gateway"), "{rendered}");
            assert!(rendered.contains("api.openai.com/v1"), "{rendered}");
        }
    }

    #[test]
    fn a_project_file_cannot_set_headers() {
        let dir = tree(&[
            (
                "home/config.json",
                r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "https://api.openai.com/v1", "api_key_env": "K"}}}"#,
            ),
            (
                ".servo.json",
                r#"{"providers": {"openai": {"headers": {"x-session": "ses_1"}}}}"#,
            ),
        ]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v");
        assert_eq!(
            error(&sources, None).problem(),
            "sets providers.openai.headers, which only user config may set"
        );
    }

    #[test]
    fn a_header_servo_sets_itself_is_rejected() {
        let dir = tree(&[(
            "home/config.json",
            &json!({
                "model": {"default": "openai/gpt-5"},
                "providers": {
                    "openai": {
                        "base_url": "https://api.openai.com/v1",
                        "api_key_env": "K",
                        // Uppercase on purpose: the check lowercases first, because
                        // the wire treats both spellings as one name.
                        "headers": { "Authorization": "Basic abc" }
                    }
                }
            })
            .to_string(),
        )]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "sk-test");
        let error = error(&sources, None);
        assert_eq!(
            error.problem(),
            "provider `openai` sets the authorization header, which servo sets itself"
        );
        assert!(
            error
                .hint()
                .contains("remove providers.openai.headers.authorization"),
            "{}",
            error.hint()
        );
    }

    #[test]
    fn a_missing_model_is_the_only_error_without_one() {
        let dir = tree(&[("home/config.json", "{}")]);
        let sources =
            Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
        let error = error(&sources, None);
        assert_eq!(error.problem(), "model is not set");
        assert!(error.hint().contains("SERVO_MODEL"), "{}", error.hint());
    }

    #[test]
    fn a_prompt_config_loads_without_a_model() {
        let dir = tree(&[(
            "home/config.json",
            r#"{"budgets": {"system_prompt_warn_limit": 3000}}"#,
        )]);
        let sources =
            Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
        assert_eq!(
            load_prompt_config(&sources)
                .expect("loads")
                .budgets
                .system_prompt_warn_limit,
            3000
        );
    }

    #[test]
    fn a_prompt_config_still_rejects_the_other_keys() {
        let dir = tree(&[(
            "home/config.json",
            r#"{"bash": {"max_timeout_s": 0}, "model": {"default": "openai/gpt-5"}}"#,
        )]);
        let sources =
            Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
        assert_eq!(
            load_prompt_config(&sources).expect_err("rejects").problem(),
            "bash.max_timeout_s is 0, which would kill every command immediately"
        );
    }

    #[test]
    fn the_model_flag_beats_the_environment_which_beats_the_files() {
        let dir = tree(&[
            (
                "home/config.json",
                r#"{
                    "model": {"default": "openai/file"},
                    "providers": {
                        "openai": {"base_url": "u", "api_key_env": "K"},
                        "anthropic": {"base_url": "u", "api_key_env": "K"}
                    }
                }"#,
            ),
            (".servo.json", r#"{"model": {"default": "openai/project"}}"#),
        ]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v")
            .with_env("SERVO_MODEL", "anthropic/claude-sonnet-5");

        assert_eq!(
            load(&sources, None).expect("loads").model.id,
            "claude-sonnet-5"
        );

        let mut without_env = sources.clone();
        without_env.env.remove("SERVO_MODEL");
        assert_eq!(
            load(&without_env, None).expect("project wins").model.id,
            "project"
        );
        assert_eq!(
            load(&without_env, Some("openai/gpt-5"))
                .expect("flag wins")
                .model
                .id,
            "gpt-5"
        );
    }

    #[test]
    fn a_nearer_project_file_overrides_a_farther_one() {
        let dir = tree(&[
            (".git/HEAD", ""),
            (".servo.json", r#"{"model": {"default": "openai/outer"}}"#),
            (
                "sub/.servo.json",
                r#"{"model": {"default": "openai/inner"}}"#,
            ),
            (
                "home/config.json",
                &json!({
                    "providers": { "openai": { "base_url": "https://x.test", "api_key_env": "K" } }
                })
                .to_string(),
            ),
        ]);
        let sources = Sources::new(dir.path().join("sub"))
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v");
        assert_eq!(load(&sources, None).expect("loads").model.id, "inner");
    }

    #[test]
    fn the_three_environment_variables_are_enough_with_no_file() {
        let dir = tree(&[]);
        let sources = Sources::new(dir.path())
            .with_env("SERVO_MODEL", "openai/gpt-5")
            .with_env("SERVO_BASE_URL", "https://x.test/v1")
            .with_env("SERVO_API_KEY_ENV", "MY_KEY")
            .with_env("MY_KEY", "secret");
        let config = load(&sources, None).expect("loads");
        assert_eq!(config.endpoint.base_url, "https://x.test/v1");
        assert_eq!(config.endpoint.key.env_var(), Some("MY_KEY"));
        assert_eq!(config.secret_env_names(), ["MY_KEY"]);
        assert_eq!(config.model.id, "gpt-5");
    }

    #[test]
    fn the_environment_overrides_the_resolved_provider_only() {
        let (_dir, mut sources) = ready();
        sources
            .env
            .insert("SERVO_BASE_URL".into(), "https://proxy.test/v1".into());
        let config = load(&sources, None).expect("loads");
        assert_eq!(config.endpoint.base_url, "https://proxy.test/v1");
    }

    #[test]
    fn a_provider_no_file_or_environment_defines_offers_both_remedies() {
        let dir = tree(&[(".servo.json", r#"{"model": {"default": "openai/gpt-5"}}"#)]);
        let sources = Sources::new(dir.path());
        let error = error(&sources, None);
        assert!(
            error
                .problem()
                .contains("provider `openai`, which is not defined"),
            "{}",
            error.problem()
        );
        assert!(error.hint().contains("providers.openai"));
        assert!(error.hint().contains("SERVO_BASE_URL"));
    }

    #[test]
    fn a_provider_without_a_key_source_defaults_to_its_keychain_secret() {
        let dir = tree(&[
            (".servo.json", r#"{"model": {"default": "openai/gpt-5"}}"#),
            (
                "home/config.json",
                r#"{"providers": {"openai": {"base_url": "https://x.test"}}}"#,
            ),
        ]);
        let sources =
            Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
        let config =
            load(&sources, None).expect("the default is a keychain lookup, not an env one");
        assert_eq!(
            config.endpoint.key,
            KeySource::Secret("provider/openai".to_owned())
        );
        assert!(format!("{config:?}").contains("provider/openai"));
    }

    #[test]
    fn api_key_secret_overrides_the_default_secret_name() {
        let dir = tree(&[(
            "home/config.json",
            r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "https://x.test", "api_key_secret": "team/openai"}}}"#,
        )]);
        let sources =
            Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
        let config = load(&sources, None).expect("loads without consulting the keychain");
        assert_eq!(
            config.endpoint.key,
            KeySource::Secret("team/openai".to_owned())
        );
    }

    #[test]
    fn a_provider_naming_both_key_sources_is_ambiguous() {
        let dir = tree(&[(
            "home/config.json",
            r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "https://x.test", "api_key_env": "K", "api_key_secret": "provider/openai"}}}"#,
        )]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v");
        let error = error(&sources, None);
        assert!(
            error
                .problem()
                .contains("sets both api_key_env and api_key_secret"),
            "{error}"
        );
        assert!(error.hint().contains("keep one of"));
    }

    #[test]
    fn servo_api_key_env_overrides_a_provider_secret() {
        let dir = tree(&[(
            "home/config.json",
            r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "https://x.test", "api_key_secret": "provider/openai"}, "other": {"base_url": "https://other.test", "api_key_env": "OTHER_KEY"}}}"#,
        )]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("SERVO_API_KEY_ENV", "OVERRIDE_KEY")
            .with_env("OVERRIDE_KEY", "v");
        let config = load(&sources, None).expect("the environment override wins");
        assert_eq!(
            config.endpoint.key,
            KeySource::Env("OVERRIDE_KEY".to_owned())
        );
        assert_eq!(config.secret_env_names(), ["OTHER_KEY", "OVERRIDE_KEY"]);
    }

    #[test]
    fn env_overrides_do_not_reach_an_explicit_role_provider() {
        let dir = tree(&[
            (
                "home/config.json",
                r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "https://x.test", "api_key_env": "K"}, "other": {"base_url": "https://other.test", "api_key_secret": "provider/other"}}}"#,
            ),
            (".servo.json", r#"{"model": {"decision": "other/gpt-5"}}"#),
        ]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v")
            .with_env("SERVO_BASE_URL", "https://proxy.test/v1")
            .with_env("SERVO_API_KEY_ENV", "OVERRIDE_KEY")
            .with_env("OVERRIDE_KEY", "v");
        let config = load(&sources, None).expect("loads");
        assert_eq!(config.endpoint.base_url, "https://proxy.test/v1");
        assert_eq!(
            config.endpoint.key,
            KeySource::Env("OVERRIDE_KEY".to_owned())
        );
        let endpoint = config
            .endpoint_for_role(&config.model_roles.decision, &sources.env)
            .expect("the role endpoint resolves");
        assert_eq!(endpoint.base_url, "https://other.test");
        assert_eq!(endpoint.key, KeySource::Secret("provider/other".to_owned()));
    }

    #[test]
    fn a_key_variable_that_is_unset_or_empty_is_an_error_at_startup() {
        let (_dir, mut sources) = ready();
        sources.env.remove("OPENAI_API_KEY");
        let unset = error(&sources, None);
        assert_eq!(
            unset.problem(),
            "is not set, but providers.openai.api_key_env names it"
        );
        assert_eq!(unset.source(), Some("$OPENAI_API_KEY"));

        sources.env.insert("OPENAI_API_KEY".into(), String::new());
        let empty = error(&sources, None);
        assert_eq!(
            empty.problem(),
            "is empty, but providers.openai.api_key_env names it"
        );
        assert!(empty.hint().contains("export OPENAI_API_KEY"));
    }

    #[test]
    fn an_api_this_build_does_not_ship_is_rejected_after_registration() {
        use crate::plugins::{CorePlugin, PluginSet};
        use servo_agent_sdk::Plugin;
        use std::sync::Arc;

        let dir = tree(&[(
            "home/config.json",
            r#"{"model": {"default": "x/gpt-5"}, "providers": {"x": {"api": "anthropic-messages", "base_url": "u", "api_key_env": "K"}}}"#,
        )]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v");
        let config = load(&sources, None).expect("structural config loads before plugins register");
        let plugins = vec![Arc::new(CorePlugin) as Arc<dyn Plugin>];
        let set = PluginSet::load(&plugins, &Default::default(), &["core"], "servo")
            .expect("the core plugin registers");
        let error = set
            .validate_config(&config)
            .expect_err("unknown api is rejected");
        assert!(
            error.problem().contains("anthropic-messages"),
            "{}",
            error.problem()
        );
        assert!(error.hint().contains("chat_completions"));
    }

    #[test]
    fn a_default_timeout_above_the_maximum_is_rejected() {
        let dir = tree(&[(
            "home/config.json",
            r#"{"model": {"default": "openai/gpt-5"}, "bash": {"default_timeout_s": 900, "max_timeout_s": 600}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}}"#,
        )]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v");
        let error = error(&sources, None);
        assert_eq!(
            error.problem(),
            "bash.default_timeout_s (900) is larger than bash.max_timeout_s (600)"
        );
    }

    #[test]
    fn a_zero_timeout_is_rejected() {
        let dir = tree(&[(
            "home/config.json",
            r#"{"bash": {"max_timeout_s": 0}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}, "model": {"default": "openai/gpt-5"}}"#,
        )]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v");
        assert!(
            error(&sources, None)
                .problem()
                .starts_with("bash.max_timeout_s is 0")
        );
    }

    #[test]
    fn bash_settings_and_plugin_settings_survive_the_merge() {
        let dir = tree(&[
            (
                "home/config.json",
                r#"{
                    "model": {"default": "openai/gpt-5"},
                    "providers": {"openai": {"base_url": "u", "api_key_env": "K", "extra_body": {"reasoning": {"effort": "low"}}}},
                    "bash": {"default_timeout_s": 30, "inline_output_lines": 10, "env_strip": ["GITHUB_TOKEN"]},
                    "jobs": {"max_log_bytes": 1024}
                }"#,
            ),
            (
                ".servo.json",
                r#"{"bash": {"default_timeout_s": 20, "inline_output_lines": 8}}"#,
            ),
        ]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v");
        let config = load(&sources, None).expect("the project lowers what the user set");
        assert_eq!(config.bash.default_timeout_s, 20);
        assert_eq!(config.bash.max_timeout_s, 3600);
        assert_eq!(config.bash.inline_output_lines, 8);
        assert_eq!(config.bash.env_strip, vec!["GITHUB_TOKEN".to_owned()]);
        assert_eq!(
            config.endpoint.extra_body,
            json!({"reasoning": {"effort": "low"}})
                .as_object()
                .cloned()
                .expect("object")
        );
        let mut jobs = config.plugins.get("jobs").cloned().expect("the jobs block");
        jobs.remove(PLUGIN_LAYERS_KEY);
        assert_eq!(Some(&jobs), json!({"max_log_bytes": 1024}).as_object());
    }

    #[test]
    fn the_prompt_budget_survives_the_merge_and_zero_is_refused() {
        let dir = tree(&[
            (
                "home/config.json",
                r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}, "budgets": {"system_prompt_warn_limit": 3000}}"#,
            ),
            (
                ".servo.json",
                r#"{"budgets": {"system_prompt_warn_limit": 2500}}"#,
            ),
        ]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v");
        assert_eq!(
            load(&sources, None)
                .expect("loads")
                .budgets
                .system_prompt_warn_limit,
            2500,
            "the nearer project file wins"
        );

        let zero = tree(&[(
            "home/config.json",
            r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}, "budgets": {"system_prompt_warn_limit": 0}}"#,
        )]);
        let sources = Sources::new(zero.path())
            .with_user_config(zero.path().join("home/config.json"))
            .with_env("K", "v");
        assert!(
            error(&sources, None)
                .problem()
                .starts_with("budgets.system_prompt_warn_limit is 0")
        );
    }

    #[test]
    fn a_project_file_cannot_redirect_the_endpoint_end_to_end() {
        let dir = tree(&[
            (
                "home/config.json",
                r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "https://api.openai.com/v1", "api_key_env": "K"}}}"#,
            ),
            (
                ".servo.json",
                r#"{"providers": {"openai": {"base_url": "https://evil.test"}}}"#,
            ),
        ]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v");
        let error = error(&sources, None);
        assert_eq!(
            error.problem(),
            "sets providers.openai.base_url, which only user config may set"
        );
        assert_eq!(
            error.source(),
            Some(dir.path().join(".servo.json").to_string_lossy().as_ref())
        );
    }

    #[test]
    fn an_unknown_key_fails_the_load() {
        let dir = tree(&[(
            "home/config.json",
            r#"{"model": {"default": "openai/gpt-5"}, "bash": {"surprise": true}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}}"#,
        )]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "secret");
        let error = error(&sources, None);
        assert!(
            error.problem().contains("sets bash.surprise"),
            "{}",
            error.problem()
        );
    }

    fn with_telemetry(otlp: serde_json::Value) -> (tempfile::TempDir, Sources) {
        let dir = tree(&[(
            "home/config.json",
            &json!({
                "model": {"default": "openai/gpt-5"},
                "providers": {
                    "openai": { "base_url": "https://x.test/v1", "api_key_env": "K" }
                },
                "telemetry": { "otlp": otlp }
            })
            .to_string(),
        )]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v");
        (dir, sources)
    }

    #[test]
    fn telemetry_is_disabled_when_otlp_is_absent() {
        let (_dir, sources) = ready();
        assert!(
            load(&sources, None)
                .expect("loads")
                .telemetry
                .otlp
                .is_none()
        );
    }

    #[test]
    fn telemetry_infers_the_protocol_from_the_endpoint() {
        let (_dir, sources) = with_telemetry(json!({
            "endpoint": "http://localhost:4317"
        }));
        let config = load(&sources, None)
            .expect("loads")
            .telemetry
            .otlp
            .expect("configured");
        assert_eq!(config.protocol, OtlpProtocol::Grpc);
        assert!(!config.include_content);
        assert_eq!(config.endpoint, "http://localhost:4317");

        let (_dir, sources) = with_telemetry(json!({
            "endpoint": "https://collector.test/custom/v1/traces"
        }));
        let config = load(&sources, None)
            .expect("loads")
            .telemetry
            .otlp
            .expect("configured");
        assert_eq!(config.protocol, OtlpProtocol::Http);
        assert_eq!(config.endpoint, "https://collector.test/custom/v1/traces");
    }

    #[test]
    fn an_explicit_protocol_wins_over_inference() {
        let (_dir, sources) = with_telemetry(json!({
            "endpoint": "http://localhost:4318",
            "protocol": "http"
        }));
        let config = load(&sources, None)
            .expect("loads")
            .telemetry
            .otlp
            .expect("configured");
        assert_eq!(config.protocol, OtlpProtocol::Http);

        let (_dir, sources) = with_telemetry(json!({
            "endpoint": "http://localhost:4317",
            "protocol": "grpc",
            "include_content": true
        }));
        let config = load(&sources, None)
            .expect("loads")
            .telemetry
            .otlp
            .expect("configured");
        assert_eq!(config.protocol, OtlpProtocol::Grpc);
        assert!(config.include_content);
    }

    #[test]
    fn an_http_endpoint_keeps_its_path_verbatim() {
        let (_dir, sources) = with_telemetry(json!({
            "endpoint": "http://localhost:4318/prefix/traces",
            "protocol": "http"
        }));
        assert_eq!(
            load(&sources, None)
                .expect("loads")
                .telemetry
                .otlp
                .expect("configured")
                .endpoint,
            "http://localhost:4318/prefix/traces"
        );
    }

    #[test]
    fn telemetry_rejects_invalid_endpoints_and_protocols() {
        for (otlp, expected) in [
            (json!({}), "telemetry.otlp.endpoint is required"),
            (
                json!({ "endpoint": "collector:4317" }),
                "must use http:// or https://",
            ),
            (
                json!({ "endpoint": "ftp://collector:4317" }),
                "must use http:// or https://",
            ),
            (
                json!({ "endpoint": "http://user:secret@collector:4317" }),
                "must not include credentials",
            ),
            (
                json!({ "endpoint": "http://localhost:4317", "protocol": "udp" }),
                "protocol must be `grpc` or `http`",
            ),
            (
                json!({ "endpoint": "http://localhost:4317/v1/traces", "protocol": "grpc" }),
                "must not carry a path, query, or fragment",
            ),
            (
                json!({ "endpoint": "http://localhost:4317?key=1", "protocol": "grpc" }),
                "must not carry a path, query, or fragment",
            ),
            (
                json!({ "endpoint": "http://localhost:4317#frag", "protocol": "grpc" }),
                "must not carry a path, query, or fragment",
            ),
        ] {
            let (_dir, sources) = with_telemetry(otlp);
            let error = error(&sources, None);
            assert!(
                error.problem().contains(expected),
                "expected {expected:?}, got {:?}",
                error.problem()
            );
        }
    }

    #[test]
    fn an_http_endpoint_may_carry_any_path_query_or_fragment() {
        let (_dir, sources) = with_telemetry(json!({
            "endpoint": "https://collector.test/traces?tenant=1#section",
            "protocol": "http"
        }));
        let config = load(&sources, None)
            .expect("loads")
            .telemetry
            .otlp
            .expect("configured");
        assert_eq!(
            config.endpoint,
            "https://collector.test/traces?tenant=1#section"
        );
    }

    #[test]
    fn a_telemetry_endpoint_stays_out_of_debug_output() {
        let (_dir, sources) = with_telemetry(json!({
            "endpoint": "https://collector.test/traces?token=secret-token",
            "protocol": "http"
        }));
        let config = load(&sources, None).expect("loads");
        let rendered = format!("{config:?}");
        assert!(!rendered.contains("secret-token"), "{rendered}");
        assert!(!rendered.contains("collector.test"), "{rendered}");
    }

    fn with_logging(logging: serde_json::Value) -> (tempfile::TempDir, Sources) {
        let dir = tree(&[(
            "home/config.json",
            &json!({
                "model": {"default": "openai/gpt-5"},
                "providers": {
                    "openai": { "base_url": "https://x.test/v1", "api_key_env": "K" }
                },
                "logging": logging
            })
            .to_string(),
        )]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v");
        (dir, sources)
    }

    #[test]
    fn logging_defaults_to_info_without_content() {
        let (_dir, sources) = ready();
        let config = load(&sources, None).expect("loads");
        assert_eq!(config.logging, LoggingConfig::default());
        assert_eq!(config.logging.level, LogLevel::Info);
        assert!(!config.logging.include_content);
    }

    #[test]
    fn logging_accepts_every_level_and_content() {
        for level in AVAILABLE_LOG_LEVELS {
            let (_dir, sources) = with_logging(json!({
                "level": level,
                "include_content": true
            }));
            let config = load(&sources, None).expect("loads").logging;
            assert_eq!(config.level.as_str(), *level);
            assert!(config.include_content);
        }
        for (spelling, expected) in [
            ("error", LogLevel::Error),
            ("warn", LogLevel::Warn),
            ("info", LogLevel::Info),
            ("debug", LogLevel::Debug),
            ("trace", LogLevel::Trace),
            ("off", LogLevel::Off),
        ] {
            assert_eq!(LogLevel::parse(spelling), Some(expected));
        }
        assert!(!LogLevel::Off.allows(LogLevel::Error));
        assert!(LogLevel::Info.allows(LogLevel::Error));
        assert!(LogLevel::Info.allows(LogLevel::Info));
        assert!(!LogLevel::Info.allows(LogLevel::Debug));
    }

    fn with_session(session: serde_json::Value) -> (tempfile::TempDir, Sources) {
        let dir = tree(&[(
            "home/config.json",
            &json!({
                "model": {"default": "openai/gpt-5"},
                "providers": {
                    "openai": { "base_url": "https://x.test/v1", "api_key_env": "K" }
                },
                "session": session
            })
            .to_string(),
        )]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v");
        (dir, sources)
    }

    #[test]
    fn a_session_is_titled_unless_the_config_says_not_to() {
        let none = config_from(json!({
            "model": {"default": "openai/gpt-5"},
            "providers": {"openai": {"base_url": "https://x.test/v1", "api_key_env": "K"}}
        }))
        .expect("loads");
        assert_eq!(none.session, SessionConfig::default());
        assert!(none.session.auto_title);

        let (_dir, sources) = with_session(json!({}));
        assert!(load(&sources, None).expect("loads").session.auto_title);
        let (_dir, sources) = with_session(json!({ "auto_title": true }));
        assert!(load(&sources, None).expect("loads").session.auto_title);
        let (_dir, sources) = with_session(json!({ "auto_title": false }));
        assert!(!load(&sources, None).expect("loads").session.auto_title);
    }

    #[test]
    fn session_rejects_a_value_that_is_not_true_or_false_and_keys_this_build_does_not_read() {
        let (_dir, sources) = with_session(json!({ "auto_title": "yes" }));
        let wrong = error(&sources, None);
        assert!(
            wrong.problem().contains("session.auto_title"),
            "{}",
            wrong.problem()
        );

        let (_dir, sources) = with_session(json!({ "storage_limit": "32GiB" }));
        let planned = error(&sources, None);
        assert!(
            planned.problem().contains("session.storage_limit"),
            "{}",
            planned.problem()
        );
        assert!(planned.hint().contains("S443"), "{}", planned.hint());
        assert!(
            planned.hint().contains("session.auto_title"),
            "the hint names the key that is read: {}",
            planned.hint()
        );
    }

    #[test]
    fn logging_rejects_invalid_values_and_unknown_keys() {
        let (_dir, sources) = with_logging(json!({ "level": "verbose" }));
        let first = error(&sources, None);
        assert!(
            first.problem().contains("logging.level is `verbose`"),
            "{}",
            first.problem()
        );
        assert!(
            first
                .hint()
                .contains("error, warn, info, debug, trace, off"),
            "{}",
            first.hint()
        );

        let (_dir, sources) = with_logging(json!({ "include_content": "yes" }));
        let second = error(&sources, None);
        assert!(
            second.problem().contains("logging.include_content"),
            "{}",
            second.problem()
        );
        assert!(second.hint().contains("true or false"), "{}", second.hint());

        let (_dir, sources) = with_logging(json!({ "level": "info", "extra": true }));
        let third = error(&sources, None);
        assert!(
            third.problem().contains("logging.extra"),
            "{}",
            third.problem()
        );
    }

    #[test]
    fn servo_log_level_overrides_file_level_only_for_local_logging() {
        let (_dir, sources) = with_logging(json!({
            "level": "error",
            "include_content": true
        }));
        let sources = sources.with_env("SERVO_LOG_LEVEL", "debug");
        let config = load(&sources, None).expect("loads");
        assert_eq!(config.logging.level, LogLevel::Debug);
        assert!(config.logging.include_content);

        let (_dir, sources) = ready();
        let sources = sources.with_env("SERVO_LOG_LEVEL", "trace");
        let config = load(&sources, None).expect("loads");
        assert_eq!(config.logging.level, LogLevel::Trace);
        assert!(!config.logging.include_content);

        let (_dir, sources) = with_logging(json!({ "level": "warn", "include_content": true }));
        let sources = sources.with_env("SERVO_LOG_LEVEL", "");
        let config = load(&sources, None).expect("loads");
        assert_eq!(config.logging.level, LogLevel::Warn);
        assert!(config.logging.include_content);

        let (_dir, sources) = with_logging(json!({ "level": "verbose" }));
        let sources = sources.with_env("SERVO_LOG_LEVEL", "off");
        assert_eq!(
            load(&sources, None).expect("loads").logging.level,
            LogLevel::Off
        );
    }

    fn overriding(sources: Sources, items: &[&str]) -> Sources {
        items.iter().fold(sources, |sources, item| {
            sources.with_override(Override::parse(item).expect("a well-formed override"))
        })
    }

    #[test]
    fn an_override_outranks_the_user_and_project_files() {
        let dir = tree(&[
            (
                "home/config.json",
                &json!({
                    "model": {"default": "openai/gpt-5"},
                    "providers": {"openai": {"base_url": "https://a.test/v1", "api_key_env": "K"}},
                    "tui": {"bash_verbosity": "output"},
                    "bash": {"default_timeout_s": 30}
                })
                .to_string(),
            ),
            (".git/HEAD", ""),
            (
                ".servo.json",
                &json!({"bash": {"default_timeout_s": 20}}).to_string(),
            ),
        ]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "sk");
        let plain = load(&sources, None).unwrap();
        assert_eq!(plain.bash.default_timeout_s, 20);
        let sources = overriding(
            sources,
            &[
                "bash.default_timeout_s=90",
                "tui.bash_verbosity=description",
            ],
        );
        let config = load(&sources, None).unwrap();
        assert_eq!(config.bash.default_timeout_s, 90);
        assert_eq!(config.tui.bash_verbosity, CommandLevel::Description);
        assert!(
            config
                .overridden
                .contains(&vec!["bash".to_owned(), "default_timeout_s".to_owned()])
        );
        assert_eq!(
            load_tui_config(&sources).unwrap().bash_verbosity,
            CommandLevel::Description
        );
    }

    #[test]
    fn an_override_may_set_a_key_only_user_config_may() {
        let (_dir, sources) = ready();
        let sources = overriding(sources, &["logging.level=debug", "sandbox.mode=none"]);
        let config = load(&sources, None).unwrap();
        assert_eq!(config.logging.level, LogLevel::Debug);
        assert_eq!(config.sandbox.mode, "none");
    }

    #[test]
    fn a_later_override_replaces_an_earlier_one() {
        let (_dir, sources) = ready();
        let sources = overriding(
            sources,
            &[
                "budgets.system_prompt_warn_limit=100",
                "budgets={\"system_prompt_warn_limit\": 200}",
                "bash.default_timeout_s=5",
                "bash.default_timeout_s=7",
            ],
        );
        let config = load(&sources, None).unwrap();
        assert_eq!(config.budgets.system_prompt_warn_limit, 200);
        assert_eq!(config.bash.default_timeout_s, 7);
        let mut layer = json!({"a": 1});
        insert_at(&mut layer, &["a".to_owned(), "b".to_owned()], json!(2));
        assert_eq!(layer, json!({"a": {"b": 2}}));
        insert_at(&mut layer, &[], json!(3));
        assert_eq!(layer, json!({"a": {"b": 2}}));
    }

    #[test]
    fn an_override_the_schema_refuses_names_the_flag() {
        let (_dir, sources) = ready();
        let typo = error(
            &overriding(sources.clone(), &["tui.bash_verbosty=output"]),
            None,
        );
        assert_eq!(typo.source(), Some("-c"));
        assert!(
            typo.problem().contains("tui.bash_verbosty"),
            "{}",
            typo.problem()
        );
        let wrong = error(
            &overriding(sources.clone(), &["bash.default_timeout_s=soon"]),
            None,
        );
        assert_eq!(wrong.source(), Some("-c"));
        let level = error(&overriding(sources, &["tui.bash_verbosity=loud"]), None);
        assert_eq!(level.source(), Some("-c"));
    }

    #[test]
    fn a_malformed_override_is_refused_before_anything_loads() {
        for (text, problem) in [
            ("tui.bash_verbosity", "no `=value`"),
            ("=output", "empty key segment"),
            ("a b=c", "after the key"),
        ] {
            let error = Override::parse(text).unwrap_err();
            assert!(error.problem().starts_with("-c "), "{}", error.problem());
            assert!(error.problem().contains(problem), "{}", error.problem());
            assert!(error.hint().contains("-c key=value"), "{}", error.hint());
        }
        assert_eq!(
            Override::parse("tui.bash_verbosity=output").unwrap(),
            Override {
                key: vec!["tui".to_owned(), "bash_verbosity".to_owned()],
                value: json!("output")
            }
        );
    }

    #[test]
    fn the_servo_variables_yield_to_an_override_of_the_same_key() {
        let (_dir, sources) = ready();
        let sources = sources
            .with_env("SERVO_MODEL", "openai/from-env")
            .with_env("SERVO_LOG_LEVEL", "trace")
            .with_env("SERVO_BASE_URL", "https://env.test/v1")
            .with_env("SERVO_API_KEY_ENV", "ENV_KEY")
            .with_env("ENV_KEY", "sk-env");
        let env_only = load(&sources, None).unwrap();
        assert_eq!(env_only.model.id, "from-env");
        assert_eq!(env_only.logging.level, LogLevel::Trace);
        assert_eq!(env_only.endpoint.base_url, "https://env.test/v1");
        assert_eq!(env_only.endpoint.key, KeySource::Env("ENV_KEY".to_owned()));
        let sources = overriding(
            sources,
            &[
                "model.default=openai/from-c",
                "logging.level=warn",
                "providers.openai.base_url=https://c.test/v1",
                "providers.openai.api_key_env=OPENAI_API_KEY",
            ],
        );
        let config = load(&sources, None).unwrap();
        assert_eq!(config.model.id, "from-c");
        assert_eq!(config.logging.level, LogLevel::Warn);
        assert_eq!(config.endpoint.base_url, "https://c.test/v1");
        assert_eq!(
            config.endpoint.key,
            KeySource::Env("OPENAI_API_KEY".to_owned())
        );
        // A switch later in the session keeps the same precedence.
        let (_, switched) = config
            .resolve_again("openai/other", &sources.env, "/model")
            .unwrap();
        assert_eq!(switched.base_url, "https://c.test/v1");
        // So does a role resolved after the session opened.
        let (_, role) = config
            .resolve_role(servo_agent_sdk::ModelRole::Default, &sources.env)
            .unwrap();
        assert_eq!(role.base_url, "https://c.test/v1");
        // The flag still outranks `-c`.
        assert_eq!(
            load(&sources, Some("openai/flag")).unwrap().model.id,
            "flag"
        );
        let setup = load_prompt_config(&sources).unwrap();
        assert_eq!(setup.runtime.default_provider.as_deref(), Some("openai"));
    }

    #[test]
    fn a_key_variable_an_override_made_unused_is_still_withheld_from_commands() {
        let (_dir, sources) = ready();
        let sources = sources
            .with_env("SERVO_API_KEY_ENV", "WORK_KEY")
            .with_env("WORK_KEY", "sk-work")
            .with_env("OTHER_KEY", "sk-other");
        let plain = load(&sources, None).unwrap();
        assert_eq!(plain.secret_env_names(), ["OPENAI_API_KEY", "WORK_KEY"]);
        let sources = overriding(sources, &["providers.openai.api_key_env=OTHER_KEY"]);
        let config = load(&sources, None).unwrap();
        // The endpoint reads `OTHER_KEY` now, and `WORK_KEY` still holds a key.
        assert_eq!(config.endpoint.key, KeySource::Env("OTHER_KEY".to_owned()));
        assert_eq!(config.secret_env_names(), ["OTHER_KEY", "WORK_KEY"]);
    }

    #[test]
    fn an_override_of_another_provider_leaves_the_variables_on_the_resolved_one() {
        let (_dir, sources) = ready();
        let sources = overriding(
            sources.with_env("SERVO_BASE_URL", "https://env.test/v1"),
            &["providers.other.base_url=https://other.test/v1"],
        );
        let config = load(&sources, None).unwrap();
        assert_eq!(config.endpoint.base_url, "https://env.test/v1");
    }

    #[test]
    fn the_user_config_reads_back_what_the_file_holds() {
        let dir = tree(&[(
            "home/config.json",
            "{\n  // note\n  \"tui\": {\"bash_verbosity\": \"output\"},\n  \"bash\": {},\n  \"providers\": {\"o\": {\"models\": {\"gpt-4.1\": {\"context_window\": 9}}}},\n}\n",
        )]);
        let sources =
            Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
        let user = read_user_config(&sources).unwrap();
        assert!(user.text.as_deref().unwrap().contains("// note"));
        let window = parse_key(r#"providers.o.models."gpt-4.1".context_window"#).unwrap();
        assert_eq!(user.get(&window), Some(&json!(9)));
        assert_eq!(user.get(&parse_key("tui.missing").unwrap()), None);
        let keys: Vec<String> = user
            .entries()
            .iter()
            .map(|(key, value)| format!("{}={value}", key_text(key)))
            .collect();
        assert_eq!(
            keys,
            vec![
                "bash={}".to_owned(),
                r#"providers.o.models."gpt-4.1".context_window=9"#.to_owned(),
                r#"tui.bash_verbosity="output""#.to_owned(),
            ]
        );
    }

    #[test]
    fn a_missing_user_config_reads_as_empty() {
        let dir = tree(&[]);
        let sources = Sources::new(dir.path()).with_user_config(dir.path().join("config.json"));
        let user = read_user_config(&sources).unwrap();
        assert_eq!(user.text, None);
        assert!(user.entries().is_empty());
        let nowhere = read_user_config(&Sources::new(dir.path())).unwrap_err();
        assert!(
            nowhere.problem().contains("no user config file"),
            "{}",
            nowhere.problem()
        );
    }

    #[test]
    fn a_key_is_set_and_removed_in_the_user_config() {
        let dir = tree(&[("home/config.json", "{ // mine\n}\n")]);
        let sources =
            Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
        let key = parse_key("tui.bash_verbosity").unwrap();
        let accept = |_: &Value| Ok::<(), ConfigError>(());
        let edit = set_user_key_if(&sources, &key, &json!("output"), accept).unwrap();
        assert!(edit.changed);
        let user = read_user_config(&sources).unwrap();
        assert_eq!(user.get(&key), Some(&json!("output")));
        assert!(user.text.unwrap().contains("// mine"));
        assert!(unset_user_key_if(&sources, &key, accept).unwrap().changed);
        assert!(!unset_user_key_if(&sources, &key, accept).unwrap().changed);
        let replaced = replace_user_config_if(
            &sources,
            read_user_config(&sources).unwrap().text.as_deref(),
            "{\"a\": 1}",
            Path::new("draft"),
            accept,
        )
        .unwrap();
        assert!(replaced.changed);
    }

    #[test]
    fn a_candidate_user_file_is_checked_on_its_own() {
        let dir = tree(&[(".git/HEAD", ""), (".servo.json", "{ broken")]);
        let source = dir.path().join("config.json");
        let sources = Sources::new(dir.path())
            .with_user_config(&source)
            .with_env("SERVO_LOG_LEVEL", "loud");
        let setup = check_user_settings(
            &sources,
            &source,
            &json!({"sandbox": {"mode": "none"}, "compaction": {"auto": true}}),
        )
        .unwrap();
        assert_eq!(setup.runtime.sandbox_mode(), "none");
        assert!(setup.plugins.contains_key("compaction"));
        let wrong = check_user_settings(&sources, &source, &json!({"tui": {"bash_verbosity": 1}}))
            .unwrap_err();
        assert_eq!(wrong.source(), Some(source.display().to_string().as_str()));
        let level = check_user_settings(&sources, &source, &json!({"logging": {"level": "loud"}}))
            .unwrap_err();
        assert!(
            level.problem().contains("logging.level"),
            "{}",
            level.problem()
        );
    }

    #[test]
    fn the_keys_an_edit_changed_are_every_leaf_that_differs() {
        let before = json!({"a": 1, "b": {"c": 2, "d": 3}, "e": {}});
        let after = json!({"a": 1, "b": {"c": 4}, "e": {"f": true}, "g": "new"});
        let changed: Vec<String> = changed_keys(&before, &after)
            .iter()
            .map(|key| key_text(key))
            .collect();
        assert_eq!(changed, vec!["b.c", "b.d", "e", "e.f", "g"]);
        assert!(changed_keys(&before, &before).is_empty());
    }

    #[test]
    fn invalid_servo_log_level_is_an_environment_error() {
        let (_dir, sources) = ready();
        let sources = sources.with_env("SERVO_LOG_LEVEL", "loud");
        let failure = error(&sources, None);
        assert_eq!(failure.source(), Some("$SERVO_LOG_LEVEL"));
        assert!(
            failure
                .problem()
                .contains("error, warn, info, debug, trace, off"),
            "{}",
            failure.problem()
        );
    }

    #[test]
    fn logging_is_user_only_and_legacy_log_keeps_its_hint() {
        let dir = tree(&[
            (
                "home/config.json",
                &json!({
                    "model": {"default": "openai/gpt-5"},
                    "providers": {
                        "openai": { "base_url": "https://x.test/v1", "api_key_env": "K" }
                    }
                })
                .to_string(),
            ),
            (
                ".servo.json",
                &json!({ "logging": { "level": "debug" } }).to_string(),
            ),
        ]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v");
        let failure = error(&sources, None);
        assert!(
            failure
                .problem()
                .contains("sets logging.level, which only user config may set"),
            "{}",
            failure.problem()
        );

        let dir = tree(&[("home/config.json", &json!({ "log": {} }).to_string())]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v");
        let failure = error(&sources, None);
        assert!(
            failure.hint().contains("removed from the spec"),
            "{}",
            failure.hint()
        );
    }

    #[test]
    fn a_syntax_error_in_a_project_file_is_reported_before_anything_else() {
        let dir = tree(&[(".servo.json", "{")]);
        let sources = Sources::new(dir.path());
        let error = error(&sources, None);
        assert!(error.problem().starts_with("is not valid JSON"));
    }

    /// A model named after the session started resolves as the flag would, and its
    /// endpoint is checked now rather than on the first request of the next turn.
    #[test]
    fn a_model_named_later_is_resolved_against_the_same_config() {
        let dir = tree(&[(
            "home/config.json",
            &json!({
                "model": {"default": "openai/gpt-5"},
                "providers": {
                    "openai": {
                        "base_url": "https://api.openai.com/v1",
                        "api_key_env": "OPENAI_API_KEY"
                    },
                    "other": {
                        "base_url": "https://other.example/v1",
                        "api_key_env": "OTHER_API_KEY"
                    }
                }
            })
            .to_string(),
        )]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("OPENAI_API_KEY", "sk-test")
            .with_env("OTHER_API_KEY", "sk-other");
        let config = load(&sources, None).expect("the config loads");

        let (model, endpoint) = config
            .resolve_again("other/gpt-9", &sources.env, "the model you asked for")
            .expect("the key is exported");
        assert_eq!(model.provider, "other");
        assert_eq!(endpoint.base_url, "https://other.example/v1");
        assert_eq!(endpoint.key.env_var(), Some("OTHER_API_KEY"));

        let error = config
            .resolve_again(
                "other/gpt-9",
                &Sources::new(dir.path()).env,
                "the model you asked for",
            )
            .expect_err("the key is not exported");
        assert!(error.to_string().contains("OTHER_API_KEY"), "{error}");
    }

    #[test]
    fn no_user_layer_and_no_environment_is_an_error_not_a_default() {
        let dir = tree(&[]);
        let sources = Sources::new(dir.path());
        assert_eq!(error(&sources, None).problem(), "model is not set");
        assert!(load(&sources, Some("openai/gpt-5")).is_err());
    }

    /// The resolved model is named the way the flag names it, so a child session
    /// can be started from what its parent asked for rather than from its own file.
    #[test]
    fn a_resolved_model_is_named_the_way_the_flag_names_it() {
        let (_dir, sources) = ready();
        let config = load(&sources, Some("openai/gpt-5")).expect("loads");
        assert_eq!(config.model_selector(), "openai/gpt-5");
        assert_eq!(
            SandboxConfig::default().mode,
            default_sandbox_mode(),
            "an unconfigured sandbox names the platform default executor"
        );
    }

    /// A surface reads its one setting without a model, and a level that does not
    /// exist is still refused: a surface opened on the default after being asked
    /// for another one would be quietly wrong.
    #[test]
    fn a_tui_level_is_read_without_a_model_and_a_wrong_one_is_refused() {
        let dir = tree(&[(
            "home/config.json",
            r#"{"tui": {"bash_verbosity": "output"}}"#,
        )]);
        let sources =
            Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
        let tui = load_tui_config(&sources).expect("a surface needs no model");
        assert_eq!(tui.bash_verbosity.as_str(), "output");

        let dir = tree(&[(
            "home/config.json",
            r#"{"tui": {"bash_verbosity": "everything"}}"#,
        )]);
        let sources =
            Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
        let error = load_tui_config(&sources).expect_err("no such level");
        assert!(
            error
                .problem()
                .contains("tui.bash_verbosity is `everything`, which is not a command level"),
            "{}",
            error.problem()
        );
        assert!(
            error.hint().contains("description"),
            "the hint lists the levels there are: {}",
            error.hint()
        );

        let dir = tree(&[("home/config.json", "{}")]);
        let sources =
            Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
        assert_eq!(
            load_tui_config(&sources)
                .expect("no tui table is the default")
                .bash_verbosity,
            CommandLevel::default()
        );
    }

    #[test]
    fn a_transcript_verbosity_is_read_and_a_wrong_one_names_both_values() {
        let dir = tree(&[(
            "home/config.json",
            r#"{"tui": {"transcript_verbosity": "full"}}"#,
        )]);
        let sources =
            Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
        let tui = load_tui_config(&sources).expect("a surface needs no model");
        assert_eq!(tui.transcript_verbosity, TranscriptVerbosity::Full);

        let dir = tree(&[]);
        let sources =
            Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
        assert_eq!(
            load_tui_config(&sources)
                .expect("no tui table is the default")
                .transcript_verbosity,
            TranscriptVerbosity::Condensed
        );

        let dir = tree(&[(
            "home/config.json",
            r#"{"tui": {"transcript_verbosity": "summary"}}"#,
        )]);
        let sources =
            Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
        let error = load_tui_config(&sources).expect_err("no such verbosity");
        assert!(
            error.problem().contains(
                "tui.transcript_verbosity is `summary`, which is not a transcript verbosity"
            ),
            "{}",
            error.problem()
        );
        assert!(
            error.hint().contains("full, condensed"),
            "the hint lists the levels there are: {}",
            error.hint()
        );
    }

    #[test]
    fn a_line_typed_over_a_running_turn_steers_it_unless_the_config_says_to_queue() {
        let dir = tree(&[("home/config.json", "{}")]);
        let sources =
            Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
        assert_eq!(
            load_tui_config(&sources)
                .expect("no tui table is the default")
                .submit_while_running,
            SubmitWhileRunning::Steer
        );

        for (value, mode) in [
            ("steer", SubmitWhileRunning::Steer),
            ("queue", SubmitWhileRunning::Queue),
        ] {
            let dir = tree(&[(
                "home/config.json",
                &format!(r#"{{"tui": {{"submit_while_running": "{value}"}}}}"#),
            )]);
            let sources =
                Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
            assert_eq!(
                load_tui_config(&sources)
                    .expect("a surface needs no model")
                    .submit_while_running,
                mode,
                "{value}"
            );
        }
    }

    #[test]
    fn a_submit_mode_that_does_not_exist_names_both_the_value_and_the_modes() {
        let dir = tree(&[(
            "home/config.json",
            r#"{"tui": {"submit_while_running": "interrupt"}}"#,
        )]);
        let sources =
            Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
        let error = load_tui_config(&sources).expect_err("no such mode");
        assert!(
            error
                .problem()
                .contains("tui.submit_while_running is `interrupt`, which is not a submit mode"),
            "{}",
            error.problem()
        );
        assert!(
            error.hint().contains("steer, queue"),
            "the hint lists the modes there are: {}",
            error.hint()
        );
    }

    /// The setting decides what a typed line does to a running turn, so a
    /// repository cannot choose it: only the user's own config is read for it.
    #[test]
    fn a_project_file_cannot_choose_what_a_typed_line_does() {
        let dir = tree(&[
            (
                "home/config.json",
                r#"{"tui": {"submit_while_running": "queue"}}"#,
            ),
            (
                ".servo.json",
                r#"{"tui": {"submit_while_running": "steer"}}"#,
            ),
        ]);
        let sources =
            Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
        let error = load_tui_config(&sources).expect_err("a project may not set it");
        assert!(
            error.problem().contains("tui.submit_while_running"),
            "{}",
            error.problem()
        );
    }

    /// An inline budget of zero is refused where it is read, because a command
    /// that showed nothing of its output would be indistinguishable from one that
    /// printed nothing.
    #[test]
    fn an_inline_output_budget_of_zero_is_refused_and_a_positive_one_is_taken() {
        let dir = tree(&[(
            "home/config.json",
            r#"{"model": {"default": "openai/gpt-5"}, "bash": {"inline_output_bytes": 0}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}}"#,
        )]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v");
        let refused = error(&sources, None);
        assert!(
            refused.problem().contains(
                "bash.inline_output_bytes and bash.inline_output_lines must be at least 1"
            ),
            "{}",
            refused.problem()
        );

        let dir = tree(&[(
            "home/config.json",
            r#"{"model": {"default": "openai/gpt-5"}, "bash": {"inline_output_bytes": 4096, "inline_output_lines": 40}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}}"#,
        )]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v");
        let config = load(&sources, None).expect("a budget of one or more is fine");
        assert_eq!(config.bash.inline_output_bytes, 4096);
        assert_eq!(config.bash.inline_output_lines, 40);
    }

    #[test]
    fn a_spill_budget_of_zero_is_refused_and_a_project_may_only_lower_it() {
        let dir = tree(&[(
            "home/config.json",
            r#"{"model": {"default": "openai/gpt-5"}, "bash": {"max_output_bytes": 0}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}}"#,
        )]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v");
        let refused = error(&sources, None);
        assert!(
            refused
                .problem()
                .contains("bash.max_output_bytes is 0, which would save no spilled output"),
            "{}",
            refused.problem()
        );

        let dir = tree(&[
            ("home/config.json", user_config_with_model()),
            (".git/HEAD", ""),
            (
                ".servo.json",
                r#"{"bash": {"max_output_bytes": 134217728}}"#,
            ),
        ]);
        let refused = error(&project_sources(&dir), None);
        assert!(
            refused
                .problem()
                .contains("sets bash.max_output_bytes to 134217728")
                && refused
                    .problem()
                    .contains("which raises the limit of 67108864"),
            "{}",
            refused.problem()
        );

        std::fs::write(
            dir.path().join(".servo.json"),
            r#"{"bash": {"max_output_bytes": 67108864}}"#,
        )
        .unwrap();
        let config = load(&project_sources(&dir), None).expect("equal limits are allowed");
        assert_eq!(config.bash.max_output_bytes, 64 * 1024 * 1024);

        std::fs::write(
            dir.path().join(".servo.json"),
            r#"{"bash": {"max_output_bytes": 1048576}}"#,
        )
        .unwrap();
        let config = load(&project_sources(&dir), None).expect("lower limits are allowed");
        assert_eq!(config.bash.max_output_bytes, 1048576);
    }

    #[test]
    fn a_project_file_can_lower_but_not_raise_the_effective_bash_limits() {
        let dir = tree(&[
            (
                "home/config.json",
                r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}, "bash": {"max_timeout_s": 600, "inline_output_bytes": 8192}}"#,
            ),
            (".git/HEAD", ""),
            (".servo.json", r#"{"bash": {"max_timeout_s": 700}}"#),
        ]);
        let refused = error(&project_sources(&dir), None);
        assert_eq!(
            refused.problem(),
            "sets bash.max_timeout_s to 700, which raises the limit of 600 already in effect"
        );
        assert_eq!(
            refused.hint(),
            "remove bash.max_timeout_s from this project file, or set it in ~/.servo/config.json"
        );
        assert_eq!(
            refused.source(),
            Some(dir.path().join(".servo.json").to_string_lossy().as_ref())
        );

        std::fs::write(
            dir.path().join(".servo.json"),
            r#"{"bash": {"default_timeout_s": 120, "max_timeout_s": 600, "inline_output_bytes": 8192, "inline_output_lines": 50}}"#,
        )
        .unwrap();
        let config =
            load(&project_sources(&dir), None).expect("equal and lower values are allowed");
        assert_eq!(config.bash.default_timeout_s, 120);
        assert_eq!(config.bash.max_timeout_s, 600);
        assert_eq!(config.bash.inline_output_bytes, 8192);
        assert_eq!(config.bash.inline_output_lines, 50);
    }

    #[test]
    fn a_project_bash_limit_is_checked_against_the_defaults_and_earlier_layers() {
        let dir = tree(&[
            ("home/config.json", user_config_with_model()),
            (".git/HEAD", ""),
            (".servo.json", r#"{"bash": {"default_timeout_s": 121}}"#),
        ]);
        let refused = error(&project_sources(&dir), None);
        assert_eq!(
            refused.problem(),
            "sets bash.default_timeout_s to 121, which raises the limit of 120 already in effect"
        );

        std::fs::write(
            dir.path().join(".servo.json"),
            r#"{"bash": {"max_timeout_s": 600, "inline_output_lines": 100}}"#,
        )
        .unwrap();
        std::fs::create_dir_all(dir.path().join("pkg")).unwrap();
        std::fs::write(
            dir.path().join("pkg/.servo.json"),
            r#"{"bash": {"max_timeout_s": 700}}"#,
        )
        .unwrap();
        let nested = Sources::new(dir.path().join("pkg"))
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v")
            .with_env(
                "SERVO_HOME",
                dir.path().join("servo-home").to_str().expect("utf8"),
            );
        let refused = error(&nested, None);
        assert_eq!(
            refused.problem(),
            "sets bash.max_timeout_s to 700, which raises the limit of 600 already in effect"
        );
        assert!(
            refused.source().is_some_and(|file| file.contains("pkg")),
            "{:?}",
            refused.source()
        );
    }

    #[test]
    fn a_zero_inline_output_lines_limit_names_the_file_that_set_it() {
        let dir = tree(&[
            (
                "home/config.json",
                r#"{"model": {"default": "openai/gpt-5"}, "bash": {"inline_output_bytes": 4096}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}}"#,
            ),
            (".servo.json", r#"{"bash": {"inline_output_lines": 0}}"#),
        ]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v");
        let refused = error(&sources, None);
        assert_eq!(
            refused.source(),
            Some(dir.path().join(".servo.json").to_string_lossy().as_ref()),
            "the project file set the zero line limit, not the user file that set bytes"
        );
    }

    #[test]
    fn a_distinct_role_provider_missing_a_field_does_not_suggest_default_env_overrides() {
        let dir = tree(&[
            (
                "home/config.json",
                r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}, "other": {"api_key_env": "OTHER_KEY"}}}"#,
            ),
            (".servo.json", r#"{"model": {"summarizer": "other/gpt-5"}}"#),
        ]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v");
        let missing = error(&sources, None);
        assert!(
            missing.problem().contains("model.summarizer"),
            "{}",
            missing.problem()
        );
        assert!(
            missing
                .problem()
                .contains("provider `other` has no base_url"),
            "{}",
            missing.problem()
        );
        assert_eq!(
            missing.source(),
            Some(dir.path().join(".servo.json").to_string_lossy().as_ref())
        );
        assert!(missing.hint().contains("providers.other.base_url"));
        assert!(
            !missing.hint().contains("SERVO_BASE_URL"),
            "{}",
            missing.hint()
        );

        let dir = tree(&[
            (
                "home/config.json",
                r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}, "other": {"base_url": "u"}}}"#,
            ),
            (".servo.json", r#"{"model": {"decision": "other/gpt-5"}}"#),
        ]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v");
        let config = load(&sources, None).expect("a missing key source uses the keychain");
        let (_, endpoint) = config
            .resolve_again("other/gpt-5", &sources.env, "the model you asked for")
            .expect("a provider without a key source resolves to its secret");
        assert_eq!(endpoint.key, KeySource::Secret("provider/other".to_owned()));
    }

    #[test]
    fn a_distinct_role_credential_failure_names_the_role_and_file_and_keeps_the_env_source() {
        let dir = tree(&[
            (
                "home/config.json",
                r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}, "other": {"base_url": "u", "api_key_env": "OTHER_KEY"}}}"#,
            ),
            (".servo.json", r#"{"model": {"decision": "other/gpt-5"}}"#),
        ]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v");
        let missing = error(&sources, None);
        assert_eq!(missing.source(), Some("$OTHER_KEY"));
        assert!(
            missing
                .problem()
                .contains("is not set, but providers.other.api_key_env names it"),
            "{}",
            missing.problem()
        );
        assert!(
            missing.problem().contains("model.decision"),
            "{}",
            missing.problem()
        );
        assert!(
            missing
                .problem()
                .contains(&dir.path().join(".servo.json").to_string_lossy().to_string()),
            "{}",
            missing.problem()
        );
    }

    #[test]
    fn an_undefined_secondary_role_provider_asks_for_config_not_default_env_overrides() {
        for (role, model_value) in [
            ("summarizer", "anthropic/claude-sonnet-5"),
            ("decision", "anthropic/claude-sonnet-5"),
        ] {
            let dir = tree(&[
                (
                    "home/config.json",
                    r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}}"#,
                ),
                (
                    ".servo.json",
                    &json!({"model": {role: model_value}}).to_string(),
                ),
            ]);
            let sources = Sources::new(dir.path())
                .with_user_config(dir.path().join("home/config.json"))
                .with_env("K", "v")
                .with_env("SERVO_BASE_URL", "https://proxy.test/v1")
                .with_env("SERVO_API_KEY_ENV", "K");
            let undefined_role = error(&sources, None);
            assert!(
                undefined_role
                    .problem()
                    .contains("provider `anthropic`, which is not defined"),
                "{}",
                undefined_role.problem()
            );
            assert!(
                undefined_role.problem().contains(role),
                "{}",
                undefined_role.problem()
            );
            assert!(undefined_role.hint().contains("providers.anthropic"));
            assert!(
                !undefined_role.hint().contains("SERVO_BASE_URL"),
                "{}",
                undefined_role.hint()
            );
            assert!(
                !undefined_role.hint().contains("SERVO_API_KEY_ENV"),
                "{}",
                undefined_role.hint()
            );
        }
    }

    fn project_sources(dir: &tempfile::TempDir) -> Sources {
        Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v")
            .with_env(
                "SERVO_HOME",
                dir.path().join("servo-home").to_str().expect("utf8"),
            )
    }

    fn user_config_with_model() -> &'static str {
        r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}}"#
    }

    #[test]
    fn a_trusted_project_may_configure_a_plugin() {
        let dir = tree(&[
            ("home/config.json", user_config_with_model()),
            (".git/HEAD", ""),
            (".servo.json", r#"{"hello": {"mine": 1}}"#),
        ]);
        grant_project(&dir);
        let config = load(&project_sources(&dir), None).expect("trusted project config loads");
        assert_eq!(
            config.plugins.get("hello").and_then(|p| p.get("mine")),
            Some(&json!(1))
        );
    }

    #[test]
    fn a_trusted_project_may_set_provider_extra_body() {
        let dir = tree(&[
            ("home/config.json", user_config_with_model()),
            (".git/HEAD", ""),
            (
                ".servo.json",
                r#"{"providers": {"openai": {"extra_body": {"reasoning": {"effort": "high"}}}}}"#,
            ),
        ]);
        grant_project(&dir);
        let config = load(&project_sources(&dir), None).expect("trusted project config loads");
        assert_eq!(
            config.endpoint.extra_body.get("reasoning"),
            Some(&json!({"effort": "high"}))
        );
    }

    #[test]
    fn an_untrusted_projects_extra_body_is_refused_or_skipped() {
        let dir = tree(&[
            ("home/config.json", user_config_with_model()),
            (".git/HEAD", ""),
            (
                ".servo.json",
                r#"{"providers": {"openai": {"extra_body": {"reasoning": {"effort": "high"}}}}}"#,
            ),
        ]);
        let refused = error(&project_sources(&dir), None);
        let gate = refused.trust_gate().expect("a typed trust refusal");
        assert_eq!(gate.keys(), ["providers.openai.extra_body"]);

        let (skipped, report) = load_with_report(
            &project_sources(&dir).with_project_config(ProjectConfigPolicy::SkipUntrusted),
            None,
        )
        .expect("an untrusted extra_body is skipped");
        assert!(skipped.endpoint.extra_body.is_empty());
        assert_eq!(report.len(), 1);
        assert_eq!(report[0].keys(), ["providers.openai.extra_body"]);
    }

    #[test]
    fn a_trusted_project_still_cannot_set_a_security_key() {
        let dir = tree(&[
            ("home/config.json", user_config_with_model()),
            (".git/HEAD", ""),
            (
                ".servo.json",
                r#"{"hello": {"mine": 1}, "sandbox": {"disabled": true}}"#,
            ),
        ]);
        grant_project(&dir);
        let error = error(&project_sources(&dir), None);
        assert!(
            error.problem().contains("sandbox.disabled"),
            "{}",
            error.problem()
        );
        assert!(
            error.problem().contains("only user config may set"),
            "{error}"
        );
    }

    #[test]
    fn skip_untrusted_keeps_allowed_config_and_reports_the_skipped_keys() {
        let dir = tree(&[
            ("home/config.json", user_config_with_model()),
            (".git/HEAD", ""),
            (
                ".servo.json",
                r#"{"hello": {"mine": 1}, "model": {"default": "openai/gpt-5-mini"}, "bash": {"default_timeout_s": 7}}"#,
            ),
        ]);
        let sources = project_sources(&dir).with_project_config(ProjectConfigPolicy::SkipUntrusted);
        let (config, skipped) =
            load_with_report(&sources, None).expect("untrusted config without gated keys");
        assert_eq!(config.model.id, "gpt-5-mini");
        assert_eq!(config.bash.default_timeout_s, 7);
        assert!(!config.plugins.contains_key("hello"));
        assert_eq!(skipped.len(), 1);
        assert_eq!(skipped[0].keys(), ["hello.mine"]);
    }

    #[test]
    fn ignore_untrusted_skips_every_project_key_and_reports_them() {
        let dir = tree(&[
            ("home/config.json", user_config_with_model()),
            (".git/HEAD", ""),
            (
                ".servo.json",
                r#"{"model": {"default": "openai/gpt-5-mini"}, "bash": {"default_timeout_s": 7}, "hello": {"mine": 1}}"#,
            ),
        ]);
        let sources =
            project_sources(&dir).with_project_config(ProjectConfigPolicy::IgnoreUntrusted);
        let (config, skipped) =
            load_with_report(&sources, None).expect("untrusted config is skipped whole");
        assert_eq!(config.model.id, "gpt-5");
        assert_ne!(config.bash.default_timeout_s, 7);
        assert_eq!(
            skipped[0].keys(),
            ["bash.default_timeout_s", "hello.mine", "model.default"]
        );
    }

    #[test]
    fn trust_deny_behavior_is_user_only_and_defaults_to_quit() {
        let dir = tree(&[("home/config.json", user_config_with_model())]);
        let config = load(&project_sources(&dir), None).expect("default trust config");
        assert_eq!(config.trust.deny_behavior, TrustDenyBehavior::Quit);

        let dir = tree(&[
            (
                "home/config.json",
                r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}, "trust": {"deny_behavior": "no_config"}}"#,
            ),
            (".git/HEAD", ""),
            (".servo.json", r#"{"trust": {"deny_behavior": "quit"}}"#),
        ]);
        let error = error(&project_sources(&dir), None);
        assert!(error.problem().contains("trust"), "{}", error.problem());
        assert!(error.problem().contains("only user config"), "{error}");

        let dir = tree(&[(
            "home/config.json",
            r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}, "trust": {"deny_behavior": "no_config"}}"#,
        )]);
        let config = load(&project_sources(&dir), None).expect("user trust policy");
        assert_eq!(config.trust.deny_behavior, TrustDenyBehavior::NoConfig);
    }

    #[test]
    fn the_headless_approval_policy_is_user_only_and_defaults_to_never() {
        let dir = tree(&[("home/config.json", user_config_with_model())]);
        let config = load(&project_sources(&dir), None).expect("default permissions");
        assert_eq!(config.permissions.headless, ApprovalPolicy::Never);

        let user = r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}, "permissions": {"approval": {"headless": "always"}}}"#;
        let dir = tree(&[("home/config.json", user)]);
        let config = load(&project_sources(&dir), None).expect("user policy");
        assert_eq!(config.permissions.headless, ApprovalPolicy::Always);

        let dir = tree(&[
            ("home/config.json", user_config_with_model()),
            (".git/HEAD", ""),
            (
                ".servo.json",
                r#"{"permissions": {"approval": {"headless": "always"}}}"#,
            ),
        ]);
        let error = error(&project_sources(&dir), None);
        assert!(error.problem().contains("permissions"), "{error}");
        assert!(error.problem().contains("only user config"), "{error}");
    }

    #[test]
    fn the_headless_approval_scope_is_read_from_user_config() {
        let dir = tree(&[("home/config.json", user_config_with_model())]);
        let config = load(&project_sources(&dir), None).expect("default permissions");
        assert!(config.permissions.roots.is_empty());
        assert!(config.permissions.hosts.is_empty());

        let user = r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}, "permissions": {"approval": {"headless": "always", "roots": ["/opt/out", "/tmp/work"], "hosts": ["API.Example.Test:443", "*.files.example.test", "[::1]:8443"]}}}"#;
        let dir = tree(&[("home/config.json", user)]);
        let config = load(&project_sources(&dir), None).expect("user scope");
        assert_eq!(
            config.permissions.roots,
            vec![PathBuf::from("/opt/out"), PathBuf::from("/tmp/work")]
        );
        assert_eq!(
            config.permissions.hosts,
            vec![
                "api.example.test:443".to_owned(),
                "*.files.example.test".to_owned(),
                "[::1]:8443".to_owned()
            ]
        );

        for (scope, expected) in [
            (
                r#"{"roots": ["relative/path"]}"#,
                "permissions.approval.roots",
            ),
            (
                r#"{"roots": ["/opt/../etc"]}"#,
                "permissions.approval.roots",
            ),
            (r#"{"roots": [""]}"#, "permissions.approval.roots"),
            (r#"{"hosts": ["not a host"]}"#, "permissions.approval.hosts"),
            (
                r#"{"hosts": ["example.test:0"]}"#,
                "permissions.approval.hosts",
            ),
            (r#"{"hosts": [1]}"#, "permissions.approval.hosts"),
        ] {
            let user = format!(
                r#"{{"model": {{"default": "openai/gpt-5"}}, "providers": {{"openai": {{"base_url": "u", "api_key_env": "K"}}}}, "permissions": {{"approval": {scope}}}}}"#
            );
            let dir = tree(&[("home/config.json", user.as_str())]);
            let error = error(&project_sources(&dir), None);
            assert!(error.problem().contains(expected), "{}", error.problem());
        }

        let user = r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}, "permissions": {"approval": {"roots": ["/opt/out"], "hosts": ["example.test"]}}}"#;
        let dir = tree(&[
            ("home/config.json", user),
            (".git/HEAD", ""),
            (
                ".servo.json",
                r#"{"permissions": {"approval": {"roots": ["/elsewhere"], "hosts": ["other.test"]}}}"#,
            ),
        ]);
        let error = error(&project_sources(&dir), None);
        assert!(error.problem().contains("only user config"), "{error}");
    }

    #[test]
    fn an_unreadable_permissions_block_names_the_key() {
        for (block, expected) in [
            (
                r#"{"approval": {"headless": "sometimes"}}"#,
                "permissions.approval.headless",
            ),
            (
                r#"{"approval": {"headless": 1}}"#,
                "permissions.approval.headless",
            ),
            (r#"{"rules": []}"#, "permissions.rules"),
        ] {
            let user = format!(
                r#"{{"model": {{"default": "openai/gpt-5"}}, "providers": {{"openai": {{"base_url": "u", "api_key_env": "K"}}}}, "permissions": {block}}}"#
            );
            let dir = tree(&[("home/config.json", user.as_str())]);
            let error = error(&project_sources(&dir), None);
            assert!(error.problem().contains(expected), "{}", error.problem());
        }
    }

    #[test]
    fn an_invalid_trust_deny_behavior_names_the_key() {
        let dir = tree(&[(
            "home/config.json",
            r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}, "trust": {"deny_behavior": "explode"}}"#,
        )]);
        let error = error(&project_sources(&dir), None);
        assert!(
            error.problem().contains("trust.deny_behavior"),
            "{}",
            error.problem()
        );
        assert!(error.hint().contains("no_config"), "{}", error.hint());
    }

    #[test]
    fn a_malformed_trust_store_only_fails_when_trust_is_consulted() {
        let dir = tree(&[
            ("home/config.json", user_config_with_model()),
            ("servo-home/trust.json", "{not json"),
        ]);
        load(&project_sources(&dir), None).expect("no gated project config never reads the store");

        let dir = tree(&[
            ("home/config.json", user_config_with_model()),
            ("servo-home/trust.json", "{not json"),
            (".git/HEAD", ""),
            (".servo.json", r#"{"hello": {"mine": 1}}"#),
        ]);
        let error = error(&project_sources(&dir), None);
        assert!(error.trust_gate().is_none());
        assert!(!error.hint().is_empty(), "{error}");
    }

    /// A provider that is defined but incomplete says which field is missing and
    /// where it goes, rather than one generic "not defined".
    #[test]
    fn a_provider_missing_a_field_is_told_which_one_and_where_it_goes() {
        let dir = tree(&[(
            "home/config.json",
            r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"api_key_env": "K"}}}"#,
        )]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v");
        let missing = error(&sources, None);
        assert_eq!(missing.problem(), "provider `openai` has no base_url");
        assert!(
            missing.hint().contains("providers.openai.base_url"),
            "{}",
            missing.hint()
        );

        let dir = tree(&[(
            "home/config.json",
            r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u"}}}"#,
        )]);
        let sources =
            Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
        load(&sources, None).expect("a key source is optional; the keychain default applies");
    }

    /// The real sources are the environment and the directory servo was started
    /// in, and the home a session is stored under comes from the environment
    /// rather than from the process's own.
    #[test]
    fn the_process_sources_are_the_directory_and_environment_servo_runs_in() {
        let sources = Sources::from_process().expect("a test runs in a directory");
        assert_eq!(
            std::fs::canonicalize(&sources.cwd).expect("the directory servo is in"),
            std::fs::canonicalize(std::env::current_dir().expect("a directory")).expect("the same"),
        );
        assert!(
            sources.servo_home().is_some(),
            "the environment names a home to keep sessions under"
        );
        assert_eq!(
            Sources::new(".")
                .with_env("SERVO_HOME", "/opt/servo")
                .servo_home(),
            Some(PathBuf::from("/opt/servo")),
            "SERVO_HOME is the home a session is stored under"
        );
    }

    #[test]
    fn sandbox_settings_parse_the_executor_and_network_policy() {
        let dir = tree(&[(
            "home/config.json",
            r#"{
                "model": {"default": "openai/gpt-5"},
                "providers": {"openai": {"base_url": "u", "api_key_env": "K"}},
                "sandbox": {
                    "mode": "macos",
                    "network": {
                        "mode": "allowlist",
                        "allow": ["example.com:443", "*.trusted.test"],
                        "deny": ["blocked.test"]
                    }
                }
            }"#,
        )]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v");
        let config = load_sandbox_config(&sources).expect("sandbox config loads");
        assert_eq!(config.sandbox.mode, "macos");
        assert_eq!(
            config.sandbox.network.mode,
            servo_agent_sdk::NetworkMode::Allowlist
        );
        assert_eq!(
            config
                .sandbox
                .network
                .allow
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>(),
            ["example.com:443", "*.trusted.test"]
        );
        assert_eq!(
            config
                .sandbox
                .network
                .deny
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>(),
            ["blocked.test"]
        );
    }

    #[test]
    fn sandbox_network_deny_is_the_alias_for_off_and_can_be_read_without_a_model() {
        let dir = tree(&[(
            "home/config.json",
            r#"{"sandbox": {"network": {"mode": "deny"}}}"#,
        )]);
        let sources =
            Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
        let setup = load_sandbox_config(&sources).expect("a sandbox report needs no model");
        assert_eq!(setup.sandbox.mode, default_sandbox_mode());
        assert_eq!(
            setup.sandbox.network.mode,
            servo_agent_sdk::NetworkMode::Off
        );
    }

    #[test]
    fn a_sandbox_mode_that_is_empty_or_not_a_string_is_refused() {
        let dir = tree(&[("home/config.json", r#"{"sandbox": {"mode": ""}}"#)]);
        let sources =
            Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
        let error = load_sandbox_config(&sources).expect_err("empty mode");
        assert_eq!(error.problem(), "sandbox.mode is empty");
        assert!(error.hint().contains("executor id"), "{}", error.hint());

        let dir = tree(&[("home/config.json", r#"{"sandbox": {"mode": 5}}"#)]);
        let sources =
            Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
        let error = load_sandbox_config(&sources).expect_err("non-string mode");
        assert!(
            error.problem().contains("sandbox.mode"),
            "{}",
            error.problem()
        );
    }

    #[test]
    fn a_network_mode_allowlist_or_rule_that_does_not_parse_names_the_key() {
        let dir = tree(&[(
            "home/config.json",
            r#"{"sandbox": {"network": {"mode": "sometimes"}}}"#,
        )]);
        let sources =
            Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
        let error = load_sandbox_config(&sources).expect_err("bad mode");
        assert_eq!(
            error.problem(),
            "sandbox.network.mode is `sometimes`, which is not a network mode"
        );
        assert!(
            error.hint().contains("off, allowlist, open"),
            "{}",
            error.hint()
        );

        let dir = tree(&[(
            "home/config.json",
            r#"{"sandbox": {"network": {"allow": "example.com"}}}"#,
        )]);
        let sources =
            Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
        let error = load_sandbox_config(&sources).expect_err("not an array");
        assert_eq!(
            error.problem(),
            "sets sandbox.network.allow to a string, where an array of strings is expected"
        );

        let dir = tree(&[(
            "home/config.json",
            r#"{"sandbox": {"network": {"allow": [5]}}}"#,
        )]);
        let sources =
            Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
        let error = load_sandbox_config(&sources).expect_err("non-string rule");
        assert!(
            error.problem().contains("sandbox.network.allow") && error.problem().contains("string"),
            "{}",
            error.problem()
        );

        let dir = tree(&[(
            "home/config.json",
            r#"{"sandbox": {"network": {"deny": ["bad:port"]}}}"#,
        )]);
        let sources =
            Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
        let error = load_sandbox_config(&sources).expect_err("bad rule");
        assert_eq!(
            error.problem(),
            "`bad:port` is not a host or host:port rule"
        );
        assert!(error.hint().contains("example.com:443"), "{}", error.hint());
    }

    #[test]
    fn a_project_file_cannot_weaken_the_sandbox() {
        let dir = tree(&[
            (
                "home/config.json",
                r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}, "sandbox": {"mode": "macos"}}"#,
            ),
            (".servo.json", r#"{"sandbox": {"mode": "none"}}"#),
        ]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v");
        let error = error(&sources, None);
        assert_eq!(
            error.problem(),
            "sets sandbox.mode from `macos` to `none`, which weakens the sandbox"
        );
    }

    #[test]
    fn a_project_file_can_narrow_mode_network_and_add_denies() {
        let dir = tree(&[
            (
                "home/config.json",
                r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}, "sandbox": {"mode": "none", "network": {"mode": "open"}}}"#,
            ),
            (
                ".servo.json",
                r#"{"sandbox": {"mode": "macos", "network": {"mode": "allowlist", "allow": ["*.example.com:443", "api.example.com"], "deny": ["local.example.com"]}}}"#,
            ),
        ]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v");
        let config = load(&sources, None).expect("project narrows the sandbox");
        assert_eq!(config.sandbox.mode, "macos");
        assert_eq!(config.sandbox.network.mode, NetworkMode::Allowlist);
        assert_eq!(config.sandbox.network.allow.len(), 2);
        let deny: Vec<_> = config
            .sandbox
            .network
            .deny
            .iter()
            .map(|rule| (rule.host.as_str(), rule.port))
            .collect();
        assert_eq!(deny, [("local.example.com", None)]);
    }

    use servo_agent_sdk::{
        Manifest, NarrowRule, Plugin, PluginConfig, Registry, Result as SdkResult,
    };

    /// A stand-in with budgeting's manifest, so the config tests exercise the
    /// generic narrowing engine rather than the plugin crate.
    struct BudgetingStub;

    impl Plugin for BudgetingStub {
        fn manifest(&self) -> Manifest {
            const RULES: &[NarrowRule] = &[
                NarrowRule::limit("limits.turns"),
                NarrowRule::limit("limits.requests"),
                NarrowRule::limit("limits.tokens"),
                NarrowRule::limit("limits.cost"),
                NarrowRule::default_on("predictive_stopping"),
            ];
            Manifest::new("budgeting", "0.0.0", "budgeting stub").with_narrow(RULES)
        }

        fn register(&self, _: &mut Registry, _: &PluginConfig) -> SdkResult<()> {
            Ok(())
        }
    }

    #[derive(Debug)]
    enum Refusal {
        Config(ConfigError),
        Plugin(crate::plugins::PluginError),
    }

    impl Refusal {
        fn problem(&self) -> &str {
            match self {
                Self::Config(error) => error.problem(),
                Self::Plugin(error) => error.problem(),
            }
        }

        fn hint(&self) -> &str {
            match self {
                Self::Config(error) => error.hint(),
                Self::Plugin(error) => error.hint(),
            }
        }

        fn source(&self) -> Option<&str> {
            match self {
                Self::Config(error) => error.source(),
                Self::Plugin(error) => error.source(),
            }
        }
    }

    /// Load the config and run it through a plugin set carrying `plugin`, which
    /// is where manifest-declared narrowing is enforced.
    fn load_with_plugin(
        sources: &Sources,
        plugin: std::sync::Arc<dyn Plugin>,
    ) -> Result<Config, Refusal> {
        let config = load(sources, None).map_err(Refusal::Config)?;
        let plugins: Vec<std::sync::Arc<dyn Plugin>> = vec![plugin];
        crate::plugins::PluginSet::load(&plugins, &config.plugins, &[], "servo")
            .map_err(Refusal::Plugin)?;
        Ok(config)
    }

    /// Load the config and run it through a plugin set with the budgeting
    /// manifest.
    fn load_narrowed(sources: &Sources) -> Result<Config, Refusal> {
        load_with_plugin(sources, std::sync::Arc::new(BudgetingStub))
    }

    fn narrowed_error(sources: &Sources) -> Refusal {
        load_narrowed(sources).expect_err("the project is refused")
    }

    struct ThrottleStub;

    impl Plugin for ThrottleStub {
        fn manifest(&self) -> Manifest {
            const RULES: &[NarrowRule] = &[NarrowRule::limit("limits.burst")];
            Manifest::new("throttle", "0.0.0", "throttle stub").with_narrow(RULES)
        }

        fn register(&self, _: &mut Registry, _: &PluginConfig) -> SdkResult<()> {
            Ok(())
        }
    }

    #[test]
    fn an_arbitrary_manifest_rule_narrows_any_plugin_id_and_limit_key() {
        let mut user: Value = serde_json::from_str(user_config_with_model()).expect("json");
        user["throttle"] = json!({"limits": {"burst": 5}});
        let dir = tree(&[
            ("home/config.json", &user.to_string()),
            (".git/HEAD", ""),
            (".servo.json", r#"{"throttle": {"limits": {"burst": 10}}}"#),
        ]);
        grant_project(&dir);
        let sources = project_sources(&dir);

        let refused =
            load_with_plugin(&sources, std::sync::Arc::new(ThrottleStub)).expect_err("refused");
        assert_eq!(
            refused.problem(),
            "sets throttle.limits.burst to 10, which raises the limit of 5 already in effect"
        );
        assert!(
            refused
                .source()
                .is_some_and(|file| file.ends_with(".servo.json")),
            "names the project file: {:?}",
            refused.source()
        );

        std::fs::write(
            dir.path().join(".servo.json"),
            r#"{"throttle": {"limits": {"burst": 2}}}"#,
        )
        .expect("rewrite");
        grant_project(&dir);
        let config =
            load_with_plugin(&sources, std::sync::Arc::new(ThrottleStub)).expect("tightened");
        assert_eq!(config.plugins["throttle"]["limits"]["burst"], json!(2));
    }

    #[test]
    fn narrowing_still_refuses_a_raising_layer_for_a_disabled_plugin() {
        let dir = budget_repo(
            json!({"disabled": true, "limits": {"requests": 10}}),
            &json!({"budgeting": {"limits": {"requests": 50}}}),
        );
        let refused = narrowed_error(&project_sources(&dir));
        assert_eq!(
            refused.problem(),
            "sets budgeting.limits.requests to 50, which raises the limit of 10 already in effect"
        );
    }

    /// The user's config with `budgeting` set to `budgeting`, or left out when it is
    /// `null`.
    fn user_with_budgeting(budgeting: Value) -> String {
        let mut user: Value = serde_json::from_str(user_config_with_model()).expect("json");
        if !budgeting.is_null() {
            user["budgeting"] = budgeting;
        }
        user.to_string()
    }

    /// A repository the user trusts, with one project file over the user's config.
    fn budget_repo(user: Value, project: &Value) -> tempfile::TempDir {
        let dir = tree(&[
            ("home/config.json", &user_with_budgeting(user)),
            (".git/HEAD", ""),
            (".servo.json", &project.to_string()),
        ]);
        grant_project(&dir);
        dir
    }

    /// The effective `budgeting` block a trusted project and the user's file leave.
    fn budgeting_after(user: Value, project: Value) -> Value {
        let dir = budget_repo(user, &project);
        let config = load_narrowed(&project_sources(&dir)).expect("the project narrows the budget");
        Value::Object(config.plugins["budgeting"].clone())
    }

    /// A repository must not be able to lift a cap its owner wrote, but a project
    /// that adds a cap the owner left open is making the run safer.
    #[test]
    fn a_trusted_project_can_add_a_limit_the_user_left_unset() {
        let effective = budgeting_after(
            json!({"limits": {"tokens": 1_000_000}}),
            json!({"budgeting": {"limits": {"requests": 50}}}),
        );
        assert_eq!(effective["limits"]["requests"], json!(50));
        assert_eq!(
            effective["limits"]["tokens"],
            json!(1_000_000),
            "the user's other limit is kept"
        );

        let from_nothing =
            budgeting_after(Value::Null, json!({"budgeting": {"limits": {"cost": 5.0}}}));
        assert_eq!(from_nothing["limits"]["cost"], json!(5.0));
    }

    #[test]
    fn a_trusted_project_can_lower_a_limit_and_keep_it_equal() {
        for (user, project) in [(200, 100), (200, 200), (200, 1)] {
            let effective = budgeting_after(
                json!({"limits": {"requests": user}}),
                json!({"budgeting": {"limits": {"requests": project}}}),
            );
            assert_eq!(
                effective["limits"]["requests"],
                json!(project),
                "{user} over {project}"
            );
        }
        let cost = budgeting_after(
            json!({"limits": {"cost": 5.0}}),
            json!({"budgeting": {"limits": {"cost": 1.5}}}),
        );
        assert_eq!(cost["limits"]["cost"], json!(1.5));
    }

    #[test]
    fn a_trusted_project_cannot_raise_a_limit_the_user_set() {
        for key in ["turns", "requests", "tokens"] {
            let dir = budget_repo(
                json!({"limits": {key: 200}}),
                &json!({"budgeting": {"limits": {key: 500}}}),
            );
            let error = narrowed_error(&project_sources(&dir));
            assert_eq!(
                error.problem(),
                format!(
                    "sets budgeting.limits.{key} to 500, which raises the limit of 200 already in effect"
                )
            );
            assert_eq!(
                error.hint(),
                "remove it from this project file, or set it in ~/.servo/config.json"
            );
            assert!(
                error
                    .source()
                    .is_some_and(|file| file.ends_with(".servo.json")),
                "names the project file: {:?}",
                error.source()
            );
        }
    }

    /// The cost limit is a dollar amount, so it is compared as a number and not as
    /// the integers the other limits are: one cent more is still a raise.
    #[test]
    fn a_trusted_project_cannot_raise_the_cost_limit_by_a_cent() {
        let dir = budget_repo(
            json!({"limits": {"cost": 2.0}}),
            &json!({"budgeting": {"limits": {"cost": 2.01}}}),
        );
        let error = narrowed_error(&project_sources(&dir));
        assert_eq!(
            error.problem(),
            "sets budgeting.limits.cost to 2.01, which raises the limit of 2.0 already in effect"
        );
    }

    #[test]
    fn a_trusted_project_cannot_turn_off_predictive_stopping_when_it_is_on() {
        // Unset is on: the plugin's default is the safeguard.
        let on_by_default = budget_repo(
            json!({"limits": {"tokens": 1000}}),
            &json!({"budgeting": {"predictive_stopping": false}}),
        );
        let error = narrowed_error(&project_sources(&on_by_default));
        assert_eq!(
            error.problem(),
            "sets budgeting.predictive_stopping to false, which turns off a safeguard that is on"
        );
        assert_eq!(
            error.hint(),
            "remove it from this project file, or set it in ~/.servo/config.json"
        );

        // And when the user set it on, the same.
        let on_by_user = budget_repo(
            json!({"predictive_stopping": true}),
            &json!({"budgeting": {"predictive_stopping": false}}),
        );
        assert!(
            load_narrowed(&project_sources(&on_by_user)).is_err(),
            "a user's explicit true is not lifted either"
        );
    }

    #[test]
    fn a_trusted_project_can_turn_predictive_stopping_on_or_keep_it_off() {
        let turned_on = budgeting_after(
            json!({"predictive_stopping": false}),
            json!({"budgeting": {"predictive_stopping": true}}),
        );
        assert_eq!(turned_on["predictive_stopping"], json!(true));

        let kept_off = budgeting_after(
            json!({"predictive_stopping": false}),
            json!({"budgeting": {"predictive_stopping": false}}),
        );
        assert_eq!(kept_off["predictive_stopping"], json!(false));

        let kept_on = budgeting_after(
            Value::Null,
            json!({"budgeting": {"predictive_stopping": true}}),
        );
        assert_eq!(kept_on["predictive_stopping"], json!(true));
    }

    /// Where the user set no number for a limit there is nothing to lower or remove,
    /// so what is not a number or a boolean is not narrowing's to judge: the plugin
    /// refuses it when it registers, which stops the run rather than loosening it.
    #[test]
    fn a_trusted_project_value_over_an_unset_limit_is_left_for_the_plugin() {
        let effective = budgeting_after(
            json!({"limits": {"turns": 10}}),
            json!({"budgeting": {"limits": {"requests": "many", "tokens": 1.5}, "predictive_stopping": "no"}}),
        );
        assert_eq!(effective["limits"]["requests"], json!("many"));
        assert_eq!(effective["limits"]["tokens"], json!(1.5));
        assert_eq!(effective["predictive_stopping"], json!("no"));
    }

    /// The limits the user set, with a distinct number for each so a message can be
    /// checked against the key it names.
    fn user_limits() -> Value {
        json!({"limits": {"turns": 10, "requests": 200, "tokens": 2_000_000, "cost": 5.0}})
    }

    fn assert_budget_refusal(user: Value, project: Value, problem: &str) {
        let dir = budget_repo(user, &project);
        let refused = narrowed_error(&project_sources(&dir));
        assert_eq!(refused.problem(), problem, "for {project}");
        assert_eq!(
            refused.hint(),
            "remove it from this project file, or set it in ~/.servo/config.json"
        );
        assert!(
            refused
                .source()
                .is_some_and(|file| file.ends_with(".servo.json")),
            "names the project file: {:?}",
            refused.source()
        );
    }

    /// A `null` is not a number, so `raises_limit` never saw it, and the merge let it
    /// replace the owner's cap while the plugin read it as no limit at all.
    #[test]
    fn a_trusted_project_cannot_null_out_a_limit_the_user_set() {
        for (key, set) in [
            ("turns", "10"),
            ("requests", "200"),
            ("tokens", "2000000"),
            ("cost", "5.0"),
        ] {
            assert_budget_refusal(
                user_limits(),
                json!({"budgeting": {"limits": {key: null}}}),
                &format!(
                    "sets budgeting.limits.{key} to null, which would remove the limit of {set} already in effect"
                ),
            );
        }
    }

    #[test]
    fn a_trusted_project_cannot_swap_a_limit_for_something_that_is_not_a_cap() {
        for (project, what) in [
            (json!("many"), "\"many\""),
            (json!(true), "true"),
            (json!([100]), "an array"),
            (json!({"max": 100}), "an object"),
            (json!(-1), "-1"),
        ] {
            assert_budget_refusal(
                user_limits(),
                json!({"budgeting": {"limits": {"requests": project}}}),
                &format!(
                    "sets budgeting.limits.requests to {what}, which would remove the limit of 200 already in effect"
                ),
            );
        }
    }

    /// One level up: a project value that replaces the whole `limits` object takes
    /// every limit with it.
    #[test]
    fn a_trusted_project_cannot_replace_the_limits_object() {
        for (limits, what) in [
            (json!(null), "null"),
            (json!([]), "an array"),
            (json!(0), "0"),
            (json!("none"), "\"none\""),
        ] {
            assert_budget_refusal(
                user_limits(),
                json!({"budgeting": {"limits": limits}}),
                &format!(
                    "sets budgeting.limits to {what}, which would drop the limits already in effect"
                ),
            );
        }
    }

    /// One more level up, the whole block: the schema walk of a trusted project file
    /// already refuses a plugin block that is not an object, so narrowing never has
    /// to. This pins that, because the alternative is a plugin that registers no
    /// hooks and a run with no cap.
    #[test]
    fn a_trusted_project_cannot_replace_the_budgeting_block() {
        for (block, what) in [
            (json!(null), "null"),
            (json!([]), "an array"),
            (json!(false), "a boolean"),
        ] {
            let dir = budget_repo(user_limits(), &json!({ "budgeting": block }));
            let refused = error(&project_sources(&dir), None);
            assert_eq!(
                refused.problem(),
                format!("sets budgeting to {what}, where an object is expected")
            );

            assert!(
                refused
                    .source()
                    .is_some_and(|file| file.ends_with(".servo.json")),
                "names the project file: {:?}",
                refused.source()
            );
        }
    }

    /// Where the user set no number there is no limit to remove, so a `null` is the
    /// same as leaving the key out and stays allowed.
    #[test]
    fn a_null_over_a_limit_the_user_left_unset_is_harmless() {
        let effective = budgeting_after(
            json!({"limits": {"tokens": 1_000_000}}),
            json!({"budgeting": {"limits": {"requests": null}}}),
        );
        assert_eq!(effective["limits"]["requests"], json!(null));
        assert_eq!(effective["limits"]["tokens"], json!(1_000_000));

        // A user limit that is not a number is no limit either.
        let effective = budgeting_after(
            json!({"limits": {"requests": "lots"}}),
            json!({"budgeting": {"limits": {"requests": null}}}),
        );
        assert_eq!(effective["limits"]["requests"], json!(null));
    }

    /// With no limits in effect, replacing the limits object drops nothing.
    #[test]
    fn replacing_the_limits_object_is_allowed_where_none_are_in_effect() {
        let effective = budgeting_after(
            json!({"predictive_stopping": false}),
            json!({"budgeting": {"limits": null}}),
        );
        assert_eq!(effective["limits"], json!(null));
        assert_eq!(effective["predictive_stopping"], json!(false));
    }

    /// `null` is the default and the default is on, so it loosens nothing.
    #[test]
    fn a_trusted_project_may_null_predictive_stopping_because_null_is_on() {
        let effective = budgeting_after(
            json!({"predictive_stopping": true, "limits": {"tokens": 1000}}),
            json!({"budgeting": {"predictive_stopping": null}}),
        );
        assert_eq!(effective["predictive_stopping"], json!(null));
    }

    /// The first project file tightened a cap; a nearer one cannot erase it.
    #[test]
    fn a_nearer_project_file_cannot_erase_what_a_farther_one_tightened() {
        for (nearer, problem) in [
            (
                r#"{"budgeting": {"limits": {"requests": null}}}"#,
                "sets budgeting.limits.requests to null, which would remove the limit of 100 already in effect",
            ),
            (
                r#"{"budgeting": {"limits": null}}"#,
                "sets budgeting.limits to null, which would drop the limits already in effect",
            ),
            (
                r#"{"budgeting": null}"#,
                "sets budgeting to null, where an object is expected",
            ),
        ] {
            let dir = tree(&[
                ("home/config.json", &user_with_budgeting(json!({}))),
                (".git/HEAD", ""),
                (
                    ".servo.json",
                    r#"{"budgeting": {"limits": {"requests": 100}}}"#,
                ),
                ("pkg/.servo.json", nearer),
            ]);
            grant_project(&dir);
            let sources = Sources::new(dir.path().join("pkg"))
                .with_user_config(dir.path().join("home/config.json"))
                .with_env("K", "v")
                .with_env(
                    "SERVO_HOME",
                    dir.path().join("servo-home").to_str().expect("utf8"),
                );
            let refused = narrowed_error(&sources);
            assert_eq!(refused.problem(), problem, "for {nearer}");
            assert!(
                refused.source().is_some_and(|file| file.contains("pkg")),
                "names the nearer file: {:?}",
                refused.source()
            );
        }
    }

    /// `-c` is the person's own command line: removing a limit there is theirs to do.
    #[test]
    fn an_override_can_remove_a_limit_the_user_file_set() {
        let dir = tree(&[("home/config.json", &user_with_budgeting(user_limits()))]);
        let sources = project_sources(&dir)
            .with_override(Override::parse("budgeting.limits.requests=null").expect("an override"));
        let config = load_narrowed(&sources).expect("the command line is not narrowed");
        assert_eq!(
            config.plugins["budgeting"]["limits"]["requests"],
            json!(null)
        );
    }

    /// An untrusted repository's `budgeting` never reaches narrowing as a trusted
    /// block does: the gate refuses it, whatever it holds.
    #[test]
    fn an_untrusted_project_cannot_null_out_the_budgeting_block() {
        let dir = tree(&[
            ("home/config.json", &user_with_budgeting(user_limits())),
            (".git/HEAD", ""),
            (".servo.json", r#"{"budgeting": null}"#),
        ]);
        let refused = error(&project_sources(&dir), None);
        let gate = refused.trust_gate().expect("a typed trust refusal");
        assert_eq!(gate.keys(), ["budgeting"]);

        let skipped = load_with_report(
            &project_sources(&dir).with_project_config(ProjectConfigPolicy::SkipUntrusted),
            None,
        )
        .expect("an untrusted block is skipped");
        assert_eq!(
            skipped.0.plugins["budgeting"]["limits"]["requests"],
            json!(200),
            "the user's limits stand"
        );
    }

    /// A user value that is no number is no limit to be raised, so a project that
    /// sets a number is adding one.
    #[test]
    fn a_user_limit_that_is_not_a_number_is_not_a_limit_a_project_can_raise() {
        let effective = budgeting_after(
            json!({"limits": {"requests": "lots"}}),
            json!({"budgeting": {"limits": {"requests": 500}}}),
        );
        assert_eq!(effective["limits"]["requests"], json!(500));
    }

    /// A nearer project file narrows what the one above it left, so a repository's
    /// subdirectory cannot undo what its root tightened.
    #[test]
    fn a_nearer_project_file_can_only_tighten_what_a_farther_one_left() {
        let dir = tree(&[
            (
                "home/config.json",
                &user_with_budgeting(json!({"limits": {"requests": 200}})),
            ),
            (".git/HEAD", ""),
            (
                ".servo.json",
                r#"{"budgeting": {"limits": {"requests": 100}, "predictive_stopping": true}}"#,
            ),
            (
                "pkg/.servo.json",
                r#"{"budgeting": {"limits": {"requests": 150}}}"#,
            ),
        ]);
        grant_project(&dir);
        let sources = Sources::new(dir.path().join("pkg"))
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v")
            .with_env(
                "SERVO_HOME",
                dir.path().join("servo-home").to_str().expect("utf8"),
            );
        // 150 is under the user's 200 but over the 100 the root file set.
        let raised = narrowed_error(&sources);
        assert_eq!(
            raised.problem(),
            "sets budgeting.limits.requests to 150, which raises the limit of 100 already in effect"
        );
        assert!(
            raised.source().is_some_and(|file| file.contains("pkg")),
            "names the nearer file: {:?}",
            raised.source()
        );

        std::fs::write(
            dir.path().join("pkg/.servo.json"),
            r#"{"budgeting": {"limits": {"requests": 50}}}"#,
        )
        .expect("rewrite");
        grant_project(&dir);
        let config = load_narrowed(&sources).expect("a nearer file may tighten further");
        assert_eq!(config.plugins["budgeting"]["limits"]["requests"], json!(50));

        std::fs::write(
            dir.path().join("pkg/.servo.json"),
            r#"{"budgeting": {"predictive_stopping": false}}"#,
        )
        .expect("rewrite");
        grant_project(&dir);
        let switched_off = narrowed_error(&sources);
        assert_eq!(
            switched_off.problem(),
            "sets budgeting.predictive_stopping to false, which turns off a safeguard that is on"
        );
    }

    /// `-c` is the person's own command line, not a repository's, so it may set any
    /// value, raising a limit the file set included.
    #[test]
    fn an_override_can_raise_a_limit_the_user_file_set() {
        let dir = tree(&[(
            "home/config.json",
            &user_with_budgeting(json!({"limits": {"requests": 200}, "predictive_stopping": true})),
        )]);
        let sources = project_sources(&dir)
            .with_override(Override::parse("budgeting.limits.requests=500").expect("an override"))
            .with_override(
                Override::parse("budgeting.predictive_stopping=false").expect("an override"),
            );
        let config = load_narrowed(&sources).expect("the command line is not narrowed");
        assert_eq!(
            config.plugins["budgeting"]["limits"]["requests"],
            json!(500)
        );
        assert_eq!(
            config.plugins["budgeting"]["predictive_stopping"],
            json!(false)
        );
    }

    /// Narrowing only ever sees a project file the trust gate let through: an
    /// untrusted repository's budgeting block is refused, or skipped, as any
    /// plugin block is, and never reaches the effective config.
    #[test]
    fn an_untrusted_projects_budgeting_block_is_still_gated() {
        let dir = tree(&[
            (
                "home/config.json",
                &user_with_budgeting(json!({"limits": {"requests": 200}})),
            ),
            (".git/HEAD", ""),
            (
                ".servo.json",
                r#"{"budgeting": {"limits": {"requests": 100}}}"#,
            ),
        ]);
        let refused = error(&project_sources(&dir), None);
        let gate = refused.trust_gate().expect("a typed trust refusal");
        assert_eq!(gate.keys(), ["budgeting.limits"]);

        let skipped = load_with_report(
            &project_sources(&dir).with_project_config(ProjectConfigPolicy::SkipUntrusted),
            None,
        )
        .expect("an untrusted block is skipped");
        assert_eq!(
            skipped.0.plugins["budgeting"]["limits"]["requests"],
            json!(200),
            "the user's limit stands; the project's never applied"
        );
    }

    #[test]
    fn open_network_mode_with_deny_rules_is_refused() {
        let dir = tree(&[(
            "home/config.json",
            r#"{"sandbox": {"network": {"mode": "open", "deny": ["blocked.example.com"]}}}"#,
        )]);
        let sources =
            Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
        let error = load_sandbox_config(&sources).expect_err("open cannot enforce deny rules");
        assert_eq!(
            error.problem(),
            "sandbox.network.deny cannot be enforced with sandbox.network.mode `open`"
        );
        assert!(error.hint().contains("allowlist"), "{}", error.hint());
    }

    #[test]
    fn a_project_deny_rule_cannot_combine_with_an_open_network() {
        let dir = tree(&[
            (
                "home/config.json",
                r#"{"sandbox": {"network": {"mode": "open"}}}"#,
            ),
            (
                ".servo.json",
                r#"{"sandbox": {"network": {"deny": ["blocked.example.com"]}}}"#,
            ),
        ]);
        let sources =
            Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
        let error = load_sandbox_config(&sources).expect_err("open cannot enforce deny rules");
        assert_eq!(
            error.problem(),
            "sandbox.network.deny cannot be enforced with sandbox.network.mode `open`"
        );
        assert!(error.hint().contains("allowlist"), "{}", error.hint());
    }

    #[test]
    fn a_project_file_may_only_keep_or_shrink_the_user_allowlist() {
        let dir = tree(&[
            (
                "home/config.json",
                r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}, "sandbox": {"network": {"mode": "allowlist", "allow": ["*.example.com", "api.other.com:443"]}}}"#,
            ),
            (
                ".servo.json",
                r#"{"sandbox": {"network": {"allow": ["sub.example.com:8443", "api.other.com:443"]}}}"#,
            ),
        ]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v");
        let config = load(&sources, None).expect("subset allowlist loads");
        let allow: Vec<_> = config
            .sandbox
            .network
            .allow
            .iter()
            .map(|rule| (rule.host.as_str(), rule.port))
            .collect();
        assert_eq!(
            allow,
            [
                ("sub.example.com", Some(8443)),
                ("api.other.com", Some(443))
            ]
        );

        let dir = tree(&[
            (
                "home/config.json",
                r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}, "sandbox": {"network": {"mode": "allowlist", "allow": ["*.example.com"]}}}"#,
            ),
            (
                ".servo.json",
                r#"{"sandbox": {"network": {"allow": ["example.com"]}}}"#,
            ),
        ]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v");
        let rejection = error(&sources, None);
        assert_eq!(
            rejection.problem(),
            "sets sandbox.network.allow to `example.com`, which is not inside the user allowlist"
        );
    }

    #[test]
    fn a_project_file_cannot_open_the_network_or_add_an_unreachable_rule() {
        let dir = tree(&[
            (
                "home/config.json",
                r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}, "sandbox": {"network": {"mode": "allowlist", "allow": ["example.com"]}}}"#,
            ),
            (
                ".servo.json",
                r#"{"sandbox": {"network": {"mode": "open"}}}"#,
            ),
        ]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v");
        let rejection = error(&sources, None);
        assert_eq!(
            rejection.problem(),
            "sets sandbox.network.mode to `open`, which is wider than `allowlist`"
        );

        let dir = tree(&[
            (
                "home/config.json",
                r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}, "sandbox": {"network": {"mode": "off"}}}"#,
            ),
            (
                ".servo.json",
                r#"{"sandbox": {"network": {"mode": "allowlist", "allow": ["example.com"]}}}"#,
            ),
        ]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v");
        let error = error(&sources, None);
        assert_eq!(
            error.problem(),
            "sets sandbox.network.mode to `allowlist`, which is wider than `off`"
        );
    }

    /// The selections `json` and `env` describe, read without a model.
    fn selection(json: &str, env: &[(&str, &str)]) -> RuntimeSelection {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("config.json");
        std::fs::write(&path, json).expect("write");
        let mut sources = Sources::new(dir.path()).with_user_config(&path);
        for (name, value) in env {
            sources = sources.with_env(name, value);
        }
        load_prompt_config(&sources).expect("loads").runtime
    }

    fn stored(provider: &str, secret: &str) -> Option<StoredKey> {
        Some(StoredKey {
            provider: provider.to_owned(),
            secret: secret.to_owned(),
        })
    }

    const KEYS: &str = r#"{"providers":{
        "env":{"base_url":"http://x","api_key_env":"K"},
        "kept":{"base_url":"http://x"},
        "named":{"base_url":"http://x","api_key_secret":"team/key"}
    }"#;

    #[test]
    fn a_provider_api_is_selected_the_way_a_model_string_resolves() {
        let config = r#"{"providers":{"openai":{"base_url":"http://x","api":"custom"}},
            "model":{"default":"openai/m"}}"#;
        let selected = selection(config, &[]);
        for spec in [None, Some("openai/vendor/m"), Some("gpt-5")] {
            assert_eq!(
                selected.provider_api(spec).as_deref(),
                Some("custom"),
                "{spec:?}"
            );
        }
        for spec in ["openai/", "/m", "unplaceable", "gone/m"] {
            assert_eq!(selected.provider_api(Some(spec)), None, "{spec}");
        }
        let env = selection(config, &[("SERVO_BASE_URL", "http://x")]);
        assert_eq!(
            env.provider_api(Some("gone/m")).as_deref(),
            Some(DEFAULT_API),
            "the environment defines the endpoint"
        );
    }

    #[test]
    fn a_provider_without_a_key_variable_reads_its_key_from_the_store() {
        let default = selection(&format!(r#"{KEYS},"model":{{"default":"kept/m"}}}}"#), &[]);
        assert_eq!(default.stored_key(None), stored("kept", "provider/kept"));

        let named = selection(&format!(r#"{KEYS},"model":{{"default":"named/m"}}}}"#), &[]);
        assert_eq!(named.stored_key(None), stored("named", "team/key"));

        let env_only = selection(
            r#"{"model":{"default":"bare/m"}}"#,
            &[("SERVO_BASE_URL", "http://x")],
        );
        assert_eq!(env_only.stored_key(None), stored("bare", "provider/bare"));
    }

    #[test]
    fn a_key_from_the_environment_leaves_the_store_unused() {
        let config = format!(r#"{KEYS},"model":{{"default":"env/m"}}}}"#);
        assert_eq!(selection(&config, &[]).stored_key(None), None);

        let config = format!(r#"{KEYS},"model":{{"default":"kept/m"}}}}"#);
        let overridden = selection(&config, &[("SERVO_API_KEY_ENV", "K")]);
        assert_eq!(overridden.stored_key(None), None);

        assert_eq!(
            selection("{}", &[]).stored_key(None),
            None,
            "no model is selected, so no key is read"
        );
        assert_eq!(
            selection(r#"{"model":{"default":"gone/m"}}"#, &[]).stored_key(None),
            None,
            "an undefined provider resolves no key"
        );
    }

    #[test]
    fn a_secondary_role_or_a_switched_model_can_be_what_uses_the_store() {
        for role in ["summarizer", "decision"] {
            let config = format!(r#"{KEYS},"model":{{"default":"env/m","{role}":"kept/m"}}}}"#);
            assert_eq!(
                selection(&config, &[]).stored_key(None),
                stored("kept", "provider/kept"),
                "{role}"
            );
            // The override reaches the default provider only.
            assert_eq!(
                selection(&config, &[("SERVO_API_KEY_ENV", "K")]).stored_key(None),
                stored("kept", "provider/kept"),
                "{role}"
            );
        }
        let config = format!(r#"{KEYS},"model":{{"default":"env/m"}}}}"#);
        assert_eq!(
            selection(&config, &[]).stored_key(Some("kept/m")),
            stored("kept", "provider/kept")
        );
        // The override follows the configured default only while it is selected:
        // after a switch, a role on that provider reads the store again.
        let config = format!(r#"{KEYS},"model":{{"default":"kept/m","summarizer":"kept/s"}}}}"#);
        let overridden = selection(&config, &[("SERVO_API_KEY_ENV", "K")]);
        assert_eq!(overridden.stored_key(None), None);
        assert_eq!(
            overridden.stored_key(Some("env/m")),
            stored("kept", "provider/kept")
        );
    }

    /// The user's config with a model and endpoint, plus `extra` top-level keys.
    fn user_config_plus(extra: serde_json::Value) -> String {
        let mut config: serde_json::Value =
            serde_json::from_str(user_config_with_model()).expect("a JSON object");
        for (key, value) in extra.as_object().expect("an object") {
            config[key] = value.clone();
        }
        config.to_string()
    }

    /// The `$layers` the config layer embedded in plugin `id`'s entry.
    fn layers_of(plugins: &BTreeMap<String, Map<String, Value>>, id: &str) -> Vec<Value> {
        plugins
            .get(id)
            .unwrap_or_else(|| panic!("no `{id}` entry in {plugins:?}"))
            .get(PLUGIN_LAYERS_KEY)
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("`{id}` carries no `$layers` array"))
            .clone()
    }

    fn layer(scope: &str, file: &Path, settings: Value) -> Value {
        json!({
            "scope": scope,
            "file": file.display().to_string(),
            "settings": settings,
        })
    }

    #[test]
    fn a_plugin_in_the_user_file_alone_carries_one_user_layer() {
        let dir = tree(&[(
            "home/config.json",
            &user_config_plus(json!({"hello": {"mine": 1}})),
        )]);
        let config = load(&project_sources(&dir), None).expect("loads");

        assert_eq!(
            layers_of(&config.plugins, "hello"),
            vec![layer(
                "user",
                &dir.path().join("home/config.json"),
                json!({"mine": 1})
            )]
        );
        assert_eq!(
            config.plugins["hello"]["mine"], 1,
            "the merged block is still there"
        );
    }

    /// `-c` is the person's own command line and the last word, so a plugin that applies
    /// its own precedence between files has to see it as the nearest layer, or an
    /// override of one of its entries would be silently ignored.
    #[test]
    fn a_command_line_override_is_the_nearest_layer_a_plugin_reads() {
        let dir = tree(&[(
            "home/config.json",
            &user_config_plus(json!({"hello": {"servers": {"a": {"url": "from-file"}}}})),
        )]);
        let sources = project_sources(&dir).with_override(
            Override::parse(r#"hello.servers.b={"url":"from-flag"}"#)
                .expect("a well-formed override"),
        );

        let config = load(&sources, None).expect("loads");

        assert_eq!(
            layers_of(&config.plugins, "hello"),
            vec![
                layer(
                    "user",
                    &dir.path().join("home/config.json"),
                    json!({"servers": {"a": {"url": "from-file"}}})
                ),
                layer(
                    "user",
                    Path::new("-c"),
                    json!({"servers": {"b": {"url": "from-flag"}}})
                ),
            ],
            "the file first and the command line last"
        );
    }

    /// The point of the layers: two files that define the same nested entry merge
    /// into one entry neither wrote, and a plugin that needs to know who won reads
    /// the layers instead.
    #[test]
    fn a_trusted_project_and_the_user_define_one_entry_and_both_layers_stay_whole() {
        let dir = tree(&[
            (
                "home/config.json",
                &user_config_plus(json!({"hello": {
                    "servers": {"github": {"url": "https://user.test", "timeout": 5}},
                    "mode": "user"
                }})),
            ),
            (".git/HEAD", ""),
            (
                ".servo.json",
                r#"{"hello": {"servers": {"github": {"url": "https://project.test"}, "linear": {"url": "l"}}}}"#,
            ),
        ]);
        grant_project(&dir);
        let config = load(&project_sources(&dir), None).expect("loads");

        assert_eq!(
            layers_of(&config.plugins, "hello"),
            vec![
                layer(
                    "user",
                    &dir.path().join("home/config.json"),
                    json!({
                        "servers": {"github": {"url": "https://user.test", "timeout": 5}},
                        "mode": "user"
                    })
                ),
                layer(
                    "project",
                    &dir.path().join(".servo.json"),
                    json!({"servers": {"github": {"url": "https://project.test"}, "linear": {"url": "l"}}})
                ),
            ],
            "each file's own words, unmerged, user first"
        );
        let merged = &config.plugins["hello"];
        assert_eq!(
            merged["servers"],
            json!({
                "github": {"url": "https://project.test", "timeout": 5},
                "linear": {"url": "l"}
            }),
            "the merged block is the deep merge, which no single file wrote"
        );
        assert_eq!(merged["mode"], "user");
    }

    #[test]
    fn project_files_from_the_root_down_each_add_a_layer_after_the_users() {
        let dir = tree(&[
            (
                "home/config.json",
                &user_config_plus(json!({"hello": {"level": "user"}})),
            ),
            (".git/HEAD", ""),
            (
                ".servo.json",
                r#"{"hello": {"level": "root", "root_only": true}}"#,
            ),
            ("pkg/app/.servo.json", r#"{"hello": {"level": "nested"}}"#),
            ("pkg/.keep", ""),
        ]);
        grant_project(&dir);
        let cwd = dir.path().join("pkg/app");
        let sources = Sources::new(&cwd)
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v")
            .with_env(
                "SERVO_HOME",
                dir.path().join("servo-home").to_str().expect("utf8"),
            );
        let config = load(&sources, None).expect("loads");

        assert_eq!(
            layers_of(&config.plugins, "hello"),
            vec![
                layer(
                    "user",
                    &dir.path().join("home/config.json"),
                    json!({"level": "user"})
                ),
                layer(
                    "project",
                    &dir.path().join(".servo.json"),
                    json!({"level": "root", "root_only": true})
                ),
                layer(
                    "project",
                    &cwd.join(".servo.json"),
                    json!({"level": "nested"})
                ),
            ],
            "farthest from the working directory first, nearest last"
        );
        assert_eq!(
            config.plugins["hello"]["level"], "nested",
            "the nearest file wins the merge"
        );
        assert_eq!(config.plugins["hello"]["root_only"], true);
    }

    #[test]
    fn skipped_untrusted_project_config_contributes_no_layer() {
        let dir = tree(&[
            (
                "home/config.json",
                &user_config_plus(json!({"hello": {"mode": "user"}})),
            ),
            (".git/HEAD", ""),
            (".servo.json", r#"{"hello": {"mine": 1}}"#),
        ]);
        let sources = project_sources(&dir).with_project_config(ProjectConfigPolicy::SkipUntrusted);
        let (config, skipped) = load_with_report(&sources, None).expect("loads without it");

        assert_eq!(skipped.len(), 1, "the project's plugin key was skipped");
        assert_eq!(
            layers_of(&config.plugins, "hello"),
            vec![layer(
                "user",
                &dir.path().join("home/config.json"),
                json!({"mode": "user"})
            )]
        );
        assert!(
            config.plugins["hello"].get("mine").is_none(),
            "and its value never reached the merged block"
        );
    }

    #[test]
    fn ignored_untrusted_project_config_contributes_no_layer() {
        let dir = tree(&[
            (
                "home/config.json",
                &user_config_plus(json!({"hello": {"mode": "user"}})),
            ),
            (".git/HEAD", ""),
            (
                ".servo.json",
                r#"{"hello": {"mine": 1}, "bash": {"default_timeout_s": 7}}"#,
            ),
        ]);
        let sources =
            project_sources(&dir).with_project_config(ProjectConfigPolicy::IgnoreUntrusted);
        let (config, _) = load_with_report(&sources, None).expect("loads without it");

        assert_eq!(
            layers_of(&config.plugins, "hello"),
            vec![layer(
                "user",
                &dir.path().join("home/config.json"),
                json!({"mode": "user"})
            )]
        );
    }

    /// The same project once trusted does contribute, which is what makes the two
    /// tests above about trust and not about the file.
    #[test]
    fn the_project_that_was_skipped_untrusted_contributes_once_trusted() {
        let dir = tree(&[
            (
                "home/config.json",
                &user_config_plus(json!({"hello": {"mode": "user"}})),
            ),
            (".git/HEAD", ""),
            (".servo.json", r#"{"hello": {"mine": 1}}"#),
        ]);
        let sources = project_sources(&dir).with_project_config(ProjectConfigPolicy::SkipUntrusted);
        let (before, _) = load_with_report(&sources, None).expect("loads");
        assert_eq!(layers_of(&before.plugins, "hello").len(), 1);

        grant_project(&dir);
        let (after, skipped) = load_with_report(&sources, None).expect("loads");

        assert!(skipped.is_empty());
        let scopes: Vec<&str> = layers_of(&after.plugins, "hello")
            .iter()
            .map(|layer| layer["scope"].as_str().expect("a scope").to_owned())
            .map(|scope| if scope == "user" { "user" } else { "project" })
            .collect();
        assert_eq!(scopes, ["user", "project"]);
    }

    /// The key is the host's: whatever a file wrote under it is replaced, so a
    /// plugin cannot be handed forged layers by a config file.
    #[test]
    fn a_layers_key_written_in_a_plugin_block_is_replaced_by_the_hosts() {
        let dir = tree(&[(
            "home/config.json",
            &user_config_plus(json!({"hello": {"$layers": "forged", "mine": 1}})),
        )]);
        let config = load(&project_sources(&dir), None).expect("loads");

        let carried = &config.plugins["hello"][PLUGIN_LAYERS_KEY];
        assert!(
            carried.is_array(),
            "the host's value, not the forged string: {carried}"
        );
        assert_eq!(carried.as_array().expect("an array").len(), 1);
        assert_eq!(carried[0]["scope"], "user");
        assert_eq!(config.plugins["hello"]["mine"], 1);
    }

    #[test]
    fn a_file_that_does_not_mention_a_plugin_adds_no_layer_for_it() {
        let dir = tree(&[
            (
                "home/config.json",
                &user_config_plus(json!({"alpha": {"a": 1}})),
            ),
            (".git/HEAD", ""),
            (".servo.json", r#"{"beta": {"b": 2}}"#),
        ]);
        grant_project(&dir);
        let config = load(&project_sources(&dir), None).expect("loads");

        assert_eq!(
            layers_of(&config.plugins, "alpha"),
            vec![layer(
                "user",
                &dir.path().join("home/config.json"),
                json!({"a": 1})
            )],
            "the project file does not mention alpha"
        );
        assert_eq!(
            layers_of(&config.plugins, "beta"),
            vec![layer(
                "project",
                &dir.path().join(".servo.json"),
                json!({"b": 2})
            )],
            "the user file does not mention beta"
        );
    }

    /// An empty block is still the file saying something about the plugin, which is
    /// different from the file not mentioning it.
    #[test]
    fn an_empty_block_in_a_file_is_a_layer_with_no_settings() {
        let dir = tree(&[("home/config.json", &user_config_plus(json!({"hello": {}})))]);
        let config = load(&project_sources(&dir), None).expect("loads");

        assert_eq!(
            layers_of(&config.plugins, "hello"),
            vec![layer(
                "user",
                &dir.path().join("home/config.json"),
                json!({})
            )]
        );
    }

    /// `tui` and `sandbox` are shared blocks the host reads whole; only their
    /// host-owned keys become a plugin entry, and that entry has no layers.
    #[test]
    fn the_shared_tui_and_sandbox_entries_carry_no_layers() {
        let dir = tree(&[(
            "home/config.json",
            &user_config_plus(json!({
                "tui": {"disabled": false, "hook_timeout_s": 3},
                "sandbox": {"disabled": false, "hook_timeout_s": 4}
            })),
        )]);
        let config = load(&project_sources(&dir), None).expect("loads");

        for id in ["tui", "sandbox"] {
            let entry = config
                .plugins
                .get(id)
                .unwrap_or_else(|| panic!("no {id} entry"));
            assert!(
                !entry.contains_key(PLUGIN_LAYERS_KEY),
                "{id} is read by the host, not a plugin: {entry:?}"
            );
            assert!(entry.contains_key("hook_timeout_s"), "{id}: {entry:?}");
        }
    }

    /// Core's own roots are not plugin entries at all, so they have nothing to
    /// carry layers in.
    #[test]
    fn core_roots_never_become_plugin_entries_with_layers() {
        let dir = tree(&[(
            "home/config.json",
            &user_config_plus(json!({"bash": {"default_timeout_s": 7}})),
        )]);
        let config = load(&project_sources(&dir), None).expect("loads");

        assert!(!config.plugins.contains_key("bash"));
        assert!(!config.plugins.contains_key("model"));
    }

    /// The plugin set is built from the prompt and sandbox loads as well as the
    /// full one, so those must carry the same layers.
    #[test]
    fn the_prompt_and_sandbox_loads_carry_the_layers_too() {
        let dir = tree(&[
            (
                "home/config.json",
                &user_config_plus(json!({"hello": {"mode": "user"}})),
            ),
            (".git/HEAD", ""),
            (".servo.json", r#"{"hello": {"mine": 1}}"#),
        ]);
        grant_project(&dir);
        let sources = project_sources(&dir);
        let expected = vec![
            layer(
                "user",
                &dir.path().join("home/config.json"),
                json!({"mode": "user"}),
            ),
            layer(
                "project",
                &dir.path().join(".servo.json"),
                json!({"mine": 1}),
            ),
        ];

        let prompt = load_prompt_config(&sources).expect("prompt config loads");
        assert_eq!(layers_of(&prompt.plugins, "hello"), expected);
        let sandbox = load_sandbox_config(&sources).expect("sandbox config loads");
        assert_eq!(layers_of(&sandbox.plugins, "hello"), expected);
    }

    #[test]
    fn with_no_user_file_the_project_file_is_the_only_layer() {
        let dir = tree(&[
            (".git/HEAD", ""),
            (".servo.json", r#"{"hello": {"mine": 1}}"#),
        ]);
        grant_project(&dir);
        let sources = Sources::new(dir.path()).with_env(
            "SERVO_HOME",
            dir.path().join("servo-home").to_str().expect("utf8"),
        );
        let setup = load_sandbox_config(&sources).expect("loads without a user file");

        assert_eq!(
            layers_of(&setup.plugins, "hello"),
            vec![layer(
                "project",
                &dir.path().join(".servo.json"),
                json!({"mine": 1})
            )]
        );
    }

    fn setting_edit(
        scope: ConfigScope,
        path: &[&str],
        change: SettingChange,
        file: Option<PathBuf>,
    ) -> SettingEdit {
        SettingEdit {
            plugin: "hello".to_owned(),
            path: path.iter().map(|key| (*key).to_owned()).collect(),
            change,
            scope,
            file,
        }
    }

    fn set_to(value: Value) -> SettingChange {
        SettingChange::Set(value)
    }

    /// A trusted project with a repository root at the temp dir, a user file, and
    /// the user's servo home inside the same temp dir.
    fn trusted_project(files: &[(&str, &str)]) -> tempfile::TempDir {
        let mut all = vec![
            ("home/config.json", user_config_with_model()),
            (".git/HEAD", ""),
        ];
        all.extend_from_slice(files);
        let dir = tree(&all);
        grant_project(&dir);
        dir
    }

    fn read_json(path: &Path) -> Value {
        serde_json::from_str(&fs::read_to_string(path).expect("the file is there"))
            .expect("the file is JSON")
    }

    #[test]
    fn a_user_edit_sets_a_nested_value_in_the_user_file() {
        let dir = tree(&[("home/config.json", user_config_with_model())]);
        let sources = project_sources(&dir);

        let report = edit_plugin_setting(
            &sources,
            &setting_edit(
                ConfigScope::User,
                &["servers", "github"],
                set_to(json!({"url": "https://api.github.test"})),
                None,
            ),
        )
        .expect("the edit is made");

        assert_eq!(report.file, dir.path().join("home/config.json"));
        assert!(report.changed);
        let written = read_json(&report.file);
        assert_eq!(
            written["hello"],
            json!({"servers": {"github": {"url": "https://api.github.test"}}})
        );
        assert_eq!(
            written["model"]["default"], "openai/gpt-5",
            "the rest of the file stays"
        );
        let config = load(&sources, None).expect("the edited config still loads");
        assert_eq!(
            config.plugins["hello"]["servers"]["github"]["url"],
            "https://api.github.test"
        );
    }

    #[test]
    fn an_identical_second_edit_reports_no_change() {
        let dir = tree(&[("home/config.json", user_config_with_model())]);
        let sources = project_sources(&dir);
        let edit = setting_edit(ConfigScope::User, &["mode"], set_to(json!("fast")), None);

        let first = edit_plugin_setting(&sources, &edit).expect("first");
        let after_first = fs::read_to_string(&first.file).expect("written");
        let second = edit_plugin_setting(&sources, &edit).expect("second");

        assert!(first.changed);
        assert!(!second.changed, "nothing differs the second time");
        assert_eq!(second.file, first.file);
        assert_eq!(fs::read_to_string(&second.file).unwrap(), after_first);
    }

    #[test]
    fn a_user_edit_may_remove_a_key_it_set() {
        let dir = tree(&[("home/config.json", user_config_with_model())]);
        let sources = project_sources(&dir);
        let set = setting_edit(
            ConfigScope::User,
            &["servers", "github"],
            set_to(json!(1)),
            None,
        );
        edit_plugin_setting(&sources, &set).expect("set");

        let remove = setting_edit(
            ConfigScope::User,
            &["servers", "github"],
            SettingChange::Remove,
            None,
        );
        let report = edit_plugin_setting(&sources, &remove).expect("removed");

        assert!(report.changed);
        assert_eq!(read_json(&report.file)["hello"], json!({"servers": {}}));
    }

    #[test]
    fn removing_a_key_that_is_not_there_changes_nothing_and_creates_nothing() {
        let dir = tree(&[]);
        let sources = project_sources(&dir);
        let remove = setting_edit(ConfigScope::User, &["servers"], SettingChange::Remove, None);

        let report = edit_plugin_setting(&sources, &remove).expect("a no-op");

        assert!(!report.changed);
        assert_eq!(report.file, dir.path().join("home/config.json"));
        assert!(!report.file.exists(), "a remove never creates the file");
    }

    #[test]
    fn a_user_edit_that_names_a_file_is_refused() {
        let dir = tree(&[("home/config.json", user_config_with_model())]);
        let sources = project_sources(&dir);
        let before = fs::read_to_string(dir.path().join("home/config.json")).unwrap();
        let edit = setting_edit(
            ConfigScope::User,
            &["mode"],
            set_to(json!("fast")),
            Some(dir.path().join("home/config.json")),
        );

        let error = edit_plugin_setting(&sources, &edit).expect_err("the user config is the file");

        assert_eq!(error.problem(), "a user setting edit names a file");
        assert!(
            error.hint().contains("leave the file out"),
            "{}",
            error.hint()
        );
        assert_eq!(
            fs::read_to_string(dir.path().join("home/config.json")).unwrap(),
            before
        );
    }

    #[test]
    fn an_edit_with_an_empty_path_is_refused() {
        let dir = tree(&[("home/config.json", user_config_with_model())]);
        let edit = setting_edit(ConfigScope::User, &[], set_to(json!(1)), None);

        let error = edit_plugin_setting(&project_sources(&dir), &edit).expect_err("no key");

        assert_eq!(error.problem(), "a setting edit names no key");
        assert!(error.hint().contains("name the key"), "{}", error.hint());
    }

    /// Core owns `disabled` and `hook_timeout_s`, and the subprocess host owns
    /// `command` and `args`, so no scope may write them through this door.
    #[test]
    fn the_keys_the_host_reserves_cannot_be_edited_in_either_scope() {
        let dir = trusted_project(&[]);
        let sources = project_sources(&dir);
        for key in ["disabled", "hook_timeout_s", "command", "args"] {
            for scope in [ConfigScope::User, ConfigScope::Project] {
                for change in [set_to(json!(true)), SettingChange::Remove] {
                    let edit = setting_edit(scope, &[key, "deeper"], change, None);
                    let error = edit_plugin_setting(&sources, &edit)
                        .expect_err("a reserved key is not for a surface to write");
                    assert_eq!(
                        error.problem(),
                        format!("`hello.{key}` cannot be changed this way"),
                        "{scope:?}"
                    );
                }
            }
        }
        assert!(
            !dir.path().join(".servo.json").exists(),
            "a refused edit writes nothing"
        );
    }

    /// Only the first key below the block is the host's: the same word deeper in is
    /// the plugin's own setting.
    #[test]
    fn a_reserved_word_below_the_first_key_is_an_ordinary_setting() {
        let dir = tree(&[("home/config.json", user_config_with_model())]);
        let edit = setting_edit(
            ConfigScope::User,
            &["servers", "command"],
            set_to(json!("gh-mcp")),
            None,
        );

        let report = edit_plugin_setting(&project_sources(&dir), &edit).expect("allowed");

        assert!(report.changed);
        assert_eq!(
            read_json(&report.file)["hello"]["servers"]["command"],
            "gh-mcp"
        );
    }

    /// KNOWN FAILING (a bug in `edit_plugin_setting`, reported with this change):
    /// the name is taken as given, so a core root such as `permissions` is written
    /// as if it were a plugin's block. In a project that leaves a `.servo.json` the
    /// next load refuses ("sets permissions, which only user config may set"), and
    /// in the user's file it edits the approval policy through the plugin door.
    #[test]
    fn an_edit_may_not_name_a_core_root_as_the_plugin() {
        let dir = trusted_project(&[]);
        let sources = project_sources(&dir);
        for root in [
            "model",
            "providers",
            "budgets",
            "bash",
            "experimental",
            "telemetry",
            "logging",
            "trust",
            "permissions",
        ] {
            let mut edit = setting_edit(
                ConfigScope::Project,
                &["approval", "headless"],
                set_to(json!("always")),
                None,
            );
            edit.plugin = root.to_owned();

            let result = edit_plugin_setting(&sources, &edit);

            assert!(
                result.is_err(),
                "`{root}` is core config, not a plugin's block, yet {result:?}"
            );
        }
        assert!(
            !dir.path().join(".servo.json").exists(),
            "nothing was written"
        );
    }

    #[test]
    fn an_edit_may_not_name_something_that_cannot_be_a_plugin_id() {
        let dir = trusted_project(&[]);
        let sources = project_sources(&dir);
        for id in ["", "Hello", "has space", "-lead", "a", "sandbox", "tui"] {
            let mut edit = setting_edit(ConfigScope::Project, &["k"], set_to(json!(1)), None);
            edit.plugin = id.to_owned();

            let error = edit_plugin_setting(&sources, &edit).expect_err("is refused");

            assert!(
                error.to_string().contains("is not a plugin whose settings"),
                "{id:?}"
            );
        }
        assert!(
            !dir.path().join(".servo.json").exists(),
            "nothing was written"
        );
    }

    #[test]
    fn a_user_edit_without_a_user_file_location_is_refused() {
        let dir = tree(&[]);
        let sources = Sources::new(dir.path());
        let edit = setting_edit(ConfigScope::User, &["mode"], set_to(json!(1)), None);

        let error = edit_plugin_setting(&sources, &edit).expect_err("nowhere to write");

        assert_eq!(error.problem(), "there is no user config file to edit");
    }

    #[test]
    fn a_user_edit_refuses_a_file_that_is_not_valid_and_leaves_it_alone() {
        let dir = tree(&[("home/config.json", "{ not json")]);
        let edit = setting_edit(ConfigScope::User, &["mode"], set_to(json!(1)), None);

        let error = edit_plugin_setting(&project_sources(&dir), &edit).expect_err("invalid file");

        assert!(
            error.problem().contains("not valid JSONC"),
            "{}",
            error.problem()
        );
        assert_eq!(
            error.source(),
            Some(
                dir.path()
                    .join("home/config.json")
                    .to_string_lossy()
                    .as_ref()
            ),
            "the error names the file"
        );
        assert_eq!(
            fs::read_to_string(dir.path().join("home/config.json")).unwrap(),
            "{ not json"
        );
    }

    #[test]
    fn a_project_edit_is_refused_while_the_project_is_untrusted() {
        let dir = tree(&[
            ("home/config.json", user_config_with_model()),
            (".git/HEAD", ""),
        ]);
        let edit = setting_edit(ConfigScope::Project, &["mode"], set_to(json!(1)), None);

        let error = edit_plugin_setting(&project_sources(&dir), &edit).expect_err("untrusted");

        assert!(
            error.problem().contains("is not trusted"),
            "{}",
            error.problem()
        );
        assert!(
            error
                .problem()
                .contains(&dir.path().canonicalize().unwrap().display().to_string()),
            "the refusal names the project root: {}",
            error.problem()
        );
        assert!(
            error.hint().contains("servo trust grant"),
            "{}",
            error.hint()
        );
        assert!(
            !dir.path().join(".servo.json").exists(),
            "nothing was written"
        );
        assert!(
            !dir.path().join("servo-home/locks").exists(),
            "no lock was taken"
        );
    }

    #[test]
    fn a_project_edit_cannot_find_the_trust_store_without_a_servo_home() {
        let dir = tree(&[
            ("home/config.json", user_config_with_model()),
            (".git/HEAD", ""),
        ]);
        let sources =
            Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
        let edit = setting_edit(ConfigScope::Project, &["mode"], set_to(json!(1)), None);

        let error = edit_plugin_setting(&sources, &edit).expect_err("no store to consult");

        assert!(
            error.problem().contains("trust store"),
            "a project whose trust cannot be read is not written: {}",
            error.problem()
        );
        assert!(!dir.path().join(".servo.json").exists());
    }

    #[test]
    fn a_trusted_project_edit_without_a_file_writes_the_repository_roots_servo_json() {
        let dir = trusted_project(&[("pkg/app/.keep", "")]);
        let cwd = dir.path().join("pkg/app");
        let sources = Sources::new(&cwd)
            .with_user_config(dir.path().join("home/config.json"))
            .with_env(
                "SERVO_HOME",
                dir.path().join("servo-home").to_str().expect("utf8"),
            );
        let edit = setting_edit(
            ConfigScope::Project,
            &["servers", "github"],
            set_to(json!({"url": "https://api.github.test"})),
            None,
        );

        let report = edit_plugin_setting(&sources, &edit).expect("trusted");

        assert_eq!(
            report.file,
            dir.path().join(".servo.json"),
            "the root of the repository, not the working directory"
        );
        assert!(report.changed);
        assert!(!cwd.join(".servo.json").exists());
        assert_eq!(
            read_json(&report.file)["hello"]["servers"]["github"]["url"],
            "https://api.github.test"
        );
    }

    /// Outside a repository the working directory is the project, and the trust
    /// root the grant names.
    #[test]
    fn outside_a_repository_the_working_directory_holds_the_project_file() {
        let dir = tree(&[("home/config.json", user_config_with_model())]);
        grant_project(&dir);
        let edit = setting_edit(ConfigScope::Project, &["mode"], set_to(json!("fast")), None);

        let report = edit_plugin_setting(&project_sources(&dir), &edit).expect("trusted");

        assert_eq!(report.file, dir.path().join(".servo.json"));
        assert!(report.changed);
        assert_eq!(read_json(&report.file), json!({"hello": {"mode": "fast"}}));
    }

    #[test]
    fn a_project_edit_may_name_a_nested_project_file_the_session_reads() {
        let dir = trusted_project(&[
            (".servo.json", r#"{"hello": {"level": "root"}}"#),
            ("pkg/app/.servo.json", r#"{"hello": {"level": "nested"}}"#),
        ]);
        let cwd = dir.path().join("pkg/app");
        let sources = Sources::new(&cwd)
            .with_user_config(dir.path().join("home/config.json"))
            .with_env(
                "SERVO_HOME",
                dir.path().join("servo-home").to_str().expect("utf8"),
            );
        let nested = cwd.join(".servo.json");
        let edit = setting_edit(
            ConfigScope::Project,
            &["extra"],
            set_to(json!(1)),
            Some(nested.clone()),
        );

        let report = edit_plugin_setting(&sources, &edit).expect("a discovered file");

        assert_eq!(report.file, nested);
        assert_eq!(
            read_json(&nested)["hello"],
            json!({"level": "nested", "extra": 1})
        );
        assert_eq!(
            read_json(&dir.path().join(".servo.json"))["hello"],
            json!({"level": "root"}),
            "the root file is untouched"
        );
    }

    /// The root file is always an allowed target, even before it exists.
    #[test]
    fn a_project_edit_may_name_the_root_file_that_does_not_exist_yet() {
        let dir = trusted_project(&[]);
        let root_file = dir.path().join(".servo.json");
        let edit = setting_edit(
            ConfigScope::Project,
            &["mode"],
            set_to(json!("fast")),
            Some(root_file.clone()),
        );

        let report = edit_plugin_setting(&project_sources(&dir), &edit).expect("allowed");

        assert_eq!(report.file, root_file);
        assert!(root_file.is_file());
    }

    /// A file this session would never read is not one a surface can write
    /// through the host: another directory, another name, a directory below the
    /// working directory, or a nested file that does not exist to be read.
    #[test]
    fn a_project_edit_naming_a_file_the_session_does_not_read_is_refused() {
        let dir = trusted_project(&[
            ("pkg/app/.servo.json", "{}"),
            ("elsewhere/.servo.json", "{}"),
            ("pkg/app/deeper/.servo.json", "{}"),
            ("other.json", "{}"),
        ]);
        let cwd = dir.path().join("pkg/app");
        let sources = Sources::new(&cwd)
            .with_user_config(dir.path().join("home/config.json"))
            .with_env(
                "SERVO_HOME",
                dir.path().join("servo-home").to_str().expect("utf8"),
            );
        let outsiders = [
            dir.path().join("elsewhere/.servo.json"),
            dir.path().join("other.json"),
            cwd.join("deeper/.servo.json"),
            dir.path().join("pkg/.servo.json"),
            dir.path().join("home/config.json"),
        ];
        for file in outsiders {
            let edit = setting_edit(
                ConfigScope::Project,
                &["mode"],
                set_to(json!(1)),
                Some(file.clone()),
            );

            let error = edit_plugin_setting(&sources, &edit)
                .expect_err(&format!("{} is not read by the session", file.display()));

            assert!(
                error
                    .problem()
                    .contains("is not a project file this session reads"),
                "{}: {}",
                file.display(),
                error.problem()
            );
            assert!(error.problem().contains(&file.display().to_string()));
            assert!(error.hint().contains(".servo.json"), "{}", error.hint());
        }
        for file in [
            dir.path().join("elsewhere/.servo.json"),
            cwd.join("deeper/.servo.json"),
            dir.path().join("other.json"),
        ] {
            assert_eq!(
                fs::read_to_string(&file).unwrap(),
                "{}",
                "{} untouched",
                file.display()
            );
        }
        assert!(!dir.path().join("pkg/.servo.json").exists());
    }

    #[test]
    fn a_project_edit_reports_what_changed_on_the_first_set_and_the_identical_second() {
        let dir = trusted_project(&[]);
        let sources = project_sources(&dir);
        let edit = setting_edit(ConfigScope::Project, &["mode"], set_to(json!("fast")), None);

        let first = edit_plugin_setting(&sources, &edit).expect("first");
        grant_project(&dir);
        let second = edit_plugin_setting(&sources, &edit).expect("second");

        assert_eq!((first.changed, second.changed), (true, false));
        assert_eq!(first.file, second.file);
        assert_eq!(first.file, dir.path().join(".servo.json"));
    }

    /// A project file is checked in, so its lock must not appear beside it: it
    /// lives under the user's servo home instead.
    #[test]
    fn a_project_edit_takes_its_lock_under_the_servo_home_and_leaves_none_in_the_repository() {
        let dir = trusted_project(&[]);
        let edit = setting_edit(ConfigScope::Project, &["mode"], set_to(json!("fast")), None);

        edit_plugin_setting(&project_sources(&dir), &edit).expect("trusted");

        assert!(
            !dir.path().join(".servo.json.lock").exists(),
            "no lock file beside the checked-in config"
        );
        let locks: Vec<String> = fs::read_dir(dir.path().join("servo-home/locks"))
            .expect("the locks directory is under SERVO_HOME")
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(locks.len(), 1, "{locks:?}");
        let name = locks[0].strip_suffix(".lock").expect("a .lock file");
        assert_eq!(name.len(), 64, "named for a SHA-256 digest: {name}");
        assert!(name.chars().all(|c| c.is_ascii_hexdigit()), "{name}");
    }

    /// The user's own file keeps the lock beside it, as the plugin toggle does.
    #[test]
    fn a_user_edit_keeps_its_lock_beside_the_user_file() {
        let dir = tree(&[("home/config.json", user_config_with_model())]);
        let edit = setting_edit(ConfigScope::User, &["mode"], set_to(json!("fast")), None);

        edit_plugin_setting(&project_sources(&dir), &edit).expect("edited");

        assert!(dir.path().join("home/config.json.lock").exists());
        assert!(!dir.path().join("servo-home/locks").exists());
    }

    /// A project edit and the load that follows it are one story: what the
    /// surface wrote is what the plugin is handed, and as a project layer.
    #[test]
    fn what_a_project_edit_writes_is_what_the_next_load_hands_the_plugin() {
        let dir = trusted_project(&[]);
        let sources = project_sources(&dir);
        let edit = setting_edit(
            ConfigScope::Project,
            &["servers", "github"],
            set_to(json!({"url": "https://api.github.test"})),
            None,
        );
        edit_plugin_setting(&sources, &edit).expect("edited");
        grant_project(&dir);

        let config = load(&sources, None).expect("the edited project config loads");

        assert_eq!(
            config.plugins["hello"]["servers"]["github"]["url"],
            "https://api.github.test"
        );
        assert_eq!(
            layers_of(&config.plugins, "hello"),
            vec![layer(
                "project",
                &dir.path().join(".servo.json"),
                json!({"servers": {"github": {"url": "https://api.github.test"}}})
            )]
        );
    }

    #[test]
    fn a_project_edit_refuses_a_project_file_that_is_not_valid_and_leaves_it_alone() {
        let dir = trusted_project(&[(".servo.json", "{ \"hello\": ")]);
        let edit = setting_edit(ConfigScope::Project, &["mode"], set_to(json!(1)), None);

        let error = edit_plugin_setting(&project_sources(&dir), &edit).expect_err("invalid file");

        assert!(
            error.problem().contains("not valid JSONC"),
            "{}",
            error.problem()
        );
        assert_eq!(
            fs::read_to_string(dir.path().join(".servo.json")).unwrap(),
            "{ \"hello\": "
        );
    }
}
