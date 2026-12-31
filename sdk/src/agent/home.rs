//! Where the `servo` of an agent keeps its files.

use std::io;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// How the folders begin that go with a program. Its process number follows.
const PREFIX: &str = "servo-agent-";

/// How often a folder is removed, while something still writes into it.
const TRIES: u32 = 10;

/// A folder for the files of Servo. One that is temporary goes with this.
#[derive(Debug)]
pub(super) struct Home {
    pub(super) path: PathBuf,
    is_temporary: bool,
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
                    return Ok(Self {
                        path,
                        is_temporary: true,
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
        let pid = name.to_str().and_then(|name| name.strip_prefix(PREFIX));
        let pid = pid.and_then(|rest| rest.split('-').next()?.parse().ok());
        let is_folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
        if is_folder && pid.is_some_and(is_gone) {
            // Another person's cannot be removed, and is theirs to clean up.
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Whether no process has the number `pid`.
fn is_gone(pid: i32) -> bool {
    let asked = nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), None);
    pid > 0 && asked == Err(nix::errno::Errno::ESRCH)
}

#[cfg(test)]
mod tests;
