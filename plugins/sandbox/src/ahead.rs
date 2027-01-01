//! Where the paths of the user's home lead, found out before the session that needs it.
//!
//! A session names some seventy of them in its rules, and following the links on the way to
//! each takes a few looks at the disk.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use servo_agent_plugin_sdk::{
    CONFIG_FILE, HOME_PROTECTED, HOME_WRITE_PROTECTED, SERVO_HOME_DIR, SERVO_HOME_PROTECTED,
    SERVO_HOME_READABLE, SSH_DIR, default_read_deny, follow_links, lock_beside, resolve_read_deny,
};

/// How long after it began an answer still counts. The rules of a session stay as they are
/// made, so one that uses an answer is as a session that was opened that much earlier.
const STAYS: Duration = Duration::from_secs(2);

/// Where a path leads, and the links on the way.
type Led = (PathBuf, Vec<PathBuf>);

static AHEAD: Mutex<Option<(Instant, JoinHandle<Followed>)>> = Mutex::new(None);

/// Follow the paths that the rules of a session name whatever its project is, on a thread, for
/// a process that is about to open one. No file is opened.
pub fn follow_ahead(
    home: Option<PathBuf>,
    servo_home: Option<PathBuf>,
    user_config: Option<PathBuf>,
) {
    let began = Instant::now();
    let following = std::thread::Builder::new()
        .spawn(move || Followed::of(home.as_deref(), servo_home.as_deref(), user_config));
    *AHEAD.lock().unwrap_or_else(PoisonError::into_inner) =
        following.ok().map(|following| (began, following));
}

/// Paths with where they led a moment ago.
#[derive(Default)]
pub(crate) struct Followed(HashMap<PathBuf, Led>);

impl Followed {
    /// What was followed ahead, for one session.
    pub(crate) fn take() -> Self {
        let ahead = AHEAD.lock().unwrap_or_else(PoisonError::into_inner).take();
        ahead
            .filter(|(began, _)| began.elapsed() < STAYS)
            .and_then(|(_, following)| following.join().ok())
            .unwrap_or_default()
    }

    /// [`follow_links`], unless that was done for `path`.
    pub(crate) fn follow(&self, path: &Path) -> Led {
        let known = self.0.get(path).cloned();
        known.unwrap_or_else(|| follow_links(path))
    }

    pub(crate) fn of(
        home: Option<&Path>,
        servo_home: Option<&Path>,
        user_config: Option<PathBuf>,
    ) -> Self {
        let default_home = home.map(|home| home.join(SERVO_HOME_DIR));
        let servo_home = servo_home.or(default_home.as_deref());
        let mut paths = resolve_read_deny(home, &default_read_deny());
        if let Some(home) = home {
            let names = HOME_PROTECTED.iter().chain(HOME_WRITE_PROTECTED);
            paths.extend(names.chain([&SSH_DIR]).map(|name| home.join(name)));
        }
        if let Some(servo_home) = servo_home {
            let names = SERVO_HOME_PROTECTED.iter().chain(SERVO_HOME_READABLE);
            paths.extend(names.map(|name| servo_home.join(name)));
            paths.push(servo_home.to_path_buf());
        }
        let configs = servo_home.map(|home| home.join(CONFIG_FILE));
        let configs: Vec<PathBuf> = configs.into_iter().chain(user_config).collect();
        paths.extend(configs.iter().cloned());
        paths.extend(default_home);
        let mut followed = Self::default();
        for path in paths {
            followed.add(path);
        }
        // A write replaces what a link leads to, so the lock is beside that.
        for config in configs {
            let (config, _) = followed.follow(&config);
            followed.add(lock_beside(&config));
        }
        followed
    }

    fn add(&mut self, path: PathBuf) {
        let entry = self.0.entry(path);
        entry.or_insert_with_key(|path| follow_links(path));
    }
}
