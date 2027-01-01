//! Where workflows are, and the copy that a run has of its own.

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::hash::{Hash, Hasher};
use std::io::{self, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};

use nix::dir::{Dir, Type};
use nix::fcntl::{OFlag, open, openat, renameat};
use nix::sys::stat::{Mode, mkdirat};
use nix::unistd::{UnlinkatFlags, unlinkat};
use servo_agent_plugin_sdk::helpers::front_matter;
use servo_agent_plugin_sdk::{HostContext, SESSION_TMP_DIR, SessionRef};
use sha2::{Digest as _, Sha256};

use crate::file::{Flow, Kind, Problem, Step, Workflow, parse};
use crate::flows::{each_step, resolve};
use crate::task::links;

/// The file that makes a folder a workflow.
pub(crate) const FILE: &str = "WORKFLOW.md";

/// Where a project has its workflows, from its root.
const PROJECT: &str = ".servo/workflows";

/// The largest `WORKFLOW.md`.
const FILE_MAX: u64 = 1024 * 1024;

/// The most bytes of all files of a workflow.
const FOLDER_MAX: u64 = 100 * 1024 * 1024;

/// The most files and folders in one.
const FILES_MAX: usize = 10_000;

/// What tools leave behind, which is no part of a workflow.
const LEFT_BEHIND: [&str; 2] = [".DS_Store", "__pycache__"];

/// Whose workflow one is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Scope {
    /// The project's.
    Project,
    /// The owner's own.
    User,
    /// One that the session just wrote.
    Session,
}

impl Scope {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Project => "project",
            Self::User => "user",
            Self::Session => "session",
        }
    }
}

/// A folder that is a workflow, or was meant to be one.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Found {
    pub(crate) name: String,
    pub(crate) scope: Scope,
    pub(crate) at: Place,
    pub(crate) read: Result<Workflow, Vec<Problem>>,
}

/// Where a folder is: what Servo trusts, and the way from there, which has no links in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Place {
    root: PathBuf,
    below: PathBuf,
}

impl Place {
    /// The copy that a run has, in Servo's own files.
    pub(crate) fn of_run(folder: &Path) -> io::Result<Self> {
        Ok(Self {
            root: fs::canonicalize(folder)?,
            below: PathBuf::new(),
        })
    }

    /// A folder that a run gets in Servo's own files.
    pub(crate) fn of_new(folder: &Path) -> Self {
        Self {
            root: folder.parent().unwrap_or(folder).to_path_buf(),
            below: folder.file_name().map(PathBuf::from).unwrap_or_default(),
        }
    }

    /// The folder `below` in `root`, which need not be there yet.
    pub(crate) fn new(root: PathBuf, below: PathBuf) -> Self {
        Self { root, below }
    }

    /// What is called `name` in it.
    pub(crate) fn join(&self, name: &str) -> Self {
        Self {
            root: self.root.clone(),
            below: self.below.join(name),
        }
    }

    pub(crate) fn path(&self) -> PathBuf {
        // Joining nothing would end the path in a slash.
        match self.below.as_os_str().is_empty() {
            true => self.root.clone(),
            false => self.root.join(&self.below),
        }
    }
}

/// The folders that workflows are read from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Shelves {
    /// The root of the project, when it is trusted.
    pub(crate) project: Option<PathBuf>,
    /// Servo's home.
    pub(crate) home: Option<PathBuf>,
    /// The root of the project, when it is not trusted.
    pub(crate) untrusted: Option<PathBuf>,
}

/// What is on the shelves.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Listed {
    /// The first of each name, by name.
    pub(crate) found: Vec<Found>,
    /// Those with a name that is taken.
    pub(crate) shadowed: Vec<Found>,
}

impl Shelves {
    /// How a person writes the path of a file that is not in a workflow.
    pub(crate) fn called(&self, path: &Path) -> String {
        let user = self.home.as_deref().and_then(Path::parent);
        let project = self.project.as_ref().or(self.untrusted.as_ref());
        if let Some(below) = project.and_then(|root| path.strip_prefix(root).ok()) {
            return below.display().to_string();
        }
        match user.and_then(|user| path.strip_prefix(user).ok()) {
            Some(below) => format!("~/{}", below.display()),
            None => path.display().to_string(),
        }
    }

