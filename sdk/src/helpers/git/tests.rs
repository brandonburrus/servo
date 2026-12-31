use std::fs;
use std::os::unix::fs::PermissionsExt as _;

use super::*;

const LIMITS: Duration = Duration::from_secs(30);

fn git(folder: &Path, args: &[&str]) -> Ran {
    let git = HostGit::at(folder)
        .alone()
        .with_setting("user.name=a")
        .with_setting("user.email=a@example.com");
    let ran = git.run(args, b"", Limits::new(LIMITS)).expect("git");
    assert!(
        ran.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&ran.stderr)
    );
    ran
}

#[test]
fn a_repository_inside_the_folder_runs_nothing() {
    let temp = tempfile::tempdir().expect("temp");
    let base = temp.path().canonicalize().expect("path");
    let (work, inner, mark) = (
        base.join("work"),
        base.join("work/inner"),
        base.join("mark"),
    );
    fs::create_dir_all(&inner).expect("folders");
    let program = base.join("watcher");
    fs::write(&program, format!("#!/bin/sh\ntouch '{}'\n", mark.display())).expect("script");
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).expect("mode");
    for folder in [&work, &inner] {
        git(folder, &["init", "--quiet"]);
        git(folder, &["commit", "--quiet", "--allow-empty", "-m", "one"]);
        let program = program.to_str().expect("text");
        git(folder, &["config", "core.fsmonitor", program]);
    }
    git(&work, &["add", "-A"]);
    // The entry of the inner repository is in the index now, and git looks into it.
    git(&work, &["add", "-A"]);
    git(&work, &["status", "--porcelain"]);
    assert!(!mark.exists());
}

#[test]
fn the_folder_alone_says_which_repository_is_meant() {
    let temp = tempfile::tempdir().expect("temp");
    let command = HostGit::at(temp.path())
        .with_setting("a.b=c")
        .command(["status"])
        .expect("git");
    let args: Vec<_> = command.get_args().collect();
    assert_eq!(args[..2], [OsStr::new("-C"), temp.path().as_os_str()]);
    assert_eq!(args[args.len() - 3..], ["-c", "a.b=c", "status"]);
    assert!(Path::new(command.get_program()).is_absolute());
    let env: Vec<_> = command.get_envs().collect();
    assert!(env.contains(&(OsStr::new("GIT_ALLOW_PROTOCOL"), Some(OsStr::new("")))));
    let missing = HostGit::at(&temp.path().join("none"));
    let ran = missing
        .run(["status"], b"", Limits::new(LIMITS))
        .expect("git runs");
    assert!(!ran.success());
}
