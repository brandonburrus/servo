//! Reading with `git` in `manual`, against real repositories.

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use servo_agent_plugin_sdk::{PermissionMode, PermissionVerdict};

use super::guarding;
use crate::permissions::{Examined, Policy, Surroundings, examine, hardened_git_env};

/// A repository with one commit and a change to it, with the real `git` as a tool
/// it cannot write.
struct Repository {
    _temp: tempfile::TempDir,
    root: PathBuf,
}

/// Runs git with no configuration but the repository's own.
fn git(folder: &Path, arguments: &[&str]) -> std::process::Output {
    let output = Command::new("git")
        .args(["-c", "user.email=a@example.com", "-c", "user.name=a"])
        .args(arguments)
        .current_dir(folder)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "git {arguments:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn program(file: &Path, text: &str) {
    std::fs::create_dir_all(file.parent().expect("a folder")).expect("a folder");
    std::fs::write(file, text).expect("a program");
    std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755)).expect("runnable");
}

fn repository() -> Repository {
    let temp = tempfile::tempdir().expect("a directory");
    let root = std::fs::canonicalize(temp.path()).expect("canonical");
    let work = root.join("work");
    std::fs::create_dir_all(work.join("sub")).expect("work");
    std::fs::create_dir(root.join("home")).expect("home");
    git(&work, &["init", "-q"]);
    std::fs::write(work.join("a.txt"), "one\n").expect("a file");
    git(&work, &["add", "."]);
    git(&work, &["commit", "-qm", "one"]);
    std::fs::write(work.join("a.txt"), "two\n").expect("a change");
    let real = std::env::split_paths(&std::env::var_os("PATH").expect("a path"))
        .map(|folder| folder.join("git"))
        .find(|file| file.is_file())
        .expect("git is installed");
    program(
        &root.join("tools/git"),
        // The person's own configuration is not what is being tested.
        &format!(
            "#!/bin/sh\nHOME='{}' GIT_CONFIG_GLOBAL='{}' GIT_CONFIG_NOSYSTEM=1 exec '{}' \"$@\"\n",
            root.join("home").display(),
            root.join("home/gitconfig").display(),
            real.display()
        ),
    );
    std::fs::write(root.join("home/gitconfig"), "").expect("a configuration");
    for tool in ["ls", "make"] {
        program(&root.join("tools").join(tool), "#!/bin/sh\n");
    }
    Repository { _temp: temp, root }
}

impl Repository {
    fn work(&self) -> PathBuf {
        self.root.join("work")
    }

    fn around(&self) -> Surroundings {
        Surroundings {
            dir: self.work(),
            checkout: self.work(),
            home: Some(self.root.join("home")),
            writable: vec![self.root.join("scratch")],
            path: Some(self.root.join("tools").into()),
            confined: true,
            ..Surroundings::default()
        }
    }

    fn examine(&self, line: &str) -> Examined {
        examine(line, &manual(&[]), &self.around())
    }

    fn runs(&self, line: &str) -> bool {
        self.examine(line).verdict() == PermissionVerdict::Allow
    }

    /// From outside, since some settings would stop git in the repository.
    fn set(&self, key: &str, value: &str) {
        git(
            &self.root,
            &["config", "-f", "work/.git/config", key, value],
        );
    }

    fn unset(&self, key: &str) {
        git(
            &self.root,
            &["config", "-f", "work/.git/config", "--unset", key],
        );
    }
}

fn manual(entries: &[(&str, PermissionVerdict)]) -> Policy {
    Policy {
        mode: PermissionMode::Manual,
        ..guarding(entries)
    }
}

