//! The individual checks `servo doctor` runs, in their fixed order.
//!
//! Each check is a small read-only probe paired with a pure decision function.
//! The probes never resolve a credential, write a log, enter raw mode, or talk
//! to the network; the decision functions are what the unit tests exercise.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{self, IsTerminal, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};
use servo_agent_core::{
    CHOSEN_BY_SERVO, ConfigDiagnosis, ConfigError, ConfigLayerDiagnosis, ConfigLayerState,
    DEFAULT_SANDBOX_MODE, KeySource, LocalLog, PluginDiagnosis, PluginError, ProjectTrustGate,
    RoleDiagnosis, Sources, TrustStore, in_repository,
};
#[cfg(test)]
use servo_agent_core::{ConfigDiagnosisSettings, ProviderDiagnosis, ResolvedModel};

use crate::args::Fail;
use crate::automation::service::Service;
use crate::memory;
use crate::storage::{Health, counted, size};
use crate::update::daily::Looked;

use super::report::{CheckResult, Status, check};

mod logout;

pub(crate) use logout::logout_check;

const PROBE_TIMEOUT: Duration = Duration::from_secs(3);
const PROBE_OUTPUT_LIMIT: usize = 8 * 1024;

/// `install`: the running binary is readable and names its version and target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct InstallFacts {
    pub version: String,
    pub version_line: String,
    pub target: String,
    pub executable: Option<PathBuf>,
    pub size_bytes: Option<u64>,
    /// What the last daily look for a newer version found. Nothing is asked for here.
    pub looked: Looked,
    pub problem: Option<String>,
}

pub(crate) fn current_install() -> InstallFacts {
    let version = crate::version::VERSION.to_owned();
    let version_line = crate::version::line();
    let target = crate::version::target().to_owned();
    let mut facts = InstallFacts {
        version,
        version_line,
        target,
        executable: None,
        size_bytes: None,
        looked: crate::sessions::home()
            .map(|home| Looked::read(&home))
            .unwrap_or_default(),
        problem: None,
    };
    let path = match std::env::current_exe() {
        Ok(path) => path,
        Err(error) => {
            facts.problem = Some(format!(
                "the executable path could not be resolved: {error}"
            ));
            return facts;
        }
    };
    facts.executable = Some(path.clone());
    let metadata = match std::fs::metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) => {
            facts.problem = Some(format!("the executable could not be inspected: {error}"));
            return facts;
        }
    };
    facts.size_bytes = Some(metadata.len());
    if !metadata.is_file() {
        facts.problem = Some("the executable path is not a regular file".to_owned());
        return facts;
    }
    if let Err(error) = File::open(&path) {
        facts.problem = Some(format!("the executable could not be read: {error}"));
    }
    facts
}

pub(crate) fn install_check(facts: &InstallFacts) -> CheckResult {
    let executable = facts
        .executable
        .as_ref()
        .map(|path| path.display().to_string());
    let newest = facts.looked.found().map(|version| version.to_string());
    let looked = facts
        .looked
        .tried()
        .map(|at| at.strftime("%Y-%m-%d %H:%M UTC").to_string());
    let last_look = match (&looked, &newest) {
        (None, _) => String::new(),
        (Some(at), Some(newest)) => {
            format!("; newest release seen: {newest}, on {at}")
        }
        (Some(at), None) => format!("; last look for a newer one: {at}"),
    };
    let data = json!({
        "version": facts.version,
        "target": facts.target,
        "executable": executable,
        "size_bytes": facts.size_bytes,
        "newest_version": newest,
        "newest_version_checked_at": facts.looked.tried().map(|at| at.to_string()),
        "error": facts.problem,
    });
    match &facts.problem {
        None => check(
            "install",
            Status::Pass,
            format!(
                "servo {} is readable at {}{last_look}",
                facts.version_line,
                executable.as_deref().unwrap_or("an unknown path")
            ),
            None,
            data,
        ),
        Some(problem) => check(
            "install",
            Status::Fail,
            format!("the servo executable could not be inspected: {problem}"),
            Some("check that the servo executable exists and is readable, or reinstall it"),
            data,
        ),
    }
}

fn key_value(key: &KeySource) -> Value {
    let (kind, name) = match key {
        KeySource::Env(name) => ("env", name),
        KeySource::Secret(name) => ("secret", name),
        KeySource::Unneeded => return json!({ "kind": "none" }),
    };
    json!({ "kind": kind, "name": name })
}

fn key_value_opt(key: Option<&KeySource>) -> Value {
    key.map_or(Value::Null, key_value)
}

fn effective_role_key(role: &RoleDiagnosis) -> KeySource {
    role.key
        .clone()
        .unwrap_or_else(|| KeySource::Secret(format!("provider/{}", role.provider)))
}

fn config_error_line(error: &ConfigError) -> String {
    match error.source() {
        Some(source) => format!("{source}: {}", error.problem()),
        None => error.problem().to_owned(),
    }
}

fn config_skip_line(gate: &ProjectTrustGate) -> String {
    let keys = match gate.keys() {
        [] => "all trust-gated settings".to_owned(),
        _ => gate.named_keys(),
    };
    format!(
        "project config at {} is untrusted; skipped: {keys}",
        gate.root().as_path().display()
    )
}

/// The settings under `experimental` that this build left out.
fn config_ignored_line(layer: &ConfigLayerDiagnosis) -> Option<String> {
    (!layer.ignored_keys.is_empty()).then(|| {
        format!(
            "{}: this version of Servo ignores {}",
            layer.path.display(),
            layer.ignored_keys.join(", ")
        )
    })
}

