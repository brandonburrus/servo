//! Read-only configuration diagnosis that collects every problem instead of
//! stopping at the first one.
//!
//! The runtime loaders remain fail-fast. This module reads each candidate source
//! on its own, preserves trust-gate decisions, and reports non-secret provider
//! key-source descriptors so `servo doctor` never has to resolve a credential.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use servo_agent_sdk::ConfigScope;

use super::files::{self, Origins};
use super::model::ResolvedModel;
use super::{
    ConfigError, KeySource, OVERRIDE_SOURCE, PermissionsConfig, ProjectConfigPolicy, ProjectRoot,
    ProjectTrust, ProjectTrustGate, ProviderConfig, Sources, TrustStore, collect_leaf_keys,
    env_model, extract, model, narrow_project_bash, narrow_project_permissions,
    narrow_project_sandbox, overridden_keys, override_layer, trust_error,
};

/// What became of one candidate configuration source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConfigLayerState {
    /// The file does not exist.
    Missing,
    /// The file was read and its settings applied.
    Loaded,
    /// The layer was ignored because the project is not trusted.
    SkippedUntrusted,
    /// The layer could not be read or failed validation.
    Invalid {
        /// The problem found in the source.
        problem: String,
        /// How to fix it.
        hint: String,
    },
}

/// One configuration source as doctor saw it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigLayerDiagnosis {
    /// User file, project file, or command-line override.
    pub scope: ConfigScope,
    /// The source path, or `-c` for command-line overrides.
    pub path: PathBuf,
    /// Whether the layer applied, was absent, or was rejected.
    pub state: ConfigLayerState,
    /// Trust-gated keys this layer set that were not applied.
    pub skipped_keys: Vec<String>,
}

/// One provider's configured key source, never a credential value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderDiagnosis {
    /// Provider name.
    pub name: String,
    /// Wire encoder api.
    pub api: String,
    /// Declared key source, when unambiguous.
    pub key: Option<KeySource>,
}

/// The key source effective for one model role.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoleDiagnosis {
    /// `default`, `summarizer`, or `decision`.
    pub role: String,
    /// Resolved provider name.
    pub provider: String,
    /// Resolved wire model id.
    pub model: String,
    /// Effective key source for the role.
    pub key: Option<KeySource>,
}

/// Non-secret settings doctor and plugin diagnosis need from a valid config.
#[derive(Clone, Debug)]
pub struct ConfigDiagnosisSettings {
    /// Effective per-plugin settings.
    pub plugins: BTreeMap<String, Map<String, Value>>,
    /// Every configured provider, with its configured key source.
    pub providers: Vec<ProviderDiagnosis>,
    /// Effective sandbox mode.
    pub sandbox_mode: String,
    /// The permission mode, entries, and their sources, as a session starts with
    /// them.
    pub permissions: PermissionsConfig,
}

/// The result of reading configuration without resolving any credential.
#[derive(Clone, Debug)]
pub struct ConfigDiagnosis {
    /// Every candidate source, in the order the runtime loader reads them.
    pub layers: Vec<ConfigLayerDiagnosis>,
    /// Every read, schema, trust, structural, and model problem collected.
    pub errors: Vec<ConfigError>,
    /// Untrusted project settings that were held back.
    pub skipped: Vec<ProjectTrustGate>,
    /// Effective non-secret settings, when extraction succeeded.
    pub settings: Option<ConfigDiagnosisSettings>,
    /// The default model, when it resolved.
    pub model: Option<ResolvedModel>,
    /// Effective key sources for resolved roles.
    pub roles: Vec<RoleDiagnosis>,
}

