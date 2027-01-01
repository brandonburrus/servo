//! The folder of a plugin: what it is called, and how its program is started.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Map, Value};
use servo_agent_core::packages::{
    Harness, HarnessProgram, LoadedHarness, builds_in, harness_of_copilot, harness_of_python,
    plugin_id,
};
use servo_agent_core::{is_secret_env_name, sha256_hex};
use servo_agent_plugin_sdk::Sha256Hex;
use servo_agent_plugin_sdk::helpers::files;
use servo_agent_plugin_sdk::helpers::program;
use servo_agent_plugin_sdk::protocol::plugins::{Adds, PROTOCOL, PROTOCOL_ENV, Uses};

use crate::args::Fail;

/// What an extension for GitHub Copilot is started with, so that what it takes for granted comes
/// from the SDK here, and its tools and canvases work as they are.
const COPILOT_LOADER: &str = "copilot-loader.js";

/// The package that Servo puts beside a plugin in TypeScript.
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

/// The one for a plugin in Python, which is a package that it imports.
const PYTHON_SDK: &str = "servo_agent_plugin_sdk";
const PYTHON_SDK_FILES: [(&str, &str); 2] = [
    (
        "__init__.py",
        include_str!("../../assets/plugin-sdk/python/servo_agent_plugin_sdk/__init__.py"),
    ),
    // Its types are for editors too.
    ("py.typed", ""),
];

/// An SDK that Servo puts where a plugin and an editor look for it.
struct Sdk {
    /// Its folder, below that of the plugin.
    beside: &'static str,
    /// Its folder, below that of all that are installed. No package can have such a name.
    of_all: &'static str,
    files: &'static [(&'static str, &'static str)],
    /// What its first file has when Servo wrote it.
    mark: &'static str,
}

const OF_NODE: Sdk = Sdk {
    beside: "node_modules/servo-agent-plugin-sdk",
    of_all: "node_modules/servo-agent-plugin-sdk",
    files: &SDK_FILES,
    mark: "\"suppliedBy\": \"servo\"",
};

const OF_PYTHON: Sdk = Sdk {
    beside: PYTHON_SDK,
    of_all: "python_modules/servo_agent_plugin_sdk",
    files: &PYTHON_SDK_FILES,
    mark: "Supplied by servo",
};

/// The most files and bytes that a plugin is compared by.
const FILES_MOST: usize = 5_000;
const BYTES_MOST: u64 = 128 * 1024 * 1024;

pub(super) const PACKAGE_MOST: u64 = 1024 * 1024;

/// A plugin in a folder of its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Folder {
    pub(super) path: PathBuf,
    pub(super) id: String,
    pub(super) version: String,
    about: Option<String>,
    program: HarnessProgram,
    /// The variables that it asks for.
    env: Vec<String>,
    /// What it is held to, or `None` while its author has not written that down.
    said: Option<(Adds, Vec<Uses>)>,
    installed: Option<Granted>,
}

/// What an installed plugin gets of the variables that it asks for.
#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct Granted(pub(super) BTreeMap<String, String>);

impl std::fmt::Debug for Granted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_set().entries(self.0.keys()).finish()
    }
}

fn refused(path: &Path, why: impl std::fmt::Display) -> Fail {
    Fail::new(
        format!("the plugin {} cannot be loaded: {why}", path.display()),
        "servo --plugin takes the folder of a plugin, with a plugin.ts, a plugin.py, or a package.json in it",
    )
}

impl Folder {
    pub(super) fn read(path: &Path) -> Result<Self, Fail> {
        let path = fs::canonicalize(path).map_err(|error| refused(path, error))?;
        if !path.is_dir() {
            return Err(refused(&path, "it is not a folder"));
        }
        let manifest: Option<Map<String, Value>> =
            files::read_json(&path.join("package.json"), PACKAGE_MOST)
                .map_err(|error| refused(&path, format!("its package.json: {error}")))?;
        let text = |name| manifest.as_ref()?.get(name)?.as_str().map(str::to_owned);
        let folder = path.file_name().map(|name| name.to_string_lossy());
        let called = text("name").or(folder.map(Cow::into_owned));
        let called = called.unwrap_or_default();
        // A scope says who publishes it.
        let called = called.rsplit('/').next().unwrap_or_default();
        let id = plugin_id(called).ok_or_else(|| {
            refused(
                &path,
                format!(
                    "{called:?} is no name for a plugin, which has 2 to 32 lower-case letters, \
                     digits, and hyphens, starts with a letter, and is no setting of Servo"
                ),
            )
        })?;
        let harness = Harness::read(&path, manifest.as_ref()).map_err(|why| refused(&path, why))?;
        Ok(Self {
            id,
            version: text("version").unwrap_or_else(|| "0.0.0".to_owned()),
            about: text("description"),
            program: harness.program,
            env: harness.env,
            said: harness.adds.map(|adds| (adds, harness.uses)),
            installed: None,
            path,
        })
    }

