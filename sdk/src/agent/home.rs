//! Where the `servo` of an agent keeps its files.

use std::fs::File;
use std::io;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// How the folders begin that go with a program.
const PREFIX: &str = "servo-agent-";

/// The file in such a folder that is locked while its program runs. A process number does not
/// say that: programs in two containers can share a folder and not see each other.
const LOCK: &str = "in-use";

/// How old a folder is before it can count as left. The file is made right after it, and locked
/// right after that.
const JUST_MADE: Duration = Duration::from_secs(10);

/// How often a folder is removed, while something still writes into it.
const TRIES: u32 = 10;

/// A folder for the files of Servo. One that is temporary goes with this.
#[derive(Debug)]
pub(super) struct Home {
    pub(super) path: PathBuf,
    pub(super) is_temporary: bool,
    /// Locked for as long as this is there, for one that is temporary.
    _lock: Option<File>,
}

impl Home {
    /// The folder at `path`, which is made if it is not there and which stays.
    pub(super) fn kept(path: &Path) -> io::Result<Self> {
        let path = std::path::absolute(path)?;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&path)?;
        Ok(Self {
            path,
            is_temporary: false,
            _lock: None,
        })
    }

    /// A new folder that nobody else can read. Those of programs that were killed are removed.
    pub(super) fn temporary() -> io::Result<Self> {
        let folder = std::env::temp_dir();
        remove_left(&folder);
        loop {
            let path = folder.join(name());
            match std::fs::DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => {
                    let lock = File::create(path.join(LOCK))?;
                    lock.lock()?;
                    return Ok(Self {
                        path,
                        is_temporary: true,
                        _lock: Some(lock),
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        if self.is_temporary {
            remove(&self.path);
        }
    }
}

/// Remove the folder at `path`, also while a session that is ending writes its last lines.
fn remove(path: &Path) {
    for _ in 0..TRIES {
        match std::fs::remove_dir_all(path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                std::thread::sleep(Duration::from_millis(20));
            }
            _ => return,
        }
    }
}

fn name() -> String {
    static LAST: AtomicU64 = AtomicU64::new(0);
    let last = LAST.fetch_add(1, Ordering::Relaxed);
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let now = now.unwrap_or_default().subsec_nanos();
    format!("{PREFIX}{}-{last}-{now:x}", std::process::id())
}

/// Remove what programs left in `folder` that do not run any more.
fn remove_left(folder: &Path) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let is_one = name.to_str().is_some_and(|name| name.starts_with(PREFIX));
        let is_folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
        if is_one && is_folder && is_left(&entry) {
            // Another person's cannot be removed, and is theirs to clean up.
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Whether the program that made the folder `entry` is gone.
fn is_left(entry: &std::fs::DirEntry) -> bool {
    let changed = entry.metadata().and_then(|about| about.modified());
    let age = changed.ok().and_then(|changed| changed.elapsed().ok());
    if age.is_none_or(|age| age < JUST_MADE) {
        return false;
    }
    match File::open(entry.path().join(LOCK)) {
        Ok(lock) => lock.try_lock().is_ok(),
        Err(error) => error.kind() == io::ErrorKind::NotFound,
    }
}

#[cfg(test)]
mod tests;
