//! Project grants the owner gave when asked, kept in `grants.json` under Servo's
//! home. The file is host-only state: sandboxed commands can neither read nor
//! write it, and its format keeps fields this build does not know.
//!
//! The contract is `spec/tech/executors.md#listening-on-this-computer`, and for sites
//! `spec/tech/browser.md#which-sites`.

use std::fs::{self, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use servo_agent_sdk::helpers::files;
use servo_agent_sdk::{AgentProgram, GRANTS_FILE, ProgramPlace, lock_beside};

use crate::durable::{LOCK_HELD_HINT, LOCK_PATIENCE, atomic_write, lock_exclusive};

/// The format this build writes.
pub(crate) const GRANTS_VERSION: u64 = 1;

/// The most bytes read of the file.
const MOST_GRANTS: u64 = 16 * 1024 * 1024;

/// The ports that jobs of a project may listen on.
const LISTEN: &str = "listen";

/// The sites that a browser may open for a project.
const SITES: &str = "sites";

/// The programs that agents of a project may be.
const PROGRAMS: &str = "programs";

/// What the owner said of a program for one project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct ProgramGrant {
    name: AgentProgram,
    place: ProgramPlace,
}

/// Which programs the owner lets be agents, for each project.
#[derive(Clone, Debug)]
pub struct ProgramGrants(GrantsStore);

impl ProgramGrants {
    /// Those kept in `servo_home`.
    #[must_use]
    pub fn at(servo_home: &Path) -> Self {
        Self(GrantsStore::at(servo_home))
    }

    /// Where `program` may work for the project at `root`. A broken file allows nothing.
    #[must_use]
    pub fn allowed(&self, root: &Path, program: AgentProgram) -> Option<ProgramPlace> {
        let grants: Vec<ProgramGrant> = read(&self.0.path)
            .ok()
            .and_then(|value| stored_in(&value, root, PROGRAMS))?;
        let grant = grants.into_iter().find(|grant| grant.name == program)?;
        Some(grant.place)
    }

    /// Let `program` work at `place` for the project at `root`.
    ///
    /// # Errors
    ///
    /// Why the file could not be read or replaced.
    pub fn allow(
        &self,
        root: &Path,
        program: AgentProgram,
        place: ProgramPlace,
    ) -> Result<(), String> {
        self.0
            .edit(root, PROGRAMS, |grants: &mut Vec<ProgramGrant>| {
                grants.retain(|grant| grant.name != program);
                grants.push(ProgramGrant {
                    name: program,
                    place,
                });
                true
            })
    }
}

/// When each of them was allowed.
const SITE_DATES: &str = "site_dates";

/// A site that the owner allowed for a project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrantedSite {
    pub site: String,
    /// As RFC 3339. None for one from a build that did not write it down.
    pub since: Option<String>,
}

/// The sites that a browser may open for each project, by the owner's answers. A project is named
/// by its root, and each worktree of a repository is one.
#[must_use]
pub fn granted_sites(servo_home: &Path) -> Vec<(PathBuf, Vec<GrantedSite>)> {
    let value = read(&GrantsStore::at(servo_home).path).unwrap_or_default();
    let projects = value.get("projects").and_then(Value::as_object);
    let projects = projects.into_iter().flatten();
    projects
        .filter_map(|(root, project)| Some((PathBuf::from(root), dated(project.as_object()?))))
        .filter(|(_, sites)| !sites.is_empty())
        .collect()
}

fn dated(project: &Map<String, Value>) -> Vec<GrantedSite> {
    let dates = project.get(SITE_DATES);
    let since = |site: &str| dates?.get(site)?.as_str().map(str::to_owned);
    stored::<String>(project, SITES)
        .into_iter()
        .map(|site| GrantedSite {
            since: since(&site),
            site,
        })
        .collect()
}

/// Take back that a browser may open `site` for the project at `root`.
pub fn forget_granted_site(servo_home: &Path, root: &Path, site: &str) -> Result<(), String> {
    GrantsStore::at(servo_home).forget_site(root, site)
}

/// The project grants store at `servo_home/grants.json`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GrantsStore {
    path: PathBuf,
}

