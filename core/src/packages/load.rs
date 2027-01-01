//! What of the installed packages a session gets.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use nix::fcntl::{Flock, FlockArg};
use servo_agent_plugin_sdk::packages::{
    Package, PackageAgent, PackageCommand, PackageHook, PackagePiece, PackageProgram,
    PackageServer, PackageSkill, PackageText, PackageTransport, PackageValue, PackageWarning,
    Packages,
};

use super::contents::{self, BIN_DIR, CommandText, Contents, Format, Http, Stdio, Transport};
use super::harness::Harness;
use super::hooks::Hook;
use super::record::{self, Installed, Places};
use super::settings::{Grant, PackagesConfig};
use super::{files, standard};
use servo_agent_plugin_sdk::packages::{Placeholder, placeholders};

/// Whether an installed package loads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    On,
    /// The owner turned it off.
    Off,
    /// Its files are not the ones that were approved.
    Changed,
    /// It has parts that were never shown, which stay off.
    PartlyApproved(usize),
}

/// The locks on the copies that sessions of this process run from, held until it ends.
///
/// They keep the files of a running server in place when its package is removed.
static IN_USE: Mutex<BTreeMap<PathBuf, Flock<File>>> = Mutex::new(BTreeMap::new());

/// Read the packages of the servo home `home` for a session in `project`, each only when its
/// files are still those that the owner approved.
///
/// A package that cannot load is left out with a warning, and never stops a start.
#[must_use]
pub fn load(home: &Path, config: &PackagesConfig, project: &Path) -> Packages {
    let places = Places::new(home);
    if !record::exists(&places) {
        return Packages::default();
    }
    let installed = match record::read(&places) {
        Ok(installed) => installed,
        Err(error) => {
            let warning = PackageWarning::new(error.problem(), error.hint());
            return Packages::new(Vec::new(), vec![warning]);
        }
    };
    let mut packages = Packages::default();
    for installed in installed {
        if config.is_disabled(&installed.name) {
            continue;
        }
        let (installed, checked) = used_now(&places, installed);
        match checked {
            Err(problem) => packages.warnings.push(PackageWarning::new(
                format!("the Agent Plugin {} is off: {problem}", installed.name),
                format!(
                    "get the approved files again with servo plugin update {0}, or remove it with \
                     servo plugin rm {0}",
                    installed.name
                ),
            )),
            Ok((contents, unapproved)) => {
                if unapproved > 0 {
                    packages.warnings.push(PackageWarning::new(
                        format!(
                            "the Agent Plugin {} has {unapproved} part(s) that you were never \
                             shown, and they are off",
                            installed.name
                        ),
                        "remove it and add it again to see them",
                    ));
                }
                let env = Filling::new(&places, &installed, config, project);
                packages.list.push(env.package(contents));
            }
        }
    }
    packages
}

/// A plugin for Servo itself that the owner installed, and that may start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadedHarness {
    /// The package that it is in.
    pub name: String,
    pub version: Option<String>,
    pub description: Option<String>,
    /// The installed copy, which nothing changes.
    pub root: PathBuf,
    pub harness: Harness,
    /// What the owner granted it of the environment and the secrets.
    pub env: BTreeMap<String, PackageValue>,
}

/// The plugins for Servo itself of the servo home `home`, as [`load`] has the other parts.
/// Whatever is wrong with their packages is said there.
#[must_use]
pub fn harnesses(home: &Path, config: &PackagesConfig) -> Vec<LoadedHarness> {
    let places = Places::new(home);
    if !record::exists(&places) {
        return Vec::new();
    }
    let installed = record::read(&places).unwrap_or_default().into_iter();
    let installed = installed.filter(|it| it.has_harness() && !config.is_disabled(&it.name));
    let loaded = installed.filter_map(|installed| {
        let (installed, checked) = used_now(&places, installed);
        let (contents, _) = checked.ok()?;
        let grants = config.grants(&installed.name);
        let env = grants.iter();
        let env = env.map(|(name, grant)| (name.clone(), PackageValue(vec![piece(grant)])));
        Some(LoadedHarness {
            root: places.copy(&installed.name, &installed.digest),
            harness: contents.harness?,
            version: contents.version,
            description: contents.description,
            env: env.collect(),
            name: installed.name,
        })
    });
    loaded.collect()
}

