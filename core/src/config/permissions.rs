//! Which commands and files need permission, read from each layer on its own.
//!
//! Every other setting is read from one merged tree, where a nearer value replaces
//! a farther one. That would let a project's `"rm": "ask"` stand in for the owner's
//! `"rm": "deny"`. So only the owner's layers, the user file and `-c`, are merged
//! here, and what each project file says is kept beside them, for the strictest
//! match to win.

use std::path::Path;

use serde_json::{Map, Value, json};
use servo_agent_plugin_sdk::{
    CommandGlob, ConfigScope, Error, FileRule, HostPort, PathGlob, PermissionAccess,
    PermissionMode, PermissionModeSource, PermissionVerdict, ReviewContext, SiteRule,
};

use super::extract::{bool_field, located};
use super::files::{self, KeyPath, LayerSource, Origins};
use super::{
    AutoConfig, CommandRule, ConfigError, GuardedFile, PermissionsConfig, ReviewPolicy,
    from_override, keys,
};

/// Read `permissions` from `layers`, except for its `approval` block.
pub(super) fn extract(layers: &[LayerSource]) -> Result<PermissionsConfig, ConfigError> {
    let of = |scope| layers.iter().filter(move |layer| layer.scope == scope);
    let mut owner = Block::new();
    for layer in of(ConfigScope::User) {
        owner.merge(&layer.value, &layer.origins);
    }
    let mut config = PermissionsConfig {
        mode: owner.mode()?.unwrap_or(PermissionsConfig::DEFAULT_MODE),
        mode_source: owner
            .source(&key(&["mode"]))
            .map_or(PermissionModeSource::Default, PermissionModeSource::Config),
        commands: rules(owner.commands(false)?),
        files: rules(owner.files()?),
        read_only_commands: owner.read_only_commands()?.unwrap_or(true),
        auto: owner.auto(false)?,
        sites: rules(owner.sites()?),
        ..PermissionsConfig::default()
    };
    // `-c` is the owner's last word, over a project's as well.
    let settled = |name| from_override(&owner.origins, &["permissions", name]);
    for layer in of(ConfigScope::Project) {
        let project = Block::of(&layer.value, &layer.path);
        config.commands.extend(rules(project.commands(true)?));
        config.files.extend(rules(project.files()?));
        config.sites.extend(rules(project.sites()?));
        config.auto.flag.extend(project.auto(true)?.flag);
        if let Some(mode) = project.mode()?
            && config
                .project_mode
                .as_ref()
                .is_none_or(|(strictest, _)| mode > *strictest)
        {
            config.project_mode = Some((mode, layer.path.display().to_string()));
        }
        if project.read_only_commands()? == Some(false) && !settled("read_only_commands") {
            config.read_only_commands = false;
        }
    }
    if let Some((mode, file)) = &config.project_mode
        && *mode > config.mode
        && !settled("mode")
    {
        config.mode = *mode;
        config.mode_source = PermissionModeSource::Config(file.clone());
    }
    Ok(config)
}

impl PermissionsConfig {
    /// Add what `other` asks about or refuses, as a project's own file would. Nothing it
    /// allows is taken.
    pub fn narrow(&mut self, other: Self) {
        let refuses = |verdict| verdict != PermissionVerdict::Allow;
        let set = !other.mode_is_default();
        for mut rule in other.commands {
            rule.from_project = true;
            // One that both files hold stays the owner's.
            let known = self.commands.iter().any(|own| {
                (&own.glob, own.verdict, &own.source) == (&rule.glob, rule.verdict, &rule.source)
            });
            if refuses(rule.verdict) && !known {
                self.commands.push(rule);
            }
        }
        for file in other.files {
            if refuses(file.rule.verdict) && !self.files.contains(&file) {
                self.files.push(file);
            }
        }
        for site in other.sites {
            if !site.is_allowed && !self.sites.contains(&site) {
                self.sites.push(site);
            }
        }
        for policy in other.auto.flag {
            if !self.auto.flag.contains(&policy) {
                self.auto.flag.push(policy);
            }
        }
        self.read_only_commands &= other.read_only_commands;
        // Both have the same owner, so a mode they never set says nothing new.
        if other.mode > self.mode && set {
            self.mode = other.mode;
            self.mode_source = other.mode_source;
        }
        if let Some((mode, file)) = other.project_mode
            && self
                .project_mode
                .as_ref()
                .is_none_or(|(own, _)| mode > *own)
        {
            self.project_mode = Some((mode, file));
        }
    }
}