/// Read and diagnose configuration for `sources` without resolving credentials.
///
/// Trust-gated project config from an untrusted root is skipped and recorded
/// rather than refused: doctor reports trust separately and still validates the
/// remaining configuration.
pub fn diagnose(sources: &Sources) -> ConfigDiagnosis {
    let mut diagnosis = ConfigDiagnosis {
        layers: Vec::new(),
        errors: Vec::new(),
        skipped: Vec::new(),
        settings: None,
        model: None,
        roles: Vec::new(),
    };
    let mut merged = Value::Object(Map::new());
    let mut origins = Origins::new();
    let mut layer_sources = Vec::new();

    if let Some(path) = &sources.user_config {
        match files::read_layer(path, false) {
            Ok(Some((layer, layer_origins))) => {
                diagnosis.layers.push(ConfigLayerDiagnosis {
                    scope: ConfigScope::User,
                    path: path.clone(),
                    state: ConfigLayerState::Loaded,
                    skipped_keys: Vec::new(),
                });
                layer_sources.push(files::LayerSource {
                    scope: ConfigScope::User,
                    path: path.clone(),
                    value: layer.clone(),
                });
                files::merge_origins(&mut merged, layer, &mut origins, &layer_origins);
            }
            Ok(None) => diagnosis.layers.push(ConfigLayerDiagnosis {
                scope: ConfigScope::User,
                path: path.clone(),
                state: ConfigLayerState::Missing,
                skipped_keys: Vec::new(),
            }),
            Err(error) => record_layer_error(&mut diagnosis, ConfigScope::User, path, error),
        }
    }

    let mut project_layers = Vec::new();
    let mut gated_keys: Vec<String> = Vec::new();
    for path in files::project_files(&sources.cwd) {
        match files::read_project_layer(&path) {
            Ok(Some(layer)) => {
                for key in &layer.gated {
                    let display = key.join(".");
                    if !gated_keys.contains(&display) {
                        gated_keys.push(display);
                    }
                }
                let index = diagnosis.layers.len();
                diagnosis.layers.push(ConfigLayerDiagnosis {
                    scope: ConfigScope::Project,
                    path: path.clone(),
                    state: ConfigLayerState::Loaded,
                    skipped_keys: Vec::new(),
                });
                project_layers.push((index, layer));
            }
            Ok(None) => {}
            Err(error) => record_layer_error(&mut diagnosis, ConfigScope::Project, &path, error),
        }
    }

    if !project_layers.is_empty()
        && (!gated_keys.is_empty()
            || sources.project_config == ProjectConfigPolicy::IgnoreUntrusted)
    {
        let trust = ProjectRoot::resolve(&sources.cwd)
            .map_err(trust_error)
            .and_then(|root| {
                let store = TrustStore::for_env(&sources.env).map_err(trust_error)?;
                let trust = ProjectTrust::resolve(&sources.cwd, &store).map_err(trust_error)?;
                Ok((root, trust))
            });
        match trust {
            Ok((_root, trust)) if trust.is_trusted() => {
                let mut kept = Vec::new();
                for (index, layer) in project_layers {
                    match super::schema::check_trusted_project(
                        &layer.value,
                        &layer.path,
                        &layer.gated,
                    ) {
                        Ok(()) => kept.push((index, layer)),
                        Err(error) => {
                            mark_invalid(&mut diagnosis.layers[index], &error);
                            diagnosis.errors.push(error);
                        }
                    }
                }
                project_layers = kept;
            }
            Ok((root, _)) => {
                let ignore_all = sources.project_config == ProjectConfigPolicy::IgnoreUntrusted;
                if ignore_all {
                    let mut keys = Vec::new();
                    for (_, layer) in &project_layers {
                        collect_leaf_keys(&layer.value, "", &mut keys);
                    }
                    keys.sort();
                    keys.dedup();
                    for (index, _) in project_layers {
                        diagnosis.layers[index].state = ConfigLayerState::SkippedUntrusted;
                        diagnosis.layers[index].skipped_keys = keys.clone();
                    }
                    diagnosis.skipped.push(ProjectTrustGate::new(root, keys));
                    project_layers = Vec::new();
                } else {
                    for (index, layer) in &mut project_layers {
                        let skipped = layer
                            .gated
                            .iter()
                            .map(|key| key.join("."))
                            .collect::<Vec<_>>();
                        diagnosis.layers[*index].skipped_keys = skipped;
                        files::strip_gated(layer);
                    }
                    diagnosis
                        .skipped
                        .push(ProjectTrustGate::new(root, gated_keys));
                }
            }
            Err(error) => {
                diagnosis.errors.push(error);
                for (index, layer) in project_layers {
                    let keys = layer
                        .gated
                        .iter()
                        .map(|key| key.join("."))
                        .collect::<Vec<_>>();
                    diagnosis.layers[index].skipped_keys = keys;
                    diagnosis.layers[index].state = ConfigLayerState::SkippedUntrusted;
                }
                project_layers = Vec::new();
            }
        }
    }

    for (index, mut layer) in project_layers {
        if let Err(error) = narrow_project_sandbox(&mut layer.value, &merged, &origins, &layer.path)
            .and_then(|()| narrow_project_bash(&mut layer.value, &merged, &layer.path))
            .and_then(|()| narrow_project_permissions(&layer.value, &merged, &layer.path))
        {
            mark_invalid(&mut diagnosis.layers[index], &error);
            diagnosis.errors.push(error);
            continue;
        }
        layer_sources.push(files::LayerSource {
            scope: ConfigScope::Project,
            path: layer.path.clone(),
            value: layer.value.clone(),
        });
        files::merge_origins(&mut merged, layer.value, &mut origins, &layer.origins);
    }

    if !sources.overrides.is_empty() {
        let path = PathBuf::from(OVERRIDE_SOURCE);
        match override_layer(&sources.overrides) {
            Ok((layer, layer_origins)) => {
                diagnosis.layers.push(ConfigLayerDiagnosis {
                    scope: ConfigScope::User,
                    path,
                    state: ConfigLayerState::Loaded,
                    skipped_keys: Vec::new(),
                });
                layer_sources.push(files::LayerSource {
                    scope: ConfigScope::User,
                    path: PathBuf::from(OVERRIDE_SOURCE),
                    value: layer.clone(),
                });
                files::merge_origins(&mut merged, layer, &mut origins, &layer_origins);
            }
            Err(error) => record_layer_error(&mut diagnosis, ConfigScope::User, &path, error),
        }
    }

    let extracted = match extract::extract(&merged, &origins, &sources.env, &layer_sources) {
        Ok(settings) => settings,
        Err(error) => {
            diagnosis.errors.push(error);
            return diagnosis;
        }
    };
    let providers = extracted.providers.clone();
    // The one refusal a load makes that extraction does not: a request knob the
    // cached catalog says its model cannot take.
    let cache = super::catalog_cache(&sources.env);
    if let Err(error) = extract::check_request_against_catalog(
        &providers,
        &super::read_catalog(cache.as_deref()),
        cache.as_deref(),
        &origins,
    ) {
        diagnosis.errors.push(error);
    }
    let overridden = overridden_keys(&origins);
    let env_provides = ["SERVO_BASE_URL", "SERVO_API_KEY_ENV"].iter().any(|name| {
        sources
            .env
            .get(*name)
            .is_some_and(|value| !value.is_empty())
    });

    let default = if let Some(value) = env_model(&sources.env, &origins) {
        model::resolve(value, &providers, env_provides, "$SERVO_MODEL")
            .map_err(|error| error.with_source("$SERVO_MODEL"))
    } else if let Some(value) = merged
        .get("model")
        .and_then(|model| model.get("default"))
        .and_then(Value::as_str)
    {
        super::resolve_file_role("default", value, &origins, &providers, env_provides, None)
    } else {
        Err(ConfigError::global(
            "model is not set",
            "set model.default in ~/.servo/config.json or a .servo.json, set $SERVO_MODEL, \
             or pass -m <provider>/<model-id>",
        ))
    };

    let default = match default {
        Ok(model) => Some(model),
        Err(error) => {
            diagnosis.errors.push(error);
            None
        }
    };
    if let Some(model) = &default {
        diagnosis.model = Some(model.clone());
        let default_key = endpoint_key(
            &model.provider,
            &providers,
            &sources.env,
            true,
            &overridden,
            &origins,
            &mut diagnosis.errors,
        );
        diagnosis.roles.push(RoleDiagnosis {
            role: "default".to_owned(),
            provider: model.provider.clone(),
            model: model.id.clone(),
            key: default_key.clone(),
        });

        for (role_name, pointer) in [
            ("summarizer", "/model/summarizer"),
            ("decision", "/model/decision"),
        ] {
            let Some(value) = merged.pointer(pointer).and_then(Value::as_str) else {
                diagnosis.roles.push(RoleDiagnosis {
                    role: role_name.to_owned(),
                    provider: model.provider.clone(),
                    model: model.id.clone(),
                    key: default_key.clone(),
                });
                continue;
            };
            match super::resolve_file_role(
                role_name,
                value,
                &origins,
                &providers,
                env_provides,
                Some(&model.provider),
            ) {
                Ok(role) => {
                    let key = if role.provider == model.provider {
                        default_key.clone()
                    } else {
                        endpoint_key(
                            &role.provider,
                            &providers,
                            &sources.env,
                            false,
                            &overridden,
                            &origins,
                            &mut diagnosis.errors,
                        )
                    };
                    diagnosis.roles.push(RoleDiagnosis {
                        role: role_name.to_owned(),
                        provider: role.provider,
                        model: role.id,
                        key,
                    });
                }
                Err(error) => diagnosis.errors.push(super::role_error(
                    error,
                    role_name,
                    origins
                        .get(&vec!["model".to_owned(), role_name.to_owned()])
                        .map(PathBuf::as_path),
                )),
            }
        }
    }

    diagnosis.settings = Some(ConfigDiagnosisSettings {
        plugins: extracted.plugins,
        providers: providers
            .iter()
            .map(|(name, provider)| ProviderDiagnosis {
                name: name.clone(),
                api: provider.api.clone(),
                key: declared_key(provider),
            })
            .collect(),
        sandbox_mode: extracted.sandbox.mode,
        permissions: extracted.permissions,
    });
    diagnosis
}