/// `config`: read every configuration layer and collect every problem.
pub(crate) fn config_check(diagnosis: &ConfigDiagnosis) -> CheckResult {
    let layers: Vec<Value> = diagnosis
        .layers
        .iter()
        .map(|layer| {
            let mut object = Map::new();
            object.insert("scope".to_owned(), Value::from(layer.scope.as_str()));
            object.insert(
                "path".to_owned(),
                Value::from(layer.path.display().to_string()),
            );
            let state = match &layer.state {
                ConfigLayerState::Missing => "missing",
                ConfigLayerState::Loaded => "loaded",
                ConfigLayerState::SkippedUntrusted => "skipped_untrusted",
                ConfigLayerState::Invalid { problem, hint } => {
                    object.insert("problem".to_owned(), Value::from(problem.as_str()));
                    object.insert("hint".to_owned(), Value::from(hint.as_str()));
                    "invalid"
                }
            };
            object.insert("state".to_owned(), Value::from(state));
            for (name, keys) in [
                ("skipped_keys", &layer.skipped_keys),
                ("ignored_keys", &layer.ignored_keys),
            ] {
                if !keys.is_empty() {
                    object.insert(name.to_owned(), Value::from(keys.clone()));
                }
            }
            Value::Object(object)
        })
        .collect();
    let errors: Vec<Value> = diagnosis
        .errors
        .iter()
        .map(|error| {
            json!({
                "source": error.source(),
                "problem": error.problem(),
                "hint": error.hint(),
            })
        })
        .collect();
    let skipped: Vec<Value> = diagnosis
        .skipped
        .iter()
        .map(|gate| {
            json!({
                "root": gate.root().as_path().display().to_string(),
                "keys": gate.keys(),
            })
        })
        .collect();
    let providers: Vec<Value> = diagnosis
        .settings
        .as_ref()
        .map(|settings| {
            settings
                .providers
                .iter()
                .map(|provider| {
                    json!({
                        "name": provider.name,
                        "api": provider.api,
                        "key": key_value_opt(provider.key.as_ref()),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let roles: Vec<Value> = diagnosis
        .roles
        .iter()
        .map(|role| {
            json!({
                "role": role.role,
                "provider": role.provider,
                "model": role.model,
                "key": key_value(&effective_role_key(role)),
            })
        })
        .collect();

    let mut details = Vec::new();
    details.extend(diagnosis.errors.iter().map(config_error_line));
    details.extend(diagnosis.skipped.iter().map(config_skip_line));
    details.extend(diagnosis.layers.iter().filter_map(config_ignored_line));

    let first_error = diagnosis.errors.first();
    let first_gate = diagnosis.skipped.first();
    let (status, summary, hint) = if let Some(error) = first_error {
        let first = config_error_line(error);
        let summary = match diagnosis.errors.len() {
            1 => format!("configuration error: {first}"),
            count => format!("{count} configuration errors: {first}"),
        };
        (Status::Fail, summary, Some(error.hint().to_owned()))
    } else if let Some(gate) = first_gate {
        let keys: usize = diagnosis.skipped.iter().map(|gate| gate.keys().len()).sum();
        let summary = if keys == 0 {
            "project configuration was skipped because the project is untrusted".to_owned()
        } else {
            format!("untrusted project config skipped ({keys} trust-gated keys held back)")
        };
        (
            Status::Warn,
            summary,
            Some(format!(
                "run servo trust grant in {} to trust its project config",
                gate.root().as_path().display()
            )),
        )
    } else {
        let summary = match &diagnosis.model {
            Some(model) => format!(
                "configuration loaded; model {}/{}",
                model.provider, model.id
            ),
            None => "configuration loaded".to_owned(),
        };
        (Status::Pass, summary, None)
    };

    let mut data = Map::new();
    data.insert("layers".to_owned(), Value::Array(layers));
    data.insert("errors".to_owned(), Value::Array(errors));
    data.insert("skipped".to_owned(), Value::Array(skipped));
    data.insert("providers".to_owned(), Value::Array(providers));
    data.insert("roles".to_owned(), Value::Array(roles));
    data.insert(
        "settings_loaded".to_owned(),
        Value::Bool(diagnosis.settings.is_some()),
    );
    data.insert(
        "sandbox_mode".to_owned(),
        diagnosis.settings.as_ref().map_or(Value::Null, |settings| {
            Value::from(settings.sandbox_mode.clone())
        }),
    );
    if !details.is_empty() {
        data.insert(
            "details".to_owned(),
            Value::Array(details.into_iter().map(Value::from).collect()),
        );
    }
    check(
        "config",
        status,
        summary,
        hint.as_deref(),
        Value::Object(data),
    )
}

fn plugin_issue_value(error: &PluginError) -> Value {
    json!({
        "problem": error.problem(),
        "hint": error.hint(),
    })
}

/// `plugins`: validate every built-in plugin and collect every problem.
pub(crate) fn plugins_check(diagnosis: Option<&PluginDiagnosis>) -> CheckResult {
    let Some(diagnosis) = diagnosis else {
        return check(
            "plugins",
            Status::Skip,
            "plugin diagnosis was skipped because configuration could not be loaded",
            None,
            json!({ "reason": "config unavailable" }),
        );
    };

    let entries: Vec<Value> = diagnosis
        .plugins
        .iter()
        .map(|entry| {
            json!({
                "id": entry.id,
                "version": entry.version,
                "enabled": entry.enabled,
                "issues": entry.issues.iter().map(plugin_issue_value).collect::<Vec<_>>(),
            })
        })
        .collect();
    let errors: Vec<Value> = diagnosis.errors.iter().map(plugin_issue_value).collect();
    let warnings: Vec<Value> = diagnosis
        .warnings
        .iter()
        .map(|warning| Value::from(warning.message.clone()))
        .collect();

    let issue_count: usize = diagnosis
        .plugins
        .iter()
        .map(|entry| entry.issues.len())
        .sum();
    let failure_count = diagnosis.errors.len() + issue_count;
    let first_failure = diagnosis
        .errors
        .first()
        .map(|error| (error.problem().to_owned(), error.hint().to_owned()))
        .or_else(|| {
            diagnosis.plugins.iter().find_map(|entry| {
                entry.issues.first().map(|issue| {
                    (
                        format!("{}: {}", entry.id, issue.problem()),
                        issue.hint().to_owned(),
                    )
                })
            })
        });

    let mut details = Vec::new();
    details.extend(
        diagnosis
            .errors
            .iter()
            .map(|error| error.problem().to_owned()),
    );
    for entry in &diagnosis.plugins {
        details.extend(
            entry
                .issues
                .iter()
                .map(|issue| format!("{}: {}", entry.id, issue.problem())),
        );
    }
    details.extend(
        diagnosis
            .warnings
            .iter()
            .map(|warning| format!("warning: {}", warning.message)),
    );

    let enabled = diagnosis
        .plugins
        .iter()
        .filter(|entry| entry.enabled)
        .count();
    let disabled = diagnosis.plugins.len() - enabled;
    let (status, summary, hint) = if failure_count > 0 {
        let (first, hint) = first_failure.unwrap_or_else(|| {
            (
                "a plugin could not be validated".to_owned(),
                "review the plugin diagnostics".to_owned(),
            )
        });
        let summary = match failure_count {
            1 => format!("plugin problem: {first}"),
            count => format!("{count} plugin problems: {first}"),
        };
        (Status::Fail, summary, Some(hint))
    } else if !diagnosis.warnings.is_empty() {
        let summary = match diagnosis.warnings.len() {
            1 => format!("plugin warning: {}", diagnosis.warnings[0].message),
            count => format!("{count} plugin warnings: {}", diagnosis.warnings[0].message),
        };
        (
            Status::Warn,
            summary,
            Some("review the plugin warnings and settings".to_owned()),
        )
    } else {
        let summary = if disabled == 0 {
            format!("{enabled} plugins enabled")
        } else {
            format!("{enabled} plugins enabled; {disabled} disabled")
        };
        (Status::Pass, summary, None)
    };

    let mut data = Map::new();
    data.insert("plugins".to_owned(), Value::Array(entries));
    data.insert("errors".to_owned(), Value::Array(errors));
    data.insert("warnings".to_owned(), Value::Array(warnings));
    data.insert(
        "secret_store_id".to_owned(),
        diagnosis
            .secret_store_id
            .as_deref()
            .map_or(Value::Null, Value::from),
    );
    if !details.is_empty() {
        data.insert(
            "details".to_owned(),
            Value::Array(details.into_iter().map(Value::from).collect()),
        );
    }
    check(
        "plugins",
        status,
        summary,
        hint.as_deref(),
        Value::Object(data),
    )
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum KeyId {
    Env(String),
    Secret(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct KeyCheck {
    kind: &'static str,
    name: String,
    status: Status,
    detail: String,
    hint: Option<String>,
}

impl KeyCheck {
    fn value(&self) -> Value {
        json!({
            "kind": self.kind,
            "name": self.name,
            "status": self.status.as_str(),
            "detail": self.detail,
        })
    }
}

/// `credentials`: check env-backed keys are present and secret-backed keys have
/// a store, without ever reading an environment value or a stored secret.
pub(crate) fn credentials_check(
    config: &ConfigDiagnosis,
    plugin_diagnosis: Option<&PluginDiagnosis>,
    env: &BTreeMap<String, String>,
) -> CheckResult {
    let Some(settings) = config.settings.as_ref() else {
        return check(
            "credentials",
            Status::Skip,
            "credential checks were skipped because configuration could not be loaded",
            None,
            json!({ "reason": "config unavailable" }),
        );
    };
    if settings.providers.is_empty() && config.roles.is_empty() {
        return check(
            "credentials",
            Status::Skip,
            "no providers or model roles are configured",
            None,
            json!({
                "providers": [],
                "roles": [],
                "key_checks": [],
                "secret_store": secret_store_value(plugin_diagnosis),
            }),
        );
    }

    let secret_plugin_enabled = plugin_diagnosis
        .and_then(|diagnosis| diagnosis.plugins.iter().find(|entry| entry.id == "secrets"))
        .is_some_and(|entry| entry.enabled);
    let store_id = plugin_diagnosis.and_then(|diagnosis| diagnosis.secret_store_id.clone());
    let store_available = store_id.is_some();

    let providers: Vec<Value> = settings
        .providers
        .iter()
        .map(|provider| {
            json!({
                "name": provider.name,
                "api": provider.api,
                "key": key_value_opt(provider.key.as_ref()),
            })
        })
        .collect();
    let roles: Vec<Value> = config
        .roles
        .iter()
        .map(|role| {
            json!({
                "role": role.role,
                "provider": role.provider,
                "model": role.model,
                "key": key_value(&effective_role_key(role)),
            })
        })
        .collect();

    let mut seen = BTreeSet::new();
    let mut checks = Vec::new();
    for role in &config.roles {
        let key = effective_role_key(role);
        let (id, kind, name) = match &key {
            KeySource::Unneeded => continue,
            KeySource::Env(name) => (KeyId::Env(name.clone()), "env", name.clone()),
            KeySource::Secret(name) => (KeyId::Secret(name.clone()), "secret", name.clone()),
        };
        if !seen.insert(id) {
            continue;
        }
        let check = match kind {
            "env" => {
                let present = env.get(&name).is_some_and(|value| !value.is_empty());
                if present {
                    KeyCheck {
                        kind,
                        detail: format!("environment variable {name} is set"),
                        name,
                        status: Status::Pass,
                        hint: None,
                    }
                } else {
                    KeyCheck {
                        kind,
                        detail: format!("environment variable {name} is missing or empty"),
                        name,
                        status: Status::Fail,
                        hint: Some(
                            "set the environment variable to the provider's API key, or configure an alternative key source"
                                .to_owned(),
                        ),
                    }
                }
            }
            _ => {
                if store_available {
                    let store = store_id.as_deref().unwrap_or("the secret store");
                    KeyCheck {
                        kind,
                        detail: format!(
                            "secret {name} in {store} was not verified because doctor does not read the secret store"
                        ),
                        name,
                        status: Status::Warn,
                        hint: Some(
                            "use servo secret ls to check the stored secret, or configure an environment key source"
                                .to_owned(),
                        ),
                    }
                } else {
                    let why = if plugin_diagnosis.is_none() {
                        "plugin diagnosis is unavailable"
                    } else if !secret_plugin_enabled {
                        "the secrets plugin is disabled or not present"
                    } else {
                        "no secret store is registered"
                    };
                    KeyCheck {
                        kind,
                        detail: format!("secret {name} cannot be read: {why}"),
                        name,
                        status: Status::Fail,
                        hint: Some(
                            "enable the secrets plugin and check its configuration, or configure an environment key source for this provider"
                                .to_owned(),
                        ),
                    }
                }
            }
        };
        checks.push(check);
    }

    let failed: Vec<&KeyCheck> = checks
        .iter()
        .filter(|check| check.status == Status::Fail)
        .collect();
    let warned: Vec<&KeyCheck> = checks
        .iter()
        .filter(|check| check.status == Status::Warn)
        .collect();
    let passed: Vec<&KeyCheck> = checks
        .iter()
        .filter(|check| check.status == Status::Pass)
        .collect();
    let details: Vec<String> = failed
        .iter()
        .chain(warned.iter())
        .map(|check| check.detail.clone())
        .collect();

    let (status, summary, hint) = if let Some(first) = failed.first() {
        let summary = match failed.len() {
            1 => format!("credential problem: {}", first.detail),
            count => format!("{count} credential problems: {}", first.detail),
        };
        (Status::Fail, summary, first.hint.clone())
    } else if let Some(first) = warned.first() {
        let summary = match warned.len() {
            1 => format!("unverified secret-backed credential: {}", first.detail),
            count => format!(
                "{count} unverified secret-backed credentials: {}",
                first.detail
            ),
        };
        (
            Status::Warn,
            summary,
            first
                .hint
                .clone()
                .or_else(|| Some("use servo secret ls to check the stored secret".to_owned())),
        )
    } else if checks.is_empty() {
        let summary = if config.roles.is_empty() {
            "no model roles resolved; no credentials required"
        } else {
            "the models in use need no key from Servo"
        };
        (Status::Pass, summary.to_owned(), None)
    } else {
        let summary = match passed.len() {
            1 => "the environment credential is set".to_owned(),
            count => format!("all {count} environment credentials are set"),
        };
        (Status::Pass, summary, None)
    };

    let mut data = Map::new();
    data.insert("providers".to_owned(), Value::Array(providers));
    data.insert("roles".to_owned(), Value::Array(roles));
    data.insert(
        "key_checks".to_owned(),
        Value::Array(checks.iter().map(KeyCheck::value).collect()),
    );
    data.insert(
        "secret_store".to_owned(),
        secret_store_value_with(plugin_diagnosis, secret_plugin_enabled, store_id.as_deref()),
    );
    if !details.is_empty() {
        data.insert(
            "details".to_owned(),
            Value::Array(details.into_iter().map(Value::from).collect()),
        );
    }
    check(
        "credentials",
        status,
        summary,
        hint.as_deref(),
        Value::Object(data),
    )
}

fn secret_store_value(plugin_diagnosis: Option<&PluginDiagnosis>) -> Value {
    let enabled = plugin_diagnosis
        .and_then(|diagnosis| diagnosis.plugins.iter().find(|entry| entry.id == "secrets"))
        .is_some_and(|entry| entry.enabled);
    let id = plugin_diagnosis.and_then(|diagnosis| diagnosis.secret_store_id.as_deref());
    secret_store_value_with(plugin_diagnosis, enabled, id)
}

fn secret_store_value_with(
    plugin_diagnosis: Option<&PluginDiagnosis>,
    plugin_enabled: bool,
    store_id: Option<&str>,
) -> Value {
    json!({
        "plugin_enabled": plugin_enabled,
        "available": store_id.is_some(),
        "id": store_id,
        "diagnosed": plugin_diagnosis.is_some(),
    })
}

/// `trust`: report whether the current repository is trusted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TrustProbe {
    Outside,
    Resolved {
        root: PathBuf,
        store: PathBuf,
        trusted: bool,
    },
    Failed {
        root: Option<PathBuf>,
        store: Option<PathBuf>,
        problem: String,
        hint: String,
    },
}

pub(crate) fn trust_probe(sources: &Sources) -> TrustProbe {
    if sources.in_chats() || !in_repository(&sources.cwd) {
        return TrustProbe::Outside;
    }
    let store = TrustStore::for_env(&sources.env).map(|store| store.path().to_path_buf());
    let (error, store) = match (sources.review(), store) {
        (Ok(review), Ok(store)) => {
            return TrustProbe::Resolved {
                root: review.content().root().as_path().to_path_buf(),
                store,
                trusted: review.is_trusted(),
            };
        }
        (Err(error), store) => (error, store.ok()),
        (Ok(_), Err(error)) => (error, None),
    };
    // A project that could not be read was never looked up, so no store is named for it.
    let root = error.project().map(|root| root.as_path().to_path_buf());
    TrustProbe::Failed {
        store: store.filter(|_| root.is_some()),
        root,
        problem: error.problem().to_owned(),
        hint: error.hint().to_owned(),
    }
}

pub(crate) fn trust_check(probe: TrustProbe) -> CheckResult {
    match probe {
        TrustProbe::Outside => check(
            "trust",
            Status::Skip,
            "not inside a Git repository; no project trust applies",
            None,
            json!({ "root": null, "store": null, "trusted": null }),
        ),
        TrustProbe::Resolved {
            root,
            store,
            trusted,
        } => {
            let root_text = root.display().to_string();
            let store_text = store.display().to_string();
            let data = json!({
                "root": root_text,
                "store": store_text,
                "trusted": trusted,
            });
            if trusted {
                check(
                    "trust",
                    Status::Pass,
                    format!("project at {root_text} is trusted"),
                    None,
                    data,
                )
            } else {
                check(
                    "trust",
                    Status::Warn,
                    format!("project at {root_text} is not trusted"),
                    Some(&format!(
                        "run servo trust grant in {root_text} to trust this project"
                    )),
                    data,
                )
            }
        }
        TrustProbe::Failed {
            root,
            store,
            problem,
            hint,
        } => check(
            "trust",
            Status::Fail,
            format!("trust could not be checked: {problem}"),
            Some(&hint),
            json!({
                "root": root.map(|path| path.display().to_string()),
                "store": store.map(|path| path.display().to_string()),
                "trusted": null,
                "error": problem,
            }),
        ),
    }
}

/// `terminal`: read-only facts about the attached streams and color support.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TerminalFacts {
    pub stdin_tty: bool,
    pub stdout_tty: bool,
    pub stderr_tty: bool,
    pub no_color: bool,
    pub dumb_term: bool,
    pub truecolor: bool,
    pub size: Option<(u16, u16)>,
}

/// What decides whether a command may run, and whether the file entries hold for
/// more than the words of one.
pub(crate) fn permissions_check(diagnosis: &ConfigDiagnosis) -> CheckResult {
    let Some(settings) = &diagnosis.settings else {
        return check(
            "permissions",
            Status::Skip,
            "the configuration could not be read",
            None,
            json!({}),
        );
    };
    let permissions = &settings.permissions;
    let (commands, files) = (permissions.commands.len(), permissions.files.len());
    let enforced = settings.sandbox_mode != DEFAULT_SANDBOX_MODE;
    let entries = |count: usize, kind: &str| {
        format!(
            "{count} {kind} {}",
            if count == 1 { "entry" } else { "entries" }
        )
    };
    let auto = permissions.mode == servo_agent_sdk::PermissionMode::Auto;
    let mode = match (&settings.reviewer, permissions.mode_is_default()) {
        // What a session comes to when nobody set the mode and nothing can review.
        (None, true) if auto => servo_agent_sdk::PermissionMode::Manual,
        _ => permissions.mode,
    }
    .as_str();
    let mut summary = if commands + files == 0 {
        format!("mode {mode}, no entries")
    } else {
        format!(
            "mode {mode}, {}, {}",
            entries(commands, "command"),
            entries(files, "file")
        )
    };
    let reviewer = settings.reviewer.as_ref().filter(|_| auto);
    if let Some(reviewer) = reviewer {
        let model = &reviewer.model;
        summary.push_str(&format!(", reviewed by {}/{}", model.provider, model.id));
        // A choice of Servo's own names no setting to look at.
        if reviewer.chosen_by != CHOSEN_BY_SERVO {
            summary.push_str(&format!(" from {}", reviewer.chosen_by));
        }
    }
    let words_only = files > 0 && !enforced;
    if words_only {
        summary.push_str(" checked in commands only, because no sandbox is on");
    }
    let ports = |ports: &[u16]| {
        if ports.is_empty() {
            "none".to_owned()
        } else {
            ports
                .iter()
                .map(u16::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        }
    };
    let listen = ports(&settings.sandbox_network.listen);
    let connect = ports(&settings.sandbox_network.connect);
    if !settings.sandbox_network.listen.is_empty() || !settings.sandbox_network.connect.is_empty() {
        summary.push_str(&format!(
            ", local ports: jobs may listen on {listen}; commands may connect to {connect}"
        ));
    }
    check(
        "permissions",
        if words_only {
            Status::Warn
        } else {
            Status::Pass
        },
        &summary,
        words_only.then_some(
            "a script can still reach the files; set sandbox.mode to a sandbox this system has",
        ),
        json!({
            "mode": mode,
            "command_entries": commands,
            "file_entries": files,
            "files_enforced": files > 0 && enforced,
            "listen": settings.sandbox_network.listen.clone(),
            "connect": settings.sandbox_network.connect.clone(),
            "reviewer": reviewer.map(|reviewer| json!({
                "model": format!("{}/{}", reviewer.model.provider, reviewer.model.id),
                "chosen_by": reviewer.chosen_by,
            })),
        }),
    )
}

/// Whether anything holds what a command can change.
pub(crate) fn sandbox_check(diagnosis: &ConfigDiagnosis) -> CheckResult {
    let Some(settings) = &diagnosis.settings else {
        return check(
            "sandbox",
            Status::Skip,
            "the configuration could not be read",
            None,
            json!({}),
        );
    };
    let mode = settings.sandbox_mode.as_str();
    let is_default = settings.sandbox_mode_is_default;
    let missing = missing_sandbox(mode, is_default);
    let (status, summary) = match &missing {
        // Every command fails, or Servo does not start.
        Some((why, _)) if mode != DEFAULT_SANDBOX_MODE => (Status::Fail, format!("{mode}: {why}")),
        Some((why, _)) => (
            Status::Warn,
            format!("none: {why}, so commands can change any of your files"),
        ),
        None if mode == DEFAULT_SANDBOX_MODE => (
            Status::Pass,
            "none, so commands can change any of your files".to_owned(),
        ),
        None => (Status::Pass, format!("{mode} holds the commands")),
    };
    check(
        "sandbox",
        status,
        summary,
        missing.as_ref().map(|(_, fix)| fix.as_str()),
        json!({
            "mode": mode,
            "mode_is_default": is_default,
            "problem": missing.as_ref().map(|(why, _)| why),
        }),
    )
}

/// Why the sandbox that `mode` names, or that would be the default, cannot run, and the fix.
#[cfg(target_os = "linux")]
fn missing_sandbox(mode: &str, is_default: bool) -> Option<(String, String)> {
    let wanted = mode == servo_agent_core::LINUX_SANDBOX_MODE || is_default;
    let missing = wanted.then(servo_agent_plugin_sandbox::missing).flatten()?;
    Some((missing.why, missing.fix))
}

#[cfg(not(target_os = "linux"))]
fn missing_sandbox(_mode: &str, _is_default: bool) -> Option<(String, String)> {
    None
}

pub(crate) fn capture_terminal(env: &BTreeMap<String, String>) -> TerminalFacts {
    let stdin_tty = std::io::stdin().is_terminal();
    let stdout_tty = std::io::stdout().is_terminal();
    let stderr_tty = std::io::stderr().is_terminal();
    let no_color = env.get("NO_COLOR").is_some_and(|value| !value.is_empty());
    let dumb_term = env.get("TERM").is_some_and(|value| value == "dumb");
    let truecolor = env.get("COLORTERM").is_some_and(|value| {
        value.eq_ignore_ascii_case("truecolor") || value.eq_ignore_ascii_case("24bit")
    });
    let size = if stdout_tty { terminal_size() } else { None };
    TerminalFacts {
        stdin_tty,
        stdout_tty,
        stderr_tty,
        no_color,
        dumb_term,
        truecolor,
        size,
    }
}

#[cfg(feature = "tui")]
pub(crate) fn terminal_size() -> Option<(u16, u16)> {
    crossterm::terminal::size()
        .ok()
        .filter(|(columns, rows)| *columns > 0 && *rows > 0)
}

#[cfg(not(feature = "tui"))]
pub(crate) fn terminal_size() -> Option<(u16, u16)> {
    None
}

pub(crate) fn terminal_check(facts: &TerminalFacts) -> CheckResult {
    let tty_word = |is_tty: bool| if is_tty { "tty" } else { "pipe" };
    let color = if facts.no_color {
        "off (NO_COLOR)"
    } else if facts.dumb_term {
        "off (TERM=dumb)"
    } else if !facts.stdout_tty {
        "off"
    } else {
        "on"
    };
    let truecolor = if facts.truecolor {
        "truecolor"
    } else {
        "no truecolor"
    };
    let size = facts
        .size
        .map(|(columns, rows)| format!("{columns}x{rows}"))
        .unwrap_or_else(|| "size unavailable".to_owned());
    let summary = format!(
        "stdin {}, stdout {} (color {color}), stderr {}; {truecolor}; {size}",
        tty_word(facts.stdin_tty),
        tty_word(facts.stdout_tty),
        tty_word(facts.stderr_tty),
    );
    let data = json!({
        "streams": {
            "stdin_tty": facts.stdin_tty,
            "stdout_tty": facts.stdout_tty,
            "stderr_tty": facts.stderr_tty,
        },
        "color": {
            "no_color": facts.no_color,
            "term_dumb": facts.dumb_term,
            "stdout_eligible": !facts.no_color && !facts.dumb_term && facts.stdout_tty,
        },
        "truecolor": facts.truecolor,
        "size": facts.size.map(|(columns, rows)| json!({
            "columns": columns,
            "rows": rows,
        })),
    });
    check("terminal", Status::Pass, summary, None, data)
}

/// What a program that a check runs came to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ProbeOutcome {
    Output {
        success: bool,
        stdout: String,
        stderr: String,
    },
    TimedOut,
    Unavailable(String),
}

/// `git`: the installed Git version and the repository root, when inside one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GitProbe {
    pub version: ProbeOutcome,
    pub toplevel: ProbeOutcome,
}

pub(crate) fn git_probe(cwd: &Path) -> GitProbe {
    GitProbe {
        version: run_git(cwd, &["--version"]),
        toplevel: run_git(cwd, &["rev-parse", "--show-toplevel"]),
    }
}

fn run_git(cwd: &Path, args: &[&str]) -> ProbeOutcome {
    let mut command = Command::new("git");
    command
        .args(args)
        .current_dir(cwd)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_PAGER", "cat")
        .env("PAGER", "cat")
        .env("LC_ALL", "C")
        .env("LANG", "C");
    run_bounded(command)
}

/// Run a program that may not hold up the report.
pub(crate) fn run_bounded(mut command: Command) -> ProbeOutcome {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => return ProbeOutcome::Unavailable(error.to_string()),
    };
    let stdout = child
        .stdout
        .take()
        .map(|pipe| thread::spawn(move || read_limited(pipe)));
    let stderr = child
        .stderr
        .take()
        .map(|pipe| thread::spawn(move || read_limited(pipe)));
    let deadline = Instant::now() + PROBE_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                thread::sleep(Duration::from_millis(10));
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                join_reader(stdout);
                join_reader(stderr);
                return ProbeOutcome::Unavailable(format!("waiting for it failed: {error}"));
            }
        }
    };
    let stdout = join_reader(stdout);
    let stderr = join_reader(stderr);
    match status {
        Some(status) => ProbeOutcome::Output {
            success: status.success(),
            stdout: String::from_utf8_lossy(&stdout).into_owned(),
            stderr: String::from_utf8_lossy(&stderr).into_owned(),
        },
        None => ProbeOutcome::TimedOut,
    }
}

fn join_reader(handle: Option<thread::JoinHandle<Vec<u8>>>) -> Vec<u8> {
    handle
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default()
}

fn read_limited(mut reader: impl Read) -> Vec<u8> {
    let mut kept = Vec::new();
    let mut chunk = [0_u8; 1024];
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => {
                if kept.len() < PROBE_OUTPUT_LIMIT {
                    let take = (PROBE_OUTPUT_LIMIT - kept.len()).min(read);
                    kept.extend_from_slice(&chunk[..take]);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    kept
}

fn first_line(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_owned)
}

fn git_version(text: &str) -> String {
    let trimmed = text.trim();
    let stripped = trimmed
        .strip_prefix("git version ")
        .unwrap_or(trimmed)
        .trim();
    if stripped.is_empty() {
        trimmed.to_owned()
    } else {
        stripped.to_owned()
    }
}

fn concise_git_output(stdout: &str, stderr: &str) -> String {
    let preferred = if stderr.trim().is_empty() {
        stdout
    } else {
        stderr
    };
    first_line(preferred).unwrap_or_else(|| "git exited unsuccessfully".to_owned())
}

pub(crate) fn git_check(probe: &GitProbe, repository_root: Option<&Path>) -> CheckResult {
    let marker_inside = repository_root.is_some();
    let version = match &probe.version {
        ProbeOutcome::Output {
            success: true,
            stdout,
            ..
        } => match first_line(stdout) {
            Some(line) => Ok(git_version(&line)),
            None => Err("git --version printed no version".to_owned()),
        },
        ProbeOutcome::Output {
            success: false,
            stdout,
            stderr,
        } => Err(format!(
            "git --version failed: {}",
            concise_git_output(stdout, stderr)
        )),
        ProbeOutcome::TimedOut => Err("git --version timed out".to_owned()),
        ProbeOutcome::Unavailable(error) => Err(format!("git could not be run: {error}")),
    };
    let version = match version {
        Ok(version) => version,
        Err(error) => {
            let data = json!({
                "version": null,
                "inside_repository": marker_inside,
                "repository_root": null,
                "error": error,
            });
            return if marker_inside {
                check(
                    "git",
                    Status::Fail,
                    format!("Git could not be checked inside a repository: {error}"),
                    Some("make sure Git is installed, on PATH, and able to read the repository"),
                    data,
                )
            } else {
                check(
                    "git",
                    Status::Warn,
                    format!("Git could not be checked: {error}"),
                    Some("install Git and make sure git is on PATH"),
                    data,
                )
            };
        }
    };

    match &probe.toplevel {
        ProbeOutcome::Output {
            success: true,
            stdout,
            ..
        } => match first_line(stdout) {
            Some(root) => check(
                "git",
                Status::Pass,
                format!("Git {version}; repository at {root}"),
                None,
                json!({
                    "version": version,
                    "inside_repository": true,
                    "repository_root": root,
                    "error": null,
                }),
            ),
            None => repository_error(
                &version,
                true,
                "git rev-parse --show-toplevel printed no repository root".to_owned(),
            ),
        },
        ProbeOutcome::Output {
            success: false,
            stdout,
            stderr,
        } => {
            if marker_inside {
                repository_error(
                    &version,
                    true,
                    format!(
                        "git rev-parse --show-toplevel failed: {}",
                        concise_git_output(stdout, stderr)
                    ),
                )
            } else {
                check(
                    "git",
                    Status::Pass,
                    format!("Git {version}; not inside a Git repository"),
                    None,
                    json!({
                        "version": version,
                        "inside_repository": false,
                        "repository_root": null,
                        "error": null,
                    }),
                )
            }
        }
        ProbeOutcome::TimedOut => repository_error(
            &version,
            marker_inside,
            "git rev-parse --show-toplevel timed out".to_owned(),
        ),
        ProbeOutcome::Unavailable(error) => repository_error(
            &version,
            marker_inside,
            format!("git could not be run: {error}"),
        ),
    }
}

fn repository_error(version: &str, inside: bool, error: String) -> CheckResult {
    let data = json!({
        "version": version,
        "inside_repository": inside,
        "repository_root": null,
        "error": error,
    });
    if inside {
        check(
            "git",
            Status::Fail,
            format!("Git {version}; repository check failed: {error}"),
            Some("check the repository's .git directory and permissions"),
            data,
        )
    } else {
        check(
            "git",
            Status::Warn,
            format!("Git {version}; repository check failed: {error}"),
            Some("run git status in this directory to check the repository"),
            data,
        )
    }
}

/// The free space below which a disk is called nearly full.
const LITTLE_SPACE: u64 = 1 << 30;

/// `storage`: what stored sessions take, against their limit and the disk.
pub(crate) fn storage_check(probe: Option<Result<Health, Fail>>) -> CheckResult {
    let health = match probe {
        Some(Ok(health)) => health,
        None => {
            return check(
                "storage",
                Status::Skip,
                "stored sessions were not measured because the config could not be loaded",
                None,
                json!({}),
            );
        }
        Some(Err(fail)) => {
            return check(
                "storage",
                Status::Warn,
                format!("stored sessions could not be measured: {}", fail.message()),
                None,
                json!({ "error": fail.to_string() }),
            );
        }
    };
    let data = json!({
        "total_bytes": health.total,
        "limit_bytes": health.limit,
        "free_bytes": health.free,
        "least_bytes": health.least,
        "running_sessions": health.memory.running,
        "running_memory_bytes": health.memory.bytes,
    });
    let limit = health.limit.map_or_else(
        || "with no limit".to_owned(),
        |limit| format!("of {}", size(limit)),
    );
    let free = health.free.map_or_else(String::new, |free| {
        format!("; {} free on the disk", size(free))
    });
    let memory = match health.memory {
        memory::Sessions {
            running: running @ 1..,
            bytes: Some(bytes),
        } => format!(
            "; {} running, using {} of memory",
            counted(running, "session"),
            size(bytes)
        ),
        _ => String::new(),
    };
    let line = format!("stored sessions take {} {limit}{free}", size(health.total));
    if let Some((name, kinds)) = &health.unknown {
        return check(
            "storage",
            Status::Warn,
            format!("{line}; session.storage.trim lists {name:?}, which is nothing that can go"),
            Some(kinds),
            data,
        );
    }
    if health.limit.is_some_and(|limit| health.least > limit) {
        return check(
            "storage",
            Status::Warn,
            format!(
                "{line}; the limit cannot be met, since {} of it may not be removed",
                size(health.least)
            ),
            Some("raise session.storage.limit, or run servo storage to see what takes the space"),
            data,
        );
    }
    if health.free.is_some_and(|free| free < LITTLE_SPACE) {
        return check(
            "storage",
            Status::Warn,
            format!("{line}, which is little"),
            Some("free some disk space; servo storage trim removes old files of sessions"),
            data,
        );
    }
    check("storage", Status::Pass, line + &memory, None, data)
}

/// The background service of the automations, when there is or should be one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AutomationsProbe {
    /// Whether an automation is on, or why that is not known.
    pub(crate) on: Result<bool, String>,
    /// The `servo` that the installed service starts, and whether it is still there.
    pub(crate) program: Option<(PathBuf, bool)>,
    /// Whether the service runs, when the system says it.
    pub(crate) runs: Option<bool>,
}

pub(crate) fn automations_probe() -> Option<AutomationsProbe> {
    let service = Service::of_this_home().ok()?;
    let program = service.installed().map(|program| {
        let there = program.is_file();
        (program, there)
    });
    Some(AutomationsProbe {
        on: crate::automation::any_on(),
        runs: program.is_some().then(|| service.runs()).flatten(),
        program,
    })
}

/// `automations`: whether the service that starts them runs. There is nothing to say while
/// none is on and no service is installed.
pub(crate) fn automations_check(probe: Option<AutomationsProbe>) -> Option<CheckResult> {
    let AutomationsProbe { on, program, runs } = probe?;
    if on == Ok(false) && program.is_none() {
        return None;
    }
    let data = json!({
        "any_on": on.as_ref().ok(),
        "program": program.as_ref().map(|(program, _)| program.display().to_string()),
        "program_exists": program.as_ref().map(|(_, there)| there),
        "running": runs,
    });
    let again = "turn one of your automations off and on again, which installs the service anew";
    let (status, line, hint) = match (on, program) {
        (Err(why), _) => (Status::Warn, why, Some("servo automation ls says more")),
        (_, Some((program, false))) => (
            Status::Warn,
            format!(
                "the service of your automations starts {}, which is gone, so none of them runs",
                program.display()
            ),
            Some(again),
        ),
        (Ok(true), None) => (
            Status::Warn,
            "an automation is on, and the service that starts it is not installed".to_owned(),
            Some(again),
        ),
        (Ok(true), _) if runs == Some(false) => (
            Status::Warn,
            "an automation is on, and the service that starts it does not run".to_owned(),
            Some(again),
        ),
        (Ok(true), _) if runs.is_none() => (
            Status::Warn,
            "it is not known whether the service that starts your automations runs".to_owned(),
            None,
        ),
        _ => (
            Status::Pass,
            "the service that starts your automations is installed".to_owned(),
            None,
        ),
    };
    Some(check("automations", status, line, hint, data))
}

/// `log`: the active log file's path, size, and next rotation, without creating
/// the file, its directory, or initializing the logger.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LogProbe {
    UnresolvedHome,
    InvalidHome {
        home: PathBuf,
        reason: String,
    },
    Ready {
        path: PathBuf,
        size_bytes: u64,
        next_rotation_at: String,
    },
}

pub(crate) fn log_probe(sources: &Sources) -> LogProbe {
    let Some(home) = sources.servo_home() else {
        return LogProbe::UnresolvedHome;
    };
    let absolute = match crate::sessions::absolute_home(&home) {
        Ok(path) => path,
        Err(error) => {
            return LogProbe::InvalidHome {
                home,
                reason: error.to_string(),
            };
        }
    };
    let status = LocalLog::at(&absolute).status();
    LogProbe::Ready {
        path: status.path,
        size_bytes: status.size_bytes,
        next_rotation_at: status.next_rotation_at,
    }
}

pub(crate) fn log_check(probe: LogProbe) -> CheckResult {
    match probe {
        LogProbe::UnresolvedHome => check(
            "log",
            Status::Fail,
            "the Servo home could not be resolved",
            Some("set SERVO_HOME or HOME so the log location is known"),
            json!({
                "log_path": null,
                "size_bytes": null,
                "next_rotation_at": null,
                "error": "neither SERVO_HOME nor HOME is set",
            }),
        ),
        LogProbe::InvalidHome { home, reason } => {
            let home_text = home.display().to_string();
            check(
                "log",
                Status::Fail,
                format!("the Servo home {home_text} could not be resolved: {reason}"),
                Some("set SERVO_HOME or HOME to a valid directory path"),
                json!({
                    "log_path": null,
                    "size_bytes": null,
                    "next_rotation_at": null,
                    "home": home_text,
                    "error": reason,
                }),
            )
        }
        LogProbe::Ready {
            path,
            size_bytes,
            next_rotation_at,
        } => {
            let path_text = path.display().to_string();
            check(
                "log",
                Status::Pass,
                format!(
                    "active log {path_text} is {size_bytes} bytes; next rotation at {next_rotation_at}"
                ),
                None,
                json!({
                    "log_path": path_text,
                    "size_bytes": size_bytes,
                    "next_rotation_at": next_rotation_at,
                }),
            )
        }
    }
}

#[cfg(test)]
mod tests;
