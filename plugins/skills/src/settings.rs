//! The `skills` config entry, resolved against the session's workspace.

use std::path::{Component, Path, PathBuf};

use serde::Deserialize;
use servo_agent_sdk::{Error, PluginConfig, Result};

/// The tool directories searched, in precedence order. Each holds `skills/`.
///
/// They are the places other agents keep skills, so a library written for one of
/// them loads here with no configuration. The first is Servo's own.
const PREFIXES: [&str; 9] = [
    ".servo", ".agents", ".claude", ".pi", ".codex", ".gemini", ".github", ".copilot", ".cursor",
];

/// The directory under each prefix that holds the skills.
const SKILLS_DIR: &str = "skills";

/// What `skills` may say in config. A list that is present replaces the default,
/// and an empty one turns that scope off.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    global_dirs: Option<Vec<String>>,
    project_dirs: Option<Vec<String>>,
}

/// Where to look for skills in one session.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Dirs {
    /// User-wide directories, highest precedence first.
    pub(crate) global: Vec<PathBuf>,
    /// The project's directories, already joined to its root, highest first.
    /// Empty when the host named no project.
    pub(crate) project: Vec<PathBuf>,
    /// The project root, for naming it when its skills are withheld.
    pub(crate) project_root: Option<PathBuf>,
    /// Whether the project's own files may register skills.
    pub(crate) project_trusted: bool,
    /// Entries that could not be used here, one line each.
    pub(crate) warnings: Vec<String>,
}

impl Dirs {
    /// Read the settings and place every directory in this session's workspace.
    pub(crate) fn resolve(config: &PluginConfig) -> Result<Self> {
        let settings: Settings = config.parse()?;
        let host = config.host();
        let mut warnings = Vec::new();

        let global = match settings.global_dirs {
            Some(entries) => {
                let mut dirs = Vec::new();
                for entry in &entries {
                    if let Some(dir) = global_entry(entry, host.home(), &mut warnings)? {
                        dirs.push(dir);
                    }
                }
                dirs
            }
            None => default_global(host.servo_home(), host.home()),
        };

        let relative = match settings.project_dirs {
            Some(entries) => entries
                .iter()
                .map(|entry| project_entry(entry))
                .collect::<Result<Vec<_>>>()?,
            None => PREFIXES
                .iter()
                .map(|prefix| Path::new(prefix).join(SKILLS_DIR))
                .collect(),
        };
        let project_root = host.project_root().map(Path::to_path_buf);
        let project = match &project_root {
            Some(root) => relative.iter().map(|dir| root.join(dir)).collect(),
            None => Vec::new(),
        };

        Ok(Self {
            global,
            project,
            project_root,
            project_trusted: host.project_trusted(),
            warnings,
        })
    }
}

fn default_global(servo_home: Option<&Path>, home: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    // Servo's own home may be relocated by `SERVO_HOME`, so it is not `~/.servo`
    // spelled out.
    if let Some(servo_home) = servo_home {
        dirs.push(servo_home.join(SKILLS_DIR));
    }
    if let Some(home) = home {
        dirs.extend(
            PREFIXES
                .iter()
                .skip(1)
                .map(|prefix| home.join(prefix).join(SKILLS_DIR)),
        );
    }
    dirs
}

/// One `global_dirs` entry: absolute, or `~/` under the user's home.
///
/// A `~/` entry on a host that has no home is skipped with a warning rather than
/// refused: the config is right, and it is the environment that cannot answer.
fn global_entry(
    entry: &str,
    home: Option<&Path>,
    warnings: &mut Vec<String>,
) -> Result<Option<PathBuf>> {
    if let Some(rest) = entry.strip_prefix("~/") {
        if rest.is_empty() {
            return Err(unusable(
                "global_dirs",
                entry,
                "names no directory under `~/`",
            ));
        }
        return Ok(match home {
            Some(home) => Some(home.join(rest)),
            None => {
                warnings.push(format!(
                    "`skills.global_dirs` entry `{entry}` was skipped: this session has no home \
                     directory to resolve `~/` against"
                ));
                None
            }
        });
    }
    if Path::new(entry).is_absolute() {
        return Ok(Some(PathBuf::from(entry)));
    }
    Err(unusable(
        "global_dirs",
        entry,
        "must be an absolute path or start with `~/`",
    ))
}

/// One `project_dirs` entry: a path under the project root that cannot leave it.
fn project_entry(entry: &str) -> Result<PathBuf> {
    let path = Path::new(entry);
    if entry.trim().is_empty() {
        return Err(unusable("project_dirs", entry, "is empty"));
    }
    if path.has_root() || path.is_absolute() {
        return Err(unusable(
            "project_dirs",
            entry,
            "must be relative to the project root",
        ));
    }
    if path
        .components()
        .any(|component| !matches!(component, Component::Normal(_) | Component::CurDir))
    {
        return Err(unusable(
            "project_dirs",
            entry,
            "must stay inside the project root, so it cannot use `..`",
        ));
    }
    Ok(path.to_path_buf())
}

