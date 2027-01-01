//! The `agents` config entry, resolved against the session's workspace.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

#[cfg(feature = "schema")]
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::Deserialize;
use serde_json::Value;
use servo_agent_plugin_sdk::packages::{Package, Packages};
use servo_agent_plugin_sdk::{
    AGENT_DEFINITION_PARENTS, AgentProgram, Error, HostContext, PluginConfig, Result, SpendLimits,
    joined,
};

use crate::program::{Program, ProgramSettings, read_settings};
use crate::{PLUGIN_ID, limits};

/// The directory under each prefix that holds the definitions.
const AGENTS_DIR: &str = "agents";

pub(crate) const DEFAULT_MAX_DEPTH: u8 = 2;
pub(crate) const DEFAULT_CAUTION_AT: usize = 4;
pub(crate) const DEFAULT_MAX_RUNNING: usize = 8;

/// The block as written. A checked value stays raw JSON until then, so the error
/// names the key and what the owner wrote rather than a serde type.
#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Raw {
    /// How far below the top session an agent may be. 0 turns agents off.
    #[cfg_attr(feature = "schema", schemars(with = "Option<u8>", extend("default" = DEFAULT_MAX_DEPTH)))]
    max_depth: Option<Value>,
    /// How many agents may be at work before starting one more says so.
    #[cfg_attr(feature = "schema", schemars(with = "Option<u64>", extend("default" = DEFAULT_CAUTION_AT)))]
    caution_at: Option<Value>,
    /// How many agents work at once. The rest wait in a queue.
    #[cfg_attr(feature = "schema", schemars(with = "Option<u64>", range(min = 1), extend("default" = DEFAULT_MAX_RUNNING)))]
    max_running: Option<Value>,
    /// What an agent may spend when neither an option nor its definition says.
    #[cfg_attr(feature = "schema", schemars(schema_with = "limits_schema"))]
    limits: Option<Value>,
    /// The models that short names in definition files stand for, as `provider/model`.
    #[cfg_attr(
        feature = "schema",
        schemars(with = "Option<BTreeMap<String, String>>")
    )]
    models: Option<Value>,
    /// Let an agent be read-only where nothing enforces it.
    #[cfg_attr(feature = "schema", schemars(with = "Option<bool>", extend("default" = false)))]
    allow_unenforced_read_only: Option<Value>,
    /// The model that `/critic` asks, as `provider/model`. Without one the first use asks
    /// which.
    #[cfg_attr(feature = "schema", schemars(with = "Option<String>"))]
    critic_model: Option<Value>,
    /// Folders of definition files for every project, absolute or under `~/`, searched
    /// in order. Replaces the default list; `[]` turns the scope off.
    global_dirs: Option<Vec<String>>,
    /// Folders of definition files within a project, relative to its root. Replaces the
    /// default list; `[]` turns the scope off.
    project_dirs: Option<Vec<String>>,
    /// Claude Code (`claude-code`) and Codex (`codex`) as agents: another path, whether to
    /// leave one out, and variables to hand on to it. Only your own config can set this.
    #[cfg_attr(feature = "schema", schemars(schema_with = "programs_schema"))]
    programs: Option<Value>,
}

#[cfg(feature = "schema")]
fn programs_schema(_: &mut SchemaGenerator) -> Schema {
    let program = json_schema!({
        "type": ["object", "null"],
        "properties": {
            "path": {
                "type": ["string", "null"],
                "description": "An absolute path to the program, in place of the first on PATH.",
            },
            "disabled": {
                "type": ["boolean", "null"],
                "default": false,
                "description": "Leave it out.",
            },
            "env": {
                "type": ["array", "null"],
                "items": { "type": "string" },
                "description": "Names of variables to hand on, such as an API key.",
            },
        },
        "additionalProperties": false,
    });
    json_schema!({
        "type": ["object", "null"],
        "properties": { "claude-code": program, "codex": program },
        "additionalProperties": false,
    })
}

#[cfg(feature = "schema")]
fn limits_schema(_: &mut SchemaGenerator) -> Schema {
    json_schema!({
        "type": ["object", "null"],
        "properties": {
            "requests": {
                "type": ["integer", "null"],
                "minimum": 1,
                "description": "Model requests, one per round.",
            },
            "tokens": {
                "type": ["integer", "null"],
                "minimum": 1,
                "description": "Input plus output tokens, as the providers report them.",
            },
            "cost": {
                "type": ["number", "null"],
                "exclusiveMinimum": 0,
                "description": "Spend in USD.",
            },
        },
        "additionalProperties": false,
    })
}