/// An installed package, for a listing.
#[derive(Clone, Debug)]
pub struct Status {
    pub installed: Installed,
    pub state: State,
    /// The variables that its servers need and that it was not given.
    pub missing: BTreeSet<String>,
    /// What of it was approved, or `None` when its files are not those that were.
    pub contents: Option<Contents>,
}

/// Every installed package with its state.
///
/// # Errors
///
/// The record of them cannot be read.
pub fn states(home: &Path, config: &PackagesConfig) -> Result<Vec<Status>, super::PackageError> {
    let places = Places::new(home);
    let installed = record::read(&places)?;
    let states = installed.into_iter().map(|installed| {
        let (state, missing, contents) = match checked(&places, &installed) {
            Err(_) => (State::Changed, BTreeSet::new(), None),
            Ok((contents, unapproved)) => {
                let state = match unapproved {
                    _ if config.is_disabled(&installed.name) => State::Off,
                    0 => State::On,
                    _ => State::PartlyApproved(unapproved),
                };
                let missing = missing_variables(&contents, config);
                (state, missing, Some(contents))
            }
        };
        Status {
            installed,
            state,
            missing,
            contents,
        }
    });
    Ok(states.collect())
}

/// [`used`], once more when the package was updated since the record was read.
fn used_now(
    places: &Places,
    installed: Installed,
) -> (Installed, Result<(Contents, usize), String>) {
    let first = used(places, &installed);
    if first.is_err()
        && let Ok(now) = record::read(places)
        && let Some(now) = now
            .into_iter()
            .find(|now| now.name == installed.name && now.digest != installed.digest)
    {
        let again = used(places, &now);
        return (now, again);
    }
    (installed, first)
}

/// What is in the copy of `installed`, when its files are the ones that were approved, and
/// how many parts of it were not.
fn checked(places: &Places, installed: &Installed) -> Result<(Contents, usize), String> {
    let copy = places.copy(&installed.name, &installed.digest);
    let changed = "its files are not the ones you approved";
    match files::fingerprint(&copy, Some(&installed.brought)) {
        Ok(now) if now.sha256 == installed.digest => {}
        Ok(_) => return Err(changed.to_owned()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err("its files are gone".to_owned());
        }
        Err(error) => return Err(format!("its files could not be checked: {error}")),
    }
    let contents = contents::read(&copy, &installed.name, installed.entry.as_ref());
    let mut contents = contents.map_err(|error| error.problem().to_owned())?;
    if contents.name != installed.name {
        return Err(changed.to_owned());
    }
    let unapproved = contents.keep_only(|part| installed.approved.iter().any(|it| it == part));
    Ok((contents, unapproved))
}

/// [`checked`], with the copy held until this process ends when it passes. One that does not is
/// let go of at once, so that the approved files can be put back in its place.
fn used(places: &Places, installed: &Installed) -> Result<(Contents, usize), String> {
    let copy = places.copy(&installed.name, &installed.digest);
    // Before anything is read, so that a removal at this moment leaves the files alone.
    let lock = hold(places, installed, &copy)
        .map_err(|error| format!("it could not be locked: {error}"))?;
    let checked = checked(places, installed)?;
    if let Some(lock) = lock {
        in_use().insert(copy, lock);
    }
    Ok(checked)
}

fn in_use() -> MutexGuard<'static, BTreeMap<PathBuf, Flock<File>>> {
    IN_USE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The lock on `copy`, or `None` when this process has it already.
