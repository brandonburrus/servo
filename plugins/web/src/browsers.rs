//! The browsers that were let in, and the file that keeps them.

use std::collections::BTreeSet;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::base64;

/// How many browsers can be signed in.
const MOST: usize = 100;
/// How long one is known that does not come, in seconds.
const FORGOTTEN: u64 = 90 * 24 * 60 * 60;
/// How exactly it is kept when a browser was last there, in seconds.
const EXACT: u64 = 60;
const NAME_MOST: usize = 60;
const FILE: &str = "browsers.json";
/// Held for as long as the browsers are open, since another process would write over them.
const LOCK: &str = "browsers.json.lock";

/// A browser that was let in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Browser {
    pub id: String,
    /// What it calls itself, such as `Safari on iPhone`. It is only told, never believed.
    pub name: String,
    /// The public half of its key.
    pub key: String,
    /// The one address that the key is good for.
    pub address: String,
    /// The browser that let it in, and nobody when it was a terminal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// When it was let in and last there, in seconds since 1970.
    pub since: u64,
    pub seen: u64,
}

#[derive(Debug, Serialize, Deserialize)]
struct Kept {
    /// The ID of this Servo, which a browser signs for.
    servo: String,
    browsers: Vec<Browser>,
}

/// All of them. Each change is in the file before it counts.
#[derive(Debug)]
pub struct Browsers {
    folder: PathBuf,
    _lock: File,
    kept: Mutex<Kept>,
    servo: String,
}

impl Browsers {
    /// Read those in `folder`, which is made if it is not there.
    ///
    /// # Errors
    ///
    /// When the folder cannot be made, or the file cannot be read or is not one of these. It
    /// is never replaced by an empty one, which would sign everyone out without a word. It is
    /// [`io::ErrorKind::WouldBlock`] when another process has them open.
    pub fn open(folder: &Path) -> io::Result<Self> {
        make_folder(folder)?;
        let lock = lock(&folder.join(LOCK))?;
        let kept = match fs::read(folder.join(FILE)) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::from)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let browsers = Vec::new();
                let kept = Kept {
                    servo: id()?,
                    browsers,
                };
                write(folder, &kept)?;
                kept
            }
            Err(error) => return Err(error),
        };
        let servo = kept.servo.clone();
        Ok(Self {
            folder: folder.to_owned(),
            _lock: lock,
            kept: Mutex::new(kept),
            servo,
        })
    }

    /// The ID of this Servo.
    #[must_use]
    pub fn servo(&self) -> &str {
        &self.servo
    }

    /// Those that are still known.
    #[must_use]
    pub fn list(&self, now: SystemTime) -> Vec<Browser> {
        let now = seconds(now);
        let kept = self.kept();
        kept.browsers
            .iter()
            .filter(|it| is_known(it, now))
            .cloned()
            .collect()
    }

    pub(crate) fn find(&self, id: &str, now: SystemTime) -> Option<Browser> {
        let now = seconds(now);
        let kept = self.kept();
        kept.browsers
            .iter()
            .find(|it| it.id == id && is_known(it, now))
            .cloned()
    }

    /// Let a browser in for good.
    pub(crate) fn add(
        &self,
        name: &str,
        key: &[u8],
        address: &str,
        by: Option<String>,
        now: SystemTime,
    ) -> io::Result<Browser> {
        let now = seconds(now);
        let browser = Browser {
            id: id()?,
            name: name_of(name),
            key: base64::encode(key),
            address: address.to_owned(),
            by,
            since: now,
            seen: now,
        };
        self.change(|browsers| {
            browsers.retain(|it| is_known(it, now));
            if let Some(by) = &browser.by
                && !browsers.iter().any(|it| it.id == *by)
            {
                return Err(io::Error::other("the browser that let it in is gone"));
            }
            if browsers.len() >= MOST {
                return Err(io::Error::other(format!("{MOST} browsers are signed in")));
            }
            browsers.push(browser.clone());
            Ok(())
        })?;
        Ok(browser)
    }

    /// Say that `id` is there now. It answers whether it is still known.
    pub(crate) fn see(&self, id: &str, now: SystemTime) -> io::Result<bool> {
        let now = seconds(now);
        match self
            .kept()
            .browsers
            .iter()
            .find(|it| it.id == id && is_known(it, now))
        {
            None => return Ok(false),
            // Phones come and go all the time, and each write waits for the disk.
            Some(it) if now < it.seen.saturating_add(EXACT) => return Ok(true),
            Some(_) => {}
        }
        self.change(|browsers| {
            let found = browsers.iter_mut().find(|it| it.id == id);
            Ok(found.map(|it| it.seen = it.seen.max(now)).is_some())
        })
    }

    /// Forget `id` and all that it let in, or whoever had it could stay as a second one. It
    /// answers the IDs that are gone.
    ///
    /// # Errors
    ///
    /// When the file cannot be written. Then nothing is forgotten.
    pub(crate) fn forget(&self, id: &str) -> io::Result<BTreeSet<String>> {
        self.change(|browsers| {
            let mut gone = BTreeSet::new();
            if browsers.iter().any(|it| it.id == id) {
                gone.insert(id.to_owned());
            }
            loop {
                let more: Vec<String> = browsers
                    .iter()
                    .filter(|it| !gone.contains(&it.id))
                    .filter(|it| it.by.as_ref().is_some_and(|by| gone.contains(by)))
                    .map(|it| it.id.clone())
                    .collect();
                if more.is_empty() {
                    break;
                }
                gone.extend(more);
            }
            browsers.retain(|it| !gone.contains(&it.id));
            Ok(gone)
        })
    }

    fn kept(&self) -> MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn change<T>(&self, change: impl FnOnce(&mut Vec<Browser>) -> io::Result<T>) -> io::Result<T> {
        let mut kept = self.kept();
        let mut browsers = kept.browsers.clone();
        let done = change(&mut browsers)?;
        if browsers != kept.browsers {
            let next = Kept {
                servo: self.servo.clone(),
                browsers,
            };
            write(&self.folder, &next)?;
            *kept = next;
        }
        Ok(done)
    }
}

