//! What Servo made in its home, by name.
//!
//! `SERVO_HOME` can name any folder, a person's own home included, so a name that Servo
//! would not give is somebody else's and stays, also in a folder that Servo shares. So do
//! exported sessions, which have the names of their titles.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use servo_agent_plugin_sdk::{
    AUTOMATIONS_DIR, BROWSER_DIR, CACHE_DIR, CONFIG_FILE, DELETED_DIR, GRANTS_FILE, IMPORTS_FILE,
    KEPT_FILE, KEYBINDS_FILE, LOCK_SUFFIX, LOCKS_DIR, LOGS_DIR, NETWORK_DENIALS_FILE,
    PACKAGE_CACHE_DIR, PACKAGES_DATA_DIR, PACKAGES_DIR, PLUGIN_STATE_DIR, RUN_DIR, SERVO_HOME_DIR,
    SESSIONS_DIR, TRUST_FILE, TRUST_FILES_FILE, USAGE_DIR, WEB_DIR, WEB_PORTS_FILE,
    WIDGET_STATE_DIR, WIDGETS_DIR, WORKSPACES_FILE, WORKTREES_DIR,
};

use crate::automation::service::LOG_FILE;
use crate::host::{TOLD_FILE, newest};

/// The files right in the home.
const FILES: &[&str] = &[
    CONFIG_FILE,
    KEYBINDS_FILE,
    IMPORTS_FILE,
    TRUST_FILE,
    TRUST_FILES_FILE,
    GRANTS_FILE,
    WORKSPACES_FILE,
    SECRETS_INDEX,
    "history",
    "tips",
];

/// Where the names of the secrets are kept, which is in `~/.servo` also when `SERVO_HOME`
/// names another folder.
const SECRETS_INDEX: &str = "secrets-index.json";

