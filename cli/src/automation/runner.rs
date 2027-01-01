//! Which program runs a check script, whether it is still the one that was approved, and what
//! it has to read to start. See "What an interpreter needs" in `spec/tech/automations.md`.

use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use serde::Deserialize;
use servo_agent_core::{ProjectRoot, TrustStore, sha256_hex};
use servo_agent_plugin_sdk::Runner;

#[cfg(not(target_os = "linux"))]
use super::links::libraries;

/// What Homebrew keeps every version of a package in, and what leads to the one in use.
const CELLAR: &str = "Cellar";
const IN_USE: &str = "opt";

/// Has Python say where it and its library are.
const ASK_PYTHON: &str = "import json, os, sys, sysconfig
real = os.path.realpath
print(json.dumps({
    'program': real(sys.executable),
    'library': real(sysconfig.get_path('stdlib')),
    'modules': real(sysconfig.get_config_var('DESTSHARED') or ''),
    'base': real(sys.base_prefix),
    'site': [sysconfig.get_path('purelib'), sysconfig.get_path('platlib')],
}))";
const ASK_NODE: &str =
    "console.log(JSON.stringify({program: require('fs').realpathSync(process.execPath)}))";

/// What an interpreter says of itself.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Said {
    program: PathBuf,
    library: PathBuf,
    modules: PathBuf,
    base: PathBuf,
    /// Where packages are that did not come with it.
    site: Vec<PathBuf>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Python,
    Node,
}

impl Kind {
    fn of(program: &Path) -> Option<Self> {
        let name = program.file_name()?.to_str()?.to_ascii_lowercase();
        let version = |rest: &str| rest.bytes().all(|c| c.is_ascii_digit() || c == b'.');
        match name.strip_prefix("python") {
            Some(rest) if version(rest) => Some(Self::Python),
            _ => (name == "node").then_some(Self::Node),
        }
    }
}

/// What a sandbox has to let a script's program read.
#[derive(Clone, Debug, Default)]
pub(crate) struct Needs {
    pub(crate) reads: Vec<PathBuf>,
    /// What is among those and stays closed.
    pub(crate) closed: Vec<PathBuf>,
}

/// The program that the first line of a script names, which says `line` after its `#!`. It is
/// for work in `cwd`, and `path` is the owner's `PATH`.
pub(super) fn find(line: &str, cwd: &Path, home: &Path, path: &OsStr) -> Result<Runner, String> {
    let mut words = line.split_whitespace();
    let first = words.next().ok_or("its first line names no program")?;
    let named = if Path::new(first).file_name() == Some(OsStr::new("env")) {
        let mut next = words.next();
        if next == Some("-S") {
            next = words.next();
        }
        let name = next.filter(|name| !name.starts_with('-') && !name.contains(['=', '/']));
        let name = name.ok_or("its first line names no program after env")?;
        on_path(name, path).ok_or_else(|| format!("{name} is not on your PATH"))?
    } else {
        PathBuf::from(first)
    };
    if !named.is_absolute() {
        return Err(format!(
            "its first line names {first}, which is no whole path"
        ));
    }
    let kind = Kind::of(&named)
        .ok_or_else(|| format!("{first} cannot run a check; use Python or Node"))?;
    // Before it runs, which is outside of any sandbox, and then what it led to.
    let open = Open::new(cwd, home)?;
    open.refuse(&named)?;
    let program = ask(kind, &named)?.program;
    if Kind::of(&program).is_none() {
        return Err(format!(
            "{} leads to {}",
            named.display(),
            program.display()
        ));
    }
    open.refuse(&program)?;
    let (package, sha256) = match brewed(&program) {
        Some((_, package, _)) => (Some(package), None),
        None => (None, Some(digest(&program)?)),
    };
    let args = words.map(str::to_owned).collect();
    Ok(Runner::new(program)
        .with_args(args)
        .with_package(package)
        .with_sha256(sha256))
}

/// The `gh` of an owner whose `PATH` is `path`, for work in `cwd`, unless a command could have
/// put it there.
pub(super) fn gh(cwd: &Path, home: &Path, path: &OsStr) -> Result<PathBuf, String> {
    let gh = on_path("gh", path).ok_or("gh is not installed")?;
    // As it is named: what it leads to has the version of a package in its path.
    Open::new(cwd, home)?.refuse(&gh).map(|()| gh)
}

