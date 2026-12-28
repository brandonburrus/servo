//! Looks once a day whether there is a newer Servo or Agent Plugin, while a terminal is open.
//!
//! What was found is kept in a file in Servo's home, so that every terminal knows it and
//! none asks again. A look that fails says nothing. What it finds is installed when the
//! owner turned that on.

use std::fs::{self, File};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::admin::{Put, Updates, already};
use super::installed::By;
use super::outside_a_session;
use super::release::Releases;
use super::version::Version;
use crate::packages;

const DAY: u64 = 24 * 60 * 60;
/// How long the one request has.
const PATIENCE: Duration = Duration::from_secs(10);

/// What the last look found.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Looked {
    /// When it was tried, in seconds since 1970.
    tried: Option<u64>,
    /// The newest version at the last look that succeeded.
    found: Option<String>,
    /// When a terminal last showed a line about it.
    shown: Option<u64>,
}

fn file(home: &Path) -> PathBuf {
    home.join("cache").join("update.json")
}

pub(crate) fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |since| since.as_secs())
}

/// Whether a day went by since `then`. A time in the future counts as none, so that a
/// clock that was wrong once does not end the looking.
pub(crate) fn is_due(then: Option<u64>, now: u64) -> bool {
    then.and_then(|then| now.checked_sub(then))
        .is_none_or(|ago| ago >= DAY)
}

impl Looked {
    /// What `home` has, which is nothing when it does not read.
    pub(crate) fn read(home: &Path) -> Self {
        let text = fs::read(file(home)).unwrap_or_default();
        serde_json::from_slice(&text).unwrap_or_default()
    }

    /// The version that was found. Only one that is spelled as a release is.
    pub(crate) fn found(&self) -> Option<Version> {
        Version::parse(self.found.as_deref()?)
    }

    /// When the last look was.
    pub(crate) fn tried(&self) -> Option<jiff::Timestamp> {
        jiff::Timestamp::from_second(i64::try_from(self.tried?).ok()?).ok()
    }

    fn write(&self, home: &Path) -> io::Result<()> {
        write(&file(home), &serde_json::to_vec(self)?)
    }
}

/// Write `bytes` to `path` whole or not at all.
pub(crate) fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    let mut new = tempfile::Builder::new()
        .prefix(".new.")
        .suffix(".tmp")
        .tempfile_in(dir)?;
    new.write_all(bytes)?;
    new.persist(path).map_err(|error| error.error)?;
    Ok(())
}

/// The look of one terminal.
#[derive(Default)]
pub(crate) struct Daily {
    started: OnceLock<()>,
    lines: Arc<Mutex<Vec<String>>>,
}

impl Daily {
    /// The lines to show, once there are any, each once. The first call starts the looks,
    /// for Servo and for Agent Plugins, and none waits for them.
    pub(crate) fn news(&self, updates: &Arc<Updates>) -> Vec<String> {
        self.started.get_or_init(|| {
            for look in [look, look_for_packages] {
                let updates = Arc::clone(updates);
                let lines = Arc::clone(&self.lines);
                std::thread::spawn(move || {
                    let said = look(&updates);
                    let mut lines = lines.lock().unwrap_or_else(PoisonError::into_inner);
                    lines.extend(said);
                });
            }
        });
        let mut lines = self.lines.lock().unwrap_or_else(PoisonError::into_inner);
        std::mem::take(&mut lines)
    }
}

fn look_for_packages(updates: &Updates) -> Option<String> {
    packages::update::by_itself(updates.hosts().home(), updates.given())
}

