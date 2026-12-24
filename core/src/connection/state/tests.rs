use super::*;

/// A folder with a git directory whose `HEAD` says `head`.
fn checkout(head: &str) -> tempfile::TempDir {
    let folder = tempfile::tempdir().expect("a folder");
    std::fs::create_dir(folder.path().join(".git")).unwrap();
    std::fs::write(folder.path().join(".git/HEAD"), head).unwrap();
    folder
}

#[test]
fn the_branch_is_the_one_the_checkout_around_a_folder_is_on() {
    let at = checkout("ref: refs/heads/feature/x\n");
    let inside = at.path().join("src/deep");
    std::fs::create_dir_all(&inside).unwrap();
    assert_eq!(branch_at(&inside).as_deref(), Some("feature/x"));
}

#[test]
fn a_worktree_has_the_branch_its_own_head_names() {
    let at = checkout("ref: refs/heads/main\n");
    let own = at.path().join(".git/worktrees/w");
    std::fs::create_dir_all(&own).unwrap();
    std::fs::write(own.join("HEAD"), "ref: refs/heads/w\n").unwrap();
    let tree = at.path().join("w");
    std::fs::create_dir(&tree).unwrap();
    std::fs::write(tree.join(".git"), format!("gitdir: {}\n", own.display())).unwrap();
    assert_eq!(branch_at(&tree).as_deref(), Some("w"));
}

#[test]
fn a_detached_head_and_a_folder_outside_git_have_no_branch() {
    let at = checkout("0123456789abcdef0123456789abcdef01234567\n");
    assert_eq!(branch_at(at.path()), None);
    let outside = tempfile::tempdir().expect("a folder");
    assert_eq!(branch_at(outside.path()), None);
}

#[test]
fn a_branch_is_read_again_for_another_folder() {
    let (one, two) = (
        checkout("ref: refs/heads/one\n"),
        checkout("ref: refs/heads/two\n"),
    );
    let mut live = Live::default();
    assert_eq!(live.branch(one.path()).as_deref(), Some("one"));
    assert_eq!(live.branch(two.path()).as_deref(), Some("two"));
}
