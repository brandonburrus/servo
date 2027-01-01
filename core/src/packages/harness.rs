//! The plugin for Servo itself that a package can hold: a program beside each session, which
//! the `servo` in `package.json` describes.
//!
//! It says what it adds, so that the owner can be shown that before any of it runs. Whoever
//! starts the program holds it to what was approved.

use std::fs::File;
use std::io::Read as _;
use std::path::Path;

use serde::Deserialize;
use serde_json::{Map, Value, json};
use servo_agent_plugin_sdk::protocol::plugins::{Adds, Uses};
use servo_agent_plugin_sdk::{Manifest, display_safe};

use super::{contents, files};
use crate::config::is_reserved_root;

pub(super) const MANIFEST: &str = "package.json";

/// The id that a plugin for Servo itself called `name` has in the config and the log, where
/// there are no hyphens. `None` when it cannot have one.
#[must_use]
pub fn plugin_id(name: &str) -> Option<String> {
    let id = name.replace('-', "_");
    (Manifest::is_valid_id(&id) && !is_reserved_root(&id)).then_some(id)
}

/// The files that are the plugin when its `package.json` names none, in the order they are
/// looked for.
const ENTRIES: [&str; 7] = [
    "plugin.ts",
    "plugin.mts",
    "plugin.js",
    "plugin.mjs",
    "index.ts",
    "index.js",
    "plugin.py",
];

/// The files that are an extension for GitHub Copilot, which is such a plugin as well.
const OF_COPILOT: [&str; 3] = ["extension.mjs", "extension.js", "extension.cjs"];

/// Whether `script`, which a [`Harness`] runs, is an extension for GitHub Copilot.
#[must_use]
pub fn harness_of_copilot(script: &str) -> bool {
    let name = script.rsplit('/').next().unwrap_or_default();
    OF_COPILOT.contains(&name)
}

/// Whether `script` is for Python.
#[must_use]
pub fn harness_of_python(script: &str) -> bool {
    script.ends_with(".py")
}

/// Where Cargo builds.
const BUILT: &str = "target";

/// The folder of the plugin at `root` with what Cargo only needs to build it, which can have
/// gigabytes. `None` when there is none, and when the plugin could run something in there, as
/// a script could.
#[must_use]
pub fn builds_in(root: &Path) -> Option<&'static str> {
    // Cargo writes this file into it.
    let is_built = root.join(BUILT).join("CACHEDIR.TAG").is_file();
    let manifest = is_built.then(|| manifest(root).ok().flatten()).flatten()?;
    let harness = Harness::read(root, Some(&manifest)).ok()?;
    let HarnessProgram::Command(command) = harness.program else {
        return None;
    };
    let [program] = command.as_slice() else {
        return None;
    };
    // Without it, a program of that name on the computer runs.
    let program = program
        .starts_with("./")
        .then(|| files::path_named(program));
    let program = program?.ok()?;
    let mut first = [0; 2];
    let mut file = File::open(root.join(&program)).ok()?;
    file.read_exact(&mut first).ok()?;
    let is_its_own = !Path::new(&program).starts_with(BUILT) && first != *b"#!";
    is_its_own.then_some(BUILT)
}

/// A plugin for Servo itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Harness {
    pub program: HarnessProgram,
    /// The variables with a secret that it needs, which no other plugin gets.
    pub env: Vec<String>,
    /// What it says that it adds, or `None` when it says nothing of that.
    pub adds: Option<Adds>,
    /// What it says that it asks of sessions.
    pub uses: Vec<Uses>,
}

/// What runs it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HarnessProgram {
    /// A file for Node, Bun, or Python, below the root of the package.
    Script(String),
    /// A program with its arguments. What starts with `./` is in the package.
    Command(Vec<String>),
}

/// What `servo` is in a `package.json`.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    command: Vec<String>,
    env: Vec<String>,
    adds: Option<Adds>,
    uses: Vec<Uses>,
}

impl Harness {
    /// The plugin in the folder `root`, whose `package.json` is `manifest` when it has one.
    ///
    /// # Errors
    ///
    /// What is wrong with it, in words.
    pub fn read(root: &Path, manifest: Option<&Map<String, Value>>) -> Result<Self, String> {
        let field = |name| manifest.and_then(|manifest| manifest.get(name));
        let settings = match field("servo") {
            Some(settings) => Settings::deserialize(settings)
                .map_err(|error| format!("servo in its {MANIFEST}: {error}"))?,
            None => Settings::default(),
        };
        let program = match settings.command.is_empty() {
            false => HarnessProgram::Command(settings.command),
            true => HarnessProgram::Script(script(root, field("main"))?),
        };
        Ok(Self {
            program,
            env: settings.env,
            adds: settings.adds,
            uses: settings.uses,
        })
    }

