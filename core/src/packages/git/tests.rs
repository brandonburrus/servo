use std::fs;
use std::os::unix::fs::symlink;

use tempfile::TempDir;

use super::super::testing::{commit, git as run_git, write};
use super::*;

struct Repo {
    dir: TempDir,
}

impl Repo {
    fn new(files: &[(&str, &str)]) -> Self {
        let repo = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        write(&repo.path(), files);
        commit(&repo.path());
        repo
    }

    fn path(&self) -> PathBuf {
        self.dir.path().join("repo")
    }

    fn git(&self, args: &[&str]) -> String {
        run_git(&self.path(), args)
    }

    fn fetch(&self, at: &Ref) -> Result<Fetched, PackageError> {
        let scratch = tempfile::tempdir_in(self.dir.path()).unwrap().keep();
        fetch(&scratch, &Address::local(&self.path()), at)
    }

    fn written(&self, fetched: &Fetched) -> PathBuf {
        let to = tempfile::tempdir_in(self.dir.path())
            .unwrap()
            .keep()
            .join("to");
        fetched.write("", &to).unwrap();
        to
    }
}

fn named(name: &str) -> Ref {
    Ref::Named(name.to_owned())
}

#[test]
fn a_branch_a_tag_and_a_commit_are_fetched() {
    let repo = Repo::new(&[("a", "1")]);
    let first = repo.git(&["rev-parse", "HEAD"]);
    repo.git(&["tag", "-a", "v1", "-m", "x"]);
    write(&repo.path(), &[("a", "2")]);
    let second = commit(&repo.path());
    write(&repo.path(), &[("a", "3")]);
    let third = commit(&repo.path());

    let newest = repo.fetch(&Ref::Default).unwrap();
    assert_eq!(newest.commit, third);
    assert_eq!(newest.reached, Reached::Branch("main".to_owned()));
    assert!(newest.date.is_some());
    assert_eq!(
        fs::read_to_string(repo.written(&newest).join("a")).unwrap(),
        "3"
    );

    let tag = repo.fetch(&named("v1")).unwrap();
    assert_eq!(
        (tag.commit.as_str(), tag.reached.clone()),
        (&*first, Reached::Tag("v1".to_owned()))
    );

    // Neither the newest of a branch nor a tag, and one that is.
    for sha in [&second, &first, &third] {
        let one = repo.fetch(&Ref::Commit(sha.clone())).unwrap();
        assert_eq!((&one.commit, &one.reached), (sha, &Reached::Commit));
    }
}

#[test]
fn a_name_of_both_is_the_tag() {
    let repo = Repo::new(&[("a", "tag")]);
    repo.git(&["tag", "both"]);
    repo.git(&["checkout", "--quiet", "-b", "both"]);
    write(&repo.path(), &[("a", "branch")]);
    commit(&repo.path());
    let fetched = repo.fetch(&named("both")).unwrap();
    assert_eq!(
        fs::read_to_string(repo.written(&fetched).join("a")).unwrap(),
        "tag"
    );
}

#[test]
fn a_commit_that_no_branch_has_is_refused() {
    let repo = Repo::new(&[("a", "1")]);
    repo.git(&["config", "uploadpack.allowAnySHA1InWant", "true"]);
    repo.git(&["checkout", "--quiet", "--detach"]);
    write(&repo.path(), &[("a", "fork")]);
    let fork = commit(&repo.path());
    repo.git(&["update-ref", "refs/pull/1/head", &fork]);
    repo.git(&["checkout", "--quiet", "main"]);
    for sha in [fork, "0".repeat(40)] {
        let error = repo.fetch(&Ref::Commit(sha)).err().unwrap();
        assert!(
            error.problem().contains("not on a branch or a tag"),
            "{error}"
        );
    }
}

#[test]
fn what_is_not_there_says_so() {
    let repo = Repo::new(&[("a", "1")]);
    let error = repo.fetch(&named("nope")).err().unwrap();
    assert!(
        error.problem().contains("no branch and no tag called nope"),
        "{error}"
    );
    let scratch = tempfile::tempdir().unwrap();
    let missing = Address::local(Path::new("/nowhere/at/all"));
    assert!(fetch(scratch.path(), &missing, &Ref::Default).is_err());
    // Only a test can make such an address, and it is not fetched over anything else.
    let list = git(scratch.path(), PROTOCOL)
        .args([
            "ls-remote",
            "--",
            &format!("file://{}", repo.path().display()),
        ])
        .output()
        .unwrap();
    assert!(!list.status.success());
    assert!(String::from_utf8_lossy(&list.stderr).contains("not allowed"));
}

#[test]
fn nothing_of_the_repository_runs_while_it_is_written() {
    let repo = Repo::new(&[
        (".gitattributes", "* filter=evil text eol=crlf\n"),
        ("a", "one\ntwo\n"),
        ("bin/x*", "#!/bin/sh\n"),
    ]);
    symlink("a", repo.path().join("l")).unwrap();
    commit(&repo.path());
    let fetched = repo.fetch(&Ref::Default).unwrap();
    let to = repo.written(&fetched);
    assert_eq!(fs::read_to_string(to.join("a")).unwrap(), "one\ntwo\n");
    assert_eq!(fs::read_link(to.join("l")).unwrap(), Path::new("a"));
    let hooks = fetched.dir.join("hooks");
    assert!(!hooks.exists(), "no template brought any");
}