    /// The folders of a session on `host`.
    pub(crate) fn of(host: &HostContext) -> Self {
        let root = host.project_root().map(Path::to_path_buf);
        let (project, untrusted) = match host.project_trusted() {
            true => (root, None),
            false => (None, root),
        };
        Self {
            project,
            home: host.servo_home().map(Path::to_path_buf),
            untrusted,
        }
    }

    /// How many workflows are left out because their project is not trusted. Their files
    /// are not read.
    pub(crate) fn held_back(&self) -> usize {
        let shelf = self.untrusted.as_ref().map(|root| root.join(PROJECT));
        let entries = shelf.and_then(|shelf| fs::read_dir(shelf).ok());
        let folders = entries.into_iter().flatten().flatten().filter(|entry| {
            let name = entry.file_name();
            !name.as_encoded_bytes().starts_with(b".") && entry.path().is_dir()
        });
        folders.count()
    }

    /// Whether `name` is left out for the same reason.
    pub(crate) fn holds_back(&self, name: &str) -> bool {
        let shelf = self.untrusted.as_ref().map(|root| root.join(PROJECT));
        let is_name = Path::new(name).file_name() == Some(OsStr::new(name));
        is_name && shelf.is_some_and(|shelf| shelf.join(name).is_dir())
    }

    /// Every workflow, the project's before the owner's of the same name.
    pub(crate) fn list(&self) -> Listed {
        let mut listed = Listed::default();
        let mut taken = BTreeSet::new();
        for scope in [Scope::Project, Scope::User] {
            let Some(shelf) = self.shelf(scope) else {
                continue;
            };
            let Ok(entries) = fs::read_dir(shelf) else {
                continue;
            };
            let names = entries.filter_map(|entry| entry.ok()?.file_name().into_string().ok());
            let names: BTreeSet<_> = names.filter(|name| !name.starts_with('.')).collect();
            for found in names.iter().filter_map(|name| self.on(scope, name)) {
                if taken.insert(found.name.clone()) {
                    listed.found.push(found);
                } else {
                    listed.shadowed.push(found);
                }
            }
        }
        listed.found.sort_by(|a, b| a.name.cmp(&b.name));
        listed
    }

    /// The workflow `name` as its file is now.
    pub(crate) fn find(&self, name: &str) -> Option<Found> {
        let mut scopes = [Scope::Project, Scope::User].into_iter();
        scopes.find_map(|scope| self.on(scope, name))
    }

    fn shelf(&self, scope: Scope) -> Option<PathBuf> {
        match scope {
            Scope::Project => Some(self.project.as_ref()?.join(PROJECT)),
            Scope::User => Some(self.home.as_ref()?.join("workflows")),
            Scope::Session => None,
        }
    }

    /// Where a workflow called `name` is written down, for the project or for its owner.
    pub(crate) fn place(&self, scope: Scope, name: &str) -> Option<Place> {
        Some(match scope {
            Scope::Project => Place::new(self.project.clone()?, Path::new(PROJECT).join(name)),
            Scope::User => Place::new(self.home.clone()?, Path::new("workflows").join(name)),
            Scope::Session => return None,
        })
    }

    /// The workflow `name` that another one uses: whose it is, and where.
    pub(crate) fn used(&self, name: &str) -> Option<(Scope, Place)> {
        let mut scopes = [Scope::Project, Scope::User].into_iter();
        scopes.find_map(|scope| {
            let at = self.at(scope, name)?;
            there(&at).then_some((scope, at))
        })
    }

    pub(crate) fn on(&self, scope: Scope, name: &str) -> Option<Found> {
        Found::at(self.at(scope, name)?, name, scope, self)
    }

