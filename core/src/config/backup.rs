//! The models that a session goes on with when a provider is down.

use std::collections::BTreeMap;

use serde_json::Value;

use super::error::ConfigError;
use super::extract::{self, located};
use super::files::Origins;
use super::{ProviderConfig, ResolvedModel, SYSTEMONE_API, model};

/// Whether the owner is asked before a session goes on with a backup model.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BackupSwitch {
    /// It goes on by itself.
    #[default]
    Auto,
    /// The owner is asked first.
    Ask,
}

/// `model.backup`, the lists of the models that have their own, and
/// `model.backup_switch`. Only the user's own config sets any of them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Backups {
    common: Vec<ResolvedModel>,
    own: BTreeMap<(String, String), Vec<ResolvedModel>>,
    pub switch: BackupSwitch,
}

impl Backups {
    /// The backups of `provider`'s model `id`, in order: its own list when it has one,
    /// else `model.backup`.
    #[must_use]
    pub fn of(&self, provider: &str, id: &str) -> &[ResolvedModel] {
        self.own
            .get(&(provider.to_owned(), id.to_owned()))
            .unwrap_or(&self.common)
    }

    /// Read every list, resolving each name against `providers`.
    pub(super) fn read(
        merged: &Value,
        providers: &BTreeMap<String, ProviderConfig>,
        origins: &Origins,
    ) -> Result<Self, ConfigError> {
        let key = |name: &str| vec!["model".to_owned(), name.to_owned()];
        let switch = match merged
            .pointer("/model/backup_switch")
            .and_then(Value::as_str)
        {
            None | Some("auto") => BackupSwitch::Auto,
            Some("ask") => BackupSwitch::Ask,
            Some(other) => {
                return Err(located(
                    origins,
                    &key("backup_switch"),
                    format!("model.backup_switch is {other}, which it cannot be"),
                    "set model.backup_switch to auto or ask",
                ));
            }
        };
        let resolve = |specs: &[String], path: &Vec<String>| {
            let named = super::key_text(path);
            specs
                .iter()
                .map(|spec| {
                    let resolved = model::resolve_role(spec, providers, false, &named)
                        .and_then(|model| {
                            // Structure only: a key that cannot be read skips the
                            // backup when it is needed, and never keeps a session
                            // from starting.
                            extract::endpoint_for(
                                (&model.provider, Some(&model.id)),
                                &mut providers.clone(),
                                &BTreeMap::new(),
                                false,
                                &std::collections::BTreeSet::new(),
                            )?;
                            Ok(model)
                        })
                        .map_err(|error| located(origins, path, error.problem(), error.hint()))?;
                    Ok(resolved)
                })
                .collect::<Result<Vec<_>, ConfigError>>()
        };
        let path = key("backup");
        let common = match merged.pointer("/model/backup") {
            Some(list) => resolve(&extract::strings(list), &path)?,
            None => Vec::new(),
        };
        for model in &common {
            refuse_decision(model, &path, providers, origins)?;
        }
        let mut own = BTreeMap::new();
        for (provider, entry) in providers {
            for (id, profile) in &entry.models {
                let Some(specs) = &profile.backup else {
                    continue;
                };
                let path = own_path(provider, id);
                let models = resolve(specs, &path)?;
                own.insert((provider.clone(), id.clone()), models);
            }
        }
        Ok(Self {
            common,
            own,
            switch,
        })
    }

    /// Refuse a decision model as a backup of `model`, which holds a conversation or
    /// writes prose. The list of a model that only answers questions may name one.
    pub(super) fn refuse_decision_models(
        &self,
        model: &ResolvedModel,
        providers: &BTreeMap<String, ProviderConfig>,
        origins: &Origins,
    ) -> Result<(), ConfigError> {
        let own = self.own.get(&(model.provider.clone(), model.id.clone()));
        let path = own_path(&model.provider, &model.id);
        own.into_iter()
            .flatten()
            .try_for_each(|backup| refuse_decision(backup, &path, providers, origins))
    }

    /// Every model that `model.backup` names, for a list of the models in use.
    pub(super) fn named(
        merged: &Value,
        providers: &BTreeMap<String, ProviderConfig>,
    ) -> Vec<ResolvedModel> {
        let list = merged.pointer("/model/backup").map(extract::strings);
        list.into_iter()
            .flatten()
            .filter_map(|spec| model::resolve_role(&spec, providers, false, "model.backup").ok())
            .collect()
    }
}

fn own_path(provider: &str, id: &str) -> Vec<String> {
    ["providers", provider, "models", id, "backup"]
        .map(str::to_owned)
        .to_vec()
}

fn refuse_decision(
    model: &ResolvedModel,
    path: &Vec<String>,
    providers: &BTreeMap<String, ProviderConfig>,
    origins: &Origins,
) -> Result<(), ConfigError> {
    let decides = providers
        .get(&model.provider)
        .is_some_and(|provider| provider.api_for(&model.id) == SYSTEMONE_API);
    if !decides {
        return Ok(());
    }
    let key = super::key_text(path);
    Err(located(
        origins,
        path,
        format!(
            "{key} names {}/{}, a decision model, which answers questions and cannot hold a \
             conversation",
            model.provider, model.id
        ),
        format!("take it out of {key}, or name an ordinary model there"),
    ))
}

#[cfg(test)]
mod tests;
