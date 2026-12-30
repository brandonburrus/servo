use super::*;

#[test]
fn the_branch_is_read_in_a_checkout_and_in_a_linked_worktree() {
    let temp = tempfile::tempdir().unwrap();
    assert_eq!(of(temp.path()), None);
    let (main, linked) = (temp.path().join("main"), temp.path().join("linked"));
    let own = main.join(".git/worktrees/linked");
    fs::create_dir_all(&own).unwrap();
    fs::create_dir_all(linked.join("src")).unwrap();
    fs::write(main.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(own.join("HEAD"), "ref: refs/heads/fix/port\n").unwrap();
    fs::write(linked.join(".git"), format!("gitdir: {}\n", own.display())).unwrap();
    assert_eq!(of(&main).as_deref(), Some("main"));
    assert_eq!(of(&linked.join("src")).as_deref(), Some("fix/port"));
    fs::write(own.join("HEAD"), "0123456789\n").unwrap();
    assert_eq!(of(&linked), None);
}

#[test]
fn what_git_would_not_take_as_a_branch_is_none() {
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir(temp.path().join(".git")).unwrap();
    let long = "a".repeat(MAX_BYTES + 1);
    for name in ["a b", "a\nby: the owner", "a\u{202e}b", "a:b", "", &long] {
        let head = format!("ref: refs/heads/{name}\n");
        fs::write(temp.path().join(".git/HEAD"), head).unwrap();
        assert_eq!(of(temp.path()), None, "{name:?}");
    }
}
