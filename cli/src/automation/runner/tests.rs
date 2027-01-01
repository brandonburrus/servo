use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};

use servo_agent_core::sha256_hex;
use servo_agent_plugin_sdk::Runner;

use super::{brewed, current, find, needs};

struct Place {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

impl Place {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("a folder");
        let root = fs::canonicalize(dir.path()).expect("a path");
        Self { _dir: dir, root }
    }

    fn program(&self, name: &str, text: &str) -> PathBuf {
        let path = self.root.join(name);
        fs::create_dir_all(path.parent().expect("a folder")).expect("made");
        fs::write(&path, text).expect("written");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("a mode");
        path
    }

    fn find(&self, line: &str, path: &[&Path]) -> Result<Runner, String> {
        let path = std::env::join_paths(path).expect("a path");
        find(
            line,
            &self.root.join("work"),
            &self.root.join("servo"),
            &path,
        )
    }
}

/// The Python of this machine, outside of every folder that a command can write.
fn python() -> Option<Runner> {
    let place = Place::new();
    let path: OsString = std::env::var_os("PATH")?;
    find(
        "/usr/bin/env python3",
        &place.root,
        &place.root.join("servo"),
        &path,
    )
    .ok()
}

#[test]
fn a_program_is_followed_to_where_it_is() {
    let Some(runner) = python() else { return };
    assert!(runner.program.is_absolute());
    assert_eq!(
        fs::canonicalize(&runner.program).as_ref().ok(),
        Some(&runner.program)
    );
    assert!(runner.package.is_some() || runner.sha256.is_some());
    assert_eq!(current(&runner).as_ref(), Ok(&runner.program));

    let needs = needs(&runner.program).expect("what it needs");
    assert!(needs.reads.contains(&runner.program));
    let library = |path: &PathBuf| path.join("json/__init__.py").is_file();
    assert!(needs.reads.iter().any(library), "{needs:?}");
    assert!(
        needs
            .closed
            .iter()
            .any(|path| path.ends_with("site-packages")),
        "{needs:?}"
    );
}

#[test]
fn a_first_line_that_names_no_interpreter_is_refused() {
    let place = Place::new();
    let empty = place.root.join("empty");
    for (line, why) in [
        ("", "names no program"),
        ("/usr/bin/env", "no program after env"),
        ("/usr/bin/env -i python3", "no program after env"),
        ("/usr/bin/env A=1 python3", "no program after env"),
        ("/usr/bin/env python3", "not on your PATH"),
        ("python3", "no whole path"),
        ("/bin/sh", "use Python or Node"),
        ("/usr/bin/python-config", "use Python or Node"),
    ] {
        let said = place.find(line, &[&empty]).expect_err(line);
        assert!(said.contains(why), "{line}: {said}");
    }
}

/// It is not even started, which is what would do the harm.
#[test]
fn a_program_that_a_command_could_have_written_is_refused() {
    let place = Place::new();
    let ran = place.root.join("ran");
    let text = format!("#!/bin/sh\ntouch {}\n", ran.display());
    for folder in ["work/bin", "servo", "elsewhere"] {
        // The folder for temporary files, which holds all of them here, is one of those.
        let program = place.program(&format!("{folder}/python3"), &text);
        let said = place.find(
            "/usr/bin/env python3",
            &[program.parent().expect("a folder")],
        );
        let said = said.expect_err(folder);
        assert!(said.contains("which commands can write"), "{said}");
        let line = program.to_str().expect("text");
        assert!(place.find(line, &[]).is_err());
    }
    assert!(!ran.exists());
}

#[test]
fn an_upgrade_of_a_homebrew_package_is_the_same_program() {
    let place = Place::new();
    let cellar = |version: &str| format!("brew/Cellar/python@3.14/{version}/bin/python3.14");
    let old = place.program(&cellar("3.14.1"), "old");
    fs::create_dir_all(place.root.join("brew/opt")).expect("made");
    let in_use = place.root.join("brew/opt/python@3.14");
    symlink("../Cellar/python@3.14/3.14.1", &in_use).expect("a link");
    let (prefix, package, rest) = brewed(&old).expect("from Homebrew");
    assert_eq!(prefix, place.root.join("brew"));
    assert_eq!(
        (package.as_str(), rest.as_path()),
        ("python@3.14", Path::new("bin/python3.14"))
    );
    let runner = Runner::new(&old).with_package(Some(package));
    assert_eq!(current(&runner).as_ref(), Ok(&old));

    let new = place.program(&cellar("3.14.2"), "new");
    fs::remove_file(&in_use).expect("removed");
    symlink("../Cellar/python@3.14/3.14.2", &in_use).expect("a link");
    assert_eq!(current(&runner).as_ref(), Ok(&new));
    fs::remove_dir_all(place.root.join("brew/Cellar/python@3.14/3.14.1")).expect("removed");
    assert_eq!(current(&runner).as_ref(), Ok(&new));

    // Another package in its place is another program.
    let other = place.program("brew/Cellar/python@3.15/3.15.0/bin/python3.14", "other");
    fs::remove_file(&in_use).expect("removed");
    symlink("../Cellar/python@3.15/3.15.0", &in_use).expect("a link");
    assert!(other.exists() && current(&runner).is_err());
}

#[test]
fn another_program_in_the_same_place_is_another() {
    let place = Place::new();
    let program = place.program("bin/node", "one");
    let runner = Runner::new(&program).with_sha256(Some(sha256_hex(b"one")));
    assert_eq!(current(&runner).as_ref(), Ok(&program));
    place.program("bin/node", "two");
    assert!(
        current(&runner)
            .expect_err("changed")
            .contains("another version")
    );
    fs::remove_file(&program).expect("removed");
    symlink("/bin/sh", &program).expect("a link");
    assert!(current(&runner).is_err());
}