    /// Where the folder of `name` would be.
    fn at(&self, scope: Scope, name: &str) -> Option<Place> {
        // A name is one folder, and never a way out of the shelf.
        let mut parts = Path::new(name).components();
        if !matches!(
            (parts.next(), parts.next()),
            (Some(Component::Normal(_)), None)
        ) {
            return None;
        }
        let shelf = self.shelf(scope)?;
        Some(match scope {
            // Files of a repository can be links to anywhere.
            Scope::Project => Place {
                root: self.project.clone()?,
                below: Path::new(".servo/workflows").join(name),
            },
            // The owner may keep their own wherever they like.
            _ => Place {
                root: fs::canonicalize(shelf.join(name)).ok()?,
                below: PathBuf::new(),
            },
        })
    }
}

/// Whether there is a workflow at `at`.
pub(crate) fn there(at: &Place) -> bool {
    fs::symlink_metadata(at.path().join(FILE)).is_ok()
}

impl Found {
    /// The workflow in `at`, or `None` where there is no `WORKFLOW.md`. Those that it uses are
    /// on `shelves`.
    fn at(at: Place, name: &str, scope: Scope, shelves: &Shelves) -> Option<Self> {
        if !there(&at) {
            return None;
        }
        let elsewhere = |name: &str| shelves.used(name).map(|(_, at)| at);
        let read = match read_text(&at) {
            Ok(text) => parse(&text)
                .and_then(|workflow| fits(workflow, name))
                .and_then(|workflow| resolve(workflow, &at, &elsewhere)),
            Err(error) => Err(vec![problem(error)]),
        };
        Some(Self {
            name: name.to_owned(),
            scope,
            at,
            read,
        })
    }

    /// The workflow in any folder, for a person who names it.
    ///
    /// # Errors
    ///
    /// Says why there is none, as a sentence.
    pub(crate) fn folder(path: &Path, shelves: &Shelves) -> Result<Self, String> {
        let root = fs::canonicalize(path)
            .map_err(|error| format!("{} cannot be opened: {error}", path.display()))?;
        let name = root.file_name().unwrap_or_default().to_string_lossy();
        let name = name.into_owned();
        let at = Place {
            root,
            below: PathBuf::new(),
        };
        Self::at(at, &name, Scope::User, shelves)
            .ok_or_else(|| format!("{} has no {FILE}", path.display()))
    }

    /// The workflow that the session wrote to the folder at `path`, which has to be in `tmp`,
    /// its own temporary folder.
    ///
    /// # Errors
    ///
    /// Says why there is none, as a sentence.
    pub(crate) fn written(path: &Path, tmp: &Path, shelves: &Shelves) -> Result<Self, String> {
        let shown = path.display();
        let none = |error: io::Error| format!("{shown} cannot be read: {error}");
        let (path, tmp) = (
            fs::canonicalize(path).map_err(none)?,
            fs::canonicalize(tmp).map_err(none)?,
        );
        let below = path.strip_prefix(&tmp).ok().map(Path::to_path_buf);
        let below = below.filter(|below| below.components().next().is_some());
        let below = below.ok_or_else(|| {
            format!(
                "{shown} is not in this session's temporary folder {}; only a workflow that is \
                 there can be named by its path",
                tmp.display()
            )
        })?;
        let name = path.file_name().and_then(OsStr::to_str).unwrap_or_default();
        let at = Place { root: tmp, below };
        Self::at(at, name, Scope::Session, shelves).ok_or_else(|| format!("{shown} has no {FILE}"))
    }
}

fn problem(text: impl ToString) -> Problem {
    Problem {
        line: 1,
        step: None,
        text: text.to_string(),
        of: None,
    }
}

pub(crate) fn fits(workflow: Workflow, folder: &str) -> Result<Workflow, Vec<Problem>> {
    if workflow.name == folder {
        return Ok(workflow);
    }
    Err(vec![problem(format!(
        "the name is `{}` and its folder is called `{folder}`; both have to be the same",
        workflow.name
    ))])
}

