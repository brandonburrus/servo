//! What put the running servo where it is, and so what updates or removes it.

use std::env;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use super::version::Version;
use crate::args::Fail;

/// How the start of a crate's line in Cargo's list of what it installed reads.
const LISTED: &str = "\"servo-agent ";

/// What the package of the Linux app has beside its `servo` in `bin`, and what updates both.
const UPDATER: &str = "lib/servo-agent-app/update";

static MARKED: AtomicBool = AtomicBool::new(cfg!(servo_release));

/// Take this build for a release binary. For tests.
pub(super) fn mark() {
    MARKED.store(true, Ordering::Relaxed);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum By {
    /// The install script, or a person who unpacked a release.
    Release,
    /// Cargo, with the folder to name with `--root` when it is not Cargo's own.
    Cargo { root: Option<PathBuf> },
    /// The package of the Linux app, which the system's package manager owns.
    Package,
    /// A build from source, or a copy of what Cargo installed.
    Source,
}

/// The program that runs, and what installed it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Installed {
    /// The file itself, with every link followed.
    pub(crate) program: PathBuf,
    pub(crate) by: By,
}

impl Installed {
    pub(crate) fn read() -> Result<Self, Fail> {
        let program = env::current_exe()
            .and_then(fs::canonicalize)
            .map_err(|error| {
                Fail::new(
                    format!("the servo that runs could not be found: {error}"),
                    "run it again from a new terminal",
                )
                .exiting(1)
            })?;
        let var = |name| env::var_os(name).filter(|value| !value.is_empty());
        let cargo = var("CARGO_HOME")
            .map(PathBuf::from)
            .or_else(|| Some(Path::new(&var("HOME")?).join(".cargo")));
        let by = by(&program, cargo.as_deref(), MARKED.load(Ordering::Relaxed));
        Ok(Self { program, by })
    }

    /// The folder the program is in.
    pub(crate) fn folder(&self) -> &Path {
        self.program.parent().unwrap_or(Path::new("/"))
    }
}

fn by(program: &Path, cargo: Option<&Path>, marked: bool) -> By {
    let root = program.parent().and_then(Path::parent);
    if let Some(root) = root
        && fs::read_to_string(root.join(".crates.toml"))
            .is_ok_and(|list| list.lines().any(|line| line.starts_with(LISTED)))
    {
        let own =
            cargo.is_some_and(|cargo| fs::canonicalize(cargo).is_ok_and(|cargo| cargo == root));
        return By::Cargo {
            root: (!own).then(|| root.to_path_buf()),
        };
    }
    if root.is_some_and(|root| program == root.join("bin/servo") && root.join(UPDATER).is_file()) {
        return By::Package;
    }
    match marked {
        true => By::Release,
        false => By::Source,
    }
}

impl By {
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::Release => "release",
            Self::Cargo { .. } => "cargo",
            Self::Package => "package",
            Self::Source => "source",
        }
    }

    /// The command that gets `version`, or the newest, for what a command updates.
    pub(crate) fn update_command(&self, version: Option<Version>) -> Option<String> {
        match self {
            Self::Release => Some("servo update".to_owned()),
            Self::Cargo { root } => {
                let mut command = "cargo install servo-agent --locked".to_owned();
                if let Some(version) = version {
                    command.push_str(&format!(" --version {version}"));
                }
                Some(command + &rooted(root.as_deref()))
            }
            Self::Package => Some(format!("sudo /usr/{UPDATER}")),
            Self::Source => None,
        }
    }

    /// The command that removes what Cargo or the package manager installed.
    pub(crate) fn uninstall_command(&self) -> Option<String> {
        match self {
            Self::Cargo { root } => {
                Some("cargo uninstall servo-agent".to_owned() + &rooted(root.as_deref()))
            }
            Self::Package => Some("sudo apt remove servo-agent-app".to_owned()),
            Self::Release | Self::Source => None,
        }
    }
}

fn rooted(root: Option<&Path>) -> String {
    root.map_or_else(String::new, |root| {
        format!(" --root {}", quoted(root.as_os_str()))
    })
}

/// `path` as a shell takes it.
fn quoted(path: &OsStr) -> String {
    let path = path.to_string_lossy();
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"/._-+@%:,".contains(&byte);
    match path.bytes().all(plain) {
        true => path.into_owned(),
        false => format!("'{}'", path.replace('\'', "'\\''")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str =
        "[v1]\n\"servo-agent 0.20.0 (registry+https://github.com/x)\" = [\"servo\"]\n";

    fn installed(list: Option<&str>) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("a folder");
        let root = dir.path().canonicalize().expect("its path");
        fs::create_dir(root.join("bin")).expect("a bin folder");
        if let Some(list) = list {
            fs::write(root.join(".crates.toml"), list).expect("a list");
        }
        (dir, root)
    }

    #[test]
    fn cargo_is_known_by_its_list_even_for_a_release_binary() {
        let (_dir, root) = installed(Some(LIST));
        let program = root.join("bin/servo");
        let found = by(&program, Some(&root), true);
        assert_eq!(found, By::Cargo { root: None });
        assert_eq!(
            found.update_command(Version::parse("0.21.0")).as_deref(),
            Some("cargo install servo-agent --locked --version 0.21.0")
        );
        let elsewhere = by(&program, None, false);
        let command = elsewhere.update_command(None).expect("a command");
        assert!(command.contains(&format!("--locked --root {}", root.display())));
        let command = elsewhere.uninstall_command().expect("a command");
        assert!(command.starts_with("cargo uninstall servo-agent --root "));
    }

    #[test]
    fn a_list_without_servo_is_not_an_install_of_it() {
        let other = LIST.replace("servo-agent", "servo-agent-core");
        for list in [None, Some(other.as_str())] {
            let (_dir, root) = installed(list);
            let program = root.join("bin/servo");
            assert_eq!(by(&program, None, true), By::Release);
            assert_eq!(by(&program, None, false), By::Source);
        }
    }

    #[test]
    fn the_servo_of_the_linux_app_is_its_package_s() {
        let (_dir, root) = installed(None);
        let program = root.join("bin/servo");
        fs::create_dir_all(root.join("lib/servo-agent-app")).unwrap();
        fs::write(root.join(UPDATER), "").unwrap();
        assert_eq!(by(&program, None, true), By::Package);
        // One that an owner put beside it is not.
        assert_eq!(by(&root.join("bin/other"), None, true), By::Release);
        assert_eq!(
            By::Package.update_command(None).as_deref(),
            Some("sudo /usr/lib/servo-agent-app/update")
        );
    }

    #[test]
    fn a_folder_is_quoted_when_a_shell_would_split_it() {
        assert_eq!(quoted(OsStr::new("/opt/a-b_1.0")), "/opt/a-b_1.0");
        assert_eq!(quoted(OsStr::new("/o p/it's")), "'/o p/it'\\''s'");
    }
}
