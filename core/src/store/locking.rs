use super::*;

/// The session's exclusive lock, with the holder's pid in its file.
///
/// The pid is cleared before the lock is released, so a file that is not held
/// names no process. The file itself stays, because removing a lock file races
/// a contender that has already opened it; the lock state is what says whether
/// a session is open.
#[derive(Debug)]
pub(super) struct SessionLock(pub(super) Flock<File>);

impl Drop for SessionLock {
    fn drop(&mut self) {
        let _ = self.0.set_len(0);
    }
}

/// Take the exclusive lock through `file`, which was opened at `path`.
///
/// The session may have been removed between the open and the lock, and the lock on a
/// file that is no longer the session's keeps nobody out, so the file has to be the
/// one at `path` still. The holder of that one is the only process that moves it.
pub(super) fn claim(id: &SessionId, path: &Path, file: File) -> Result<SessionLock, StoreError> {
    let locked = || StoreError::SessionLocked {
        id: id.clone(),
        pid: read_pid(path),
    };
    match Flock::lock(file, FlockArg::LockExclusiveNonblock) {
        Ok(mut lock) => match is_at(&lock, path).map_err(|error| StoreError::io(path, error))? {
            Some(true) => {
                // The pid lands after the lock, so whatever a reader sees is the
                // holder's, not a stale number from a process that died.
                let _ = lock.set_len(0);
                let _ = write!(lock, "{}", std::process::id());
                let _ = lock.flush();
                Ok(SessionLock(lock))
            }
            // Only a process that locks the session makes a lock file for it.
            Some(false) => Err(locked()),
            None => Err(StoreError::NotFound(id.clone())),
        },
        Err((_, error)) if error == Errno::EWOULDBLOCK || error == Errno::EAGAIN => Err(locked()),
        Err((_, error)) => Err(StoreError::io(path, io::Error::from(error))),
    }
}

/// The process holding the session whose lock file was opened at `path` as `file`.
///
/// A session that went since has no holder, whether or not the process removing it
/// still has the lock.
pub(super) fn held_by(id: &SessionId, path: &Path, file: File) -> Result<Option<u32>, StoreError> {
    let (free, there) = match Flock::lock(file, FlockArg::LockSharedNonblock) {
        Ok(lock) => (true, is_at(&lock, path)),
        Err((file, error)) if error == Errno::EWOULDBLOCK || error == Errno::EAGAIN => {
            (false, is_at(&file, path))
        }
        Err((_, error)) => return Err(StoreError::io(path, io::Error::from(error))),
    };
    match there.map_err(|error| StoreError::io(path, error))? {
        None => Err(StoreError::NotFound(id.clone())),
        Some(true) if free => Ok(None),
        // A holder that has not written its pid yet is still a holder.
        Some(_) => Ok(Some(read_pid(path).unwrap_or(0))),
    }
}

