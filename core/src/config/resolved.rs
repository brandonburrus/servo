//! Every key a layer sets, with the value in force and what set it.
//!
//! Most keys follow one rule, a nearer value replaces a farther one, and are read
//! from the merged tree. Two kinds are not: `permissions`, where the strictest entry
//! stands ([`super::permissions`]), and the few plugin keys whose plugin reads each
//! file on its own, which the caller names with [`LayerRule`].

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::{Map, Value};
use servo_agent_sdk::{ConfigScope, PermissionMode, PermissionVerdict};

use super::edit::collect_leaves;
use super::files::{self, KeyPath, LayerSource, Origins};
use super::load::insert_at;
use super::{LoadedConfig, env_model, from_override, keys};

/// One key that a layer sets.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ResolvedSetting {
    /// The key, name by name.
    pub key: Vec<String>,
    /// The value in force, or the one that would be if its project were trusted.
    pub value: Value,
    /// What set it: a file, `$SERVO_MODEL` or another variable, or `-c`.
    pub source: String,
    /// The value is a project's and waits for its trust, so it is not in force.
    pub waits_for_trust: bool,
}

/// How a plugin reads a key that several files set, when it is not that the nearest
/// value stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerRule {
    /// Each name under this key is taken whole from the nearest file that has it.
    NearestWhole(&'static [&'static str]),
    /// What every file says at this key counts.
    Together(&'static [&'static str]),
}

impl LoadedConfig {
    /// Every key that a layer sets, by key: its value in force, and after it what
    /// project files that are not trusted say about it.
    ///
    /// `SERVO_BASE_URL` and `SERVO_API_KEY_ENV` set keys of the provider that serves
    /// the owner's default model, so they have no entry while no model resolves.
    #[must_use]
    pub fn resolved_settings(&self, rules: &[LayerRule]) -> Vec<ResolvedSetting> {
        let mut found = Settings::merged(&self.layers.value, &self.layers.origins);
        found.apply_permissions(&self.layers.sources);
        self.apply_environment(&mut found);
        let mut settings: Vec<ResolvedSetting> = found
            .0
            .into_iter()
            .map(|(key, (value, source))| setting(key, value, source))
            .collect();
        for rule in rules {
            apply_rule(&mut settings, *rule, &self.layers.sources);
        }
        settings.extend(self.layers.waiting.iter().map(|waiting| ResolvedSetting {
            waits_for_trust: true,
            ..setting(
                waiting.key.clone(),
                waiting.value.clone(),
                shown(&waiting.path),
            )
        }));
        // Stable, so that a value in force stays ahead of those that wait.
        settings.sort_by_cached_key(|setting| keys::display(&setting.key));
        settings
    }

    /// Put each `SERVO_*` variable that is in effect at the key it sets.
    fn apply_environment(&self, found: &mut Settings) {
        let (env, origins) = (&self.sources.env, &self.layers.origins);
        let set = |name: &str| env.get(name).filter(|value| !value.is_empty());
        if let Some(model) = env_model(env, origins) {
            found.set(&["model", "default"], model, "$SERVO_MODEL");
        }
        for (name, key) in [
            ("SERVO_LOG_LEVEL", &["logging", "level"][..]),
            ("SERVO_THEME", &["theme"][..]),
        ] {
            if let Some(value) = set(name).filter(|_| !from_override(origins, key)) {
                found.set(key, value, &format!("${name}"));
            }
        }
        let described = self.default_provider().and_then(|selected| {
            super::loaded::env_provider(
                env,
                &self.layers.value,
                origins,
                &super::loaded::owners(&self.layers.sources),
                &self.providers(),
                &selected,
            )
        });
        let Some(provider) = described else {
            return;
        };
        let key = |field| ["providers", provider.as_str(), field];
        let pinned = |field| from_override(origins, &key(field));
        if let Some(url) = set("SERVO_BASE_URL").filter(|_| !pinned("base_url")) {
            found.set(&key("base_url"), url, "$SERVO_BASE_URL");
        }
        if let Some(name) =
            set("SERVO_API_KEY_ENV").filter(|_| !pinned("api_key_env") && !pinned("api_key_secret"))
        {
            found.set(&key("api_key_env"), name, "$SERVO_API_KEY_ENV");
            // The variable stands in for either way of naming a key.
            found.0.remove(&owned(&key("api_key_secret")));
        }
    }
}

