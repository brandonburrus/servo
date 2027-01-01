//! The file by which a host is found.
//!
//! What says that a host is running is the lock on its file, never what the file says:
//! the kernel frees the lock however the host ends. A file is therefore written and
//! locked under another name first, so that under its own name it is always whole and
//! held, and is replaced rather than changed.

use std::collections::BTreeSet;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use nix::errno::Errno;
use nix::fcntl::{Flock, FlockArg};
use servo_agent_plugin_sdk::{RUN_DIR, SessionId};

use super::record::{HOST_SCHEMA, HostRecord, HostState, LINE_CHARS, Undecoded, one_line};
use super::{lock_at, temp_beside, temp_target};
use crate::durable;
use crate::socket::{self, check_private_dir};
use crate::store::{ensure_private_dir, is_at};

/// The host files, below the runtime folder of Servo's home.
const HOSTS_DIR: &str = "hosts";

/// What follows the session in the name of its host file.
const SUFFIX: &str = ".json";

/// The most that is read of a host file, so a damaged one cannot fill the memory. What is
/// written is a small part of it.
const MAX_BYTES: u64 = 1024 * 1024;

/// Why a host file could not be written or read.
#[derive(Debug)]
pub enum HostError {
    /// The session's id cannot name a file.
    InvalidId(SessionId),
    /// A running host's file is in a newer format than this build reads.
    Newer { path: PathBuf, schema: u64 },
    /// A running host's file does not say what it should.
    Unreadable { path: PathBuf, reason: String },
    /// The record is another session's than the file.
    OtherSession { path: PathBuf, session: SessionId },
    /// A read, write, or lock failed.
    Io { path: PathBuf, source: io::Error },
}

impl HostError {
    fn io(path: &Path, source: io::Error) -> Self {
        Self::Io {
            path: path.to_path_buf(),
            source,
        }
    }
}

impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidId(id) => write!(f, "{:?} is not a session id", id.as_str()),
            Self::Newer { path, schema } => write!(
                f,
                "{} was written by a newer Servo, in format {schema}; this one reads up to \
                 format {HOST_SCHEMA}",
                path.display()
            ),
            Self::Unreadable { path, reason } => write!(f, "{}: {reason}", path.display()),
            // The session can be what a file says, and so what anyone wrote.
            Self::OtherSession { path, session } => write!(
                f,
                "{} and session {} do not belong together",
                path.display(),
                one_line(session.as_str(), LINE_CHARS)
            ),
            Self::Io { path, source } => write!(f, "{}: {source}", path.display()),
        }
    }
}

impl std::error::Error for HostError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// The files of every host under one Servo home.
#[derive(Clone, Debug)]
pub struct HostFiles {
    servo_home: PathBuf,
    dir: PathBuf,
}

/// What a look at every host file found.
#[derive(Debug, Default)]
pub struct HostList {
    /// The hosts that are running, by session.
    pub hosts: Vec<HostRecord>,
    /// The sessions whose host file could not be read, and why. A host may run for each.
    pub unreadable: Vec<(SessionId, HostError)>,
}

impl HostFiles {
    #[must_use]
    pub fn new(servo_home: &Path) -> Self {
        Self {
            servo_home: servo_home.to_path_buf(),
            dir: servo_home.join(RUN_DIR).join(HOSTS_DIR),
        }
    }

    /// Say that this process is the host of `record.session`, for as long as what this
    /// returns lives.
    ///
    /// The caller holds that session's lock, which is what keeps a session to one host. A
    /// file that is already there was left by one that is gone, and is replaced.
    pub fn publish(&self, record: &HostRecord) -> Result<HostFile, HostError> {
        let path = self.path(&record.session)?;
        // Before the file of the last host, which says where its sockets are, is replaced.
        self.clear_sockets();
        let lock = write(&path, record)?;
        // Only after the write has made sure that the folder is this home's own.
        self.clear_leftovers();
        Ok(HostFile {
            session: record.session.clone(),
            path,
            lock,
        })
    }

    /// The running host of `session`, or `None` when it has none.
    ///
    /// A host that is running and whose file cannot be read is an error, so that nobody
    /// takes it for none and starts a second one.
    pub fn find(&self, session: &SessionId) -> Result<Option<HostRecord>, HostError> {
        let path = self.path(session)?;
        if self.has_folder()? {
            look(&path, session)
        } else {
            Ok(None)
        }
    }

    /// Every running host, by session. One whose file cannot be read is listed as that, and
    /// does not keep the others from being found.
    pub fn list(&self) -> Result<HostList, HostError> {
        let mut list = HostList::default();
        for session in self.sessions()? {
            match self.find(&session) {
                Ok(host) => list.hosts.extend(host),
                Err(error) => list.unreadable.push((session, error)),
            }
        }
        list.hosts.sort_by(|a, b| a.session.cmp(&b.session));
        list.unreadable.sort_by(|(a, _), (b, _)| a.cmp(b));
        Ok(list)
    }