/// The `agents` block of the config, less the keys the host owns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Settings {
    /// How far below the top session an agent may be. 0 turns agents off.
    pub(crate) max_depth: u8,
    /// How many agents may be at work before starting one more says so.
    pub(crate) caution_at: usize,
    /// How many agents of a tree work at once.
    pub(crate) max_running: usize,
    /// What an agent may spend when neither an option nor its definition says.
    pub(crate) limits: SpendLimits,
    /// The models that short names in definitions stand for.
    pub(crate) models: BTreeMap<String, String>,
    pub(crate) allow_unenforced_read_only: bool,
    pub(crate) dirs: Dirs,
    /// What it says of the programs that can be agents.
    pub(crate) programs: BTreeMap<AgentProgram, ProgramSettings>,
}

impl Settings {
    /// Read and check the plugin's settings.
    ///
    /// # Errors
    ///
    /// A key the plugin does not have, or a value a key cannot take. The message
    /// names the key.
    pub(crate) fn read(config: &PluginConfig) -> Result<Self> {
        let raw: Raw = config.parse()?;
        // Checked here, and read again when the critic starts: the owner's answer can be newer.
        critic_model(raw.critic_model)?;
        let max_depth = match raw.max_depth {
            None => DEFAULT_MAX_DEPTH,
            Some(value) => value
                .as_u64()
                .and_then(|depth| u8::try_from(depth).ok())
                .ok_or_else(|| {
                    refused(
                        "max_depth",
                        &value,
                        "a depth; use a whole number from 0 to 255",
                    )
                })?,
        };
        Ok(Self {
            max_depth,
            caution_at: agents("caution_at", raw.caution_at, 0, DEFAULT_CAUTION_AT)?,
            max_running: agents("max_running", raw.max_running, 1, DEFAULT_MAX_RUNNING)?,
            limits: match raw.limits {
                None => SpendLimits::default(),
                Some(value) => {
                    limits::read(&format!("{PLUGIN_ID}.limits"), &value).map_err(Error::Invalid)?
                }
            },
            models: models(raw.models)?,
            allow_unenforced_read_only: match raw.allow_unenforced_read_only {
                None => false,
                Some(Value::Bool(allowed)) => allowed,
                Some(value) => {
                    return Err(refused(
                        "allow_unenforced_read_only",
                        &value,
                        "true or false",
                    ));
                }
            },
            dirs: Dirs::resolve(raw.global_dirs, raw.project_dirs, config.host())?,
            programs: read_settings(raw.programs)?,
        })
    }

    /// The program `name`, which is at `found` when the settings say nothing else.
    pub(crate) fn program(&self, name: AgentProgram, found: Option<PathBuf>) -> Result<Program> {
        let settings = self.programs.get(&name).cloned().unwrap_or_default();
        let title = name.title();
        if settings.disabled {
            return Err(Error::Invalid(format!(
                "the user turned {title} off, with {PLUGIN_ID}.programs.{name}.disabled"
            )));
        }
        let path = settings.path.clone().or(found).ok_or_else(|| {
            Error::Invalid(format!("{title} is not installed: it is nowhere on PATH"))
        })?;
        // One that the settings name can be gone.
        std::fs::metadata(&path)
            .map_err(|error| Error::Invalid(format!("{title} could not be run: {error}")))?;
        Ok(Program::new(name, path, &settings))
    }
}

/// The value of `agents.critic_model`, which can be a short name of `agents.models`.
pub(crate) fn critic_model(value: Option<Value>) -> Result<Option<String>> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(model)) if !model.trim().is_empty() => Ok(Some(model)),
        Some(value) => Err(refused(
            "critic_model",
            &value,
            "a model; write it as provider/model",
        )),
    }
}

fn refused(key: &str, value: &Value, wanted: &str) -> Error {
    Error::Invalid(format!(
        "{PLUGIN_ID}.{key} is {value}, which is not {wanted}"
    ))
}

/// A number of agents, of at least `least`.
fn agents(key: &str, value: Option<Value>, least: u64, default: usize) -> Result<usize> {
    let Some(value) = value else {
        return Ok(default);
    };
    value
        .as_u64()
        .filter(|count| *count >= least)
        .and_then(|count| usize::try_from(count).ok())
        .ok_or_else(|| {
            refused(
                key,
                &value,
                &format!("a number of agents; use a whole number of at least {least}"),
            )
        })
}

fn models(value: Option<Value>) -> Result<BTreeMap<String, String>> {
    let entries = match value {
        None => return Ok(BTreeMap::new()),
        Some(Value::Object(entries)) => entries,
        Some(value) => {
            return Err(refused(
                "models",
                &value,
                "an object from short names to models",
            ));
        }
    };
    entries
        .into_iter()
        .map(|(name, model)| match model {
            Value::String(model) if !model.trim().is_empty() => Ok((name, model)),
            model => Err(refused(
                &format!("models.{name}"),
                &model,
                "a model; write it as provider/model",
            )),
        })
        .collect()
}