/// The value at `key`, put together from the settings in force at it and under it.
#[must_use]
pub fn resolved_value(settings: &[ResolvedSetting], key: &[String]) -> Option<Value> {
    let mut held: Option<Value> = None;
    for setting in settings.iter().filter(|setting| !setting.waits_for_trust) {
        if let Some(rest) = setting.key.strip_prefix(key) {
            let mut value = setting.value.clone();
            // A key that several files set together has an entry for each of them.
            if let Some(Value::Array(before)) = held.as_ref().and_then(|held| at(held, rest))
                && let Value::Array(items) = &mut value
            {
                items.splice(0..0, before.iter().cloned());
            }
            if rest.is_empty() {
                held = Some(value);
            } else {
                let block = held.get_or_insert_with(|| Value::Object(Map::new()));
                insert_at(block, rest, value);
            }
        }
    }
    held
}

fn setting(key: KeyPath, value: Value, source: String) -> ResolvedSetting {
    ResolvedSetting {
        key,
        value,
        source,
        waits_for_trust: false,
    }
}

fn shown(path: &Path) -> String {
    path.display().to_string()
}

/// What set `key` within `layer`.
fn source_of(layer: &LayerSource, key: &KeyPath) -> String {
    shown(layer.origins.get(key).unwrap_or(&layer.path))
}

fn owned(key: &[&str]) -> KeyPath {
    key.iter().map(|segment| (*segment).to_owned()).collect()
}

fn starts_with(key: &[String], prefix: &[&str]) -> bool {
    key.len() >= prefix.len() && key.iter().zip(prefix).all(|(have, want)| have == want)
}

fn at<'a, S: AsRef<str>>(value: &'a Value, path: &[S]) -> Option<&'a Value> {
    path.iter()
        .try_fold(value, |value, segment| value.get(segment.as_ref()))
}

fn leaves(value: &Value) -> Vec<(KeyPath, Value)> {
    let mut found = Vec::new();
    collect_leaves(value, &mut Vec::new(), &mut found);
    found
}

/// Each key with its value in force and what set it.
struct Settings(BTreeMap<KeyPath, (Value, String)>);

impl Settings {
    fn merged(value: &Value, origins: &Origins) -> Self {
        let source = |key: &KeyPath| origins.get(key).map_or_else(String::new, |at| shown(at));
        Self(
            leaves(value)
                .into_iter()
                .map(|(key, value)| {
                    let source = source(&key);
                    (key, (value, source))
                })
                .collect(),
        )
    }

    fn set(&mut self, key: &[&str], value: &str, source: &str) {
        let key = owned(key);
        // An empty block this key goes into is empty no more.
        self.0.retain(|held, _| !key.starts_with(held));
        let value = Value::String(value.to_owned());
        self.0.insert(key, (value, source.to_owned()));
    }

