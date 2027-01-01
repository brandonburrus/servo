//! Installing a package in two steps: fetch it and say what is in it, then put exactly that
//! in place.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use jiff::Timestamp;
use nix::fcntl::{Flock, FlockArg};
use serde_json::{Map, Value};
use servo_agent_plugin_sdk::Sha256Hex;

use super::contents::{self, Contents};
use super::files::{self, Findings, Fingerprint};
use super::git::{self, Fetched, Reached};
use super::list::{self, List, Place};
use super::record::{self, At, Elsewhere, Installed, Listed, Origin, Places};
use super::shelf::{From, Shelf};
use super::{Address, PackageError, Ref, Source, node};
use crate::durable;

/// What a source led to.
#[derive(Debug)]
pub enum Found {
    /// One package, which nothing of is installed yet.
    Package(Box<Candidate>),
    /// A list of several, and none was named.
    List(Box<Shelf>),
}

/// A package that was fetched and read, and waits for the owner's answer. Dropping it
/// removes what was fetched.
#[derive(Debug)]
pub struct Candidate {
    places: Places,
    /// Goes with everything in it when this does.
    scratch: Scratch,
    fingerprint: Fingerprint,
    contents: Contents,
    /// What the list that led to it says of it, which can be all there is.
    entry: Option<Map<String, Value>>,
    findings: Findings,
    origin: Origin,
    date: Option<Timestamp>,
}

/// A folder for one install, which goes with everything in it when this does.
#[derive(Debug)]
pub(super) struct Scratch {
    folder: PathBuf,
    /// Says to [`Scratch::sweep`] that somebody still works here, until the process ends.
    _lock: Option<Flock<File>>,
}

/// The file in a [`Scratch`] folder that its process holds.
const SCRATCH_LOCK: &str = "lock";

/// How long a folder without an owner stays: a moment for one whose owner is about to lock it,
/// and a day for one that says nothing, which an older Servo may still work in.
const SCRATCH_STAYS: Duration = Duration::from_secs(60);
const UNKNOWN_STAYS: Duration = Duration::from_secs(24 * 60 * 60);

impl Scratch {
    pub(super) fn new(places: &Places) -> Result<Self, PackageError> {
        Self::at(places.scratch())
    }

    fn at(folder: PathBuf) -> Result<Self, PackageError> {
        git::scratch(&folder)?;
        let file = durable::open_new(&folder.join(SCRATCH_LOCK)).ok();
        let lock = file.and_then(|file| Flock::lock(file, FlockArg::LockExclusiveNonblock).ok());
        Ok(Self {
            folder,
            _lock: lock,
        })
    }

    /// Remove the folders of installs that were cut off. Call it under the lock of the record.
    fn sweep(places: &Places) {
        for folder in places.scratches() {
            let mut options = OpenOptions::new();
            let lock = durable::open_private(&folder.join(SCRATCH_LOCK), options.read(true));
            let (lock, stays) = match lock.map(|file| {
                Flock::lock(file, FlockArg::LockExclusiveNonblock).map_err(|(_, error)| error)
            }) {
                Ok(Ok(lock)) => (Some(lock), SCRATCH_STAYS),
                Ok(Err(_)) => continue,
                Err(_) => (None, UNKNOWN_STAYS),
            };
            let made = fs::symlink_metadata(&folder).and_then(|found| found.modified());
            let age = made.ok().and_then(|made| made.elapsed().ok());
            if age.is_some_and(|age| age >= stays) {
                let _ = fs::remove_dir_all(&folder);
            }
            drop(lock);
        }
    }

    fn copy(&self) -> PathBuf {
        self.folder.join("copy")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.folder);
    }
}

/// Fetch the package at `source` into the servo home `home`, or the one called `name` of the
/// list that is there.
///
/// Nothing of it runs, and nothing is installed. It waits for git, so call it where blocking
/// is allowed.
///
/// # Errors
///
/// It cannot be fetched, is no package, or holds something that no package may.
pub fn find(home: &Path, source: &Source, name: Option<&str>) -> Result<Found, PackageError> {
    let finding = Finding::new(&Places::new(home), name)?;
    match source {
        Source::Folder(folder) => finding.in_folder(folder),
        Source::Repository { address, at } => {
            git::check_installed()?;
            let fetched = git::fetch(&finding.scratch.folder, address, at)?;
            finding.in_repository(&fetched, address, at)
        }
    }
}