/// Whether `file` is the file at `path`, or `None` when nothing is there.
pub(crate) fn is_at(file: &File, path: &Path) -> io::Result<Option<bool>> {
    use std::os::unix::fs::MetadataExt as _;

    let opened = file.metadata()?;
    match fs::symlink_metadata(path) {
        Ok(there) => Ok(Some(
            (opened.dev(), opened.ino()) == (there.dev(), there.ino()),
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Held while a session runs a turn, and by whoever changes the files of its folder from
/// outside. Turns share it, since a side question runs beside the turn it asks about, and a
/// change from outside has it alone. A turn that starts meanwhile waits.
#[derive(Debug)]
pub struct TurnLock(#[allow(dead_code, reason = "held, never read")] Flock<File>);

/// How often a turn looks whether the lock it waits for is free.
const LOOKS_EVERY: Duration = Duration::from_millis(50);

impl TurnLock {
    /// The one of the session in `dir` for a change from outside, or `None` while somebody
    /// has it.
    pub(crate) fn take(dir: &Path) -> io::Result<Option<Self>> {
        Self::lock(dir, FlockArg::LockExclusiveNonblock)
    }

    fn lock(dir: &Path, how: FlockArg) -> io::Result<Option<Self>> {
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        let file = open_private(&dir.join(TURN_LOCK_FILE), &mut options)?;
        match Flock::lock(file, how) {
            Ok(lock) => Ok(Some(Self(lock))),
            Err((_, error)) if error == Errno::EWOULDBLOCK || error == Errno::EAGAIN => Ok(None),
            Err((_, error)) => Err(io::Error::from(error)),
        }
    }

    /// A turn's share of the one in `dir`, once no change from outside has it. `None` where
    /// there can be none: a folder that takes no file is no reason to refuse a turn.
    pub(crate) async fn wait(dir: &Path) -> Option<Self> {
        loop {
            match Self::lock(dir, FlockArg::LockSharedNonblock) {
                Ok(None) => tokio::time::sleep(LOOKS_EVERY).await,
                taken => return taken.ok().flatten(),
            }
        }
    }
}

/// The lock on a session, and nothing read from it.
///
/// [`SessionStore::lock_only`] hands one back for a caller that has to act on a
/// session before it can know whether the session is readable: a resume settles
/// the process group a killed servo recorded in `run/`, and an unreadable log
/// must not skip that. [`LockedDir::into_session`] reads the index and carries
/// this lock into the [`OpenSession`], so no other process can open the session
/// between the act and the read.
#[derive(Debug)]
pub struct LockedDir {
    pub(super) id: SessionId,
    pub(super) dir: PathBuf,
    /// Dropped last: the lock is released after everything else is gone.
    pub(super) _lock: SessionLock,
}

impl LockedDir {
    /// The session this lock is on.
    #[must_use]
    pub fn id(&self) -> &SessionId {
        &self.id
    }

    /// The session's directory.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The directory the session works in, when its index can say so before
    /// [`into_session`](Self::into_session) has read or rebuilt it.
    #[must_use]
    pub fn cwd(&self) -> Option<String> {
        read_meta(&self.dir)
            .ok()
            .filter(|meta| meta.id == self.id)
            .map(|meta| meta.cwd)
    }

    /// Whether the session belongs to a run that is not saved.
    #[must_use]
    pub fn is_unsaved(&self) -> bool {
        is_unsaved(&self.dir)
    }

    /// Where a killed servo recorded a running command's process group.
    #[must_use]
    pub fn run_dir(&self) -> PathBuf {
        self.dir.join(RUN_DIR)
    }

    /// [`OpenSession::pending_reaped`], on a session that has not been read.
    pub fn pending_reaped(&self) -> Result<Vec<(Reaped, Option<String>)>, StoreError> {
        read_reaped(&self.dir)
    }

    /// [`OpenSession::remember_reaped`], on a session that has not been read.
    pub fn remember_reaped(&self, reaped: &[(Reaped, Option<String>)]) -> Result<(), StoreError> {
        write_reaped(&self.dir, reaped)
    }

    /// [`OpenSession::forget_reaped`], on a session that has not been read.
    pub fn forget_reaped(&self) {
        clear_reaped(&self.dir);
    }

    /// Read the index, rebuilding it from the log when it is missing or stale.
    ///
    /// The lock carries over, so the session cannot be opened by another process
    /// between the reconciliation this handle exists for and this read.
    pub fn into_session(self) -> Result<OpenSession, StoreError> {
        // The session is open now, and its log may grow before it closes. A saved
        // summary from an earlier close must not be read while it can still change,
        // and a crash before the next close falls back to reading the log.
        let _ = fs::remove_file(servo_agent_sdk::usage_file::path(&self.dir));
        match read_meta(&self.dir) {
            Ok(meta) if meta.id == self.id => Ok(OpenSession {
                dir: self.dir,
                meta: Arc::new(Mutex::new(meta)),
                log: None,
                named: Arc::new(AtomicBool::new(false)),
                writer: Mutex::new(None),
                _discard: Discard::kept(),
                _lock: self._lock,
            }),
            _ => scan(&self.id, self.dir, self._lock),
        }
    }
}

/// A session this process may write: the lock is held for as long as this lives.
///
/// [`SessionStore::open_locked`] hands back one that describes the session but
/// has not read its log; [`OpenSession::scan`] finishes the job. Every other
/// constructor returns one that is already complete.
///
/// Dropping the handle of a session that never committed anything leaves nothing
/// behind: see [`Discard`].
#[derive(Debug)]
pub struct OpenSession {
    pub(super) dir: PathBuf,
    pub(super) meta: Arc<Mutex<SessionMeta>>,
    /// The log as `open` found it, or `None` between `open_locked` and `scan`.
    pub(super) log: Option<StoredLog>,
    /// Whether a person has named the session, which a generated name must not
    /// replace. Read from the log at the scan and kept current by the sink.
    pub(super) named: Arc<AtomicBool>,
    /// The writer thread and its open log descriptor, started on the first
    /// append. Declared before the discard and the lock so the thread stops
    /// before the directory can be removed and before the lock is released.
    pub(super) writer: Mutex<Option<open::LogWriter>>,
    /// Takes the directory with the handle when the session never started.
    pub(super) _discard: Discard,
    /// Dropped last: the lock is released after everything else is gone.
    pub(super) _lock: SessionLock,
}

/// Removes a session's directory when its handle goes and nothing was ever
/// committed to it.
///
/// A directory is made before its first event, so a session that is opened and
/// closed without a message would otherwise leave a lock, a `bin/`, and the
/// system prompt blob behind for a session no listing shows and no resume
/// accepts. Nothing is removed once the log holds a committed event: from then
/// on the session is real, whatever happens to the handle.
///
/// Only a directory this process made is taken back. A session that was already
/// there is one to recover, not one to delete: its blobs and captured outputs are
/// still there after a log that would not read, and the directory that gave them
/// up is the only place a recovery can find them.
///
/// It is a field of its own rather than a [`Drop`] on [`OpenSession`] because
/// [`OpenSession::scan`] hands the directory and the lock to a new handle, and a
/// type that owns a `Drop` cannot be taken apart. It is declared before the lock
/// so it runs while the lock is still held, which is the same on both Unix
/// filesystems servo runs on: unlinking a locked file leaves the lock with this
/// process, and no other process can be inside a directory whose lock it could
/// not take.
///
/// A session of a run that is not saved is moved out of the store before its files
/// go: another process finds it by its marker and may ask for its lock at any time,
/// and in a directory half removed that would make a new lock file.
#[derive(Debug)]
pub(super) struct Discard {
    /// The directory, when this process made it and may take it back.
    pub(super) dir: Option<PathBuf>,
}

impl Discard {
    /// A directory this process has just made for a session nobody has used.
    pub(super) fn made(dir: PathBuf) -> Self {
        Self { dir: Some(dir) }
    }

    /// A directory that was already there: a session resumed, or one re-read.
    ///
    /// Whatever it holds is the session's, not this process's: a log that
    /// would not read is a session to recover, and taking its directory would
    /// take the blobs and captured outputs a recovery needs.
    pub(super) const fn kept() -> Self {
        Self { dir: None }
    }
}

impl Drop for Discard {
    fn drop(&mut self) {
        let Some(dir) = &self.dir else {
            return;
        };
        // A directory that cannot even be read is left alone: it says nothing
        // about the session, and this is not a place that can report a failure.
        if !matches!(has_committed_event(dir), Ok(false)) {
            return;
        }
        if !is_unsaved(dir) {
            fs::remove_dir_all(dir).ok();
        } else if let (Some(root), Some(name)) = (dir.parent(), dir.file_name()) {
            // One that cannot be moved stays whole, for a sweep to find.
            remove_session(root, name).ok();
        }
    }
}
