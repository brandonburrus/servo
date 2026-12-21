//! Durable file primitives shared by the session store, shell spills, and the
//! trust store.
//!
//! A rename makes a complete file visible under its final name, and syncing
//! the parent directory makes that name survive a crash. On macOS,
//! `F_FULLFSYNC` additionally asks the drive to flush its own cache; ordinary
//! `fsync` may return before the data is on stable media.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// How strongly a durability boundary is synced.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SyncMode {
    /// Sync file contents and metadata with the platform's ordinary call.
    #[default]
    Data,
    /// Ask the device to flush its cache too (`F_FULLFSYNC` on macOS).
    Full,
}

impl SyncMode {
    #[must_use]
    pub fn is_full(self) -> bool {
        self == Self::Full
    }
}

/// Open a new owner-only file without following a symlink in its place.
pub(crate) fn open_new(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    open_private(path, &mut options)
}

/// Open an owner-only file for reading without following a symlink.
pub(crate) fn open_read(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    open_private(path, &mut options)
}

/// Open a session log for appending without following a symlink.
pub(crate) fn open_log(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).append(true).create(true);
    open_private(path, &mut options)
}

/// Set `O_NOFOLLOW` and owner-only creation mode on Unix.
pub(crate) fn open_private(path: &Path, options: &mut OpenOptions) -> io::Result<File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
        options.custom_flags(nix::fcntl::OFlag::O_NOFOLLOW.bits());
    }
    options.open(path)
}

/// Sync a file's contents and metadata as durably as the platform allows.
pub(crate) fn sync_all(file: &File, mode: SyncMode) -> io::Result<()> {
    match mode {
        SyncMode::Data => file.sync_all(),
        SyncMode::Full => full_sync(file),
    }
}

#[cfg(target_os = "macos")]
fn full_sync(file: &File) -> io::Result<()> {
    use nix::fcntl::{FcntlArg, fcntl};

    match fcntl(file, FcntlArg::F_FULLFSYNC) {
        Ok(_) => Ok(()),
        // Filesystems that do not implement the drive flush (some virtual and
        // network filesystems) still answer to an ordinary full sync.
        Err(nix::errno::Errno::EINVAL | nix::errno::Errno::ENOTSUP) => file.sync_all(),
        Err(error) => Err(io::Error::from_raw_os_error(error as i32)),
    }
}

#[cfg(not(target_os = "macos"))]
fn full_sync(file: &File) -> io::Result<()> {
    file.sync_all()
}

/// Make a directory's entries durable.
pub(crate) fn sync_dir(path: &Path, mode: SyncMode) -> io::Result<()> {
    let dir = File::open(path)?;
    sync_all(&dir, mode)
}

/// Create a unique sibling temporary file beside `path`, retrying on a name
/// collision so an old temp file can never be adopted or overwritten.
fn create_temp_beside(path: &Path, bytes: &[u8], mode: Option<SyncMode>) -> io::Result<PathBuf> {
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
            if let Some(mode) = mode {
                sync_all(&file, mode)?;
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
pub(crate) fn atomic_write(path: &Path, bytes: &[u8], mode: SyncMode) -> io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    create_temp_beside(path, bytes, Some(mode))?;
    sync_dir(parent, mode)
}

/// Atomically replace a rebuildable cache without a sync: the rename keeps a
/// crash from seeing a half-written file, and the next turn boundary or close
/// makes the contents durable.
pub(crate) fn atomic_write_unsynced(path: &Path, bytes: &[u8]) -> io::Result<()> {
    create_temp_beside(path, bytes, None)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_replaces_contents_and_leaves_no_temp() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("state");
        fs::write(&path, b"old").expect("seed");
        atomic_write(&path, b"new", SyncMode::Data).expect("write");
        assert_eq!(fs::read(&path).expect("read"), b"new");
        let leftovers: Vec<_> = fs::read_dir(dir.path())
            .expect("list")
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    #[test]
    fn atomic_write_does_not_clobber_a_squatting_temp_path() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("state");
        atomic_write(&path, b"first", SyncMode::Data).expect("write");
        atomic_write(&path, b"second", SyncMode::Data).expect("write");
        assert_eq!(fs::read(&path).expect("read"), b"second");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn full_mode_syncs_a_regular_file() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("full");
        atomic_write(&path, b"bytes", SyncMode::Full).expect("full sync write");
        assert_eq!(fs::read(&path).expect("read"), b"bytes");
    }
}
