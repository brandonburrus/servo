//! The notes on disk: a folder for every project, and one for each.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use servo_agent_plugin_sdk::helpers::files::FileLock;
use servo_agent_plugin_sdk::protocol::rpc::DescribedMemory;
use servo_agent_plugin_sdk::{
    MemoryMade, MemoryNeed, MemoryProblem, PLUGIN_STATE_DIR, SESSIONS_DIR, SessionId,
};
use sha2::{Digest as _, Sha256};

use crate::files;
use crate::note::{By, Important, Note, hex, is_name};
use crate::state::{self, Start};

const EVERYWHERE: &str = "everywhere";
const PROJECTS: &str = "projects";
const PROJECT_FILE: &str = "project.json";
const USED_FILE: &str = "used.json";
const CHANGES_FILE: &str = "changes.jsonl";
const WAITING_DIR: &str = "waiting";
/// What the owner decided last, as it waited, so that it can wait again.
const SETTLED_FILE: &str = "settled.json";
const DECLINED_FILE: &str = "declined.jsonl";

/// The most notes of one project, and of all of them.
const PROJECT_NOTES: usize = 500;
const EVERYWHERE_NOTES: usize = 100;
/// How long a change can be undone.
const KEPT_S: i64 = 90 * 24 * 60 * 60;
/// The most of reflection's changes that wait for a project.
const REFLECTIONS_WAIT: usize = 10;
/// How long it counts that a session needed a note. What is older weighs next to nothing.
const NEEDED_S: i64 = 365 * 24 * 60 * 60;
/// The most declined changes that are kept for a project, the latest.
const DECLINED: usize = 1_000;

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
    /// Why the owner is asked, when no setting of theirs is the reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    why: Option<String>,
    at: i64,
}

/// The last change that the owner approved or declined.
#[derive(Serialize, Deserialize)]
struct Settled {
    name: String,
    approved: bool,
    waited: WaitingFile,
}

/// A change that waits for the owner, as it is read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Waiting {
    pub(crate) key: Key,
    pub(crate) change: Change,
    pub(crate) by: By,
    pub(crate) session: Option<String>,
    pub(crate) why: Option<String>,
    /// When it was asked, in seconds since the epoch.
    pub(crate) at: i64,
}

/// Something that the owner undid, declined, or removed. Reflection does not say it again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Declined {
    pub(crate) at: i64,
    pub(crate) name: String,
    pub(crate) about: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(crate) details: String,
    /// Whether it was a removal of the note that says this.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) removal: bool,
}

/// What reflection wants done to a note of the project.
#[derive(Clone, Debug)]
pub(crate) struct Reflected<'a> {
    pub(crate) name: &'a str,
    pub(crate) change: Change,
    pub(crate) seen: Option<&'a str>,
    pub(crate) session: String,
    /// Whether the owner decides, and why when their setting is not the reason.
    pub(crate) waits: Option<Option<String>>,
}

/// One line of `changes.jsonl`: what a note said before it was changed.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Before {
    at: i64,
    name: String,
    /// The file that was there. `None` when there was none.
    was: Option<String>,
    /// Whether reflection made the change.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    reflected: bool,
}

/// How much one session needed a note.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Need {
    /// When that was found out, in seconds since the epoch.
    pub(crate) at: i64,
    pub(crate) points: u8,
}

/// When a note was last read and listed, in seconds since the epoch.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Used {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) read: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) listed: Option<i64>,
    /// The sessions that needed it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) needed: BTreeMap<String, Need>,
}

impl Used {
    /// Take over what is known of the same note under another name.
    fn join(&mut self, other: Self) {
        self.read = self.read.max(other.read);
        self.listed = self.listed.max(other.listed);
        for (session, need) in other.needed {
            self.need(session, need);
        }
    }

    /// A session counts once, with the most that it needed the note.
    fn need(&mut self, session: String, need: Need) {
        let there = self.needed.entry(session).or_insert(need);
        there.points = there.points.max(need.points);
        there.at = there.at.max(need.at);
    }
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

impl From<Problem> for MemoryProblem {
    fn from(problem: Problem) -> Self {
        match problem {
            Problem::Unknown | Problem::Changed(_) | Problem::NothingBefore => Self::Changed,
            Problem::Full(..) => Self::Full,
            Problem::NoProject => Self::Unreadable("no project is open".to_owned()),
            Problem::Io(error) => Self::Unreadable(error.to_string()),
        }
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
    home: PathBuf,
    root: PathBuf,
    /// The canonical path that names the project, when one is open.
    project: Option<PathBuf>,
    /// Whether there is nothing but the project's, which is then the scope of an agent.
    is_alone: bool,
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
            home: servo_home.to_path_buf(),
            root: servo_home.join(PLUGIN_STATE_DIR).join(crate::ID),
            project: project.map(Path::to_path_buf),
            is_alone: false,
        }
    }

