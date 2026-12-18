//! What `worktree` is configured with.

use std::path::{Path, PathBuf};

use serde::Deserialize;
use servo_agent_sdk::{Error, PluginConfig, Result};

/// The plugin id, which is also the config entry its settings live under.
pub const ID: &str = "worktree";

/// The directory under the Servo home that worktrees go in when `root` is unset.
const DEFAULT_ROOT: &str = "worktrees";

/// The `worktree` block of the config, less the keys the host owns.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// Where worktrees are created, as `<root>/<repo>/<name>`: an absolute path
    /// or one starting with `~/`. Unset means `<SERVO_HOME>/worktrees`.
    pub root: Option<String>,
    /// Give every new top-level session a worktree of its own, on its first
    /// prompt. Off by default: a person who never asked for checkouts gets none.
    pub auto: bool,
}

impl Settings {
    /// Read and check the plugin's settings.
    ///
    /// # Errors
    ///
    /// A setting of the wrong type, one the plugin does not have, or a `root`
    /// that is empty or relative.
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