fn record_layer_error(
    diagnosis: &mut ConfigDiagnosis,
    scope: ConfigScope,
    path: &Path,
    error: ConfigError,
) {
    diagnosis.layers.push(ConfigLayerDiagnosis {
        scope,
        path: path.to_path_buf(),
        state: ConfigLayerState::Invalid {
            problem: error.problem().to_owned(),
            hint: error.hint().to_owned(),
        },
        skipped_keys: Vec::new(),
    });
    diagnosis.errors.push(error);
}

fn mark_invalid(layer: &mut ConfigLayerDiagnosis, error: &ConfigError) {
    layer.state = ConfigLayerState::Invalid {
        problem: error.problem().to_owned(),
        hint: error.hint().to_owned(),
    };
}

fn declared_key(provider: &ProviderConfig) -> Option<KeySource> {
    match (&provider.api_key_env, &provider.api_key_secret) {
        (Some(env), None) => Some(KeySource::Env(env.clone())),
        (None, Some(secret)) => Some(KeySource::Secret(secret.clone())),
        (None, None) => None,
        (Some(_), Some(_)) => None,
    }
}

/// Validate the non-credential part of an endpoint and return its key source.
#[allow(clippy::too_many_arguments)]
fn endpoint_key(
    name: &str,
    providers: &BTreeMap<String, ProviderConfig>,
    env: &BTreeMap<String, String>,
    apply_env_overrides: bool,
    overridden: &BTreeSet<Vec<String>>,
    origins: &Origins,
    errors: &mut Vec<ConfigError>,
) -> Option<KeySource> {
    let defined = providers.contains_key(name);
    let provider = providers.get(name);
    let pinned = |field: &str| {
        overridden.contains(&vec![
            "providers".to_owned(),
            name.to_owned(),
            field.to_owned(),
        ])
    };
    let env_base = apply_env_overrides
        && !pinned("base_url")
        && env
            .get("SERVO_BASE_URL")
            .is_some_and(|value| !value.is_empty());
    let env_key = (apply_env_overrides && !pinned("api_key_env") && !pinned("api_key_secret"))
        .then(|| env.get("SERVO_API_KEY_ENV"))
        .flatten()
        .filter(|value| !value.is_empty())
        .cloned();
    let base_url = env_base
        .then(|| env.get("SERVO_BASE_URL").cloned())
        .flatten();
    if let Some(provider) = provider {
        if provider.api_key_env.is_some() && provider.api_key_secret.is_some() {
            errors.push(ConfigError::global(
                format!(
                    "provider {name} sets both api_key_env and api_key_secret, which is ambiguous"
                ),
                format!(
                    "keep one of providers.{name}.api_key_env or providers.{name}.api_key_secret"
                ),
            ));
            return None;
        }
        if base_url.is_none() && provider.base_url.is_none() {
            let hint_path = format!("providers.{name}.base_url");
            let hint = if apply_env_overrides {
                format!("set {hint_path} in ~/.servo/config.json, or set SERVO_BASE_URL")
            } else {
                format!("set {hint_path} in ~/.servo/config.json")
            };
            errors.push(ConfigError::global(
                format!("provider {name} has no base_url"),
                hint,
            ));
            return None;
        }
    } else if !defined {
        // An environment-only provider is usable when both matching overrides exist.
        if env_base && env_key.is_some() {
            return env_key.map(KeySource::Env);
        }
        let origin = origins
            .get(&vec!["model".to_owned(), "default".to_owned()])
            .map(|path| path.display().to_string());
        let _ = origin;
        errors.push(ConfigError::global(
            format!(
                "provider {name} is not defined{}",
                if apply_env_overrides {
                    ", and its environment override is incomplete"
                } else {
                    ""
                }
            ),
            format!("add providers.{name} to ~/.servo/config.json"),
        ));
        return None;
    }
    env_key
        .map(KeySource::Env)
        .or_else(|| provider.and_then(declared_key))
}

#[cfg(test)]
mod tests;