    /// The same, held to nothing, to find out what it adds.
    pub(super) fn unheld(self) -> Self {
        Self { said: None, ..self }
    }

    /// The installed plugin `loaded`, which gets `granted`.
    pub(super) fn installed(loaded: LoadedHarness, granted: Granted) -> Option<Self> {
        Some(Self {
            id: plugin_id(&loaded.name)?,
            version: loaded.version.unwrap_or_else(|| "0.0.0".to_owned()),
            about: loaded.description,
            program: loaded.harness.program,
            env: loaded.harness.env,
            said: Some((loaded.harness.adds?, loaded.harness.uses)),
            installed: Some(granted),
            path: loaded.root,
        })
    }

    pub(super) fn is_installed(&self) -> bool {
        self.installed.is_some()
    }

    fn refused(&self, why: impl std::fmt::Display) -> Fail {
        match self.installed {
            Some(_) => Fail::new(format!("it cannot be started: {why}"), "install it again"),
            None => refused(&self.path, why),
        }
    }

    /// What it says of itself while it does not run.
    pub(super) fn about(&self) -> String {
        let about = self.about.clone().filter(|about| !about.trim().is_empty());
        about.unwrap_or_else(|| format!("A plugin of yours, in {}.", self.path.display()))
    }

    /// Why it may not add all of `adds`, when it may not.
    pub(super) fn beyond(&self, adds: &Adds) -> Option<String> {
        let new = adds.beyond(&self.said.as_ref()?.0)?;
        Some(match self.installed {
            Some(_) => {
                format!("adds {new}, which you were not shown when you installed it")
            }
            None => format!(
                "adds {new}, and servo.adds in its package.json does not say so. To write down \
                 what it adds, run servo plugin check {} --write",
                self.path.display()
            ),
        })
    }

    /// Why it may not do what needs `uses`, when it may not.
    pub(super) fn withheld(&self, uses: Uses) -> Option<String> {
        let (_, all) = self.said.as_ref()?;
        (!all.contains(&uses)).then(|| {
            format!(
                "the plugin {} may not do that, because servo.uses in its package.json does not \
                 have {:?}",
                self.id,
                uses.as_str()
            )
        })
    }

    /// What starts it for a session in `cwd`, where nothing that commands could have put into
    /// `cwd` is taken for Node.
    pub(super) fn command(&self, cwd: &Path) -> Result<Command, Fail> {
        let mut command = match &self.program {
            HarnessProgram::Script(script) => self.script(script, cwd)?,
            HarnessProgram::Command(program) => self.command_line(program, cwd)?,
        };
        command
            .current_dir(cwd)
            .env_clear()
            .envs(self.env(std::env::vars_os()))
            .env(PROTOCOL_ENV, PROTOCOL.to_string());
        if self.is_python() {
            // In place of one of the person's, which could name a folder of the project.
            let sdk = self.sdk_for(&OF_PYTHON)?;
            command
                .env("PYTHONPATH", sdk.parent().unwrap_or(&sdk))
                // What it would write beside the plugin is code, which a restart has to trust.
                .env("PYTHONDONTWRITEBYTECODE", "1");
        }
        Ok(command)
    }