/// Say no to a `program` of Servo's own that a command of a session could have put there, or
/// put another in its place. `home` is Servo's own folder.
pub(super) fn out_of_reach(program: &Path, home: &Path) -> Result<(), String> {
    Open::new(Path::new(""), home)?.refuse(program)
}

/// The first program `name` in the folders of `path`.
fn on_path(name: &str, path: &OsStr) -> Option<PathBuf> {
    let mut folders = std::env::split_paths(path).filter(|folder| folder.is_absolute());
    folders.find_map(|folder| {
        let file = folder.join(name);
        let runs = fs::metadata(&file).is_ok_and(|meta| meta.is_file() && meta.mode() & 0o111 != 0);
        runs.then_some(file)
    })
}

/// Where the program of `runner` is now, or in words why it is another one.
pub(super) fn current(runner: &Runner) -> Result<PathBuf, String> {
    let program = &runner.program;
    if let Some(package) = &runner.package {
        let moved = || {
            let (prefix, _, rest) = brewed(program)?;
            let now = fs::canonicalize(prefix.join(IN_USE).join(package).join(rest)).ok()?;
            (brewed(&now)?.1 == *package).then_some(now)
        };
        let now = moved().or_else(|| fs::canonicalize(program).ok().filter(|now| now == program));
        return now.ok_or_else(|| format!("{package} is no longer installed with Homebrew"));
    }
    if fs::canonicalize(program).ok().as_ref() != Some(program) {
        return Err(format!("{} is not there", program.display()));
    }
    match runner.sha256.as_ref() == Some(&digest(program)?) {
        true => Ok(program.clone()),
        false => Err(format!("{} is another version", program.display())),
    }
}

/// What `program`, which is a whole path without links, reads to start.
pub(super) fn needs(program: &Path) -> Result<Needs, String> {
    let kind = Kind::of(program).ok_or("its program is neither Python nor Node")?;
    let mut needs = Needs {
        reads: vec![program.to_path_buf()],
        closed: Vec::new(),
    };
    let mut modules = Vec::new();
    if kind == Kind::Python {
        let said = ask(kind, program)?;
        if said.library.as_os_str().is_empty() || !said.library.is_dir() {
            return Err(format!(
                "{} does not say where its library is",
                program.display()
            ));
        }
        // One that a framework holds starts this program in turn.
        let app = said.base.join("Resources/Python.app");
        if app.is_dir() {
            modules.push(app.join("Contents/MacOS/Python"));
            needs.reads.push(app);
        }
        let listed = fs::read_dir(&said.modules).into_iter().flatten().flatten();
        let listed = listed.map(|entry| entry.path());
        modules.extend(listed.filter(|path| path.extension() == Some(OsStr::new("so"))));
        needs.closed = said.site;
        needs.closed.push(said.library.join("site-packages"));
        needs.reads.push(said.library);
    }
    needs.reads.extend(libraries(program, &modules));
    Ok(needs)
}

/// Where the program is that a widget calls `name`, for work in `cwd`, unless a command could
/// have put it there. `home` is Servo's own folder, and `path` the owner's `PATH`.
pub(crate) fn named(name: &str, cwd: &Path, home: &Path, path: &OsStr) -> Result<PathBuf, String> {
    let named = match name.starts_with('/') {
        true => PathBuf::from(name),
        false => on_path(name, path).ok_or_else(|| format!("{name} is not on your PATH"))?,
    };
    Open::new(cwd, home)?.refuse(&named).map(|()| named)
}

/// The program of a widget that `named` leads to, and what it reads to start.
pub(crate) fn of_widget(named: &Path, cwd: &Path, home: &Path) -> Result<(PathBuf, Needs), String> {
    let named = named.to_path_buf();
    let mut program = named.clone();
    let mut needs = Needs::default();
    if let Some(kind) = Kind::of(&named) {
        program = ask(kind, &named)?.program;
        Open::new(cwd, home)?.refuse(&program)?;
        needs = self::needs(&program)?;
    }
    // As it is named too: a program can go by the name that it was started with.
    needs.reads.push(named);
    Ok((program, needs))
}