fn is_known(browser: &Browser, now: u64) -> bool {
    now < browser.seen.saturating_add(FORGOTTEN)
}

fn seconds(now: SystemTime) -> u64 {
    now.duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// What a browser says it is, as one line that can be shown in a terminal.
fn name_of(said: &str) -> String {
    let plain: String = said
        .chars()
        .filter(|it| it.is_ascii_graphic() || *it == ' ')
        .take(NAME_MOST)
        .collect();
    match plain.trim() {
        "" => "A browser".to_owned(),
        name => name.to_owned(),
    }
}

/// 128 random bits.
fn id() -> io::Result<String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(io::Error::other)?;
    Ok(base64::encode(&bytes))
}

#[cfg(unix)]
fn make_folder(folder: &Path) -> io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)?;
    // One that was there can have been open to others.
    fs::set_permissions(folder, fs::Permissions::from_mode(0o700))
}

#[cfg(not(unix))]
fn make_folder(folder: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).create(folder)
}

fn lock(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(false);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options.open(path)?;
    file.try_lock()?;
    Ok(file)
}

fn create(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

/// Put `kept` in the place of the file, whole or not at all.
fn write(folder: &Path, kept: &Kept) -> io::Result<()> {
    let next = folder.join(format!("{FILE}.tmp{}", id()?));
    let written = create(&next).and_then(|mut file| {
        file.write_all(&serde_json::to_vec_pretty(kept)?)?;
        file.sync_all()?;
        fs::rename(&next, folder.join(FILE))
    });
    if written.is_err() {
        let _ = fs::remove_file(&next);
    }
    written
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    const DAY: Duration = Duration::from_secs(24 * 60 * 60);

    fn at(days: u32) -> SystemTime {
        UNIX_EPOCH + DAY * 20_000 + DAY * days
    }

    fn add(browsers: &Browsers, name: &str, by: Option<&str>) -> String {
        let added = browsers.add(name, &[4; 65], "a", by.map(str::to_owned), at(0));
        added.expect("room").id
    }

    #[test]
    fn they_are_there_after_a_restart_and_closed_to_others() {
        let home = tempfile::tempdir().expect("a folder");
        let folder = home.path().join("web");
        let browsers = Browsers::open(&folder).expect("a new one");
        let id = add(&browsers, "Safari on iPhone", None);
        let known = browsers.list(at(0));
        let servo = browsers.servo().to_owned();
        let error = Browsers::open(&folder).expect_err("they are open already");
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        drop(browsers);
        let again = Browsers::open(&folder).expect("the same");
        assert_eq!(again.servo(), servo);
        assert_eq!(again.list(at(0)), known);
        assert_eq!(
            again.find(&id, at(0)).expect("known").name,
            "Safari on iPhone"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode =
                |path: &Path| fs::metadata(path).expect("there").permissions().mode() & 0o777;
            assert_eq!(mode(&folder), 0o700);
            assert_eq!(mode(&folder.join(FILE)), 0o600);
        }
        // The file and its lock, and nothing that a write left.
        assert_eq!(fs::read_dir(&folder).expect("readable").count(), 2);
    }

    #[test]
    fn a_file_that_is_broken_is_left_alone() {
        let home = tempfile::tempdir().expect("a folder");
        fs::write(home.path().join(FILE), "{").expect("written");
        Browsers::open(home.path()).expect_err("it is no list");
        assert_eq!(fs::read(home.path().join(FILE)).expect("there"), b"{");
    }

    #[test]
    fn forgetting_one_forgets_those_it_let_in() {
        let home = tempfile::tempdir().expect("a folder");
        let browsers = Browsers::open(home.path()).expect("a new one");
        let one = add(&browsers, "one", None);
        let two = add(&browsers, "two", Some(&one));
        let three = add(&browsers, "three", Some(&two));
        let other = add(&browsers, "other", None);
        assert_eq!(
            browsers.forget(&one).expect("written"),
            BTreeSet::from([one.clone(), two, three])
        );
        let left: Vec<String> = browsers.list(at(0)).into_iter().map(|it| it.id).collect();
        assert_eq!(left, [other]);
        assert!(browsers.forget(&one).expect("nothing to do").is_empty());
        let late = browsers.add("late", &[], "a", Some(one), at(0));
        late.expect_err("who let it in is gone");
    }

    #[test]
    fn one_that_stays_away_is_forgotten() {
        let home = tempfile::tempdir().expect("a folder");
        let browsers = Browsers::open(home.path()).expect("a new one");
        let id = add(&browsers, "one", None);
        assert!(browsers.see(&id, at(80)).expect("written"));
        assert!(browsers.find(&id, at(169)).is_some());
        assert!(browsers.find(&id, at(170)).is_none());
        assert!(!browsers.see(&id, at(170)).expect("nothing written"));
        assert!(browsers.list(at(170)).is_empty());
    }

    #[test]
    fn there_is_an_end_to_how_many() {
        let home = tempfile::tempdir().expect("a folder");
        let browsers = Browsers::open(home.path()).expect("a new one");
        for _ in 0..MOST {
            add(&browsers, "one", None);
        }
        browsers
            .add("more", &[], "a", None, at(0))
            .expect_err("it is full");
        // Those that are forgotten make room.
        browsers.add("more", &[], "a", None, at(90)).expect("room");
        assert_eq!(browsers.list(at(90)).len(), 1);
    }

    #[test]
    fn a_name_is_one_plain_line() {
        assert_eq!(
            name_of(" Safari\u{1b}[31m on\niPhone\u{202e} "),
            "Safari[31m oniPhone"
        );
        assert_eq!(name_of("\u{7}"), "A browser");
        assert_eq!(name_of(&"x".repeat(500)).len(), NAME_MOST);
    }
}
