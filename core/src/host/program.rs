//! The private copies of the program that hosts run from.
//!
//! A host goes on while Servo is updated, and its commands are links to the program, so it
//! runs from a copy that no update touches. Each copy is in a folder of its own, which is
//! filled under another name first, and emptied under another name last, so that nobody
//! finds one that is half made or half removed.
//!
//! What says that a process uses a copy is the lock on a file that stands for it, in the
//! runtime folder. It is not on the copy itself: a sandboxed command can read that, as its
//! own commands are links to it, and what can be read can be locked, for as long as the
//! command likes. That one lock also covers whatever has a temporary name of the copy:
//!
//! - Whoever uses a copy or makes it holds the lock with others. Of two that make the same
//!   one, the first to give its folder the name has made it.
//! - Whoever removes it holds the lock alone, so nobody uses it, and what has a temporary
//!   name was left by a process that crashed.
//! - The lock's file is removed last, and by the one that holds it alone. A process that
//!   opened it before finds that it is no longer the one at its path, and opens it again.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fmt;
use std::fs::{self, DirEntry, File, OpenOptions};
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Component, Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use nix::fcntl::{Flock, FlockArg};
use servo_agent_plugin_sdk::RUN_DIR;

use super::{lock_at, temp_beside, temp_target};
use crate::durable;
use crate::hash::sha256_hex;
use crate::store::{create_new_dir_private, ensure_private_dir};

/// The copies, below Servo's home, and their locks, below its runtime folder.
const PROGRAMS_DIR: &str = "programs";

/// What follows the name of a copy in the name of its lock.
const LOCK_SUFFIX: &str = ".lock";

/// The hex digits that tell two builds of one version apart.
const KEY_CHARS: usize = 16;

/// How long a program has to be left alone to count as whole. An update that writes it in
/// place is between two writes at most looks, and nothing else tells that there is more to
/// come. The longest that `cp` was seen to stop on a busy machine is 55 ms.
const QUIET: Duration = Duration::from_millis(200);

/// How long a program that goes on changing is waited for, and a lock that another process
/// holds alone. That one is removing a single file, so it is done long before, or stuck.
const PATIENCE: Duration = Duration::from_secs(2);

/// How often a damaged copy that cannot be removed is looked at again.
const MOST_LOOKS: u32 = 10;

/// The mode of a copy, which nothing writes to once it is made. Its size alone says that it
/// is whole, so a change by mistake would go unseen.
const COPY_MODE: u32 = 0o500;

/// How long after the last look, at that or at a lock. Others that start hold it only for as
/// long as a look takes.
const NEXT_LOOK: Duration = Duration::from_millis(10);

/// Why there is no copy to run, or why one is still there.
#[derive(Debug)]
pub enum ProgramError {
    /// The version cannot be part of a folder's name.
    InvalidVersion(String),
    /// The program went on changing for as long as it was waited for.
    Changing(PathBuf),
    /// A read, write, or lock failed.
    Io { path: PathBuf, source: io::Error },
}

impl ProgramError {
    fn io(path: &Path, source: io::Error) -> Self {
        Self::Io {
            path: path.to_path_buf(),
            source,
        }
    }
}

impl fmt::Display for ProgramError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidVersion(version) => write!(f, "{version:?} is not a version"),
            Self::Changing(path) => write!(
                f,
                "{} is being replaced; try again when that is done",
                path.display()
            ),
            Self::Io { path, source } => write!(f, "{}: {source}", path.display()),
        }
    }
}

impl std::error::Error for ProgramError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// The copies of the program under one Servo home.
#[derive(Clone, Debug)]
pub struct ProgramCopies {
    dir: PathBuf,
    locks: PathBuf,
}

/// A copy of the program that this process uses, and that stays for as long as this lives.
///
/// Every process that runs from a copy, or has links to one, keeps its own. One that starts
/// another from a copy keeps this until the other has taken its own.
#[derive(Debug)]
pub struct ProgramCopy {
    path: PathBuf,
    _lock: Flock<File>,
}

impl ProgramCopy {
    /// The program to run.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// How an attempt to make a copy ended.
enum Made {
    /// It is in place.
    Whole,
    /// The program changed in the middle.
    Changed,
    /// Another process made the same copy first.
    Beaten,
}

impl ProgramCopies {
    #[must_use]
    pub fn new(servo_home: &Path) -> Self {
        Self {
            dir: servo_home.join(PROGRAMS_DIR),
            locks: servo_home.join(RUN_DIR).join(PROGRAMS_DIR),
        }
    }