fn hold(
    places: &Places,
    installed: &Installed,
    copy: &Path,
) -> std::io::Result<Option<Flock<File>>> {
    if in_use().contains_key(copy) {
        return Ok(None);
    }
    let file = places.use_lock(&installed.name, &installed.digest)?;
    // It is held alone only for the moment in which an unused copy is removed.
    let lock = Flock::lock(file, FlockArg::LockSharedNonblock).map_err(|(_, error)| error)?;
    Ok(Some(lock))
}

/// Fills in what the parts of one package leave open.
struct Filling<'a> {
    installed: &'a Installed,
    root: PathBuf,
    data: PathBuf,
    grants: BTreeMap<String, Grant>,
    project: &'a Path,
}

impl<'a> Filling<'a> {
    fn new(
        places: &Places,
        installed: &'a Installed,
        config: &PackagesConfig,
        project: &'a Path,
    ) -> Self {
        Self {
            installed,
            root: places.copy(&installed.name, &installed.digest),
            data: places.data(&installed.name),
            grants: config.grants(&installed.name),
            project,
        }
    }

    fn package(&self, contents: Contents) -> Package {
        let mut package = Package::new(&*self.installed.name, &self.root, &self.data);
        let below = |path: &str| match path {
            "" => self.root.clone(),
            path => self.root.join(path),
        };
        for skill in contents.skills {
            let dir = below(&skill.path);
            package.skills.push(PackageSkill::new(skill.name, dir));
        }
        for agent in contents.agents {
            let file = below(&agent.path);
            let mut loaded = PackageAgent::new(agent.name, file);
            loaded.for_copilot = agent.for_copilot;
            package.agents.push(loaded);
        }
        for command in contents.commands {
            let text = match command.text {
                CommandText::File(path) => PackageText::File(below(&path)),
                CommandText::Inline(text) => PackageText::Inline(text),
            };
            package.commands.push(PackageCommand::new(
                command.name,
                text,
                command.description,
                command.argument_hint,
            ));
        }
        for server in contents.servers {
            let transport = match &server.transport {
                Transport::Stdio(stdio) => self.stdio(stdio, contents.format),
                Transport::Http(http) => self.http(http, contents.format),
            };
            package
                .servers
                .push(PackageServer::new(server.command, server.name, transport));
        }
        for hook in contents.hooks {
            package.hooks.push(self.hook(hook, contents.format));
        }
        if !contents.programs.is_empty() {
            package.programs = Some(self.root.join(BIN_DIR));
        }
        package
    }

    fn hook(&self, hook: Hook, format: Format) -> PackageHook {
        // Those for Copilot have its variables in a package of the standard too.
        let format = match hook.dialect.is_copilot() {
            true => Format::Copilot,
            false => format,
        };
        let folder = match hook.folder.as_deref() {
            None | Some("") => self.root.clone(),
            Some(folder) => self.root.join(folder),
        };
        let program = match hook.program {
            PackageProgram::Shell(line) => PackageProgram::Shell(self.fill_folders(&line, format)),
            PackageProgram::Direct { program, args } => PackageProgram::Direct {
                program: match program.strip_prefix("./") {
                    Some(path) if format == Format::Standard => {
                        self.root.join(path).display().to_string()
                    }
                    // The standard fills in nothing there.
                    _ if format == Format::Standard => program,
                    // A path, and not a name to look for on `PATH`.
                    _ if hook.dialect.is_copilot() && program.contains('/') => {
                        let program = self.fill_folders(&program, format);
                        folder.join(program).display().to_string()
                    }
                    _ => self.fill_project(&self.fill_folders(&program, format)),
                },
                args: args
                    .iter()
                    .map(|arg| match format {
                        Format::Standard => self.fill_folders(arg, format),
                        _ => self.fill_project(&self.fill_folders(arg, format)),
                    })
                    .collect(),
            },
        };
        let mut filled = PackageHook::new(hook.event, hook.dialect, program);
        let own = hook.env.iter().map(|(name, value)| {
            let value = PackageValue::text(self.fill_project(&self.fill_folders(value, format)));
            (name.clone(), value)
        });
        filled.env = self.program_environment(format, own).into_iter().collect();
        filled.folder = hook.dialect.is_copilot().then_some(folder);
        filled.starts = hook.starts;
        filled.only = hook.only;
        filled.timeout = Duration::from_secs(hook.timeout_s);
        filled.in_background = hook.in_background;
        filled
    }

