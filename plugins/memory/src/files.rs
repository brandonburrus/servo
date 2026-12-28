//! Files that only the owner can open, replaced whole.

use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use nix::fcntl::OFlag;

/// The most bytes read of one file. Nothing written here comes near it.
const MOST: u64 = 64 * 1024 * 1024;
/// How long a change waits for the lock. One takes milliseconds.
const PATIENCE: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(2);

static SERIAL: AtomicU64 = AtomicU64::new(0);

pub(crate) fn private_dir(path: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(path)
}

/// Open `path` for the owner alone, and no link in its place.
fn open(path: &Path, options: &mut OpenOptions) -> io::Result<File> {
    options
        .mode(0o600)
        .custom_flags((OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK).bits())
        .open(path)
}

/// The text of the file at `path`, or `None` when there is none.
pub(crate) fn read(path: &Path) -> io::Result<Option<String>> {
    let file = match open(path, OpenOptions::new().read(true)) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("it is not a file"));
    }
    let mut bytes = Vec::new();
    file.take(MOST).read_to_end(&mut bytes)?;
    Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
}

/// Replace `path` with `text`, so that a reader has the old text or the new one.
pub(crate) fn write(path: &Path, text: &str) -> io::Result<()> {
    let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
    let name = format!(".{}.{serial}.tmp", std::process::id());
    let temporary = path.with_file_name(name);
    let written = open(
        &temporary,
        OpenOptions::new().write(true).create(true).truncate(true),
    )
    .and_then(|mut file| {
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        fs::rename(&temporary, path)
    });
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written
}

pub(crate) fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        done => done,
    }
}

/// Keep others from changing what is in `folder`, until what this returns is dropped.
pub(crate) fn lock(folder: &Path) -> io::Result<File> {
    private_dir(folder)?;
    let file = open(
        &folder.join(".lock"),
        OpenOptions::new().read(true).write(true).create(true),
    )?;
    let started = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(fs::TryLockError::WouldBlock) if started.elapsed() < PATIENCE => {
                std::thread::sleep(POLL);
            }
            Err(fs::TryLockError::WouldBlock) => {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "another process does not let go of it",
                ));
            }
            Err(fs::TryLockError::Error(error)) => return Err(error),
        }
    }
}