impl GrantsStore {
    /// The store in `servo_home`.
    #[must_use]
    pub(crate) fn at(servo_home: &Path) -> Self {
        Self {
            path: servo_home.join(GRANTS_FILE),
        }
    }

    /// The file this store reads and replaces.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// The local ports this project's root may listen on, in the order stored.
    ///
    /// A file that cannot be read or names nothing this build understands is
    /// reported as none, so a broken file never grants a port.
    #[must_use]
    pub(crate) fn listen(&self, root: &Path) -> Vec<u16> {
        read(&self.path)
            .ok()
            .and_then(|value| stored_in(&value, root, LISTEN))
            .unwrap_or_default()
    }

    /// Add `port` to what this project's root may listen on, writing atomically
    /// under the lock. Unknown fields and other projects are kept.
    pub(crate) fn add_listen(&self, root: &Path, port: u16) -> Result<(), String> {
        self.edit(root, LISTEN, |ports: &mut Vec<u16>| {
            if !ports.contains(&port) {
                ports.push(port);
            }
            true
        })
    }

    /// Remove `port`, or every listen port of this project when `port` is `None`.
    pub(crate) fn forget_listen(&self, root: &Path, port: Option<u16>) -> Result<(), String> {
        self.edit(root, LISTEN, |ports: &mut Vec<u16>| {
            let before = ports.len();
            match port {
                Some(port) => ports.retain(|each| *each != port),
                None => ports.clear(),
            }
            ports.len() != before
        })
    }

    /// The sites that a browser may open for this project's root, in the order stored. A broken
    /// file never grants one.
    #[must_use]
    pub(crate) fn sites(&self, root: &Path) -> Vec<String> {
        read(&self.path)
            .ok()
            .and_then(|value| stored_in(&value, root, SITES))
            .unwrap_or_default()
    }

    /// Add `site` to what a browser may open for this project's root.
    pub(crate) fn add_site(&self, root: &Path, site: &str) -> Result<(), String> {
        self.edit(root, SITES, |sites: &mut Vec<String>| {
            if !sites.iter().any(|each| each == site) {
                sites.push(site.to_owned());
            }
            true
        })
    }

    pub(crate) fn forget_site(&self, root: &Path, site: &str) -> Result<(), String> {
        self.edit(root, SITES, |sites: &mut Vec<String>| {
            let before = sites.len();
            sites.retain(|each| each != site);
            sites.len() != before
        })
    }

