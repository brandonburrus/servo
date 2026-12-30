use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;

use super::super::testing::{commit, repository, run};
use super::super::{add, changes, delete_branch, dirty_files, remove, switch};
use super::*;

/// A repository, a program that leaves a file when it runs, and that file.
struct Set {
    _temp: tempfile::TempDir,
    repo: PathBuf,
    trees: PathBuf,
    program: String,
    ran: PathBuf,
}

fn set() -> Set {
    let temp = tempfile::tempdir().expect("temp");
    let base = fs::canonicalize(temp.path()).expect("canonical");
    let repo = base.join("proj");
    repository(&repo, false);
    let ran = base.join("ran");
    let program = base.join("program");
    let script = format!("#!/bin/sh\ntouch '{}'\ncat\n", ran.display());
    fs::write(&program, script).expect("program");
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).expect("executable");
    Set {
        repo,
        trees: base.join("trees"),
        program: program.display().to_string(),
        ran,
        _temp: temp,
    }
}

/// Changes `file` without changing its size, so that git has to read it.
fn touch(repo: &Path, file: &str) {
    let text = fs::read_to_string(repo.join(file)).expect("read");
    fs::write(repo.join(file), text.to_uppercase()).expect("write");
}

#[test]
fn nothing_a_repository_names_runs_when_its_files_are_compared() {
    let set = set();
    commit(
        &set.repo,
        ".gitattributes",
        "*.txt filter=own\n",
        "attributes",
    );
    commit(&set.repo, "a.txt", "one\n", "file");
    run(&set.repo, &["config", "core.fsmonitor", &set.program]);
    for variable in ["clean", "smudge", "process"] {
        let key = format!("filter.own.{variable}");
        run(&set.repo, &["config", &key, &set.program]);
    }
    run(&set.repo, &["config", "filter.own.required", "true"]);
    touch(&set.repo, "a.txt");

    assert_eq!(
        dirty_files(&set.repo, true),
        Ok(vec![" M a.txt".to_owned()])
    );
    assert_eq!(changes(&set.repo).expect("changes").dirty_count, 1);
    assert!(!set.ran.exists());
}

#[test]
fn a_repository_inside_another_is_not_looked_into() {
    let set = set();
    let inner = set.repo.join("inner");
    repository(&inner, false);
    let head = run(&inner, &["rev-parse", "HEAD"]);
    let link = format!("160000,{},inner", head.trim());
    run(&set.repo, &["update-index", "--add", "--cacheinfo", &link]);
    fs::write(
        set.repo.join(".gitmodules"),
        "[submodule \"inner\"]\n\tpath = inner\n\turl = ./inner\n\tignore = none\n",
    )
    .expect("modules");
    run(&set.repo, &["add", ".gitmodules"]);
    run(&set.repo, &["commit", "--quiet", "-m", "inner"]);
    run(&inner, &["config", "core.fsmonitor", &set.program]);
    touch(&inner, "README");

    assert_eq!(dirty_files(&set.repo, true), Ok(Vec::new()));
    assert_eq!(changes(&set.repo).expect("changes").dirty_count, 0);
    assert!(!set.ran.exists());

    commit(&inner, "more", "more\n", "more");
    let _ = fs::remove_file(&set.ran);
    assert_eq!(
        dirty_files(&set.repo, true),
        Ok(vec![" M inner".to_owned()])
    );
    assert!(!set.ran.exists());
}

#[test]
fn hooks_do_not_run_as_worktrees_and_branches_come_and_go() {
    let set = set();
    let hooks = set.repo.join("hooks");
    fs::create_dir(&hooks).expect("hooks");
    for hook in [
        "post-checkout",
        "reference-transaction",
        "post-index-change",
    ] {
        fs::copy(&set.program, hooks.join(hook)).expect("hook");
        fs::copy(&set.program, set.repo.join(".git/hooks").join(hook)).expect("hook");
    }
    run(&set.repo, &["config", "hook.own.command", &set.program]);
    run(&set.repo, &["config", "hook.own.event", "post-checkout"]);
    run(&set.repo, &["config", "core.hooksPath", "hooks"]);
    let _ = fs::remove_file(&set.ran);

    let created = add(&set.repo, &set.trees, Some("fix"), "").expect("add");
    remove(&set.repo, &created.path, false).expect("remove");
    assert_eq!(delete_branch(&set.repo, &created.branch), Ok(None));
    switch(&set.repo, "other").expect("switch");
    assert!(!set.ran.exists());
}

#[test]
fn files_are_not_written_without_a_filter_they_need() {
    let set = set();
    run(&set.repo, &["branch", "other"]);
    run(&set.repo, &["config", "filter.a=b.smudge", &set.program]);

    let refused = add(&set.repo, &set.trees, Some("fix"), "").expect_err("refused");
    assert!(
        refused.problem.contains("the git filter a=b is set"),
        "{refused}"
    );
    assert!(!set.trees.join("proj/fix").exists());
    let refused = switch(&set.repo, "other").expect_err("refused");
    assert!(
        refused.problem.contains("the git filter a=b is set"),
        "{refused}"
    );
    assert!(!set.ran.exists());
}

fn settings(listed: &[(&str, &str, &str)]) -> Vec<Setting> {
    let listed: String = listed
        .iter()
        .map(|(scope, key, value)| format!("{scope}\0file:x\0{key}\n{value}\0"))
        .collect();
    parse(&listed)
}

#[test]
fn the_owners_filters_and_git_lfs_stay() {
    let guard = Guard::from_settings(&settings(&[
        ("global", "filter.mine.clean", "mine"),
        ("system", "filter.lfs.process", "git-lfs filter-process"),
        ("local", "filter.lfs.clean", "git-lfs clean -- %f"),
        ("local", "lfs.repositoryformatversion", "0"),
        ("local", "remote.origin.url", "https://example.com/x"),
    ]));
    assert!(guard.off.is_empty(), "{guard:?}");
    let offline = |guard: &Guard| {
        guard
            .env
            .iter()
            .any(|(name, _)| name == "GIT_NO_LAZY_FETCH")
    };
    assert!(!offline(&guard));

    let other = Guard::from_settings(&settings(&[("worktree", "filter.lfs.clean", "other")]));
    assert!(other.off.contains("lfs"));

    // Set by the owner, and by the repository.
    for (scope, off) in [("global", false), ("local", true)] {
        let guard = Guard::from_settings(&settings(&[
            ("global", "filter.lfs.process", "git-lfs filter-process"),
            (scope, "core.sshcommand", "ssh -v"),
        ]));
        assert_eq!(guard.off.contains("lfs"), off, "{scope}");
        assert_eq!(offline(&guard), off, "{scope}");
    }
}

#[test]
fn git_lfs_is_missed_only_where_it_is_used() {
    let set = set();
    let guard = Guard {
        off: BTreeSet::from(["lfs".to_owned()]),
        ..Guard::default()
    };
    assert_eq!(guard.can_write(&set.repo), Ok(()));
    fs::create_dir(set.repo.join(".git/lfs")).expect("lfs");
    let refused = guard.can_write(&set.repo).expect_err("refused");
    assert!(refused.problem.contains("Git LFS"), "{refused}");
}
