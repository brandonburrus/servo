use super::*;

#[test]
fn git_directories_and_project_files_are_found_below_a_workspace() {
    let dir = tempfile::tempdir().expect("folder");
    let root = dir.path();
    for file in [
        ".git/HEAD",
        ".servo.json",
        "a/b/.git",
        "a/.mcp.json",
        "a/x.servo.json",
        "bare.git/HEAD",
        "c/.zed/settings.json",
        "c/settings.json",
        "d/.cursor/mcp.json",
        "d/.cursor/rules/mcp.json",
        "node_modules/x/.servo.json",
    ] {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        std::fs::write(path, "").expect("file");
    }
    let mut below = Below::of(root);
    below.git.sort();
    below.project_files.sort();
    let at =
        |names: &[&str]| -> Vec<PathBuf> { names.iter().map(|name| root.join(name)).collect() };
    assert_eq!(below.git, at(&[".git", "a/b/.git", "bare.git"]));
    let files = [
        ".servo.json",
        "a/.mcp.json",
        "c/.zed/settings.json",
        "d/.cursor/mcp.json",
    ];
    assert_eq!(below.project_files, at(&files));
}

/// Make `file` as old as one that stays.
fn age(file: &Path) {
    let made = std::process::Command::new("touch")
        .args(["-d", "1 hour ago"])
        .arg(file)
        .status();
    assert!(made.expect("touch runs").success());
}

/// Its files come and go between the look at them and the mounts of bubblewrap.
#[test]
fn a_worktree_is_in_the_making_until_git_and_servo_are_done_with_it() {
    let dir = tempfile::tempdir().expect("folder");
    let entry = dir.path();
    let write = |name: &str, text: &str| std::fs::write(entry.join(name), text).expect("file");

    write("locked", "");
    age(&entry.join("locked"));
    assert_eq!(lasting_lock(entry), None, "git has only begun");
    write("gitdir", "/a/checkout/.git\n");
    for (text, expected) in [
        ("initializing\n", None),
        (WORKTREE_MARK, None),
        ("on a disk that is not always there\n", Some(true)),
        ("", Some(true)),
    ] {
        write("locked", text);
        assert_eq!(lasting_lock(entry), None, "{text:?} can go again at once");
        age(&entry.join("locked"));
        assert_eq!(lasting_lock(entry), expected, "{text:?}");
    }
    std::fs::remove_file(entry.join("locked")).expect("removed");
    assert_eq!(lasting_lock(entry), Some(false));
}

/// A command can put a pipe there, which nobody writes to.
#[test]
fn a_pipe_in_place_of_the_lock_keeps_nobody_waiting() {
    let dir = tempfile::tempdir().expect("folder");
    std::fs::write(dir.path().join("gitdir"), "/a/checkout/.git").expect("file");
    let made = std::process::Command::new("mkfifo")
        .arg(dir.path().join("locked"))
        .status();
    assert!(made.expect("mkfifo runs").success());
    age(&dir.path().join("locked"));
    assert_eq!(lasting_lock(dir.path()), Some(true));
}
