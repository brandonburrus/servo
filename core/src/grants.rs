//! Project grants the owner gave when asked, kept in `grants.json` under Servo's
//! home. The file is host-only state: sandboxed commands can neither read nor
//! write it, and its format keeps fields this build does not know.
//!
//! The contract is `spec/tech/executors.md#listening-on-this-computer`.

use std::fs::{self, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};
use servo_agent_sdk::{GRANTS_FILE, lock_beside};

use crate::durable::{LOCK_HELD_HINT, LOCK_PATIENCE, atomic_write, lock_exclusive};

/// The format this build writes.
pub(crate) const GRANTS_VERSION: u64 = 1;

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
            .and_then(|value| listen_in(&value, root))
            .unwrap_or_default()
    }

    /// Add `port` to what this project's root may listen on, writing atomically
    /// under the lock. Unknown fields and other projects are kept.
    pub(crate) fn add_listen(&self, root: &Path, port: u16) -> Result<(), String> {
        self.edit(root, |ports| {
            if !ports.contains(&port) {
                ports.push(port);
            }
            true
        })
    }

    /// Remove `port`, or every listen port of this project when `port` is `None`.
    pub(crate) fn forget_listen(&self, root: &Path, port: Option<u16>) -> Result<(), String> {
        self.edit(root, |ports| {
            let before = ports.len();
            match port {
                Some(port) => ports.retain(|each| *each != port),
                None => ports.clear(),
            }
            ports.len() != before
        })
    }

    fn edit(&self, root: &Path, change: impl FnOnce(&mut Vec<u16>) -> bool) -> Result<(), String> {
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
        let mut document = match fs::read(&self.path) {
            Ok(bytes) if bytes.is_empty() => json!({}),
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|error| {
                format!(
                    "{} is not valid JSON: {error}; fix or remove it, then try again",
                    self.path.display()
                )
            })?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => json!({}),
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
        let mut ports = listen_from_object(project);
        if !change(&mut ports) {
            return Ok(());
        }
        if ports.is_empty() {
            project.remove("listen");
        } else {
            project.insert(
                "listen".to_owned(),
                Value::Array(ports.into_iter().map(Value::from).collect()),
            );
        }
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
    match fs::read(path) {
        Ok(bytes) if bytes.is_empty() => Ok(json!({})),
        Ok(bytes) => {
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
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(json!({})),
        Err(error) => Err(format!("could not read {}: {error}", path.display())),
    }
}

fn listen_in(value: &Value, root: &Path) -> Option<Vec<u16>> {
    let projects = value.get("projects")?.as_object()?;
    let project = projects.get(&root_key(root))?.as_object()?;
    Some(listen_from_object(project))
}

fn listen_from_object(project: &Map<String, Value>) -> Vec<u16> {
    project
        .get("listen")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_u64().and_then(|port| u16::try_from(port).ok()))
                .collect()
        })
        .unwrap_or_default()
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
