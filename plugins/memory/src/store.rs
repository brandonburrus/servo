//! The notes on disk: a folder for every project, and one for each.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use servo_agent_sdk::PLUGIN_STATE_DIR;
use sha2::{Digest as _, Sha256};

use crate::files;
use crate::note::{By, Important, Note, hex, is_name};

const EVERYWHERE: &str = "everywhere";
const PROJECTS: &str = "projects";
const PROJECT_FILE: &str = "project.json";
const USED_FILE: &str = "used.json";
const CHANGES_FILE: &str = "changes.jsonl";
const WAITING_DIR: &str = "waiting";

/// The most notes of one project, and of all of them.
const PROJECT_NOTES: usize = 500;
const EVERYWHERE_NOTES: usize = 100;
/// How long a change can be undone.
const KEPT_S: i64 = 90 * 24 * 60 * 60;

/// Where a note holds. The project's come first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Scope {
    Project,
    Everywhere,
}

/// What names one note.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Key {
    pub(crate) scope: Scope,
    pub(crate) name: String,
}

impl Key {
    pub(crate) fn new(scope: Scope, name: impl Into<String>) -> Self {
        Self {
            scope,
            name: name.into(),
        }
    }

    /// How `used.json` and the state of a session name it. A `/` is in no note's name.
    pub(crate) fn id(&self) -> String {
        match self.scope {
            Scope::Project => self.name.clone(),
            Scope::Everywhere => format!("{EVERYWHERE}/{}", self.name),
        }
    }
}

/// A note as it is on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub(crate) key: Key,
    pub(crate) note: Note,
    /// When its file was last written, in seconds since the epoch.
    pub(crate) changed: i64,
}

/// What somebody wants done to a note.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Change {
    Save(Note),
    Remove,
}

/// A change that waits for the owner.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct WaitingFile {
    /// The file it would write. Absent for a removal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    file: Option<String>,
    by: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    session: Option<String>,
    at: i64,
}

/// A change that waits for the owner, as it is read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Waiting {
    pub(crate) key: Key,
    pub(crate) change: Change,
    pub(crate) session: Option<String>,
}

/// One line of `changes.jsonl`: what a note said before it was changed.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Before {
    at: i64,
    name: String,
    /// The file that was there. `None` when there was none.
    was: Option<String>,
}

/// When a note was last read and listed, in seconds since the epoch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Used {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) read: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) listed: Option<i64>,
}

pub(crate) type Uses = BTreeMap<String, Used>;

/// Why a change was not made.
#[derive(Debug)]
pub(crate) enum Problem {
    /// There is no such note.
    Unknown,
    /// Somebody changed it meanwhile. What it says now, or `None` when it is gone.
    Changed(Option<Box<Entry>>),
    /// There is room for no more: how many there can be.
    Full(Scope, usize),
    /// There is nothing to bring back.
    NothingBefore,
    /// No project is open.
    NoProject,
    Io(io::Error),
}

impl From<io::Error> for Problem {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// A folder of a project whose own folder is gone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Orphan {
    pub(crate) folder: PathBuf,
    /// The folder the project had.
    pub(crate) was: PathBuf,
    pub(crate) notes: usize,
}

#[derive(Serialize, Deserialize)]
struct ProjectFile {
    path: PathBuf,
}

/// The notes that one session, or one shell, can reach.
#[derive(Clone, Debug)]
pub(crate) struct Store {
    root: PathBuf,
    /// The canonical path that names the project, when one is open.
    project: Option<PathBuf>,
}

pub(crate) fn now() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |since| {
        i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
    })
}

/// The last part of the path of a project, as a person knows it.
pub(crate) fn project_name(path: &Path) -> String {
    let name = path.file_name().map(|name| name.to_string_lossy());
    crate::note::visible(name.as_deref().unwrap_or("/"))
}

/// The folder in `projects/` for the project at `path`.
fn folder_name(path: &Path) -> String {
    let digest = hex(&Sha256::digest(path.as_os_str().as_encoded_bytes()));
    let readable: String = project_name(path)
        .chars()
        .map(|c| match c.is_ascii_alphanumeric() || "-_.".contains(c) {
            true => c.to_ascii_lowercase(),
            false => '-',
        })
        .take(40)
        .collect();
    let readable = readable.trim_matches(['.', '-']);
    let readable = if readable.is_empty() {
        "project"
    } else {
        readable
    };
    format!("{readable}-{}", &digest[..12])
}

