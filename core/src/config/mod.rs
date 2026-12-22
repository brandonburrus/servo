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
            _ => &self.model_roles.default,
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
            _ => &self.model_roles.default,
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
        _ => {
            return Err(ConfigError::global(
                "unknown setting change",
                "use set or unset",
            ));
        }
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
        _ => {
            return Err(ConfigError::global(
                "unknown config scope",
                "use user or project",
            ));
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
    /// The terminal surface settings, read from the same layers.
    pub tui: TuiConfig,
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
        tui: settings.tui,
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
        _ => 0,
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

#[cfg(feature = "fuzz")]
pub(crate) fn fuzz_jsonc_edit(
    text: &str,
    key: &[String],
    value: Option<&Value>,
) -> Result<String, String> {
    write::edit_text(text, key, value).map_err(|(kind, detail)| format!("{kind}: {detail}"))
}

#[cfg(feature = "fuzz")]
pub(crate) fn fuzz_jsonc_parse(text: &str) -> Result<String, String> {
    match files::parse_jsonc(text)? {
        Some(value) => Ok(value.to_string()),
        None => Ok(String::new()),
    }
}

#[cfg(test)]
mod tests;
