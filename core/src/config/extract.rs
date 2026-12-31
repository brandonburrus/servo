//! Turn one merged, schema-checked tree into typed settings.
//!
//! Every semantic check lives here, and every failure attaches the file that
//! supplied the offending value when one did.

use servo_agent_sdk::ApprovalPolicy;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path as FsPath, PathBuf};

use serde_json::{Map, Value};
use servo_agent_sdk::palette::Theme;
use servo_agent_sdk::{
    AttentionKind, CacheRates, CacheTtl, CommandLevel, EditingMode, HostPort, KeyNames, Logo,
    NetworkMode, NetworkPolicy, NotifyMethod, Pricing, PromptLights, ReasoningEcho,
    ReasoningEffort, SubmitWhileRunning, SystemRole, ThinkingVerbosity, TranscriptVerbosity,
    parse_size,
};

use crate::packages::PackagesConfig;
use crate::provider::reserved_headers;

use super::TRANSPORT_HEADERS;
use super::ToolChoice;
use super::error::ConfigError;
use super::facts::KnownFacts;
use super::files::{KeyPath, LayerSource, Origins};
use super::rows::extract_rows;
use super::schema::{CORE_ROOTS, NOTIFIED_OF};
use super::source::FactSource;
use super::theme;
use super::types::{MIN_MAX_WIDTH, MOST_COMPLETIONS};
use super::{
    AVAILABLE_LOG_LEVELS, AppConfig, BashConfig, BudgetsConfig, CacheMode, Cutoff, DEFAULT_API,
    Endpoint, INTERACTIONS_API, KeySource, LogLevel, LoggingConfig, MESSAGES_API,
    ModelCapabilities, ModelProfile, NotifyDetached, OnAskDetached, OnDisconnect, OtlpConfig,
    OtlpProtocol, OverLimit, PARTS_CAPABILITIES_HINT, Part, PermissionsConfig, Preset,
    ProviderCapabilities, ProviderConfig, REASONING_CAPABILITIES_HINT, ReasoningCapabilities,
    RequestKnobs, RequestParam, ResponseFormat, SandboxConfig, SessionConfig, StorageConfig,
    TelemetryConfig, TrustConfig, TrustDenyBehavior, TuiConfig, TuiStart, UpdateConfig, by_glob,
};

/// Everything except model selection, shared by every config loader.
#[derive(Clone)]
pub(super) struct Settings {
    pub providers: BTreeMap<String, ProviderConfig>,
    pub sandbox: SandboxConfig,
    pub bash: BashConfig,
    pub budgets: BudgetsConfig,
    pub tui: TuiConfig,
    pub plugins: BTreeMap<String, Map<String, Value>>,
    pub telemetry: TelemetryConfig,
    pub logging: LoggingConfig,
    pub update: UpdateConfig,
    pub packages: PackagesConfig,
    pub session: SessionConfig,
    pub trust: TrustConfig,
    pub permissions: PermissionsConfig,
    pub app: AppConfig,
}

pub(super) fn extract(
    merged: &Value,
    origins: &Origins,
    env: &BTreeMap<String, String>,
    layers: &[LayerSource],
) -> Result<Settings, ConfigError> {
    Ok(Settings {
        providers: extract_providers(merged, origins)?,
        sandbox: extract_sandbox(merged, origins)?,
        bash: extract_bash(merged, origins)?,
        budgets: extract_budgets(merged, origins)?,
        tui: extract_tui(merged, origins, env)?,
        app: extract_app(merged, origins)?,
        plugins: extract_plugins(merged, layers),
        telemetry: extract_telemetry(merged, origins)?,
        logging: extract_logging(merged, origins, env)?,
        update: extract_update(merged, origins)?,
        packages: extract_packages(merged, origins)?,
        session: extract_session(merged, origins)?,
        trust: extract_trust(merged, origins)?,
        permissions: extract_permissions(merged, origins, layers)?,
    })
}

/// Read every provider's fields structurally; api ids are validated against
/// registered provider factories after plugins load.
fn extract_providers(
    merged: &Value,
    origins: &Origins,
) -> Result<BTreeMap<String, ProviderConfig>, ConfigError> {
    let Some(providers) = merged.get("providers").and_then(Value::as_object) else {
        return Ok(BTreeMap::new());
    };
    let mut result = BTreeMap::new();
    for (name, value) in providers {
        let field =
            |key: &str| -> KeyPath { vec!["providers".to_owned(), name.clone(), key.to_owned()] };
        let mut provider = routing_from(name, value, origins)?;
        provider.display_name = display_name_from(value, origins, &field("display_name"))?;
        provider.api_key_env = string_field(value, "api_key_env", origins, &field("api_key_env"))?;
        provider.api_key_secret =
            string_field(value, "api_key_secret", origins, &field("api_key_secret"))?;
        provider.extra_body = match value.get("extra_body") {
            None => Map::new(),
            Some(Value::Object(map)) => map.clone(),
            Some(_) => {
                return Err(wrong_type(
                    origins,
                    &field("extra_body"),
                    "providers extra_body",
                    "an object",
                ));
            }
        };
        if let Some(configured) = value.get("headers") {
            let Some(configured) = configured.as_object() else {
                return Err(wrong_type(
                    origins,
                    &field("headers"),
                    "provider headers",
                    "an object",
                ));
            };
            for (header, header_value) in configured {
                let Some(header_value) = header_value.as_str() else {
                    return Err(wrong_type(
                        origins,
                        &field("headers"),
                        &format!("providers.{name}.headers.{header}"),
                        "a string",
                    ));
                };
                let header = header.to_ascii_lowercase();
                let owner = provider.possible_apis().into_iter().find(|api| {
                    let (reserved, _) = reserved_headers(api);
                    TRANSPORT_HEADERS.contains(&header.as_str())
                        || reserved.contains(&header.as_str())
                });
                if let Some(api) = owner {
                    let (_, why) = reserved_headers(api);
                    return Err(located(
                        origins,
                        &field("headers"),
                        format!(
                            "provider {name} sets the {header} header, which servo sets itself"
                        ),
                        format!("remove providers.{name}.headers.{header}; {why}"),
                    ));
                }
                provider.headers.insert(header, header_value.to_owned());
            }
        }
        provider.capabilities =
            extract_capabilities(value.get("capabilities"), origins, &field("capabilities"))?;
        provider.pricing = extract_pricing(value.get("pricing"), origins, &field("pricing"))?;
        let caching = value.get("caching");
        let (path, owner) = (field("caching"), format!("providers.{name}"));
        let apis = provider.possible_apis();
        let mode = extract_caching(
            caching,
            origins,
            &path,
            &owner,
            &apis,
            provider.unchosen(name),
        )?;
        let ttl = extract_cache_ttl(caching, origins, &path, &owner, &apis)?;
        provider.caching = mode;
        provider.cache_ttl = ttl;
        provider.cache_rates = extract_cache_rates(caching, origins, &path, &owner)?;
        provider.models = extract_models(
            value.get("models"),
            origins,
            &field("models"),
            name,
            &provider,
        )?;
        result.insert(name.clone(), provider);
    }
    Ok(result)
}

/// Which provider an entry reaches and how: its preset, its APIs, and its addresses.
///
/// An entry that says neither `preset` nor `api` takes the defaults of the provider at
/// its `base_url`, if Servo knows that one. Anything the entry says itself wins.
pub(super) fn routing_from(
    name: &str,
    value: &Value,
    origins: &Origins,
) -> Result<ProviderConfig, ConfigError> {
    let field =
        |key: &str| -> KeyPath { vec!["providers".to_owned(), name.to_owned(), key.to_owned()] };
    let text = |key: &str| string_field(value, key, origins, &field(key));
    let api = text("api")?;
    let base_url = text("base_url")?;
    let named = text("preset")?
        .map(|preset| {
            Preset::named(&preset).ok_or_else(|| {
                located(
                    origins,
                    &field("preset"),
                    format!("providers.{name}.preset is {preset}, which Servo does not have"),
                    format!(
                        "use one of: {}; or remove it and set providers.{name}.base_url and \
                         providers.{name}.api",
                        Preset::names()
                    ),
                )
            })
        })
        .transpose()?;
    let recognized = match (&named, &api, &base_url) {
        (None, None, Some(base_url)) => Preset::at(base_url),
        _ => None,
    };
    let preset = named.or(recognized);
    let api_by_model = string_map(value, "api_by_model", origins, &field("api_by_model"))?;
    let mut base_url_by_api =
        string_map(value, "base_url_by_api", origins, &field("base_url_by_api"))?;
    // Another address is another server, so none of the preset's go with it.
    let own_address = named.is_some() && base_url.is_some();
    if let Some(preset) = preset.filter(|_| !own_address) {
        for (api, url) in preset.base_url_by_api {
            base_url_by_api
                .entry((*api).to_owned())
                .or_insert_with(|| (*url).to_owned());
        }
    }
    let base_url = match (named, recognized) {
        (Some(preset), _) => base_url.or_else(|| Some(preset.base_url.to_owned())),
        (None, Some(preset)) if !preset.base_url_by_api.is_empty() => {
            Some(preset.base_url.to_owned())
        }
        _ => base_url,
    };
    let provider = ProviderConfig {
        preset,
        api_stated: api.is_some(),
        api: api.unwrap_or_else(|| preset.map_or(DEFAULT_API, |preset| preset.api).to_owned()),
        api_by_model,
        base_url,
        base_url_by_api,
        ..ProviderConfig::default()
    };
    let configured = value.get("base_url_by_api").and_then(Value::as_object);
    let apis = provider.possible_apis();
    if let Some(unused) = configured
        .into_iter()
        .flat_map(Map::keys)
        .find(|api| !apis.contains(api.as_str()))
    {
        return Err(located(
            origins,
            &append(&field("base_url_by_api"), &[unused]),
            format!(
                "providers.{name}.base_url_by_api has an address for {unused}, but no model of \
                 {name} is asked over it"
            ),
            format!(
                "name {unused} in providers.{name}.api_by_model, or use one of: {}",
                apis.into_iter().collect::<Vec<_>>().join(", ")
            ),
        ));
    }
    Ok(provider)
}

/// An object whose values are all strings, empty when it is absent.
/// The strings of `list`, which the schema has checked holds nothing else.
pub(super) fn strings(list: &Value) -> Vec<String> {
    let items = list.as_array().into_iter().flatten();
    items
        .filter_map(Value::as_str)
        .map(ToOwned::to_owned)
        .collect()
}

fn string_map(
    value: &Value,
    field: &str,
    origins: &Origins,
    path: &KeyPath,
) -> Result<BTreeMap<String, String>, ConfigError> {
    let Some(map) = value.get(field) else {
        return Ok(BTreeMap::new());
    };
    let map = map
        .as_object()
        .ok_or_else(|| wrong_type(origins, path, &join_path(path), "an object"))?;
    map.iter()
        .map(|(key, value)| {
            let path = append(path, &[key]);
            let text = value
                .as_str()
                .ok_or_else(|| wrong_type(origins, &path, &join_path(&path), "a string"))?;
            Ok((key.clone(), text.to_owned()))
        })
        .collect()
}

