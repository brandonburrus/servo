//! Newer versions of the app's package. A program of the package installs them, which runs as root and takes
//! nothing from here. This only asks whether there is one, and starts that program.

use crate::{commands, servo::Servo};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::{AppHandle, Manager};

const UPDATER: &str = "/usr/lib/servo-agent-app/update";
const APP: &str = "/usr/bin/servo-app";
const DAY: u64 = 24 * 60 * 60;

/// What the last look found, and which version looked.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
struct Looked {
    at: u64,
    by: String,
    found: Option<String>,
}

impl Looked {
    /// Whether what it says still holds. A time in the future is a clock that was wrong.
    fn holds(&self, by: &str, now: u64) -> bool {
        self.by == by && self.at <= now && now - self.at < DAY
    }
}

/// What the `servo` of the package says to `arguments`. How it ends is not looked at, since a look that finds a
/// newer version ends with a code of its own.
fn says(servo: &Servo, arguments: &[&str]) -> Option<String> {
    let said = servo
        .command()
        .ok()?
        .args(arguments)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    let said = String::from_utf8_lossy(&said.stdout).trim().to_owned();
    (!said.is_empty()).then_some(said)
}

/// The newer version in what `servo update --check --json` says.
fn newer(said: &str) -> Option<String> {
    let said: Value = serde_json::from_str(said).ok()?;
    let is_newer = said["update_available"].as_bool()?;
    is_newer.then(|| said["latest"].as_str().map(str::to_owned))?
}

fn look(says: impl Fn(&[&str]) -> Option<String>, kept: &Path) -> Option<String> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    // The package may have been updated while the app runs, and then this is the new one.
    let by = says(&["--version"])?;
    let last = std::fs::read_to_string(kept)
        .ok()
        .and_then(|it| serde_json::from_str::<Looked>(&it).ok());
    if says(&["config", "get", "update.check", "--resolved"]).as_deref() == Some("false") {
        return None;
    }
    if let Some(last) = last.filter(|it| it.holds(&by, now)) {
        return last.found;
    }
    let mut looked = Looked {
        at: now,
        by,
        found: None,
    };
    let keep = |it: &Looked| commands::keep(kept, &serde_json::to_string(it).unwrap_or_default());
    // Written first, so that a network that is down is also asked once a day.
    keep(&looked).ok()?;
    looked.found = newer(&says(&["update", "--check", "--json"])?);
    keep(&looked).ok()?;
    looked.found
}

/// The newer version of the app, which is looked for once a day. None for an app that is no package.
#[tauri::command]
pub async fn update_found(app: AppHandle) -> Option<String> {
    let is_package = std::env::current_exe().is_ok_and(|it| it.starts_with("/usr/bin"));
    if !is_package || !Path::new(UPDATER).is_file() {
        return None;
    }
    let kept: PathBuf = app.path().app_data_dir().ok()?.join("update.json");
    let looks = move || {
        let servo = app.state::<Servo>();
        look(|arguments| says(&servo, arguments), &kept)
    };
    tauri::async_runtime::spawn_blocking(looks).await.ok()?
}

/// Ask for the administrator's password and install the newest version. It says whether the owner went on with it.
#[tauri::command]
pub async fn update_install() -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(install)
        .await
        .map_err(|error| error.to_string())?
}

fn install() -> Result<bool, String> {
    let by_hand = || format!("The password can’t be asked for here. Run: sudo {UPDATER}");
    // Without a window of the desktop it would ask in the terminal that the app was started from.
    let said = Command::new("pkexec")
        .args(["--disable-internal-agent", UPDATER])
        .stdin(Stdio::null())
        .output()
        .map_err(|_| by_hand())?;
    match said.status.code() {
        Some(0) => Ok(true),
        // The owner closed the window that asks.
        Some(126) => Ok(false),
        Some(127) => {
            // It ends alike where nothing can ask, and where the password was wrong.
            let is_refused = String::from_utf8_lossy(&said.stderr).contains("Not authorized");
            Err(if is_refused {
                "The password was not accepted".into()
            } else {
                by_hand()
            })
        }
        _ => Err(reason(&String::from_utf8_lossy(&said.stderr))),
    }
}

/// The updater says last why it stopped, and `apt` says before that what was wrong.
fn reason(said: &str) -> String {
    let last = said.lines().rev().find(|it| !it.trim().is_empty());
    let last = last.unwrap_or("The update was not installed");
    match said.lines().find_map(|it| it.strip_prefix("E: ")) {
        Some(cause) => format!("{last}: {cause}"),
        None => last.to_owned(),
    }
}

static AGAIN: AtomicBool = AtomicBool::new(false);

/// Start the app once more when it ends, which the page sees to next.
#[tauri::command]
pub async fn start_again() {
    AGAIN.store(true, Ordering::Relaxed);
}

/// The new version takes the place of this process, so its name on the bus is free before the new one asks for it.
pub fn end() {
    if AGAIN.load(Ordering::Relaxed) {
        let error = Command::new(APP).exec();
        eprintln!("the new version does not start: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_look_holds_for_a_day_and_for_the_version_that_looked() {
        let last = Looked {
            at: 1_000_000,
            by: "1.0.0".into(),
            found: Some("1.1.0".into()),
        };
        assert!(last.holds("1.0.0", 1_000_000 + DAY - 1));
        assert!(!last.holds("1.0.0", 1_000_000 + DAY));
        assert!(!last.holds("1.0.0", 999_999));
        assert!(!last.holds("1.1.0", 1_000_001));
    }

    #[test]
    fn it_looks_once_a_day_unless_the_owner_turned_that_off() {
        let folder = std::env::temp_dir().join(format!("servo-updates-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let (kept, looks) = (folder.join("update.json"), std::cell::Cell::new(0));
        let found = |version: &'static str, checks: &'static str| {
            let says = |arguments: &[&str]| match arguments[0] {
                "--version" => Some(version.to_owned()),
                "config" => Some(checks.to_owned()),
                _ => {
                    looks.set(looks.get() + 1);
                    Some(r#"{"latest":"1.1.0","update_available":true}"#.to_owned())
                }
            };
            look(says, &kept)
        };
        assert_eq!(found("1.0.0", "false"), None);
        assert_eq!(looks.get(), 0);
        for _ in 0..2 {
            assert_eq!(found("1.0.0", "true").as_deref(), Some("1.1.0"));
        }
        assert_eq!(looks.get(), 1);
        found("1.1.0", "true");
        assert_eq!(looks.get(), 2);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn only_a_newer_version_is_one() {
        let said =
            |is| format!(r#"{{"current":"1.0.0","latest":"1.1.0","update_available":{is}}}"#);
        assert_eq!(newer(&said(true)).as_deref(), Some("1.1.0"));
        assert_eq!(newer(&said(false)), None);
        assert_eq!(newer("no network"), None);
    }

    #[test]
    fn the_reason_is_the_last_that_was_said() {
        assert_eq!(
            reason("E: busy\nE: more\napt did not install it\n\n"),
            "apt did not install it: busy"
        );
        assert_eq!(reason(""), "The update was not installed");
    }
}