pub(crate) fn read_text(at: &Place) -> io::Result<String> {
    let folder = opened(at)?;
    let file = file_in(&folder, OsStr::new(FILE))?;
    if file.metadata()?.len() > FILE_MAX {
        return Err(io::Error::other(format!("{FILE} has more than 1 MiB")));
    }
    let mut text = String::new();
    file.take(FILE_MAX).read_to_string(&mut text)?;
    Ok(text)
}

const FOLDER: OFlag = OFlag::O_RDONLY
    .union(OFlag::O_DIRECTORY)
    .union(OFlag::O_NOFOLLOW)
    .union(OFlag::O_CLOEXEC);

/// Open a folder one part of its way at a time, so that no link on it is followed, also not
/// one that is put there meanwhile.
fn opened(at: &Place) -> io::Result<OwnedFd> {
    let mut held = open(&at.root, FOLDER, Mode::empty())?;
    for part in at.below.components() {
        let Component::Normal(name) = part else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        held = folder_in(&held, name)?;
    }
    Ok(held)
}

fn folder_in(folder: &OwnedFd, name: &OsStr) -> io::Result<OwnedFd> {
    openat(folder, name, FOLDER, Mode::empty()).map_err(|error| told(error, name))
}

fn file_in(folder: &OwnedFd, name: &OsStr) -> io::Result<File> {
    let flags = OFlag::O_RDONLY
        | OFlag::O_NOFOLLOW
        | OFlag::O_NONBLOCK
        | OFlag::O_NOCTTY
        | OFlag::O_CLOEXEC;
    let file = openat(folder, name, flags, Mode::empty()).map_err(|error| told(error, name))?;
    let file = File::from(file);
    if !file.metadata()?.is_file() {
        return Err(io::Error::other(format!(
            "{} is no ordinary file",
            name.display()
        )));
    }
    Ok(file)
}

fn new_file(folder: &OwnedFd, name: &OsStr) -> io::Result<File> {
    let flags =
        OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_EXCL | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC;
    let file = openat(folder, name, flags, Mode::from_bits_truncate(0o666))?;
    Ok(File::from(file))
}

fn told(error: nix::Error, name: &OsStr) -> io::Error {
    match error {
        nix::Error::ELOOP | nix::Error::ENOTDIR | nix::Error::EMLINK => io::Error::other(format!(
            "{} is a link, which is not followed",
            name.display()
        )),
        error => error.into(),
    }
}

/// What the commands of a session may not read, although Servo itself can.
#[derive(Clone, Debug, Default)]
pub(crate) struct Closed {
    paths: Vec<PathBuf>,
    /// The temporary folder of the session. It is in Servo's home, whose sessions are closed,
    /// and open to its own.
    own: Option<PathBuf>,
}

impl Closed {
    pub(crate) fn of(session: &(impl SessionRef + ?Sized)) -> Self {
        let own = session.dir().map(|dir| dir.join(SESSION_TMP_DIR));
        Self::new(session.read_denied().unwrap_or_default(), own.as_deref())
    }

    pub(crate) fn new(denied: Vec<PathBuf>, own: Option<&Path>) -> Self {
        // Both ways to write one, because a file is looked for by its real path.
        let real = denied.iter().filter_map(|path| fs::canonicalize(path).ok());
        let mut paths: Vec<PathBuf> = real.collect();
        paths.extend(denied);
        Self {
            paths,
            own: own.and_then(|own| fs::canonicalize(own).ok()),
        }
    }

    /// Whether the file or folder at the real path `path` is closed.
    pub(crate) fn has(&self, path: &Path) -> bool {
        let own = self.own.as_ref().filter(|own| path.starts_with(own));
        let mut closed = self.paths.iter().filter(|closed| path.starts_with(closed));
        closed.any(|closed| own.is_none_or(|own| !own.starts_with(closed)))
    }
}

/// Copy the workflow at `from` to `to`, which does not exist yet. Nothing that is `closed` is
/// copied.
///
/// # Errors
///
/// Says what cannot be copied, as a sentence.
pub(crate) fn copy(from: &Place, to: &Place, closed: &Closed) -> Result<(), String> {
    copy_with(from, to, closed, None)
}