/// Which commit an update takes in the repository that a list leads to.
#[derive(Clone, Copy, Debug)]
pub(super) struct Held<'a> {
    pub(super) elsewhere: Option<&'a str>,
    /// Whether the owner approved it, so that it need not be on what the list follows.
    pub(super) by_owner: bool,
}

/// Fetch a package that is installed once more: what `at` has now, or an earlier commit of
/// it.
pub(super) fn find_again(
    places: &Places,
    address: &Address,
    at: &Ref,
    name: Option<&str>,
    held: Option<(&str, Held<'_>)>,
) -> Result<Candidate, PackageError> {
    let mut finding = Finding::new(places, name)?;
    let fetched = match held {
        None => git::fetch(&finding.scratch.folder, address, at)?,
        Some((commit, held)) => {
            finding.held = Some(held);
            match held.by_owner {
                true => git::fetch(
                    &finding.scratch.folder,
                    address,
                    &Ref::Commit(commit.to_owned()),
                )?,
                false => git::fetch_within(&finding.scratch.folder, address, at, commit)?,
            }
        }
    };
    match finding.in_repository(&fetched, address, at)? {
        Found::Package(candidate) => Ok(*candidate),
        Found::List(_) => Err(PackageError::new(
            format!("{address} is a list of several plugins now"),
            "remove the plugin, and add the one that you want",
        )),
    }
}

pub(super) struct Finding<'a> {
    places: Places,
    scratch: Scratch,
    name: Option<&'a str>,
    held: Option<Held<'a>>,
}

/// What a list says of the package that was asked for, or its names when none was.
enum Chosen {
    /// There is no list, or the root is a package itself.
    Root,
    Several(List),
    Entry(Map<String, Value>, Place),
}

impl<'a> Finding<'a> {
    pub(super) fn new(places: &Places, name: Option<&'a str>) -> Result<Self, PackageError> {
        let scratch = Scratch::new(places)?;
        Ok(Self {
            places: places.clone(),
            scratch,
            name,
            held: None,
        })
    }

    /// Which package of the list that `read` finds is asked for.
    fn choose(
        &self,
        read: &dyn Fn(&str) -> Result<Option<String>, String>,
    ) -> Result<Chosen, PackageError> {
        if self.name.is_none() {
            // Copilot's are the standard's place and two more.
            for manifest in [super::claude::MANIFEST]
                .iter()
                .chain(&super::copilot::MANIFESTS)
            {
                if read(manifest).is_ok_and(|text| text.is_some()) {
                    return Ok(Chosen::Root);
                }
            }
        }
        let list = List::read(read)?;
        let (list, name) = match (list, self.name) {
            (None, None) => return Ok(Chosen::Root),
            (None, Some(name)) => {
                return Err(PackageError::new(
                    format!("there is no list of plugins there to take {name} from"),
                    "leave the name out to install the plugin itself",
                ));
            }
            (Some(list), None) => return Ok(Chosen::Several(list)),
            (Some(list), Some(name)) => (list, name),
        };
        let entry = list.find(name).ok_or_else(|| {
            PackageError::new(
                format!("the list has no plugin called {name}"),
                format!("it has {}", list.names().join(", ")),
            )
        })?;
        Ok(Chosen::Entry(entry.clone(), list.place(entry)?))
    }