    /// The command line that starts it, as the owner reads it.
    #[must_use]
    pub fn line(&self) -> Vec<String> {
        match &self.program {
            HarnessProgram::Script(script) => {
                let program = match harness_of_python(script) {
                    true => "python3",
                    false => "node",
                };
                vec![program.to_owned(), script.clone()]
            }
            HarnessProgram::Command(command) => command.clone(),
        }
    }

    /// Everything that says what it is, for the owner's yes.
    pub(super) fn definition(&self) -> Value {
        let (script, command) = match &self.program {
            HarnessProgram::Script(script) => (Some(script), None),
            HarnessProgram::Command(command) => (None, Some(command)),
        };
        json!({
            "script": script,
            "command": command,
            "env": self.env,
            "adds": self.adds,
            "uses": self.uses,
        })
    }
}

fn script(root: &Path, main: Option<&Value>) -> Result<String, String> {
    let named = match main.and_then(Value::as_str) {
        Some(main) => Some(files::path_named(main).map_err(|why| format!("main: {why}"))?),
        None => None,
    };
    match named {
        Some(main) if root.join(&main).is_file() => Ok(main),
        Some(main) => Err(format!("its main, {main}, is not there")),
        None => ENTRIES
            .into_iter()
            .chain(OF_COPILOT)
            .find(|entry| root.join(entry).is_file())
            .map(str::to_owned)
            .ok_or_else(|| "it has no plugin.ts and no plugin.py".to_owned()),
    }
}

/// The `package.json` at `root`, when it says that there is a plugin for Servo.
pub(super) fn manifest(root: &Path) -> Result<Option<Map<String, Value>>, String> {
    let manifest = contents::read_object(root, MANIFEST)?;
    Ok(manifest.filter(|manifest| manifest.contains_key("servo")))
}

/// The one in the package at `root`, which has to say what it adds.
pub(super) fn of_package(
    root: &Path,
    name: &str,
    manifest: &Map<String, Value>,
) -> Result<Harness, String> {
    if plugin_id(name).is_none() {
        return Err(format!(
            "{name} is no name for one, which has 2 to 32 lower-case letters, digits, and \
             hyphens, starts with a letter, and is no setting of Servo"
        ));
    }
    let harness = Harness::read(root, Some(manifest))?;
    if let Some(adds) = &harness.adds {
        // The owner reads them one beside the other, so none may look like something else.
        let mut names = [
            &adds.tools,
            &adds.commands,
            &adds.canvases,
            &adds.providers,
            &adds.sandboxes,
        ]
        .into_iter()
        .flatten();
        if let Some(odd) = names.find(|name| display_safe(name) != **name || name.contains('\n')) {
            return Err(format!(
                "it adds {odd:?}, which is no name that can be shown"
            ));
        }
    } else {
        return Err(
            "its package.json does not say what it adds, which servo plugin check --write does \
             for whoever makes it"
                .to_owned(),
        );
    }
    // One that is installed runs what came with it, or a program that the owner has.
    if let HarnessProgram::Command(command) = &harness.program {
        let name = command.first().map_or("", String::as_str);
        let is_inside = match name.strip_prefix("./") {
            Some(_) => files::path_named(name).is_ok_and(|path| root.join(path).is_file()),
            None => !name.is_empty() && !name.contains('/'),
        };
        if !is_inside {
            return Err(format!("its program, {name}, is not in the package"));
        }
    }
    Ok(harness)
}

/// What `package.json` says of a package that no manifest describes.
pub(super) fn described(manifest: &Map<String, Value>) -> Map<String, Value> {
    let mut described = Map::new();
    for key in ["name", "version", "description", "author"] {
        if let Some(value) = manifest.get(key) {
            described.insert(key.to_owned(), value.clone());
        }
    }
    // A scope says who publishes it.
    if let Some(Value::String(name)) = described.get_mut("name")
        && let Some((_, bare)) = name.rsplit_once('/')
    {
        *name = bare.to_owned();
    }
    described
}

#[cfg(test)]
mod tests;