/// [`copy`], with `text` in its `WORKFLOW.md` when there is one.
fn copy_with(from: &Place, to: &Place, closed: &Closed, text: Option<&str>) -> Result<(), String> {
    let mut copy = Copy {
        closed,
        bytes: 0,
        files: 0,
    };
    let shown = from.path();
    let copied = opened(from).and_then(|folder| {
        let (shelf, name) = made(to)?;
        let new = new_folder(&shelf, &name)?;
        copy.folder(&folder, &shown, &new, text)
    });
    copied.map_err(|error| {
        format!(
            "{} cannot be copied to {}: {error}",
            shown.display(),
            to.path().display()
        )
    })
}

/// Write the workflow in `from` down in `to` as `name`, in place of one that is there.
///
/// # Errors
///
/// Says why it cannot be written, as a sentence. What was there is still there then.
pub(crate) fn save(from: &Place, to: &Place, name: &str) -> Result<(), String> {
    let text = read_text(from).map_err(|error| error.to_string())?;
    let text = named(&text, name)?;
    let beside = |end: &str| Place {
        root: to.root.clone(),
        below: to.below.with_file_name(format!(".{name}.{end}")),
    };
    let (new, old) = (beside("new"), beside("old"));
    let put = || -> io::Result<()> {
        let (shelf, last) = made(to)?;
        let (new, old) = (part(&new)?, part(&old)?);
        remove(&shelf, &old)?;
        match renameat(&shelf, &*last, &shelf, &*old) {
            Ok(()) | Err(nix::Error::ENOENT) => {}
            Err(error) => return Err(error.into()),
        }
        if let Err(error) = renameat(&shelf, &*new, &shelf, &*last) {
            let _ = renameat(&shelf, &*old, &shelf, &*last);
            return Err(error.into());
        }
        remove(&shelf, &old)
    };
    let clear = || made(&new).and_then(|(shelf, name)| remove(&shelf, &name));
    let saved = clear()
        .map_err(|error| error.to_string())
        .and_then(|()| copy_with(from, &new, &Closed::default(), Some(&text)))
        .and_then(|()| put().map_err(|error| error.to_string()));
    if saved.is_err() {
        let _ = clear();
    }
    saved
}

/// The text of a `WORKFLOW.md` with another name in it. Every other line stays as it was
/// written, unless the name stands where it cannot be replaced by itself.
fn named(text: &str, name: &str) -> Result<String, String> {
    let front = front_matter::split(text)?.ok_or("it does not begin with `---`")?;
    let mut wanted = front.fields()?;
    wanted.insert("name".to_owned(), name.into());
    let lines: Vec<&str> = front.yaml.split_inclusive('\n').collect();
    let replaced = (0..lines.len()).find_map(|at| {
        let (key, _) = lines[at].split_once(':')?;
        if key.trim().trim_matches(['"', '\'']) != "name" {
            return None;
        }
        let line = format!("{}: {name}\n", key.trim_end());
        let yaml = lines[..at].concat() + &line + &lines[at + 1..].concat();
        // One below another field is another name.
        let is_it = front_matter::fields(&yaml).is_ok_and(|fields| fields == wanted);
        is_it.then_some(yaml)
    });
    let yaml = match replaced {
        Some(yaml) => yaml,
        // JSON is YAML too.
        None => {
            let yaml = serde_json::to_string_pretty(&wanted).map_err(|error| error.to_string())?;
            yaml + "\n"
        }
    };
    Ok(format!("---\n{yaml}---\n{}", front.body))
}

fn part(at: &Place) -> io::Result<OsString> {
    let name = at.below.file_name().map(OsStr::to_owned);
    name.ok_or_else(|| io::ErrorKind::InvalidInput.into())
}

/// Make the folders above `at` that are not there yet, and get the last of them with the name
/// that `at` has in it.
fn made(at: &Place) -> io::Result<(OwnedFd, OsString)> {
    let mut held = open(&at.root, FOLDER, Mode::empty())?;
    for part in at.below.parent().into_iter().flat_map(Path::components) {
        let Component::Normal(name) = part else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        match mkdirat(&held, name, Mode::from_bits_truncate(0o777)) {
            Ok(()) | Err(nix::Error::EEXIST) => {}
            Err(error) => return Err(error.into()),
        }
        held = folder_in(&held, name)?;
    }
    Ok((held, part(at)?))
}

