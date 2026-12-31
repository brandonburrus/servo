use std::time::SystemTime;

use std::process::Command;

use super::*;

#[test]
fn a_move_leaves_a_new_commit_or_goes_to_one_that_is_there() {
    for made in [
        "commit: fix the timer",
        "commit (initial): start",
        "commit (amend): fix: the timer",
        "commit (merge): Merge branch 'main'",
        "merge main: Merge made by the 'ort' strategy.",
        "pull: Merge made by the 'ort' strategy.",
        "rebase (pick): fix",
        "rebase (squash): fix",
        "rebase (continue): fix",
        "rebase -i (reword): fix",
        "pull --rebase origin main (pick): fix",
        "cherry-pick: fix",
        "revert: Revert \"fix\"",
        "am: fix",
    ] {
        assert!(is_made(made), "{made}");
    }
    for other in [
        "checkout: moving from main to topic",
        "merge topic: Fast-forward",
        "pull: Fast-forward",
        "pull origin main: Fast-forward",
        "rebase (start): checkout main",
        "rebase (finish): returning to refs/heads/topic",
        "reset: moving to HEAD~1",
        "clone: from https://example.com/a.git",
        "branch: Created from main",
        "",
    ] {
        assert!(!is_made(other), "{other}");
    }
}

#[test]
fn only_what_was_made_since_then_counts() {
    let folder = tempfile::tempdir().unwrap();
    assert!(since(folder.path(), SystemTime::UNIX_EPOCH).is_empty());
    let git = |args: &[&str]| {
        let done = Command::new("git")
            .args(["-c", "user.name=a", "-c", "user.email=a@example.com"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(folder.path())
            .env("GIT_COMMITTER_DATE", "2026-12-28T09:00:00Z")
            .output()
            .expect("git runs");
        assert!(done.status.success(), "{done:?}");
        String::from_utf8(done.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "--initial-branch=main"]);
    git(&["commit", "--allow-empty", "--message=one"]);
    git(&["commit", "--allow-empty", "--message=two"]);
    let two = git(&["rev-parse", "HEAD"]);
    git(&["checkout", "-b", "topic"]);
    let made = since(folder.path(), SystemTime::UNIX_EPOCH);
    assert_eq!(made.len(), 2);
    assert_eq!(made[0].id, two);
    let after = made[0].at + Duration::from_secs(60);
    assert!(since(folder.path(), after).is_empty());
}