/// Read a `caching` block: its `mode`, or nothing when the block says none, so
/// the endpoint's setting (or the default) applies. `owner` names the provider or
/// model the block sits under, for the message, and `apis` what it can be asked over.
/// `markers` is refused when none of them has markers to send, because it would read as
/// something that is on, and `unchosen` is the provider when nobody chose its API.
fn extract_caching(
    value: Option<&Value>,
    origins: &Origins,
    path: &KeyPath,
    owner: &str,
    apis: &BTreeSet<&str>,
    unchosen: Option<&str>,
) -> Result<Option<CacheMode>, ConfigError> {
    let Some(mode) = value.and_then(|block| block.get("mode")) else {
        return Ok(None);
    };
    let mode_path = append(path, &["mode"]);
    let Some(text) = mode.as_str() else {
        return Err(wrong_type(
            origins,
            &mode_path,
            &format!("{owner}.caching.mode"),
            "a string",
        ));
    };
    if text == CacheMode::Markers.as_str()
        && !apis
            .iter()
            .any(|api| crate::provider::takes_cache_markers(api))
    {
        let api = joined(apis);
        return Err(located(
            origins,
            &mode_path,
            format!("{owner}.caching.mode is markers, but api {api} has no cache markers"),
            match unchosen {
                Some(provider) => format!(
                    "remove it, use one of: prefix, none, or set providers.{provider}.api to \
                     \"{DEFAULT_API}\", which takes them"
                ),
                None => "remove it, or use one of: prefix, none".to_owned(),
            },
        ));
    }
    CacheMode::parse(text).map(Some).ok_or_else(|| {
        located(
            origins,
            &mode_path,
            format!("{owner}.caching.mode is {text}, which is not a cache mode"),
            format!(
                "use one of: {}",
                CacheMode::ALL.map(CacheMode::as_str).join(", ")
            ),
        )
    })
}

/// Read a `caching` block's `ttl`. Only an API whose cache is marked by the
/// request takes one, so it is an error on any other: a lifetime that is never
/// sent would read as one that is.
fn extract_cache_ttl(
    value: Option<&Value>,
    origins: &Origins,
    path: &KeyPath,
    owner: &str,
    apis: &BTreeSet<&str>,
) -> Result<Option<CacheTtl>, ConfigError> {
    let Some(ttl) = value.and_then(|block| block.get("ttl")) else {
        return Ok(None);
    };
    let ttl_path = append(path, &["ttl"]);
    let Some(text) = ttl.as_str() else {
        return Err(wrong_type(
            origins,
            &ttl_path,
            &format!("{owner}.caching.ttl"),
            "a string",
        ));
    };
    if !apis.contains(MESSAGES_API) {
        let api = joined(apis);
        return Err(located(
            origins,
            &ttl_path,
            format!("{owner}.caching.ttl is set, but api {api} has no cache lifetime"),
            format!("remove it; only api {MESSAGES_API} takes a ttl"),
        ));
    }
    CacheTtl::parse(text).map(Some).ok_or_else(|| {
        located(
            origins,
            &ttl_path,
            format!("{owner}.caching.ttl is {text}, which is not a cache lifetime"),
            format!(
                "use one of: {}",
                CacheTtl::ALL.map(CacheTtl::as_str).join(", ")
            ),
        )
    })
}

fn joined(apis: &BTreeSet<&str>) -> String {
    apis.iter().copied().collect::<Vec<_>>().join(", ")
}

/// What a refused cache rate points at, so the fix is a paste away.
const CACHE_RATES_HINT: &str = "state a cache rate in USD per million tokens, for example \
    { \"read_per_mtok\": 0.125, \"write_per_mtok\": 1.5 }; either may be left out, and 0 is a \
    valid rate for a free cache";

/// A `caching` block's `read_per_mtok` and `write_per_mtok`, each optional: a rate
/// left out is not stated, so the model's other price source decides it. `owner`
/// names the provider or model the block sits under, for the message.
fn extract_cache_rates(
    value: Option<&Value>,
    origins: &Origins,
    path: &KeyPath,
    owner: &str,
) -> Result<CacheRates, ConfigError> {
    let Some(block) = value.and_then(Value::as_object) else {
        return Ok(CacheRates::default());
    };
    let rate = |field: &str| -> Result<Option<f64>, ConfigError> {
        let field_path = append(path, &[field]);
        match block.get(field) {
            None => Ok(None),
            Some(value) => value.as_f64().map(Some).ok_or_else(|| {
                wrong_type(
                    origins,
                    &field_path,
                    &format!("{owner}.caching.{field}"),
                    "a non-negative number",
                )
            }),
        }
    };
    let read = rate("read_per_mtok")?;
    let write = rate("write_per_mtok")?;
    CacheRates::per_mtok(read, write).map_err(|error| {
        let field = if error.rate() == "cache read" {
            "read_per_mtok"
        } else {
            "write_per_mtok"
        };
        located(
            origins,
            &append(path, &[field]),
            format!("{owner}.caching.{field} is invalid: {error}"),
            CACHE_RATES_HINT,
        )
    })
}

fn extract_capabilities(
    value: Option<&Value>,
    origins: &Origins,
    path: &KeyPath,
) -> Result<ProviderCapabilities, ConfigError> {
    let Some(block) = value else {
        return Ok(ProviderCapabilities::default());
    };
    Ok(ProviderCapabilities {
        reasoning: reasoning_from(block.get("reasoning"), origins, path)?,
        parts: parts_from(block.get("parts"), origins, &append(path, &["parts"]))?,
        system_role: system_role_from(block.get("system_role"), origins, path)?,
        request_params: request_params_from(block.get("request_params"), origins, path)?,
    })
}

/// A `reasoning` block: its `efforts` and its `echo`, each only when declared, so
/// a model that states one still inherits the other from its provider.
fn reasoning_from(
    value: Option<&Value>,
    origins: &Origins,
    path: &KeyPath,
) -> Result<Option<ReasoningCapabilities>, ConfigError> {
    let Some(reasoning) = value else {
        return Ok(None);
    };
    let efforts = match reasoning.get("efforts") {
        None => None,
        Some(efforts) => Some(efforts_from(
            Some(efforts),
            origins,
            &append(path, &["reasoning", "efforts"]),
        )?),
    };
    let echo = echo_from(
        reasoning.get("echo"),
        origins,
        &append(path, &["reasoning", "echo"]),
    )?;
    Ok(Some(ReasoningCapabilities { efforts, echo }))
}

/// The tokens `capabilities.reasoning.echo` takes.
pub(super) const ECHO_TOKENS: [(&str, ReasoningEcho); 4] = [
    ("reasoning_content", ReasoningEcho::ReasoningContent),
    ("reasoning", ReasoningEcho::Reasoning),
    ("reasoning_details", ReasoningEcho::ReasoningDetails),
    ("none", ReasoningEcho::None),
];

fn echo_from(
    value: Option<&Value>,
    origins: &Origins,
    path: &KeyPath,
) -> Result<Option<ReasoningEcho>, ConfigError> {
    let Some(value) = value else {
        return Ok(None);
    };
    let shown = join_path(path);
    let text = value.as_str();
    text.and_then(|text| ECHO_TOKENS.iter().find(|(token, _)| *token == text))
        .map(|(_, echo)| Some(*echo))
        .ok_or_else(|| {
            let problem = match text {
                Some(text) => format!("{shown} is {text}, which is not a reasoning echo"),
                None => format!("{shown} must be a string"),
            };
            located(
                origins,
                path,
                problem,
                format!(
                    "use one of: {}",
                    ECHO_TOKENS.map(|(token, _)| token).join(", ")
                ),
            )
        })
}

fn system_role_from(
    value: Option<&Value>,
    origins: &Origins,
    path: &KeyPath,
) -> Result<Option<SystemRole>, ConfigError> {
    let Some(value) = value else {
        return Ok(None);
    };
    let path = append(path, &["system_role"]);
    match value.as_str() {
        Some("system") => Ok(Some(SystemRole::System)),
        Some("developer") => Ok(Some(SystemRole::Developer)),
        _ => Err(located(
            origins,
            &path,
            format!(
                "{} is {}, which is not a system role",
                join_path(&path),
                describe(value)
            ),
            "use \"system\" or \"developer\"",
        )),
    }
}

/// The request knobs a `request_params` list declares. Absent is `None`, which is
/// not an empty list: only a declaration can say a model accepts no knob.
fn request_params_from(
    value: Option<&Value>,
    origins: &Origins,
    path: &KeyPath,
) -> Result<Option<BTreeSet<RequestParam>>, ConfigError> {
    let Some(value) = value else {
        return Ok(None);
    };
    let path = append(path, &["request_params"]);
    let mut declared = BTreeSet::new();
    for item in value.as_array().into_iter().flatten() {
        let param = item.as_str().and_then(RequestParam::parse).ok_or_else(|| {
            located(
                origins,
                &path,
                format!(
                    "{} names {}, which is not a request param",
                    join_path(&path),
                    describe(item)
                ),
                format!("use any of: {}", RequestParam::list()),
            )
        })?;
        declared.insert(param);
    }
    Ok(Some(declared))
}

/// How a value reads in an error: its text when it is a string, else its kind.
fn describe(value: &Value) -> String {
    match value {
        Value::String(text) => text.to_string(),
        Value::Null => "null".to_owned(),
        Value::Bool(_) => "a boolean".to_owned(),
        Value::Number(number) => format!("{number}"),
        Value::Array(_) => "an array".to_owned(),
        Value::Object(_) => "an object".to_owned(),
    }
}

fn extract_models(
    value: Option<&Value>,
    origins: &Origins,
    path: &KeyPath,
    name: &str,
    provider: &ProviderConfig,
) -> Result<BTreeMap<String, ModelProfile>, ConfigError> {
    let Some(models) = value.and_then(Value::as_object) else {
        return Ok(BTreeMap::new());
    };
    models
        .iter()
        .map(|(id, profile)| {
            let model_path = append(path, &[id]);
            let model = extract_model(profile, origins, &model_path, (name, id), provider)?;
            Ok((id.clone(), model))
        })
        .collect()
}

