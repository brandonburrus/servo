//! The `skills` config entry, resolved against the session's workspace.

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

#[cfg(feature = "schema")]
use schemars::JsonSchema;
use serde::Deserialize;
use servo_agent_sdk::packages::{Package, Packages};
use servo_agent_sdk::{Error, PluginConfig, Result, joined};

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
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Settings {
    /// Folders of skills for every project, absolute or under `~/`, searched in
    /// order. Replaces the default list; `[]` turns the scope off.
    global_dirs: Option<Vec<String>>,
    /// Folders of skills within a project, relative to its root. Replaces the
    /// default list; `[]` turns the scope off.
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
    /// The Agent Plugins that bring skills or commands.
    pub(crate) packages: Vec<Arc<Package>>,
    /// Entries that could not be used here, one line each.
    pub(crate) warnings: Vec<String>,
}

impl Dirs {
    /// Read the settings and place every directory in this session's workspace.
    pub(crate) fn resolve(config: &PluginConfig) -> Result<Self> {
        let settings: Settings = config.parse()?;
        let host = config.host();
        let mut homeless = Vec::new();

        let global = match settings.global_dirs {
            Some(entries) => {
                let mut dirs = Vec::new();
                for entry in &entries {
                    if let Some(dir) = global_entry(entry, host.home(), &mut homeless)? {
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
            packages: Packages::of(host).cloned().map(Arc::new).collect(),
            warnings: without_home(&homeless).into_iter().collect(),
        })
    }
}

impl Dirs {
    /// The one folder `dir`, which whoever names it vouches for.
    pub(crate) fn only(dir: PathBuf) -> Self {
        Self {
            global: vec![dir],
            project: Vec::new(),
            project_root: None,
            project_trusted: false,
            packages: Vec::new(),
            warnings: Vec::new(),
        }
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

/// What to say of the `global_dirs` entries that need a home there is none of.
fn without_home(entries: &[String]) -> Option<String> {
    let (entry, was) = match entries.len() {
        0 => return None,
        1 => ("entry", "was"),
        _ => ("entries", "were"),
    };
    Some(format!(
        "skills.global_dirs {entry} {} {was} skipped: this session has no home directory to \
         resolve ~/ against",
        joined(entries)
    ))
}

/// One `global_dirs` entry: absolute, or `~/` under the user's home.
///
/// A `~/` entry on a host that has no home is put in `homeless`, to be warned of rather than
/// refused: the config is right, and it is the environment that cannot answer.
fn global_entry(
    entry: &str,
    home: Option<&Path>,
    homeless: &mut Vec<String>,
) -> Result<Option<PathBuf>> {
    if let Some(rest) = entry.strip_prefix("~/") {
        if rest.is_empty() {
            return Err(unusable(
                "global_dirs",
                entry,
                "names no directory under ~/",
            ));
        }
        return Ok(match home {
            Some(home) => Some(home.join(rest)),
            None => {
                homeless.push(entry.to_owned());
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
        "must be an absolute path or start with ~/",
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
            "must stay inside the project root, so it cannot use ..",
        ));
    }
    Ok(path.to_path_buf())
}

fn unusable(key: &str, entry: &str, why: &str) -> Error {
    Error::Invalid(format!("plugin settings: {key} entry {entry} {why}"))
}

#[cfg(test)]
mod tests;
