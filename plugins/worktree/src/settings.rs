//! What `worktree` is configured with.

use std::path::{Path, PathBuf};

#[cfg(feature = "schema")]
use schemars::JsonSchema;
use serde::Deserialize;
use servo_agent_plugin_sdk::{Error, PluginConfig, Result, WORKTREES_DIR};

use crate::git;

/// The plugin id, which is also the config entry its settings live under.
pub const ID: &str = "worktree";

/// The leading path segment a worktree's name gets when `default_prefix` is unset.
const DEFAULT_PREFIX: &str = "agents";

fn default_prefix() -> String {
    DEFAULT_PREFIX.to_owned()
}

/// How many turns of a session the files are kept of when `snapshots` is unset.
const DEFAULT_SNAPSHOTS: usize = 100;

fn default_snapshots() -> usize {
    DEFAULT_SNAPSHOTS
}

/// The `worktree` block of the config, less the keys the host owns.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// Where worktrees are created, as `<root>/<repo>/<branch>`: an absolute path
    /// or one starting with `~/`. Unset means `<SERVO_HOME>/worktrees`.
    pub root: Option<String>,
    /// Give every new top-level session a worktree of its own, on its first
    /// prompt. Off by default: a person who never asked for checkouts gets none.
    pub auto: bool,
    /// The leading path segment every new worktree's name is given, typed or
    /// drawn, as `<prefix>/<name>`. Empty turns the prefix off.
    #[serde(default = "default_prefix")]
    pub default_prefix: String,
    /// For how many of its latest turns a session keeps the files as they were then, so
    /// that a fork can start with them. `0` keeps none.
    #[serde(default = "default_snapshots")]
    pub snapshots: usize,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            root: None,
            auto: false,
            default_prefix: default_prefix(),
            snapshots: default_snapshots(),
        }
    }
}

impl Settings {
    /// Read and check the plugin's settings.
    ///
    /// # Errors
    ///
    /// A setting of the wrong type, one the plugin does not have, a `root`
    /// that is empty or relative, or a `default_prefix` that is not a valid
    /// path and branch segment.
    pub fn read(config: &PluginConfig) -> Result<Self> {
        let settings: Self = config.parse()?;
        if let Some(root) = &settings.root {
            // A relative root would land somewhere different for every directory
            // a session starts in, so the checkouts of one repository would scatter.
            if !(root.starts_with('/') || root.starts_with("~/")) {
                return Err(Error::Invalid(format!(
                    "worktree.root is {root}, which is neither absolute nor under ~/"
                )));
            }
        }
        if !settings.default_prefix.is_empty() {
            git::validate_name(&settings.default_prefix)
                .map_err(|refusal| Error::Invalid(format!("worktree.default_prefix: {refusal}")))?;
        }
        Ok(settings)
    }

    /// The directory worktrees are created under.
    ///
    /// # Errors
    ///
    /// A `root` under `~/` when no home directory is known.
    pub fn root_dir(&self, home: Option<&Path>, servo_home: &Path) -> Result<PathBuf> {
        match self.root.as_deref() {
            None => Ok(servo_home.join(WORKTREES_DIR)),
            Some(root) => match root.strip_prefix("~/") {
                Some(rest) => home.map(|home| home.join(rest)).ok_or_else(|| {
                    Error::Invalid(format!(
                        "worktree.root is {root}, but no home directory is set to expand ~ in"
                    ))
                }),
                None => Ok(PathBuf::from(root)),
            },
        }
    }
}

#[cfg(test)]
mod tests;