fn extract_model(
    profile: &Value,
    origins: &Origins,
    model_path: &KeyPath,
    (provider, id): (&str, &str),
    entry: &ProviderConfig,
) -> Result<ModelProfile, ConfigError> {
    let provider_capabilities = &entry.capabilities;
    let api = entry.api_for(id);
    let owner = format!("providers.{provider}.models.{id}");
    let capabilities = model_capabilities_from(profile.get("capabilities"), origins, model_path)?;
    let request = request_from(
        profile.get("request"),
        origins,
        &append(model_path, &["request"]),
        &owner,
    )?;
    refuse_undeclared_knobs(
        &request,
        capabilities
            .as_ref()
            .and_then(|capabilities| capabilities.request_params.as_ref())
            .or(provider_capabilities.request_params.as_ref()),
        origins,
        model_path,
        (provider, id),
    )?;
    let default_reasoning_effort = default_effort_from(
        profile.get("default_reasoning_effort"),
        origins,
        model_path,
        (provider, id),
        capabilities.as_ref(),
        provider_capabilities,
    )?;
    let context_window = context_window_from(
        profile.get("context_window"),
        origins,
        model_path,
        (provider, id),
    )?;
    let pricing = extract_pricing(
        profile.get("pricing"),
        origins,
        &append(model_path, &["pricing"]),
    )?;
    let flag_above = match profile.get("flag_above") {
        None => None,
        Some(value) => Some(value.as_f64().and_then(Cutoff::new).ok_or_else(|| {
            located(
                origins,
                &append(model_path, &["flag_above"]),
                format!("{owner}.flag_above is {value}, which is not above 0 and at most 0.5"),
                "set it to a number such as 0.22: a lower one flags more commands",
            )
        })?),
    };
    let name_path = append(model_path, &["display_name"]);
    let display_name = display_name_from(profile, origins, &name_path)?;
    let caching_path = append(model_path, &["caching"]);
    let apis = BTreeSet::from([api]);
    let caching = extract_caching(
        profile.get("caching"),
        origins,
        &caching_path,
        &owner,
        &apis,
        entry.unchosen(provider),
    )?;
    let cache_ttl = extract_cache_ttl(
        profile.get("caching"),
        origins,
        &caching_path,
        &owner,
        &apis,
    )?;
    let cache_rates = extract_cache_rates(profile.get("caching"), origins, &caching_path, &owner)?;
    let backup = profile.get("backup").map(strings);
    Ok(ModelProfile {
        display_name,
        backup,
        default_reasoning_effort,
        capabilities,
        context_window,
        pricing,
        cache_rates,
        caching,
        cache_ttl,
        request,
        flag_above,
    })
}

/// The name a person gave a provider or a model.
fn display_name_from(
    block: &Value,
    origins: &Origins,
    path: &KeyPath,
) -> Result<Option<String>, ConfigError> {
    let name = string_field(block, "display_name", origins, path)?;
    let Some(name) = name.map(|name| name.trim().to_owned()) else {
        return Ok(None);
    };
    if name.is_empty() || name.chars().count() > 60 {
        return Err(located(
            origins,
            path,
            format!("{} is empty or longer than 60 characters", path.join(".")),
            "write a short name, or remove the key to use the one Servo knows",
        ));
    }
    Ok(Some(name))
}

/// A model's own capabilities replace its provider's one by one: each of
/// efforts, echo, parts, system role, and request params is declared or it
/// inherits.
fn model_capabilities_from(
    value: Option<&Value>,
    origins: &Origins,
    model_path: &KeyPath,
) -> Result<Option<ModelCapabilities>, ConfigError> {
    Ok(match value {
        None => None,
        Some(block) => {
            let capabilities = append(model_path, &["capabilities"]);
            Some(ModelCapabilities {
                reasoning: reasoning_from(block.get("reasoning"), origins, &capabilities)?,
                parts: parts_from(
                    block.get("parts"),
                    origins,
                    &append(&capabilities, &["parts"]),
                )?,
                system_role: system_role_from(block.get("system_role"), origins, &capabilities)?,
                request_params: request_params_from(
                    block.get("request_params"),
                    origins,
                    &capabilities,
                )?,
            })
        }
    })
}

fn default_effort_from(
    value: Option<&Value>,
    origins: &Origins,
    model_path: &KeyPath,
    (provider, id): (&str, &str),
    capabilities: Option<&ModelCapabilities>,
    provider_capabilities: &ProviderCapabilities,
) -> Result<Option<ReasoningEffort>, ConfigError> {
    Ok(match value {
        None => None,
        Some(Value::String(value)) => {
            let default_path = append(model_path, &["default_reasoning_effort"]);
            let effort = ReasoningEffort::parse(value.clone()).map_err(|error| {
                located(
                    origins,
                    &default_path,
                    format!(
                        "providers.{provider}.models.{id}.default_reasoning_effort is invalid: {}",
                        error.message()
                    ),
                    REASONING_CAPABILITIES_HINT,
                )
            })?;
            fn declared(capabilities: &ReasoningCapabilities) -> Option<&[ReasoningEffort]> {
                capabilities.efforts.as_deref()
            }
            // Undeclared levels are for the other sources to settle, once the model is
            // known (`ReasoningProfile::check_default`).
            let supported = capabilities
                .and_then(|capabilities| capabilities.reasoning.as_ref())
                .and_then(declared)
                .or_else(|| provider_capabilities.reasoning.as_ref().and_then(declared));
            if let Some(supported) = supported
                && !supported.contains(&effort)
            {
                let hint = if supported.is_empty() {
                    REASONING_CAPABILITIES_HINT.to_owned()
                } else {
                    format!(
                        "use one of: {}, or declare {effort} in \
                         providers.{provider}.capabilities.reasoning.efforts",
                        supported
                            .iter()
                            .map(ReasoningEffort::as_str)
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                };
                return Err(located(
                    origins,
                    &default_path,
                    format!(
                        "providers.{provider}.models.{id}.default_reasoning_effort is {effort}, \
                         which {provider}/{id} does not support"
                    ),
                    hint,
                ));
            }
            Some(effort)
        }
        Some(_) => {
            return Err(wrong_type(
                origins,
                &append(model_path, &["default_reasoning_effort"]),
                &format!("providers.{provider}.models.{id}.default_reasoning_effort"),
                "a string",
            ));
        }
    })
}

fn context_window_from(
    value: Option<&Value>,
    origins: &Origins,
    model_path: &KeyPath,
    (provider, id): (&str, &str),
) -> Result<Option<u64>, ConfigError> {
    Ok(match value {
        None => None,
        Some(Value::Number(number)) if number.as_u64().is_some_and(|tokens| tokens > 0) => {
            number.as_u64()
        }
        Some(_) => {
            return Err(located(
                origins,
                &append(model_path, &["context_window"]),
                format!(
                    "providers.{provider}.models.{id}.context_window must be a positive \
                     whole number of tokens"
                ),
                "write the model's context window as a whole number of tokens, \
                 such as 200000",
            ));
        }
    })
}

/// What a refused price block points at, so the fix is a paste away.
const PRICING_HINT: &str = "state both rates in USD per million tokens, for example \
    { \"input_per_mtok\": 1.25, \"output_per_mtok\": 10.0 }; 0 is a valid rate for a free model";

/// A provider's or a model's `pricing` block. Both rates are required: a block
/// with one would price the other at zero, which looks like a free model.
fn extract_pricing(
    value: Option<&Value>,
    origins: &Origins,
    path: &KeyPath,
) -> Result<Option<Pricing>, ConfigError> {
    let Some(block) = value else {
        return Ok(None);
    };
    let display = join_path(path);
    let Some(block) = block.as_object() else {
        return Err(wrong_type(origins, path, &display, "an object"));
    };
    let rate = |field: &str| -> Result<f64, ConfigError> {
        let field_path = append(path, &[field]);
        match block.get(field) {
            None => Err(located(
                origins,
                path,
                format!("{display} is missing {field}"),
                PRICING_HINT,
            )),
            Some(Value::Number(number)) => number.as_f64().ok_or_else(|| {
                wrong_type(
                    origins,
                    &field_path,
                    &join_path(&field_path),
                    "a non-negative number",
                )
            }),
            Some(_) => Err(wrong_type(
                origins,
                &field_path,
                &join_path(&field_path),
                "a non-negative number",
            )),
        }
    };
    let input = rate("input_per_mtok")?;
    let output = rate("output_per_mtok")?;
    Pricing::per_mtok(input, output).map(Some).map_err(|error| {
        let field = format!("{}_per_mtok", error.rate());
        located(
            origins,
            &append(path, &[&field]),
            format!("{display}.{field} is invalid: {error}"),
            PRICING_HINT,
        )
    })
}

fn efforts_from(
    value: Option<&Value>,
    origins: &Origins,
    path: &KeyPath,
) -> Result<Vec<ReasoningEffort>, ConfigError> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let Some(items) = value.as_array() else {
        return Err(wrong_type(
            origins,
            path,
            &join_path(path),
            "an array of strings",
        ));
    };
    let mut efforts = Vec::new();
    for item in items {
        let Some(text) = item.as_str() else {
            return Err(wrong_type(
                origins,
                path,
                &join_path(path),
                "an array of strings",
            ));
        };
        let effort = ReasoningEffort::parse(text).map_err(|error| {
            located(
                origins,
                path,
                format!("{} is invalid: {}", join_path(path), error.message()),
                REASONING_CAPABILITIES_HINT,
            )
        })?;
        if !efforts.contains(&effort) {
            efforts.push(effort);
        }
    }
    Ok(efforts)
}

/// The kinds of input a `parts` array declares. Absent is `None`, which is not
/// the same as an empty array: only a declaration can say a model takes text and
/// nothing else.
fn parts_from(
    value: Option<&Value>,
    origins: &Origins,
    path: &KeyPath,
) -> Result<Option<BTreeSet<Part>>, ConfigError> {
    let Some(value) = value else {
        return Ok(None);
    };
    let Some(items) = value.as_array() else {
        return Err(wrong_type(
            origins,
            path,
            &join_path(path),
            "an array of strings",
        ));
    };
    let mut parts = BTreeSet::new();
    for item in items {
        let Some(token) = item.as_str() else {
            return Err(wrong_type(
                origins,
                path,
                &join_path(path),
                "an array of strings",
            ));
        };
        let part = Part::parse(token).ok_or_else(|| {
            located(
                origins,
                path,
                format!(
                    "{} names {token}, which is not a kind of input",
                    join_path(path)
                ),
                format!(
                    "use any of: {}; {PARTS_CAPABILITIES_HINT}",
                    Part::TOKENS.join(", ")
                ),
            )
        })?;
        parts.insert(part);
    }
    Ok(Some(parts))
}

