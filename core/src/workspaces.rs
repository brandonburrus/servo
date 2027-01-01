//! What an owner calls their projects, and which of them they hid.
//!
//! It is kept in one file in the Servo home, by the root of each project, and says nothing
//! of what a project may do: that is the trust store's to say. Only an app shows any of it.

use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use servo_agent_plugin_sdk::{WORKSPACES_FILE, lock_beside};

use crate::durable::{LOCK_HELD_HINT, LOCK_PATIENCE, atomic_write, lock_exclusive, open_private};

const VERSION: u64 = 1;

/// The largest file that is read.
const SIZE_MOST: u64 = 4 * 1024 * 1024;

/// What the owner said about one project. Nothing in it is what an app shows by default.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkspaceMark {
    pub name: Option<String>,
    pub icon: Option<String>,
    pub color: Option<String>,
    /// When it was hidden, in RFC 3339. A session that was started later shows it again.
    pub hidden_at: Option<String>,
    /// When it was made from an app, in RFC 3339.
    pub created_at: Option<String>,
}

/// Why the file could not be read or changed, with what to do about it.
#[derive(Debug)]
pub struct WorkspacesError {
    problem: String,
    hint: String,
}

impl WorkspacesError {
    #[must_use]
    pub fn hint(&self) -> &str {
        &self.hint
    }
}

impl fmt::Display for WorkspacesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.problem)
    }
}

impl std::error::Error for WorkspacesError {}

type Result<T> = std::result::Result<T, WorkspacesError>;

/// The file that holds it. Reading takes no lock, since a change replaces the file whole.
#[derive(Clone, Debug)]
pub struct WorkspaceMarks {
    path: PathBuf,
}

impl WorkspaceMarks {
    /// Those of the Servo home at `home`.
    #[must_use]
    pub fn new(home: &Path) -> Self {
        Self {
            path: home.join(WORKSPACES_FILE),
        }
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// What the owner said, by the root of each project.
    pub fn read(&self) -> Result<BTreeMap<PathBuf, WorkspaceMark>> {
        let file = self.read_file()?;
        let entries = file.get("workspaces").and_then(Value::as_object);
        let entries = entries.into_iter().flatten();
        Ok(entries
            .map(|(root, entry)| (PathBuf::from(root), mark(entry)))
            .collect())
    }

    /// Have `change` say something else about the project at `root`. What else its entry
    /// holds, from a later version, stays.
    pub fn change(&self, root: &str, change: impl FnOnce(&mut WorkspaceMark)) -> Result<()> {
        let writable = "check that servo's home directory is writable by you";
        let failed = |did: &str, error: &io::Error| {
            let hint = match error.kind() {
                io::ErrorKind::TimedOut => LOCK_HELD_HINT,
                _ => writable,
            };
            self.error(format!("could not be {did}: {error}"), hint)
        };
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true);
        let lock = open_private(&lock_beside(&self.path), &mut options)
            .and_then(|file| lock_exclusive(file, LOCK_PATIENCE));
        let _lock = lock.map_err(|error| failed("locked", &error))?;

        let mut file = self.read_file()?;
        file.insert("version".to_owned(), VERSION.into());
        let entries = object_in(&mut file, "workspaces");
        let entry = object_in(entries, root);
        let mut said = mark(&Value::Object(entry.clone()));
        change(&mut said);
        let fields = [
            ("name", said.name),
            ("icon", said.icon),
            ("color", said.color),
            ("hidden_at", said.hidden_at),
            ("created_at", said.created_at),
        ];
        for (key, value) in fields {
            match value {
                Some(value) => entry.insert(key.to_owned(), value.into()),
                None => entry.remove(key),
            };
        }
        let text = format!("{:#}\n", Value::Object(file));
        atomic_write(&self.path, text.as_bytes()).map_err(|error| failed("written", &error))
    }

    fn read_file(&self) -> Result<Map<String, Value>> {
        let hint = "fix or remove the file, which only holds the names and looks of projects";
        let size = match fs::metadata(&self.path) {
            Ok(found) => found.len(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Map::new()),
            Err(error) => return Err(self.error(format!("could not be read: {error}"), hint)),
        };
        if size > SIZE_MOST {
            return Err(self.error("is too large".to_owned(), hint));
        }
        let text = fs::read_to_string(&self.path)
            .map_err(|error| self.error(format!("could not be read: {error}"), hint))?;
        let file: Map<String, Value> = serde_json::from_str(&text)
            .map_err(|error| self.error(format!("is not valid: {error}"), hint))?;
        match file.get("version").and_then(Value::as_u64) {
            Some(VERSION) => Ok(file),
            Some(version) if version > VERSION => {
                Err(self.error("was written by a later Servo".to_owned(), "update Servo"))
            }
            _ => Err(self.error("has no version that Servo knows".to_owned(), hint)),
        }
    }

    fn error(&self, problem: String, hint: &str) -> WorkspacesError {
        WorkspacesError {
            problem: format!("{} {problem}", self.path.display()),
            hint: hint.to_owned(),
        }
    }
}

fn mark(entry: &Value) -> WorkspaceMark {
    let text = |key: &str| entry.get(key).and_then(Value::as_str).map(str::to_owned);
    WorkspaceMark {
        name: text("name"),
        icon: text("icon"),
        color: text("color"),
        hidden_at: text("hidden_at"),
        created_at: text("created_at"),
    }
}

/// The object at `key`, which is made when something else or nothing is there.
fn object_in<'a>(map: &'a mut Map<String, Value>, key: &str) -> &'a mut Map<String, Value> {
    let value = map.entry(key).or_insert(Value::Null);
    if !value.is_object() {
        *value = Value::Object(Map::new());
    }
    match value {
        Value::Object(map) => map,
        _ => unreachable!("it was made an object"),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn what_was_said_is_kept_with_what_a_later_version_adds() {
        let home = tempfile::tempdir().unwrap();
        let marks = WorkspaceMarks::new(home.path());
        assert_eq!(marks.read().unwrap(), BTreeMap::new());
        let later = json!({
            "version": 1, "order": ["/b"],
            "workspaces": {"/a": {"name": "One", "color": "teal", "pinned": true}},
        });
        fs::write(marks.path(), later.to_string()).unwrap();
        marks
            .change("/a", |mark| {
                mark.name = Some("Two".to_owned());
                mark.color = None;
            })
            .unwrap();
        marks.change("/b", |_| {}).unwrap();
        let file: Value = serde_json::from_slice(&fs::read(marks.path()).unwrap()).unwrap();
        assert_eq!(
            file,
            json!({
                "version": 1, "order": ["/b"],
                "workspaces": {"/a": {"name": "Two", "pinned": true}, "/b": {}},
            })
        );
        let read = marks.read().unwrap();
        assert_eq!(read[Path::new("/a")].name.as_deref(), Some("Two"));
        assert_eq!(read[Path::new("/b")], WorkspaceMark::default());
    }

    #[test]
    fn a_file_that_cannot_be_read_is_not_replaced() {
        let home = tempfile::tempdir().unwrap();
        let marks = WorkspaceMarks::new(home.path());
        for text in ["{", "[]", "{}", r#"{"version": 2}"#] {
            fs::write(marks.path(), text).unwrap();
            assert!(marks.read().is_err(), "{text}");
            assert!(marks.change("/a", |_| {}).is_err(), "{text}");
            assert_eq!(fs::read_to_string(marks.path()).unwrap(), text);
        }
    }
}
