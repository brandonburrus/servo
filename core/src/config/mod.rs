//! Layered JSON configuration, and the model string resolved against it.
//!
//! Layers, lowest first: the user file, every project `.servo.json` from the
//! repository root down to the working directory, the three `SERVO_*` overrides,
//! and the `-m` flag. Objects merge key by key; scalars and arrays replace. The
//! full rules are in `spec/tech/config.md`.
//!
//! Two decisions are load-bearing and worth stating here:
//!
//! - **A project file cannot choose where the key goes.** `providers.*.base_url`,
//!   `providers.*.api_key_env`, `providers.*.api`, `providers.*.headers`, `sandbox.*`,
//!   `plugin.*.disabled`, `bash.env_strip`, and `telemetry.*` come only from user
//!   config, environment, or flags. A cloned repository could otherwise redirect the
//!   API key, send a header of its choosing, or weaken the sandbox.
//! - **Nothing fails late.** Every check runs here, at startup, so a missing key or
//!   an unset variable never turns into a failure on the first request.

mod error;
mod files;
mod model;
mod schema;

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use servo_agent_sdk::CommandLevel;

pub use error::ConfigError;
pub use model::ResolvedModel;

/// The only encoder this build ships: the OpenAI-compatible Chat Completions
/// wire format (`spec/adr/0004-chat-completions-only-core.md`).
pub const DEFAULT_API: &str = "chat-completions";

/// The only sandbox mode this build ships. `seatbelt` and `docker` arrive with
/// their plugins, and each one is another executor with the same id as its mode.
pub const DEFAULT_SANDBOX_MODE: &str = "none";

/// What a `model` string may name as its encoder.
pub const AVAILABLE_APIS: &[&str] = &[DEFAULT_API];

/// What `sandbox.mode` may be.
pub const AVAILABLE_SANDBOX_MODES: &[&str] = &[DEFAULT_SANDBOX_MODE];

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

/// One configured endpoint, as written.
///
/// `base_url` and `api_key_env` are optional because the environment can supply
/// them and only the endpoint actually used has to be complete.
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
    /// Merged into every request body, for endpoint-specific parameters.
    pub extra_body: Map<String, Value>,
    /// Extra headers on every request to this endpoint, for gateways that route
    /// or cache on one. Values can be credentials, so `Debug` prints only names.
    pub headers: BTreeMap<String, String>,
}

// A configured header value may be a session token, so the derived `Debug` would
// put it back in a dump of the config that `api_key_env` deliberately avoids.
impl fmt::Debug for ProviderConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProviderConfig")
            .field("api", &self.api)
            .field("base_url", &self.base_url)
            .field("api_key_env", &self.api_key_env)
            .field("extra_body", &self.extra_body)
            .field("headers", &self.headers.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl Default for ProviderConfig {
    fn default() -> Self {
        Self {
            api: DEFAULT_API.to_owned(),
            base_url: None,
            api_key_env: None,
            extra_body: Map::new(),
            headers: BTreeMap::new(),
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
    /// The variable the key is read from.
    pub api_key_env: String,
    /// Merged into every request body.
    pub extra_body: Map<String, Value>,
    /// Sent with every request, in addition to the ones the encoder sets.
    pub headers: BTreeMap<String, String>,
}

impl fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Endpoint")
            .field("api", &self.api)
            .field("base_url", &self.base_url)
            .field("api_key_env", &self.api_key_env)
            .field("extra_body", &self.extra_body)
            .field("headers", &self.headers.keys().collect::<Vec<_>>())
            .finish()
    }
}

/// How confined a command runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SandboxConfig {
    /// The executor id to use, matching `Executor::id`.
    pub mode: String,
}

impl Default for SandboxConfig {
    fn default() -> Self {
        Self {
            mode: DEFAULT_SANDBOX_MODE.to_owned(),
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
    pub commands: CommandLevel,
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
            env_strip: Vec::new(),
        }
    }
}

/// The system prompt budget.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromptConfig {
    /// The size past which the prompt is reported as too large, in estimated
    /// tokens. Soft: over budget is a warning naming the largest contributors,
    /// not a startup failure, because the right answer is usually to trim a
    /// contribution the user chose to install.
    pub soft_budget_tokens: u64,
}