/// The `permissions` and `browser` blocks of one layer, or of several merged, with the layer
/// each key came from.
pub(super) struct Block {
    value: Value,
    origins: Origins,
}

impl Block {
    fn new() -> Self {
        Self {
            value: Value::Object(Map::new()),
            origins: Origins::new(),
        }
    }

    pub(super) fn of(layer: &Value, source: &Path) -> Self {
        let mut block = Self::new();
        let mut origins = Origins::new();
        files::collect_origins(layer, &mut Vec::new(), source, &mut origins);
        block.merge(layer, &origins);
        block
    }

    fn merge(&mut self, layer: &Value, origins: &Origins) {
        for block in ["permissions", "browser"] {
            if let Some(value) = layer.get(block) {
                let layer = json!({ block: value });
                files::merge_origins(&mut self.value, layer, &mut self.origins, origins);
            }
        }
    }

    pub(super) fn mode(&self) -> Result<Option<PermissionMode>, ConfigError> {
        let Some(value) = self.value.pointer("/permissions/mode") else {
            return Ok(None);
        };
        match value.as_str().and_then(PermissionMode::parse) {
            Some(mode) => Ok(Some(mode)),
            None => Err(located(
                &self.origins,
                &key(&["mode"]),
                format!("permissions.mode is {value}, which is not a permission mode"),
                "use all, auto, or manual",
            )),
        }
    }

    pub(super) fn read_only_commands(&self) -> Result<Option<bool>, ConfigError> {
        let Some(permissions) = self.value.get("permissions") else {
            return Ok(None);
        };
        let name = "read_only_commands";
        bool_field(permissions, name, &self.origins, &key(&[name]))
    }

    /// What `permissions.auto` says.
    pub(super) fn auto(&self, from_project: bool) -> Result<AutoConfig, ConfigError> {
        let context = match self.value.pointer("/permissions/auto/context") {
            None => ReviewContext::default(),
            Some(value) => value
                .as_str()
                .and_then(ReviewContext::parse)
                .ok_or_else(|| {
                    located(
                        &self.origins,
                        &key(&["auto", "context"]),
                        format!("permissions.auto.context is {value}, which is not a level"),
                        "use minimal, commands, or scripts",
                    )
                })?,
        };
        Ok(AutoConfig {
            context,
            allow: self.policy("allow", from_project)?,
            flag: self.policy("flag", from_project)?,
        })
    }

    fn policy(&self, name: &str, from_project: bool) -> Result<Vec<ReviewPolicy>, ConfigError> {
        const MOST_ENTRIES: usize = 50;
        const MOST_CHARACTERS: usize = 500;
        let path = key(&["auto", name]);
        let shown = keys::display(&path);
        let Some(value) = self
            .value
            .get("permissions")
            .and_then(|permissions| permissions.get("auto")?.get(name))
        else {
            return Ok(Vec::new());
        };
        let refuse = |problem: String| {
            located(
                &self.origins,
                &path,
                problem,
                format!(
                    "write {shown} as a list of at most {MOST_ENTRIES} sentences, each at most \
                     {MOST_CHARACTERS} characters"
                ),
            )
        };
        let entries = value.as_array().map(Vec::as_slice).unwrap_or_default();
        if entries.len() > MOST_ENTRIES {
            return Err(refuse(format!("{shown} has {} entries", entries.len())));
        }
        entries
            .iter()
            .map(|entry| {
                let text = entry.as_str().unwrap_or_default().trim();
                if text.is_empty() {
                    return Err(refuse(format!("{shown} has an entry that says nothing")));
                }
                if text.chars().count() > MOST_CHARACTERS {
                    return Err(refuse(format!("{shown} has an entry that is too long")));
                }
                Ok(ReviewPolicy {
                    text: text.to_owned(),
                    source: self.source(&path),
                    from_project,
                })
            })
            .collect()
    }

    /// The command entries, each with the key it is written at.
    pub(super) fn commands(
        &self,
        from_project: bool,
    ) -> Result<Vec<(KeyPath, CommandRule)>, ConfigError> {
        self.entries("commands")
            .map(|(glob, value)| {
                let key = key(&["commands", glob]);
                let glob = CommandGlob::parse(glob).map_err(|error| {
                    self.unreadable(
                        &key,
                        &error,
                        "name a command as it is typed, such as git push, with * for any \
                         characters",
                    )
                })?;
                let rule = CommandRule {
                    glob,
                    verdict: self.verdict(&key, value)?,
                    source: self.source(&key),
                    from_project,
                };
                Ok((key, rule))
            })
            .collect()
    }