    /// The hosts that were at work when they were killed, with the time they last wrote. One
    /// that ends in order takes its file away, and the next host of its session replaces it.
    pub fn crashed(&self) -> Result<Vec<(HostRecord, SystemTime)>, HostError> {
        let mut crashed = Vec::new();
        for session in self.sessions()? {
            let path = self.path(&session)?;
            let at_work =
                |host: &HostRecord| matches!(host.state, HostState::Working | HostState::NeedsYou);
            if let Some(host) = left_behind(&path, &session).filter(at_work)
                && let Ok(written) = fs::symlink_metadata(&path).and_then(|meta| meta.modified())
            {
                crashed.push((host, written));
            }
        }
        Ok(crashed)
    }

    /// The sessions that have a file, whether or not their host still runs.
    fn sessions(&self) -> Result<Vec<SessionId>, HostError> {
        if !self.has_folder()? {
            return Ok(Vec::new());
        }
        let failed = |error| HostError::io(&self.dir, error);
        let mut sessions = Vec::new();
        for entry in fs::read_dir(&self.dir).map_err(failed)? {
            let name = entry.map_err(failed)?.file_name();
            let named = name.to_str().and_then(|name| name.strip_suffix(SUFFIX));
            sessions.extend(named.filter(|id| is_plain(id)).map(SessionId::from));
        }
        Ok(sessions)
    }

    /// Whether there is a folder to look into, which there is once a host has run. One that
    /// others can reach is an error: what is in it could be theirs.
    fn has_folder(&self) -> Result<bool, HostError> {
        match check_private_dir(&self.dir) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(HostError::io(&self.dir, error)),
        }
    }

    /// Remove the sockets of every host that was killed. One that ends by itself has removed
    /// its own.
    ///
    /// A host listens before it has a file, so a socket is taken away only when the file of
    /// a host that is gone names its process.
    fn clear_sockets(&self) {
        let Ok(sessions) = self.sessions() else {
            return;
        };
        let left = sessions.iter().filter_map(|session| {
            let path = self.path(session).ok()?;
            socket::owner(&left_behind(&path, session)?.socket).map(str::to_owned)
        });
        let mut gone: BTreeSet<String> = left.collect();
        if gone.is_empty() {
            return;
        }
        // Looked for after that: a host whose session got another id says so in the file of
        // that one before it lets go of the first.
        let Ok(running) = self.list() else {
            return;
        };
        for host in &running.hosts {
            if let Some(process) = socket::owner(&host.socket) {
                gone.remove(process);
            }
        }
        socket::remove_sockets_of(&gone, &self.servo_home);
    }

    /// Remove what a host that crashed while it wrote its file left behind.
    ///
    /// Nothing is lost when that fails: nobody reads these, and the next host tries again.
    fn clear_leftovers(&self) {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return;
        };
        for entry in entries.flatten() {
            if entry.file_name().to_str().and_then(temp_target).is_none() {
                continue;
            }
            let path = entry.path();
            let mut options = OpenOptions::new();
            options.read(true);
            // Kept until the file is gone: its writer may still be about to lock it. Shared,
            // which keeps that one out as well but no reader: the file can get its name, and
            // lose its host, just before this lock.
            if let Ok(file) = durable::open_private(&path, &mut options)
                && let Ok(Some(_lock)) = lock_at(file, &path, FlockArg::LockSharedNonblock)
            {
                let _ = fs::remove_file(&path);
            }
        }
    }

    /// Where the file of `session`'s host is.
    fn path(&self, session: &SessionId) -> Result<PathBuf, HostError> {
        if is_plain(session.as_str()) {
            Ok(self.dir.join(format!("{session}{SUFFIX}")))
        } else {
            Err(HostError::InvalidId(session.clone()))
        }
    }
}

/// The file of the host that this process is.
///
/// Dropping it frees the lock and leaves the file, as the end of the process does, and a
/// reader then takes the host for one that is not running. [`HostFile::remove`] also takes
/// the file away.
#[derive(Debug)]
pub struct HostFile {
    session: SessionId,
    path: PathBuf,
    lock: Flock<File>,
}