    /// Replace what the merged tree says of `permissions` with what is decided from
    /// each layer on its own. `approval` is the user's alone, and merges.
    fn apply_permissions(&mut self, layers: &[LayerSource]) {
        const APPROVAL: &[&str] = &["permissions", "approval"];
        let block = |layer: &LayerSource| {
            let mut value = Map::new();
            if let Some(permissions) = layer.value.get("permissions") {
                value.insert("permissions".to_owned(), permissions.clone());
            }
            Value::Object(value)
        };
        let (mut owner, mut origins) = (Value::Object(Map::new()), Origins::new());
        for layer in layers
            .iter()
            .filter(|layer| layer.scope == ConfigScope::User)
        {
            files::merge_origins(&mut owner, block(layer), &mut origins, &layer.origins);
        }
        let mut said: Vec<(KeyPath, Value, String)> = Self::merged(&owner, &origins)
            .0
            .into_iter()
            .map(|(key, (value, source))| (key, value, source))
            .collect();
        for layer in layers
            .iter()
            .filter(|layer| layer.scope == ConfigScope::Project)
        {
            let project = leaves(&block(layer)).into_iter().filter(|(key, _)| {
                // `-c` is the owner's last word on these two, over a project's.
                let settled = [
                    ["permissions", "mode"],
                    ["permissions", "read_only_commands"],
                ]
                .iter()
                .any(|name| starts_with(key, name) && from_override(&origins, name));
                !settled
            });
            said.extend(project.map(|(key, value)| (key, value, shown(&layer.path))));
        }
        said.retain(|(key, ..)| !starts_with(key, APPROVAL));
        // A glob with one word means its writes. Beside a layer that says which access
        // it means, that is spelled out, so that the two can be compared and both shown.
        let split: BTreeSet<KeyPath> = said
            .iter()
            .filter(|(key, ..)| key.len() == 4 && starts_with(key, &["permissions", "files"]))
            .map(|(key, ..)| key[..3].to_vec())
            .collect();
        self.0
            .retain(|key, _| !starts_with(key, &["permissions"]) || starts_with(key, APPROVAL));
        for (mut key, value, source) in said {
            if split.contains(&key) {
                key.push("write".to_owned());
            }
            let held = self.0.get(&key).map(|(held, _)| held);
            if held.is_none_or(|held| stricter(&key, &value, held)) {
                self.0.insert(key, (value, source));
            }
        }
        self.drop_filled_blocks();
    }

    /// Drop each empty block that another layer put something in.
    fn drop_filled_blocks(&mut self) {
        let filled: Vec<KeyPath> = self
            .0
            .keys()
            .zip(self.0.keys().skip(1))
            .filter(|(key, next)| next.starts_with(key))
            .map(|(key, _)| key.clone())
            .collect();
        for key in filled {
            self.0.remove(&key);
        }
    }
}

/// Whether `value` holds back more than `held` at one key of `permissions`.
fn stricter(key: &[String], value: &Value, held: &Value) -> bool {
    let words = (
        value.as_str().unwrap_or_default(),
        held.as_str().unwrap_or_default(),
    );
    match key.get(1).map(String::as_str) {
        Some("mode") => PermissionMode::parse(words.0) > PermissionMode::parse(words.1),
        Some("read_only_commands") => *value == false && *held != false,
        _ => PermissionVerdict::parse(words.0) > PermissionVerdict::parse(words.1),
    }
}

/// Read the key `rule` names from each layer on its own, as its plugin does.
fn apply_rule(settings: &mut Vec<ResolvedSetting>, rule: LayerRule, layers: &[LayerSource]) {
    match rule {
        LayerRule::NearestWhole(prefix) => {
            let mut nearest: BTreeMap<&String, (&Value, &LayerSource)> = BTreeMap::new();
            for layer in layers {
                let named = at(&layer.value, prefix).and_then(Value::as_object);
                for (name, value) in named.into_iter().flatten() {
                    nearest.insert(name, (value, layer));
                }
            }
            settings.retain(|setting| {
                setting.key.len() <= prefix.len() || !starts_with(&setting.key, prefix)
            });
            for (name, (value, layer)) in nearest {
                let mut whole = Value::Object(Map::new());
                let mut key = owned(prefix);
                key.push(name.clone());
                insert_at(&mut whole, &key, value.clone());
                let under = leaves(&whole).into_iter();
                settings.extend(under.map(|(key, value)| {
                    let source = source_of(layer, &key);
                    setting(key, value, source)
                }));
            }
        }
        LayerRule::Together(key) => {
            settings.retain(|setting| !starts_with(&setting.key, key));
            settings.extend(layers.iter().filter_map(|layer| {
                let value = at(&layer.value, key)?.clone();
                let key = owned(key);
                let source = source_of(layer, &key);
                Some(setting(key, value, source))
            }));
        }
    }
}

#[cfg(test)]
mod tests;
