//! Files that only the owner can open, replaced whole.

use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use nix::fcntl::OFlag;
use serde::Serialize;
use serde::de::DeserializeOwned;

/// The most bytes read of one file. Nothing written here comes near it.
const MOST: u64 = 16 * 1024 * 1024;

static SERIAL: AtomicU64 = AtomicU64::new(0);

pub(crate) fn private_dir(path: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(path)
}

/// Make the folder `path` in one that is there.
pub(crate) fn private_dir_in(path: &Path) -> io::Result<()> {
    match DirBuilder::new().mode(0o700).create(path) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        made => made,
    }
}

/// Open `path` for the owner alone, and no link in its place.
fn open(path: &Path, options: &mut OpenOptions) -> io::Result<File> {
    options
        .mode(0o600)
        .custom_flags((OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK).bits())
        .open(path)
}

/// What the JSON file at `path` holds. Nothing when it is missing or holds something else.
pub(crate) fn read<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let file = open(path, OpenOptions::new().read(true)).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MOST).read_to_end(&mut bytes).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Replace `path` with `value`, so that a reader has the old text or the new one.
pub(crate) fn write(path: &Path, value: &impl Serialize) -> io::Result<()> {
    let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
    let temporary = path.with_file_name(format!(".{}.{serial}.tmp", std::process::id()));
    let mut text = serde_json::to_vec(value)?;
    text.push(b'\n');
    let written = open(
        &temporary,
        OpenOptions::new().write(true).create(true).truncate(true),
    )
    .and_then(|mut file| {
        file.write_all(&text)?;
        file.sync_all()?;
        fs::rename(&temporary, path)
    });
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written
}

/// Hold the lock at `path` until what this returns is dropped. `None` when another process or
/// pass holds it.
pub(crate) fn lock(path: &Path) -> io::Result<Option<File>> {
    let file = open(path, OpenOptions::new().read(true).write(true).create(true))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(fs::TryLockError::WouldBlock) => Ok(None),
        Err(fs::TryLockError::Error(error)) => Err(error),
    }
}
