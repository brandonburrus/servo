//! What `worktree` is configured with.

use std::path::{Path, PathBuf};

use serde::Deserialize;
use servo_agent_sdk::{Error, PluginConfig, Result};

use crate::git;

/// The plugin id, which is also the config entry its settings live under.
pub const ID: &str = "worktree";

/// The directory under the Servo home that worktrees go in when `root` is unset.
const DEFAULT_ROOT: &str = "worktrees";

/// The leading path segment a drawn name gets when `default_prefix` is unset.
const DEFAULT_PREFIX: &str = "agents";

fn default_prefix() -> String {
    DEFAULT_PREFIX.to_owned()
}

/// The `worktree` block of the config, less the keys the host owns.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// Where worktrees are created, as `<root>/<repo>/<name>`: an absolute path
    /// or one starting with `~/`. Unset means `<SERVO_HOME>/worktrees`.
    pub root: Option<String>,
    /// Give every new top-level session a worktree of its own, on its first
    /// prompt. Off by default: a person who never asked for checkouts gets none.
    pub auto: bool,
    /// The leading path segment a drawn name is given, as `<prefix>/<name>`.
    /// Empty turns the prefix off. Read only when a worktree is made with no
    /// name of its own; it does nothing to one you name yourself.
    #[serde(default = "default_prefix")]
    pub default_prefix: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            root: None,
            auto: false,
            default_prefix: default_prefix(),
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
                    "worktree.root is `{root}`, which is neither absolute nor under `~/`"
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
            None => Ok(servo_home.join(DEFAULT_ROOT)),
            Some(root) => match root.strip_prefix("~/") {
                Some(rest) => home.map(|home| home.join(rest)).ok_or_else(|| {
                    Error::Invalid(format!(
                        "worktree.root is `{root}`, but no home directory is set to expand `~` in"
                    ))
                }),
                None => Ok(PathBuf::from(root)),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(settings: serde_json::Value) -> Result<Settings> {
        let serde_json::Value::Object(map) = settings else {
            panic!("settings are an object");
        };
        Settings::read(&PluginConfig::new(map))
    }

    #[test]
    fn nothing_configured_means_the_default_root_and_auto_off() {
        let settings = read(serde_json::json!({})).unwrap();
        assert_eq!(settings, Settings::default());
        assert_eq!(
            settings
                .root_dir(Some(Path::new("/home/me")), Path::new("/home/me/.servo"))
                .unwrap(),
            PathBuf::from("/home/me/.servo/worktrees")
        );
    }

    #[test]
    fn an_absolute_root_and_auto_are_read() {
        let settings = read(serde_json::json!({"root": "/srv/trees", "auto": true})).unwrap();
        assert!(settings.auto);
        assert_eq!(
            settings.root_dir(None, Path::new("/s")).unwrap(),
            PathBuf::from("/srv/trees")
        );
    }

    #[test]
    fn a_root_under_the_home_is_expanded() {
        let settings = read(serde_json::json!({"root": "~/trees"})).unwrap();
        assert_eq!(
            settings
                .root_dir(Some(Path::new("/home/me")), Path::new("/s"))
                .unwrap(),
            PathBuf::from("/home/me/trees")
        );
    }

    #[test]
    fn a_root_under_the_home_without_a_home_is_refused() {
        let settings = read(serde_json::json!({"root": "~/trees"})).unwrap();
        let error = settings.root_dir(None, Path::new("/s")).unwrap_err();
        assert!(error.to_string().contains("no home directory"), "{error}");
    }

    #[test]
    fn a_relative_or_empty_root_is_refused_naming_the_key() {
        for root in ["trees", "", "~", "~me/trees", "./trees"] {
            let error = read(serde_json::json!({ "root": root })).unwrap_err();
            assert!(
                error.to_string().contains("worktree.root"),
                "{root}: {error}"
            );
        }
    }

    #[test]
    fn an_unknown_key_or_a_wrong_type_is_refused() {
        assert!(read(serde_json::json!({"worktree_root": "/x"})).is_err());
        assert!(read(serde_json::json!({"auto": "yes"})).is_err());
    }
}

#[cfg(test)]
mod default_prefix_tests {
    use super::*;

    #[test]
    fn nothing_configured_means_the_default_prefix_is_agents() {
        let settings = Settings::default();
        assert_eq!(settings.default_prefix, "agents");
    }

    #[test]
    fn a_custom_prefix_is_read() {
        let map = serde_json::json!({"default_prefix": "ci"});
        let serde_json::Value::Object(map) = map else {
            panic!("an object");
        };
        let settings = Settings::read(&PluginConfig::new(map)).unwrap();
        assert_eq!(settings.default_prefix, "ci");
    }

    #[test]
    fn an_empty_prefix_turns_it_off_without_being_refused() {
        let map = serde_json::json!({"default_prefix": ""});
        let serde_json::Value::Object(map) = map else {
            panic!("an object");
        };
        let settings = Settings::read(&PluginConfig::new(map)).unwrap();
        assert_eq!(settings.default_prefix, "");
    }

    #[test]
    fn an_invalid_prefix_is_refused_naming_the_key() {
        for prefix in ["Agents", "agents/ci", "-x", "a b"] {
            let map = serde_json::json!({ "default_prefix": prefix });
            let serde_json::Value::Object(map) = map else {
                panic!("an object");
            };
            let error = Settings::read(&PluginConfig::new(map)).unwrap_err();
            assert!(
                error.to_string().contains("worktree.default_prefix"),
                "{prefix}: {error}"
            );
        }
    }
}
