//! The folder of a plugin: what it is called, and how its program is started.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Deserialize;
use servo_agent_core::is_secret_env_name;
use servo_agent_core::sha256_hex;
use servo_agent_plugin_sdk::helpers::files;
use servo_agent_plugin_sdk::helpers::program;
use servo_agent_plugin_sdk::protocol::plugins::{PROTOCOL, PROTOCOL_ENV};
use servo_agent_plugin_sdk::{Manifest, Sha256Hex};

use crate::args::Fail;

/// The files that are the plugin when its `package.json` names none, in the order they are
/// looked for.
const ENTRIES: [&str; 6] = [
    "plugin.ts",
    "plugin.mts",
    "plugin.js",
    "plugin.mjs",
    "index.ts",
    "index.js",
];

/// The files that are an extension for GitHub Copilot. It gets what it takes for granted from the
/// SDK here, so that its tools and canvases work as they are.
const OF_COPILOT: [&str; 3] = ["extension.mjs", "extension.js", "extension.cjs"];
const COPILOT_LOADER: &str = "copilot-loader.js";

/// The package that Servo puts beside a plugin.
const SDK: &str = "servo-agent-plugin-sdk";
const SDK_FILES: [(&str, &str); 5] = [
    (
        "package.json",
        include_str!("../../assets/plugin-sdk/package.json"),
    ),
    ("index.js", include_str!("../../assets/plugin-sdk/index.js")),
    (
        "index.d.ts",
        include_str!("../../assets/plugin-sdk/index.d.ts"),
    ),
    (
        "copilot.js",
        include_str!("../../assets/plugin-sdk/copilot.js"),
    ),
    (
        COPILOT_LOADER,
        include_str!("../../assets/plugin-sdk/copilot-loader.js"),
    ),
];

/// The most files and bytes that a plugin is compared by.
const FILES_MOST: usize = 5_000;
const BYTES_MOST: u64 = 128 * 1024 * 1024;

const PACKAGE_MOST: u64 = 1024 * 1024;

#[derive(Default, Deserialize)]
struct Package {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    main: Option<String>,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    servo: Settings,
}

/// What `servo` says in its `package.json`.
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    /// The program with its arguments, for one that is not TypeScript or JavaScript. A path
    /// that starts with `./` is in the folder.
    #[serde(default)]
    command: Vec<String>,
    /// The variables with a secret that it needs, which no other plugin gets.
    #[serde(default)]
    env: Vec<String>,
}

/// A plugin in a folder of its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Folder {
    pub(super) path: PathBuf,
    pub(super) id: String,
    pub(super) version: String,
    /// The file that Node or Bun runs, or a program of its own with its arguments.
    command: Result<PathBuf, Vec<String>>,
    env: Vec<String>,
}

fn is_of_copilot(script: &Path) -> bool {
    let name = script.file_name().and_then(|name| name.to_str());
    name.is_some_and(|name| OF_COPILOT.contains(&name))
}

fn refused(path: &Path, why: impl std::fmt::Display) -> Fail {
    Fail::new(
        format!("the plugin {} cannot be loaded: {why}", path.display()),
        "servo --plugin takes the folder of a plugin, with a plugin.ts or a package.json in it",
    )
}

impl Folder {
    pub(super) fn read(path: &Path) -> Result<Self, Fail> {
        let path = fs::canonicalize(path).map_err(|error| refused(path, error))?;
        if !path.is_dir() {
            return Err(refused(&path, "it is not a folder"));
        }
        let package: Option<Package> =
            files::read_json(&path.join("package.json"), PACKAGE_MOST)
                .map_err(|error| refused(&path, format!("its package.json: {error}")))?;
        let package = package.unwrap_or_default();
        let folder = path.file_name().map(|name| name.to_string_lossy());
        let called = package.name.as_deref().or(folder.as_deref());
        let called = called.unwrap_or_default();
        // A scope says who publishes it, and the id is a key of the config, which has no hyphens.
        let called = called.rsplit('/').next().unwrap_or_default();
        let id = called.replace('-', "_");
        if !Manifest::is_valid_id(&id) {
            return Err(refused(
                &path,
                format!(
                    "{called:?} is no name for a plugin, which has 2 to 32 lower-case letters, \
                     digits, and hyphens, and starts with a letter"
                ),
            ));
        }
        let command = match package.servo.command.as_slice() {
            [] => {
                let named = package.main.as_deref().map(|main| path.join(main));
                let mut entries = ENTRIES
                    .iter()
                    .chain(&OF_COPILOT)
                    .map(|name| path.join(name));
                let entry = match named {
                    Some(main) => Some(main).filter(|main| main.is_file()),
                    None => entries.find(|entry| entry.is_file()),
                };
                let entry = entry.ok_or_else(|| refused(&path, "it has no plugin.ts"))?;
                Ok(entry)
            }
            command => Err(command.to_vec()),
        };
        Ok(Self {
            id,
            version: package.version.unwrap_or_else(|| "0.0.0".to_owned()),
            env: package.servo.env,
            command,
            path,
        })
    }