#[test]
fn git_reads_without_a_question_with_the_options_it_names() {
    let repository = repository();
    for line in [
        "git status",
        "git status -sb --porcelain=v2",
        "git status -uno",
        "git diff",
        "git diff --stat HEAD -- a.txt",
        "git diff --cached -U5 --word-diff=color",
        "git log --oneline -5",
        "git log -n 3 --format='%h %s' --graph",
        "git log -n -1 --unified=3 --author Me",
        "git log -p --since=yesterday -- a.txt",
        "git log --pretty=oneline",
        "git show HEAD:a.txt",
        "git show --name-only -1",
        "git blame -L 1,2 a.txt",
        "git rev-parse --abbrev-ref HEAD",
        "git rev-parse --show-toplevel",
        "git ls-files -o --exclude-standard",
        "git --no-pager log -1",
        "git -C sub status",
        "cd sub && git status | ls",
    ] {
        let examined = repository.examine(line);
        assert_eq!(
            examined.verdict(),
            PermissionVerdict::Allow,
            "{line}: {examined:?}"
        );
        assert!(examined.hardened_git, "{line}");
    }
    for line in [
        "git",
        "git push",
        "git stash list",
        "git branch",
        "git grep foo",
        "git -c core.pager=./x status",
        "git --exec-path=. status",
        "git -p log",
        "git --git-dir=x status",
        "git status -v",
        "git status --ignore-submodules=none",
        "git diff --output=x",
        "git diff -U --output=x",
        "git diff --unified --output=x",
        "git log -1 --format --output=x",
        "git show --encoding --output=x",
        "git log -S --output=x",
        "git log -n \"-$X\"",
        "git diff --ext-diff",
        "git diff --textconv",
        "git diff --submodule=diff",
        "git diff -Ox",
        "git log --output x",
        "git log --show-signature",
        "git log --remerge-diff",
        "git log --format=%G?",
        "git log --format='%h %+GS'",
        "git log --pretty='format:%-GK'",
        "git log --format=\"$X\"",
        "git log $X",
        "git show --textconv HEAD:a.txt",
        "git blame --contents x a.txt",
        "git ls-files --recurse-submodules",
        "git rev-parse --parseopt",
        "git diff > x",
        "git -C \"$X\" status",
        "cd \"$X\" && git status",
    ] {
        let examined = repository.examine(line);
        assert_eq!(examined.verdict(), PermissionVerdict::Ask, "{line}");
        assert!(!examined.hardened_git, "{line}");
    }
}

/// What the list reads as the value of an option is one to git too, or an option that
/// stands there would be missed.
#[test]
fn git_takes_the_next_word_where_the_list_says_so() {
    let repository = repository();
    let work = repository.work();
    let probe = work.join("probe");
    // It may refuse the value, but it must not see an option there.
    let attempt = |arguments: &[&str]| {
        let mut git = std::process::Command::new("git");
        git.args(arguments).current_dir(&work);
        git.output().expect("git runs");
    };
    for (command, option) in super::super::git::with_a_word_of_their_own() {
        // These have no `--output`.
        if matches!(command, "status" | "rev-parse" | "ls-files" | "blame") {
            continue;
        }
        attempt(&[command, &option, "--output=probe", "HEAD"]);
        assert!(!probe.exists(), "git {command} {option}");
    }
    attempt(&["log", "-U", "--output=probe", "HEAD"]);
    assert!(probe.exists(), "the test would not see one");
}

#[test]
fn git_is_an_ordinary_command_without_a_sandbox_or_beside_one() {
    let repository = repository();
    let open = Surroundings {
        confined: false,
        ..repository.around()
    };
    assert_eq!(
        examine("git status", &manual(&[]), &open).verdict(),
        PermissionVerdict::Ask
    );
    // Its settings would change what the other command does.
    let allowed = manual(&[("make", PermissionVerdict::Allow)]);
    let examined = examine("git status && make", &allowed, &repository.around());
    assert_eq!(examined.items.len(), 1);
    assert_eq!(examined.items[0].words[0].as_deref(), Some("git"));
    assert!(!examined.hardened_git);
    // An entry settles it without them.
    let allowed = manual(&[("git status", PermissionVerdict::Allow)]);
    let examined = examine("git status", &allowed, &open);
    assert_eq!(examined.verdict(), PermissionVerdict::Allow);
    assert!(!examined.hardened_git);
}

