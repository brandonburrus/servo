use super::super::tests::git;
use super::*;

const API: &str = "git@github.com:acme/api.git";

fn asked(folder: &Path, key: &str) -> Option<String> {
    let done = std::process::Command::new("git")
        .arg("-C")
        .arg(folder)
        .args(["config", "--get", key])
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .expect("git runs");
    let line = String::from_utf8(done.stdout).expect("text");
    done.status.success().then(|| line.trim_end().to_owned())
}

/// A clone, a folder below it, a linked worktree, and a commit without a branch.
#[test]
fn what_git_writes_by_itself_is_read() {
    let place = tempfile::tempdir().expect("a folder");
    assert_eq!(remote(place.path()), Ok(None), "no repository");
    let main = place.path().join("main");
    fs::create_dir_all(main.join("src")).expect("a folder");
    git(&main, &["init", "-q", "-b", "main"]);
    assert_eq!(remote(&main), Ok(None), "no remote");
    git(&main, &["remote", "add", "origin", API]);
    let as_someone = ["-c", "user.name=a", "-c", "user.email=a@b"];
    let commit = ["commit", "-q", "--allow-empty", "-m", "start"];
    git(&main, &[&as_someone[..], &commit[..]].concat());
    git(&main, &["worktree", "add", "-q", "-b", "fix/one", "../fix"]);
    git(
        &main,
        &["remote", "add", "fork", "https://github.com/me/api"],
    );
    git(&main, &["config", "branch.fix/one.remote", "fork"]);

    let read = |folder: &Path| remote(folder).expect("clear").expect("a remote");
    assert_eq!(Some(read(&main)), asked(&main, "remote.origin.url"));
    assert_eq!(read(&main.join("src")), API);
    let fix = place.path().join("fix");
    assert_eq!(Some(read(&fix)), asked(&fix, "remote.fork.url"));

    git(&fix, &["checkout", "-q", "--detach"]);
    assert_eq!(read(&fix), API);
    git(&main, &["config", "--add", "remote.origin.url", "../other"]);
    assert_eq!(Some(read(&main)), asked(&main, "remote.origin.url"));
}

#[test]
fn whatever_is_written_another_way_is_left_to_git() {
    let plain = format!("[remote \"origin\"]\n\turl = {API}\n");
    assert!(Remotes::read(&plain).is_ok());
    for more in [
        "[include]\n\tpath = other",
        "[includeIf \"gitdir:~/work/\"]\n\tpath = other",
        "[extensions]\n\tworktreeConfig = true",
        "[extensions]\n\trefstorage = reftable",
        "[remote.origin]\n\turl = x",
        "[remote \"a\\\"b\"]\n\turl = x",
        "[remote \"origin\"] url = x",
        "[remote \"origin\"]\n\turl = \"x\"",
        "[remote \"origin\"]\n\turl = x # why",
        "[remote \"origin\"]\n\turl = x\\\ny",
        "[remote \"origin\"]\n\turl",
    ] {
        let read = Remotes::read(&format!("{plain}{more}\n"));
        assert_eq!(read.err(), Some(Unclear), "{more}");
    }
}

#[test]
fn a_repository_without_a_checkout_is_left_to_git() {
    let folder = tempfile::tempdir().expect("a folder");
    git(folder.path(), &["init", "-q", "--bare"]);
    assert_eq!(remote(folder.path()), Err(Unclear));
}