fn unusable(key: &str, entry: &str, why: &str) -> Error {
    Error::Invalid(format!("plugin settings: `{key}` entry `{entry}` {why}"))
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use servo_agent_sdk::HostContext;

    use super::*;

    fn config(settings: serde_json::Value, host: HostContext) -> PluginConfig {
        PluginConfig::new(settings.as_object().cloned().unwrap()).with_host(host)
    }

    fn host() -> HostContext {
        HostContext::new()
            .with_cwd("/repo/sub")
            .with_project("/repo", true)
            .with_home("/home/u")
            .with_servo_home("/srv/servo")
    }

    #[test]
    fn the_defaults_search_servo_first_then_the_other_tools() {
        let dirs = Dirs::resolve(&config(json!({}), host())).unwrap();
        let global: Vec<&str> = dirs.global.iter().map(|d| d.to_str().unwrap()).collect();
        assert_eq!(
            global,
            [
                "/srv/servo/skills",
                "/home/u/.agents/skills",
                "/home/u/.claude/skills",
                "/home/u/.pi/skills",
                "/home/u/.codex/skills",
                "/home/u/.gemini/skills",
                "/home/u/.github/skills",
                "/home/u/.copilot/skills",
                "/home/u/.cursor/skills",
            ]
        );
        let project: Vec<&str> = dirs.project.iter().map(|d| d.to_str().unwrap()).collect();
        assert_eq!(project.len(), 9);
        assert_eq!(project[0], "/repo/.servo/skills");
        assert_eq!(project[1], "/repo/.agents/skills");
        assert_eq!(project[8], "/repo/.cursor/skills");
        assert_eq!(dirs.project_root.as_deref(), Some(Path::new("/repo")));
        assert!(dirs.project_trusted);
        assert!(dirs.warnings.is_empty());
    }

    #[test]
    fn a_host_with_no_locations_searches_nowhere() {
        let dirs = Dirs::resolve(&config(json!({}), HostContext::new())).unwrap();
        assert!(dirs.global.is_empty());
        assert!(dirs.project.is_empty());
        assert!(!dirs.project_trusted, "nothing is trusted by default");
    }

    #[test]
    fn a_configured_list_replaces_the_default() {
        let settings = json!({
            "global_dirs": ["~/team-skills", "/opt/skills"],
            "project_dirs": ["tools/skills", "./more"],
        });
        let dirs = Dirs::resolve(&config(settings, host())).unwrap();
        assert_eq!(
            dirs.global,
            [
                PathBuf::from("/home/u/team-skills"),
                PathBuf::from("/opt/skills")
            ]
        );
        assert_eq!(
            dirs.project,
            [
                PathBuf::from("/repo/tools/skills"),
                PathBuf::from("/repo/./more")
            ]
        );
    }

    #[test]
    fn an_empty_list_turns_its_scope_off() {
        let settings = json!({ "global_dirs": [], "project_dirs": [] });
        let dirs = Dirs::resolve(&config(settings, host())).unwrap();
        assert!(dirs.global.is_empty());
        assert!(dirs.project.is_empty());
    }

    #[test]
    fn a_global_entry_must_be_absolute_or_under_home() {
        let error =
            Dirs::resolve(&config(json!({ "global_dirs": ["skills"] }), host())).unwrap_err();
        let said = error.to_string();
        assert!(said.contains("`global_dirs` entry `skills`"), "{said}");
        assert!(said.contains("absolute path or start with `~/`"), "{said}");
    }

    #[test]
    fn a_bare_tilde_slash_names_no_directory() {
        let error = Dirs::resolve(&config(json!({ "global_dirs": ["~/"] }), host())).unwrap_err();
        assert!(error.to_string().contains("names no directory"), "{error}");
    }

    #[test]
    fn a_home_entry_without_a_home_is_skipped_and_said() {
        let settings = json!({ "global_dirs": ["~/skills", "/opt/skills"] });
        let dirs = Dirs::resolve(&config(settings, HostContext::new())).unwrap();
        assert_eq!(dirs.global, [PathBuf::from("/opt/skills")]);
        assert_eq!(dirs.warnings.len(), 1);
        assert!(
            dirs.warnings[0].contains("`~/skills`"),
            "{:?}",
            dirs.warnings
        );
    }

    #[test]
    fn a_project_entry_cannot_leave_the_project() {
        for entry in ["../skills", "a/../../b", "/etc/skills", "", "  "] {
            let settings = json!({ "project_dirs": [entry] });
            let error = Dirs::resolve(&config(settings, host())).unwrap_err();
            assert!(
                error.to_string().contains("`project_dirs` entry"),
                "{entry:?}: {error}"
            );
        }
    }

    #[test]
    fn an_unknown_key_is_refused() {
        let error = Dirs::resolve(&config(json!({ "dirs": [] }), host())).unwrap_err();
        assert!(error.to_string().contains("dirs"), "{error}");
    }

    #[test]
    fn a_list_of_the_wrong_type_is_refused() {
        let error = Dirs::resolve(&config(json!({ "global_dirs": "~/x" }), host())).unwrap_err();
        assert!(error.to_string().contains("plugin settings"), "{error}");
    }

    #[test]
    fn an_untrusted_project_is_still_located() {
        let host = HostContext::new().with_project("/repo", false);
        let dirs = Dirs::resolve(&config(json!({}), host)).unwrap();
        assert!(!dirs.project_trusted);
        assert_eq!(dirs.project.len(), 9, "so its skills can be counted");
    }
}