impl Store {
    pub(crate) fn new(servo_home: &Path, project: Option<&Path>) -> Self {
        Self {
            root: servo_home.join(PLUGIN_STATE_DIR).join(crate::ID),
            project: project.map(Path::to_path_buf),
        }
    }

    /// The name of the open project.
    pub(crate) fn project_name(&self) -> Option<String> {
        self.project.as_deref().map(project_name)
    }

    /// The scopes there are here.
    pub(crate) fn scopes(&self) -> Vec<Scope> {
        let project = self.project.is_some().then_some(Scope::Project);
        project.into_iter().chain([Scope::Everywhere]).collect()
    }

    fn folder(&self, scope: Scope) -> Result<PathBuf, Problem> {
        match scope {
            Scope::Everywhere => Ok(self.root.join(EVERYWHERE)),
            Scope::Project => {
                let project = self.project.as_deref().ok_or(Problem::NoProject)?;
                Ok(self.root.join(PROJECTS).join(folder_name(project)))
            }
        }
    }

    /// The folder of `scope`, once it is certain that it belongs to this project.
    fn held(&self, scope: Scope) -> Result<PathBuf, Problem> {
        let folder = self.folder(scope)?;
        if scope == Scope::Project
            && let Some(named) = project_of(&folder)?
            && Some(named.as_path()) != self.project.as_deref()
        {
            return Err(Problem::Io(io::Error::other(format!(
                "{} belongs to {}",
                folder.display(),
                named.display()
            ))));
        }
        Ok(folder)
    }

    /// Lock the folder of `scope` for a change. A first one makes it.
    fn locked(&self, scope: Scope) -> Result<(PathBuf, File), Problem> {
        let folder = self.held(scope)?;
        files::private_dir(&self.root)?;
        let lock = files::lock(&folder)?;
        if scope == Scope::Project
            && let Some(path) = &self.project
            && project_of(&folder)?.is_none()
        {
            let named = serde_json::to_string(&ProjectFile { path: path.clone() });
            let named = named.map_err(io::Error::other)?;
            files::write(&folder.join(PROJECT_FILE), &format!("{named}\n"))?;
        }
        Ok((folder, lock))
    }

    /// Every note, the project's first, each by name.
    pub(crate) fn all(&self) -> Result<Vec<Entry>, Problem> {
        let mut entries = Vec::new();
        for scope in self.scopes() {
            entries.extend(notes_in(&self.held(scope)?, scope)?);
        }
        Ok(entries)
    }

    /// The note `name` of `scope`, or without one the project's, and else that for every
    /// project.
    pub(crate) fn find(&self, name: &str, scope: Option<Scope>) -> Result<Option<Entry>, Problem> {
        let scopes = scope.map_or_else(|| self.scopes(), |scope| vec![scope]);
        for scope in scopes {
            if let Some(entry) = note_at(&self.held(scope)?, &Key::new(scope, name))? {
                return Ok(Some(entry));
            }
        }
        Ok(None)
    }

    /// Make `change`, when the note still has the text with the digest `seen`. `None` is for
    /// one that was not there, and what the note said is returned.
    pub(crate) fn change(
        &self,
        key: &Key,
        change: &Change,
        seen: Option<&str>,
    ) -> Result<Option<Entry>, Problem> {
        let (folder, _lock) = self.locked(key.scope)?;
        let there = expect(&folder, key, seen)?;
        room(&folder, key, there.is_some(), change)?;
        apply(&folder, key, change, there.as_ref())?;
        // This one is newer than what waited, so nobody has to decide about that.
        files::remove(&waiting_file(&folder, &key.name))?;
        Ok(there)
    }

    /// Keep `change` for the owner to decide, in place of one that waits already.
    pub(crate) fn wait(
        &self,
        key: &Key,
        change: &Change,
        seen: Option<&str>,
    ) -> Result<Option<Entry>, Problem> {
        let (folder, _lock) = self.locked(key.scope)?;
        let there = expect(&folder, key, seen)?;
        room(&folder, key, there.is_some(), change)?;
        let (file, session) = match change {
            Change::Save(note) => (Some(note.file()), note.session.clone()),
            Change::Remove => (None, None),
        };
        let waiting = WaitingFile {
            file,
            by: By::Model.said().to_owned(),
            session,
            at: now(),
        };
        files::private_dir(&folder.join(WAITING_DIR))?;
        let text = serde_json::to_string(&waiting).map_err(io::Error::other)?;
        files::write(&waiting_file(&folder, &key.name), &format!("{text}\n"))?;
        Ok(there)
    }