    /// The copy of `program`, which is Servo `version`, made when there is none yet.
    ///
    /// A program that is itself a copy, or a link to one, gives that copy, whatever its
    /// version: this is also how a process that runs from a copy holds its own.
    ///
    /// A program that changed a moment ago may be one that an update is still writing. So
    /// when there is no copy of it yet, this waits until it has not changed for 200 ms, and
    /// gives up after about 2 seconds. It waits as long for a process that is just removing
    /// the copy.
    ///
    /// An update in whose middle the program's time stamps stand still for more than 200 ms,
    /// as in a download straight to the program, is not told from one that is done: this then
    /// gives a copy of what was written so far. The first call after the update went on makes
    /// another copy.
    pub fn prepare(&self, program: &Path, version: &str) -> Result<ProgramCopy, ProgramError> {
        let copy = |from: &Path, to: &Path| fs::copy(from, to).map(drop);
        self.prepare_by(program, version, copy, SystemTime::now)
    }

    /// [`ProgramCopies::prepare`], with what copies one file to another and what says the
    /// time.
    fn prepare_by(
        &self,
        program: &Path,
        version: &str,
        mut copy: impl FnMut(&Path, &Path) -> io::Result<()>,
        mut now: impl FnMut() -> SystemTime,
    ) -> Result<ProgramCopy, ProgramError> {
        if !is_version(version) {
            return Err(ProgramError::InvalidVersion(version.to_owned()));
        }
        let failed = |error| ProgramError::io(program, error);
        for dir in [&self.dir, &self.locks] {
            ensure_private_dir(dir).map_err(|error| ProgramError::io(dir, error))?;
        }
        let deadline = Instant::now() + PATIENCE;
        let mut looks = 0;
        loop {
            // Resolved each time, since an update can also change where a link leads.
            let source = fs::canonicalize(program).map_err(failed)?;
            if let Some((name, path)) = self.own(&source) {
                let lock = self.hold(&name)?;
                if path.try_exists().map_err(failed)? {
                    return Ok(ProgramCopy { path, _lock: lock });
                }
                // It was removed a moment ago, as nobody held it yet.
                continue;
            }
            let identity = Identity::of(&source).map_err(failed)?;
            let program_name = source.file_name().unwrap_or_default();
            let name = format!("{version}-{}", identity.key(program_name));
            let folder = self.dir.join(&name);
            let path = folder.join(program_name);
            let lock = self.hold(&name)?;
            if is_folder(&folder).map_err(|error| ProgramError::io(&folder, error))? {
                let is_whole = fs::symlink_metadata(&path)
                    .is_ok_and(|there| there.is_file() && there.size() == identity.size);
                if is_whole {
                    return Ok(ProgramCopy { path, _lock: lock });
                }
                // Somebody took the program out of its folder, or a power cut left it short.
                drop(lock);
                if !self.discard(&name, &[])? {
                    // Another process that starts looks at it as well, or has just removed it.
                    if looks == MOST_LOOKS {
                        let used = "this copy is incomplete, and another process uses it; end \
                                    that process and try again";
                        return Err(ProgramError::io(&path, io::Error::other(used)));
                    }
                    looks += 1;
                    thread::sleep(NEXT_LOOK);
                }
                continue;
            }
            let wait = identity.wait(now());
            if wait.is_zero() {
                let made = make(&source, identity, &folder, &mut copy);
                match made.map_err(|error| ProgramError::io(&folder, error))? {
                    Made::Whole => return Ok(ProgramCopy { path, _lock: lock }),
                    Made::Beaten => continue,
                    Made::Changed => {}
                }
            }
            drop(lock);
            if Instant::now() >= deadline {
                return Err(ProgramError::Changing(program.to_path_buf()));
            }
            thread::sleep(wait);
        }
    }

    /// Remove every copy that no process holds, and what was left of one that was never
    /// finished. One that cannot be removed does not keep the others.
    ///
    /// What a crash left beside a copy that is in use goes with that copy.
    pub fn remove_unused(&self) -> Result<(), ProgramError> {
        // What a link leads to was not made here.
        if fs::symlink_metadata(&self.dir).is_ok_and(|there| !there.is_dir()) {
            return Ok(());
        }
        // The name of every copy, and what has a temporary name of it.
        let mut found: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
        for entry in entries(&self.dir)? {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let target = temp_target(name);
            let copy = target.unwrap_or(name);
            if is_copy_name(copy) && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                let leftovers = found.entry(copy.to_owned()).or_default();
                leftovers.extend(target.map(|_| entry.path()));
            }
        }
        // A process that ends between two steps can leave a lock and nothing else.
        for entry in entries(&self.locks)? {
            let name = entry.file_name();
            let copy = name
                .to_str()
                .and_then(|name| name.strip_suffix(LOCK_SUFFIX));
            if let Some(copy) = copy.filter(|copy| is_copy_name(copy)) {
                found.entry(copy.to_owned()).or_default();
            }
        }
        if !found.is_empty() {
            let failed = |error| ProgramError::io(&self.locks, error);
            ensure_private_dir(&self.locks).map_err(failed)?;
        }
        let mut result = Ok(());
        for (name, leftovers) in found {
            if let Err(error) = self.discard(&name, &leftovers) {
                result = Err(error);
            }
        }
        result
    }

