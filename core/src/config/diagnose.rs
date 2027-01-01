//! Read-only configuration diagnosis that collects every problem instead of
//! stopping at the first one.
//!
//! It is the read of a session ([`LoadedConfig`]), which goes on where that one stops, so
//! `servo doctor` finds wrong what a session would and nothing else. It reports non-secret
//! provider key-source descriptors and never resolves a credential.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::{Map, Value};
use servo_agent_plugin_sdk::{ConfigScope, PermissionMode};

use super::model::ResolvedModel;
use super::{
    ConfigError, KeySource, LoadedConfig, PermissionsConfig, Problems, ProjectTrustGate,
    ProviderConfig, ReviewerModel, Sources, read_layers,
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
    /// Keys under `experimental` that this build does not take.
    pub ignored_keys: Vec<String>,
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
    /// `default`, `summarizer`, or `decision`, and `permissions` when a model reviews
    /// commands.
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
    /// Whether no config named it.
    pub sandbox_mode_is_default: bool,
    /// Effective network policy, including local listen and connect ports.
    pub sandbox_network: servo_agent_plugin_sdk::NetworkPolicy,
    /// The permission mode, entries, and their sources, as a session starts with
    /// them.
    pub permissions: PermissionsConfig,
    /// Who reviews commands in the permission mode `auto`.
    pub reviewer: Option<ReviewerModel>,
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
/// remaining configuration. `sources` are left holding the review this was decided on,
/// as [`LoadedConfig::read_reviewed`](super::LoadedConfig::read_reviewed) leaves them,
/// so what is reported beside it is about the same project.
pub fn diagnose(sources: &mut Sources) -> ConfigDiagnosis {
    sources.held = None;
    let mut problems = Problems::collect();
    let mut diagnosis = ConfigDiagnosis {
        layers: Vec::new(),
        errors: Vec::new(),
        skipped: Vec::new(),
        settings: None,
        model: None,
        roles: Vec::new(),
    };
    // A read that collects its problems never ends with one.
    if let Ok(layers) = read_layers(sources, &mut problems) {
        // Not before the files are read, or one written since would pass for the trusted one.
        sources.hold_review();
        diagnosis.skipped = layers.skipped.clone();
        let loaded = LoadedConfig::from_layers(sources.clone(), layers);
        if let Ok(Some(loaded)) = problems.keep(loaded) {
            let _ = describe(&loaded, &mut diagnosis, &mut problems);
        }
    }
    diagnosis.layers = problems.layers;
    diagnosis.errors = problems.errors;
    diagnosis
}

/// Fill in what `loaded` comes to.
fn describe(
    loaded: &LoadedConfig,
    diagnosis: &mut ConfigDiagnosis,
    problems: &mut Problems,
) -> Result<(), ConfigError> {
    let env = &loaded.sources.env;
    let mut resolved = loaded.resolve(None, problems)?;
    let mut used = Vec::new();
    if let Some(roles) = resolved.roles.clone() {
        used.extend([
            ("default", roles.default.clone()),
            ("summarizer", roles.summarizer),
            ("decision", roles.decision),
        ]);
        used.retain(|(role, _)| !resolved.left_out.contains(role));
        let backups = resolved
            .backups
            .of(&roles.default.provider, &roles.default.id);
        used.extend(backups.iter().map(|backup| ("backup", backup.clone())));
        diagnosis.model = Some(roles.default);
    }
    let permissions = loaded.permissions();
    // The key of the model that the mode falls back to is needed only in it.
    if let Some(chosen) = &resolved.reviewer
        && (permissions.mode == PermissionMode::Auto || chosen.chosen_by == "model.permissions")
    {
        used.push(("permissions", chosen.model.clone()));
    }
    for (role, model) in used {
        let key = resolved.key_of(&model, env, problems, |error| error)?;
        diagnosis.roles.push(RoleDiagnosis {
            role: role.to_owned(),
            provider: model.provider,
            model: model.id,
            key,
        });
    }

    let settings = &loaded.settings;
    diagnosis.settings = Some(ConfigDiagnosisSettings {
        plugins: settings.plugins.clone(),
        providers: loaded
            .providers()
            .iter()
            .map(|(name, provider)| ProviderDiagnosis {
                name: name.clone(),
                api: provider.api.clone(),
                key: declared_key(provider),
            })
            .collect(),
        sandbox_mode: settings.sandbox.mode.clone(),
        sandbox_mode_is_default: settings.sandbox.mode_is_default,
        sandbox_network: settings.sandbox.network.clone(),
        permissions,
        reviewer: resolved.reviewer,
    });
    Ok(())
}

fn declared_key(provider: &ProviderConfig) -> Option<KeySource> {
    match (&provider.api_key_env, &provider.api_key_secret) {
        (None, None) if provider.preset.is_some_and(|preset| !preset.needs_key()) => {
            Some(KeySource::Unneeded)
        }
        (Some(env), None) => Some(KeySource::Env(env.clone())),
        (None, Some(secret)) => Some(KeySource::Secret(secret.clone())),
        (None, None) => None,
        (Some(_), Some(_)) => None,
    }
}

#[cfg(test)]
mod tests;