    /// What starts it for a session in `cwd`, where nothing that commands could have put into
    /// `cwd` is taken for Node.
    pub(super) fn command(&self, cwd: &Path) -> Result<Command, Fail> {
        let mut command = match &self.command {
            Ok(script) => self.script(script, cwd)?,
            Err(program) => self.program(program, cwd)?,
        };
        command
            .current_dir(cwd)
            .env_clear()
            .envs(self.env(std::env::vars_os()))
            .env(PROTOCOL_ENV, PROTOCOL.to_string());
        Ok(command)
    }

    fn script(&self, script: &Path, cwd: &Path) -> Result<Command, Fail> {
        self.supply_sdk()
            .map_err(|error| refused(&self.path, format!("its SDK: {error}")))?;
        let (name, arguments): (_, &[&str]) = match program::find("node", cwd) {
            Ok(node) => (
                node,
                &[
                    "--experimental-strip-types",
                    "--disable-warning=ExperimentalWarning",
                ],
            ),
            Err(missing) => match program::find("bun", cwd) {
                Ok(_) if is_of_copilot(script) => {
                    let why = "an extension for GitHub Copilot needs Node, and there is only Bun";
                    return Err(refused(&self.path, why));
                }
                Ok(bun) => (bun, &["run"]),
                Err(_) => return Err(refused(&self.path, missing)),
            },
        };
        let mut command = Command::new(name);
        command.args(arguments);
        if is_of_copilot(script) {
            let sdk = self.path.join("node_modules").join(SDK);
            command.arg("--import").arg(sdk.join(COPILOT_LOADER));
        }
        command.arg(script);
        Ok(command)
    }

    fn program(&self, program: &[String], cwd: &Path) -> Result<Command, Fail> {
        let (name, arguments) = program.split_first().expect("it has a program");
        let name = match name.strip_prefix("./") {
            Some(inside) => self.path.join(inside),
            None if Path::new(name).is_absolute() => PathBuf::from(name),
            None => program::find(name, cwd).map_err(|missing| refused(&self.path, missing))?,
        };
        let mut command = Command::new(name);
        command.args(arguments.iter().map(|argument| {
            // A script of its own, which the program would look for where the session works.
            match argument.strip_prefix("./") {
                Some(inside) => self.path.join(inside).into_os_string(),
                None => OsString::from(argument),
            }
        }));
        Ok(command)
    }

    /// Those of `all` that it gets: what says nothing secret, and what it asks for by name.
    fn env(&self, all: impl Iterator<Item = (OsString, OsString)>) -> BTreeMap<OsString, OsString> {
        all.filter(|(name, _)| {
            let name = name.to_string_lossy();
            let is_plain = !is_secret_env_name(&name) && !name.starts_with("SERVO_");
            is_plain || self.env.iter().any(|wanted| *wanted == name)
        })
        .collect()
    }

    /// Put the SDK of this Servo where the plugin and an editor look for it. One that somebody
    /// installed there is theirs.
    fn supply_sdk(&self) -> io::Result<()> {
        let folder = self.path.join("node_modules").join(SDK);
        let package = files::read_text(&folder.join("package.json"), PACKAGE_MOST)?;
        if let Some(package) = package
            && !package.contains("\"suppliedBy\": \"servo\"")
        {
            return Ok(());
        }
        fs::create_dir_all(&folder)?;
        for (name, text) in SDK_FILES {
            let text = text.replace("0.0.0-servo", env!("CARGO_PKG_VERSION"));
            let file = folder.join(name);
            if files::read_text(&file, PACKAGE_MOST)?.as_deref() != Some(&text) {
                files::replace(&file, text.as_bytes())?;
            }
        }
        Ok(())
    }

    /// What its files hold, to tell whether they changed. Nothing when that is too much to read.
    pub(super) fn digest(&self) -> Option<Sha256Hex> {
        let mut found = Vec::new();
        let mut folders = vec![self.path.clone()];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).ok()? {
                let entry = entry.ok()?;
                let kind = entry.file_type().ok()?;
                if kind.is_dir() {
                    if entry.file_name() != ".git" {
                        folders.push(entry.path());
                    }
                } else if kind.is_file() || kind.is_symlink() {
                    found.push(entry.path());
                }
                if found.len() + folders.len() > FILES_MOST {
                    return None;
                }
            }
        }
        found.sort();
        let mut all = String::new();
        let mut left = BYTES_MOST;
        for file in found {
            let held = match fs::read_link(&file) {
                Ok(to) => to.to_string_lossy().into_owned().into_bytes(),
                Err(_) => fs::read(&file).ok()?,
            };
            left = left.checked_sub(held.len() as u64)?;
            let held = sha256_hex(&held);
            all.push_str(&format!("{held} {:?}\n", file.to_string_lossy()));
        }
        Some(sha256_hex(all.as_bytes()))
    }
}

#[cfg(test)]
mod tests;
