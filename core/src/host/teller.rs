//! Whether an app tells the owner what the sessions of this home want of them, so that their
//! hosts need not.
//!
//! What says so is a lock, as for a host: the kernel frees it however the app ends. Its file
//! is never removed, so there is always one that everybody locks.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use nix::errno::Errno;
use nix::fcntl::{Flock, FlockArg};
use servo_agent_plugin_sdk::RUN_DIR;

use super::lock_at;
use crate::durable;
use crate::store::ensure_private_dir;

/// The file, below the runtime folder of Servo's home.
const FILE: &str = "teller.lock";

/// How long a lock that another holds alone is waited for, which is as long as a look takes.
const PATIENCE: Duration = Duration::from_secs(1);
const NEXT_LOOK: Duration = Duration::from_millis(5);

/// Says, for as long as it lives, that this process tells the owner.
#[derive(Debug)]
pub struct Teller {
    _lock: Flock<File>,
}

impl Teller {
    /// Tell the owner of the sessions under `servo_home` from now on. Several can at once.
    pub fn begin(servo_home: &Path) -> io::Result<Self> {
        let path = path(servo_home);
        ensure_private_dir(path.parent().unwrap_or(servo_home))?;
        let until = Instant::now() + PATIENCE;
        loop {
            let mut options = OpenOptions::new();
            options.write(true).create(true).truncate(false);
            let file = durable::open_private(&path, &mut options)?;
            if let Some(lock) = lock_at(file, &path, FlockArg::LockSharedNonblock)? {
                return Ok(Self { _lock: lock });
            }
            if Instant::now() > until {
                return Err(io::ErrorKind::TimedOut.into());
            }
            thread::sleep(NEXT_LOOK);
        }
    }

    /// Whether any process does. What cannot be found out counts as none, so that the owner
    /// is rather told twice than not at all.
    #[must_use]
    pub fn is_there(servo_home: &Path) -> bool {
        let mut options = OpenOptions::new();
        options.write(true);
        let Ok(file) = durable::open_private(&path(servo_home), &mut options) else {
            return false;
        };
        // Alone, since those that tell hold it with each other.
        matches!(
            Flock::lock(file, FlockArg::LockExclusiveNonblock),
            Err((_, Errno::EWOULDBLOCK))
        )
    }
}

fn path(servo_home: &Path) -> PathBuf {
    servo_home.join(RUN_DIR).join(FILE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_app_is_there_until_the_last_one_ends() {
        let home = tempfile::tempdir().expect("a home");
        assert!(!Teller::is_there(home.path()));
        let first = Teller::begin(home.path()).expect("it begins");
        let second = Teller::begin(home.path()).expect("it begins beside the first");
        assert!(Teller::is_there(home.path()));
        drop(first);
        assert!(Teller::is_there(home.path()));
        drop(second);
        assert!(!Teller::is_there(home.path()));
    }
}
