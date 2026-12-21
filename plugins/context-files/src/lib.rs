//! Repository context files: `AGENTS.md` and its relatives, plus Cursor-style and
//! Copilot-style rule files, put in front of the model without a second tool.
//!
//! Root files and always-on rules ride in the system prompt. Files that only
//! matter in one place (a subdirectory's `AGENTS.md`, a rule scoped by `globs:`)
//! are attached to the output of the bash command that touched that place, the
//! first time it does. Nothing here reads outside the workspace root.

mod files;
mod hooks;
mod paths;
mod prompt;
mod rules;

use std::path::{Component, Path};

use crate::files::Limits;
use std::sync::Arc;

use serde::Deserialize;
use servo_agent_sdk::{Error, Manifest, Plugin, PluginConfig, Registry, Result};

/// The manifest id, and the top-level config key.
pub const PLUGIN_ID: &str = "context_files";

const DEFAULT_FILES: [&str; 5] = [
    "AGENTS.md",
    "CLAUDE.md",
    "GEMINI.md",
    "CONTEXT.md",
    ".github/copilot-instructions.md",
];
/// One file's share of the prompt, in the spec's `bytes / 4` tokens.
pub(crate) const DEFAULT_MAX_TOKENS: usize = 1500;
/// A second bound for files of very short lines, which few tokens can still make long.
pub(crate) const DEFAULT_MAX_LINES: usize = 300;
const DEFAULT_RULE_DIRECTORY: &str = ".cursor/rules";
const DEFAULT_INSTRUCTION_DIRECTORY: &str = ".github/instructions";

/// The plugin, for the CLI composition root.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    Arc::new(ContextFiles)
}

#[derive(Clone, Copy, Debug)]
struct ContextFiles;

impl Plugin for ContextFiles {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            PLUGIN_ID,
            env!("CARGO_PKG_VERSION"),
            "Repository context files and rule files in the prompt",
        )
    }

    fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        for key in ["rule_files", "instruction_files"] {
            if let Some(value) = config.settings().get(key)
                && !value.is_object()
            {
                return Err(Error::Invalid(format!(
                    "context_files.{key} is {value}, which is not an object of settings"
                )));
            }
        }
        let host = config.host();
        let config = Arc::new(Config::resolve(config.parse::<Settings>()?)?);
        registry.prompt(Arc::new(prompt::RootFiles(Arc::clone(&config))));
        if config.has_rules() {
            registry.prompt(Arc::new(prompt::Rules(Arc::clone(&config))));
        }
        if config.read_nested || config.has_rules() {
            registry.hook(Arc::new(hooks::Resync));
            registry.hook(Arc::new(hooks::Track {
                home: host.home().map(Path::to_path_buf),
            }));
            registry.hook(Arc::new(hooks::Attach(config)));
        }
        Ok(())
    }
}

/// The `context_files` block as written. Every key is optional.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    files: Option<Vec<String>>,
    read_nested: Option<bool>,
    max_context_read_tokens: Option<usize>,
    max_context_read_lines: Option<usize>,
    rule_files: Directories,
    instruction_files: Directories,
}

/// A `{ enabled, directories }` block.
#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Directories {
    enabled: bool,
    directories: Option<Vec<String>>,
}

impl Default for Directories {
    fn default() -> Self {
        Self {
            enabled: true,
            directories: None,
        }
    }
}

impl Directories {
    /// The directories to read: none when disabled, the default when unset.
    fn resolve(self, name: &str, default: &str) -> Result<Vec<String>> {
        if !self.enabled {
            return Ok(Vec::new());
        }
        let directories = self.directories.unwrap_or_else(|| vec![default.to_owned()]);
        for directory in &directories {
            check_relative(&format!("{name}.directories"), directory)?;
        }
        Ok(directories)
    }
}

/// Settings after defaults and validation.
#[derive(Debug)]
pub(crate) struct Config {
    /// Root context files, relative to the workspace root.
    pub(crate) files: Vec<String>,
    /// The entries of `files` with no `/`: the names that can also sit in a subdirectory.
    pub(crate) nested_names: Vec<String>,
    pub(crate) read_nested: bool,
    /// How much of any one file is read into the prompt or an attachment.
    pub(crate) limits: Limits,
    pub(crate) rule_directories: Vec<String>,
    pub(crate) instruction_directories: Vec<String>,
}

impl Config {
    fn resolve(settings: Settings) -> Result<Self> {
        let files = settings.files.unwrap_or_else(|| {
            DEFAULT_FILES
                .iter()
                .map(|name| (*name).to_owned())
                .collect()
        });
        for file in &files {
            check_relative("files", file)?;
        }
        let nested_names = files
            .iter()
            .filter(|file| !file.contains('/'))
            .cloned()
            .collect();
        let tokens = at_least_one(
            "max_context_read_tokens",
            settings
                .max_context_read_tokens
                .unwrap_or(DEFAULT_MAX_TOKENS),
        )?;
        let lines = at_least_one(
            "max_context_read_lines",
            settings.max_context_read_lines.unwrap_or(DEFAULT_MAX_LINES),
        )?;
        Ok(Self {
            files,
            nested_names,
            read_nested: settings.read_nested.unwrap_or(true),
            limits: Limits::new(tokens, lines),
            rule_directories: settings
                .rule_files
                .resolve("rule_files", DEFAULT_RULE_DIRECTORY)?,
            instruction_directories: settings
                .instruction_files
                .resolve("instruction_files", DEFAULT_INSTRUCTION_DIRECTORY)?,
        })
    }

    pub(crate) fn has_rules(&self) -> bool {
        !self.rule_directories.is_empty() || !self.instruction_directories.is_empty()
    }
}