/// The typed `request` object of a model profile. The schema has already checked
/// each knob's JSON type and refused unknown keys; this reads the values that have
/// a form of their own, naming the key that is wrong.
fn request_from(
    value: Option<&Value>,
    origins: &Origins,
    path: &KeyPath,
    owner: &str,
) -> Result<RequestKnobs, ConfigError> {
    let Some(request) = value else {
        return Ok(RequestKnobs::default());
    };
    let refuse = |knob: &str, problem: String, hint: String| {
        located(
            origins,
            &append(path, &[knob]),
            format!("{owner}.request.{knob} {problem}"),
            hint,
        )
    };
    let tool_choice = match request.get("tool_choice") {
        None => None,
        Some(value) => Some(value.as_str().and_then(ToolChoice::parse).ok_or_else(|| {
            refuse(
                "tool_choice",
                format!("is {}, which is not a tool choice", describe(value)),
                format!("use one of: {}", ToolChoice::TOKENS.join(", ")),
            )
        })?),
    };
    let max_completion_tokens = match request.get("max_completion_tokens") {
        None => None,
        Some(value) => Some(value.as_u64().filter(|tokens| *tokens > 0).ok_or_else(|| {
            refuse(
                "max_completion_tokens",
                "must be a whole number above zero".to_owned(),
                "write the most tokens a reply may use, such as 4096".to_owned(),
            )
        })?),
    };
    let seed = match request.get("seed") {
        None => None,
        Some(value) => Some(value.as_i64().ok_or_else(|| {
            refuse(
                "seed",
                format!("is {}, where a whole number is expected", describe(value)),
                "write the seed as a whole number such as 7; negative numbers are fine".to_owned(),
            )
        })?),
    };
    let response_format = match request.get("response_format") {
        None => None,
        Some(value) => Some(
            response_format_from(value)
                .map_err(|(problem, hint)| refuse("response_format", problem, hint))?,
        ),
    };
    Ok(RequestKnobs {
        tool_choice,
        parallel_tool_calls: request.get("parallel_tool_calls").and_then(Value::as_bool),
        response_format,
        strict_tools: request.get("strict_tools").and_then(Value::as_bool),
        max_completion_tokens,
        seed,
    })
}

/// The forms `response_format` is written in, as a problem and a hint when it is
/// none of them.
fn response_format_from(value: &Value) -> Result<ResponseFormat, (String, String)> {
    const FORMS: &str = "use \"text\", \"json_object\", or \
        { \"json_schema\": { \"name\": ..., \"schema\": { ... }, \"strict\": true } }";
    let wrong = |problem: String| (problem, FORMS.to_owned());
    match value {
        Value::String(text) if text == "text" => Ok(ResponseFormat::Text),
        Value::String(text) if text == "json_object" => Ok(ResponseFormat::JsonObject),
        Value::String(text) => Err(wrong(format!("is {text}, which is not a response format"))),
        Value::Object(form) => {
            let Some(Value::Object(schema_form)) =
                form.get("json_schema").filter(|_| form.len() == 1)
            else {
                return Err(wrong(
                    "must be \"text\", \"json_object\", or an object with only json_schema"
                        .to_owned(),
                ));
            };
            if let Some(extra) = schema_form
                .keys()
                .find(|key| !matches!(key.as_str(), "name" | "schema" | "strict"))
            {
                return Err(wrong(format!(
                    "sets json_schema.{extra}, which is not one of name, schema, strict"
                )));
            }
            let name = schema_form
                .get("name")
                .and_then(Value::as_str)
                .filter(|name| !name.trim().is_empty())
                .ok_or_else(|| wrong("needs json_schema.name, a non-empty string".to_owned()))?;
            let schema = schema_form
                .get("schema")
                .and_then(Value::as_object)
                .ok_or_else(|| {
                    wrong("needs json_schema.schema, a JSON schema object".to_owned())
                })?;
            let strict = match schema_form.get("strict") {
                None => None,
                Some(Value::Bool(strict)) => Some(*strict),
                Some(_) => {
                    return Err(wrong("sets json_schema.strict to a non-boolean".to_owned()));
                }
            };
            Ok(ResponseFormat::JsonSchema {
                name: name.to_owned(),
                schema: schema.clone(),
                strict,
            })
        }
        other => Err(wrong(format!(
            "is {}, which is not a response format",
            describe(other)
        ))),
    }
}

/// Refuse a configured knob the model's declared `request_params` leaves out.
///
/// Nothing declared means nothing is refused here: an undeclared capability is
/// sent, as an undeclared `parts` is (ADR-0041).
fn refuse_undeclared_knobs(
    request: &RequestKnobs,
    declared: Option<&BTreeSet<RequestParam>>,
    origins: &Origins,
    model_path: &KeyPath,
    (provider, id): (&str, &str),
) -> Result<(), ConfigError> {
    let Some(declared) = declared else {
        return Ok(());
    };
    match request
        .configured()
        .into_iter()
        .find(|knob| !declared.contains(knob))
    {
        None => Ok(()),
        Some(knob) => {
            let token = knob.as_str();
            let model = format!("providers.{provider}.models.{id}");
            Err(located(
                origins,
                &append(model_path, &["request", token]),
                format!(
                    "{model}.request.{token} is set, but {provider}/{id} does not declare \
                     {token} in capabilities.request_params"
                ),
                format!(
                    "add {token} to {model}.capabilities.request_params (a model's list \
                     replaces its provider's, so keep the others), or remove \
                     {model}.request.{token}"
                ),
            ))
        }
    }
}

/// Refuse a configured knob the model is listed as not taking, in the models.dev
/// catalog or by its own endpoint:
/// the tool knobs for a model without tool calling, a JSON `response_format` for
/// one without structured output. `text` is the plain reply every model gives.
///
/// A fact nobody states refuses nothing, and a knob the model's
/// `request_params` names is the person overriding the lists, which they may.
/// The one exception is a JSON `response_format` on `interactions`: that API takes
/// it together with tools on only some models, so one of the two has to say so once
/// there is a catalog to ask.
/// The hint names `cache`, the file `catalog` was read from: the catalog is
/// refreshed only after a config loads, so a wrong fact would otherwise refuse
/// every load with no way to find where it came from.
pub(super) fn check_request_against_facts(
    providers: &BTreeMap<String, ProviderConfig>,
    facts: impl Fn(&str, &str) -> KnownFacts,
    has_catalog: bool,
    cache: Option<&FsPath>,
    origins: &Origins,
) -> Result<(), ConfigError> {
    for (provider_name, provider) in providers {
        for (id, profile) in &provider.models {
            let facts = facts(provider_name, id);
            let declared = profile
                .capabilities
                .as_ref()
                .and_then(|capabilities| capabilities.request_params.as_ref())
                .or(provider.capabilities.request_params.as_ref());
            for knob in profile.request.configured() {
                let schema = matches!(
                    profile.request.response_format,
                    Some(ResponseFormat::JsonSchema { .. })
                );
                // A probe asks for a schema, which says nothing about the other shapes.
                let rejected = facts.rejected_params.contains(&knob)
                    && (knob != RequestParam::ResponseFormat
                        || (schema && facts.refuses_schema == Some(FactSource::Probe)));
                let lacks = if knob.needs_tool_calling() {
                    (facts.tool_call == Some(false))
                        .then_some(("tool calling", FactSource::Catalog))
                } else if knob == RequestParam::ResponseFormat
                    && !matches!(profile.request.response_format, Some(ResponseFormat::Text))
                {
                    facts
                        .refuses_schema
                        .filter(|source| *source != FactSource::Probe)
                        .map(|source| ("structured output", source))
                } else {
                    None
                };
                let unstated = provider.api_for(id) == INTERACTIONS_API
                    && knob == RequestParam::ResponseFormat
                    && !matches!(profile.request.response_format, Some(ResponseFormat::Text))
                    && facts.structured_output().is_none()
                    && has_catalog;
                if (lacks.is_none() && !unstated && !rejected)
                    || declared.is_some_and(|set| set.contains(&knob))
                {
                    continue;
                }
                let token = knob.as_str();
                let model = format!("providers.{provider_name}.models.{id}");
                // Segments, not a dotted string: an id may hold a dot.
                let path = ["providers", provider_name, "models", id, "request", token]
                    .map(str::to_owned)
                    .to_vec();
                if rejected {
                    return Err(located(
                        origins,
                        &path,
                        format!(
                            "{model}.request.{token} is set, but {provider_name}/{id} rejected \
                             {token} when it was probed"
                        ),
                        format!(
                            "remove {model}.request.{token}; or list it, with the model's other \
                             request knobs, in {model}.capabilities.request_params, which \
                             overrides the probe"
                        ),
                    ));
                }
                let Some((lacks, source)) = lacks else {
                    return Err(located(
                        origins,
                        &path,
                        format!(
                            "{model}.request.{token} is set, but only some models take it beside \
                             tools on api {INTERACTIONS_API}, and the models.dev catalog does not \
                             say that {provider_name}/{id} does"
                        ),
                        format!(
                            "if the model takes it, list {token}, with the model's other request \
                             knobs, in {model}.capabilities.request_params; otherwise remove \
                             {model}.request.{token}"
                        ),
                    ));
                };
                let cached = cache
                    .filter(|_| source == FactSource::Catalog)
                    .map(|path| {
                        format!(
                            "; or delete the cached catalog at {}, which is fetched again once a \
                             config loads",
                            path.display()
                        )
                    })
                    .unwrap_or_default();
                return Err(located(
                    origins,
                    &path,
                    format!(
                        "{model}.request.{token} is set, but {provider_name}/{id} is listed \
                         without {lacks} in {source}"
                    ),
                    format!(
                        "remove {model}.request.{token}; or list it, with the model's other \
                         request knobs, in {model}.capabilities.request_params, which overrides \
                         {source}{cached}"
                    ),
                ));
            }
        }
    }
    Ok(())
}

fn append(path: &KeyPath, suffix: &[&str]) -> KeyPath {
    let mut result = path.clone();
    result.extend(suffix.iter().map(|segment| (*segment).to_owned()));
    result
}

/// The network mode when none is set. Host rules mean nothing in an open network, so whoever
/// wrote one, a project included, limits the network to them.
fn default_network_mode(network: &NetworkPolicy) -> NetworkMode {
    if network.allow.is_empty() && network.deny.is_empty() {
        NetworkMode::Open
    } else {
        NetworkMode::Allowlist
    }
}

