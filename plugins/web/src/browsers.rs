//! The browsers that were let in, and the file that keeps them.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use servo_agent_plugin_sdk::helpers::files::{self, FileLock};
use servo_agent_plugin_sdk::{DEFAULT_WEB_PORT, WEB_PORTS_FILE};

use crate::base64;
use crate::passkey::Passkey;
use crate::password::Password;

/// How many browsers can be signed in.
const MOST: usize = 100;
/// How long one is known that does not come, in seconds.
const FORGOTTEN: u64 = 90 * 24 * 60 * 60;
/// How exactly it is kept when a browser was last there, in seconds.
const EXACT: u64 = 60;
/// After how long without it a browser gives the passkey or the password again, in seconds.
pub(crate) const AWAY: u64 = 12 * 60 * 60;
/// How many wrong passwords in a row a browser is forgotten for.
const WRONG_MOST: u32 = 5;
const NAME_MOST: usize = 60;
/// The most bytes of a file here, far above what the most browsers need.
const FILE_MOST: u64 = 4 * 1024 * 1024;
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
    /// Whether it gave the password that is set now.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub has_passed: bool,
    /// The passkey that it is asked for when it comes back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passkey: Option<Passkey>,
    /// The wrong passwords it gave since the last right one.
    #[serde(default, skip_serializing_if = "is_none")]
    wrong: u32,
}

#[expect(clippy::trivially_copy_pass_by_ref, reason = "serde asks for this")]
fn is_none(count: &u32) -> bool {
    *count == 0
}

/// What a browser whose key is good has to give before it is let in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Wants {
    Password {
        /// How many it can try.
        left: u32,
        /// Whether it gave this one before and was away since.
        away: bool,
    },
    Passkey {
        passkey: Passkey,
        /// How many passwords it can try in its place, when there is one.
        left: Option<u32>,
    },
}

/// What became of a password that a browser gave.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tried {
    Right,
    /// It was wrong, and this many more can be tried.
    Wrong(u32),
    /// The browser is forgotten, or was before.
    Forgotten,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Kept {
    /// The ID of this Servo, which a browser signs for.
    servo: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    password: Option<Password>,
    browsers: Vec<Browser>,
}

/// All of them. Each change is in the file before it counts.
#[derive(Debug)]
pub struct Browsers {
    folder: PathBuf,
    _lock: FileLock,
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
    /// [`io::ErrorKind::TimedOut`] when another process has them open.
    pub fn open(folder: &Path) -> io::Result<Self> {
        make_folder(folder)?;
        let lock = files::lock(&folder.join(LOCK), Duration::ZERO)?;
        let kept = match files::read_json(&folder.join(FILE), FILE_MOST)? {
            Some(kept) => kept,
            None => {
                let browsers = Vec::new();
                let kept = Kept {
                    servo: id()?,
                    password: None,
                    browsers,
                };
                write(folder, FILE, &kept)?;
                kept
            }
        };
        let servo = kept.servo.clone();
        Ok(Self {
            folder: folder.to_owned(),
            _lock: lock,
            kept: Mutex::new(kept),
            servo,
        })
    }