    /// `text` with the folders of the package filled in, and nothing else: a hook's program
    /// reads its other variables itself.
    fn fill_folders(&self, text: &str, format: Format) -> String {
        let mut filled = String::new();
        let mut at = 0;
        for found in placeholders(text) {
            let known = format.own_variables().contains(&found.name);
            let folder = match found.name {
                name if known && name.ends_with("PLUGIN_ROOT") => &self.root,
                name if known && name.ends_with("PLUGIN_DATA") => &self.data,
                _ => continue,
            };
            filled.push_str(&text[at..found.from]);
            filled.push_str(&folder.display().to_string());
            at = found.to;
        }
        filled.push_str(&text[at..]);
        filled
    }

    /// `text` with the project filled in. Never for a line that a shell reads, because
    /// anybody can choose the name of a folder: the shell takes it from the variable.
    fn fill_project(&self, text: &str) -> String {
        text.replace("${CLAUDE_PROJECT_DIR}", &self.project.display().to_string())
    }

    /// The environment of a program of the package, whether it is a hook or a server: what the
    /// package sets for it in `own`, its folders, and what the owner granted. The owner's
    /// counts before the package's.
    fn program_environment(
        &self,
        format: Format,
        own: impl IntoIterator<Item = (String, PackageValue)>,
    ) -> BTreeMap<String, PackageValue> {
        let granted = self.grants.iter();
        let granted = granted.map(|(name, grant)| (name.clone(), PackageValue(vec![piece(grant)])));
        // The last one of a name counts.
        let given = self.folders(format).into_iter().chain(granted);
        own.into_iter().chain(given).collect()
    }

    fn stdio(&self, stdio: &Stdio, format: Format) -> Result<PackageTransport, PackageWarning> {
        let program = match format {
            // The standard has the command as it is written.
            Format::Standard => PackageValue::text(&*stdio.command),
            _ => self.fill(&stdio.command, format)?,
        };
        let program = match program.as_text() {
            Some(text) if text.starts_with("./") => {
                PackageValue::text(self.root.join(&text[2..]).display().to_string())
            }
            _ => program,
        };
        let cwd = match &stdio.cwd {
            None => self.root.clone(),
            Some(cwd) => {
                let filled = self.fill(cwd, format)?;
                // `join` keeps a folder that is absolute already.
                let text = filled.as_text().ok_or_else(|| {
                    PackageWarning::new(
                        "the folder it starts in is a secret",
                        "give the variable a plain value",
                    )
                })?;
                let folder = self.root.join(text);
                if !below(&folder, &self.root) && !below(&folder, &self.data) {
                    return Err(PackageWarning::new(
                        format!("it starts in {}, outside the plugin", folder.display()),
                        "a server has to start in the plugin's own folder or its data folder",
                    ));
                }
                folder
            }
        };
        let args = stdio.args.iter().map(|arg| self.fill(arg, format));
        let own = stdio
            .env
            .iter()
            .map(|(name, value)| Ok((name.clone(), self.fill(value, format)?)))
            .collect::<Result<Vec<_>, PackageWarning>>()?;
        Ok(PackageTransport::Stdio {
            program,
            args: args.collect::<Result<_, _>>()?,
            env: self.program_environment(format, own).into_iter().collect(),
            cwd,
        })
    }