pub(super) fn extract_sandbox(
    merged: &Value,
    origins: &Origins,
) -> Result<SandboxConfig, ConfigError> {
    let sandbox = merged.get("sandbox");
    let named = match sandbox {
        None => None,
        Some(value) => string_field(value, "mode", origins, &key("sandbox.mode"))?,
    };
    let mode_is_default = named.is_none();
    let mode = named.unwrap_or_else(|| super::default_sandbox_mode().to_owned());
    if mode.trim().is_empty() {
        return Err(located(
            origins,
            &key("sandbox.mode"),
            "sandbox.mode is empty",
            "name the executor id, or remove the key to use the platform default",
        ));
    }
    let mut network = NetworkPolicy::default();
    let mut network_mode = None;
    if let Some(block) = sandbox.and_then(|value| value.get("network")) {
        if let Some(mode) = string_field(block, "mode", origins, &key("sandbox.network.mode"))? {
            let parsed = NetworkMode::parse(&mode).ok_or_else(|| {
                located(
                    origins,
                    &key("sandbox.network.mode"),
                    format!("sandbox.network.mode is {mode}, which is not a network mode"),
                    "use one of: off, allowlist, open",
                )
            })?;
            network_mode = Some(parsed);
        }
        for (field, destination) in [("allow", &mut network.allow), ("deny", &mut network.deny)] {
            let path = key(&format!("sandbox.network.{field}"));
            let Some(values) = block.get(field) else {
                continue;
            };
            let Some(values) = values.as_array() else {
                return Err(located(
                    origins,
                    &path,
                    format!("sandbox.network.{field} is not an array"),
                    "write each rule as a string such as example.com or example.com:443",
                ));
            };
            for value in values {
                let Some(text) = value.as_str() else {
                    return Err(located(
                        origins,
                        &path,
                        format!("sandbox.network.{field} contains a non-string rule"),
                        "write each rule as a string such as example.com or example.com:443",
                    ));
                };
                let Some(rule) = HostPort::parse(text) else {
                    return Err(located(
                        origins,
                        &path,
                        format!("{text} is not a host or host:port rule"),
                        "write example.com, example.com:443, or *.example.com",
                    ));
                };
                destination.push(rule);
            }
        }
        for (field, destination) in [
            ("listen", &mut network.listen),
            ("connect", &mut network.connect),
        ] {
            let path = key(&format!("sandbox.network.{field}"));
            let Some(values) = block.get(field) else {
                continue;
            };
            let Some(values) = values.as_array() else {
                return Err(located(
                    origins,
                    &path,
                    format!("sandbox.network.{field} is not an array"),
                    "write each port as a whole number from 1 to 65535",
                ));
            };
            for value in values {
                let Some(port) = value.as_u64().and_then(|port| u16::try_from(port).ok()) else {
                    return Err(located(
                        origins,
                        &path,
                        format!("sandbox.network.{field} contains {value}, which is not a port"),
                        "write each port as a whole number from 1 to 65535",
                    ));
                };
                if port == 0 {
                    return Err(located(
                        origins,
                        &path,
                        format!("sandbox.network.{field} contains 0, which is not a port"),
                        "write each port as a whole number from 1 to 65535",
                    ));
                }
                if !destination.contains(&port) {
                    destination.push(port);
                }
            }
        }
    }
    network.mode = network_mode.unwrap_or_else(|| default_network_mode(&network));
    if network.mode == NetworkMode::Open && !network.deny.is_empty() {
        return Err(located(
            origins,
            &key("sandbox.network.deny"),
            "sandbox.network.deny cannot be enforced with sandbox.network.mode open",
            "use allowlist mode to enforce deny rules, or remove sandbox.network.deny",
        ));
    }
    let read_deny = match sandbox.and_then(|value| value.get("read_deny")) {
        None => servo_agent_sdk::default_read_deny(),
        Some(values) => extract_strings(values, origins, &key("sandbox.read_deny"))?,
    };
    for entry in &read_deny {
        let path = std::path::Path::new(entry);
        let valid = entry == "~" || entry.starts_with("~/") || path.is_absolute();
        if entry.trim().is_empty()
            || entry.chars().any(char::is_control)
            || !valid
            || path
                .components()
                .any(|part| part == std::path::Component::ParentDir)
        {
            return Err(located(
                origins,
                &key("sandbox.read_deny"),
                format!("{entry} is not a path under the user's home or an absolute path"),
                "write ~/... or an absolute path, one entry per path",
            ));
        }
    }
    let env_allow = match sandbox.and_then(|value| value.get("env_allow")) {
        None => servo_agent_sdk::default_env_allow(),
        Some(values) => extract_strings(values, origins, &key("sandbox.env_allow"))?,
    };
    for pattern in &env_allow {
        let bare = pattern.strip_suffix('*').unwrap_or(pattern);
        if bare.is_empty()
            || pattern.contains('*') && !pattern.ends_with('*')
            || !bare.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            return Err(located(
                origins,
                &key("sandbox.env_allow"),
                format!("{pattern} is not an environment variable name or name prefix"),
                "write names such as PATH, or a prefix such as LC_*",
            ));
        }
    }
    Ok(SandboxConfig {
        mode,
        mode_is_default,
        network,
        read_deny,
        env_allow,
    })
}

fn extract_strings(
    values: &Value,
    origins: &Origins,
    path: &KeyPath,
) -> Result<Vec<String>, ConfigError> {
    let Some(values) = values.as_array() else {
        return Err(located(
            origins,
            path,
            format!("{} is not an array", path.join(".")),
            "write each entry as a string",
        ));
    };
    let mut strings = Vec::with_capacity(values.len());
    for value in values {
        let Some(text) = value.as_str() else {
            return Err(located(
                origins,
                path,
                format!("{} contains a non-string entry", path.join(".")),
                "write each entry as a string",
            ));
        };
        strings.push(text.to_owned());
    }
    Ok(strings)
}

/// Read `block`, which is `tui.notifications`, into `tui`.
fn extract_notifications(
    block: &Value,
    origins: &Origins,
    tui: &mut TuiConfig,
) -> Result<(), ConfigError> {
    let path = key("tui.notifications.method");
    if let Some(method) = string_field(block, "method", origins, &path)? {
        tui.notifications.method = NotifyMethod::parse(&method).ok_or_else(|| {
            located(
                origins,
                &path,
                format!("tui.notifications.method is {method}, which is not a way to be told"),
                format!(
                    "use one of: {}",
                    NotifyMethod::ALL.map(NotifyMethod::as_str).join(", ")
                ),
            )
        })?;
    }
    if let Some(events) = block.get("on") {
        let path = key("tui.notifications.on");
        let events = extract_strings(events, origins, &path)?;
        if let Some(unknown) = events
            .iter()
            .find(|event| !NOTIFIED_OF.contains(&event.as_str()))
        {
            return Err(located(
                origins,
                &path,
                format!("tui.notifications.on has {unknown}, which is not something to be told of"),
                format!("use any of: {}", NOTIFIED_OF.join(", ")),
            ));
        }
        let on = |kind: AttentionKind| events.iter().any(|event| event == kind.as_str());
        tui.notifications.needs_you = on(AttentionKind::NeedsYou);
        tui.notifications.error = on(AttentionKind::Error);
        tui.notifications.finished = on(AttentionKind::Finished);
    }
    let path = key("tui.notifications.min_work_s");
    if let Some(seconds) = integer_field(block, "min_work_s", origins, &path)? {
        tui.notifications.min_work_s = seconds;
    }
    let path = key("tui.notifications.detached");
    if let Some(way) = string_field(block, "detached", origins, &path)? {
        tui.notify_detached = NotifyDetached::parse(&way).ok_or_else(|| {
            located(
                origins,
                &path,
                format!("tui.notifications.detached is {way}, which is not a way to be told"),
                format!(
                    "use one of: {}",
                    NotifyDetached::ALL.map(NotifyDetached::as_str).join(", ")
                ),
            )
        })?;
    }
    Ok(())
}

/// How much of a command the surface whose settings are in `block` shows.
fn command_level(
    merged: &Value,
    origins: &Origins,
    block: &str,
) -> Result<CommandLevel, ConfigError> {
    let name = format!("{block}.bash_verbosity");
    let level = match merged.get(block) {
        Some(block) => string_field(block, "bash_verbosity", origins, &key(&name))?,
        None => None,
    };
    let Some(level) = level else {
        return Ok(CommandLevel::default());
    };
    CommandLevel::parse(&level).ok_or_else(|| {
        located(
            origins,
            &key(&name),
            format!("{name} is {level}, which is not a command level"),
            format!(
                "use one of: {}",
                CommandLevel::ALL.map(CommandLevel::as_str).join(", ")
            ),
        )
    })
}

/// Whether the surface whose settings are in `block` folds work.
fn transcript_verbosity(
    merged: &Value,
    origins: &Origins,
    block: &str,
) -> Result<TranscriptVerbosity, ConfigError> {
    let name = format!("{block}.transcript_verbosity");
    let level = match merged.get(block) {
        Some(block) => string_field(block, "transcript_verbosity", origins, &key(&name))?,
        None => None,
    };
    let Some(level) = level else {
        return Ok(TranscriptVerbosity::default());
    };
    TranscriptVerbosity::parse(&level).ok_or_else(|| {
        located(
            origins,
            &key(&name),
            format!("{name} is {level}, which is not a transcript verbosity"),
            format!(
                "use one of: {}",
                TranscriptVerbosity::ALL
                    .map(TranscriptVerbosity::as_str)
                    .join(", ")
            ),
        )
    })
}

fn extract_app(merged: &Value, origins: &Origins) -> Result<AppConfig, ConfigError> {
    Ok(AppConfig {
        bash_verbosity: command_level(merged, origins, "app")?,
        transcript_verbosity: transcript_verbosity(merged, origins, "app")?,
    })
}