    /// The name and the program of the copy that `source` is, if it is one of these.
    fn own(&self, source: &Path) -> Option<(String, PathBuf)> {
        let dir = fs::canonicalize(&self.dir).ok()?;
        let mut parts = source.strip_prefix(dir).ok()?.components();
        let (Some(Component::Normal(folder)), Some(Component::Normal(program)), None) =
            (parts.next(), parts.next(), parts.next())
        else {
            return None;
        };
        let name = folder.to_str().filter(|name| is_copy_name(name))?;
        Some((name.to_owned(), self.dir.join(name).join(program)))
    }

    /// Keep the copy `name` from being removed, and what is on its way to being it, whether
    /// or not there is one.
    ///
    /// A process that is just removing it is waited for, but not for longer than
    /// [`PATIENCE`]: it can be stopped in the middle, and that must not stop every start.
    fn hold(&self, name: &str) -> Result<Flock<File>, ProgramError> {
        let path = self.lock_path(name);
        let deadline = Instant::now() + PATIENCE;
        loop {
            if let Some(lock) = lock(&path, FlockArg::LockSharedNonblock)? {
                return Ok(lock);
            }
            if Instant::now() >= deadline {
                let held = "another process does not let go of this lock; end that process and \
                            try again";
                return Err(ProgramError::io(&path, io::Error::other(held)));
            }
            thread::sleep(NEXT_LOOK);
        }
    }

    /// Remove the copy `name`, and `leftovers`, which have temporary names of it, and say
    /// so, unless a process holds them.
    fn discard(&self, name: &str, leftovers: &[PathBuf]) -> Result<bool, ProgramError> {
        let path = self.lock_path(name);
        let Some(_lock) = lock(&path, FlockArg::LockExclusiveNonblock)? else {
            return Ok(false);
        };
        let folder = self.dir.join(name);
        let failed = |error| ProgramError::io(&folder, error);
        if is_folder(&folder).unwrap_or(false) {
            // This process can end in the middle, and half a copy must not have its name.
            let aside = at_new_temp(&folder, |temp| fs::rename(&folder, temp));
            remove_folder(&aside.map_err(failed)?)?;
        }
        for leftover in leftovers {
            remove_folder(leftover)?;
        }
        // Last, as from now on another process can lock the next file of this name.
        fs::remove_file(&path).map_err(|error| ProgramError::io(&path, error))?;
        Ok(true)
    }

    /// The file whose lock says whether the copy `name` is in use.
    fn lock_path(&self, name: &str) -> PathBuf {
        self.locks.join(format!("{name}{LOCK_SUFFIX}"))
    }
}

/// What tells a program from the one that takes its place, by a rename or in place.
///
/// Its content would, but reading 33 MB at every start takes longer than the rest of the
/// start. The time of the last change of any kind is here because a program can be
/// overwritten with one as long and as old, and nothing can set that time back.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Identity {
    device: u64,
    inode: u64,
    size: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl Identity {
    fn of(program: &Path) -> io::Result<Self> {
        let there = fs::metadata(program)?;
        Ok(Self {
            device: there.dev(),
            inode: there.ino(),
            size: there.size(),
            modified: (there.mtime(), there.mtime_nsec()),
            changed: (there.ctime(), there.ctime_nsec()),
        })
    }

    /// How much longer than until `now` the program has to be left alone to count as whole.
    ///
    /// A change that is still to come is none to wait for: the clock was set back, and Servo
    /// has to start all the same.
    fn wait(&self, now: SystemTime) -> Duration {
        let left = |(seconds, nanos): (i64, i64)| {
            let since_epoch = Duration::new(seconds.try_into().ok()?, nanos.try_into().ok()?);
            let changed = UNIX_EPOCH.checked_add(since_epoch)?;
            QUIET.checked_sub(now.duration_since(changed).ok()?)
        };
        // Any change sets the second, but not every file system has it.
        left(self.modified)
            .max(left(self.changed))
            .unwrap_or_default()
    }

    /// What the folder of this program's copy is named after, besides its version. The
    /// program's `name` is in it, because one file can have two.
    fn key(&self, name: &OsStr) -> String {
        let Self {
            device,
            inode,
            size,
            modified,
            changed,
        } = self;
        let mut told = format!("{device} {inode} {size} {modified:?} {changed:?} ").into_bytes();
        told.extend_from_slice(name.as_bytes());
        sha256_hex(&told).as_str()[..KEY_CHARS].to_owned()
    }
}

