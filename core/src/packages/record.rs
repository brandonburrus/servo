//! `packages.json`: what is installed, where it came from, and what of it was approved.

use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use servo_agent_plugin_sdk::{LOCKS_DIR, PACKAGES_DATA_DIR, PACKAGES_DIR, Sha256Hex};

use super::contents::{Approvable, Format};
use super::update::Seen;
use super::{PackageError, files};
use crate::durable::{self, FileLock, LOCK_HELD_HINT, LOCK_PATIENCE, lock_exclusive};

const RECORD_FILE: &str = "packages.json";
/// The format that this build writes.
const VERSION: u64 = 1;
/// The longest record that is read.
const MAX_BYTES: u64 = 16 * 1024 * 1024;

/// One installed package.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Installed {
    pub name: String,
    /// `claude` or `agent-plugins`.
    pub format: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub origin: Origin,
    /// Over its files, which are in a folder of this name.
    pub digest: Sha256Hex,
    /// The folders like `node_modules` that it came with.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(crate) brought: BTreeSet<String>,
    pub(crate) approved: Vec<Approved>,
    /// What the list that led to it says of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) entry: Option<Map<String, Value>>,
    /// Whether the npm or Bun packages that it needs were installed. `None` when it needs
    /// none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dependencies_installed: Option<bool>,
    /// In RFC 3339, as every time here.
    pub installed_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    /// The last look for another version that found the repository.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_at: Option<String>,
    /// The versions since this one, the newest last.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) seen: Vec<Seen>,
    /// Whether one of them needs the owner's yes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) waits: bool,
}

/// Where a package came from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    Folder(PathBuf),
    Repository {
        /// The repository that the owner named.
        address: String,
        /// The branch it follows, or the tag or the commit it is held to.
        at: At,
        commit: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        listed: Option<Listed>,
    },
}

/// What of a repository was named.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum At {
    /// The branch that is the default, whichever that is.
    Default(String),
    Branch(String),
    Tag(String),
    Commit,
}

/// How the list of a repository led to a package.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listed {
    /// Its name in the list.
    pub name: String,
    /// The folder of it, empty for the root.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub folder: String,
    /// The repository that the list leads to, when that is another one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elsewhere: Option<Elsewhere>,
}

/// Another repository than that of the list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Elsewhere {
    pub address: String,
    pub commit: String,
}

/// A part that the owner approved.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Approved {
    kind: String,
    name: String,
    definition: Sha256Hex,
}

impl From<Approvable> for Approved {
    fn from(part: Approvable) -> Self {
        Self {
            kind: part.kind.to_owned(),
            name: part.name,
            definition: part.definition,
        }
    }
}

impl Approved {
    /// Whether it is `part` under any name.
    pub(crate) fn is_as(&self, part: &Approvable) -> bool {
        self.kind == part.kind && self.definition == part.definition
    }
}

impl PartialEq<Approvable> for Approved {
    fn eq(&self, part: &Approvable) -> bool {
        self.name == part.name && self.is_as(part)
    }
}

impl Installed {
    fn known_format(&self) -> Option<Format> {
        Format::parse(&self.format)
    }

    /// Whether the owner approved a plugin for Servo itself in it.
    pub(crate) fn has_harness(&self) -> bool {
        self.approved
            .iter()
            .any(|part| part.kind == super::contents::HARNESS)
    }

    /// The commit of its files, when it came from a repository.
    #[must_use]
    pub fn commit(&self) -> Option<&str> {
        match &self.origin {
            Origin::Folder(_) => None,
            Origin::Repository { commit, listed, .. } => {
                let elsewhere = listed.as_ref().and_then(|listed| listed.elsewhere.as_ref());
                Some(elsewhere.map_or(commit, |elsewhere| &elsewhere.commit))
            }
        }
    }
}

impl Origin {
    /// The owner of the repository that the package is in, on a host that has owners.
    #[must_use]
    pub fn owner(&self) -> Option<&str> {
        let Self::Repository {
            address, listed, ..
        } = self
        else {
            return None;
        };
        let elsewhere = listed.as_ref().and_then(|listed| listed.elsewhere.as_ref());
        owner_of(elsewhere.map_or(address, |elsewhere| &elsewhere.address))
    }
}

/// The owner in `https://<host>/<owner>/<repository>`.
pub(super) fn owner_of(address: &str) -> Option<&str> {
    let (_, path) = address.strip_prefix("https://")?.split_once('/')?;
    let (owner, repository) = path.split_once('/')?;
    (!owner.is_empty() && !repository.is_empty()).then_some(owner)
}

/// How the name of a folder for one install begins.
const SCRATCH: &str = ".new-";

/// Where packages are kept in a servo home.
#[derive(Clone, Debug)]
pub(crate) struct Places {
    home: PathBuf,
}

impl Places {
    pub(crate) fn new(home: &Path) -> Self {
        Self {
            home: home.to_path_buf(),
        }
    }

    fn packages(&self) -> PathBuf {
        self.home.join(PACKAGES_DIR)
    }

    fn record(&self) -> PathBuf {
        self.packages().join(RECORD_FILE)
    }

    /// Every version of the package `name`.
    pub(crate) fn versions(&self, name: &str) -> PathBuf {
        self.packages().join(name)
    }