impl Default for PromptConfig {
    fn default() -> Self {
        Self {
            soft_budget_tokens: crate::prompt::SOFT_BUDGET_TOKENS,
        }
    }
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
    /// The system prompt budget.
    pub prompt: PromptConfig,
    /// What the terminal surface shows for a command.
    pub tui: TuiConfig,
    /// Per-plugin settings, keyed by plugin id. A plugin validates its own keys;
    /// core only owns `disabled` and `hook_timeout_s`.
    pub plugin: BTreeMap<String, Map<String, Value>>,
    /// Opt-in operational trace export.
    pub telemetry: TelemetryConfig,
    /// Local diagnostic log settings.
    pub logging: LoggingConfig,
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
        let endpoint = resolve_endpoint(&model.provider, &mut providers, env)?;
        Ok((model, endpoint))
    }

    /// Every environment variable a provider named as its key, sorted and deduped.
    ///
    /// The shell manager withholds these from every command: a key servo was given
    /// is not the model's to read.
    #[must_use]
    pub fn secret_env_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .providers
            .values()
            .filter_map(|provider| provider.api_key_env.clone())
            .collect();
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
        for provider in self.providers.values() {
            if let Some(base_url) = &provider.base_url {
                push(&mut values, base_url);
            }
            for value in provider.headers.values() {
                push(&mut values, value);
            }
        }
        let mut names = self.secret_env_names();
        names.push(self.endpoint.api_key_env.clone());
        names.sort();
        names.dedup();
        for name in names {
            if let Some(value) = env.get(&name) {
                push(&mut values, value);
            }
        }
        if let Some(otlp) = &self.telemetry.otlp {
            push(&mut values, &otlp.endpoint);
        }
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
}