    /// The file entries, on the same terms: one for each access a glob names.
    pub(super) fn files(&self) -> Result<Vec<(KeyPath, GuardedFile)>, ConfigError> {
        let mut files = Vec::new();
        for (glob, value) in self.entries("files") {
            let whole = key(&["files", glob]);
            let pattern = PathGlob::parse(glob).map_err(|error| {
                self.unreadable(
                    &whole,
                    &error,
                    "name files such as migrations/**, **/*.pem, or ~/.netrc",
                )
            })?;
            let said: Vec<(KeyPath, PermissionAccess, &Value)> = match value {
                Value::Object(fields) => [PermissionAccess::Read, PermissionAccess::Write]
                    .into_iter()
                    .filter_map(|access| {
                        let value = fields.get(access.as_str())?;
                        Some((key(&["files", glob, access.as_str()]), access, value))
                    })
                    .collect(),
                plain => vec![(whole.clone(), PermissionAccess::Write, plain)],
            };
            if said.is_empty() {
                let shown = keys::display(&whole);
                return Err(located(
                    &self.origins,
                    &whole,
                    format!("{shown} says neither read nor write, so it would do nothing"),
                    format!("remove {shown}, or give it read, write, or both"),
                ));
            }
            for (key, access, value) in said {
                let file = GuardedFile {
                    rule: FileRule::new(pattern.clone(), access, self.verdict(&key, value)?),
                    source: self.source(&key),
                };
                files.push((key, file));
            }
        }
        Ok(files)
    }

    /// The entries of `browser.sites`, each with the key it is written at.
    pub(super) fn sites(&self) -> Result<Vec<(KeyPath, SiteRule)>, ConfigError> {
        let sites = self.value.pointer("/browser/sites");
        let sites = sites.and_then(Value::as_object).into_iter().flatten();
        sites
            .map(|(site, value)| {
                let key: KeyPath = ["browser", "sites", site].map(str::to_owned).into();
                let shown = keys::display(&key);
                if HostPort::parse(site).is_none() {
                    return Err(located(
                        &self.origins,
                        &key,
                        format!("{shown} does not name a site"),
                        "name a site such as example.com, *.example.com, or localhost:3000",
                    ));
                }
                let is_allowed = match value.as_str() {
                    Some("allow") => true,
                    Some("deny") => false,
                    _ => {
                        return Err(located(
                            &self.origins,
                            &key,
                            format!("{shown} is {value}, which is not allow or deny"),
                            format!("set {shown} to allow or deny"),
                        ));
                    }
                };
                Ok((key, SiteRule::new(site, is_allowed)))
            })
            .collect()
    }

    /// What the object at `permissions.<name>` holds.
    fn entries(&self, name: &str) -> impl Iterator<Item = (&String, &Value)> {
        self.value
            .get("permissions")
            .and_then(|permissions| permissions.get(name))
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
    }

    fn verdict(&self, key: &KeyPath, value: &Value) -> Result<PermissionVerdict, ConfigError> {
        value
            .as_str()
            .and_then(PermissionVerdict::parse)
            .ok_or_else(|| {
                let shown = keys::display(key);
                located(
                    &self.origins,
                    key,
                    format!("{shown} is {value}, which is not allow, ask, or deny"),
                    format!("set {shown} to allow, ask, or deny"),
                )
            })
    }

    fn unreadable(&self, key: &KeyPath, error: &Error, hint: &str) -> ConfigError {
        located(
            &self.origins,
            key,
            format!("{} cannot be read: {}", keys::display(key), error.message()),
            hint,
        )
    }

    fn source(&self, key: &KeyPath) -> Option<String> {
        self.origins.get(key).map(|file| file.display().to_string())
    }
}

fn rules<T>(entries: Vec<(KeyPath, T)>) -> Vec<T> {
    entries.into_iter().map(|(_, rule)| rule).collect()
}

/// The path of a key under `permissions`.
fn key(rest: &[&str]) -> KeyPath {
    std::iter::once("permissions")
        .chain(rest.iter().copied())
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests;
