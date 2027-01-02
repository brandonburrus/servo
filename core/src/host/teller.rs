//! What an app does for the sessions of this home while it runs: it tells the owner what they
//! want, so that their hosts need not, and it has a browser for them.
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

/// The files, below the runtime folder of Servo's home.
const TELLER: &str = "teller.lock";
const BROWSER: &str = "browser.lock";

/// How long a lock that another holds alone is waited for, which is as long as a look takes.
const PATIENCE: Duration = Duration::from_secs(1);
const NEXT_LOOK: Duration = Duration::from_millis(5);

/// Says, for as long as it lives, that this process tells the owner.
#[derive(Debug)]
pub struct Teller {
    _lock: Flock<File>,
}

/// Says, for as long as it lives, that this process has a browser for any session.
#[derive(Debug)]
pub struct BrowserLender {
    _lock: Flock<File>,
}

impl Teller {
    /// Tell the owner of the sessions under `servo_home` from now on. Several can at once.
    pub fn begin(servo_home: &Path) -> io::Result<Self> {
        hold(&path(servo_home, TELLER)).map(|lock| Self { _lock: lock })
    }

    /// Whether any process does. What cannot be found out counts as none, so that the owner
    /// is rather told twice than not at all.
    #[must_use]
    pub fn is_there(servo_home: &Path) -> bool {
        is_held(&path(servo_home, TELLER))
    }
}

impl BrowserLender {
    /// Have a browser for the sessions under `servo_home` from now on. Several can at once.
    pub fn begin(servo_home: &Path) -> io::Result<Self> {
        hold(&path(servo_home, BROWSER)).map(|lock| Self { _lock: lock })
    }

    /// Whether any process has one. What cannot be found out counts as none.
    #[must_use]
    pub fn is_there(servo_home: &Path) -> bool {
        is_held(&path(servo_home, BROWSER))
    }
}

/// Hold the lock at `path` together with everybody else who wants to.
fn hold(path: &Path) -> io::Result<Flock<File>> {
    ensure_private_dir(path.parent().unwrap_or(path))?;
    let until = Instant::now() + PATIENCE;
    loop {
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(false);
        let file = durable::open_private(path, &mut options)?;
        if let Some(lock) = lock_at(file, path, FlockArg::LockSharedNonblock)? {
            return Ok(lock);
        }
        if Instant::now() > until {
            return Err(io::ErrorKind::TimedOut.into());
        }
        thread::sleep(NEXT_LOOK);
    }
}

fn is_held(path: &Path) -> bool {
    let mut options = OpenOptions::new();
    options.write(true);
    let Ok(file) = durable::open_private(path, &mut options) else {
        return false;
    };
    // Alone, since those that are there hold it with each other.
    matches!(
        Flock::lock(file, FlockArg::LockExclusiveNonblock),
        Err((_, Errno::EWOULDBLOCK))
    )
}

fn path(servo_home: &Path, file: &str) -> PathBuf {
    servo_home.join(RUN_DIR).join(file)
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

    #[test]
    fn a_browser_is_there_apart_from_who_tells_the_owner() {
        let home = tempfile::tempdir().expect("a home");
        let browser = BrowserLender::begin(home.path()).expect("it begins");
        assert!(BrowserLender::is_there(home.path()));
        assert!(!Teller::is_there(home.path()));
        drop(browser);
        assert!(!BrowserLender::is_there(home.path()));
    }
}