    /// Every change that waits for the owner.
    pub(crate) fn waiting(&self) -> Result<Vec<Waiting>, Problem> {
        let mut waiting = Vec::new();
        for scope in self.scopes() {
            let folder = self.held(scope)?;
            for name in names_in(&folder.join(WAITING_DIR), ".json")? {
                waiting.extend(waiting_at(&folder, &Key::new(scope, name))?);
            }
        }
        Ok(waiting)
    }

    pub(crate) fn waits(&self, key: &Key) -> Result<Option<Waiting>, Problem> {
        waiting_at(&self.held(key.scope)?, key)
    }

    /// Settle what waits for `key`, when it is still `shown`: make the change or drop it.
    pub(crate) fn settle(&self, shown: &Waiting, approve: bool) -> Result<(), Problem> {
        let key = &shown.key;
        let (folder, _lock) = self.locked(key.scope)?;
        if waiting_at(&folder, key)?.as_ref() != Some(shown) {
            return Err(Problem::Changed(None));
        }
        if approve {
            let there = note_at(&folder, key)?;
            room(&folder, key, there.is_some(), &shown.change)?;
            let change = match (&shown.change, &there) {
                (Change::Save(note), Some(there)) => Change::Save(Note {
                    important: there.note.important,
                    ..note.clone()
                }),
                (change, _) => change.clone(),
            };
            apply(&folder, key, &change, there.as_ref())?;
        }
        files::remove(&waiting_file(&folder, &key.name))?;
        Ok(())
    }

    /// Bring back what the last change to `key` replaced. That is a change of its own, so
    /// doing it twice changes nothing.
    pub(crate) fn undo(&self, key: &Key) -> Result<(), Problem> {
        let (folder, _lock) = self.locked(key.scope)?;
        let changes = changes_in(&folder)?;
        let last = changes.iter().rev().find(|change| change.name == key.name);
        let last = last.ok_or(Problem::NothingBefore)?;
        let there = note_at(&folder, key)?;
        let change = match &last.was {
            Some(file) => Change::Save(Note::read(file)),
            None if there.is_none() => return Err(Problem::NothingBefore),
            None => Change::Remove,
        };
        room(&folder, key, there.is_some(), &change)?;
        apply(&folder, key, &change, there.as_ref())
    }

    /// The names whose last change can be undone, and the notes that were removed, the last
    /// removed first.
    pub(crate) fn past(&self) -> Result<(BTreeSet<Key>, Vec<Entry>), Problem> {
        let (mut undoable, mut removed) = (BTreeSet::new(), Vec::new());
        for scope in self.scopes() {
            let folder = self.held(scope)?;
            let mut last: BTreeMap<String, Before> = BTreeMap::new();
            for change in changes_in(&folder)? {
                last.insert(change.name.clone(), change);
            }
            for (name, change) in last {
                let key = Key::new(scope, name);
                let there = note_at(&folder, &key)?.is_some();
                if let (Some(was), false) = (&change.was, there) {
                    removed.push(Entry {
                        key: key.clone(),
                        note: Note::read(was),
                        changed: change.at,
                    });
                }
                if there || change.was.is_some() {
                    undoable.insert(key);
                }
            }
        }
        removed.sort_by(|a, b| (b.changed, &a.key).cmp(&(a.changed, &b.key)));
        Ok((undoable, removed))
    }

    /// Move the note `key` to the other scope, where no note has its name.
    pub(crate) fn shift(&self, key: &Key) -> Result<Key, Problem> {
        let other = match key.scope {
            Scope::Project => Scope::Everywhere,
            Scope::Everywhere => Scope::Project,
        };
        // Always in the same order, so that two that move notes never wait for each other.
        let (project, _project) = self.locked(Scope::Project)?;
        let (everywhere, _everywhere) = self.locked(Scope::Everywhere)?;
        let (from, to) = match key.scope {
            Scope::Project => (&project, &everywhere),
            Scope::Everywhere => (&everywhere, &project),
        };
        let entry = note_at(from, key)?.ok_or(Problem::Unknown)?;
        let moved = Key::new(other, key.name.clone());
        if let Some(there) = note_at(to, &moved)? {
            return Err(Problem::Changed(Some(Box::new(there))));
        }
        let mut note = entry.note.clone();
        note.project = match other {
            Scope::Everywhere => self.project_name(),
            Scope::Project => None,
        };
        let change = Change::Save(note);
        room(to, &moved, false, &change)?;
        apply(to, &moved, &change, None)?;
        apply(from, key, &Change::Remove, Some(&entry))?;
        Ok(moved)
    }