    fn http(&self, http: &Http, format: Format) -> Result<PackageTransport, PackageWarning> {
        // The standard fills in nothing here.
        let fill = |text: &str| match format {
            Format::Standard => Ok(PackageValue::text(text)),
            _ => self.fill(text, format),
        };
        let url = fill(&http.url)?;
        if let Some(address) = url.as_text()
            && let Err(problem) = standard::check_url(&address)
        {
            return Err(PackageWarning::new(problem, "check the variable in it"));
        }
        let headers = http
            .headers
            .iter()
            .map(|(name, value)| Ok((name.clone(), fill(value)?)))
            .collect::<Result<_, PackageWarning>>()?;
        Ok(PackageTransport::Http {
            url,
            headers,
            sse: http.sse,
        })
    }

    /// The variables that name the folders of the package.
    fn folders(&self, format: Format) -> Vec<(String, PackageValue)> {
        let names = format.own_variables().iter();
        names
            .map(|name| {
                let folder = match *name {
                    "CLAUDE_PROJECT_DIR" => self.project,
                    name if name.ends_with("ROOT") => &self.root,
                    _ => &self.data,
                };
                (
                    (*name).to_owned(),
                    PackageValue::text(folder.display().to_string()),
                )
            })
            .collect()
    }

    /// `text` with its placeholders filled in: the folders of the package, and in Claude
    /// Code's format the variables that the owner granted, else their defaults.
    fn fill(&self, text: &str, format: Format) -> Result<PackageValue, PackageWarning> {
        let folders = self.folders(format);
        let mut pieces = Vec::new();
        let mut plain = String::new();
        let mut at = 0;
        for Placeholder {
            name,
            default,
            from,
            to,
            ..
        } in placeholders(text)
        {
            let folder = folders.iter().find(|(folder, _)| folder == name);
            // The standard has no others, so one of them is text there.
            if folder.is_none() && format == Format::Standard {
                continue;
            }
            plain.push_str(&text[at..from]);
            at = to;
            if let Some((_, value)) = folder {
                plain.push_str(&value.as_text().unwrap_or_default());
                continue;
            }
            match (self.grants.get(name), default) {
                (Some(Grant::Value(value)), _) => plain.push_str(value),
                (Some(grant), _) => {
                    if !plain.is_empty() {
                        pieces.push(PackagePiece::Text(std::mem::take(&mut plain)));
                    }
                    pieces.push(piece(grant));
                }
                (None, Some(default)) => plain.push_str(default),
                (None, None) => return Err(self.missing(name)),
            }
        }
        plain.push_str(&text[at..]);
        if !plain.is_empty() || pieces.is_empty() {
            pieces.push(PackagePiece::Text(plain));
        }
        Ok(PackageValue(pieces))
    }

    fn missing(&self, name: &str) -> PackageWarning {
        PackageWarning::new(
            format!(
                "it needs the variable {name}, which {} does not have",
                self.installed.name
            ),
            format!(
                "give it one in ~/.servo/config.json, at {}.overrides.{}.env.{name}",
                crate::config::packages_key(),
                self.installed.name
            ),
        )
    }
}

fn piece(grant: &Grant) -> PackagePiece {
    match grant {
        Grant::Value(value) => PackagePiece::Text(value.clone()),
        Grant::Secret(name) => PackagePiece::Secret(name.clone()),
        Grant::Env(name) => PackagePiece::Env(name.clone()),
    }
}

/// The variables that the servers of `contents` need, because they have no default for them,
/// and that `config` gives no value for.
#[must_use]
pub fn missing_variables(contents: &Contents, config: &PackagesConfig) -> BTreeSet<String> {
    let grants = config.grants(&contents.name);
    let needed = contents.variables.iter();
    needed
        .filter(|(name, has_default)| !**has_default && !grants.contains_key(*name))
        .map(|(name, _)| name.clone())
        .collect()
}

/// Whether `path` is `folder` or in it, as both are written.
fn below(path: &Path, folder: &Path) -> bool {
    path.starts_with(folder)
        && !path
            .components()
            .any(|part| part == std::path::Component::ParentDir)
}

#[cfg(test)]
mod tests;