    pub(crate) fn copy(&self, name: &str, digest: &Sha256Hex) -> PathBuf {
        self.versions(name).join(digest.as_str())
    }

    /// Where the programs of the package `name` keep what they write.
    pub(crate) fn data(&self, name: &str) -> PathBuf {
        self.home.join(PACKAGES_DATA_DIR).join(name)
    }

    /// A folder for one install that no other process uses. The dot keeps it apart from the
    /// packages, whose names have none in front.
    pub(crate) fn scratch(&self) -> PathBuf {
        let id = crate::new_session_id();
        self.packages().join(format!("{SCRATCH}{id}"))
    }

    /// Every folder that [`scratch`](Self::scratch) has named and that is still there.
    pub(crate) fn scratches(&self) -> Vec<PathBuf> {
        let Ok(entries) = fs::read_dir(self.packages()) else {
            return Vec::new();
        };
        let entries = entries.filter_map(Result::ok);
        let scratches = entries.filter(|entry| {
            let name = entry.file_name();
            name.as_encoded_bytes().starts_with(SCRATCH.as_bytes())
                && entry.file_type().is_ok_and(|kind| kind.is_dir())
        });
        scratches.map(|entry| entry.path()).collect()
    }

    fn lock_file(&self, name: &str) -> io::Result<(PathBuf, File)> {
        let locks = self.home.join(LOCKS_DIR);
        files::private_dir_all(&locks)?;
        let path = locks.join(name);
        let mut options = OpenOptions::new();
        let file = durable::open_private(&path, options.read(true).write(true).create(true))?;
        Ok((path, file))
    }

    /// The lock that a process holds shared while it uses a copy.
    pub(crate) fn use_lock(&self, name: &str, digest: &Sha256Hex) -> io::Result<File> {
        let file = format!("package-{name}-{digest}.lock");
        self.lock_file(&file).map(|(_, file)| file)
    }
}

/// Whether `text` can be the name of a copy.
fn is_digest(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Every installed package, in the order they were installed.
///
/// # Errors
///
/// The record cannot be read, or a newer Servo wrote it.
pub fn installed(home: &Path) -> Result<Vec<Installed>, PackageError> {
    read(&Places::new(home))
}

pub(crate) fn read(places: &Places) -> Result<Vec<Installed>, PackageError> {
    let path = places.record();
    let broken = |problem: String| {
        PackageError::new(
            format!(
                "the record of installed Agent Plugins, {}, {problem}",
                path.display()
            ),
            "move the file away, and install the plugins again",
        )
    };
    let mut text = String::new();
    let mut options = OpenOptions::new();
    match durable::open_private(&path, options.read(true)) {
        Ok(file) => file
            .take(MAX_BYTES)
            .read_to_string(&mut text)
            .map_err(|error| broken(format!("could not be read: {error}")))?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(broken(format!("could not be read: {error}"))),
    };
    let mut record: Value =
        serde_json::from_str(&text).map_err(|error| broken(format!("is broken: {error}")))?;
    match record.get("version").and_then(Value::as_u64) {
        Some(VERSION) => {}
        Some(version) if version > VERSION => {
            return Err(PackageError::new(
                format!(
                    "a newer Servo wrote the record of installed Agent Plugins, {}",
                    path.display()
                ),
                "update Servo with servo update",
            ));
        }
        _ => return Err(broken("has no version".to_owned())),
    }
    let packages: Vec<Installed> = serde_json::from_value(record["packages"].take())
        .map_err(|error| broken(format!("is broken: {error}")))?;
    let mut names = BTreeSet::new();
    let sound = packages.iter().all(|package| {
        super::is_valid_name(&package.name)
            && package.known_format().is_some()
            && is_digest(package.digest.as_str())
            && names.insert(package.name.as_str())
    });
    match sound {
        true => Ok(packages),
        false => Err(broken("has a package that no Servo wrote".to_owned())),
    }
}

/// Change the record under its lock. Nothing is written when `change` fails.
pub(crate) fn change<T>(
    places: &Places,
    change: impl FnOnce(&mut Vec<Installed>) -> Result<T, PackageError>,
) -> Result<T, PackageError> {
    let unwritable = |error: io::Error| {
        PackageError::new(
            format!(
                "{} could not be written: {error}",
                places.record().display()
            ),
            "check the permissions of the servo home",
        )
    };
    files::private_dir_all(&places.packages()).map_err(unwritable)?;
    let (path, file) = places.lock_file("packages.lock").map_err(unwritable)?;
    let _lock: FileLock = lock_exclusive(file, LOCK_PATIENCE).map_err(|error| {
        PackageError::new(
            format!("{} could not be locked: {error}", path.display()),
            LOCK_HELD_HINT,
        )
    })?;
    let mut packages = read(places)?;
    let answer = change(&mut packages)?;
    let record = json!({ "version": VERSION, "packages": packages });
    let text = format!("{record:#}\n");
    durable::atomic_write(&places.record(), text.as_bytes()).map_err(unwritable)?;
    Ok(answer)
}

/// Whether the record is there at all, which it is not for most owners.
pub(crate) fn exists(places: &Places) -> bool {
    fs::symlink_metadata(places.record()).is_ok()
}