/// A folder in the home, and which names in it are Servo's.
type Folder = (&'static str, fn(&str) -> bool);

const FOLDERS: &[Folder] = &[
    (SESSIONS_DIR, is_session),
    (DELETED_DIR, is_session),
    ("deleting", |name| {
        name == "lock" || name.split('.').any(is_session)
    }),
    ("programs", is_program),
    (LOCKS_DIR, |name| {
        name == "mcp"
            || name.strip_suffix(LOCK_SUFFIX).is_some_and(|name| {
                matches!(
                    name,
                    "update"
                        | "update-check"
                        | "usage"
                        | "automations"
                        | "automations-service"
                        | "automations-installing"
                        | "packages"
                        | "packages-update"
                        | "github"
                ) || is_hex(name, 64)
                    || name
                        .strip_prefix("workflows-")
                        .is_some_and(|shard| is_hex(shard, 2))
                    || (name.starts_with("package-")
                        && name
                            .rsplit_once('-')
                            .is_some_and(|(_, digest)| is_hex(digest, 64)))
            })
    }),
    // Memory and reflection keep theirs here.
    (PLUGIN_STATE_DIR, |name| {
        matches!(name, "memory" | "reflection")
    }),
    // The installed Agent Plugins, and what their programs saved.
    (PACKAGES_DIR, |name| {
        is_package(name) || name.starts_with(".new-") || of_any(name, &["packages.json"])
    }),
    (PACKAGES_DATA_DIR, is_package),
    ("auto-merge", |_| true),
    (USAGE_DIR, |name| name == KEPT_FILE),
    (PACKAGE_CACHE_DIR, |name| {
        matches!(
            name,
            "npm" | "pip" | "uv" | "go" | "go-build" | "bun" | "deno"
        )
    }),
    (CACHE_DIR, |name| {
        let files = [
            "storage.json",
            "storage.lock",
            "models-dev.json",
            "update.json",
            "agent-plugins.json",
            TOLD_FILE,
        ];
        matches!(name, "models" | "mcp" | "workflows") || of_any(name, &files)
    }),
    (LOGS_DIR, |name| {
        name == ".servo.log.lock"
            || name == "servo.log"
            || name == LOG_FILE
            || name.starts_with("servo.log.")
            || of_any(name, &[NETWORK_DENIALS_FILE])
    }),
    (RUN_DIR, |name| {
        let user = name.strip_prefix("servo-");
        matches!(
            name,
            "hosts" | "programs" | "teller.lock" | "browser.lock" | newest::FILE
        ) || user
            .is_some_and(|user| !user.is_empty() && user.bytes().all(|byte| byte.is_ascii_digit()))
    }),
    (AUTOMATIONS_DIR, |name| {
        // The owner's own, as their config is, with the log of each.
        matches!(name, "log" | "checks") || name.ends_with(".md") || of_any(name, &["state.json"])
    }),
    (WIDGETS_DIR, |name| {
        // The owner's own, with what an interrupted write left behind.
        name.bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.'))
    }),
    (WIDGET_STATE_DIR, |_| true),
    ("app", |name| name == "chats"),
    (BROWSER_DIR, |name| {
        matches!(name, "chromium" | "downloads" | "tabs") || of_any(name, &["cleared.json"])
    }),
    ("mcp", |name| name == "pids"),
    ("models", |name| name == "voice"),
    (WEB_DIR, |name| {
        name == "control.sock" || of_any(name, &["browsers.json", WEB_PORTS_FILE])
    }),
];

pub(crate) fn is_session(name: &str) -> bool {
    // How a session is named: 26 letters and digits that start with the time.
    name.len() == 26
        && name.starts_with(|first: char| ('0'..='7').contains(&first))
        && name
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
}

/// A name that an Agent Plugin can have.
fn is_package(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

fn is_hex(name: &str, digits: usize) -> bool {
    name.len() == digits && name.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// A copy of the program, as `0.20.0-0123456789abcdef`.
fn is_program(name: &str) -> bool {
    name.rsplit_once('-')
        .is_some_and(|(version, key)| version.contains('.') && is_hex(key, 16))
}

/// Whether `name` is one of `files`, the lock of one, or what an interrupted write to one
/// left behind.
fn of_any(name: &str, files: &[&str]) -> bool {
    files.iter().any(|file| {
        let stem = file.split('.').next().unwrap_or(file);
        let rest = |start: &str| name.strip_prefix(start);
        name == *file
            || rest(file) == Some(LOCK_SUFFIX)
            || rest(stem) == Some(LOCK_SUFFIX)
            || rest(".")
                .and_then(|name| name.strip_prefix(file))
                .is_some_and(is_temporary)
            || rest(file).is_some_and(is_temporary)
            || rest(stem).is_some_and(is_temporary)
    })
}

/// Whether `ending` is what a write in progress adds to a name.
fn is_temporary(ending: &str) -> bool {
    ending.starts_with(".tmp") || (ending.starts_with('.') && ending.ends_with(".tmp"))
}

/// What is in Servo's home.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Made {
    /// What Servo made, in the order of its names.
    pub(super) goes: Vec<PathBuf>,
    /// The folders of those, which go too once nothing else is in them.
    pub(super) folders: Vec<PathBuf>,
    /// What is not Servo's. The folder of worktrees is not named here.
    pub(super) stays: Vec<PathBuf>,
}

/// Add the index of secret names under `user`, the person's home folder, when the servo home
/// is another folder.
pub(super) fn with_secrets_index(made: &mut Made, home: &Path, user: &Path) -> io::Result<()> {
    let dot_servo = user.join(SERVO_HOME_DIR);
    if dot_servo == home {
        return Ok(());
    }
    let mut found = false;
    for (name, path, is_dir) in entries(&dot_servo)? {
        if !is_dir && of_any(&name, &[SECRETS_INDEX]) {
            made.goes.push(path);
            found = true;
        }
    }
    if found {
        made.folders.push(dot_servo);
    }
    Ok(())
}

/// Look at what `home` holds, which may not be there.
pub(super) fn read(home: &Path) -> io::Result<Made> {
    let mut made = Made::default();
    for (name, path, is_dir) in entries(home)? {
        let folder = FOLDERS.iter().find(|(folder, _)| *folder == name);
        match folder {
            Some((_, is_servos)) if is_dir => {
                for (name, path, _) in entries(&path)? {
                    match is_servos(&name) {
                        true => made.goes.push(path),
                        false => made.stays.push(path),
                    }
                }
                made.folders.push(path);
            }
            _ if name == WORKTREES_DIR && is_dir => {}
            _ if !is_dir && of_any(&name, FILES) => made.goes.push(path),
            _ => made.stays.push(path),
        }
    }
    Ok(made)
}

/// The names in `dir`, each with its path and whether it is a folder. A link is none.
fn entries(dir: &Path) -> io::Result<Vec<(String, PathBuf, bool)>> {
    let found = match fs::read_dir(dir) {
        Ok(found) => found,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut entries = found
        .map(|entry| {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            Ok((name, entry.path(), entry.file_type()?.is_dir()))
        })
        .collect::<io::Result<Vec<_>>>()?;
    entries.sort();
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use servo_agent_plugin_sdk::{SERVO_HOME_PROTECTED, SERVO_HOME_READABLE};

    use super::*;

    const ID: &str = "01KDFJ4Y7V8N3T5Q6R9SABCDEF";

    fn write(home: &Path, name: &str) {
        let path = home.join(name);
        fs::create_dir_all(path.parent().expect("a folder")).expect("its folder");
        fs::write(path, "x").expect("a file");
    }

    fn names(home: &Path, paths: &[PathBuf]) -> Vec<String> {
        let name = |path: &PathBuf| {
            path.strip_prefix(home)
                .map(|name| name.display().to_string())
        };
        paths
            .iter()
            .map(|path| name(path).expect("below the home"))
            .collect()
    }

    #[test]
    fn only_what_servo_names_goes() {
        let home = tempfile::tempdir().expect("a home");
        let home = home.path();
        let servos = [
            "cache/auto-mode-told",
            "cache/models/a.json",
            "cache/storage.lock",
            "cache/update.json",
            "config.json",
            "config.json.lock",
            "deleting/01KDFJ4Y7V8N3T5Q6R9SABCDEF.json",
            "history",
            "history.lock",
            "history.tmp4711",
            "locks/update.lock",
            "logs/servo.log.2026-12-27",
            "mcp/pids/1",
            "models/voice/model.bin",
            "programs/0.20.0-0123456789abcdef/servo",
            "run/hosts/a.json",
            "secrets-index.lock",
            "sessions/01KDFJ4Y7V8N3T5Q6R9SABCDEF/events.jsonl",
            "trust-files.json",
            "trust-files.json.lock",
            ".trust.json.12.3.tmp",
        ];
        let others = [
            "cache/pip/x",
            "config.json.backup",
            "exports/fix-the-login.md",
            "logs/other.log",
            "models/llama/x",
            "notes.txt",
            "programs/game-1/x",
            "run/dev.sock",
            "sessions/therapy/x",
            "skills/mine/SKILL.md",
        ];
        for name in servos.iter().chain(&others) {
            write(home, name);
        }
        let made = read(home).expect("a look");
        for name in &names(home, &made.goes) {
            assert!(
                servos.iter().any(|servo| servo.starts_with(name.as_str())),
                "{name}"
            );
        }
        for name in &names(home, &made.stays) {
            assert!(
                others.iter().any(|other| other.starts_with(name.as_str())),
                "{name}"
            );
        }
        assert_eq!(made.goes.len(), servos.len());
        assert_eq!(made.stays.len(), others.len());
    }

    #[cfg(unix)]
    #[test]
    fn what_a_link_leads_to_stays() {
        let (home, away) = (
            tempfile::tempdir().expect("a home"),
            tempfile::tempdir().expect("a folder"),
        );
        let target = away.path().join(ID);
        write(&target, "kept");
        fs::create_dir(home.path().join("sessions")).expect("a folder");
        let link = home.path().join("sessions").join(ID);
        std::os::unix::fs::symlink(&target, &link).expect("a link");
        std::os::unix::fs::symlink(away.path(), home.path().join("logs")).expect("a link");
        let made = read(home.path()).expect("a look");
        assert_eq!(names(home.path(), &made.stays), ["logs"]);
        for path in &made.goes {
            servo_agent_core::storage::remove(path).expect("a removal");
        }
        assert!(target.join("kept").exists());
        assert!(fs::symlink_metadata(&link).is_err());
    }

    #[test]
    fn a_home_that_is_not_there_has_nothing() {
        let made = read(Path::new("/nonexistent/servo")).expect("a look");
        assert_eq!(made, Made::default());
    }

    /// What the sandbox closes under the home is written by Servo, so `--data` knows it.
    #[test]
    fn every_entry_that_the_sandbox_closes_is_known() {
        // Names that are closed so that nobody puts them there.
        let written_by_nobody = ["secrets.json", "credentials.json"];
        for entry in SERVO_HOME_PROTECTED.iter().chain(SERVO_HOME_READABLE) {
            let top = entry.split('/').next().unwrap_or(entry);
            assert!(
                FILES.contains(&top)
                    || FOLDERS.iter().any(|(folder, _)| *folder == top)
                    || top == WORKTREES_DIR
                    || written_by_nobody.contains(&top),
                "{top}"
            );
        }
    }
}