    pub(super) fn in_folder(self, folder: &Path) -> Result<Found, PackageError> {
        let read = |path: &str| files::read_text(folder, path);
        let last = folder_name(folder);
        let origin = |folder: &Path| {
            let folder = fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf());
            Origin::Folder(folder)
        };
        let copy = self.scratch.copy();
        match self.choose(&read)? {
            Chosen::Several(list) => Ok(self.several(list, From::Folder(folder.to_path_buf()))),
            Chosen::Root => {
                let findings = files::copy_folder(folder, &copy)?;
                self.found(&last, None, findings, origin(folder), None)
            }
            Chosen::Entry(entry, Place::Here(below)) => {
                let root = fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf());
                let below = folder.join(below);
                // The list is the folder's, so a link in it may not lead to anything else.
                if !fs::canonicalize(&below).is_ok_and(|below| below.starts_with(&root)) {
                    return Err(PackageError::new(
                        format!("the list leads to {}, which is not in it", below.display()),
                        "check the source of the plugin in the list",
                    ));
                }
                let findings = files::copy_folder(&below, &copy)?;
                self.found(&last, Some(&entry), findings, origin(&below), None)
            }
            Chosen::Entry(..) => Err(PackageError::new(
                "the list of a folder can only lead to plugins in that folder",
                "add the repository that the plugin is in",
            )),
        }
    }

    pub(super) fn in_repository(
        self,
        fetched: &Fetched,
        address: &Address,
        at: &Ref,
    ) -> Result<Found, PackageError> {
        let last = address.last();
        let origin = |listed| Origin::Repository {
            address: address.as_str().to_owned(),
            at: match (at, &fetched.reached) {
                (Ref::Default, Reached::Branch(branch)) => At::Default(branch.clone()),
                (_, Reached::Branch(branch)) => At::Branch(branch.clone()),
                (_, Reached::Tag(tag)) => At::Tag(tag.clone()),
                (_, Reached::Commit) => At::Commit,
            },
            commit: fetched.commit.clone(),
            listed,
        };
        let read = |path: &str| fetched.read_text(path);
        let copy = self.scratch.copy();
        match self.choose(&read)? {
            Chosen::Several(list) => {
                let from = From::Repository {
                    fetched: fetched.clone(),
                    address: address.clone(),
                    at: at.clone(),
                };
                Ok(self.several(list, from))
            }
            Chosen::Root => {
                let findings = fetched.write("", &copy)?;
                self.found(last, None, findings, origin(None), fetched.date)
            }
            Chosen::Entry(entry, Place::Here(folder)) => {
                let findings = fetched.write(&folder, &copy)?;
                let listed = Listed {
                    name: self.name.unwrap_or_default().to_owned(),
                    folder,
                    elsewhere: None,
                };
                let origin = origin(Some(listed));
                self.found(last, Some(&entry), findings, origin, fetched.date)
            }
            Chosen::Entry(entry, Place::Elsewhere(place)) => self.elsewhere(&entry, place, origin),
        }
    }

    fn several(self, list: List, from: From) -> Found {
        Found::List(Box::new(Shelf::new(self.places, self.scratch, list, from)))
    }

    /// The package of a list's `entry` that is in the repository `place`.
    fn elsewhere(
        self,
        entry: &Map<String, Value>,
        place: list::Elsewhere,
        origin: impl FnOnce(Option<Listed>) -> Origin,
    ) -> Result<Found, PackageError> {
        let scratch = self.scratch.folder.join("elsewhere");
        git::scratch(&scratch)?;
        let at = match place.commit {
            Some(commit) => Ref::Commit(commit),
            None => place.at,
        };
        let other = match self.held {
            Some(Held {
                elsewhere: Some(commit),
                by_owner,
            }) => match by_owner {
                true => git::fetch(&scratch, &place.address, &Ref::Commit(commit.to_owned()))?,
                false => git::fetch_within(&scratch, &place.address, &at, commit)?,
            },
            _ => git::fetch(&scratch, &place.address, &at)?,
        };
        let findings = other.write(&place.folder, &self.scratch.copy())?;
        let listed = Listed {
            name: self.name.unwrap_or_default().to_owned(),
            folder: place.folder,
            elsewhere: Some(Elsewhere {
                address: place.address.as_str().to_owned(),
                commit: other.commit.clone(),
            }),
        };
        let last = place.address.last().to_owned();
        self.found(
            &last,
            Some(entry),
            findings,
            origin(Some(listed)),
            other.date,
        )
    }

    fn found(
        self,
        last: &str,
        entry: Option<&Map<String, Value>>,
        findings: Findings,
        origin: Origin,
        date: Option<Timestamp>,
    ) -> Result<Found, PackageError> {
        let candidate = self.candidate(last, entry, findings, origin, date)?;
        Ok(Found::Package(Box::new(candidate)))
    }

    fn candidate(
        self,
        last: &str,
        entry: Option<&Map<String, Value>>,
        findings: Findings,
        origin: Origin,
        date: Option<Timestamp>,
    ) -> Result<Candidate, PackageError> {
        let copy = self.scratch.copy();
        let contents = contents::read(&copy, last, entry)?;
        let fingerprint = files::fingerprint(&copy, None).map_err(|error| unread(&copy, &error))?;
        Ok(Candidate {
            places: self.places,
            scratch: self.scratch,
            fingerprint,
            contents,
            entry: entry.cloned(),
            findings,
            origin,
            date,
        })
    }
}

fn folder_name(folder: &Path) -> String {
    let full = fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf());
    let name = full.file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

fn unread(path: &Path, error: &io::Error) -> PackageError {
    PackageError::new(
        format!("{} could not be read: {error}", path.display()),
        "try again",
    )
}

