//! Files that only the owner can open, replaced whole.

use std::fs;
use std::io;
use std::path::Path;
use std::time::Duration;

pub(crate) use servo_agent_plugin_sdk::helpers::files::private_dir;
use servo_agent_plugin_sdk::helpers::files::{self, FileLock};

/// The most bytes read of one file. Nothing written here comes near it.
const MOST: u64 = 64 * 1024 * 1024;
/// How long a change waits for the lock. One takes milliseconds.
const PATIENCE: Duration = Duration::from_secs(10);

/// The text of the file at `path`, or `None` when there is none. The owner can have written it
/// with anything, so what is no text in it is replaced.
pub(crate) fn read(path: &Path) -> io::Result<Option<String>> {
    let bytes = files::read(path, MOST)?;
    Ok(bytes.map(|bytes| String::from_utf8_lossy(&bytes).into_owned()))
}

/// Replace `path` with `text`, so that a reader has the old text or the new one.
pub(crate) fn write(path: &Path, text: &str) -> io::Result<()> {
    files::replace(path, text.as_bytes())
}

pub(crate) fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        done => done,
    }
}

/// Keep others from changing what is in `folder`, until what this returns is dropped.
pub(crate) fn lock(folder: &Path) -> io::Result<FileLock> {
    private_dir(folder)?;
    files::lock(&folder.join(".lock"), PATIENCE)
}
