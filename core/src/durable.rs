//! Durable file primitives shared by the session store, shell spills, and the
//! trust store.
//!
//! A rename makes a complete file visible under its final name, and syncing
//! the parent directory makes that name survive a crash. On macOS the standard
//! library's sync also asks the drive to flush its own cache.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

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

/// Make a directory's entries durable.
pub(crate) fn sync_dir(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}

/// Create a unique sibling temporary file beside `path`, retrying on a name
/// collision so an old temp file can never be adopted or overwritten.
fn create_temp_beside(path: &Path, bytes: &[u8], sync: bool) -> io::Result<PathBuf> {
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
            if sync {
                file.sync_all()?;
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
    create_temp_beside(path, bytes, true)?;
    sync_dir(parent)
}

/// Atomically replace a rebuildable cache without a sync: the rename keeps a
/// crash from seeing a half-written file, and the next turn boundary or close
/// makes the contents durable.
pub(crate) fn atomic_write_unsynced(path: &Path, bytes: &[u8]) -> io::Result<()> {
    create_temp_beside(path, bytes, false)?;
    Ok(())
}

#[cfg(test)]
mod tests;