/// A limit of zero would show the model nothing and say nothing about why.
fn at_least_one(key: &str, value: usize) -> Result<usize> {
    if value == 0 {
        return Err(Error::Invalid(format!(
            "plugin settings: `{key}` must be at least 1"
        )));
    }
    Ok(value)
}

/// A configured path must stay inside the workspace: it names a file the model is
/// told to trust, so `..` or an absolute path would let a config entry pull in
/// any file the user can read.
fn check_relative(key: &str, value: &str) -> Result<()> {
    let path = Path::new(value);
    let escapes = value.is_empty()
        || path.is_absolute()
        || path
            .components()
            .any(|part| matches!(part, Component::ParentDir | Component::Prefix(_)));
    if escapes {
        return Err(Error::Invalid(format!(
            "plugin settings: `{key}` entry `{value}` must be a path inside the workspace"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn config(value: Value) -> PluginConfig {
        match value {
            Value::Object(map) => PluginConfig::new(map),
            _ => PluginConfig::default(),
        }
    }

    fn registered(value: Value) -> Result<servo_agent_sdk::Contributions> {
        let mut registry = Registry::new(PLUGIN_ID);
        ContextFiles.register(&mut registry, &config(value))?;
        Ok(registry.into_contributions())
    }

    #[test]
    fn the_id_is_a_valid_underscore_id() {
        assert!(Manifest::is_valid_id(PLUGIN_ID));
        assert_eq!(ContextFiles.manifest().id, PLUGIN_ID);
    }

    #[test]
    fn defaults_load_the_five_files_and_both_rule_directories() {
        let resolved = Config::resolve(Settings::default()).unwrap();
        assert_eq!(resolved.files, DEFAULT_FILES);
        assert_eq!(
            resolved.nested_names,
            ["AGENTS.md", "CLAUDE.md", "GEMINI.md", "CONTEXT.md"]
        );
        assert!(resolved.read_nested);
        assert_eq!(resolved.limits, Limits::new(1500, 300));
        assert_eq!(resolved.limits.bytes, 6000);
        assert_eq!(resolved.rule_directories, [".cursor/rules"]);
        assert_eq!(resolved.instruction_directories, [".github/instructions"]);
    }

    #[test]
    fn a_default_registration_contributes_two_prompt_blocks_and_two_hooks() {
        let contributions = registered(json!({})).unwrap();
        let ids: Vec<&str> = contributions
            .prompts()
            .iter()
            .map(|prompt| prompt.contribution().id())
            .collect();
        assert_eq!(ids, ["files", "rules"]);
        assert_eq!(contributions.hooks().len(), 3);
    }

    #[test]
    fn turning_everything_off_leaves_only_the_root_block() {
        let contributions = registered(json!({
            "read_nested": false,
            "rule_files": { "enabled": false },
            "instruction_files": { "enabled": false },
        }))
        .unwrap();
        assert_eq!(contributions.prompts().len(), 1);
        assert!(contributions.hooks().is_empty());
    }

    #[test]
    fn a_listed_value_replaces_the_default_and_a_partial_block_keeps_the_rest() {
        let resolved = Config::resolve(
            serde_json::from_value(json!({
                "files": ["NOTES.md", "docs/RULES.md"],
                "rule_files": { "directories": ["rules"] },
            }))
            .unwrap(),
        )
        .unwrap();
        assert_eq!(resolved.files, ["NOTES.md", "docs/RULES.md"]);
        assert_eq!(resolved.nested_names, ["NOTES.md"]);
        assert_eq!(resolved.rule_directories, ["rules"]);
        assert_eq!(resolved.instruction_directories, [".github/instructions"]);
    }

    #[test]
    fn an_unknown_key_is_refused_at_every_level() {
        for bad in [
            json!({ "nested": true }),
            json!({ "rule_files": { "dirs": [] } }),
            json!({ "instruction_files": { "enable": true } }),
        ] {
            let error = registered(bad).unwrap_err().to_string();
            assert!(error.contains("plugin settings"), "{error}");
        }
    }

    #[test]
    fn the_read_limits_are_configurable_and_must_be_positive() {
        let resolved = Config::resolve(
            serde_json::from_value(json!({
                "max_context_read_tokens": 100,
                "max_context_read_lines": 10,
            }))
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            resolved.limits,
            Limits {
                bytes: 400,
                lines: 10
            }
        );
        for bad in [
            json!({ "max_context_read_tokens": 0 }),
            json!({ "max_context_read_lines": 0 }),
        ] {
            let error = registered(bad).unwrap_err().to_string();
            assert!(error.contains("must be at least 1"), "{error}");
        }
        let error = registered(json!({ "max_context_read_tokens": -5 }))
            .unwrap_err()
            .to_string();
        assert!(error.contains("plugin settings"), "{error}");
    }

    #[test]
    fn directory_settings_must_be_objects() {
        for bad in [
            json!({ "rule_files": [false] }),
            json!({ "instruction_files": [{ "enabled": false }] }),
        ] {
            let error = registered(bad).unwrap_err().to_string();
            assert!(error.contains("is not an object"), "{error}");
        }
    }

    #[test]
    fn paths_that_leave_the_workspace_are_refused() {
        for bad in [
            json!({ "files": ["../outside.md"] }),
            json!({ "files": ["/etc/passwd"] }),
            json!({ "files": [""] }),
            json!({ "rule_files": { "directories": ["a/../../b"] } }),
        ] {
            let error = registered(bad).unwrap_err().to_string();
            assert!(error.contains("inside the workspace"), "{error}");
        }
    }
}
