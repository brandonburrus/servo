//! Repository context files: `AGENTS.md` and its relatives with what they import, plus the
//! rule files of Cursor, Copilot, and Claude Code, put in front of the model without a second tool.
//!
//! Root files and always-on rules ride in the system prompt. Files that only
//! matter in one place (a subdirectory's `AGENTS.md`, a rule scoped by `globs:`)
//! are attached to the output of the bash command that touched that place, the
//! first time it does. The only files read from outside the workspace root are the
//! user's own `AGENTS.md` and `CONTEXT.md` in the Servo home.

mod ahead;
mod files;
#[cfg(feature = "fuzz")]
pub mod fuzz_api;
mod gate;
mod hooks;
mod imports;
mod paths;
mod prompt;
mod rules;
mod sources;

use std::path::{Component, Path, PathBuf};

pub use ahead::look_ahead;

use crate::files::Limits;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

#[cfg(feature = "schema")]
use schemars::JsonSchema;
use serde::Deserialize;
use servo_agent_plugin_sdk::{
    ClosedFiles, ContextSources, Error, Manifest, Plugin, PluginConfig, Registry, Result,
};

/// The manifest id, and the top-level config key.
pub const PLUGIN_ID: &str = "context_files";

const DEFAULT_FILES: [&str; 7] = [
    "AGENTS.md",
    "CLAUDE.md",
    ".claude/CLAUDE.md",
    "CLAUDE.local.md",
    "GEMINI.md",
    "CONTEXT.md",
    ".github/copilot-instructions.md",
];
/// The user's own files in the Servo home, for every project. They are the user's
/// writing, so `files`, which a trusted project may set, does not name them.
pub(crate) const USER_FILES: [&str; 2] = ["AGENTS.md", "CONTEXT.md"];
/// One file's share of the prompt, in the spec's `bytes / 4` tokens.
pub(crate) const DEFAULT_MAX_TOKENS: usize = 3500;
/// The line bound: `AGENTS.md` sized files are cut by lines, not by tokens.
pub(crate) const DEFAULT_MAX_LINES: usize = 200;
const DEFAULT_RULE_DIRECTORY: &str = ".cursor/rules";
const DEFAULT_INSTRUCTION_DIRECTORY: &str = ".github/instructions";
const DEFAULT_CLAUDE_RULE_DIRECTORY: &str = ".claude/rules";

/// How many lines of `text` the model is shown when it is a file of the person's own, and how
/// many it has. The limits are those of the config, in tokens and lines, or the defaults.
#[must_use]
pub fn shown_lines(text: &str, tokens: Option<usize>, lines: Option<usize>) -> (u64, u64) {
    let limits = Limits::new(
        tokens.unwrap_or(DEFAULT_MAX_TOKENS),
        lines.unwrap_or(DEFAULT_MAX_LINES),
    );
    let total = files::lines_of(text.as_bytes());
    let shown = files::cap_of(text, limits, text.len() as u64, total);
    let shown = match shown.cut {
        None => total,
        Some(files::Cut::Lines { shown, .. }) => shown,
        // Not even the whole first line.
        Some(files::Cut::Bytes { .. }) => 0,
    };
    (shown, total)
}

/// What a rule file says without its front matter, or `None` when that sets `key`, which
/// limits it to some files, or cannot be read.
#[must_use]
pub fn unlimited_rule<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let (fields, body) = rules::front_matter(text).ok()?;
    (!fields.contains_key(key)).then_some(body)
}

/// The plugin, for the CLI composition root.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    Arc::new(ContextFiles)
}

#[derive(Clone, Copy, Debug)]
struct ContextFiles;