#[test]
fn git_asks_when_its_configuration_names_a_program_it_would_run() {
    let repository = repository();
    for (key, value) in [
        ("diff.external", "./x"),
        ("diff.d.command", "./x"),
        ("diff.d.textconv", "./x"),
        ("filter.f.clean", "./x"),
        ("filter.f.smudge", "./x"),
        ("filter.f.process", "./x"),
        ("log.showSignature", "true"),
        ("format.pretty", "%h %G?"),
        ("pretty.mine", "%h %GS"),
        ("log.diffMerges", "remerge"),
        ("diff.submodule", "diff"),
        ("status.submoduleSummary", "true"),
        ("submodule.x.ignore", "none"),
        ("remote.origin.promisor", "true"),
        ("core.worktree", "../../scratch"),
    ] {
        repository.set(key, value);
        assert!(!repository.runs("git log -1"), "{key}");
        repository.unset(key);
    }
    assert!(repository.runs("git log -1"));
    // None of these runs for a command that reads, or the run turns it off.
    for (key, value) in [
        ("core.fsmonitor", "./x"),
        ("core.hooksPath", "./hooks"),
        ("core.pager", "./x"),
        ("core.sshCommand", "./x"),
        ("gpg.program", "./x"),
        ("alias.status", "!./x"),
        ("hook.note.event", "post-index-change"),
        ("log.showSignature", "false"),
        ("filter.lfs.required", "true"),
        ("format.pretty", "%h %an"),
    ] {
        repository.set(key, value);
        assert!(repository.runs("git status"), "{key}");
        repository.unset(key);
    }
}

#[test]
fn git_asks_when_the_line_could_write_what_configures_it() {
    let repository = repository();
    let included = repository.work().join("included");
    repository.set("include.path", "../included");
    // It is not there yet, but it can be made.
    assert!(!repository.runs("git status"));
    std::fs::write(&included, "[user]\n\tname = x\n").expect("a configuration");
    assert!(!repository.runs("git status"));
    repository.unset("include.path");
    repository.set(
        "includeIf.gitdir:nowhere.path",
        &included.display().to_string(),
    );
    assert!(!repository.runs("git status"));
    repository.unset("includeIf.gitdir:nowhere.path");

    // One the line cannot write is only read.
    let kept = repository.root.join("home/more");
    std::fs::write(&kept, "[user]\n\tname = x\n").expect("a configuration");
    repository.set("include.path", "~/more");
    assert!(repository.runs("git status"));
    std::fs::write(&kept, "[diff]\n\texternal = ./x\n").expect("a configuration");
    assert!(!repository.runs("git status"));
    repository.unset("include.path");

    // A repository in a folder of its own that a command can write.
    let planted = repository.root.join("scratch/planted");
    std::fs::create_dir_all(&planted).expect("a folder");
    git(&planted, &["init", "-q"]);
    assert!(!repository.runs(&format!("git -C {} status", planted.display())));
}

#[test]
fn git_asks_where_one_repository_holds_another() {
    let repository = repository();
    std::fs::write(repository.work().join(".gitmodules"), "").expect("modules");
    assert!(!repository.runs("git status"));
}

/// Git takes a folder inside a `.git` for a repository of its own, and would read a
/// configuration there that nothing protects.
#[test]
fn a_repository_inside_a_git_folder_is_not_trusted() {
    let repository = repository();
    let planted = repository.work().join("x/.git/modules/y");
    std::fs::create_dir_all(planted.parent().expect("a folder")).expect("folders");
    git(
        &repository.root,
        &["init", "-q", "--bare", &planted.display().to_string()],
    );
    for line in [
        "git -C x/.git/modules/y show",
        "git -C .git status",
        "cd x/.git/modules/y && git log",
    ] {
        assert!(!repository.runs(line), "{line}");
    }
    std::os::unix::fs::symlink(&planted, repository.work().join("link")).expect("a link");
    assert!(!repository.runs("git -C link show"));
    // A folder of the project is as good as its top.
    std::fs::create_dir_all(repository.work().join("src")).expect("a folder");
    assert!(repository.runs("git -C src status"));
}