impl Candidate {
    /// The package in `folder`, of which a list said `entry` when it was installed.
    pub(super) fn of_folder(
        places: &Places,
        folder: &Path,
        entry: Option<&Map<String, Value>>,
    ) -> Result<Self, PackageError> {
        let finding = Finding::new(places, None)?;
        let findings = files::copy_folder(folder, &finding.scratch.copy())?;
        let origin = Origin::Folder(folder.to_path_buf());
        finding.candidate(&folder_name(folder), entry, findings, origin, None)
    }

    pub(super) fn digest(&self) -> &Sha256Hex {
        &self.fingerprint.sha256
    }

    pub(super) fn entry(&self) -> Option<&Map<String, Value>> {
        self.entry.as_ref()
    }

    pub(super) fn places(&self) -> &Places {
        &self.places
    }

    pub(super) fn set_origin(&mut self, origin: Origin) {
        self.origin = origin;
    }

    /// What is in it.
    #[must_use]
    pub fn contents(&self) -> &Contents {
        &self.contents
    }

    /// What its files say about it that was not fetched.
    #[must_use]
    pub fn findings(&self) -> &Findings {
        &self.findings
    }

    #[must_use]
    pub fn origin(&self) -> &Origin {
        &self.origin
    }

    /// When its commit says it was made. Whoever made it chose that date.
    #[must_use]
    pub fn date(&self) -> Option<Timestamp> {
        self.date
    }

    /// Who made it: whom it names, or the owner of the repository that it is in.
    #[must_use]
    pub fn author(&self) -> Option<String> {
        let author = self.contents.author.clone();
        author.or_else(|| self.origin.owner().map(str::to_owned))
    }

    /// The folder it was read from, which is there until this is dropped.
    #[must_use]
    pub fn folder(&self) -> PathBuf {
        self.scratch.copy()
    }

    /// Fail when a package of its name is installed.
    ///
    /// # Errors
    ///
    /// One is, or the record cannot be read.
    pub fn check_name(&self) -> Result<(), PackageError> {
        free(&self.contents.name, &record::read(&self.places)?)
    }

    /// Install the npm or Bun packages that it needs, which the owner has to have allowed.
    ///
    /// # Errors
    ///
    /// The program that installs them is missing, failed, or took too long. Nothing of them
    /// is left then, and the package can still be installed without them.
    pub fn install_dependencies(
        &mut self,
        env: &BTreeMap<String, String>,
    ) -> Result<(), PackageError> {
        let Some(needed) = &self.contents.dependencies else {
            return Ok(());
        };
        let folder = self.scratch.folder.join("dependencies");
        node::install(&self.scratch.copy(), &folder, needed, env)
    }

    /// Put it in place, with the parts that were shown.
    ///
    /// # Errors
    ///
    /// Its files are not those that were read, its name was taken meanwhile, or the servo
    /// home cannot be written.
    pub fn install(self) -> Result<Installed, PackageError> {
        let (candidate, installed) = self.approved()?;
        let name = &installed.name;
        record::change(&candidate.places, |packages| {
            free(name, packages)?;
            sweep(&candidate.places, name, packages);
            candidate.put_in_place(&installed)?;
            packages.push(installed.clone());
            Ok(())
        })?;
        Ok(installed)
    }

    /// What the record gets for it, with every part approved, when its files are still those
    /// that were read.
    pub(super) fn approved(self) -> Result<(Self, Installed), PackageError> {
        let copy = self.scratch.copy();
        let now = files::fingerprint(&copy, Some(&self.fingerprint.brought))
            .map_err(|error| unread(&copy, &error))?;
        if now != self.fingerprint {
            return Err(PackageError::new(
                "the files of the plugin changed after they were read, so nothing was installed",
                "try again",
            ));
        }
        let Contents {
            name,
            format,
            version,
            dependencies,
            ..
        } = &self.contents;
        let installed = Installed {
            name: name.clone(),
            format: format.as_str().to_owned(),
            version: version.clone(),
            origin: self.origin.clone(),
            digest: self.fingerprint.sha256.clone(),
            brought: self.fingerprint.brought.clone(),
            approved: self
                .contents
                .approvable()
                .into_iter()
                .map(Into::into)
                .collect(),
            entry: self.entry.clone(),
            dependencies_installed: dependencies
                .as_ref()
                .map(|_| copy.join("node_modules").is_dir()),
            installed_at: Timestamp::now().to_string(),
            updated_at: None,
            checked_at: None,
            seen: Vec::new(),
            waits: false,
        };
        Ok((self, installed))
    }