fn new_folder(shelf: &OwnedFd, name: &OsStr) -> io::Result<OwnedFd> {
    mkdirat(shelf, name, Mode::from_bits_truncate(0o777))?;
    folder_in(shelf, name)
}

/// Remove what is called `name` in `shelf`, with everything in it, following no link.
fn remove(shelf: &OwnedFd, name: &OsStr) -> io::Result<()> {
    match unlinkat(shelf, name, UnlinkatFlags::NoRemoveDir) {
        Ok(()) | Err(nix::Error::ENOENT) => return Ok(()),
        // Linux and macOS each have their own word for a folder.
        Err(nix::Error::EISDIR | nix::Error::EPERM) => {}
        Err(error) => return Err(error.into()),
    }
    let folder = folder_in(shelf, name)?;
    for (inner, _) in everything(&folder)? {
        remove(&folder, &inner)?;
    }
    Ok(unlinkat(shelf, name, UnlinkatFlags::RemoveDir)?)
}

struct Copy<'a> {
    closed: &'a Closed,
    bytes: u64,
    files: usize,
}

impl Copy<'_> {
    fn folder(
        &mut self,
        folder: &OwnedFd,
        shown: &Path,
        to: &OwnedFd,
        text: Option<&str>,
    ) -> io::Result<()> {
        for (name, kind) in entries(folder)? {
            self.files += 1;
            if self.files > FILES_MAX {
                return Err(io::Error::other(format!(
                    "it has more than {FILES_MAX} files"
                )));
            }
            let from = shown.join(&name);
            if self.closed.has(&from) {
                return Err(io::Error::other(format!(
                    "this session's commands may not read {}",
                    from.display()
                )));
            }
            let is_folder = match kind {
                Some(kind) => kind == Type::Directory,
                // Some file systems do not say.
                None => fs::symlink_metadata(&from)?.is_dir(),
            };
            if is_folder {
                let new = new_folder(to, &name)?;
                self.folder(&folder_in(folder, &name)?, &from, &new, None)?;
            } else if let Some(text) = text.filter(|_| name == FILE) {
                new_file(to, &name)?.write_all(text.as_bytes())?;
            } else {
                self.file(file_in(folder, &name)?, new_file(to, &name)?)?;
            }
        }
        Ok(())
    }

    fn file(&mut self, from: File, mut out: File) -> io::Result<()> {
        let permissions = from.metadata()?.permissions();
        // One byte more than there is room for tells that it is too much.
        let room = FOLDER_MAX - self.bytes;
        self.bytes += io::copy(&mut from.take(room + 1), &mut out)?;
        if self.bytes > FOLDER_MAX {
            return Err(io::Error::other("it has more than 100 MiB"));
        }
        out.set_permissions(permissions)
    }
}

/// The most files that are read to be shown, and the most bytes of one and of all.
const SHOWN_FILES: usize = 200;
const SHOWN_FILE: u64 = 1024 * 1024;
const SHOWN_ALL: u64 = 8 * 1024 * 1024;

/// A file to look at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Shown {
    /// Its way from the folder, or how a person writes where it is.
    pub(crate) name: String,
    /// What is in it, or why that cannot be shown, as a sentence.
    pub(crate) text: Result<String, String>,
}