fn extract_tui(
    merged: &Value,
    origins: &Origins,
    env: &BTreeMap<String, String>,
) -> Result<TuiConfig, ConfigError> {
    let mut tui = TuiConfig {
        theme: extract_theme(merged, origins, env)?,
        ..TuiConfig::default()
    };
    tui.bash_verbosity = command_level(merged, origins, "tui")?;
    tui.transcript_verbosity = transcript_verbosity(merged, origins, "tui")?;
    if let Some(block) = merged.get("tui")
        && let Some(mode) = string_field(
            block,
            "submit_while_running",
            origins,
            &key("tui.submit_while_running"),
        )?
    {
        tui.submit_while_running = SubmitWhileRunning::parse(&mode).ok_or_else(|| {
            located(
                origins,
                &key("tui.submit_while_running"),
                format!("tui.submit_while_running is {mode}, which is not a submit mode"),
                format!(
                    "use one of: {}",
                    SubmitWhileRunning::ALL
                        .iter()
                        .map(|mode| mode.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            )
        })?;
    }
    if let Some(block) = merged
        .get("tui")
        .and_then(|block| block.get("notifications"))
    {
        extract_notifications(block, origins, &mut tui)?;
    }
    if let Some(block) = merged.get("tui")
        && let Some(mode) = string_field(block, "editing_mode", origins, &key("tui.editing_mode"))?
    {
        tui.editing_mode = EditingMode::parse(&mode).ok_or_else(|| {
            located(
                origins,
                &key("tui.editing_mode"),
                format!("tui.editing_mode is {mode}, which is not an editing mode"),
                format!(
                    "use one of: {}",
                    EditingMode::ALL
                        .iter()
                        .map(|mode| mode.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            )
        })?;
    }
    if let Some(block) = merged.get("tui")
        && let Some(tinted) = bool_field(block, "diff_tint", origins, &key("tui.diff_tint"))?
    {
        tui.diff_tint = tinted;
    }
    if let Some(block) = merged.get("tui")
        && let Some(start) = string_field(block, "start", origins, &key("tui.start"))?
    {
        tui.start = match start.as_str() {
            "new" => TuiStart::New,
            "sessions" => TuiStart::Sessions,
            other => {
                return Err(located(
                    origins,
                    &key("tui.start"),
                    format!("tui.start is {other}, which it cannot be"),
                    "set tui.start to new or sessions",
                ));
            }
        };
    }
    if let Some(block) = merged.get("tui")
        && let Some(level) = string_field(
            block,
            "thinking_verbosity",
            origins,
            &key("tui.thinking_verbosity"),
        )?
    {
        tui.thinking_verbosity = ThinkingVerbosity::parse(&level).ok_or_else(|| {
            located(
                origins,
                &key("tui.thinking_verbosity"),
                format!("tui.thinking_verbosity is {level}, which is not a thinking verbosity"),
                "use one of: line, block",
            )
        })?;
    }
    if let Some(block) = merged.get("tui")
        && let Some(tips) = bool_field(block, "tips", origins, &key("tui.tips"))?
    {
        tui.tips = tips;
    }
    if let Some(block) = merged.get("tui")
        && let Some(motion) = bool_field(block, "motion", origins, &key("tui.motion"))?
    {
        tui.motion = motion;
    }
    if let Some(block) = merged.get("tui")
        && let Some(says) = bool_field(block, "tab_status", origins, &key("tui.tab_status"))?
    {
        tui.tab_status = says;
    }
    if let Some(block) = merged.get("tui")
        && let Some(shown) = integer_field(
            block,
            "max_completions",
            origins,
            &key("tui.max_completions"),
        )?
    {
        tui.max_completions = u8::try_from(shown)
            .ok()
            .filter(|shown| *shown <= MOST_COMPLETIONS)
            .ok_or_else(|| {
                located(
                    origins,
                    &key("tui.max_completions"),
                    format!("sets tui.max_completions to {shown}"),
                    format!("use 1 to {MOST_COMPLETIONS}, or 0 for no completion list"),
                )
            })?;
    }
    if let Some(block) = merged.get("tui")
        && let Some(names) = string_field(block, "key_names", origins, &key("tui.key_names"))?
    {
        tui.key_names = KeyNames::parse(&names).ok_or_else(|| {
            located(
                origins,
                &key("tui.key_names"),
                format!("tui.key_names is {names}, which is no way to name keys"),
                "use auto, symbols, or words".to_owned(),
            )
        })?;
    }
    if let Some(block) = merged.get("tui")
        && let Some(kind) =
            string_field(block, "prompt_lights", origins, &key("tui.prompt_lights"))?
    {
        tui.prompt_lights = PromptLights::parse(&kind).ok_or_else(|| {
            located(
                origins,
                &key("tui.prompt_lights"),
                format!("tui.prompt_lights is {kind}, which is no kind of light"),
                "use none, monotone, or rainbow".to_owned(),
            )
        })?;
    }
    if let Some(block) = merged.get("tui")
        && let Some(spelling) = bool_field(block, "spelling", origins, &key("tui.spelling"))?
    {
        tui.spelling = spelling;
    }
    if let Some(block) = merged.get("tui")
        && let Some(logo) = string_field(block, "logo", origins, &key("tui.logo"))?
    {
        tui.logo = Logo::parse(&logo).ok_or_else(|| {
            located(
                origins,
                &key("tui.logo"),
                format!("tui.logo is {logo}, which is no way to draw the mark"),
                "use moving, still, or off".to_owned(),
            )
        })?;
    }
    if let Some(width) = merged.pointer("/tui/max_width") {
        tui.max_width = extract_max_width(width, origins)?;
    }
    if let Some(components) = merged.pointer("/tui/components") {
        tui.components = extract_rows(components, origins)?;
    }
    Ok(tui)
}

/// `tui.max_width`: a number of columns, or `full` for all there are.
fn extract_max_width(width: &Value, origins: &Origins) -> Result<Option<u16>, ConfigError> {
    if width.as_str() == Some("full") {
        return Ok(None);
    }
    width
        .as_u64()
        .filter(|columns| *columns >= MIN_MAX_WIDTH)
        .map(|columns| Some(u16::try_from(columns).unwrap_or(u16::MAX)))
        .ok_or_else(|| {
            located(
                origins,
                &key("tui.max_width"),
                format!("sets tui.max_width to {width}"),
                format!("use {MIN_MAX_WIDTH} or more columns, or \"full\" for the whole terminal"),
            )
        })
}

/// The theme to draw with: a `-c theme`, else `SERVO_THEME`, else the `theme` key.
///
/// An empty variable counts as unset, and a bad one is ignored while a `-c theme`
/// names the theme, as every variable yields to its `-c`.
fn extract_theme(
    merged: &Value,
    origins: &Origins,
    env: &BTreeMap<String, String>,
) -> Result<Theme, ConfigError> {
    let path = key("theme");
    let pair = merged.get("theme").and_then(Value::as_object);
    let configured = match pair {
        Some(_) => None,
        None => string_field(merged, "theme", origins, &path)?,
    };
    let pinned = origins
        .get(&path)
        .is_some_and(|origin| origin.as_path() == std::path::Path::new(super::OVERRIDE_SOURCE));
    let variable = env
        .get("SERVO_THEME")
        .map(String::as_str)
        .filter(|value| !value.is_empty() && !pinned);
    if let (Some(pair), None) = (pair, variable) {
        return extract_theme_pair(pair, origins, env);
    }
    let Some(name) = variable.or(configured.as_deref()) else {
        return Ok(Theme::builtin("auto").unwrap_or_default());
    };
    theme::find(env, name)?.ok_or_else(|| {
        let hint = theme::choices(env);
        if variable.is_some() {
            ConfigError::env(
                "SERVO_THEME",
                format!("is {name}, which is not a theme"),
                hint,
            )
        } else {
            located(
                origins,
                &path,
                format!("sets theme to {name}, which is not a theme"),
                hint,
            )
        }
    })
}

/// The theme of `{ "dark": "dusk", "light": "paper" }`, which follows the terminal's page. A
/// side that is left out is the built-in one of its name.
fn extract_theme_pair(
    pair: &serde_json::Map<String, Value>,
    origins: &Origins,
    env: &BTreeMap<String, String>,
) -> Result<Theme, ConfigError> {
    if let Some(name) = pair
        .keys()
        .find(|name| !matches!(&***name, "dark" | "light"))
    {
        return Err(located(
            origins,
            &key(&format!("theme.{name}")),
            format!("sets theme.{name}, which this build does not read"),
            "use dark and light, each with the name of a theme",
        ));
    }
    let side = |side: &str| {
        let path = key(&format!("theme.{side}"));
        let name = match pair.get(side) {
            None => side,
            Some(Value::String(name)) => name,
            Some(_) => return Err(wrong_type(origins, &path, &join_path(&path), "a string")),
        };
        let theme = theme::find(env, name)?.filter(|theme| !theme.follows_page());
        theme.ok_or_else(|| {
            located(
                origins,
                &path,
                format!("sets theme.{side} to {name}, which is not a theme for one page"),
                theme::choices(env).replace("auto, ", ""),
            )
        })
    };
    Ok(Theme::following(side("dark")?, side("light")?))
}

fn extract_bash(merged: &Value, origins: &Origins) -> Result<BashConfig, ConfigError> {
    let mut bash = BashConfig::default();
    if let Some(block) = merged.get("bash") {
        if let Some(value) = integer_field(
            block,
            "default_timeout_s",
            origins,
            &key("bash.default_timeout_s"),
        )? {
            bash.default_timeout_s = value;
        }
        if let Some(value) =
            integer_field(block, "max_timeout_s", origins, &key("bash.max_timeout_s"))?
        {
            bash.max_timeout_s = value;
        }
        if let Some(value) = integer_field(
            block,
            "inline_output_bytes",
            origins,
            &key("bash.inline_output_bytes"),
        )? {
            bash.inline_output_bytes = usize::try_from(value).map_err(|_| {
                located(
                    origins,
                    &key("bash.inline_output_bytes"),
                    "bash.inline_output_bytes does not fit on this platform",
                    "lower bash.inline_output_bytes",
                )
            })?;
        }
        if let Some(value) = integer_field(
            block,
            "inline_output_lines",
            origins,
            &key("bash.inline_output_lines"),
        )? {
            bash.inline_output_lines = usize::try_from(value).map_err(|_| {
                located(
                    origins,
                    &key("bash.inline_output_lines"),
                    "bash.inline_output_lines does not fit on this platform",
                    "lower bash.inline_output_lines",
                )
            })?;
        }
        if let Some(value) = integer_field(
            block,
            "max_output_bytes",
            origins,
            &key("bash.max_output_bytes"),
        )? {
            bash.max_output_bytes = usize::try_from(value).map_err(|_| {
                located(
                    origins,
                    &key("bash.max_output_bytes"),
                    "bash.max_output_bytes does not fit on this platform",
                    "lower bash.max_output_bytes",
                )
            })?;
        }
        if let Some(values) = block.get("env_strip") {
            let Some(values) = values.as_array() else {
                return Err(wrong_type(
                    origins,
                    &key("bash.env_strip"),
                    "bash.env_strip",
                    "an array of strings",
                ));
            };
            bash.env_strip = values
                .iter()
                .map(|value| {
                    value.as_str().map(str::to_owned).ok_or_else(|| {
                        wrong_type(
                            origins,
                            &key("bash.env_strip"),
                            "bash.env_strip",
                            "an array of strings",
                        )
                    })
                })
                .collect::<Result<Vec<_>, _>>()?;
        }
    }
    if bash.max_timeout_s == 0 {
        return Err(located(
            origins,
            &key("bash.max_timeout_s"),
            "bash.max_timeout_s is 0, which would kill every command immediately",
            "set it to the longest a command may run, in seconds",
        ));
    }
    if bash.default_timeout_s == 0 {
        return Err(located(
            origins,
            &key("bash.default_timeout_s"),
            "bash.default_timeout_s is 0, which would kill every command immediately",
            "set it to the timeout a command gets when the model does not name one",
        ));
    }
    if bash.default_timeout_s > bash.max_timeout_s {
        return Err(located(
            origins,
            &key("bash.default_timeout_s"),
            format!(
                "bash.default_timeout_s ({}) is larger than bash.max_timeout_s ({})",
                bash.default_timeout_s, bash.max_timeout_s
            ),
            "raise bash.max_timeout_s, or lower bash.default_timeout_s",
        ));
    }
    if bash.inline_output_bytes == 0 || bash.inline_output_lines == 0 {
        let failed = if bash.inline_output_bytes == 0 {
            key("bash.inline_output_bytes")
        } else {
            key("bash.inline_output_lines")
        };
        return Err(located(
            origins,
            &failed,
            "bash.inline_output_bytes and bash.inline_output_lines must be at least 1",
            "a zero budget would return no output at all",
        ));
    }
    if bash.max_output_bytes == 0 {
        return Err(located(
            origins,
            &key("bash.max_output_bytes"),
            "bash.max_output_bytes is 0, which would save no spilled output",
            "set it to the most bytes a spilled output may save",
        ));
    }
    Ok(bash)
}

fn extract_budgets(merged: &Value, origins: &Origins) -> Result<BudgetsConfig, ConfigError> {
    let mut budgets = BudgetsConfig::default();
    if let Some(block) = merged.get("budgets")
        && let Some(value) = integer_field(
            block,
            "system_prompt_warn_limit",
            origins,
            &key("budgets.system_prompt_warn_limit"),
        )?
    {
        budgets.system_prompt_warn_limit = value;
    }
    if budgets.system_prompt_warn_limit == 0 {
        return Err(located(
            origins,
            &key("budgets.system_prompt_warn_limit"),
            "budgets.system_prompt_warn_limit is 0, which would report every session as over budget",
            "set it to the token budget the system prompt should stay under",
        ));
    }
    Ok(budgets)
}

fn extract_update(merged: &Value, origins: &Origins) -> Result<UpdateConfig, ConfigError> {
    let Some(update) = merged.get("update") else {
        return Ok(UpdateConfig {
            check: true,
            auto: false,
        });
    };
    Ok(UpdateConfig {
        check: bool_field(update, "check", origins, &key("update.check"))?.unwrap_or(true),
        auto: bool_field(update, "auto", origins, &key("update.auto"))?.unwrap_or(false),
    })
}

pub(super) fn extract_packages(
    merged: &Value,
    origins: &Origins,
) -> Result<PackagesConfig, ConfigError> {
    let Some(block) = merged.get("packages") else {
        return Ok(PackagesConfig::default());
    };
    PackagesConfig::read(block).map_err(|(below, problem)| {
        let mut path = key("packages");
        path.extend(below);
        let hint = "change it, or remove it";
        let problem = format!("{} {problem}", super::keys::display(&path));
        located(origins, &path, problem, hint)
    })
}

fn extract_logging(
    merged: &Value,
    origins: &Origins,
    env: &BTreeMap<String, String>,
) -> Result<LoggingConfig, ConfigError> {
    let logging = merged.get("logging");
    let include_content = match logging {
        None => false,
        Some(value) => bool_field(
            value,
            "include_content",
            origins,
            &key("logging.include_content"),
        )?
        .unwrap_or(false),
    };
    // A `-c logging.level` outranks the variable, as `-c` outranks every one.
    let override_level = env
        .get("SERVO_LOG_LEVEL")
        .map(String::as_str)
        .filter(|value| !value.is_empty())
        .filter(|_| {
            origins.get(&key("logging.level")).is_none_or(|origin| {
                origin.as_path() != std::path::Path::new(super::OVERRIDE_SOURCE)
            })
        });
    let level = if let Some(value) = override_level {
        LogLevel::parse(value).ok_or_else(|| {
            ConfigError::env(
                "SERVO_LOG_LEVEL",
                format!("must be one of: {}", AVAILABLE_LOG_LEVELS.join(", ")),
                "set $SERVO_LOG_LEVEL to a valid log level, or unset it to use logging.level",
            )
        })?
    } else {
        let configured = match logging {
            None => None,
            Some(value) => string_field(value, "level", origins, &key("logging.level"))?,
        };
        match configured {
            Some(value) => LogLevel::parse(&value).ok_or_else(|| {
                located(
                    origins,
                    &key("logging.level"),
                    format!("logging.level is {value}, which is not a valid log level"),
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

fn extract_session(merged: &Value, origins: &Origins) -> Result<SessionConfig, ConfigError> {
    let Some(session) = merged.get("session") else {
        return Ok(SessionConfig::default());
    };
    let path = key("session.on_disconnect");
    let on_disconnect = match string_field(session, "on_disconnect", origins, &path)?.as_deref() {
        None | Some("detach") => OnDisconnect::Detach,
        Some("finish_turn") => OnDisconnect::FinishTurn,
        Some("stop") => OnDisconnect::Stop,
        Some(other) => {
            return Err(located(
                origins,
                &path,
                format!("session.on_disconnect is {other}, which it cannot be"),
                "set session.on_disconnect to detach, finish_turn, or stop",
            ));
        }
    };
    let path = key("session.on_ask_detached");
    let on_ask_detached = match string_field(session, "on_ask_detached", origins, &path)? {
        None => OnAskDetached::default(),
        Some(value) => OnAskDetached::parse(&value).ok_or_else(|| {
            located(
                origins,
                &path,
                format!("session.on_ask_detached is {value:?}, which it cannot be"),
                "set session.on_ask_detached to wait, refuse, or a time such as 10m, in s, m, or h",
            )
        })?,
    };
    Ok(SessionConfig {
        auto_title: bool_field(session, "auto_title", origins, &key("session.auto_title"))?
            .unwrap_or(SessionConfig::default().auto_title),
        storage: extract_storage(session, origins)?,
        on_disconnect,
        on_ask_detached,
        output_instructions: string_field(
            session,
            "output_instructions",
            origins,
            &key("session.output_instructions"),
        )?,
    })
}

fn extract_storage(session: &Value, origins: &Origins) -> Result<StorageConfig, ConfigError> {
    let mut storage = StorageConfig::default();
    let Some(block) = session.get("storage") else {
        return Ok(storage);
    };
    if let Some(limit) = extract_limit(block, "limit", origins)? {
        storage.limit = limit;
    }
    if let Some(limit) = extract_limit(block, "session_limit", origins)? {
        storage.session_limit = limit;
    }
    let path = key("session.storage.over_limit");
    storage.over_limit = match string_field(block, "over_limit", origins, &path)?.as_deref() {
        None | Some("trim") => OverLimit::Trim,
        Some("delete") => OverLimit::Delete,
        Some("warn") => OverLimit::Warn,
        Some(other) => {
            return Err(located(
                origins,
                &path,
                format!("session.storage.over_limit is {other:?}, which it cannot be"),
                "set session.storage.over_limit to trim, delete, or warn",
            ));
        }
    };
    let path = key("session.storage.trim");
    if let Some(kinds) = block.get("trim") {
        storage.trim = extract_strings(kinds, origins, &path)?;
        let twice =
            (1..storage.trim.len()).find(|&at| storage.trim[..at].contains(&storage.trim[at]));
        if let Some(at) = twice {
            return Err(located(
                origins,
                &path,
                format!("session.storage.trim has {:?} twice", storage.trim[at]),
                "list each kind once, in the order they should go",
            ));
        }
    }
    let path = key("session.storage.trim_after_days");
    if let Some(days) = integer_field(block, "trim_after_days", origins, &path)? {
        storage.trim_after_days = (days > 0).then_some(days);
    }
    Ok(storage)
}

/// The size that `name` of the `session.storage` block sets, where the inner `None` is
/// no limit.
fn extract_limit(
    block: &Value,
    name: &str,
    origins: &Origins,
) -> Result<Option<Option<u64>>, ConfigError> {
    let path = key(&format!("session.storage.{name}"));
    match string_field(block, name, origins, &path)?.as_deref() {
        None => Ok(None),
        Some("none") => Ok(Some(None)),
        Some(size) => match parse_size(size) {
            Some(bytes) => Ok(Some(Some(bytes))),
            None => Err(located(
                origins,
                &path,
                format!("session.storage.{name} is {size:?}, which is not a size"),
                "write a number and a unit, such as \"16GiB\" or \"500MB\", or \"none\"",
            )),
        },
    }
}

fn extract_telemetry(merged: &Value, origins: &Origins) -> Result<TelemetryConfig, ConfigError> {
    let Some(telemetry) = merged.get("telemetry") else {
        return Ok(TelemetryConfig::default());
    };
    let Some(otlp) = telemetry.get("otlp") else {
        return Ok(TelemetryConfig::default());
    };
    if !otlp.is_object() {
        return Err(wrong_type(
            origins,
            &key("telemetry.otlp"),
            "telemetry.otlp",
            "an object",
        ));
    }
    let endpoint = string_field(otlp, "endpoint", origins, &key("telemetry.otlp.endpoint"))?
        .ok_or_else(|| {
            located(
                origins,
                &key("telemetry.otlp"),
                "telemetry.otlp.endpoint is required when telemetry.otlp is set",
                "set telemetry.otlp.endpoint to an http:// or https:// collector URL, or remove \
                 telemetry.otlp to disable tracing",
            )
        })?;
    let url = reqwest::Url::parse(&endpoint).map_err(|_| {
        located(
            origins,
            &key("telemetry.otlp.endpoint"),
            "telemetry.otlp.endpoint is not a valid absolute URL",
            "set telemetry.otlp.endpoint to an http:// or https:// collector URL",
        )
    })?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(located(
            origins,
            &key("telemetry.otlp.endpoint"),
            "telemetry.otlp.endpoint must use http:// or https://",
            "set telemetry.otlp.endpoint to an http:// or https:// collector URL",
        ));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(located(
            origins,
            &key("telemetry.otlp.endpoint"),
            "telemetry.otlp.endpoint must not include credentials",
            "remove the userinfo from telemetry.otlp.endpoint; put authentication in the \
             collector or your network configuration",
        ));
    }
    let protocol = match string_field(otlp, "protocol", origins, &key("telemetry.otlp.protocol"))?
        .as_deref()
    {
        Some("grpc") => OtlpProtocol::Grpc,
        Some("http") => OtlpProtocol::Http,
        Some(_) => {
            return Err(located(
                origins,
                &key("telemetry.otlp.protocol"),
                "telemetry.otlp.protocol must be grpc or http",
                "set telemetry.otlp.protocol to grpc or http, or remove it to infer from \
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
        return Err(located(
            origins,
            &key("telemetry.otlp.endpoint"),
            "telemetry.otlp.endpoint for gRPC must not carry a path, query, or fragment",
            "use an authority such as http://localhost:4317, or set telemetry.otlp.protocol to \
             http and give the full traces URL",
        ));
    }
    let include_content = bool_field(
        otlp,
        "include_content",
        origins,
        &key("telemetry.otlp.include_content"),
    )?
    .unwrap_or(false);
    Ok(TelemetryConfig {
        otlp: Some(OtlpConfig {
            endpoint,
            protocol,
            include_content,
        }),
    })
}

/// The key under which each plugin entry carries what every config file said on its
/// own, for [`PluginConfig::layers`](servo_agent_sdk::PluginConfig::layers).
///
/// Like `disabled` and `hook_timeout_s` it is the host's, and the plugin set removes
/// it before a plugin reads its settings. It starts with `$`, which no plugin
/// setting does (the root `$schema` belongs to the file), and the value here
/// replaces anything a file wrote under that name.
pub(crate) const PLUGIN_LAYERS_KEY: &str = "$layers";

/// Each file's own block for plugin `id`, user file first and nearest last.
fn plugin_layers(id: &str, layers: &[LayerSource]) -> Value {
    let found = layers.iter().filter_map(|layer| {
        let block = layer.value.get(id)?.as_object()?;
        let mut said = serde_json::json!({
            "scope": layer.scope.as_str(),
            "file": layer.path.display().to_string(),
            "settings": block,
        });
        if layer.shared {
            said["shared"] = Value::Bool(true);
        }
        Some(said)
    });
    Value::Array(found.collect())
}

/// All top-level plugin/built-in entries. For the shared `tui` and `sandbox`
/// blocks only the host-owned keys enter the plugin table; core keeps the rest.
fn extract_plugins(merged: &Value, layers: &[LayerSource]) -> BTreeMap<String, Map<String, Value>> {
    let Some(root) = merged.as_object() else {
        return BTreeMap::new();
    };
    let mut plugins = BTreeMap::new();
    for (id, value) in root {
        if matches!(id.as_str(), "tui" | "sandbox") {
            let Some(block) = value.as_object() else {
                continue;
            };
            let host: Map<String, Value> = block
                .iter()
                .filter(|(key, _)| matches!(key.as_str(), "disabled" | "hook_timeout_s"))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            if !host.is_empty() {
                plugins.insert(id.clone(), host);
            }
            continue;
        }
        if CORE_ROOTS.contains(&id.as_str()) {
            continue;
        }
        // The schema has already rejected legacy roots; whatever
        // remains is an opaque plugin entry, including external `command`/`args`.
        if let Some(settings) = value.as_object() {
            let mut settings = settings.clone();
            settings.insert(PLUGIN_LAYERS_KEY.to_owned(), plugin_layers(id, layers));
            plugins.insert(id.clone(), settings);
        }
    }
    plugins
}

fn extract_trust(merged: &Value, origins: &Origins) -> Result<TrustConfig, ConfigError> {
    let Some(block) = merged.get("trust") else {
        return Ok(TrustConfig::default());
    };
    let path = key("trust.deny_behavior");
    let deny_behavior = match string_field(block, "deny_behavior", origins, &path)?.as_deref() {
        None | Some("quit") => TrustDenyBehavior::Quit,
        Some("no_config") => TrustDenyBehavior::NoConfig,
        Some(other) => {
            return Err(located(
                origins,
                &path,
                format!("trust.deny_behavior is {other}, which is not a deny behavior"),
                "set trust.deny_behavior to quit or no_config",
            ));
        }
    };
    Ok(TrustConfig { deny_behavior })
}

fn extract_permissions(
    merged: &Value,
    origins: &Origins,
    layers: &[LayerSource],
) -> Result<PermissionsConfig, ConfigError> {
    let checks = super::permissions::extract(layers)?;
    let Some(block) = merged
        .get("permissions")
        .and_then(|permissions| permissions.get("approval"))
    else {
        return Ok(checks);
    };
    let path = key("permissions.approval.headless");
    let headless = match string_field(block, "headless", origins, &path)?.as_deref() {
        None => ApprovalPolicy::default(),
        Some(value) => ApprovalPolicy::parse(value).ok_or_else(|| {
            located(
                origins,
                &path,
                format!("permissions.approval.headless is {value}, which is not a policy"),
                "set permissions.approval.headless to never or always",
            )
        })?,
    };
    let roots_path = key("permissions.approval.roots");
    let roots = match block.get("roots") {
        None => Vec::new(),
        Some(values) => extract_strings(values, origins, &roots_path)?,
    };
    let mut allowed_roots = Vec::with_capacity(roots.len());
    for root in roots {
        let parsed = FsPath::new(&root);
        if root.is_empty()
            || root.chars().any(char::is_control)
            || !parsed.is_absolute()
            || parsed
                .components()
                .any(|part| matches!(part, Component::ParentDir))
        {
            return Err(located(
                origins,
                &roots_path,
                format!(
                    "permissions.approval.roots contains {root}, which is not an absolute folder"
                ),
                "write roots as absolute paths without ..",
            ));
        }
        allowed_roots.push(PathBuf::from(root));
    }
    let hosts_path = key("permissions.approval.hosts");
    let hosts = match block.get("hosts") {
        None => Vec::new(),
        Some(values) => extract_strings(values, origins, &hosts_path)?,
    };
    let mut allowed_hosts = Vec::with_capacity(hosts.len());
    for host in hosts {
        let parsed = HostPort::parse(&host).ok_or_else(|| {
            located(
                origins,
                &hosts_path,
                format!("permissions.approval.hosts contains {host}, which is not a host"),
                "write hosts as host, host:port, or [ipv6]:port",
            )
        })?;
        allowed_hosts.push(parsed.to_string());
    }
    Ok(PermissionsConfig {
        headless,
        roots: allowed_roots,
        hosts: allowed_hosts,
        ..checks
    })
}

fn key(path: &str) -> KeyPath {
    path.split('.').map(str::to_owned).collect()
}

/// Report a value that does not have the type the schema promised.
fn wrong_type(origins: &Origins, path: &KeyPath, display: &str, wanted: &str) -> ConfigError {
    located(
        origins,
        path,
        format!("sets {display} to a value where {wanted} is expected"),
        format!("write {display} as {wanted}"),
    )
}

fn string_field(
    value: &Value,
    field: &str,
    origins: &Origins,
    path: &KeyPath,
) -> Result<Option<String>, ConfigError> {
    match value.get(field) {
        None => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(wrong_type(origins, path, &join_path(path), "a string")),
    }
}

fn integer_field(
    value: &Value,
    field: &str,
    origins: &Origins,
    path: &KeyPath,
) -> Result<Option<u64>, ConfigError> {
    match value.get(field) {
        None => Ok(None),
        Some(Value::Number(number)) => number
            .as_u64()
            .map(Some)
            .ok_or_else(|| wrong_type(origins, path, &join_path(path), "a whole number")),
        Some(_) => Err(wrong_type(
            origins,
            path,
            &join_path(path),
            "a whole number",
        )),
    }
}

pub(super) fn bool_field(
    value: &Value,
    field: &str,
    origins: &Origins,
    path: &KeyPath,
) -> Result<Option<bool>, ConfigError> {
    match value.get(field) {
        None => Ok(None),
        Some(Value::Bool(flag)) => Ok(Some(*flag)),
        Some(_) => Err(wrong_type(origins, path, &join_path(path), "true or false")),
    }
}

fn join_path(path: &KeyPath) -> String {
    path.join(".")
}

/// Attach the source that supplied `path`, or its nearest containing block for a
/// missing key, to a semantic error.
pub(super) fn located(
    origins: &Origins,
    path: &KeyPath,
    problem: impl Into<String>,
    hint: impl Into<String>,
) -> ConfigError {
    let mut candidate = path.clone();
    loop {
        if let Some(source) = origins.get(&candidate) {
            return ConfigError::file(source, problem, hint);
        }
        if candidate.pop().is_none() {
            return ConfigError::global(problem, hint);
        }
    }
}

/// Resolve one endpoint using the environment overrides when it is the selected
/// default provider, and require its structure to be complete.
///
/// Whether the key variable is set or the secret exists is checked on first use,
/// not here, so a keychain or unused role never blocks startup.
///
/// With a model, it is the endpoint that model is served from. Without one it is the
/// provider's own, where it lists its models.
///
/// `overridden` holds the key paths a `-c` override set; `SERVO_BASE_URL` and
/// `SERVO_API_KEY_ENV` yield to one that names this provider's same key.
pub(super) fn endpoint_for(
    (name, model): (&str, Option<&str>),
    providers: &mut BTreeMap<String, ProviderConfig>,
    env: &BTreeMap<String, String>,
    apply_env_overrides: bool,
    overridden: &BTreeSet<KeyPath>,
) -> Result<Endpoint, ConfigError> {
    let defined = providers.contains_key(name);
    let provider = providers.entry(name.to_owned()).or_default();
    let pinned = |field: &str| {
        overridden.contains(&vec![
            "providers".to_owned(),
            name.to_owned(),
            field.to_owned(),
        ])
    };
    let env_override = if apply_env_overrides {
        if let Some(value) = env.get("SERVO_BASE_URL").filter(|value| !value.is_empty())
            && !pinned("base_url")
        {
            provider.base_url = Some(value.clone());
            provider.base_url_by_api.clear();
        }
        env.get("SERVO_API_KEY_ENV")
            .filter(|value| !value.is_empty())
            .filter(|_| !pinned("api_key_env") && !pinned("api_key_secret"))
            .cloned()
    } else {
        None
    };
    let missing = |field: &str, env_var: &str, hint_path: &str| match (defined, apply_env_overrides)
    {
        (true, true) => ConfigError::global(
            format!("provider {name} has no {field}"),
            format!("set {hint_path} in ~/.servo/config.json, or set {env_var}"),
        ),
        (true, false) => ConfigError::global(
            format!("provider {name} has no {field}"),
            format!("set {hint_path} in ~/.servo/config.json"),
        ),
        (false, true) => ConfigError::global(
            format!("provider {name} is not defined, and {env_var} is not set"),
            format!("add {hint_path} to ~/.servo/config.json, or set {env_var}"),
        ),
        (false, false) => ConfigError::global(
            format!("provider {name} is not defined"),
            format!("add {hint_path} to ~/.servo/config.json"),
        ),
    };
    if provider.api_key_env.is_some() && provider.api_key_secret.is_some() {
        return Err(ConfigError::global(
            format!("provider {name} sets both api_key_env and api_key_secret, which is ambiguous"),
            format!("keep one of providers.{name}.api_key_env or providers.{name}.api_key_secret"),
        ));
    }
    if let Some(model) = model
        && let Err((one, other)) = by_glob(&provider.api_by_model, model)
    {
        return Err(ConfigError::global(
            format!(
                "{one} and {other} in providers.{name}.api_by_model fit {name}/{model} equally \
                 well"
            ),
            "make one of them more specific, or remove one",
        ));
    }
    let api = model.map_or(provider.api.as_str(), |model| provider.api_for(model));
    let base_url = provider.url_for(api).map(str::to_owned).ok_or_else(|| {
        missing(
            "base_url",
            "SERVO_BASE_URL",
            &format!("providers.{name}.base_url"),
        )
    })?;
    let key = if let Some(env_name) = env_override {
        KeySource::Env(env_name)
    } else {
        provider.key_source(name)
    };
    Ok(Endpoint {
        api: api.to_owned(),
        base_url,
        key,
        extra_body: provider.extra_body.clone(),
        headers: provider.headers.clone(),
    })
}

#[cfg(test)]
mod tests;
