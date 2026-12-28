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