/// The files of the workflow in `at`, its `WORKFLOW.md` first and then by name, and how many
/// there are besides those.
pub(crate) fn shown(at: &Place) -> io::Result<(Vec<Shown>, usize)> {
    let folder = opened(at)?;
    let mut names = Vec::new();
    names_in(&folder, Path::new(""), &mut names)?;
    names.sort_by_key(|name| (name.as_path() != Path::new(FILE), name.clone()));
    let left_out = names.len().saturating_sub(SHOWN_FILES);
    names.truncate(SHOWN_FILES);
    let mut room = SHOWN_ALL;
    let shown = names.into_iter().map(|name| {
        let at = Place {
            root: at.root.clone(),
            below: at.below.join(name.parent().unwrap_or(Path::new(""))),
        };
        let file = opened(&at).and_then(|folder| {
            let file = file_in(&folder, name.file_name().unwrap_or_default())?;
            contents(file, &mut room)
        });
        Shown {
            name: name.display().to_string(),
            text: file.map_err(|error| error.to_string()),
        }
    });
    Ok((shown.collect(), left_out))
}

/// The path of every file in `at`, in order.
pub(crate) fn names(at: &Place) -> io::Result<Vec<PathBuf>> {
    let mut names = Vec::new();
    names_in(&opened(at)?, Path::new(""), &mut names)?;
    names.sort();
    Ok(names)
}

/// Add every file in `at` to `digest`: its path, whether it can be run, and what is in it.
pub(crate) fn digest(at: &Place, digest: &mut Sha256) -> io::Result<()> {
    for name in names(at)? {
        let folder = Place {
            root: at.root.clone(),
            below: at.below.join(name.parent().unwrap_or(Path::new(""))),
        };
        let file = file_in(&opened(&folder)?, name.file_name().unwrap_or_default())?;
        add(digest, name.as_os_str().as_encoded_bytes());
        let mode = file.metadata()?.permissions().mode();
        add(digest, &[u8::from(mode & 0o111 != 0)]);
        let mut bytes = Vec::new();
        file.take(FOLDER_MAX).read_to_end(&mut bytes)?;
        add(digest, &bytes);
    }
    Ok(())
}

/// Add `bytes` to `digest` with their length, so that two are never the same as one.
pub(crate) fn add(digest: &mut Sha256, bytes: &[u8]) {
    digest.update((bytes.len() as u64).to_le_bytes());
    digest.update(bytes);
}