    /// Say whether the owner finds a note important. This is no change to undo.
    pub(crate) fn mark(&self, key: &Key, important: bool) -> Result<(), Problem> {
        let (folder, _lock) = self.locked(key.scope)?;
        let mut entry = note_at(&folder, key)?.ok_or(Problem::Unknown)?;
        entry.note.important = match important {
            true => Important::Owner,
            false => Important::No,
        };
        files::write(&note_file(&folder, &key.name), &entry.note.file())?;
        Ok(())
    }

    /// When each note was read and listed in this project.
    pub(crate) fn uses(&self) -> Result<Uses, Problem> {
        if self.project.is_none() {
            return Ok(Uses::new());
        }
        uses_in(&self.held(Scope::Project)?)
    }

    /// Note that the notes `keys` were just read, or else listed.
    pub(crate) fn use_now<'a>(
        &self,
        keys: impl IntoIterator<Item = &'a Key>,
        read: bool,
    ) -> Result<(), Problem> {
        let mut keys = keys.into_iter().peekable();
        if self.project.is_none() || keys.peek().is_none() {
            return Ok(());
        }
        let (folder, _lock) = self.locked(Scope::Project)?;
        let mut uses = uses_in(&folder)?;
        for key in keys {
            let used = uses.entry(key.id()).or_default();
            match read {
                true => used.read = Some(now()),
                false => used.listed = Some(now()),
            }
        }
        let text = serde_json::to_string(&uses).map_err(io::Error::other)?;
        files::write(&folder.join(USED_FILE), &format!("{text}\n"))?;
        Ok(())
    }

    /// The projects with notes whose folder is gone.
    pub(crate) fn orphans(&self) -> Vec<Orphan> {
        let Ok(folders) = fs::read_dir(self.root.join(PROJECTS)) else {
            return Vec::new();
        };
        let orphan = |entry: fs::DirEntry| {
            let folder = entry.path();
            let was = project_of(&folder).ok()??;
            if Some(&was) == self.project.as_ref() || was.try_exists().unwrap_or(true) {
                return None;
            }
            let notes = names_in(&folder, ".md").ok()?.len();
            (notes > 0).then_some(Orphan { folder, was, notes })
        };
        let mut found: Vec<Orphan> = folders.flatten().filter_map(orphan).collect();
        found.sort_by(|a, b| a.was.cmp(&b.was));
        found
    }

    /// Move the notes of `orphan` to the open project. One whose name is taken stays, and
    /// how many did is returned.
    pub(crate) fn adopt(&self, orphan: &Orphan) -> Result<usize, Problem> {
        let (folder, _lock) = self.locked(Scope::Project)?;
        let _theirs = files::lock(&orphan.folder)?;
        let mut left = 0;
        for entry in notes_in(&orphan.folder, Scope::Project)? {
            let change = Change::Save(entry.note.clone());
            let free = note_at(&folder, &entry.key)?.is_none()
                && room(&folder, &entry.key, false, &change).is_ok();
            if !free {
                left += 1;
                continue;
            }
            apply(&folder, &entry.key, &change, None)?;
            files::remove(&note_file(&orphan.folder, &entry.key.name))?;
        }
        Ok(left)
    }
}

/// The project that a folder of notes says it belongs to.
fn project_of(folder: &Path) -> io::Result<Option<PathBuf>> {
    let Some(text) = files::read(&folder.join(PROJECT_FILE))? else {
        return Ok(None);
    };
    let named: ProjectFile = serde_json::from_str(&text).map_err(io::Error::other)?;
    Ok(Some(named.path))
}

fn note_file(folder: &Path, name: &str) -> PathBuf {
    folder.join(format!("{name}.md"))
}

fn waiting_file(folder: &Path, name: &str) -> PathBuf {
    folder.join(WAITING_DIR).join(format!("{name}.json"))
}

