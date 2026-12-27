//! The owner's own rules, as their config file holds them.

use std::sync::Arc;

use serde_json::{Map, Value};
use servo_agent_sdk::{
    CommandGlob, ConfigAdmin, ConfigChange, PathGlob, PermissionAccess, PermissionEntry,
    PermissionPattern, PermissionVerdict, Result, SessionHandle,
};

const COMMANDS: &str = "permissions.commands";
const FILES: &str = "permissions.files";

/// What a project's own config files are called, whose rules are not the owner's.
const PROJECT_FILE: &str = ".servo";

/// The rules in the owner's config file.
#[derive(Clone, Debug, Default)]
pub(super) struct Owned {
    commands: Map<String, Value>,
    files: Map<String, Value>,
}

impl Owned {
    pub(super) async fn read(config: &dyn ConfigAdmin) -> Result<Self> {
        let table = |value| match value {
            Some(Value::Object(table)) => table,
            _ => Map::new(),
        };
        Ok(Self {
            commands: table(config.config_get(COMMANDS).await?),
            files: table(config.config_get(FILES).await?),
        })
    }

    /// Whether the owner's file has a rule for `pattern`.
    pub(super) fn has(&self, pattern: &PermissionPattern) -> bool {
        self.key(pattern).is_some()
    }

    /// Whether `entry` is that rule, and not one with the same glob somewhere else.
    pub(super) fn holds(&self, entry: &PermissionEntry) -> bool {
        let elsewhere = entry.source.as_deref().is_some_and(|source| {
            let name = source.rsplit(['/', '\\']).next().unwrap_or(source);
            name == "-c" || name.starts_with(PROJECT_FILE)
        });
        !elsewhere && self.has(&entry.pattern)
    }

    /// The glob as the file spells it, which can have other spaces.
    fn key(&self, pattern: &PermissionPattern) -> Option<&str> {
        match pattern.access {
            None => self.commands.keys().find(|key| {
                CommandGlob::parse(key).is_ok_and(|glob| glob.as_str() == pattern.pattern)
            }),
            Some(access) => self
                .files
                .iter()
                .find(|(key, value)| {
                    same_file(key, &pattern.pattern)
                        && accesses(value).contains_key(access.as_str())
                })
                .map(|(key, _)| key),
        }
        .map(String::as_str)
    }

    /// The file's entry for the files of `pattern`, whatever use it is about.
    fn files_entry(&self, pattern: &str) -> Option<(&String, &Value)> {
        self.files.iter().find(|(key, _)| same_file(key, pattern))
    }

    /// Have the owner's file say `verdict` of `pattern`, or nothing.
    pub(super) async fn write(
        &self,
        config: &dyn ConfigAdmin,
        session: &Arc<dyn SessionHandle>,
        pattern: &PermissionPattern,
        verdict: Option<PermissionVerdict>,
    ) -> Result<ConfigChange> {
        let Some(access) = pattern.access else {
            let glob = self.key(pattern).unwrap_or(&pattern.pattern);
            let key = format!("{COMMANDS}.{}", quoted(glob));
            return match verdict {
                Some(verdict) => {
                    config
                        .config_set_for_session(session, &key, verdict.as_str())
                        .await
                }
                None => config.config_unset_for_session(session, &key).await,
            };
        };
        let there = self.files_entry(&pattern.pattern);
        let glob = there.map_or(pattern.pattern.as_str(), |(key, _)| key);
        let key = format!("{FILES}.{}", quoted(glob));
        let mut uses = there.map(|(_, value)| accesses(value)).unwrap_or_default();
        match verdict {
            Some(verdict) => uses.insert(access.as_str().to_owned(), verdict.as_str().into()),
            None => uses.remove(access.as_str()),
        };
        if uses.is_empty() {
            return config.config_unset_for_session(session, &key).await;
        }
        let value = Value::Object(uses).to_string();
        config.config_set_for_session(session, &key, &value).await
    }
}

/// Whether two globs name the same files. The end of a folder says nothing.
fn same_file(one: &str, other: &str) -> bool {
    one.trim_end_matches('/') == other.trim_end_matches('/')
}

/// What a file's entry says of each use. A plain verdict is about changing it.
fn accesses(value: &Value) -> Map<String, Value> {
    match value {
        Value::Object(uses) => uses.clone(),
        verdict => Map::from_iter([("write".to_owned(), verdict.clone())]),
    }
}

/// `text` as a part of a key: a JSON string, which can hold spaces and dots.
fn quoted(text: &str) -> String {
    Value::String(text.to_owned()).to_string()
}

/// The pattern a person means by `text`, for a command or for that use of files.
pub(super) fn typed(text: &str, access: Option<PermissionAccess>) -> Result<PermissionPattern> {
    let text = text.trim();
    let Some(access) = access else {
        let glob = CommandGlob::parse(text)?;
        return Ok(PermissionPattern::command(glob.as_str()));
    };
    // A name alone is one anywhere in the project.
    let name = text.trim_end_matches('/');
    let anywhere = !name.is_empty() && !name.contains('/') && !name.starts_with('~');
    let glob = match anywhere && name != "**" {
        true => format!("**/{name}"),
        false if name.is_empty() => text.to_owned(),
        false => name.to_owned(),
    };
    let glob = PathGlob::parse(&glob)?;
    Ok(PermissionPattern::file(glob.as_str(), access))
}