    /// Move its files to where `installed` says that they are. Call it under the lock of the
    /// record.
    pub(super) fn put_in_place(&self, installed: &Installed) -> Result<(), PackageError> {
        let (places, name) = (&self.places, &installed.name);
        let (copy, place) = (self.scratch.copy(), places.copy(name, &installed.digest));
        let failed = |error: io::Error| {
            PackageError::new(
                format!("{} could not be written: {error}", place.display()),
                "check the permissions of the servo home",
            )
        };
        files::private_dir_all(&places.versions(name)).map_err(failed)?;
        files::private_dir_all(&places.data(name)).map_err(failed)?;
        let mut lock = None;
        if place.exists() {
            let there = files::fingerprint(&place, Some(&installed.brought));
            if there.is_ok_and(|there| there.sha256 == installed.digest) {
                // A session still has this version from before, or only the list changed.
                let packages = |root: &Path| root.join("node_modules");
                if packages(&copy).is_dir() && !packages(&place).exists() {
                    fs::rename(packages(&copy), packages(&place)).map_err(failed)?;
                }
                return Ok(());
            }
            let file = places.use_lock(name, &installed.digest).map_err(failed)?;
            let unused = Flock::lock(file, FlockArg::LockExclusiveNonblock);
            lock = Some(unused.map_err(|_| {
                PackageError::new(
                    format!("a session still uses the changed files of {name}"),
                    "end the sessions that use it, and try again",
                )
            })?);
            fs::remove_dir_all(&place).map_err(failed)?;
        }
        let moved = fs::rename(&copy, &place).map_err(failed);
        drop(lock);
        moved
    }
}

fn free(name: &str, packages: &[Installed]) -> Result<(), PackageError> {
    match packages.iter().any(|package| package.name == name) {
        true => Err(PackageError::new(
            format!("an Agent Plugin called {name} is already installed"),
            format!("remove it first with servo plugin rm {name}"),
        )),
        false => Ok(()),
    }
}

/// Remove the copies of the package `name` that the record does not have and no process uses,
/// and what installs that were cut off have left.
fn sweep(places: &Places, name: &str, packages: &[Installed]) {
    Scratch::sweep(places);
    let Ok(copies) = fs::read_dir(places.versions(name)) else {
        return;
    };
    for copy in copies.filter_map(Result::ok) {
        let digest = Sha256Hex::new(copy.file_name().to_string_lossy());
        let recorded = packages
            .iter()
            .any(|package| package.name == name && package.digest == digest);
        if recorded {
            continue;
        }
        let Ok(file) = places.use_lock(name, &digest) else {
            continue;
        };
        // Held shared by every process whose sessions run from the copy.
        if let Ok(_unused) = Flock::lock(file, FlockArg::LockExclusiveNonblock) {
            let _ = fs::remove_dir_all(copy.path());
        }
    }
    // Only an empty one goes.
    let _ = fs::remove_dir(places.versions(name));
}

/// [`sweep`] on its own, for after a change of the record.
pub(super) fn sweep_old(places: &Places, name: &str) {
    // What stays now goes the next time.
    let _ = record::change(places, |packages| {
        sweep(places, name, packages);
        Ok(())
    });
}

/// What the programs of the package `name` have written, when that is anything.
#[must_use]
pub fn data_folder(home: &Path, name: &str) -> Option<PathBuf> {
    let folder = Places::new(home).data(name);
    let mut entries = fs::read_dir(&folder).ok()?;
    entries.next().is_some().then_some(folder)
}

/// Take the package `name` out of the servo home `home`, with what its programs have written
/// when `data` says so.
///
/// A copy that a session still runs from stays until something else is installed or removed
/// under that name.
///
/// # Errors
///
/// There is no such package, or the servo home cannot be written.
pub fn remove(home: &Path, name: &str, data: bool) -> Result<Installed, PackageError> {
    let places = Places::new(home);
    record::change(&places, |packages| {
        let at = packages.iter().position(|package| package.name == name);
        let at = at.ok_or_else(|| {
            PackageError::new(
                format!("no Agent Plugin called {name} is installed"),
                "list them with servo plugin ls",
            )
        })?;
        let removed = packages.remove(at);
        let folder = places.data(name);
        // An empty one says nothing, so it goes in any case.
        let gone = match data {
            true => fs::remove_dir_all(&folder),
            false => fs::remove_dir(&folder),
        };
        match gone {
            Err(error) if data && error.kind() != io::ErrorKind::NotFound => {
                return Err(PackageError::new(
                    format!("{} could not be removed: {error}", folder.display()),
                    "check its permissions",
                ));
            }
            _ => {}
        }
        sweep(&places, name, packages);
        Ok(removed)
    })
}

#[cfg(test)]
mod tests;