    /// Change the list under `name` of this project, which goes once it is empty.
    fn edit<T: Serialize + DeserializeOwned>(
        &self,
        root: &Path,
        name: &str,
        change: impl FnOnce(&mut Vec<T>) -> bool,
    ) -> Result<(), String> {
        if let Some(parent) = self.path.parent() {
            ensure_private_dir(parent).map_err(|error| {
                format!(
                    "could not create the grants directory {}: {error}",
                    parent.display()
                )
            })?;
        }
        let lock_path = lock_beside(&self.path);
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true);
        let lock_file =
            crate::durable::open_private(&lock_path, &mut options).map_err(|error| {
                format!(
                    "could not open the grants lock {}: {error}",
                    lock_path.display()
                )
            })?;
        let _lock = lock_exclusive(lock_file, LOCK_PATIENCE).map_err(|error| {
            format!(
                "could not take the grants lock {}: {error}; {LOCK_HELD_HINT}",
                lock_path.display()
            )
        })?;
        let mut document = match files::read(&self.path, MOST_GRANTS) {
            Ok(None) => json!({}),
            Ok(Some(bytes)) if bytes.is_empty() => json!({}),
            Ok(Some(bytes)) => serde_json::from_slice(&bytes).map_err(|error| {
                format!(
                    "{} is not valid JSON: {error}; fix or remove it, then try again",
                    self.path.display()
                )
            })?,
            Err(error) => {
                return Err(format!("could not read {}: {error}", self.path.display()));
            }
        };
        let Some(object) = document.as_object_mut() else {
            return Err(format!(
                "{} does not hold a JSON object; fix or remove it, then try again",
                self.path.display()
            ));
        };
        if let Some(version) = object.get("version")
            && version.as_u64() != Some(GRANTS_VERSION)
        {
            return Err(format!(
                "{} is version {}, and this build reads version {GRANTS_VERSION}; fix or remove it, then try again",
                self.path.display(),
                version
            ));
        }
        object
            .entry("version")
            .or_insert_with(|| Value::from(GRANTS_VERSION));
        let key = root_key(root);
        let projects = object
            .entry("projects")
            .or_insert_with(|| Value::Object(Map::new()));
        let projects = projects.as_object_mut().ok_or_else(|| {
            format!(
                "{} has a projects value that is not an object",
                self.path.display()
            )
        })?;
        let project = projects
            .entry(key)
            .or_insert_with(|| Value::Object(Map::new()));
        let project = project.as_object_mut().ok_or_else(|| {
            format!(
                "{} has a project entry that is not an object",
                self.path.display()
            )
        })?;
        let known: Vec<String> = stored(project, SITES);
        let mut granted = stored(project, name);
        if !change(&mut granted) {
            return Ok(());
        }
        if granted.is_empty() {
            project.remove(name);
        } else {
            let granted = granted.into_iter().map(|each| json!(each)).collect();
            project.insert(name.to_owned(), Value::Array(granted));
        }
        date_sites(project, &known);
        if project.is_empty() {
            projects.remove(&root_key(root));
        }
        let mut text = serde_json::to_string_pretty(&document)
            .map_err(|error| format!("could not encode the grants file: {error}"))?;
        text.push('\n');
        atomic_write(&self.path, text.as_bytes())
            .map_err(|error| format!("could not write {}: {error}", self.path.display()))
    }
}

/// The key one project root is filed under: its canonical path as text.
fn root_key(root: &Path) -> String {
    fs::canonicalize(root)
        .unwrap_or_else(|_| root.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

fn read(path: &Path) -> Result<Value, String> {
    match files::read(path, MOST_GRANTS) {
        Ok(None) => Ok(json!({})),
        Ok(Some(bytes)) if bytes.is_empty() => Ok(json!({})),
        Ok(Some(bytes)) => {
            let value: Value = serde_json::from_slice(&bytes)
                .map_err(|error| format!("{} is not valid JSON: {error}", path.display()))?;
            if let Some(version) = value.get("version")
                && version.as_u64() != Some(GRANTS_VERSION)
            {
                return Err(format!(
                    "{} is an unsupported grants version",
                    path.display()
                ));
            }
            Ok(value)
        }
        Err(error) => Err(format!("could not read {}: {error}", path.display())),
    }
}

fn stored_in<T: DeserializeOwned>(value: &Value, root: &Path, name: &str) -> Option<Vec<T>> {
    let projects = value.get("projects")?.as_object()?;
    let project = projects.get(&root_key(root))?.as_object()?;
    Some(stored(project, name))
}

/// The list under `name`, without what this build does not understand.
fn stored<T: DeserializeOwned>(project: &Map<String, Value>, name: &str) -> Vec<T> {
    let items = project.get(name).and_then(Value::as_array);
    let items = items.into_iter().flatten();
    items.filter_map(|item| T::deserialize(item).ok()).collect()
}

/// Write down when the sites that are not in `known` were allowed, and drop what is gone.
fn date_sites(project: &mut Map<String, Value>, known: &[String]) {
    let sites: Vec<String> = stored(project, SITES);
    let mut dates = match project.remove(SITE_DATES) {
        Some(Value::Object(dates)) => dates,
        _ => Map::new(),
    };
    dates.retain(|site, _| sites.contains(site));
    for site in sites.into_iter().filter(|site| !known.contains(site)) {
        dates.insert(site, json!(jiff::Timestamp::now().to_string()));
    }
    if !dates.is_empty() {
        project.insert(SITE_DATES.to_owned(), Value::Object(dates));
    }
}

fn ensure_private_dir(path: &Path) -> io::Result<()> {
    fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = fs::metadata(path)?.permissions().mode();
        if mode & 0o077 != 0 {
            fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
