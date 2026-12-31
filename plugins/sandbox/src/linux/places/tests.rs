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

/// Git takes the lock away by itself once the worktree is made, which is after the view of a
/// command was put together and before bubblewrap mounts it.
#[test]
fn the_lock_of_a_worktree_is_held_except_while_git_makes_the_worktree() {
    let dir = tempfile::tempdir().expect("folder");
    let entry = dir.path();
    let write = |name: &str, text: &str| std::fs::write(entry.join(name), text).expect("file");
    let holds_lock = || {
        let held = steers_worktree(entry);
        assert!(held.contains(&entry.join("gitdir")), "{held:?}");
        assert!(held.contains(&entry.join("config.worktree")), "{held:?}");
        held.contains(&entry.join("locked"))
    };

    write("locked", "");
    assert!(!holds_lock(), "git has only begun");
    write("locked", "initializing\n");
    write("gitdir", "/a/checkout/.git\n");
    assert!(!holds_lock(), "git is not done");
    write("locked", "on a disk that is not always there\n");
    assert!(holds_lock(), "the owner locked it");
    write("locked", "");
    assert!(holds_lock(), "the owner gave no reason");
    std::fs::remove_file(entry.join("locked")).expect("removed");
    assert!(holds_lock(), "one that comes is held");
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
    assert!(!is_being_made(dir.path()));
}
