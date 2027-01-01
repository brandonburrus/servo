//! A terminal that goes on in the Servo that was installed since it started.
//!
//! It ends the process of its session, which has nothing to do then, and becomes the Servo
//! that is installed now, which opens the session again.

use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use servo_agent_core::ConfigOverride;
use servo_agent_plugin_sdk::SessionId;
use servo_agent_plugin_sdk::helpers::program::search_path_of;

use super::installed::{By, Installed};
use super::replace;
use super::version::Version;
use crate::app::Given;

/// Which file a program is.
type File = (u64, u64, u64, i64, i64);

fn file(program: &Path) -> Option<File> {
    let meta = fs::metadata(program).ok()?;
    let changed = (meta.mtime(), meta.mtime_nsec());
    Some((meta.dev(), meta.ino(), meta.len(), changed.0, changed.1))
}

/// A program, and what it was at the last look.
struct Seen {
    file: Option<File>,
    version: Option<Version>,
}

/// Where a terminal goes on, and with what.
struct Way {
    program: PathBuf,
    options: Vec<OsString>,
    seen: Mutex<Seen>,
}

#[derive(Default)]
pub(super) struct Moving {
    way: OnceLock<Option<Way>>,
    /// The session that is opened again once the terminal has ended, and by which version.
    chosen: OnceLock<(SessionId, Version)>,
    /// Whether the person was told that the session moves.
    said: AtomicBool,
}

impl Moving {
    /// Note which program is there, if the terminal that was started with `given` can go on in
    /// another one. Only the first call looks, which has to come before an update does.
    fn way(&self, installed: impl FnOnce() -> Option<Installed>, given: &Given) -> Option<&Way> {
        let way = self.way.get_or_init(|| {
            let installed = installed()?;
            // What a person builds is often in a folder that the commands of a session can
            // write, and nobody would have looked at what is started there.
            let here = std::env::current_dir().ok()?;
            if installed.by == By::Source || !is_out_of_reach(&installed.program, &here) {
                return None;
            }
            let seen = Seen {
                file: file(&installed.program),
                version: Version::running(),
            };
            Some(Way {
                options: options(given)?,
                program: installed.program,
                seen: Mutex::new(seen),
            })
        });
        way.as_ref()
    }
}

/// Whether no command that works in `here` can write the folder of `program`.
fn is_out_of_reach(program: &Path, here: &Path) -> bool {
    let folder = program.parent().unwrap_or(Path::new("/"));
    search_path_of(folder.as_os_str(), here) == folder.as_os_str()
}

/// The options that say `given` again, unless one cannot be said.
fn options(given: &Given) -> Option<Vec<OsString>> {
    let mut options = Vec::new();
    if given.simple {
        options.push("--simple".into());
    }
    for folder in Vec::<PathBuf>::from(given.plugins.clone()) {
        options.extend(["--plugin".into(), folder.into()]);
    }
    // The model of `-m` has no key, and a session keeps its own.
    for given in given.overrides.iter().filter(|given| !given.key.is_empty()) {
        let key: Vec<String> = given.key.iter().map(|part| quoted(part)).collect();
        let text = format!("{}={}", key.join("."), given.value);
        let read = ConfigOverride::parse(&text).ok()?;
        if (&read.key, &read.value) != (&given.key, &given.value) {
            return None;
        }
        options.extend(["-c".into(), text.into()]);
    }
    Some(options)
}

/// One segment of a key, which needs quotes when it holds a dot.
fn quoted(part: &str) -> String {
    match part.contains(['.', '[', '"', '=']) {
        true => format!("\"{part}\""),
        false => part.to_owned(),
    }
}

impl super::admin::Updates {
    fn way(&self) -> Option<&Way> {
        let installed = || {
            let outside = super::outside_a_session("servo update").is_ok();
            self.installed().ok().filter(|_| outside).cloned()
        };
        self.moving().way(installed, self.given())
    }

    /// Whether this terminal goes on in a Servo that is installed while it is open.
    pub(crate) fn can_move(&self) -> bool {
        self.way().is_some()
    }

    /// Whether the person has yet to be told that the session moves. They are from here on.
    pub(crate) fn says_that_it_moves(&self) -> bool {
        !self.moving().said.swap(true, Ordering::Relaxed)
    }

    /// The version that is installed now, if this terminal can go on in it.
    pub(crate) async fn there(&self) -> Option<Version> {
        let way = self.way()?;
        let seen = || way.seen.lock().unwrap_or_else(PoisonError::into_inner);
        let now = file(&way.program)?;
        {
            let seen = seen();
            if seen.file == Some(now) {
                return seen.version;
            }
        }
        // One that does not answer may not be whole yet, and is asked again.
        let version = replace::version_at(&way.program).await?;
        *seen() = Seen {
            file: Some(now),
            version: Some(version),
        };
        Some(version)
    }

    /// Open `session` in the Servo that is there now, once the terminal has ended.
    pub(crate) fn move_on(&self, session: SessionId) {
        let version = self.way().and_then(|way| {
            let seen = way.seen.lock().unwrap_or_else(PoisonError::into_inner);
            seen.version
        });
        if let Some(version) = version {
            let _ = self.moving().chosen.set((session, version));
        }
    }

    /// What opens the session that is to go on, and the version that it does that in.
    pub(crate) fn moves(&self) -> Option<(Command, Version)> {
        let (session, version) = self.moving().chosen.get()?;
        let way = self.way()?;
        let mut command = Command::new(&way.program);
        command.args(["session", "resume", session.as_str()]);
        command.args(&way.options);
        Some((command, *version))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn given(overrides: &[&str]) -> Given {
        let read = |text: &&str| ConfigOverride::parse(text).expect("an override");
        Given::from(overrides.iter().map(read).collect::<Vec<_>>())
    }

    #[test]
    fn what_the_terminal_was_started_with_is_said_again() {
        let mut given = given(&[
            "theme=dark",
            "models.\"gpt-4.1\".context_window=9",
            r#"sandbox.read_deny=["a b"]"#,
        ]);
        given.overrides.push(ConfigOverride::model_flag("a/b"));
        given.simple = true;
        given.plugins = vec![PathBuf::from("/a plugin")].into();
        let options = options(&given).expect("all of it can be said");
        let options: Vec<_> = options
            .iter()
            .map(|option| option.to_string_lossy())
            .collect();
        assert_eq!(
            options,
            [
                "--simple",
                "--plugin",
                "/a plugin",
                "-c",
                "theme=\"dark\"",
                "-c",
                "models.\"gpt-4.1\".context_window=9",
                "-c",
                r#"sandbox.read_deny=["a b"]"#,
            ]
        );
    }

    #[test]
    fn a_terminal_does_not_go_on_in_what_a_command_could_have_written() {
        let root = tempfile::tempdir().expect("a folder");
        let root = root.path().canonicalize().expect("its path");
        let (project, bin) = (root.join("project"), root.join("bin"));
        let build = project.join("target");
        for folder in [&build, &bin] {
            fs::create_dir_all(folder).expect("a folder");
        }
        let way = |folder: &Path, by: By| {
            let installed = Installed {
                program: folder.join("servo"),
                by,
            };
            is_out_of_reach(&installed.program, &project) && installed.by != By::Source
        };
        assert!(way(&bin, By::Release));
        assert!(!way(&bin, By::Source));
        assert!(!way(&build, By::Release));
    }
}
