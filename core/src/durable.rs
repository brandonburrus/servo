//! Durable file primitives shared by the session store, shell spills, and the
//! trust store, and the wait for the lock on a file.
//!
//! A rename makes a complete file visible under its final name, and syncing
//! the parent directory makes that name survive a crash. On macOS the standard
//! library's sync also asks the drive to flush its own cache.

use std::fs::{File, OpenOptions};
use std::io::{self, BufRead as _, BufReader, Read as _};
use std::path::Path;
use std::time::Duration;

pub(crate) use servo_agent_plugin_sdk::helpers::files::{
    FileLock, create_private as open_new, lock_file as lock_exclusive, open_private,
};
use servo_agent_plugin_sdk::helpers::files::{Replace, Sync};

/// How long a change to the config or the trust store waits for the lock on it.
///
/// One holds it while it reads, checks, and replaces a small file. That takes milliseconds,
/// and longer only when the check loads a large project's config again, so this leaves room
/// for several in a row. What holds it for longer has stopped, or never meant to let go.
pub(crate) const LOCK_PATIENCE: Duration = Duration::from_secs(10);
/// What to do about a lock that [`lock_exclusive`] gave up on.
pub(crate) const LOCK_HELD_HINT: &str =
    "end the process that lsof shows for the lock, and try again";

/// Open the regular file at `path` to read, without following a symlink planted in its place.
///
/// A log can be of any length, so whoever reads one does so line by line.
pub(crate) fn open_regular(path: &Path) -> io::Result<File> {
    let file = open_private(path, OpenOptions::new().read(true))?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    Ok(file)
}

/// The first line of the regular file at `path`, without its newline. `None` when there is no
/// whole line, or one longer than `most` bytes.
pub(crate) fn first_line(path: &Path, most: u64) -> io::Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    BufReader::new(open_regular(path)?.take(most)).read_until(b'\n', &mut line)?;
    Ok((line.pop() == Some(b'\n')).then_some(line))
}

/// Open a session log for appending without following a symlink.
pub(crate) fn open_to_append(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).append(true).create(true);
    open_private(path, &mut options)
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

/// Atomically replace `path` with `bytes`, which outlast a power cut.
pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    Replace::new(path).write(bytes)
}

/// [`atomic_write`] of what the log will name, durable once the log is
/// ([`sync_dir_before_log`]), or of what may be lost with the power.
pub(crate) fn atomic_write_before_log(path: &Path, bytes: &[u8]) -> io::Result<()> {
    Replace::new(path).synced(Sync::BeforeLog).write(bytes)
}

/// Atomically replace a rebuildable cache without a sync: the rename keeps a
/// crash from seeing a half-written file, and the next turn boundary or close
/// makes the contents durable.
pub(crate) fn atomic_write_unsynced(path: &Path, bytes: &[u8]) -> io::Result<()> {
    Replace::new(path).synced(Sync::Not).write(bytes)
}

#[cfg(test)]
pub(crate) mod tests;