#[test]
fn the_filters_of_git_lfs_are_known_when_it_is_the_real_tool() {
    let repository = repository();
    repository.set("filter.lfs.clean", "git-lfs clean -- %f");
    repository.set("filter.lfs.smudge", "git-lfs smudge -- %f");
    repository.set("filter.lfs.process", "git-lfs filter-process");
    repository.set("filter.lfs.required", "true");
    // `git lfs install` was run once and the tool is gone, so nothing starts.
    assert!(repository.runs("git diff"), "it is not installed");
    // One in the project is not Git LFS, however it comes to be found.
    let bin = repository.work().join("bin");
    std::fs::create_dir_all(&bin).expect("a folder");
    program(&bin.join("git-lfs"), "#!/bin/sh\n");
    for folder in [bin.as_path(), Path::new("bin")] {
        let tools = repository.root.join("tools");
        let path = std::env::join_paths([tools.as_path(), folder]).expect("a path");
        let around = Surroundings {
            path: Some(path),
            dir: repository.root.clone(),
            ..repository.around()
        };
        let examined = examine("cd work && git diff", &manual(&[]), &around);
        assert_eq!(examined.verdict(), PermissionVerdict::Ask, "{folder:?}");
    }

    program(&repository.root.join("tools/git-lfs"), "#!/bin/sh\n");
    assert!(repository.runs("git diff"));

    repository.set("lfs.extension.x.clean", "./x");
    assert!(!repository.runs("git diff"));
    repository.unset("lfs.extension.x.clean");
    repository.set("filter.lfs.clean", "git-lfs clean -- %f; ./x");
    assert!(!repository.runs("git diff"));
}

#[test]
fn the_configuration_of_a_linked_worktree_is_its_repositorys() {
    let repository = repository();
    git(&repository.work(), &["worktree", "add", "-q", "../linked"]);
    let linked = repository.root.join("linked");
    let around = Surroundings {
        dir: linked.clone(),
        checkout: linked,
        ..repository.around()
    };
    let line = "git status";
    assert_eq!(
        examine(line, &manual(&[]), &around).verdict(),
        PermissionVerdict::Allow
    );
    repository.set("diff.external", "./x");
    assert_eq!(
        examine(line, &manual(&[]), &around).verdict(),
        PermissionVerdict::Ask
    );
}

#[test]
fn the_hardened_settings_keep_git_from_running_what_the_project_holds() {
    let repository = repository();
    let work = repository.work();
    let ran = repository.root.join("ran");
    let note = format!("#!/bin/sh\necho \"$0\" >> '{}'\n", ran.display());
    program(&work.join("monitor"), &note);
    program(&work.join(".git/hooks/post-index-change"), &note);
    repository.set("core.fsmonitor", "./monitor");
    let status = |hardened: bool| {
        let _ = std::fs::remove_file(&ran);
        // The index is written again only when a file looks newer than it.
        std::fs::write(work.join("a.txt"), "one\n").expect("a change");
        let mut command = Command::new(repository.root.join("tools/git"));
        command.arg("status").current_dir(&work);
        if hardened {
            command.envs(hardened_git_env());
        }
        assert!(command.output().expect("git runs").status.success());
        std::fs::read_to_string(&ran).unwrap_or_default()
    };
    assert!(status(false).contains("monitor"), "it runs one otherwise");
    assert_eq!(status(true), "");

    // A repository planted as plain files gives no configuration of its own.
    git(&work, &["init", "-q", "--bare", "planted"]);
    let output = Command::new(repository.root.join("tools/git"))
        .arg("status")
        .current_dir(work.join("planted"))
        .envs(hardened_git_env())
        .output()
        .expect("git runs");
    assert!(!output.status.success());
}

#[test]
fn a_git_that_does_not_answer_is_not_waited_for() {
    let repository = repository();
    program(&repository.root.join("tools/git"), "#!/bin/sh\nexit 1\n");
    assert!(!repository.runs("git status"));
    std::fs::remove_file(repository.root.join("tools/git")).expect("removed");
    assert!(!repository.runs("git status"));
}