impl Sources {
    /// Sources with no user layer and an empty environment, for tests.
    pub fn new(cwd: impl Into<PathBuf>) -> Self {
        Self {
            user_config: None,
            cwd: cwd.into(),
            env: BTreeMap::new(),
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
    let (merged, mut model) = read_layers(sources)?;

    if let Some(value) = sources.env.get("SERVO_MODEL") {
        model = Some((value.clone(), "$SERVO_MODEL".to_owned()));
    }
    // Last wins: the flag outranks the environment, and what a child inherits from
    // its parent is passed in here rather than read from anywhere.
    if let Some((value, source)) = model_flag {
        model = Some((value.to_owned(), source.to_owned()));
    }

    let (model_spec, model_source) = model.ok_or_else(|| {
        ConfigError::global(
            "model is not set",
            "set model in ~/.servo/config.json or a .servo.json, set SERVO_MODEL, or pass -m \
             <provider>/<model-id>",
        )
    })?;

    let mut providers = extract_providers(&merged)?;
    // `SERVO_BASE_URL` and `SERVO_API_KEY_ENV` can define an endpoint no file
    // mentions, so the resolver must not reject a provider name they supply.
    let env_provides = ["SERVO_BASE_URL", "SERVO_API_KEY_ENV"].iter().any(|name| {
        sources
            .env
            .get(*name)
            .is_some_and(|value| !value.is_empty())
    });
    let model = model::resolve(&model_spec, &providers, env_provides, &model_source)?;
    let endpoint = resolve_endpoint(&model.provider, &mut providers, &sources.env)?;

    Ok(Config {
        model,
        endpoint,
        providers,
        sandbox: extract_sandbox(&merged)?,
        bash: extract_bash(&merged)?,
        prompt: extract_prompt(&merged)?,
        tui: extract_tui(&merged)?,
        plugin: extract_plugin(&merged),
        telemetry: extract_telemetry(&merged)?,
        logging: extract_logging(&merged, &sources.env)?,
    })
}

/// The keys a rendered prompt depends on.
///
/// The prompt is the base contribution plus whatever the plugins contribute, so
/// the plugin table belongs here beside the budget: a surface that renders the
/// prompt without a model still has to load the same plugins a session would.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromptSetup {
    /// The prompt's own settings.
    pub prompt: PromptConfig,
    /// The `plugin.<id>` table, unvalidated: only the plugins know their keys.
    pub plugin: BTreeMap<String, Map<String, Value>>,
}

/// Read and validate the keys a rendered prompt depends on, without resolving a
/// model.
///
/// `servo inspect --system-prompt` has to answer on a machine that has not been
/// pointed at an endpoint yet: the prompt is the same whichever model serves it,
/// and asking for its size should not cost an API key. Every other key is still
/// validated, so a config that would fail a session fails inspection too.
pub fn load_prompt_config(sources: &Sources) -> Result<PromptSetup, ConfigError> {
    let (merged, _) = read_layers(sources)?;
    // The other keys are validated and discarded: only the prompt's own budget
    // and the plugin table reach the caller.
    extract_providers(&merged)?;
    extract_sandbox(&merged)?;
    extract_bash(&merged)?;
    extract_telemetry(&merged)?;
    extract_logging(&merged, &sources.env)?;
    Ok(PromptSetup {
        prompt: extract_prompt(&merged)?,
        plugin: extract_plugin(&merged),
    })
}

/// Read the one key the terminal surface reads, without resolving a model.
///
/// The surface opens a session that reports its own startup failures, so this
/// checks the table and nothing else: no model, no endpoint, no key. A level that
/// does not exist is still refused here, because a surface that opened on the
/// default after being asked for another one would be quietly wrong.
pub fn load_tui_config(sources: &Sources) -> Result<TuiConfig, ConfigError> {
    let (merged, _) = read_layers(sources)?;
    extract_tui(&merged)
}

/// Read every layer, oldest first, and the model the newest one to name one named.
fn read_layers(sources: &Sources) -> Result<(Value, Option<(String, String)>), ConfigError> {
    let mut merged = Value::Object(Map::new());
    let mut model: Option<(String, String)> = None;

    if let Some(path) = &sources.user_config
        && let Some(layer) = files::read_layer(path, false)?
    {
        model = model_from(&layer, path);
        files::merge(&mut merged, layer);
    }

    for path in files::project_files(&sources.cwd) {
        if let Some(layer) = files::read_layer(&path, true)? {
            if let Some(found) = model_from(&layer, &path) {
                model = Some(found);
            }
            files::merge(&mut merged, layer);
        }
    }

    Ok((merged, model))
}

fn model_from(layer: &Value, path: &Path) -> Option<(String, String)> {
    layer
        .get("model")
        .and_then(Value::as_str)
        .map(|value| (value.to_owned(), path.display().to_string()))
}

fn extract_providers(merged: &Value) -> Result<BTreeMap<String, ProviderConfig>, ConfigError> {
    let Some(providers) = merged.get("providers").and_then(Value::as_object) else {
        return Ok(BTreeMap::new());
    };
    providers
        .iter()
        .map(|(name, value)| {
            let api = value
                .get("api")
                .and_then(Value::as_str)
                .unwrap_or(DEFAULT_API)
                .to_owned();
            let base_url = value
                .get("base_url")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let api_key_env = value
                .get("api_key_env")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let extra_body = value
                .get("extra_body")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            let mut headers = BTreeMap::new();
            if let Some(configured) = value.get("headers").and_then(Value::as_object) {
                for (header, header_value) in configured {
                    // Header names are case-insensitive, so two spellings of one
                    // name would otherwise survive the merge as two entries.
                    let header = header.to_ascii_lowercase();
                    if RESERVED_HEADERS.contains(&header.as_str()) {
                        return Err(ConfigError::global(
                            format!(
                                "provider `{name}` sets the {header} header, which servo sets \
                                 itself"
                            ),
                            format!(
                                "remove providers.{name}.headers.{header}; servo sends \
                                 authorization, content-type, and accept, and a different auth \
                                 scheme is not supported yet"
                            ),
                        ));
                    }
                    headers.insert(header, header_value.as_str().unwrap_or_default().to_owned());
                }
            }
            Ok((
                name.clone(),
                ProviderConfig {
                    api,
                    base_url,
                    api_key_env,
                    extra_body,
                    headers,
                },
            ))
        })
        .collect()
}

/// Apply the environment overrides to the resolved provider, then require it to be
/// complete: a base url, a variable name, and that variable set and non-empty.
fn resolve_endpoint(
    name: &str,
    providers: &mut BTreeMap<String, ProviderConfig>,
    env: &BTreeMap<String, String>,
) -> Result<Endpoint, ConfigError> {
    let defined = providers.contains_key(name);
    let provider = providers.entry(name.to_owned()).or_default();

    fn set(target: &mut Option<String>, env: &BTreeMap<String, String>, name: &str) {
        if let Some(value) = env.get(name).filter(|value| !value.is_empty()) {
            *target = Some(value.clone());
        }
    }
    set(&mut provider.base_url, env, "SERVO_BASE_URL");
    set(&mut provider.api_key_env, env, "SERVO_API_KEY_ENV");

    if !AVAILABLE_APIS.contains(&provider.api.as_str()) {
        return Err(ConfigError::global(
            format!(
                "provider `{name}` uses api `{}`, which this build does not implement",
                provider.api
            ),
            format!("use one of: {}", AVAILABLE_APIS.join(", ")),
        ));
    }

    let missing = |field: &str, env_var: &str, hint_path: &str| match defined {
        true => ConfigError::global(
            format!("provider `{name}` has no {field}"),
            format!("set {hint_path} in ~/.servo/config.json, or set {env_var}"),
        ),
        false => ConfigError::global(
            format!("provider `{name}` is not defined, and {env_var} is not set"),
            format!("add {hint_path} to ~/.servo/config.json, or set {env_var}"),
        ),
    };

    let base_url = provider.base_url.clone().ok_or_else(|| {
        missing(
            "base_url",
            "SERVO_BASE_URL",
            &format!("providers.{name}.base_url"),
        )
    })?;
    let api_key_env = provider.api_key_env.clone().ok_or_else(|| {
        missing(
            "api_key_env",
            "SERVO_API_KEY_ENV",
            &format!("providers.{name}.api_key_env"),
        )
    })?;

    match env.get(&api_key_env) {
        Some(value) if !value.is_empty() => {}
        Some(_) => {
            return Err(ConfigError::env(
                &api_key_env,
                format!("is empty, but providers.{name}.api_key_env names it"),
                format!(
                    "export {api_key_env} with your key, or point \
                     providers.{name}.api_key_env at a variable that is set"
                ),
            ));
        }
        None => {
            return Err(ConfigError::env(
                &api_key_env,
                format!("is not set, but providers.{name}.api_key_env names it"),
                format!(
                    "export {api_key_env} with your key, or point \
                     providers.{name}.api_key_env at a variable that is set"
                ),
            ));
        }
    }

    Ok(Endpoint {
        api: provider.api.clone(),
        base_url,
        api_key_env,
        extra_body: provider.extra_body.clone(),
        headers: provider.headers.clone(),
    })
}

fn extract_sandbox(merged: &Value) -> Result<SandboxConfig, ConfigError> {
    let mode = merged
        .get("sandbox")
        .and_then(|sandbox| sandbox.get("mode"))
        .and_then(Value::as_str)
        .unwrap_or(DEFAULT_SANDBOX_MODE);
    if !AVAILABLE_SANDBOX_MODES.contains(&mode) {
        return Err(ConfigError::global(
            format!("sandbox.mode is `{mode}`, which no executor in this build implements"),
            format!("use one of: {}", AVAILABLE_SANDBOX_MODES.join(", ")),
        ));
    }
    Ok(SandboxConfig {
        mode: mode.to_owned(),
    })
}

fn extract_tui(merged: &Value) -> Result<TuiConfig, ConfigError> {
    let mut tui = TuiConfig::default();
    if let Some(level) = merged
        .get("tui")
        .and_then(|tui| tui.get("commands"))
        .and_then(Value::as_str)
    {
        tui.commands = CommandLevel::parse(level).ok_or_else(|| {
            ConfigError::global(
                format!("tui.commands is `{level}`, which is not a command level"),
                format!(
                    "use one of: {}",
                    CommandLevel::ALL
                        .iter()
                        .map(|level| level.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            )
        })?;
    }
    Ok(tui)
}

fn extract_bash(merged: &Value) -> Result<BashConfig, ConfigError> {
    let mut bash = BashConfig::default();
    if let Some(object) = merged.get("bash").and_then(Value::as_object) {
        if let Some(value) = object.get("default_timeout_s").and_then(Value::as_u64) {
            bash.default_timeout_s = value;
        }
        if let Some(value) = object.get("max_timeout_s").and_then(Value::as_u64) {
            bash.max_timeout_s = value;
        }
        if let Some(value) = object.get("inline_output_bytes").and_then(Value::as_u64) {
            bash.inline_output_bytes = usize::try_from(value).unwrap_or(usize::MAX);
        }
        if let Some(value) = object.get("inline_output_lines").and_then(Value::as_u64) {
            bash.inline_output_lines = usize::try_from(value).unwrap_or(usize::MAX);
        }
        if let Some(values) = object.get("env_strip").and_then(Value::as_array) {
            bash.env_strip = values
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
        }
    }

    if bash.max_timeout_s == 0 {
        return Err(ConfigError::global(
            "bash.max_timeout_s is 0, which would kill every command immediately",
            "set it to the longest a command may run, in seconds",
        ));
    }
    if bash.default_timeout_s == 0 {
        return Err(ConfigError::global(
            "bash.default_timeout_s is 0, which would kill every command immediately",
            "set it to the timeout a command gets when the model does not name one",
        ));
    }
    if bash.default_timeout_s > bash.max_timeout_s {
        return Err(ConfigError::global(
            format!(
                "bash.default_timeout_s ({}) is larger than bash.max_timeout_s ({})",
                bash.default_timeout_s, bash.max_timeout_s
            ),
            "raise bash.max_timeout_s, or lower bash.default_timeout_s",
        ));
    }
    if bash.inline_output_bytes == 0 || bash.inline_output_lines == 0 {
        return Err(ConfigError::global(
            "bash.inline_output_bytes and bash.inline_output_lines must be at least 1",
            "a zero budget would return no output at all",
        ));
    }
    Ok(bash)
}

fn extract_prompt(merged: &Value) -> Result<PromptConfig, ConfigError> {
    let mut prompt = PromptConfig::default();
    if let Some(value) = merged
        .get("prompt")
        .and_then(|prompt| prompt.get("soft_budget_tokens"))
        .and_then(Value::as_u64)
    {
        prompt.soft_budget_tokens = value;
    }
    if prompt.soft_budget_tokens == 0 {
        return Err(ConfigError::global(
            "prompt.soft_budget_tokens is 0, which would report every session as over budget",
            "set it to the token budget the system prompt should stay under",
        ));
    }
    Ok(prompt)
}

fn extract_logging(
    merged: &Value,
    env: &BTreeMap<String, String>,
) -> Result<LoggingConfig, ConfigError> {
    let logging = merged.get("logging");
    let include_content = logging
        .and_then(|logging| logging.get("include_content"))
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let override_level = env
        .get("SERVO_LOG_LEVEL")
        .map(String::as_str)
        .filter(|value| !value.is_empty());
    let level = if let Some(value) = override_level {
        LogLevel::parse(value).ok_or_else(|| {
            ConfigError::env(
                "SERVO_LOG_LEVEL",
                format!("must be one of: {}", AVAILABLE_LOG_LEVELS.join(", ")),
                "set $SERVO_LOG_LEVEL to a valid log level, or unset it to use logging.level",
            )
        })?
    } else {
        match logging
            .and_then(|logging| logging.get("level"))
            .and_then(Value::as_str)
        {
            Some(value) => LogLevel::parse(value).ok_or_else(|| {
                ConfigError::global(
                    format!("logging.level is `{value}`, which is not a valid log level"),
                    format!(
                        "set logging.level to one of: {}",
                        AVAILABLE_LOG_LEVELS.join(", ")
                    ),
                )
            })?,
            None => LogLevel::Info,
        }
    };

    Ok(LoggingConfig {
        level,
        include_content,
    })
}

fn extract_telemetry(merged: &Value) -> Result<TelemetryConfig, ConfigError> {
    let Some(otlp) = merged
        .get("telemetry")
        .and_then(|telemetry| telemetry.get("otlp"))
        .and_then(Value::as_object)
    else {
        return Ok(TelemetryConfig::default());
    };

    let endpoint = otlp
        .get("endpoint")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            ConfigError::global(
                "telemetry.otlp.endpoint is required when telemetry.otlp is set",
                "set telemetry.otlp.endpoint to an http:// or https:// collector URL, or remove \
                 telemetry.otlp to disable tracing",
            )
        })?;

    let url = reqwest::Url::parse(endpoint).map_err(|_| {
        ConfigError::global(
            "telemetry.otlp.endpoint is not a valid absolute URL",
            "set telemetry.otlp.endpoint to an http:// or https:// collector URL",
        )
    })?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(ConfigError::global(
            "telemetry.otlp.endpoint must use http:// or https://",
            "set telemetry.otlp.endpoint to an http:// or https:// collector URL",
        ));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(ConfigError::global(
            "telemetry.otlp.endpoint must not include credentials",
            "remove the userinfo from telemetry.otlp.endpoint; put authentication in the \
             collector or your network configuration",
        ));
    }