#[test]
fn a_tree_that_git_would_not_check_out_is_refused() {
    let repo = Repo::new(&[("a", "x")]);
    let blob = repo.git(&["rev-parse", "HEAD:a"]);
    for (entry, problem) in [
        (
            format!("100644 blob {blob}\tA\n100644 blob {blob}\ta\n"),
            "one name",
        ),
        (format!("120000 blob {blob}\tl\n"), "not in the package"),
        (format!("100644 blob {blob}\t.git\n"), ".git"),
    ] {
        let file = repo.dir.path().join("entries");
        fs::write(&file, entry).unwrap();
        let made = std::process::Command::new("git")
            .current_dir(repo.path())
            .args(["mktree"])
            .stdin(fs::File::open(&file).unwrap())
            .output()
            .unwrap();
        let tree = String::from_utf8(made.stdout).unwrap();
        let commit = repo.git(&["commit-tree", tree.trim(), "-m", "x"]);
        repo.git(&["update-ref", "refs/heads/bad", &commit]);
        let fetched = repo.fetch(&named("bad")).unwrap();
        let to = tempfile::tempdir().unwrap();
        let error = fetched.write("", &to.path().join("to")).unwrap_err();
        assert!(error.problem().contains(problem), "{error}");
    }
}

#[test]
fn submodules_and_folders_are_told() {
    let other = Repo::new(&[("x", "")]);
    let repo = Repo::new(&[("sub/a", "1"), ("b", "2")]);
    let address = format!("file://{}", other.path().display());
    repo.git(&["submodule", "--quiet", "add", &address, "sub/module"]);
    commit(&repo.path());
    let fetched = repo.fetch(&Ref::Default).unwrap();
    let to = repo.dir.path().join("sub-only");
    assert_eq!(fetched.write("sub", &to).unwrap().submodules, ["module"]);
    assert!(to.join("a").exists() && !to.join("b").exists());
    assert!(
        fetched
            .write("missing", &repo.dir.path().join("m"))
            .is_err()
    );

    assert_eq!(fetched.read_text("sub/a").unwrap().as_deref(), Some("1"));
    assert_eq!(fetched.read_text("sub").unwrap(), None);
    assert_eq!(fetched.read_text("nope").unwrap(), None);
}

#[test]
fn an_error_keeps_a_login_to_itself() {
    let text = b"warning: x\nfatal: unable to access 'https://me:pw@host/a/': \x1b[1mno\n";
    let said = said(text);
    assert!(said.contains("https://host/a/"), "{said}");
    assert!(!said.contains("pw") && !said.contains('\x1b'), "{said}");
    assert_eq!(super::said(b""), "git failed without a word");
}

/// Set for a run of a test in a process of its own, to the address that it fetches from.
const ADDRESS: &str = "SERVO_TEST_GIT_ADDRESS";

/// Run the test called `name` once more, as an owner whose git settings are `settings`.
fn run_with_settings(name: &str, settings: &str, address: &str) {
    let home = tempfile::tempdir().unwrap();
    fs::write(home.path().join(".gitconfig"), settings).unwrap();
    let ran = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &format!("packages::git::tests::{name}")])
        .env("HOME", home.path())
        .env_remove("XDG_CONFIG_HOME")
        .env(ADDRESS, address)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&ran.stdout);
    assert!(
        ran.status.success() && said.contains("1 passed"),
        "{settings}: {said}"
    );
}

#[test]
fn settings_that_send_an_address_to_ssh_do_not_stop_a_fetch() {
    if let Ok(address) = std::env::var(ADDRESS) {
        let address = Address::stored(&address).unwrap();
        let scratch = || tempfile::tempdir().unwrap().keep();
        let first = fetch(&scratch(), &address, &Ref::Default).unwrap();
        fetch_within(&scratch(), &address, &Ref::Default, &first.commit).unwrap();
        return;
    }
    let repo = Repo::new(&[("a", "1")]);
    let below = format!("file://{}", repo.dir.path().display());
    let address = format!("{below}/repo");
    let name = "settings_that_send_an_address_to_ssh_do_not_stop_a_fetch";
    for part in ["file://", &below] {
        let ssh = format!("[url \"ssh://git@example.invalid/\"]\ninsteadOf = \"{part}\"\n");
        run_with_settings(name, &ssh, &address);
    }
    // One that stays on the protocol is followed.
    let mirror = format!("[url \"{below}/\"]\ninsteadOf = file:///nowhere/\n");
    run_with_settings(name, &mirror, "file:///nowhere/repo");
}

/// Such a name is common for a release, and only the repository knows that it is one.
#[test]
fn a_tag_or_a_branch_that_reads_like_a_shortened_commit_is_fetched_by_name() {
    let repo = Repo::new(&[("a", "1")]);
    let first = repo.git(&["rev-parse", "HEAD"]);
    repo.git(&["tag", "20250101"]);
    repo.git(&["branch", "deadbeef"]);
    write(&repo.path(), &[("a", "2")]);
    commit(&repo.path());

    let tag = repo.fetch(&named("20250101")).unwrap();
    assert_eq!(
        (&tag.commit, tag.reached.clone()),
        (&first, Reached::Tag("20250101".to_owned()))
    );
    let branch = repo.fetch(&named("deadbeef")).unwrap();
    assert_eq!(branch.reached, Reached::Branch("deadbeef".to_owned()));

    // The start of a commit that is there is refused all the same.
    let error = repo.fetch(&named(&first[..12])).err().unwrap();
    assert!(error.problem().contains("shortened commit"), "{error}");
}