/// Where to look for definitions in one session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Dirs {
    /// User-wide directories, highest precedence first.
    pub(crate) global: Vec<PathBuf>,
    /// The project's directories, already joined to its root, highest first.
    /// Empty when the host named no project.
    pub(crate) project: Vec<PathBuf>,
    pub(crate) project_root: Option<PathBuf>,
    pub(crate) home: Option<PathBuf>,
    /// Whether the project's own files may define agents.
    pub(crate) project_trusted: bool,
    /// The Agent Plugins, which may bring definitions.
    pub(crate) packages: Vec<Package>,
    /// Entries that could not be used here, one line each.
    pub(crate) warnings: Vec<String>,
}

impl Dirs {
    fn resolve(
        global: Option<Vec<String>>,
        project: Option<Vec<String>>,
        host: &HostContext,
    ) -> Result<Self> {
        let mut homeless = Vec::new();
        let global = match global {
            Some(entries) => {
                let mut dirs = Vec::new();
                for entry in &entries {
                    dirs.extend(global_entry(entry, host.home(), &mut homeless)?);
                }
                dirs
            }
            None => default_global(host.servo_home(), host.home()),
        };
        let relative = match project {
            Some(entries) => entries
                .iter()
                .map(|entry| project_entry(entry))
                .collect::<Result<Vec<_>>>()?,
            None => AGENT_DEFINITION_PARENTS
                .iter()
                .map(|prefix| Path::new(prefix).join(AGENTS_DIR))
                .collect(),
        };
        let project_root = host.project_root().map(Path::to_path_buf);
        Ok(Self {
            global,
            project: project_root
                .iter()
                .flat_map(|root| relative.iter().map(|dir| root.join(dir)))
                .collect(),
            project_root,
            home: host.home().map(Path::to_path_buf),
            project_trusted: host.project_trusted(),
            packages: Packages::of(host).cloned().collect(),
            warnings: without_home(&homeless).into_iter().collect(),
        })
    }
}

impl Dirs {
    /// The folders that are the owner's own, without a project's and a package's.
    pub(crate) fn of_the_owner(&self) -> Self {
        Self {
            global: self.global.clone(),
            project: Vec::new(),
            project_root: None,
            project_trusted: false,
            packages: Vec::new(),
            warnings: Vec::new(),
            home: self.home.clone(),
        }
    }

    /// The one folder `dir`, which whoever names it vouches for.
    pub(crate) fn only(dir: PathBuf) -> Self {
        Self {
            global: vec![dir],
            project: Vec::new(),
            project_root: None,
            home: None,
            project_trusted: false,
            packages: Vec::new(),
            warnings: Vec::new(),
        }
    }
}

fn default_global(servo_home: Option<&Path>, home: Option<&Path>) -> Vec<PathBuf> {
    // Servo's own home may be relocated by `SERVO_HOME`, so it is not `~/.servo`
    // spelled out.
    let servo = servo_home.map(|servo_home| servo_home.join(AGENTS_DIR));
    let others = home.into_iter().flat_map(|home| {
        AGENT_DEFINITION_PARENTS
            .iter()
            .skip(1)
            .map(|prefix| home.join(prefix).join(AGENTS_DIR))
    });
    servo.into_iter().chain(others).collect()
}

/// What to say of the `global_dirs` entries that need a home there is none of.
fn without_home(entries: &[String]) -> Option<String> {
    let (entry, was) = match entries.len() {
        0 => return None,
        1 => ("entry", "was"),
        _ => ("entries", "were"),
    };
    Some(format!(
        "agents.global_dirs {entry} {} {was} skipped: this session has no home directory to \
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
        if home.is_none() {
            homeless.push(entry.to_owned());
        }
        return Ok(home.map(|home| home.join(rest)));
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
    if !path
        .components()
        .all(|component| matches!(component, Component::Normal(_) | Component::CurDir))
    {
        return Err(unusable(
            "project_dirs",
            entry,
            "must be relative to the project root and stay inside it",
        ));
    }
    // Trust in a project covers its definitions where these folders are and nowhere
    // else, and one that changed unseen would be instructions nobody agreed to.
    let skipped = |component: Component<'_>| {
        [".git", "worktrees", ".worktrees"]
            .iter()
            .any(|name| component.as_os_str().eq_ignore_ascii_case(name))
    };
    if path.components().any(skipped)
        || !AGENT_DEFINITION_PARENTS
            .iter()
            .any(|parent| path.ends_with(Path::new(parent).join(AGENTS_DIR)))
    {
        return Err(Error::Invalid(format!(
            "{PLUGIN_ID}.project_dirs entry {entry} is not a folder that trusting a project \
             covers; use agents/ under {}, anywhere in the project but .git, worktrees and \
             .worktrees",
            AGENT_DEFINITION_PARENTS.join(", ")
        )));
    }
    Ok(path.to_path_buf())
}

fn unusable(key: &str, entry: &str, why: &str) -> Error {
    Error::Invalid(format!("{PLUGIN_ID}.{key} entry {entry} {why}"))
}

#[cfg(test)]
mod tests;