/// What `digest` came to, as text.
pub(crate) fn hex(digest: Sha256) -> String {
    let digest = digest.finalize();
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Every file in `at` with a number for what is in it, to tell which ones differ.
pub(crate) fn marks(at: &Place) -> io::Result<BTreeMap<String, u64>> {
    let mut names = Vec::new();
    names_in(&opened(at)?, Path::new(""), &mut names)?;
    let mut marks = BTreeMap::new();
    for name in names {
        let folder = Place {
            root: at.root.clone(),
            below: at.below.join(name.parent().unwrap_or(Path::new(""))),
        };
        let file = file_in(&opened(&folder)?, name.file_name().unwrap_or_default())?;
        let mut hasher = DefaultHasher::new();
        file.metadata()?.permissions().mode().hash(&mut hasher);
        let mut bytes = Vec::new();
        file.take(FOLDER_MAX).read_to_end(&mut bytes)?;
        bytes.hash(&mut hasher);
        marks.insert(name.display().to_string(), hasher.finish());
    }
    Ok(marks)
}

/// The file at `path`, which a definition or a skill is in, by a name that says where.
pub(crate) fn shown_outside(path: &Path, name: String) -> Shown {
    let text = File::open(path).and_then(|file| contents(file, &mut SHOWN_ALL.clone()));
    Shown {
        name,
        text: text.map_err(|error| error.to_string()),
    }
}

fn contents(file: File, room: &mut u64) -> io::Result<String> {
    let size = file.metadata()?.len();
    if size > SHOWN_FILE || size > *room {
        return Err(io::Error::other("It is too large to show here."));
    }
    let mut bytes = Vec::new();
    file.take(SHOWN_FILE).read_to_end(&mut bytes)?;
    *room = room.saturating_sub(bytes.len() as u64);
    let is_text = !bytes.contains(&0);
    let text = String::from_utf8(bytes).ok().filter(|_| is_text);
    text.ok_or_else(|| io::Error::other("It is not text."))
}

fn names_in(folder: &OwnedFd, below: &Path, names: &mut Vec<PathBuf>) -> io::Result<()> {
    for (name, kind) in entries(folder)? {
        if names.len() > FILES_MAX {
            return Ok(());
        }
        let way = below.join(&name);
        // Some file systems do not say what an entry is. A link is a file that is not read.
        let inside = match kind {
            Some(Type::Directory) | None => folder_in(folder, &name).ok(),
            Some(_) => None,
        };
        match inside {
            Some(inside) => names_in(&inside, &way, names)?,
            None => names.push(way),
        }
    }
    Ok(())
}

/// What is in a folder, without what tools leave behind.
fn entries(folder: &OwnedFd) -> io::Result<Vec<(OsString, Option<Type>)>> {
    let mut entries = everything(folder)?;
    entries.retain(|(name, _)| !LEFT_BEHIND.iter().any(|it| name == *it));
    Ok(entries)
}

fn everything(folder: &OwnedFd) -> io::Result<Vec<(OsString, Option<Type>)>> {
    let mut entries = Vec::new();
    for entry in Dir::from_fd(folder.try_clone()?)?.iter() {
        let entry = entry?;
        let name = OsStr::from_bytes(entry.file_name().to_bytes()).to_owned();
        if name != "." && name != ".." {
            entries.push((name, entry.file_type()));
        }
    }
    Ok(entries)
}

/// Everything that `workflow` and those that it runs name in their own folders and that is not
/// there. That of `workflow` is `folder`.
pub(crate) fn missing(workflow: &Workflow, folder: &Path) -> Vec<Problem> {
    missing_with(workflow, folder, crate::python::is_there())
}

/// The same, with whether there is a `python3` for the scripts.
fn missing_with(workflow: &Workflow, folder: &Path, has_python: bool) -> Vec<Problem> {
    let mut problems = Vec::new();
    let mut wrong = |flow: Option<&Flow>, line: u32, step: Option<&Step>, text: String| {
        problems.push(Problem {
            line,
            step: step.map(|step| step.heading().to_owned()),
            text,
            of: flow.map(|flow| flow.shown.clone()),
        });
    };
    // That there is no Python is said once.
    let is_told = std::cell::Cell::new(has_python);
    let no_script = |line: &str, folder: &Path| {
        let script = script(line)?;
        if !folder.join("scripts").join(script).is_file() {
            return Some(format!("there is no `scripts/{script}`"));
        }
        let no_python = "needs `python3`, and there is none on the PATH";
        (!is_told.replace(true)).then(|| format!("`{script}` {no_python}"))
    };
    if let Some((line, at)) = &workflow.setup
        && let Some(text) = no_script(line, folder)
    {
        wrong(None, *at, None, text);
    }
    each_step(workflow, folder, &mut |step, folders, flow| {
        let folder = &folders.own;
        let line = match &step.kind {
            Kind::Agent {
                task, task_line, ..
            } => {
                for link in links(task) {
                    let is_inside = Path::new(link)
                        .components()
                        .all(|part| matches!(part, Component::Normal(_)));
                    if !is_inside || !folder.join(link).exists() {
                        let text = format!("there is no `{link}` in its folder");
                        wrong(flow, *task_line, Some(step), text);
                    }
                }
                None
            }
            Kind::Command { line } => Some(line),
            Kind::Group { next, .. } => next.as_ref().map(|next| &next.line),
            Kind::Uses { flow, .. } => {
                if let Some(flow) = flow
                    && let Some((line, at)) = &flow.workflow.setup
                    && let Some(text) = no_script(line, &flow.folder)
                {
                    wrong(Some(flow), *at, None, text);
                }
                None
            }
            Kind::Ask { .. } => None,
        };
        if let Some(text) = line.and_then(|line| no_script(line, folder)) {
            wrong(flow, step.line, Some(step), text);
        }
    });
    problems
}

/// The file in `scripts/` that a command line begins with: a name that ends in `.py`, with no
/// `/` in it.
pub(crate) fn script(line: &str) -> Option<&str> {
    let first = line.split_whitespace().next()?;
    let is_name = first
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    (is_name && first.ends_with(".py")).then_some(first)
}

#[cfg(test)]
mod tests;
