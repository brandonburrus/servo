//! Durable file primitives shared by the session store, shell spills, and the
//! trust store, and the wait for the lock on a file.
//!
//! A rename makes a complete file visible under its final name, and syncing
//! the parent directory makes that name survive a crash. On macOS the standard
//! library's sync also asks the drive to flush its own cache.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use nix::errno::Errno;
use nix::fcntl::{Flock, FlockArg};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// How long a change to the config or the trust store waits for the lock on it.
///
/// One holds it while it reads, checks, and replaces a small file. That takes milliseconds,
/// and longer only when the check loads a large project's config again, so this leaves room
/// for several in a row. What holds it for longer has stopped, or never meant to let go.
pub(crate) const LOCK_PATIENCE: Duration = Duration::from_secs(10);
/// What to do about a lock that [`lock_exclusive`] gave up on.
pub(crate) const LOCK_HELD_HINT: &str =
    "end the process that lsof shows for the lock, and try again";
/// How long a wait for a lock sleeps before it looks again.
const LOCK_POLL: Duration = Duration::from_millis(1);

/// Open a new owner-only file without following a symlink in its place.
pub(crate) fn open_new(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    open_private(path, &mut options)
}

/// Open a session log for appending without following a symlink.
pub(crate) fn open_log(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).append(true).create(true);
    open_private(path, &mut options)
}

/// Set `O_NOFOLLOW`, `O_NONBLOCK` and owner-only creation mode on Unix.
///
/// Non-blocking opening means a FIFO in place of the expected file fails or
/// returns for a type check instead of waiting for a writer.
pub(crate) fn open_private(path: &Path, options: &mut OpenOptions) -> io::Result<File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
        options
            .custom_flags((nix::fcntl::OFlag::O_NOFOLLOW | nix::fcntl::OFlag::O_NONBLOCK).bits());
    }
    options.open(path)
}

/// Lock `file` for this caller alone, blocking the thread for no longer than `limit`.
///
/// Whoever holds it can be stopped, or hold it on purpose, so a longer wait fails as
/// [`io::ErrorKind::TimedOut`]. The lock is never broken: the system frees the one of a
/// process that ends, and taking it from one that lives would let two write at once.
pub(crate) fn lock_exclusive(mut file: File, limit: Duration) -> io::Result<Flock<File>> {
    let deadline = Instant::now() + limit;
    loop {
        match Flock::lock(file, FlockArg::LockExclusiveNonblock) {
            Ok(lock) => return Ok(lock),
            Err((returned, Errno::EWOULDBLOCK | Errno::EINTR)) => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "another process does not let go of it",
                    ));
                }
                file = returned;
                thread::sleep(LOCK_POLL.min(remaining));
            }
            Err((_, error)) => return Err(error.into()),
        }
    }
}

/// Make a directory's entries durable.
pub(crate) fn sync_dir(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}

/// Make a directory's entries durable once the next full sync of any file is, such as that of
/// the log at the end of a turn.
///
/// A full sync also empties the drive's own cache, which on macOS takes several milliseconds.
/// Nothing needs what goes before the log to outlast a power cut that the log does not, and
/// the sync of the log empties that cache for both.
pub(crate) fn sync_dir_before_log(path: &Path) -> io::Result<()> {
    Ok(nix::unistd::fsync(File::open(path)?)?)
}

/// How far a file is on its way to the drive before it gets its name.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Sync {
    Full,
    /// As for [`sync_dir_before_log`].
    BeforeLog,
    Not,
}

/// Create a unique sibling temporary file beside `path`, retrying on a name
/// collision so an old temp file can never be adopted or overwritten.
fn create_temp_beside(path: &Path, bytes: &[u8], sync: Sync) -> io::Result<PathBuf> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("file");
    for _ in 0..64 {
        let serial = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let temp = path.with_file_name(format!(".{name}.{}.{}.tmp", std::process::id(), serial));
        let mut file = match open_new(&temp) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        };
        let result = file.write_all(bytes).and_then(|()| {
            match sync {
                Sync::Full => file.sync_all()?,
                Sync::BeforeLog => nix::unistd::fsync(&file)?,
                Sync::Not => {}
            }
            drop(file);
            fs::rename(&temp, path)
        });
        if result.is_err() {
            let _ = fs::remove_file(&temp);
        }
        return result.map(|()| temp);
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!("no free temporary name beside {}", path.display()),
    ))
}

/// Atomically replace `path` with `bytes`: write a unique sibling, sync it,
/// rename it into place, then sync the parent directory.
pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    create_temp_beside(path, bytes, Sync::Full)?;
    sync_dir(parent)
}

/// [`atomic_write`] of what the log will name, durable once the log is
/// ([`sync_dir_before_log`]), or of what may be lost with the power.
pub(crate) fn atomic_write_before_log(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    create_temp_beside(path, bytes, Sync::BeforeLog)?;
    sync_dir_before_log(parent)
}

/// Atomically replace a rebuildable cache without a sync: the rename keeps a
/// crash from seeing a half-written file, and the next turn boundary or close
/// makes the contents durable.
pub(crate) fn atomic_write_unsynced(path: &Path, bytes: &[u8]) -> io::Result<()> {
    create_temp_beside(path, bytes, Sync::Not)?;
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests;