/// The names of the notes that files in `folder` with the ending `ending` are for, in order.
fn names_in(folder: &Path, ending: &str) -> io::Result<Vec<String>> {
    let files = match fs::read_dir(folder) {
        Ok(files) => files,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut names: Vec<String> = files
        .flatten()
        .filter(|file| file.file_type().is_ok_and(|kind| kind.is_file()))
        .filter_map(|file| {
            let name = file.file_name();
            let name = name.to_str()?.strip_suffix(ending)?;
            is_name(name).then(|| name.to_owned())
        })
        .collect();
    names.sort();
    Ok(names)
}

fn notes_in(folder: &Path, scope: Scope) -> io::Result<Vec<Entry>> {
    let mut notes = Vec::new();
    for name in names_in(folder, ".md")? {
        notes.extend(note_at(folder, &Key::new(scope, name))?);
    }
    Ok(notes)
}

fn note_at(folder: &Path, key: &Key) -> io::Result<Option<Entry>> {
    if !is_name(&key.name) {
        return Ok(None);
    }
    let path = note_file(folder, &key.name);
    let Some(text) = files::read(&path)? else {
        return Ok(None);
    };
    let written = fs::symlink_metadata(&path).and_then(|file| file.modified());
    let since = written
        .ok()
        .and_then(|at| at.duration_since(UNIX_EPOCH).ok());
    Ok(Some(Entry {
        key: key.clone(),
        note: Note::read(&text),
        changed: since.map_or(0, |since| since.as_secs().try_into().unwrap_or(0)),
    }))
}

/// The note at `key`, when it has the text with the digest `seen`.
fn expect(folder: &Path, key: &Key, seen: Option<&str>) -> Result<Option<Entry>, Problem> {
    let there = note_at(folder, key)?;
    let digest = there.as_ref().map(|entry| entry.note.digest());
    match digest.as_deref() == seen {
        true => Ok(there),
        false => Err(Problem::Changed(there.map(Box::new))),
    }
}

/// Whether there is room for `change`.
fn room(folder: &Path, key: &Key, replaces: bool, change: &Change) -> Result<(), Problem> {
    if replaces || matches!(change, Change::Remove) {
        return Ok(());
    }
    let most = match key.scope {
        Scope::Project => PROJECT_NOTES,
        Scope::Everywhere => EVERYWHERE_NOTES,
    };
    let mut names: BTreeSet<String> = names_in(folder, ".md")?.into_iter().collect();
    names.extend(names_in(&folder.join(WAITING_DIR), ".json")?);
    names.remove(&key.name);
    match names.len() < most {
        true => Ok(()),
        false => Err(Problem::Full(key.scope, most)),
    }
}

/// Make `change` to a note that is `there` now, keeping what it said.
fn apply(folder: &Path, key: &Key, change: &Change, there: Option<&Entry>) -> Result<(), Problem> {
    let path = note_file(folder, &key.name);
    let was = files::read(&path)?.filter(|_| there.is_some());
    if was.is_none() && matches!(change, Change::Remove) {
        return Err(Problem::Unknown);
    }
    // First, so that a change nobody can undo is never made.
    let at = now();
    let mut changes = changes_in(folder)?;
    changes.retain(|change| change.at > at - KEPT_S);
    changes.push(Before {
        at,
        name: key.name.clone(),
        was,
    });
    let mut text = String::new();
    for change in &changes {
        text.push_str(&serde_json::to_string(change).map_err(io::Error::other)?);
        text.push('\n');
    }
    files::write(&folder.join(CHANGES_FILE), &text)?;
    match change {
        Change::Save(note) => files::write(&path, &note.file())?,
        Change::Remove => files::remove(&path)?,
    }
    Ok(())
}

/// What was changed, the oldest first. A line that nobody can read is left out.
fn changes_in(folder: &Path) -> io::Result<Vec<Before>> {
    let text = files::read(&folder.join(CHANGES_FILE))?.unwrap_or_default();
    let changes = text
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok());
    Ok(changes.collect())
}

fn uses_in(folder: &Path) -> Result<Uses, Problem> {
    let text = files::read(&folder.join(USED_FILE))?.unwrap_or_default();
    // It only orders a list, so one that is broken starts again.
    Ok(serde_json::from_str(&text).unwrap_or_default())
}

fn waiting_at(folder: &Path, key: &Key) -> Result<Option<Waiting>, Problem> {
    let Some(text) = files::read(&waiting_file(folder, &key.name))? else {
        return Ok(None);
    };
    let Ok(waiting) = serde_json::from_str::<WaitingFile>(&text) else {
        return Ok(None);
    };
    Ok(Some(Waiting {
        key: key.clone(),
        change: match &waiting.file {
            Some(file) => Change::Save(Note::read(file)),
            None => Change::Remove,
        },
        session: waiting.session,
    }))
}

#[cfg(test)]
mod tests;
