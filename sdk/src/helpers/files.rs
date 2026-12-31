//! Private files: written whole or not at all, read without a guess, and locked for a time.

use std::ffi::OsString;
use std::fs::{self, DirBuilder, File, OpenOptions, Permissions};
use std::io::{self, ErrorKind, Read as _, Write as _};
use std::ops::{Deref, DerefMut};
use std::os::unix::fs::{
    DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _,
};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use nix::errno::Errno;
use nix::fcntl::{Flock, FlockArg, OFlag, open, openat};
use nix::sys::stat::Mode;
use serde::de::DeserializeOwned;

/// How long a wait for a lock sleeps before it looks again.
const LOCK_POLL: Duration = Duration::from_millis(1);

static SERIAL: AtomicU64 = AtomicU64::new(0);

/// How far a file is on its way to the drive when [`Replace::write`] comes back.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum Sync {
    /// The file and its name outlast a power cut.
    #[default]
    Full,
    /// They do once the next full sync of any file is done, such as that of a session's log.
    /// A full sync also empties the drive's own cache, which takes several milliseconds on
    /// macOS.
    BeforeLog,
    /// A cut can lose the change. For what can be made again.
    Not,
}

/// Replace the file at `path` with `bytes`, for the owner's eyes only and synced: see
/// [`Replace`].
///
/// # Errors
///
/// The folder is missing, or the file cannot be written. The old file is as it was.
pub fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    Replace::new(path).write(bytes)
}

/// How to put a whole file in the place of another.
///
/// The bytes go to a new file beside it, with a name nobody else uses, which is then renamed.
/// So nobody ever reads half of it, two writers do not meet, and a link at `path` is replaced
/// and not followed.
#[derive(Clone, Debug)]
#[must_use = "nothing is written before `write`"]
pub struct Replace<'a> {
    path: &'a Path,
    sync: Sync,
    keeps_mode: bool,
}

impl<'a> Replace<'a> {
    /// A file that only the owner can read, synced in full.
    pub fn new(path: &'a Path) -> Self {
        Self {
            path,
            sync: Sync::Full,
            keeps_mode: false,
        }
    }

    pub fn synced(mut self, sync: Sync) -> Self {
        self.sync = sync;
        self
    }

    /// With the permissions of the file that is there, or those that a new file usually gets.
    /// For the owner's own files, such as one in their project.
    pub fn keeping_mode(mut self) -> Self {
        self.keeps_mode = true;
        self
    }

    /// # Errors
    ///
    /// As for [`replace`].
    pub fn write(self, bytes: &[u8]) -> io::Result<()> {
        let old = match self.keeps_mode {
            true => match fs::metadata(self.path) {
                Ok(old) => Some(old.permissions().mode() & 0o7777),
                Err(error) if error.kind() == ErrorKind::NotFound => None,
                Err(error) => return Err(error),
            },
            false => Some(0o600),
        };
        let (temp, file) = self.beside(old.map_or(0o666, |_| 0o600))?;
        let done = self.fill(file, bytes, old, &temp);
        if done.is_err() {
            let _ = fs::remove_file(&temp);
        }
        done?;
        let folder = match self.path.parent() {
            Some(folder) if !folder.as_os_str().is_empty() => folder,
            _ => Path::new("."),
        };
        match self.sync {
            Sync::Full => File::open(folder)?.sync_all(),
            Sync::BeforeLog => Ok(nix::unistd::fsync(File::open(folder)?)?),
            Sync::Not => Ok(()),
        }
    }

    fn fill(&self, mut file: File, bytes: &[u8], mode: Option<u32>, temp: &Path) -> io::Result<()> {
        file.write_all(bytes)?;
        if let Some(mode) = mode
            && mode != 0o600
        {
            file.set_permissions(Permissions::from_mode(mode))?;
        }
        match self.sync {
            Sync::Full => file.sync_all()?,
            Sync::BeforeLog => nix::unistd::fsync(&file)?,
            Sync::Not => {}
        }
        drop(file);
        fs::rename(temp, self.path)
    }