    fn script(&self, script: &str, cwd: &Path) -> Result<Command, Fail> {
        if harness_of_python(script) {
            let python = program::find("python3", cwd).map_err(|missing| self.refused(missing))?;
            let mut command = Command::new(python);
            command.arg(self.path.join(script));
            return Ok(command);
        }
        let is_of_copilot = harness_of_copilot(script);
        let sdk = self.sdk_for(&OF_NODE)?;
        let (name, arguments): (_, &[&str]) = match program::find("node", cwd) {
            Ok(node) => (
                node,
                &[
                    "--experimental-strip-types",
                    "--disable-warning=ExperimentalWarning",
                ],
            ),
            Err(missing) => match program::find("bun", cwd) {
                Ok(_) if is_of_copilot => {
                    let why = "an extension for GitHub Copilot needs Node, and there is only Bun";
                    return Err(self.refused(why));
                }
                Ok(bun) => (bun, &["run"]),
                Err(_) => return Err(self.refused(missing)),
            },
        };
        let mut command = Command::new(name);
        command.args(arguments);
        if is_of_copilot {
            command.arg("--import").arg(sdk.join(COPILOT_LOADER));
        }
        command.arg(self.path.join(script));
        Ok(command)
    }

    fn command_line(&self, program: &[String], cwd: &Path) -> Result<Command, Fail> {
        let (name, arguments) = program.split_first().expect("it has a program");
        let name = match name.strip_prefix("./") {
            Some(inside) => Some(self.path.join(inside))
                .filter(|file| file.is_file())
                .ok_or_else(|| {
                    self.refused(format!("{name} is not there, so build the plugin first"))
                })?,
            None if Path::new(name).is_absolute() => PathBuf::from(name),
            None => program::find(name, cwd).map_err(|missing| self.refused(missing))?,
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
    /// An installed one gets what the owner gave it in place of the latter.
    fn env(&self, all: impl Iterator<Item = (OsString, OsString)>) -> BTreeMap<OsString, OsString> {
        all.filter(|(name, _)| {
            let name = name.to_string_lossy();
            match self.env.iter().any(|wanted| *wanted == name) {
                true => !self.is_installed(),
                false => !is_secret_env_name(&name) && !name.starts_with("SERVO_"),
            }
        })
        .chain(self.installed.iter().flat_map(|granted| {
            let granted = granted.0.iter();
            granted.map(|(name, value)| (OsString::from(name), OsString::from(value)))
        }))
        .collect()
    }

    /// Whether it is in Python, be it started by another program such as `uv`.
    fn is_python(&self) -> bool {
        match &self.program {
            HarnessProgram::Script(script) => harness_of_python(script),
            HarnessProgram::Command(line) => line.iter().any(|it| harness_of_python(it)),
        }
    }

    /// Put the SDK of this Servo where the plugin and an editor look for it.
    pub(super) fn supply_sdk(&self) -> io::Result<()> {
        let sdk = match self.is_python() {
            true => OF_PYTHON,
            false => OF_NODE,
        };
        self.supply(&sdk).map(|_| ())
    }

    fn sdk_for(&self, sdk: &Sdk) -> Result<PathBuf, Fail> {
        self.supply(sdk)
            .map_err(|error| self.refused(format!("its SDK: {error}")))
    }

    /// One that somebody installed there is theirs. Returns its folder.
    fn supply(&self, sdk: &Sdk) -> io::Result<PathBuf> {
        // An installed one stays as it was approved, and Node looks further up too.
        let folder = match self.is_installed() {
            true => self.path.parent().and_then(Path::parent),
            false => Some(&*self.path),
        };
        let folder = folder.ok_or_else(|| io::Error::other("it is in no folder"))?;
        let folder = folder.join(match self.is_installed() {
            true => sdk.of_all,
            false => sdk.beside,
        });
        let (first, _) = sdk.files[0];
        let first = files::read_text(&folder.join(first), PACKAGE_MOST)?;
        if first.is_some_and(|first| !first.contains(sdk.mark)) {
            return Ok(folder);
        }
        fs::create_dir_all(&folder)?;
        for (name, text) in sdk.files {
            let text = text.replace("0.0.0-servo", env!("CARGO_PKG_VERSION"));
            let file = folder.join(name);
            if files::read_text(&file, PACKAGE_MOST)?.as_deref() != Some(&text) {
                files::replace(&file, text.as_bytes())?;
            }
        }
        Ok(folder)
    }

    /// What its files hold, to tell whether they changed. Nothing when that is too much to read.
    pub(super) fn digest(&self) -> Option<Sha256Hex> {
        let mut found = Vec::new();
        let mut folders = vec![self.path.clone()];
        let built = builds_in(&self.path).map(|name| self.path.join(name));
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).ok()? {
                let entry = entry.ok()?;
                let kind = entry.file_type().ok()?;
                if kind.is_dir() {
                    if entry.file_name() != ".git" && Some(entry.path()) != built {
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