    /// The notes of an agent that a program built, which are those of one user of it, or the
    /// ones that its sessions share.
    pub(crate) fn of_agent(servo_home: &Path, memory: &DescribedMemory) -> Self {
        // No path of a project, which begins with a slash.
        let scope = match &memory.user {
            Some(user) => format!("user:{user}"),
            None => "shared".to_owned(),
        };
        Self {
            is_alone: true,
            ..Self::new(servo_home, Some(Path::new(&scope)))
        }
    }

    /// Whether every note is in the one scope that the session has.
    pub(crate) fn is_alone(&self) -> bool {
        self.is_alone
    }

    /// The name of the open project.
    pub(crate) fn project_name(&self) -> Option<String> {
        self.project.as_deref().map(project_name)
    }

    /// The scopes there are here.
    pub(crate) fn scopes(&self) -> Vec<Scope> {
        let project = self.project.is_some().then_some(Scope::Project);
        let everywhere = (!self.is_alone).then_some(Scope::Everywhere);
        project.into_iter().chain(everywhere).collect()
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
    fn locked(&self, scope: Scope) -> Result<(PathBuf, FileLock), Problem> {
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
        apply(&folder, key, change, there.as_ref(), false)?;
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
        let session = match change {
            Change::Save(note) => note.session.clone(),
            Change::Remove => None,
        };
        put_waiting(&folder, &key.name, change, By::Model, session, None)?;
        Ok(there)
    }

    /// Remove the note `key` for the owner, who then does not get it back from reflection.
    pub(crate) fn drop(&self, key: &Key, seen: &str) -> Result<(), Problem> {
        let (folder, _lock) = self.locked(key.scope)?;
        let there = expect(&folder, key, Some(seen))?.ok_or(Problem::Unknown)?;
        apply(&folder, key, &Change::Remove, Some(&there), false)?;
        files::remove(&waiting_file(&folder, &key.name))?;
        decline(&folder, &key.name, &there.note, false)?;
        Ok(())
    }

    /// Make the change of a plugin that learns from sessions, or have it wait.
    pub(crate) fn reflect(&self, wanted: &Reflected<'_>) -> Result<MemoryMade, MemoryProblem> {
        let key = Key::new(Scope::Project, wanted.name);
        let (folder, _lock) = self.locked(key.scope)?;
        let there = match expect(&folder, &key, wanted.seen) {
            Err(Problem::Changed(_)) => return Err(MemoryProblem::Changed),
            there => there?,
        };
        if there.as_ref().is_some_and(|it| it.note.by == By::Owner) {
            return Err(MemoryProblem::Owners);
        }
        if waiting_at(&folder, &key)?.is_some() {
            return Err(MemoryProblem::Changed);
        }
        let (says, removal) = match (&wanted.change, &there) {
            (Change::Save(note), _) => (note, false),
            (Change::Remove, Some(there)) => (&there.note, true),
            (Change::Remove, None) => return Err(MemoryProblem::Changed),
        };
        let mut declined = self.declined()?.into_iter();
        if declined.any(|no| no.removal == removal && same_words(&no.about, &says.about)) {
            return Err(MemoryProblem::Declined);
        }
        room(&folder, &key, there.is_some(), &wanted.change)?;
        let change = match (&wanted.change, &there) {
            (Change::Save(note), Some(there)) => Change::Save(Note {
                important: there.note.important,
                ..note.clone()
            }),
            (change, _) => change.clone(),
        };
        let Some(why) = &wanted.waits else {
            apply(&folder, &key, &change, there.as_ref(), true)?;
            return Ok(MemoryMade::Made);
        };
        let waiting = waiting_in(&folder, Scope::Project)?.into_iter();
        if waiting.filter(|it| it.by == By::Reflection).count() >= REFLECTIONS_WAIT {
            return Err(MemoryProblem::NoRoomToWait);
        }
        let session = Some(wanted.session.clone());
        put_waiting(
            &folder,
            &key.name,
            &change,
            By::Reflection,
            session,
            why.clone(),
        )?;
        Ok(MemoryMade::Waits)
    }

    /// Everything that the owner undid, declined, or removed here, the latest last.
    pub(crate) fn declined(&self) -> Result<Vec<Declined>, Problem> {
        let mut declined = Vec::new();
        for scope in self.scopes() {
            declined.extend(declined_in(&self.held(scope)?)?);
        }
        declined.sort_by_key(|no| no.at);
        Ok(declined)
    }

    /// Every change that waits for the owner.
    pub(crate) fn waiting(&self) -> Result<Vec<Waiting>, Problem> {
        let mut waiting = Vec::new();
        for scope in self.scopes() {
            waiting.extend(waiting_in(&self.held(scope)?, scope)?);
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
        let waited = files::read(&waiting_file(&folder, &key.name))?;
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
            let reflected = shown.by == By::Reflection;
            apply(&folder, key, &change, there.as_ref(), reflected)?;
            if let Change::Save(note) = &change {
                forgive(&folder, &note.about)?;
            }
        } else {
            match &shown.change {
                Change::Save(note) => decline(&folder, &key.name, note, false)?,
                Change::Remove => {
                    if let Some(there) = note_at(&folder, key)? {
                        decline(&folder, &key.name, &there.note, true)?;
                    }
                }
            }
        }
        files::remove(&waiting_file(&folder, &key.name))?;
        if let Some(waited) = waited.and_then(|text| serde_json::from_str(&text).ok()) {
            let settled = Settled {
                name: key.name.clone(),
                approved: approve,
                waited,
            };
            let text = serde_json::to_string(&settled).map_err(io::Error::other)?;
            files::write(&folder.join(SETTLED_FILE), &format!("{text}\n"))?;
        }
        Ok(())
    }

    /// Have the change to `key` wait again that the owner settled last, and take back what came
    /// of that.
    pub(crate) fn unsettle(&self, key: &Key) -> Result<(), Problem> {
        let (folder, _lock) = self.locked(key.scope)?;
        let file = folder.join(SETTLED_FILE);
        let settled = files::read(&file)?.and_then(|text| serde_json::from_str(&text).ok());
        let settled: Settled = settled.ok_or(Problem::NothingBefore)?;
        if settled.name != key.name || waiting_at(&folder, key)?.is_some() {
            return Err(Problem::Changed(None));
        }
        let there = note_at(&folder, key)?;
        let wanted = settled.waited.file.as_deref().map(Note::read);
        if settled.approved {
            let is_as_made = match (&wanted, &there) {
                (Some(wanted), Some(there)) => wanted.says_same(&there.note),
                (None, None) => true,
                _ => false,
            };
            let changes = changes_in(&folder)?;
            let last = changes.iter().rev().find(|change| change.name == key.name);
            let last = last.filter(|_| is_as_made).ok_or(Problem::Changed(None))?;
            let change = match &last.was {
                Some(was) => Change::Save(Note::read(was)),
                None => Change::Remove,
            };
            apply(&folder, key, &change, there.as_ref(), false)?;
        } else if let Some(says) = wanted.as_ref().or(there.as_ref().map(|it| &it.note)) {
            let mut declined = declined_in(&folder)?;
            let removal = wanted.is_none();
            declined.retain(|no| no.removal != removal || !same_words(&no.about, &says.about));
            put_declined(&folder, &declined)?;
        }
        files::private_dir(&folder.join(WAITING_DIR))?;
        let text = serde_json::to_string(&settled.waited).map_err(io::Error::other)?;
        files::write(&waiting_file(&folder, &key.name), &format!("{text}\n"))?;
        files::remove(&file)?;
        Ok(())
    }

    /// Bring back what the last change to `key` replaced. That is a change of its own, so
    /// doing it twice changes nothing.
    pub(crate) fn undo(&self, key: &Key) -> Result<(), Problem> {
        self.take_back(key, false)
    }

    /// Undo the last change to `key` when reflection made it.
    pub(crate) fn undo_reflected(&self, key: &Key) -> Result<(), Problem> {
        self.take_back(key, true)
    }

    fn take_back(&self, key: &Key, only_reflected: bool) -> Result<(), Problem> {
        let (folder, _lock) = self.locked(key.scope)?;
        let changes = changes_in(&folder)?;
        let last = changes.iter().rev().find(|change| change.name == key.name);
        let last = last.ok_or(Problem::NothingBefore)?;
        if only_reflected && !last.reflected {
            return Err(Problem::Changed(None));
        }
        let there = note_at(&folder, key)?;
        let change = match &last.was {
            Some(file) => {
                let mut note = Note::read(file);
                // A mark is no change, so undoing one does not touch it.
                if let Some(there) = &there {
                    note.important = there.note.important;
                }
                Change::Save(note)
            }
            None if there.is_none() => return Err(Problem::NothingBefore),
            None => Change::Remove,
        };
        room(&folder, key, there.is_some(), &change)?;
        apply(&folder, key, &change, there.as_ref(), false)?;
        // What comes back was not wrong after all.
        if let Change::Save(note) = &change {
            forgive(&folder, &note.about)?;
        }
        match (last.reflected, &there, &change) {
            (true, Some(there), _) => decline(&folder, &key.name, &there.note, false)?,
            (true, None, Change::Save(note)) => decline(&folder, &key.name, note, true)?,
            _ => {}
        }
        Ok(())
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
        apply(to, &moved, &change, None, false)?;
        apply(from, key, &Change::Remove, Some(&entry), false)?;
        let mut uses = uses_in(&project)?;
        if let Some(used) = uses.remove(&key.id()) {
            uses.entry(moved.id()).or_default().join(used);
            put_uses(&project, &uses)?;
        }
        Ok(moved)
    }

    /// Say whether the owner finds a note important. This is no change to undo.
    pub(crate) fn mark(&self, key: &Key, important: bool) -> Result<(), Problem> {
        let (folder, _lock) = self.locked(key.scope)?;
        let entry = note_at(&folder, key)?.ok_or(Problem::Unknown)?;
        put_mark(
            &folder,
            entry,
            if important {
                Important::Owner
            } else {
                Important::No
            },
        )
    }

    /// Mark a note as important for reflection, unless it is the owner's or somebody said
    /// already whether it is.
    pub(crate) fn mark_reflected(&self, key: &Key) -> Result<bool, Problem> {
        let (folder, _lock) = self.locked(key.scope)?;
        let entry = note_at(&folder, key)?.ok_or(Problem::Unknown)?;
        let is_free = entry.note.by != By::Owner && entry.note.important == Important::Unsaid;
        if is_free {
            put_mark(&folder, entry, Important::Reflection)?;
        }
        Ok(is_free)
    }

    /// What there was when `session` started.
    pub(crate) fn start(&self, session: &SessionId) -> Result<Start, Problem> {
        let folder = self.home.join(SESSIONS_DIR).join(session.as_str());
        let folder = folder.join(PLUGIN_STATE_DIR).join(crate::ID);
        Ok(Start::read(&folder.join(state::FILE))?)
    }

    /// Note how `session` needed each of `needs`. A note that it did not have at its start, or
    /// that says something else by now, gets nothing from it.
    pub(crate) fn needed(
        &self,
        session: &SessionId,
        needs: &[(Key, MemoryNeed)],
    ) -> Result<(), Problem> {
        let start = self.start(session)?;
        let mut points = Vec::new();
        for (key, need) in needs {
            let Some(entry) = self.find(&key.name, Some(key.scope))? else {
                continue;
            };
            let worth = match (need, start.listed(key), start.opened(key)) {
                (MemoryNeed::Missed, false, _) => 4,
                (MemoryNeed::Used, false, true) => 2,
                (MemoryNeed::Used, true, _) => 1,
                // The place in the list was not what was wrong, or nothing shows a use.
                _ => continue,
            };
            if start.had(&entry) {
                points.push((key, worth));
            }
        }
        if points.is_empty() {
            return Ok(());
        }
        let (folder, _lock) = self.locked(Scope::Project)?;
        let mut uses = uses_in(&folder)?;
        let at = now();
        for (key, points) in points {
            let used = uses.entry(key.id()).or_default();
            used.need(session.to_string(), Need { at, points });
        }
        for used in uses.values_mut() {
            used.needed.retain(|_, need| need.at > at - NEEDED_S);
        }
        put_uses(&folder, &uses)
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
        put_uses(&folder, &uses)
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
        let (mut uses, mut theirs) = (uses_in(&folder)?, uses_in(&orphan.folder)?);
        for entry in notes_in(&orphan.folder, Scope::Project)? {
            let change = Change::Save(entry.note.clone());
            let free = note_at(&folder, &entry.key)?.is_none()
                && room(&folder, &entry.key, false, &change).is_ok();
            if !free {
                left += 1;
                continue;
            }
            apply(&folder, &entry.key, &change, None, false)?;
            files::remove(&note_file(&orphan.folder, &entry.key.name))?;
            if let Some(used) = theirs.remove(&entry.key.id()) {
                uses.entry(entry.key.id()).or_default().join(used);
            }
        }
        put_uses(&folder, &uses)?;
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

/// Make `change` to a note that is `there` now, keeping what it said and whether it was
/// reflection.
fn apply(
    folder: &Path,
    key: &Key,
    change: &Change,
    there: Option<&Entry>,
    reflected: bool,
) -> Result<(), Problem> {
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
        reflected,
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

fn put_uses(folder: &Path, uses: &Uses) -> Result<(), Problem> {
    let text = serde_json::to_string(uses).map_err(io::Error::other)?;
    files::write(&folder.join(USED_FILE), &format!("{text}\n"))?;
    Ok(())
}

/// Write the mark of `entry`. When its text was changed stays as it was.
fn put_mark(folder: &Path, mut entry: Entry, important: Important) -> Result<(), Problem> {
    entry.note.important = important;
    let path = note_file(folder, &entry.key.name);
    let changed = fs::symlink_metadata(&path)?.modified()?;
    files::write(&path, &entry.note.file())?;
    // Only the order of a list hangs on it.
    let _ = fs::File::options()
        .write(true)
        .open(&path)
        .and_then(|file| file.set_modified(changed));
    Ok(())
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
        by: match waiting.by == By::Reflection.word() {
            true => By::Reflection,
            false => By::Model,
        },
        session: waiting.session,
        why: waiting.why,
        at: waiting.at,
    }))
}

fn waiting_in(folder: &Path, scope: Scope) -> Result<Vec<Waiting>, Problem> {
    let mut waiting = Vec::new();
    for name in names_in(&folder.join(WAITING_DIR), ".json")? {
        waiting.extend(waiting_at(folder, &Key::new(scope, name))?);
    }
    Ok(waiting)
}

/// Keep `change` to the note `name` for the owner to decide.
fn put_waiting(
    folder: &Path,
    name: &str,
    change: &Change,
    by: By,
    session: Option<String>,
    why: Option<String>,
) -> Result<(), Problem> {
    let waiting = WaitingFile {
        file: match change {
            Change::Save(note) => Some(note.file()),
            Change::Remove => None,
        },
        by: by.word().to_owned(),
        session,
        why,
        at: now(),
    };
    files::private_dir(&folder.join(WAITING_DIR))?;
    let text = serde_json::to_string(&waiting).map_err(io::Error::other)?;
    files::write(&waiting_file(folder, name), &format!("{text}\n"))?;
    Ok(())
}

/// What the owner said no to, the latest last. A line that nobody can read is left out.
fn declined_in(folder: &Path) -> io::Result<Vec<Declined>> {
    let text = files::read(&folder.join(DECLINED_FILE))?.unwrap_or_default();
    let declined = text
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok());
    Ok(declined.collect())
}

