//! The private copies of the program that hosts run from.
//!
//! A host goes on while Servo is updated, and its commands are links to the program, so it
//! runs from a copy that no update touches. Each copy is in a folder of its own, and the
//! lock on that folder says whether a process uses it. A folder is filled and locked under
//! another name first, and emptied under another name last, so that nobody finds one that is
//! half made or half removed.

use std::ffi::OsStr;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::{Component, Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use nix::fcntl::{Flock, FlockArg, OFlag};

use super::{lock_at, temp_beside, temp_target};
use crate::hash::sha256_hex;
use crate::store::{create_new_dir_private, ensure_private_dir};

/// The copies, below Servo's home.
const PROGRAMS_DIR: &str = "programs";

/// The hex digits that tell two builds of one version apart.
const KEY_CHARS: usize = 16;

/// How long a program has to be left alone to count as whole. An update that writes it in
/// place is between two writes at most looks, and nothing else tells that there is more to
/// come. The longest that `cp` was seen to stop on a busy machine is 55 ms.
const QUIET: Duration = Duration::from_millis(200);

/// How long a program that goes on changing is waited for.
const PATIENCE: Duration = Duration::from_secs(2);

/// How often a damaged copy that cannot be removed is looked at again.
const MOST_LOOKS: u32 = 10;

/// How long after the last look. Others that start hold it only for as long as a look takes.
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
    /// It is in place, and held.
    Whole(Flock<File>),
    /// The program changed in the middle.
    Changed,
    /// Another process made the same copy first, or took this one for a leftover before it
    /// was locked.
    Beaten,
}

impl ProgramCopies {
    #[must_use]
    pub fn new(servo_home: &Path) -> Self {
        Self {
            dir: servo_home.join(PROGRAMS_DIR),
        }
    }