    /// A new file beside the one to replace.
    fn beside(&self, mode: u32) -> io::Result<(PathBuf, File)> {
        let name = self.path.file_name().ok_or(ErrorKind::InvalidInput)?;
        for _ in 0..64 {
            let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
            let mut beside = OsString::from(".");
            beside.push(name);
            beside.push(format!(".{}.{serial}.tmp", std::process::id()));
            let temp = self.path.with_file_name(beside);
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            match open_as(&temp, &mut options, mode) {
                Ok(file) => return Ok((temp, file)),
                // Left by an earlier process with this number.
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::new(
            ErrorKind::AlreadyExists,
            format!("no free temporary name beside {}", self.path.display()),
        ))
    }
}

/// Open the file at `path` itself, never what a link there leads to. One that is made is for
/// the owner alone, and a pipe is not waited on.
///
/// # Errors
///
/// Those of `options`, and a link at `path`.
pub fn open_private(path: &Path, options: &mut OpenOptions) -> io::Result<File> {
    open_as(path, options, 0o600)
}

fn open_as(path: &Path, options: &mut OpenOptions, mode: u32) -> io::Result<File> {
    let flags = OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK;
    options.mode(mode).custom_flags(flags.bits()).open(path)
}

/// Make a new file for the owner alone.
///
/// # Errors
///
/// There is something at `path`, a link included, or it cannot be made.
pub fn create_private(path: &Path) -> io::Result<File> {
    open_private(path, OpenOptions::new().write(true).create_new(true))
}

/// Make the folder `path`, and those above it that are missing, for the owner alone. One that
/// is there stays as it is.
///
/// # Errors
///
/// It cannot be made, or something else is there.
pub fn private_dir(path: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(path)
}

/// The bytes of the file at `path`, or `None` when there is no file. Every other reason for
/// not having them is an error, so that nobody takes "I cannot read it" for "it is empty" and
/// writes that back.
///
/// # Errors
///
/// It cannot be read, has more than `most` bytes, or is a link or anything but a file.
pub fn read(path: &Path, most: u64) -> io::Result<Option<Vec<u8>>> {
    let file = match open_private(path, OpenOptions::new().read(true)) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "it is not a regular file",
        ));
    }
    let mut bytes = Vec::new();
    file.take(most.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > most {
        return Err(io::Error::new(
            ErrorKind::FileTooLarge,
            format!("it has more than {most} bytes"),
        ));
    }
    Ok(Some(bytes))
}

/// [`read`], as text.
///
/// # Errors
///
/// As for [`read`], and [`ErrorKind::InvalidData`] for a file that is not UTF-8.
pub fn read_text(path: &Path, most: u64) -> io::Result<Option<String>> {
    let text = read(path, most)?.map(String::from_utf8).transpose();
    text.map_err(|error| io::Error::new(ErrorKind::InvalidData, error))
}

/// [`read`], as the value that its JSON stands for.
///
/// # Errors
///
/// As for [`read`], and [`ErrorKind::InvalidData`] for a file with anything else in it.
pub fn read_json<T: DeserializeOwned>(path: &Path, most: u64) -> io::Result<Option<T>> {
    let value = read(path, most)?.map(|bytes| serde_json::from_slice(&bytes));
    let value = value.transpose();
    value.map_err(|error| io::Error::new(ErrorKind::InvalidData, error))
}

/// Rename the file at `path` to a name beside it that nothing has yet, such as
/// `state.json.broken`, and give that name. For one that cannot be read, which nobody should
/// write over.
///
/// # Errors
///
/// It cannot be renamed, or there are a hundred of them already.
pub fn set_aside(path: &Path) -> io::Result<PathBuf> {
    let name = path.file_name().ok_or(ErrorKind::InvalidInput)?;
    let beside = |number: u32| {
        let mut beside = name.to_owned();
        if number > 0 {
            beside.push(format!(".{number}"));
        }
        beside.push(".broken");
        path.with_file_name(beside)
    };
    let free = (0..100)
        .map(beside)
        .find(|aside| aside.symlink_metadata().is_err())
        .ok_or(ErrorKind::AlreadyExists)?;
    fs::rename(path, &free)?;
    Ok(free)
}

/// A file that nobody else holds the lock on. It is let go when this is dropped, and by the
/// system when the process ends.
#[derive(Debug)]
pub struct FileLock(Flock<File>);

impl Deref for FileLock {
    type Target = File;