    /// Write down that `port` belongs to the web interface, which is what the sandbox goes by.
    pub(crate) fn keep_port(&self, port: u16) -> io::Result<()> {
        let _one_at_a_time = self.kept();
        let ports = files::read_json(&self.folder.join(WEB_PORTS_FILE), FILE_MOST)?;
        let mut ports: Vec<u16> = ports.unwrap_or_default();
        if port == DEFAULT_WEB_PORT || ports.contains(&port) {
            return Ok(());
        }
        ports.push(port);
        write(&self.folder, WEB_PORTS_FILE, &ports)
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
            has_passed: false,
            passkey: None,
            wrong: 0,
        };
        self.change(|Kept { browsers, .. }| {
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
        self.change(|Kept { browsers, .. }| {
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
    pub fn forget(&self, id: &str) -> io::Result<BTreeSet<String>> {
        self.change(|Kept { browsers, .. }| Ok(without(browsers, id)))
    }

    /// Set the password, or take it away. Each browser is asked for a new one, and it answers
    /// how many there are.
    ///
    /// # Errors
    ///
    /// When the file cannot be written. Then nothing changes.
    pub fn set_password(&self, password: Option<Password>, now: SystemTime) -> io::Result<usize> {
        let now = seconds(now);
        self.change(|kept| {
            kept.password = password;
            for it in &mut kept.browsers {
                it.has_passed = false;
                it.wrong = 0;
            }
            Ok(kept.browsers.iter().filter(|it| is_known(it, now)).count())
        })
    }

    #[must_use]
    pub fn has_password(&self) -> bool {
        self.kept().password.is_some()
    }

    /// What `id` has to give before it is let in. One that `is_here` with another page is not away.
    pub(crate) fn asks(&self, id: &str, now: SystemTime, is_here: bool) -> Option<Wants> {
        let kept = self.kept();
        let it = kept.browsers.iter().find(|it| it.id == id)?;
        let is_away = !is_here && seconds(now) >= it.seen.saturating_add(AWAY);
        let left = kept
            .password
            .as_ref()
            .map(|_| WRONG_MOST.saturating_sub(it.wrong));
        match (left, &it.passkey) {
            // A password that is new to it is asked for itself.
            (Some(left), _) if !it.has_passed => Some(Wants::Password { left, away: false }),
            (left, Some(passkey)) => is_away.then(|| Wants::Passkey {
                passkey: passkey.clone(),
                left,
            }),
            (Some(left), None) => is_away.then_some(Wants::Password { left, away: true }),
            (None, None) => None,
        }
    }

    /// Have `id` be asked for `passkey` when it comes back, or for none. It answers whether it is
    /// still known.
    pub(crate) fn set_passkey(&self, id: &str, passkey: Option<Passkey>) -> io::Result<bool> {
        self.change(|Kept { browsers, .. }| {
            let found = browsers.iter_mut().find(|it| it.id == id);
            Ok(found.map(|it| it.passkey = passkey).is_some())
        })
    }

    /// Take `text` as the password that `id` gives. This keeps the processor busy for a moment.
    ///
    /// # Errors
    ///
    /// When the file cannot be written. Then it is as if nothing was tried, and it is not let in.
    pub(crate) fn tries(&self, id: &str, text: &str, now: SystemTime) -> io::Result<Tried> {
        // It counts as wrong before it is looked at, so that a browser gets no more tries by
        // giving many at once or by leaving.
        let (password, wrong) = self.change(|kept| {
            let Some(password) = kept.password.clone() else {
                return Ok((None, 0));
            };
            let found = kept.browsers.iter_mut().find(|it| it.id == id);
            let Some(it) = found.filter(|it| it.wrong < WRONG_MOST) else {
                return Ok((None, WRONG_MOST));
            };
            it.wrong += 1;
            Ok((Some(password), it.wrong))
        })?;
        let is_right = password.as_ref().map_or(wrong == 0, |it| it.is(text));
        let now = seconds(now);
        self.change(|kept| {
            // The password can be another one by now, or the browser gone.
            let is_same = kept.password == password || password.is_none();
            let Some(it) = kept.browsers.iter_mut().find(|it| it.id == id) else {
                return Ok(Tried::Forgotten);
            };
            if password.is_none() && it.passkey.is_some() {
                // It was taken away meanwhile, and the passkey is what is left to give.
                return Err(io::Error::other("there is no password any more"));
            }
            if is_right && is_same {
                it.has_passed = kept.password.is_some();
                it.wrong = 0;
                it.seen = it.seen.max(now);
                return Ok(Tried::Right);
            }
            if wrong < WRONG_MOST {
                return Ok(Tried::Wrong(WRONG_MOST - wrong));
            }
            without(&mut kept.browsers, id);
            Ok(Tried::Forgotten)
        })
    }

    /// Have `id` be one that gave the password and was last there at `seen`.
    #[cfg(test)]
    pub(crate) fn pretend(&self, id: &str, seen: SystemTime) {
        let done = self.change(|kept| {
            for it in kept.browsers.iter_mut().filter(|it| it.id == id) {
                (it.has_passed, it.seen) = (true, seconds(seen));
            }
            Ok(())
        });
        done.expect("written");
    }

    fn kept(&self) -> MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn change<T>(&self, change: impl FnOnce(&mut Kept) -> io::Result<T>) -> io::Result<T> {
        let mut kept = self.kept();
        let mut next = kept.clone();
        let done = change(&mut next)?;
        if next != *kept {
            write(&self.folder, FILE, &next)?;
            *kept = next;
        }
        Ok(done)
    }
}

/// Take `id` and all that it let in out of `browsers`, and answer their IDs.
fn without(browsers: &mut Vec<Browser>, id: &str) -> BTreeSet<String> {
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
    gone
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

/// 128 random bits, in letters and digits that can be typed after a command.
fn id() -> io::Result<String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(io::Error::other)?;
    Ok(format!("{:032x}", u128::from_be_bytes(bytes)))
}

fn make_folder(folder: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    files::private_dir(folder)?;
    // One that was there can have been open to others.
    fs::set_permissions(folder, fs::Permissions::from_mode(0o700))
}

/// Put `kept` in the place of a file, whole or not at all.
fn write(folder: &Path, name: &str, kept: &impl Serialize) -> io::Result<()> {
    files::replace(&folder.join(name), &serde_json::to_vec_pretty(kept)?)
}

#[cfg(test)]
mod tests {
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
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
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
    fn the_password_is_asked_for_again_after_twelve_hours_away() {
        let home = tempfile::tempdir().expect("a folder");
        let browsers = Browsers::open(home.path()).expect("a new one");
        let id = add(&browsers, "one", None);
        let hours = |count: u32| at(0) + Duration::from_secs(60 * 60) * count;
        let password_of = |away| Some(Wants::Password { left: 5, away });
        assert_eq!(browsers.asks(&id, hours(99), false), None);
        let password = || Some(Password::with("correct horse", 10).expect("random bytes"));
        assert_eq!(
            browsers
                .set_password(password(), hours(0))
                .expect("written"),
            1
        );
        assert_eq!(browsers.asks(&id, hours(0), false), password_of(false));
        let tried = |text, now| browsers.tries(&id, text, now).expect("written");
        assert_eq!(tried("no", hours(0)), Tried::Wrong(4));
        assert_eq!(tried("correct horse", hours(1)), Tried::Right);
        assert_eq!(browsers.asks(&id, hours(12), false), None);
        assert_eq!(browsers.asks(&id, hours(13), false), password_of(true));
        assert_eq!(browsers.asks(&id, hours(13), true), None, "a page is open");
        assert!(browsers.see(&id, hours(12)).expect("written"));
        assert_eq!(browsers.asks(&id, hours(23), false), None);
        // Another password is asked of everyone, also after a restart.
        browsers
            .set_password(password(), hours(12))
            .expect("written");
        drop(browsers);
        let browsers = Browsers::open(home.path()).expect("the same");
        assert_eq!(browsers.asks(&id, hours(12), false), password_of(false));
        for left in (1..5).rev() {
            let tried = browsers.tries(&id, "no", hours(12)).expect("written");
            assert_eq!(tried, Tried::Wrong(left));
        }
        let tried = |text| browsers.tries(&id, text, hours(12)).expect("written");
        assert_eq!(tried("no"), Tried::Forgotten);
        assert_eq!(tried("correct horse"), Tried::Forgotten);
        assert!(browsers.list(hours(12)).is_empty() && browsers.has_password());
    }

    #[test]
    fn a_passkey_is_asked_for_after_twelve_hours_away_in_place_of_the_password() {
        let home = tempfile::tempdir().expect("a folder");
        let browsers = Browsers::open(home.path()).expect("a new one");
        let (id, other) = (add(&browsers, "one", None), add(&browsers, "two", None));
        let hours = |count: u32| at(0) + Duration::from_secs(60 * 60) * count;
        let passkey: Passkey =
            serde_json::from_str(r#"{"id":"a","key":"b"}"#).expect("its own form");
        let wants = |left| {
            let passkey = passkey.clone();
            Some(Wants::Passkey { passkey, left })
        };
        assert!(
            browsers
                .set_passkey(&id, Some(passkey.clone()))
                .expect("written")
        );
        assert_eq!(browsers.asks(&id, hours(11), false), None);
        assert_eq!(browsers.asks(&id, hours(12), false), wants(None));
        assert_eq!(browsers.asks(&id, hours(12), true), None);
        assert_eq!(browsers.asks(&other, hours(99), false), None);

        // A password that is new is asked for itself, and later it can stand in.
        let password = Password::with("correct horse", 10).expect("random bytes");
        browsers
            .set_password(Some(password), hours(0))
            .expect("written");
        let asked = browsers.asks(&id, hours(12), false);
        assert_eq!(
            asked,
            Some(Wants::Password {
                left: 5,
                away: false
            })
        );
        let tried = browsers.tries(&id, "correct horse", hours(0));
        assert_eq!(tried.expect("written"), Tried::Right);
        drop(browsers);
        let browsers = Browsers::open(home.path()).expect("the same");
        assert_eq!(browsers.asks(&id, hours(12), false), wants(Some(5)));
        assert!(browsers.set_passkey(&id, None).expect("written"));
        let asked = browsers.asks(&id, hours(12), false);
        assert_eq!(
            asked,
            Some(Wants::Password {
                left: 5,
                away: true
            })
        );
        assert!(!browsers.set_passkey("nobody", None).expect("nothing"));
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

    #[test]
    fn a_port_that_was_chosen_is_kept_once() {
        let home = tempfile::tempdir().expect("a folder");
        let browsers =
            Browsers::open(&home.path().join(servo_agent_plugin_sdk::WEB_DIR)).expect("open");
        for port in [7612, DEFAULT_WEB_PORT, 7612, 7613] {
            browsers.keep_port(port).expect("written");
        }
        let kept = servo_agent_plugin_sdk::web_ports(Some(home.path()));
        assert_eq!(kept, [DEFAULT_WEB_PORT, 7612, 7613]);
    }
}