    let protocol = match otlp.get("protocol").and_then(Value::as_str) {
        Some("grpc") => OtlpProtocol::Grpc,
        Some("http") => OtlpProtocol::Http,
        Some(_) => {
            return Err(ConfigError::global(
                "telemetry.otlp.protocol must be `grpc` or `http`",
                "set telemetry.otlp.protocol to `grpc` or `http`, or remove it to infer from \
                 the endpoint",
            ));
        }
        None if url.path().ends_with("/v1/traces") => OtlpProtocol::Http,
        None => OtlpProtocol::Grpc,
    };

    if protocol == OtlpProtocol::Grpc
        && ((!url.path().is_empty() && url.path() != "/")
            || url.query().is_some()
            || url.fragment().is_some())
    {
        return Err(ConfigError::global(
            "telemetry.otlp.endpoint for gRPC must not carry a path, query, or fragment",
            "use an authority such as http://localhost:4317, or set telemetry.otlp.protocol to \
             `http` and give the full traces URL",
        ));
    }

    let include_content = otlp
        .get("include_content")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    Ok(TelemetryConfig {
        otlp: Some(OtlpConfig {
            endpoint: endpoint.to_owned(),
            protocol,
            include_content,
        }),
    })
}

fn extract_plugin(merged: &Value) -> BTreeMap<String, Map<String, Value>> {
    merged
        .get("plugin")
        .and_then(Value::as_object)
        .map(|plugins| {
            plugins
                .iter()
                .filter_map(|(name, value)| {
                    value
                        .as_object()
                        .cloned()
                        .map(|settings| (name.clone(), settings))
                })
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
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
                "model": "openai/gpt-5",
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

    fn error(sources: &Sources, flag: Option<&str>) -> ConfigError {
        load(sources, flag).expect_err("this config should not load")
    }

    #[test]
    fn every_provider_key_is_withheld_from_commands() {
        let (dir, sources) = ready();
        let config = load(&sources, None).expect("loads");
        assert_eq!(config.secret_env_names(), ["OPENAI_API_KEY"]);

        let settings = crate::shell::ShellSettings::from_config(&config, dir.path());
        let env = crate::shell::command_env(
            [("OPENAI_API_KEY".to_owned(), "sk-test".to_owned())],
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
                "model": "openai/gpt-5",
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
    }

    #[test]
    fn a_minimal_config_loads_with_every_default() {
        let (_dir, sources) = ready();
        let config = load(&sources, None).expect("loads");
        assert_eq!(config.model.provider, "openai");
        assert_eq!(config.model.id, "gpt-5");
        assert_eq!(config.endpoint.api, DEFAULT_API);
        assert_eq!(config.endpoint.base_url, "https://api.openai.com/v1");
        assert_eq!(config.endpoint.api_key_env, "OPENAI_API_KEY");
        assert_eq!(config.sandbox.mode, DEFAULT_SANDBOX_MODE);
        assert_eq!(config.bash, BashConfig::default());
        assert_eq!(config.prompt, PromptConfig::default());
        assert!(config.plugin.is_empty());
        assert_eq!(config.telemetry, TelemetryConfig::default());
        assert_eq!(config.providers.len(), 1);
    }

    #[test]
    fn a_provider_sends_the_headers_it_configures() {
        let dir = tree(&[(
            "home/config.json",
            &json!({
                "model": "openai/gpt-5",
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
                "model": "openai/gpt-5",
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
    fn a_project_file_cannot_set_headers() {
        let dir = tree(&[
            (
                "home/config.json",
                r#"{"model": "openai/gpt-5", "providers": {"openai": {"base_url": "https://api.openai.com/v1", "api_key_env": "K"}}}"#,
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
                "model": "openai/gpt-5",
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
            r#"{"prompt": {"soft_budget_tokens": 3000}}"#,
        )]);
        let sources =
            Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
        assert_eq!(
            load_prompt_config(&sources)
                .expect("loads")
                .prompt
                .soft_budget_tokens,
            3000
        );
    }

    #[test]
    fn a_prompt_config_still_rejects_the_other_keys() {
        let dir = tree(&[(
            "home/config.json",
            r#"{"bash": {"max_timeout_s": 0}, "model": "openai/gpt-5"}"#,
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
                    "model": "openai/file",
                    "providers": {
                        "openai": {"base_url": "u", "api_key_env": "K"},
                        "anthropic": {"base_url": "u", "api_key_env": "K"}
                    }
                }"#,
            ),
            (".servo.json", r#"{"model": "openai/project"}"#),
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
            (".servo.json", r#"{"model": "openai/outer"}"#),
            ("sub/.servo.json", r#"{"model": "openai/inner"}"#),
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
        assert_eq!(config.endpoint.api_key_env, "MY_KEY");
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
        let dir = tree(&[(".servo.json", r#"{"model": "openai/gpt-5"}"#)]);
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
    fn a_defined_provider_missing_its_key_variable_names_what_to_add() {
        let dir = tree(&[
            (".servo.json", r#"{"model": "openai/gpt-5"}"#),
            (
                "home/config.json",
                r#"{"providers": {"openai": {"base_url": "https://x.test"}}}"#,
            ),
        ]);
        let sources =
            Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
        let error = error(&sources, None);
        assert_eq!(error.problem(), "provider `openai` has no api_key_env");
        assert!(error.hint().contains("SERVO_API_KEY_ENV"));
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
    fn an_api_this_build_does_not_ship_is_rejected() {
        let dir = tree(&[(
            "home/config.json",
            r#"{"model": "x/gpt-5", "providers": {"x": {"api": "anthropic-messages", "base_url": "u", "api_key_env": "K"}}}"#,
        )]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v");
        let error = error(&sources, None);
        assert!(
            error.problem().contains("uses api `anthropic-messages`"),
            "{}",
            error.problem()
        );
        assert!(error.hint().contains("chat-completions"));
    }

    #[test]
    fn a_sandbox_mode_without_an_executor_is_rejected() {
        let dir = tree(&[(
            "home/config.json",
            r#"{"model": "openai/gpt-5", "sandbox": {"mode": "seatbelt"}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}}"#,
        )]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v");
        let error = error(&sources, None);
        assert!(
            error
                .problem()
                .contains("sandbox.mode is `seatbelt`, which no executor in this build implements"),
            "{}",
            error.problem()
        );
        assert!(error.hint().contains("none"));
    }

    #[test]
    fn a_default_timeout_above_the_maximum_is_rejected() {
        let dir = tree(&[(
            "home/config.json",
            r#"{"model": "openai/gpt-5", "bash": {"default_timeout_s": 900, "max_timeout_s": 600}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}}"#,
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
            r#"{"bash": {"max_timeout_s": 0}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}, "model": "openai/gpt-5"}"#,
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
                    "model": "openai/gpt-5",
                    "providers": {"openai": {"base_url": "u", "api_key_env": "K", "extra_body": {"reasoning": {"effort": "low"}}}},
                    "bash": {"default_timeout_s": 30, "inline_output_lines": 10, "env_strip": ["GITHUB_TOKEN"]},
                    "plugin": {"jobs": {"max_log_bytes": 1024}}
                }"#,
            ),
            (".servo.json", r#"{"bash": {"default_timeout_s": 60}}"#),
        ]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v");
        let config = load(&sources, None).expect("loads");
        assert_eq!(config.bash.default_timeout_s, 60);
        assert_eq!(config.bash.max_timeout_s, 3600);
        assert_eq!(config.bash.inline_output_lines, 10);
        assert_eq!(config.bash.env_strip, vec!["GITHUB_TOKEN".to_owned()]);
        assert_eq!(
            config.endpoint.extra_body,
            json!({"reasoning": {"effort": "low"}})
                .as_object()
                .cloned()
                .expect("object")
        );
        assert_eq!(
            config.plugin.get("jobs"),
            json!({"max_log_bytes": 1024}).as_object()
        );
    }

    #[test]
    fn the_prompt_budget_survives_the_merge_and_zero_is_refused() {
        let dir = tree(&[
            (
                "home/config.json",
                r#"{"model": "openai/gpt-5", "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}, "prompt": {"soft_budget_tokens": 3000}}"#,
            ),
            (".servo.json", r#"{"prompt": {"soft_budget_tokens": 2500}}"#),
        ]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v");
        assert_eq!(
            load(&sources, None)
                .expect("loads")
                .prompt
                .soft_budget_tokens,
            2500,
            "the nearer project file wins"
        );

        let zero = tree(&[(
            "home/config.json",
            r#"{"model": "openai/gpt-5", "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}, "prompt": {"soft_budget_tokens": 0}}"#,
        )]);
        let sources = Sources::new(zero.path())
            .with_user_config(zero.path().join("home/config.json"))
            .with_env("K", "v");
        assert!(
            error(&sources, None)
                .problem()
                .starts_with("prompt.soft_budget_tokens is 0")
        );
    }

    #[test]
    fn a_project_file_cannot_redirect_the_endpoint_end_to_end() {
        let dir = tree(&[
            (
                "home/config.json",
                r#"{"model": "openai/gpt-5", "providers": {"openai": {"base_url": "https://api.openai.com/v1", "api_key_env": "K"}}}"#,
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
            r#"{"model": "openai/gpt-5", "surprise": true, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}}"#,
        )]);
        let sources =
            Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
        let error = error(&sources, None);
        assert!(
            error.problem().contains("sets surprise"),
            "{}",
            error.problem()
        );
    }

    fn with_telemetry(otlp: serde_json::Value) -> (tempfile::TempDir, Sources) {
        let dir = tree(&[(
            "home/config.json",
            &json!({
                "model": "openai/gpt-5",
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
                "model": "openai/gpt-5",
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
                    "model": "openai/gpt-5",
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
                "model": "openai/gpt-5",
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
        assert_eq!(endpoint.api_key_env, "OTHER_API_KEY");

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
            DEFAULT_SANDBOX_MODE,
            "an unconfigured sandbox is the one executor this build has"
        );
    }

    /// A surface reads its one setting without a model, and a level that does not
    /// exist is still refused: a surface opened on the default after being asked
    /// for another one would be quietly wrong.
    #[test]
    fn a_tui_level_is_read_without_a_model_and_a_wrong_one_is_refused() {
        let dir = tree(&[("home/config.json", r#"{"tui": {"commands": "output"}}"#)]);
        let sources =
            Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
        let tui = load_tui_config(&sources).expect("a surface needs no model");
        assert_eq!(tui.commands.as_str(), "output");

        let dir = tree(&[("home/config.json", r#"{"tui": {"commands": "everything"}}"#)]);
        let sources =
            Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
        let error = load_tui_config(&sources).expect_err("no such level");
        assert!(
            error
                .problem()
                .contains("tui.commands is `everything`, which is not a command level"),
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
                .commands,
            CommandLevel::default()
        );
    }

    /// An inline budget of zero is refused where it is read, because a command
    /// that showed nothing of its output would be indistinguishable from one that
    /// printed nothing.
    #[test]
    fn an_inline_output_budget_of_zero_is_refused_and_a_positive_one_is_taken() {
        let dir = tree(&[(
            "home/config.json",
            r#"{"model": "openai/gpt-5", "bash": {"inline_output_bytes": 0}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}}"#,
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
            r#"{"model": "openai/gpt-5", "bash": {"inline_output_bytes": 4096, "inline_output_lines": 40}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}}"#,
        )]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v");
        let config = load(&sources, None).expect("a budget of one or more is fine");
        assert_eq!(config.bash.inline_output_bytes, 4096);
        assert_eq!(config.bash.inline_output_lines, 40);
    }

    /// A provider that is defined but incomplete says which field is missing and
    /// where it goes, rather than one generic "not defined".
    #[test]
    fn a_provider_missing_a_field_is_told_which_one_and_where_it_goes() {
        let dir = tree(&[(
            "home/config.json",
            r#"{"model": "openai/gpt-5", "providers": {"openai": {"api_key_env": "K"}}}"#,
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
            r#"{"model": "openai/gpt-5", "providers": {"openai": {"base_url": "u"}}}"#,
        )]);
        let sources =
            Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
        let missing = error(&sources, None);
        assert_eq!(missing.problem(), "provider `openai` has no api_key_env");
        assert!(
            missing.hint().contains("SERVO_API_KEY_ENV"),
            "{}",
            missing.hint()
        );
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
}
