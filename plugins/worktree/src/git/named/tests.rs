use std::path::PathBuf;

use super::super::testing::{commit, repository, run};
use super::*;

fn repo() -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().expect("temp");
    let repo = temp.path().join("proj");
    repository(&repo, false);
    (temp, repo)
}

fn id(repo: &Path, of: &str) -> String {
    run(repo, &["rev-parse", of]).trim().to_owned()
}

#[test]
fn a_commit_is_found_by_the_start_of_its_hash() {
    let (_temp, repo) = repo();
    commit(&repo, "one", "1\n2\n", "add one\n\nAnd say why.");
    std::fs::write(repo.join("one"), "1\n").expect("write");
    std::fs::write(repo.join("blob"), b"\0\x01").expect("write");
    run(&repo, &["add", "."]);
    run(&repo, &["commit", "--quiet", "-m", "two files"]);
    let (first, one, last) = (id(&repo, "HEAD~2"), id(&repo, "HEAD~1"), id(&repo, "HEAD"));
    let asked = [
        &last[..7],
        "0000000",
        &one,
        &first[..12],
        "HEAD",
        "--all",
        "main",
    ];
    let found = commits(&repo, &asked).expect("read");
    let of = |it: &Commit| {
        (
            it.name.clone(),
            it.title.clone(),
            it.changed.map(|it| (it.files, it.added, it.removed)),
        )
    };
    assert_eq!(
        found.iter().map(of).collect::<Vec<_>>(),
        [
            (
                last[..7].to_owned(),
                "two files".to_owned(),
                Some((2, 0, 1))
            ),
            (one.clone(), "add one".to_owned(), Some((1, 2, 0))),
            (first[..12].to_owned(), "first".to_owned(), Some((1, 1, 0))),
        ]
    );
    assert_eq!(found[0].id, last);
    assert_eq!(found[0].author, "Servo Test");
    assert!(found[0].at.contains('T'), "{}", found[0].at);
}

#[test]
fn a_merge_changed_what_it_brought() {
    let (_temp, repo) = repo();
    run(&repo, &["switch", "--quiet", "-c", "side"]);
    commit(&repo, "side", "1\n2\n3\n", "on the side");
    run(&repo, &["switch", "--quiet", "main"]);
    commit(&repo, "other", "1\n", "on main");
    run(
        &repo,
        &["merge", "--quiet", "--no-ff", "-m", "both", "side"],
    );
    let merge = id(&repo, "HEAD");
    let found = commits(&repo, &[&merge]).expect("read");
    let changed = found[0].changed.expect("counted");
    assert_eq!((changed.files, changed.added), (1, 3));
}

#[test]
fn what_is_no_commit_is_not_taken_for_one() {
    let (_temp, repo) = repo();
    let blob = id(&repo, "HEAD:README");
    run(&repo, &["branch", "abcdef1"]);
    let found = commits(&repo, &[&blob, "abcdef1", "deadbeef"]).expect("read");
    assert!(found.is_empty(), "{found:?}");
    assert!(commits(&repo, &[]).expect("read").is_empty());
}

#[test]
fn a_branch_says_where_it_is() {
    let (temp, repo) = repo();
    let origin = temp.path().join("origin.git");
    run(
        &repo,
        &[
            "init",
            "--quiet",
            "--bare",
            "--initial-branch=main",
            origin.to_str().expect("UTF-8"),
        ],
    );
    run(
        &repo,
        &["remote", "add", "origin", origin.to_str().expect("UTF-8")],
    );
    run(&repo, &["switch", "--quiet", "-c", "feat/there"]);
    commit(&repo, "there", "1\n", "only there");
    run(&repo, &["switch", "--quiet", "main"]);
    run(&repo, &["push", "--quiet", "origin", "main", "feat/there"]);
    run(&repo, &["branch", "-D", "feat/there"]);
    run(&repo, &["branch", "here"]);
    run(&repo, &["remote", "set-head", "origin", "main"]);
    let checkout = Checkout::detect(&repo).expect("a checkout");
    let asked = ["here", "feat/there", "main", "HEAD", "no-such"];
    let found = branches(&checkout, &asked).expect("read");
    let of = |it: &Tip| {
        (
            it.name.clone(),
            it.title.clone(),
            it.current,
            it.local,
            it.pushed,
        )
    };
    assert_eq!(
        found.iter().map(of).collect::<Vec<_>>(),
        [
            ("here".to_owned(), "first".to_owned(), false, true, false),
            (
                "feat/there".to_owned(),
                "only there".to_owned(),
                false,
                false,
                true
            ),
            ("main".to_owned(), "first".to_owned(), true, true, true),
        ]
    );
}

#[test]
fn no_file_that_the_config_names_is_read() {
    let (_temp, repo) = repo();
    run(&repo, &["config", "diff.orderFile", "no/such/file"]);
    run(&repo, &["config", "mailmap.file", "/dev/zero"]);
    let head = id(&repo, "HEAD");
    let found = commits(&repo, &[&head]).expect("read");
    assert_eq!(found[0].changed.map(|it| it.files), Some(1));
}

#[test]
fn a_commit_whose_files_are_missing_is_still_known() {
    let (_temp, repo) = repo();
    commit(&repo, "one", "1\n2\n", "add one");
    commit(&repo, "one", "1\n", "take one");
    let blob = id(&repo, "HEAD~1:one");
    let object = repo.join(".git/objects").join(&blob[..2]).join(&blob[2..]);
    std::fs::remove_file(object).expect("a loose object");
    let head = id(&repo, "HEAD");
    let found = commits(&repo, &[&head]).expect("read");
    assert_eq!(
        (found[0].title.as_str(), found[0].changed),
        ("take one", None)
    );
}