impl HostFile {
    /// Say something else. When it cannot be written, what was said before stays.
    ///
    /// The record has to be of the session the file was published for: a host whose session
    /// gets another id publishes that one and then removes this.
    pub fn update(&mut self, record: &HostRecord) -> Result<(), HostError> {
        if record.session != self.session {
            return Err(HostError::OtherSession {
                path: self.path.clone(),
                session: record.session.clone(),
            });
        }
        // The new file is held and in place before the old lock is let go of here, so no
        // moment is left in which the host looks dead.
        self.lock = write(&self.path, record)?;
        Ok(())
    }

    /// Take the file away: this host is not to be found anymore.
    ///
    /// To be called while the session's lock is still held. The next host may publish as
    /// soon as that is free, and this would take its file.
    pub fn remove(self) -> Result<(), HostError> {
        let removed = match is_at(&self.lock, &self.path) {
            Ok(Some(true)) => fs::remove_file(&self.path),
            Ok(_) => Ok(()),
            Err(error) => Err(error),
        };
        removed.map_err(|error| HostError::io(&self.path, error))
    }
}

/// Whether `id` can be the name of a file as it is, and one that is not hidden.
fn is_plain(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

/// Put a file that says `record` at `path`, already locked.
fn write(path: &Path, record: &HostRecord) -> Result<Flock<File>, HostError> {
    let failed = |error| HostError::io(path, error);
    let content = record.encode().map_err(|error| failed(error.into()))?;
    let folder = path.parent().unwrap_or(Path::new(""));
    ensure_private_dir(folder).map_err(|error| HostError::io(folder, error))?;
    let (temp, mut lock) = loop {
        let temp = temp_beside(path);
        match durable::open_new(&temp) {
            Ok(file) => {
                // A host that starts at this moment may take it for a leftover.
                let lock = lock_at(file, &temp, FlockArg::LockExclusiveNonblock);
                if let Some(lock) = lock.map_err(failed)? {
                    break (temp, lock);
                }
            }
            // One that a process with the same number left when it crashed.
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(failed(error)),
        }
    };
    // Not synced: no host lives through a power cut, so neither has its file to.
    let placed = lock
        .write_all(&content)
        .and_then(|()| fs::rename(&temp, path));
    if let Err(error) = placed {
        let _ = fs::remove_file(&temp);
        return Err(failed(error));
    }
    Ok(lock)
}

/// What the running host of `session` says in the file at `path`, if there is one.
fn look(path: &Path, session: &SessionId) -> Result<Option<HostRecord>, HostError> {
    let failed = |error| HostError::io(path, error);
    // Every further turn is one in which a host replaced or removed the file meanwhile.
    loop {
        let mut options = OpenOptions::new();
        options.read(true);
        let file = match durable::open_private(path, &mut options) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            // A host publishes a file and never a link, so this one is nobody's.
            Err(error) if error.raw_os_error() == Some(Errno::ELOOP as i32) => return Ok(None),
            Err(error) => return Err(failed(error)),
        };
        // Shared, so that readers do not take each other for the host.
        match Flock::lock(file, FlockArg::LockSharedNonblock) {
            // An update lets the lock on the old file go while the host lives, so only the
            // lock on the file that is still there says anything.
            Ok(free) => {
                if is_at(&free, path).map_err(failed)? == Some(true) {
                    return Ok(None);
                }
            }
            // A host that ends removes its file a moment before it lets the lock go.
            Err((file, Errno::EWOULDBLOCK)) => {
                if is_at(&file, path).map_err(failed)?.is_some() {
                    return read(&file, path, session).map(Some);
                }
            }
            Err((_, error)) => return Err(failed(error.into())),
        }
    }
}

/// What a host of `session` that is gone said in the file it left at `path`, if one did.
fn left_behind(path: &Path, session: &SessionId) -> Option<HostRecord> {
    let mut options = OpenOptions::new();
    options.read(true);
    let file = durable::open_private(path, &mut options).ok()?;
    // Shared, as in every look.
    let free = lock_at(file, path, FlockArg::LockSharedNonblock).ok()??;
    read(&free, path, session).ok()
}

/// What `file`, opened at `path`, says about the host of `session`.
fn read(file: &File, path: &Path, session: &SessionId) -> Result<HostRecord, HostError> {
    let mut content = Vec::new();
    file.take(MAX_BYTES)
        .read_to_end(&mut content)
        .map_err(|error| HostError::io(path, error))?;
    let record = HostRecord::decode(&content).map_err(|undecoded| match undecoded {
        Undecoded::Newer(schema) => HostError::Newer {
            path: path.to_path_buf(),
            schema,
        },
        Undecoded::Malformed(reason) => HostError::Unreadable {
            path: path.to_path_buf(),
            reason,
        },
    })?;
    if record.session != *session {
        return Err(HostError::OtherSession {
            path: path.to_path_buf(),
            session: record.session,
        });
    }
    Ok(record)
}

#[cfg(test)]
mod tests;