fn put_declined(folder: &Path, declined: &[Declined]) -> Result<(), Problem> {
    let mut text = String::new();
    for no in &declined[declined.len().saturating_sub(DECLINED)..] {
        text.push_str(&serde_json::to_string(no).map_err(io::Error::other)?);
        text.push('\n');
    }
    files::write(&folder.join(DECLINED_FILE), &text)?;
    Ok(())
}

/// Note that the owner does not want what `note` says, or that it is removed.
fn decline(folder: &Path, name: &str, note: &Note, removal: bool) -> Result<(), Problem> {
    let mut declined = declined_in(folder)?;
    declined.retain(|no| no.removal != removal || !same_words(&no.about, &note.about));
    declined.push(Declined {
        at: now(),
        name: name.to_owned(),
        about: note.about.clone(),
        details: note.details.clone(),
        removal,
    });
    put_declined(folder, &declined)
}

/// The owner wants a note that says `about` again.
fn forgive(folder: &Path, about: &str) -> Result<(), Problem> {
    let mut declined = declined_in(folder)?;
    let before = declined.len();
    declined.retain(|no| no.removal || !same_words(&no.about, about));
    match declined.len() == before {
        true => Ok(()),
        false => put_declined(folder, &declined),
    }
}

/// Whether two facts are said in the same words.
fn same_words(one: &str, other: &str) -> bool {
    let words = |text: &str| {
        let words = text.split(|c: char| !c.is_alphanumeric());
        let words = words.filter(|word| !word.is_empty());
        words.map(str::to_lowercase).collect::<Vec<_>>()
    };
    words(one) == words(other)
}

#[cfg(test)]
mod tests;
