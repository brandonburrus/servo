//! Which Servo is the newest here, so that sessions do not go on in an older one.
//!
//! A host goes on with the program it was started from, whatever takes its place. So whoever
//! installs a Servo, or starts a newer one than any before, writes its version to a file in
//! Servo's home. A host in which that changes ends as soon as its session has nothing to do,
//! and the session is opened again in the Servo of whoever goes to it next.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use servo_agent_plugin_sdk::RUN_DIR;
use servo_agent_plugin_sdk::helpers::files::{self, Replace, Sync};
use tokio::time::Instant;

use crate::update::version::Version;

/// The file, which is in the folder that no command of a session can write.
pub(crate) const FILE: &str = "servo-version";

/// More than a version has.
const MOST: u64 = 64;

/// How often a host looks.
const LOOK: Duration = Duration::from_secs(1);

fn path(home: &Path) -> PathBuf {
    home.join(RUN_DIR).join(FILE)
}

fn read(path: &Path) -> Option<Version> {
    Version::parse(files::read_text(path, MOST).ok()??.trim_end())
}

/// Say that `version` is installed now, also when it is an older one.
pub(crate) fn installed(home: &Path, version: Version) -> io::Result<()> {
    let path = path(home);
    files::private_dir(path.parent().unwrap_or(home))?;
    // What a power cut loses is written by the next start.
    Replace::new(&path)
        .synced(Sync::Not)
        .write(format!("{version}\n").as_bytes())
}

/// Say that this Servo is there, unless a newer one is. Where that cannot be written, sessions
/// only stay with their version.
pub(crate) fn started(home: &Path) {
    let Some(own) = Version::running() else {
        return;
    };
    if read(&path(home)).is_none_or(|there| there < own) {
        let _ = installed(home, own);
    }
}

/// What a host knows of the newest Servo.
pub(super) struct Newest {
    path: PathBuf,
    /// What there was when the host began. A host of an older Servo that is still used, such as
    /// that of an app, is not to end for what it began beside.
    began: Option<Version>,
    own: Option<Version>,
    looked: Option<Instant>,
    is_newer: bool,
}

impl Newest {
    pub(super) fn of(home: &Path) -> Self {
        Self::beside(home, Version::running())
    }

    fn beside(home: &Path, own: Option<Version>) -> Self {
        let path = path(home);
        Self {
            began: read(&path),
            path,
            own,
            looked: None,
            is_newer: false,
        }
    }

    /// Whether a newer Servo took the place of this one since this host began.
    pub(super) async fn is_newer(&mut self) -> bool {
        if self.looked.is_none_or(|then| then.elapsed() >= LOOK) {
            self.looked = Some(Instant::now());
            let path = self.path.clone();
            let there = tokio::task::spawn_blocking(move || read(&path)).await;
            let there = there.ok().flatten();
            // An older one may not be able to open what this one wrote.
            self.is_newer = self.own.is_some() && there > self.own && there != self.began;
        }
        self.is_newer
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(text: &str) -> Version {
        Version::parse(text).expect("a version")
    }

    #[tokio::test(start_paused = true)]
    async fn a_host_hears_of_what_is_installed_after_it_began() {
        let home = tempfile::tempdir().expect("a home");
        let own = Some(version("1.0.0"));
        let mut first = Newest::beside(home.path(), own);
        assert!(!first.is_newer().await, "nothing says so");
        for (there, is_newer) in [("1.0.0", false), ("1.1.0", true), ("0.9.0", false)] {
            installed(home.path(), version(there)).expect("written");
            tokio::time::advance(LOOK).await;
            assert_eq!(first.is_newer().await, is_newer, "{there}");
        }
        // One of the older Servo that is started later goes on.
        let mut later = Newest::beside(home.path(), own);
        assert!(!later.is_newer().await);
        std::fs::write(path(home.path()), "nonsense").expect("written");
        tokio::time::advance(LOOK).await;
        assert!(!first.is_newer().await && !later.is_newer().await);
    }

    #[test]
    fn a_start_raises_the_version_and_never_lowers_it() {
        let home = tempfile::tempdir().expect("a home");
        started(home.path());
        assert_eq!(read(&path(home.path())), Version::running());
        installed(home.path(), version("99.0.0")).expect("written");
        started(home.path());
        assert_eq!(read(&path(home.path())), Some(version("99.0.0")));
        installed(home.path(), version("0.0.1")).expect("written");
        started(home.path());
        assert_eq!(read(&path(home.path())), Version::running());
    }
}