    /// The copy of `program`, which is Servo `version`, made when there is none yet.
    ///
    /// A program that is itself a copy, or a link to one, gives that copy, whatever its
    /// version: this is also how a process that runs from a copy holds its own.
    ///
    /// A program that changed a moment ago may be one that an update is still writing. So
    /// when there is no copy of it yet, this waits until it has not changed for 200 ms, and
    /// gives up after about 2 seconds.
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
        ensure_private_dir(&self.dir).map_err(|error| ProgramError::io(&self.dir, error))?;
        let deadline = Instant::now() + PATIENCE;
        let mut looks = 0;
        loop {
            // Resolved each time, since an update can also change where a link leads.
            let source = fs::canonicalize(program).map_err(failed)?;
            if let Some((folder, path)) = self.own(&source) {
                if let Some(lock) = hold(&folder)? {
                    return Ok(ProgramCopy { path, _lock: lock });
                }
                // It was removed a moment ago, as nobody held it yet.
                continue;
            }
            let identity = Identity::of(&source).map_err(failed)?;
            let name = source.file_name().unwrap_or_default();
            let folder = self.dir.join(format!("{version}-{}", identity.key(name)));
            let path = folder.join(name);
            if let Some(lock) = hold(&folder)? {
                let is_whole = fs::symlink_metadata(&path)
                    .is_ok_and(|there| there.is_file() && there.size() == identity.size);
                if is_whole {
                    return Ok(ProgramCopy { path, _lock: lock });
                }
                // Somebody took the program out of its folder, or a power cut left it short.
                drop(lock);
                if !discard(&folder)? {
                    // Another process that starts looks at it as well, or has just removed it.
                    if looks == MOST_LOOKS {
                        let used = "this copy is incomplete, and another process uses it";
                        return Err(ProgramError::io(&path, io::Error::other(used)));
                    }
                    looks += 1;
                    thread::sleep(NEXT_LOOK);
                    continue;
                }
            }
            let wait = identity.wait(now());
            if wait.is_zero() {
                match make(&source, identity, &folder, &mut copy)? {
                    Made::Whole(lock) => return Ok(ProgramCopy { path, _lock: lock }),
                    Made::Beaten => continue,
                    Made::Changed => {}
                }
            }
            if Instant::now() >= deadline {
                return Err(ProgramError::Changing(program.to_path_buf()));
            }
            thread::sleep(wait);
        }
    }

    /// Remove every copy that no process holds, and what was left of one that was never
    /// finished. One that cannot be removed does not keep the others.
    pub fn remove_unused(&self) -> Result<(), ProgramError> {
        let failed = |error| ProgramError::io(&self.dir, error);
        match fs::symlink_metadata(&self.dir) {
            Ok(there) if there.is_dir() => {}
            // What a link leads to was not made here.
            Ok(_) => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(failed(error)),
        }
        let mut result = Ok(());
        for entry in fs::read_dir(&self.dir).map_err(failed)? {
            let entry = entry.map_err(failed)?;
            let is_ours = entry
                .file_name()
                .to_str()
                .is_some_and(|name| is_copy_name(temp_target(name).unwrap_or(name)));
            if is_ours
                && entry.file_type().is_ok_and(|kind| kind.is_dir())
                && let Err(error) = discard(&entry.path())
            {
                result = Err(error);
            }
        }
        result
    }

    /// The folder and the program of the copy that `source` is, if it is one of these.
    fn own(&self, source: &Path) -> Option<(PathBuf, PathBuf)> {
        let dir = fs::canonicalize(&self.dir).ok()?;
        let mut parts = source.strip_prefix(dir).ok()?.components();
        let (Some(Component::Normal(folder)), Some(Component::Normal(name)), None) =
            (parts.next(), parts.next(), parts.next())
        else {
            return None;
        };
        is_copy_name(folder.to_str()?).then(|| {
            let folder = self.dir.join(folder);
            let path = folder.join(name);
            (folder, path)
        })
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

/// Copy `source` to the folder `folder`, which appears whole and held or not at all.
fn make(
    source: &Path,
    identity: Identity,
    folder: &Path,
    copy: &mut impl FnMut(&Path, &Path) -> io::Result<()>,
) -> Result<Made, ProgramError> {
    let temp = temp_beside(folder);
    match create_new_dir_private(&temp) {
        Ok(()) => {}
        // One that a process with the same number left when it crashed.
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => return Ok(Made::Beaten),
        Err(error) => return Err(ProgramError::io(&temp, error)),
    }
    let Some(lock) = hold(&temp)? else {
        return Ok(Made::Beaten);
    };
    let missed = match fill(source, identity, &temp, copy) {
        Ok(true) => match fs::rename(&temp, folder) {
            Ok(()) => return Ok(Made::Whole(lock)),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::DirectoryNotEmpty | io::ErrorKind::AlreadyExists
                ) =>
            {
                Ok(Made::Beaten)
            }
            Err(error) => Err(error),
        },
        Ok(false) => Ok(Made::Changed),
        Err(error) => Err(error),
    };
    let _ = fs::remove_dir_all(&temp);
    // Only now, or a process that clears leftovers would be removing it as well.
    drop(lock);
    missed.map_err(|error| ProgramError::io(folder, error))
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
    if Identity::of(source).ok() != Some(identity) {
        return Ok(false);
    }
    // Before the folder gets its name, or a power cut could leave an empty program under
    // it. Not `File::sync_all`, which on macOS also empties the drive's own cache: that
    // takes several times as long as the copy, and a clone shares what is on the drive.
    nix::unistd::fsync(File::open(&target)?)?;
    Ok(true)
}

/// Hold the folder at `path`, so that nobody removes it, or `None` when there is none.
fn hold(path: &Path) -> Result<Option<Flock<File>>, ProgramError> {
    // Waited for, since a process that has it to itself is just removing it.
    open_folder(path)
        .and_then(|folder| match folder {
            Some(folder) => lock_at(folder, path, FlockArg::LockShared),
            None => Ok(None),
        })
        .map_err(|error| ProgramError::io(path, error))
}

/// Remove the folder at `path` and say so, unless a process holds it.
fn discard(path: &Path) -> Result<bool, ProgramError> {
    let discard = || {
        let Some(folder) = open_folder(path)? else {
            return Ok(false);
        };
        let Some(_lock) = lock_at(folder, path, FlockArg::LockExclusiveNonblock)? else {
            return Ok(false);
        };
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if temp_target(&name).is_some() {
            fs::remove_dir_all(path)?;
        } else {
            // This process can end in the middle, and half a copy must not have its name.
            let temp = temp_beside(path);
            fs::rename(path, &temp)?;
            fs::remove_dir_all(&temp)?;
        }
        Ok(true)
    };
    discard().map_err(|error| ProgramError::io(path, error))
}

/// The folder at `path`, or `None` when nothing is there. Anything else is an error, a link
/// to a folder as well.
fn open_folder(path: &Path) -> io::Result<Option<File>> {
    let opened = OpenOptions::new()
        .read(true)
        .custom_flags((OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW).bits())
        .open(path);
    match opened {
        Ok(folder) => Ok(Some(folder)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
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