#[async_trait::async_trait]
impl Plugin for ContextFiles {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            PLUGIN_ID,
            env!("CARGO_PKG_VERSION"),
            "Reads AGENTS.md and rule files into the system prompt.",
        )
    }

    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        for key in ["rule_files", "instruction_files", "claude_rules"] {
            if let Some(value) = config.settings().get(key)
                && !value.is_object()
            {
                return Err(Error::Invalid(format!(
                    "context_files.{key} is {value}, which is not an object of settings"
                )));
            }
        }
        let host = config.host();
        let is_chat = host.is_chat();
        let mut config = Config::resolve(config.parse::<Settings>()?)?;
        config.home = host.home().map(Path::to_path_buf);
        config.closed = host.extension::<ClosedFiles>().cloned();
        if is_chat {
            config.leave_out_workspace();
        }
        let config = Arc::new(config);
        if !is_chat {
            registry.service::<dyn ContextSources>(Arc::new(sources::Sources(Arc::clone(&config))));
        }
        registry.prompt(Arc::new(prompt::RootFiles {
            config: Arc::clone(&config),
            servo_home: host.servo_home().map(Path::to_path_buf),
        }));
        if config.has_rules() {
            registry.prompt(Arc::new(prompt::Rules(Arc::clone(&config))));
        }
        if config.read_nested || config.has_rules() {
            registry.hook_model_request(Arc::new(hooks::Resync));
            registry.hook_tool_before(Arc::new(hooks::Track {
                home: host.home().map(Path::to_path_buf),
            }));
            registry.hook_tool_after(Arc::new(hooks::Attach(config)));
        }
        Ok(())
    }

    #[cfg(feature = "schema")]
    fn config_schema(&self) -> Option<serde_json::Value> {
        Some(servo_agent_plugin_sdk::settings_schema::<Settings>())
    }
}

/// The `context_files` block as written. Every key is optional.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[serde(default, deny_unknown_fields)]
struct Settings {
    /// Root context files, relative to the workspace root. Replaces the default list.
    files: Option<Vec<String>>,
    /// Read a subdirectory's context files when a command works there. Default: true.
    read_nested: Option<bool>,
    /// The most of one file that is read, in estimated tokens. Default: 3500.
    #[cfg_attr(feature = "schema", schemars(range(min = 1)))]
    max_context_read_tokens: Option<usize>,
    /// The most lines of one file that are read. Default: 200.
    #[cfg_attr(feature = "schema", schemars(range(min = 1)))]
    max_context_read_lines: Option<usize>,
    /// Cursor-style rule files. Their folders default to `.cursor/rules`.
    rule_files: Directories,
    /// Copilot-style instruction files. Their folders default to
    /// `.github/instructions`.
    instruction_files: Directories,
    /// Rule files of Claude Code. Their folders default to `.claude/rules`.
    claude_rules: Directories,
}

/// A `{ enabled, directories }` block.
#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[serde(default, deny_unknown_fields)]
struct Directories {
    /// Whether these files are read. Default: true.
    enabled: bool,
    /// Folders inside the workspace to read them from. Replaces the default.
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

fn default_files() -> Vec<String> {
    DEFAULT_FILES.map(str::to_owned).to_vec()
}

/// The entries of `files` that can also sit in a subdirectory.
fn nested_names(files: &[String]) -> Vec<String> {
    let names = files.iter().filter(|file| !file.contains('/'));
    names.cloned().collect()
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
    pub(crate) claude_rule_directories: Vec<String>,
    /// The user's home, where a path with `~` starts.
    pub(crate) home: Option<PathBuf>,
    /// What no context file may bring in, by its name or through a link or an import.
    pub(crate) closed: Option<ClosedFiles>,
    /// Rules already read for a workspace root under this registered configuration.
    pub(crate) rules_cache: Mutex<HashMap<PathBuf, Arc<crate::prompt::LoadedRules>>>,
}

impl Config {
    fn resolve(settings: Settings) -> Result<Self> {
        let files = settings.files.unwrap_or_else(default_files);
        for file in &files {
            check_relative("files", file)?;
        }
        let nested_names = nested_names(&files);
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
            claude_rule_directories: settings
                .claude_rules
                .resolve("claude_rules", DEFAULT_CLAUDE_RULE_DIRECTORY)?,
            home: None,
            closed: None,
            rules_cache: Mutex::new(HashMap::new()),
        })
    }

    /// Read only the user's own files. In the folder of a chat, a command wrote whatever is there.
    fn leave_out_workspace(&mut self) {
        self.files.clear();
        self.nested_names.clear();
        self.read_nested = false;
        self.rule_directories.clear();
        self.instruction_directories.clear();
        self.claude_rule_directories.clear();
    }

    pub(crate) fn has_rules(&self) -> bool {
        !self.rule_directories.is_empty()
            || !self.instruction_directories.is_empty()
            || !self.claude_rule_directories.is_empty()
    }
}

/// A limit of zero would show the model nothing and say nothing about why.
fn at_least_one(key: &str, value: usize) -> Result<usize> {
    if value == 0 {
        return Err(Error::Invalid(format!(
            "plugin settings: {key} must be at least 1"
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
            "plugin settings: {key} entry {value} must be a path inside the workspace"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