fn look(updates: &Updates) -> Option<String> {
    let by = &updates.installed().ok()?.by;
    let command = match by {
        By::Source => return None,
        by => by.update_command(None)?,
    };
    let wanted = updates.wanted().ok()?;
    // In a session's own shell the program is not the one that is installed.
    let installs = wanted.auto && *by == By::Release && outside_a_session("servo update").is_ok();
    if !wanted.look && !installs {
        return None;
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    let ask = || {
        let asked = async { Releases::new().ok()?.newest().await.ok() };
        runtime.block_on(async { tokio::time::timeout(PATIENCE, asked).await.ok()? })
    };
    let found = found(updates.hosts().home(), Version::running()?, now(), ask)?;
    if !installs {
        return Some(format!("Servo {found} is available. Update with {command}"));
    }
    Some(match runtime.block_on(updates.put(found)) {
        Ok(Put::New) => format!("Servo was updated to {found}. Start servo again to use it"),
        Ok(Put::Already(there)) => already(there),
        Err(fail) => format!(
            "Servo {found} is available, but could not be installed: {}. Update with {command}",
            fail.problem()
        ),
    })
}

/// The version newer than `running` that is to be shown now. `ask` is called when the
/// last look is a day old, and what it finds is kept in `home`.
fn found(
    home: &Path,
    running: Version,
    now: u64,
    ask: impl FnOnce() -> Option<Version>,
) -> Option<Version> {
    // Another terminal that looks right now also says what it finds.
    let _lock = lock(home, "update-check.lock")?;
    let mut looked = Looked::read(home);
    if is_due(looked.tried, now) {
        looked.tried = Some(now);
        // Written first, so that a network that is down is also asked once a day.
        looked.write(home).ok()?;
        if let Some(version) = ask() {
            looked.found = Some(version.to_string());
            looked.write(home).ok()?;
        }
    }
    let found = looked.found().filter(|found| *found > running)?;
    if !is_due(looked.shown, now) {
        return None;
    }
    looked.shown = Some(now);
    looked.write(home).ok()?;
    Some(found)
}

/// The lock `name`, or `None` when another process has it.
pub(crate) fn lock(home: &Path, name: &str) -> Option<File> {
    let dir = home.join("locks");
    fs::create_dir_all(&dir).ok()?;
    let mut options = File::options();
    let options = options.write(true).create(true).truncate(false);
    let file = options.open(dir.join(name)).ok()?;
    file.try_lock().ok()?;
    Some(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOON: u64 = 1_800_000_000;

    fn version(text: &str) -> Version {
        Version::parse(text).expect("a version")
    }

    #[test]
    fn a_newer_version_is_asked_for_and_shown_once_a_day() {
        let home = tempfile::tempdir().expect("a home");
        let (old, new) = (version("0.20.0"), version("0.21.0"));
        let never = || panic!("it was asked for already");
        let first = found(home.path(), old, NOON, || Some(new));
        assert_eq!(first, Some(new));
        assert_eq!(found(home.path(), old, NOON + 1, never), None);
        assert_eq!(found(home.path(), old, NOON + DAY - 1, never), None);
        // Down a day later: what was found before is still true, and is said again.
        assert_eq!(found(home.path(), old, NOON + DAY, || None), Some(new));
        assert_eq!(found(home.path(), old, NOON + DAY + 1, never), None);
        // Updated since.
        assert_eq!(found(home.path(), new, NOON + 2 * DAY, || None), None);
    }

    #[test]
    fn a_failure_counts_as_a_look() {
        let home = tempfile::tempdir().expect("a home");
        let old = version("0.20.0");
        assert_eq!(found(home.path(), old, NOON, || None), None);
        let looked = Looked::read(home.path());
        assert_eq!((looked.tried, looked.found()), (Some(NOON), None));
        let again = found(home.path(), old, NOON + 1, || panic!("a second request"));
        assert_eq!(again, None);
    }

    #[test]
    fn a_time_in_the_future_and_a_broken_file_count_as_none() {
        let home = tempfile::tempdir().expect("a home");
        let (old, new) = (version("0.20.0"), version("0.21.0"));
        found(home.path(), old, NOON + 9 * DAY, || None);
        assert_eq!(found(home.path(), old, NOON, || Some(new)), Some(new));
        fs::write(file(home.path()), "{").expect("a broken file");
        assert_eq!(found(home.path(), old, NOON, || Some(new)), Some(new));
        fs::write(file(home.path()), r#"{"found":"9.9.9\u001b[2J"}"#).expect("a bad version");
        assert_eq!(found(home.path(), old, NOON, || None), None);
    }

    #[test]
    fn two_terminals_make_one_request() {
        let home = tempfile::tempdir().expect("a home");
        let (old, new) = (version("0.20.0"), version("0.21.0"));
        let first = found(home.path(), old, NOON, || {
            let second = found(home.path(), old, NOON, || panic!("a second request"));
            assert_eq!(second, None);
            Some(new)
        });
        assert_eq!(first, Some(new));
    }
}