/// Copy `source` to the folder `folder`, which appears whole or not at all. To be called
/// while the copy is held, or the temporary folder would be taken for a leftover.
fn make(
    source: &Path,
    identity: Identity,
    folder: &Path,
    copy: &mut impl FnMut(&Path, &Path) -> io::Result<()>,
) -> io::Result<Made> {
    let temp = at_new_temp(folder, create_new_dir_private)?;
    let missed = match fill(source, identity, &temp, copy) {
        Ok(true) => match fs::rename(&temp, folder) {
            Ok(()) => return Ok(Made::Whole),
            Err(error) if is_taken(&error) => Ok(Made::Beaten),
            Err(error) => Err(error),
        },
        Ok(false) => Ok(Made::Changed),
        Err(error) => Err(error),
    };
    let _ = fs::remove_dir_all(&temp);
    missed
}

/// Do `place` with a temporary name beside `path` that is free, and give that name.
fn at_new_temp(path: &Path, place: impl Fn(&Path) -> io::Result<()>) -> io::Result<PathBuf> {
    loop {
        let temp = temp_beside(path);
        match place(&temp) {
            Ok(()) => return Ok(temp),
            // By what a process with the same number left when it crashed.
            Err(error) if is_taken(&error) => {}
            Err(error) => return Err(error),
        }
    }
}

/// Whether `error` says that there is something already where a folder was to go.
fn is_taken(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::DirectoryNotEmpty | io::ErrorKind::AlreadyExists
    )
}

/// Copy `source` into the folder `temp`, and say whether it is still the program that
/// `identity` is of: one that was overwritten in the middle gave half of each.
fn fill(
    source: &Path,
    identity: Identity,
    temp: &Path,
    copy: &mut impl FnMut(&Path, &Path) -> io::Result<()>,
) -> io::Result<bool> {
    let target = temp.join(source.file_name().unwrap_or_default());
    copy(source, &target)?;
    let target = File::open(&target)?;
    target.set_permissions(fs::Permissions::from_mode(COPY_MODE))?;
    if Identity::of(source).ok() != Some(identity) {
        return Ok(false);
    }
    // Before the folder gets its name, or a power cut could leave an empty program under
    // it. Not `File::sync_all`, which on macOS also empties the drive's own cache: that
    // takes several times as long as the copy, and a clone shares what is on the drive.
    nix::unistd::fsync(target)?;
    Ok(true)
}

/// The lock on the file at `path`, which is made when there is none, or `None` when it has to
/// be tried again.
fn lock(path: &Path, how: FlockArg) -> Result<Option<Flock<File>>, ProgramError> {
    let mut options = OpenOptions::new();
    options.write(true).create(true);
    durable::open_private(path, &mut options)
        .and_then(|file| lock_at(file, path, how))
        .map_err(|error| ProgramError::io(path, error))
}

/// Whether there is a folder at `path`. Anything else that is there is an error, a link to a
/// folder as well.
fn is_folder(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(there) if there.is_dir() => Ok(true),
        Ok(_) => Err(io::ErrorKind::NotADirectory.into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// Everything in the folder at `dir`, and nothing when there is none.
fn entries(dir: &Path) -> Result<Vec<DirEntry>, ProgramError> {
    match fs::read_dir(dir).and_then(Iterator::collect) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        listed => listed.map_err(|error| ProgramError::io(dir, error)),
    }
}

/// Remove the folder at `path`, which another process may have done already.
fn remove_folder(path: &Path) -> Result<(), ProgramError> {
    match fs::remove_dir_all(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(ProgramError::io(path, error)),
        _ => Ok(()),
    }
}

/// Whether `version` can start the name of a folder as it is.
fn is_version(version: &str) -> bool {
    version.starts_with(|first: char| first.is_ascii_alphanumeric())
        && version
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'+' | b'_'))
}

/// Whether a copy could have this name.
fn is_copy_name(name: &str) -> bool {
    name.rsplit_once('-').is_some_and(|(version, key)| {
        is_version(version)
            && key.len() == KEY_CHARS
            && key
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    })
}

#[cfg(test)]
mod tests;