/// Every library that `program` and `modules` are linked to, by the path where the system's
/// own `ldd` finds it. Without `ldd`, the libraries of the system have to do.
#[cfg(target_os = "linux")]
fn libraries(program: &Path, modules: &[PathBuf]) -> Vec<PathBuf> {
    let said = Command::new("/usr/bin/ldd")
        .arg(program)
        .args(modules)
        .env_clear()
        .stdin(std::process::Stdio::null())
        .output();
    let said = said.map(|said| said.stdout).unwrap_or_default();
    let mut found: Vec<PathBuf> = String::from_utf8_lossy(&said)
        .lines()
        .filter_map(|line| line.split_once(" => ")?.1.rsplit_once(" (0x"))
        .map(|(path, _)| PathBuf::from(path))
        .filter(|path| path.is_absolute())
        .collect();
    found.sort();
    found.dedup();
    found
}

/// Have the interpreter at `program` say where it is. It gets no more of the environment than
/// what a shim needs to find it.
fn ask(kind: Kind, program: &Path) -> Result<Said, String> {
    let args = match kind {
        Kind::Python => ["-I", "-S", "-c", ASK_PYTHON].as_slice(),
        Kind::Node => ["-e", ASK_NODE].as_slice(),
    };
    let kept = ["PATH", "HOME"];
    let kept = kept
        .into_iter()
        .filter_map(|name| Some((name, std::env::var_os(name)?)));
    let said = Command::new(program)
        .args(args)
        .env_clear()
        .envs(kept)
        .current_dir("/")
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|error| format!("{} could not be started: {error}", program.display()))?;
    let read = serde_json::from_slice(&said.stdout).ok();
    read.filter(|said: &Said| said.program.is_absolute())
        .ok_or_else(|| {
            let why = String::from_utf8_lossy(&said.stderr);
            let why = why.lines().rfind(|line| !line.trim().is_empty());
            let why = why.unwrap_or("it did not answer").trim();
            format!("{} does not work: {why}", program.display())
        })
}

/// The prefix of Homebrew, the package, and the path in it of a `program` that Homebrew
/// installed.
fn brewed(program: &Path) -> Option<(PathBuf, String, PathBuf)> {
    let parts: Vec<_> = program.components().collect();
    let cellar = Component::Normal(OsStr::new(CELLAR));
    let at = parts.iter().position(|part| *part == cellar)?;
    let package = parts.get(at + 1)?.as_os_str().to_str()?.to_owned();
    // After the version.
    let rest: PathBuf = parts.get(at + 3..)?.iter().collect();
    let is_file = !rest.as_os_str().is_empty();
    is_file.then(|| (parts[..at].iter().collect(), package, rest))
}

fn digest(program: &Path) -> Result<servo_agent_plugin_sdk::Sha256Hex, String> {
    let bytes = fs::read(program);
    let bytes = bytes.map_err(|error| format!("{} cannot be read: {error}", program.display()))?;
    Ok(sha256_hex(&bytes))
}

/// The folders that the commands of a session can write.
struct Open(Vec<PathBuf>);

impl Open {
    fn new(cwd: &Path, home: &Path) -> Result<Self, String> {
        let mut open = vec![
            PathBuf::from("/tmp"),
            PathBuf::from("/var/tmp"),
            std::env::temp_dir(),
        ];
        open.push(home.to_path_buf());
        // Every path starts with an empty one.
        if !cwd.as_os_str().is_empty() {
            open.push(cwd.to_path_buf());
            open.extend(ProjectRoot::resolve(cwd).map(|root| root.as_path().to_path_buf()));
        }
        let trusted = TrustStore::at(home.join(servo_agent_plugin_sdk::TRUST_FILE)).roots();
        let trusted = trusted.map_err(|error| error.problem().to_owned())?;
        open.extend(trusted.iter().map(|root| root.as_path().to_path_buf()));
        let real = |path: PathBuf| fs::canonicalize(&path).unwrap_or(path);
        Ok(Self(open.into_iter().map(real).collect()))
    }

    /// Say no to a `program` that a command could have put there, or put another in its place.
    fn refuse(&self, program: &Path) -> Result<(), String> {
        let (real, on_the_way) = servo_agent_plugin_sdk::follow_links(program);
        for path in on_the_way.iter().chain([&real]) {
            if let Some(open) = self.0.iter().find(|open| path.starts_with(open)) {
                return Err(format!(
                    "{} is in {}, which commands can write",
                    program.display(),
                    open.display()
                ));
            }
        }
        let anyone = |meta: fs::Metadata| meta.permissions().mode() & 0o002 != 0;
        match fs::metadata(&real).is_ok_and(anyone) {
            true => Err(format!("anyone can write {}", real.display())),
            false => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests;