    fn deref(&self) -> &File {
        &self.0
    }
}

impl DerefMut for FileLock {
    fn deref_mut(&mut self) -> &mut File {
        &mut self.0
    }
}

/// Lock the file at `path`, which is made when it is missing: see [`lock_file`].
///
/// # Errors
///
/// As for [`lock_file`], or it cannot be opened.
pub fn lock(path: &Path, limit: Duration) -> io::Result<FileLock> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    lock_file(open_private(path, &mut options)?, limit)
}

/// Lock `file` for this caller alone. This blocks the thread for up to `limit`: async code
/// calls it from a blocking task.
///
/// Whoever holds it can be stopped, or hold it on purpose. The lock is never broken, because
/// taking it from a process that lives would let two write at once.
///
/// # Errors
///
/// [`ErrorKind::TimedOut`] when somebody held it for longer than `limit`.
pub fn lock_file(mut file: File, limit: Duration) -> io::Result<FileLock> {
    let deadline = Instant::now() + limit;
    loop {
        match Flock::lock(file, FlockArg::LockExclusiveNonblock) {
            Ok(lock) => return Ok(FileLock(lock)),
            Err((returned, Errno::EWOULDBLOCK | Errno::EINTR)) => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(io::Error::new(
                        ErrorKind::TimedOut,
                        "another process does not let go of it",
                    ));
                }
                file = returned;
                std::thread::sleep(LOCK_POLL.min(remaining));
            }
            Err((_, error)) => return Err(error.into()),
        }
    }
}

/// Which file or folder something is, whatever its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct FileId {
    pub device: u64,
    pub inode: u64,
}

impl FileId {
    #[must_use]
    pub fn of(metadata: &fs::Metadata) -> Self {
        Self {
            device: metadata.dev(),
            inode: metadata.ino(),
        }
    }
}

/// Open what is at `canonical`, a whole path that had no link in it a moment ago, to read.
///
/// Each part is opened through the one before it, so a link that was put there since is
/// refused where it stands, whatever is renamed meanwhile. A folder on the way may be one that
/// can be passed through and not listed. A pipe is not waited on. `look` is given every folder
/// on the way and then what was opened, and its error ends the walk.
///
/// # Errors
///
/// The path is not whole or has a link in it, a part of it cannot be opened, or `look` says no.
pub fn open_pinned(
    canonical: &Path,
    mut look: impl FnMut(FileId) -> io::Result<()>,
) -> io::Result<File> {
    let mut names = canonical.components();
    if names.next() != Some(Component::RootDir) {
        return Err(io::Error::from(ErrorKind::InvalidInput));
    }
    let below: PathBuf = names.collect();
    let root = File::from(open("/", passing(), Mode::empty())?);
    if below.as_os_str().is_empty() {
        return File::open("/");
    }
    walk(root, &below, &mut look)
}

/// How a folder is opened to go through it. Not every one that may be passed may be listed.
pub(crate) fn passing() -> OFlag {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let pass = OFlag::O_PATH;
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let pass = OFlag::O_RDONLY;
    pass | OFlag::O_DIRECTORY | OFlag::O_CLOEXEC
}

/// Open `below` in the folder `held`, one name at a time and none of them a link.
pub(crate) fn walk(
    mut held: File,
    below: &Path,
    look: &mut dyn FnMut(FileId) -> io::Result<()>,
) -> io::Result<File> {
    look(FileId::of(&held.metadata()?))?;
    let mut names = below.components().peekable();
    while let Some(name) = names.next() {
        let Component::Normal(name) = name else {
            return Err(io::Error::from(ErrorKind::InvalidInput));
        };
        let last = names.peek().is_none();
        let flags = match last {
            true => OFlag::O_RDONLY | OFlag::O_NONBLOCK | OFlag::O_NOCTTY | OFlag::O_CLOEXEC,
            false => passing(),
        };
        held = File::from(openat(
            &held,
            name,
            flags | OFlag::O_NOFOLLOW,
            Mode::empty(),
        )?);
        look(FileId::of(&held.metadata()?))?;
        if last {
            return Ok(held);
        }
    }
    Err(io::Error::from(ErrorKind::InvalidInput))
}

#[cfg(test)]
mod tests;
