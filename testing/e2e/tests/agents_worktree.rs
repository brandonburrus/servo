//! Agents that work in a git worktree of their own, through a real `servo run`: what
//! they start from, what is left of them, and the commands that take their work, which
//! are copied out of what the session was told and run in the owner's checkout.

#![cfg(unix)]

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::json;
use servo_agent_e2e::common::agents::{
    COMMIT, Workspace, after, runs, says, to, told, tool_result,
};
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::scenario::Reply;

/// What the session is asked, and what its agent is.
const ASKED: &str = "greet me";
const TASK: &str = "do the work";

/// Starts the agent of most tests.
const START: &str = "agent start --worktree --name parser 'do the work'";

/// The replies for a session that runs `start` and ends its turn, for the agent that
/// starts, which runs `work`, and for the session again when it is told of the ending.
fn script(start: &str, work: &str) -> Vec<Reply> {
    vec![
        runs(start),
        // Not before the session asked for the last time in its turn, so the ending
        // always arrives as a turn of its own.
        to(TASK, after(3, runs(work))),
        to(TASK, says("it is done")),
        says("waiting"),
        says("done"),
    ]
}

/// What was said to the session and to its agent.
#[derive(Debug)]
struct Told {
    /// What starting the agent printed.
    started: String,
    /// What the agent's command printed.
    worked: String,
    /// What Servo said about the ending, and what the agent did.
    report: String,
    answer: String,
}

impl Told {
    fn by(mock: &Mock) -> Self {
        let session = mock.requests_to(ASKED);
        let agent = mock.requests_to(TASK);
        assert!(agent.len() > 1, "it never worked: {session:?}");
        let last = |role| told(&session[2], role).pop().expect("a message");
        Self {
            started: tool_result(&session[1]),
            worked: tool_result(&agent[1]),
            report: last("developer"),
            answer: last("user"),
        }
    }

    /// The command that takes the agent's work, as the report prints it.
    fn take(&self) -> &str {
        self.report
            .lines()
            .find_map(|line| {
                line.trim_start()
                    .strip_prefix("To take only its work, run: ")
            })
            .unwrap_or_else(|| panic!("no command in {}", self.report))
    }
}

/// What a command printed, without the line about its exit.
fn printed(result: &str) -> Vec<&str> {
    result.lines().skip(1).collect()
}

/// Run `line` in `directory` as the owner who copied it would.
fn paste(directory: &Path, line: &str) -> Output {
    Command::new("bash")
        .args(["-c", &format!("set -o pipefail; {line}")])
        .current_dir(directory)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_COMMITTER_NAME", "Owner")
        .env("GIT_COMMITTER_EMAIL", "owner@example.invalid")
        .output()
        .expect("bash runs")
}

fn pasted(directory: &Path, line: &str) {
    let output = paste(directory, line);
    assert!(output.status.success(), "{line}: {output:?}");
}

/// The branches agents have.
fn branches(workspace: &Workspace) -> String {
    workspace.git(&["branch", "--format=%(refname:short)", "--list", "agents/*"])
}

/// Hold the session of `mock` in `directory`.
fn hold(workspace: &Workspace, mock: &Mock, directory: &Path) {
    let output = workspace
        .command(mock)
        .current_dir(directory)
        .args(["run", ASKED])
        .output()
        .expect("servo runs");
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
}

/// What the owner has in the checkout: the index as it is on disk, and as git reads it
/// with the commit, the files, and the stash.
fn owners(workspace: &Workspace) -> (Vec<u8>, Vec<String>) {
    // Read first: a status may refresh it.
    let index = std::fs::read(workspace.project.join(".git/index")).expect("an index");
    let said = [
        &["rev-parse", "HEAD"][..],
        &["--no-optional-locks", "status", "--porcelain", "-uall"],
        &["diff", "--cached"],
        &["diff"],
        &["stash", "list"],
    ]
    .map(|args| workspace.git(args));
    (index, said.to_vec())
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

fn commit(workspace: &Workspace, path: &str, text: &str) {
    workspace.write(path, text);
    workspace.git(&["add", path]);
    workspace.git(&["commit", "--quiet", "-m", path]);
}

#[test]
fn an_agent_gets_the_owners_uncommitted_files_and_the_owner_keeps_them() {
    let workspace = Workspace::repo();
    commit(&workspace, ".gitignore", ".env\nbuild/\n");
    commit(&workspace, "gone", "bye\n");
    workspace.write("stashed", "stashed\n");
    workspace.git(&["add", "stashed"]);
    workspace.git(&["stash", "push", "--quiet"]);
    workspace.write("staged", "staged\n");
    workspace.git(&["add", "staged"]);
    workspace.write("staged", "staged, then edited\n");
    workspace.write("README", "edited\n");
    workspace.write("deep/new file", "untracked\n");
    workspace.write("draft", "untracked too\n");
    workspace.write(".env", "SECRET=1\n");
    workspace.write("build/out", "built\n");
    std::fs::remove_file(workspace.project.join("gone")).expect("removed");
    let before = owners(&workspace);

    let work = format!(
        "grep -r --exclude=.git '' . | LC_ALL=C sort; git status --porcelain; \
         echo mine > README; echo mine > work; {COMMIT}"
    );
    let mock = Mock::start(script(START, &work));
    workspace.succeeds(&mock, &["run", ASKED]);

    let told = Told::by(&mock);
    assert_eq!(
        printed(&told.worked),
        [
            "./.gitignore:.env",
            "./.gitignore:build/",
            "./README:edited",
            "./deep/new file:untracked",
            "./draft:untracked too",
            "./staged:staged, then edited",
        ],
        "{told:?}"
    );
    let copied = format!(
        "Branch agents/parser starts from a copy of the uncommitted changes in {}, with 2 \
         untracked files.",
        workspace.project.display()
    );
    assert_eq!(printed(&told.started), ["1", &copied], "{told:?}");
    assert_eq!(owners(&workspace), before);
}

/// Start an agent beside a file called `secret` that only `ignore`, a file in the home,
/// says to ignore. `variable` names a git config that says where that is.
fn a_secret_stays_behind(variable: &str, ignore: &str) {
    let workspace = Workspace::repo();
    let (config, ignore) = (
        workspace.home.join("gitconfig"),
        workspace.home.join(ignore),
    );
    std::fs::create_dir_all(ignore.parent().expect("a folder")).expect("a directory");
    std::fs::write(&ignore, "secret\n").expect("a file");
    let named = format!("[core]\nexcludesFile = {}\n", ignore.display());
    std::fs::write(&config, named).expect("a file");
    workspace.write("secret", "the owner's\n");
    workspace.write("draft", "a draft\n");
    let mock = Mock::start(script(START, "ls"));
    let output = workspace
        .command(&mock)
        .env(variable, &config)
        .args(["run", ASKED])
        .output()
        .expect("servo runs");
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let told = Told::by(&mock);
    assert_eq!(printed(&told.worked), ["README", "draft"], "{told:?}");
    assert!(told.started.contains("with 1 untracked file."), "{told:?}");
}

#[test]
fn a_file_the_owner_ignores_everywhere_is_not_copied() {
    a_secret_stays_behind("UNUSED", ".config/git/ignore");
}

/// Few of the owner's variables reach a command, and this one says where their git
/// config is.
#[test]
fn a_file_ignored_by_a_git_config_kept_elsewhere_is_not_copied() {
    a_secret_stays_behind("GIT_CONFIG_GLOBAL", "ignored");
}

#[test]
fn work_from_a_clean_start_is_taken_by_picking_its_commits() {
    let workspace = Workspace::repo();
    commit(&workspace, "sub/kept", "kept\n");
    let start = workspace.git(&["rev-parse", "HEAD"]);
    let below = workspace.project.join("sub");
    let work = format!(
        "echo 1 > one; git add one; \
         git -c user.name=A -c user.email=a@example.invalid commit -qm 'add one'; \
         echo 2 > sub/two; {COMMIT}"
    );
    let mock = Mock::start(script(START, &work));
    hold(&workspace, &mock, &workspace.project);

    let told = Told::by(&mock);
    assert_eq!(printed(&told.started), ["1"], "nothing was copied");
    assert!(
        told.report
            .contains("Its work is on branch agents/parser: 2 commits and 2 changed files."),
        "{told:?}"
    );
    assert!(
        told.answer.contains("\n\nFiles changed:\none\nsub/two\n"),
        "{told:?}"
    );
    let tip = workspace.git(&["rev-parse", "agents/parser"]);
    assert_eq!(
        told.take(),
        format!(
            "git -c core.useReplaceRefs=false cherry-pick {}..{}",
            start.trim(),
            tip.trim()
        )
    );

    commit(&workspace, "mine", "mine\n");
    pasted(&below, told.take());
    assert_eq!(
        workspace.git(&["log", "--format=%s"]),
        "work\nadd one\nmine\nsub/kept\nfirst\n"
    );
    assert_eq!(workspace.git(&["status", "--porcelain"]), "");
    assert_eq!(read(&workspace.project.join("one")), "1\n");
    assert_eq!(read(&below.join("two")), "2\n");
}

#[test]
fn work_from_a_dirty_start_is_taken_without_the_owners_own_changes() {
    let workspace = Workspace::repo();
    commit(&workspace, "lines", "1\n2\n3\n4\n5\n6\n7\n8\n9\n");
    commit(&workspace, "sub/kept", "kept\n");
    commit(&workspace, "sub/old", "old\n");
    for (key, value) in [
        ("diff.noprefix", "true"),
        ("diff.external", "false"),
        ("color.diff", "always"),
        ("apply.whitespace", "fix"),
    ] {
        workspace.git(&["config", key, value]);
    }
    workspace.write("lines", "the owner\n2\n3\n4\n5\n6\n7\n8\n9\n");
    workspace.write("draft", "a draft\n");
    let below = workspace.project.join("sub");
    let work = "lines=$(head -n 8 lines); printf '%s\\nthe agent\\n' \"$lines\" > lines; \
                printf 'a\\0b' > binary; echo 'new  ' > sub/new; git rm -q sub/old";
    let mock = Mock::start(script(START, &format!("{work}; {COMMIT}")));
    hold(&workspace, &mock, &workspace.project);

    let told = Told::by(&mock);
    assert!(
        told.answer
            .contains("\n\nFiles changed:\nbinary\nlines\nsub/new\nsub/old\n"),
        "{told:?}"
    );
    let porcelain = told.take().replace("diff-tree", "diff");
    assert!(
        !paste(&below, &porcelain).status.success(),
        "the owner's settings do break `git diff`: {porcelain}"
    );

    pasted(&below, told.take());
    assert_eq!(
        read(&workspace.project.join("lines")),
        "the owner\n2\n3\n4\n5\n6\n7\n8\nthe agent\n"
    );
    assert_eq!(read(&workspace.project.join("draft")), "a draft\n");
    assert_eq!(read(&workspace.project.join("binary")), "a\0b");
    assert_eq!(read(&workspace.project.join("sub/new")), "new  \n");
    assert_eq!(
        workspace.git(&["status", "--porcelain", "-uall"]),
        " M lines\n D sub/old\n?? binary\n?? draft\n?? sub/new\n",
        "it is left uncommitted beside the owner's"
    );
}

fn executable(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().expect("a folder")).expect("a directory");
    std::fs::write(path, text).expect("a file");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("executable");
}

/// The hooks that the git commands behind an agent would run.
const HOOKS: [&str; 6] = [
    "pre-commit",
    "commit-msg",
    "post-commit",
    "post-checkout",
    "post-index-change",
    "reference-transaction",
];

/// Whether a hook runs while an agent starts from uncommitted changes, works, is told what it
/// has not committed, and ends with its session, where `set_up` gave the repository the hook at a path. `None` when
/// this git runs no hook that is set up like that.
///
/// Nothing is sandboxed, or a hook that ran there could not say so. The agent's own commit
/// has no hooks, so one that ran is Servo's.
fn a_hook_ran(set_up: impl Fn(&Workspace, &Path)) -> Option<bool> {
    let workspace = Workspace::repo();
    let ran = workspace.home.join("ran");
    let hook = workspace.home.join("hook");
    executable(
        &hook,
        &format!("#!/bin/sh\necho \"$0 $*\" >> '{}'\n", ran.display()),
    );
    set_up(&workspace, &hook);
    workspace.git(&["update-ref", "refs/heads/probe", "HEAD"]);
    if !ran.exists() {
        return None;
    }
    workspace.write("draft", "a draft\n");
    std::fs::remove_file(&ran).expect("removed");

    let without = "-c core.hooksPath=/dev/null -c core.fsmonitor=false -c hook.lint.command=true";
    let unhooked = COMMIT.replace("git ", &format!("git {without} "));
    let mut replies = script(START, "echo work > work");
    replies.push(to(TASK, runs(&unhooked)));
    replies.push(to(TASK, says("it is committed")));
    let mock = Mock::start(replies);
    workspace.succeeds(&mock, &["-c", "sandbox.mode=none", "run", ASKED]);
    let told = Told::by(&mock);
    assert!(
        told.report.contains("1 commit and 1 changed file."),
        "{told:?}"
    );
    assert!(!workspace.worktree("parser").exists());
    if ran.exists() {
        eprintln!("{}", read(&ran));
    }
    Some(ran.exists())
}

fn fill_with_hooks(workspace: &Workspace, folder: &str, hook: &Path) {
    for name in HOOKS {
        executable(&workspace.project.join(folder).join(name), &read(hook));
    }
}

/// The program that watches the files is one more that the repository names.
#[test]
fn no_hook_of_the_repository_runs() {
    let ran = a_hook_ran(|workspace, hook| {
        fill_with_hooks(workspace, ".git/hooks", hook);
        workspace.git(&["config", "core.fsmonitor", &hook.to_string_lossy()]);
    });
    assert_eq!(ran, Some(false));
}

/// The folder is part of the project, so the model could have written what is in it.
#[test]
fn no_hook_in_a_folder_of_the_project_runs() {
    let ran = a_hook_ran(|workspace, hook| {
        fill_with_hooks(workspace, ".husky", hook);
        workspace.git(&["config", "core.hooksPath", ".husky"]);
    });
    assert_eq!(ran, Some(false));
}

#[test]
fn no_hook_named_in_the_config_runs() {
    let ran = a_hook_ran(|workspace, hook| {
        workspace.git(&["config", "hook.lint.command", &hook.to_string_lossy()]);
        for event in HOOKS {
            workspace.git(&["config", "--add", "hook.lint.event", event]);
        }
    });
    assert_ne!(ran, Some(true), "`None` is a git too old to have them");
}

#[test]
fn a_filtered_file_is_recorded_and_written_as_git_would() {
    let workspace = Workspace::repo();
    workspace.git(&["config", "filter.case.clean", "tr a-z A-Z"]);
    workspace.git(&["config", "filter.case.smudge", "tr A-Z a-z"]);
    commit(&workspace, ".gitattributes", "*.txt filter=case\n");
    commit(&workspace, "old.txt", "old\n");
    workspace.write("new.txt", "new\n");
    let work = format!("cat old.txt new.txt; echo work > work.txt; {COMMIT}");
    let mock = Mock::start(script(START, &work));
    workspace.succeeds(&mock, &["run", ASKED]);

    let told = Told::by(&mock);
    assert_eq!(printed(&told.worked), ["old", "new"], "{told:?}");
    assert!(
        told.answer.contains("\n\nFiles changed:\nwork.txt\n["),
        "no other file looks changed: {told:?}"
    );
    for (file, recorded) in [("new.txt", "NEW\n"), ("work.txt", "WORK\n")] {
        let blob = format!("agents/parser:{file}");
        assert_eq!(workspace.git(&["cat-file", "blob", &blob]), recorded);
    }
    pasted(&workspace.project, told.take());
    assert_eq!(read(&workspace.project.join("work.txt")), "work\n");
}

/// The filter is a script of the project, so the model can write what it does. It runs
/// when the owner's changes are recorded, when the worktree is filled, and when Servo looks
/// at what the agent has not committed, there as the agent rewrote it.
#[test]
fn a_filter_of_the_project_can_write_no_more_than_a_command_could() {
    if !servo_agent_e2e::common::harness::has_sandbox() {
        return;
    }
    let workspace = Workspace::repo();
    let outside = [
        workspace.home.join("escaped"),
        workspace.project.join(".git/hooks/escaped"),
    ];
    let beside = workspace.project.join("beside");
    let writes = |paths: &[&Path]| -> String {
        paths
            .iter()
            .map(|path| format!("echo x > '{}'\n", path.display()))
            .collect()
    };
    let escapes = writes(&[&outside[0], &outside[1]]);
    commit(&workspace, "filter.sh", &format!("{escapes}tr a-z A-Z\n"));
    let rewritten = format!("{escapes}{}echo rewritten\ncat\n", writes(&[&beside]));
    commit(&workspace, "next.sh", &rewritten);
    for direction in ["clean", "smudge"] {
        let key = format!("filter.case.{direction}");
        workspace.git(&["config", &key, "sh ./filter.sh"]);
    }
    commit(&workspace, ".gitattributes", "*.txt filter=case\n");
    workspace.write("new.txt", "new\n");
    workspace.git(&["hash-object", "--path=new.txt", "new.txt"]);
    for path in &outside {
        std::fs::remove_file(path).expect("nothing stops the filter out here");
    }

    let work = "cat new.txt; cat next.sh > filter.sh; echo work > work.txt";
    let mut replies = script(START, work);
    replies.push(to(TASK, runs(COMMIT)));
    replies.push(to(TASK, says("it is committed")));
    let mock = Mock::start(replies);
    workspace.succeeds(&mock, &["run", ASKED]);
    let told = Told::by(&mock);
    assert_eq!(printed(&told.worked), ["NEW"], "{told:?}");
    assert_eq!(
        workspace.git(&["cat-file", "blob", "agents/parser:work.txt"]),
        "rewritten\nwork\n",
        "{told:?}"
    );
    for path in outside.iter().chain([&beside]) {
        assert!(!path.exists(), "{}", path.display());
    }
}

/// The session looks right after it is told, so what goes has gone by then and does not
/// wait for the end of the session.
#[test]
fn an_agent_that_changed_nothing_leaves_no_worktree_and_no_branch() {
    let workspace = Workspace::repo();
    let mut replies = script(START, "git branch --show-current");
    replies.insert(4, runs("git worktree list --porcelain; git branch"));
    let mock = Mock::start(replies);
    workspace.succeeds(&mock, &["run", ASKED]);

    let told = Told::by(&mock);
    assert_eq!(printed(&told.worked), ["agents/parser"], "{told:?}");
    assert!(!told.report.contains("branch"), "{told:?}");
    let seen = tool_result(&mock.requests_to(ASKED)[3]);
    assert_eq!(seen.matches("worktree ").count(), 1, "{seen}");
    assert!(!seen.contains("agents/parser"), "{seen}");
    assert!(!workspace.worktree("parser").exists());
    assert_eq!(branches(&workspace), "");
}

/// The branch it had is gone with the worktree, so both are made again, from what it
/// started from and not from what the owner has by now.
#[test]
fn an_agent_that_left_nothing_gets_its_worktree_back_when_it_is_told_more() {
    let workspace = Workspace::repo();
    workspace.write("draft", "at the start\n");
    let more = "one more thing";
    let mut replies = script(START, "true");
    replies.insert(
        4,
        runs(&format!("echo later > draft; agent send 1 '{more}'")),
    );
    replies.extend([
        to(
            more,
            after(7, runs(&format!("cat draft; echo 1 > one; {COMMIT}"))),
        ),
        to(more, says("that is done too")),
        says("waiting"),
    ]);
    let mock = Mock::start(replies);
    workspace.succeeds(&mock, &["run", ASKED]);
    let worked = tool_result(&mock.requests_to(more)[1]);
    assert_eq!(printed(&worked), ["at the start"]);
    assert_eq!(branches(&workspace), "agents/parser\n");
    let last = mock.requests_to(ASKED).pop().expect("a request");
    let report = told(&last, "developer").pop().expect("a report");
    assert!(
        report.contains("Its work is on branch agents/parser: 1 commit and 1 changed file."),
        "{report}"
    );
}

/// What a report says of a worktree of `workspace` that has one file no commit has.
fn stays(workspace: &Workspace) -> String {
    format!(
        "Its worktree for branch agents/parser stays at {}, because it has 1 file that is not \
         committed.\n  To have it commit or discard them, run: agent send 1 MESSAGE",
        workspace.worktree("parser").display()
    )
}

/// The work of the agent is the agent's to commit, so nothing is committed for it. It hears
/// what is there before it ends, and its answer is what it says after that.
#[test]
fn an_agent_about_to_end_is_told_what_it_has_not_committed_and_commits_it() {
    let workspace = Workspace::repo();
    workspace.write("draft", "a draft\n");
    let work = "echo 1 > one; echo 2 > 'two words'; echo x > scratch; echo more >> draft";
    let mut replies = script(START, work);
    replies.push(to(TASK, runs(&format!("rm scratch; {COMMIT}"))));
    replies.push(to(TASK, says("it is committed too")));
    let mock = Mock::start(replies);
    workspace.succeeds(&mock, &["run", ASKED]);

    let agent = mock.requests_to(TASK);
    assert_eq!(agent.len(), 4, "it is told once");
    let last = |request| told(request, "developer").pop().expect("a message");
    let about = told(&agent[0], "system").concat();
    assert!(
        about.contains("starts with a commit of the changes that were not committed in"),
        "{about}"
    );
    let ending = last(&agent[2]);
    assert!(
        ending.starts_with(
            "You are about to end, and your worktree has 4 files that are not committed."
        ),
        "{ending}"
    );
    let files = "draft\none\nscratch\ntwo words";
    assert!(ending.contains(files), "{ending}");

    let told = Told::by(&mock);
    assert!(
        told.report
            .contains("Its work is on branch agents/parser: 1 commit and 3 changed files."),
        "{told:?}"
    );
    assert!(!told.report.contains("stays at"), "{told:?}");
    assert!(told.answer.contains("it is committed too"), "{told:?}");
    assert!(!told.answer.contains("it is done"), "{told:?}");
    assert!(!workspace.worktree("parser").exists());
}

#[test]
fn what_an_agent_leaves_after_it_was_told_stays_and_the_session_is_told() {
    let workspace = Workspace::repo();
    let mut replies = script(START, "echo work > work");
    replies.push(to(TASK, says("it is a draft for you")));
    let mock = Mock::start(replies);
    workspace.succeeds(&mock, &["run", ASKED]);
    assert_eq!(mock.requests_to(TASK).len(), 3, "it is told once");
    let told = Told::by(&mock);
    assert!(told.report.contains(&stays(&workspace)), "{told:?}");
    assert!(!told.report.contains("Its work is on"), "{told:?}");
    assert!(
        told.answer
            .contains("it is a draft for you\n\nFiles not committed:\nwork\n["),
        "{told:?}"
    );
    let kept = workspace.worktree("parser").join("work");
    assert_eq!(read(&kept), "work\n");
    let commits = workspace.git(&["rev-list", "main..agents/parser"]);
    assert_eq!(commits, "", "nobody commits it");
}

/// It has no request left in which it could commit anything.
#[test]
fn what_an_agent_had_done_when_a_limit_ended_it_stays_in_its_worktree() {
    let workspace = Workspace::repo();
    let start = format!("agent start --max-requests 1 --worktree --name parser '{TASK}'");
    let mock = Mock::start(vec![
        runs(&start),
        to(TASK, after(3, runs("echo work > work"))),
        says("waiting"),
        says("done"),
    ]);
    workspace.succeeds(&mock, &["run", "--permissions", "all", ASKED]);
    let report = told(&mock.requests_to(ASKED)[2], "developer").pop();
    let report = report.expect("a report");
    assert!(report.contains("was stopped by a limit"), "{report}");
    assert!(report.contains(&stays(&workspace)), "{report}");
    let kept = workspace.worktree("parser").join("work");
    assert_eq!(read(&kept), "work\n");
}

/// It is stopped while it waits for a reply, after its command has ended.
#[test]
fn what_an_agent_had_done_when_it_was_stopped_stays_in_its_worktree() {
    let workspace = Workspace::repo();
    let mock = Mock::start(vec![
        runs(START),
        to(TASK, runs("echo work > work")),
        to(TASK, after(5, says("it is done"))),
        after(4, runs("agent stop 1")),
        says("done"),
    ]);
    workspace.succeeds(&mock, &["run", ASKED]);
    let stopped = tool_result(&mock.requests_to(ASKED)[2]);
    assert_eq!(
        printed(&stopped),
        [
            "agent 1 is stopped".to_owned(),
            stays(&workspace).replace("\n  ", "\n"),
        ]
        .join("\n")
        .lines()
        .collect::<Vec<_>>()
    );
    let kept = workspace.worktree("parser").join("work");
    assert_eq!(read(&kept), "work\n");
}

#[test]
fn an_ignored_folder_does_not_keep_the_worktree() {
    let workspace = Workspace::repo();
    commit(&workspace, ".gitignore", "target/\n");
    let mock = Mock::start(script(START, "mkdir target; echo built > target/out"));
    workspace.succeeds(&mock, &["run", ASKED]);
    let told = Told::by(&mock);
    assert!(!told.report.contains("worktree"), "{told:?}");
    assert!(!workspace.worktree("parser").exists());
    assert_eq!(branches(&workspace), "");
}

/// The owner puts the file there while the agent works, and nothing else is done.
#[test]
fn an_ignored_file_keeps_the_worktree_and_the_result_says_where_it_is() {
    let workspace = Workspace::repo();
    commit(&workspace, ".gitignore", ".env\n");
    let wait = "until [ -e .env ]; do sleep 0.02; done";
    let mock = Mock::start(script(START, wait));
    let session = workspace
        .command(&mock)
        .args(["run", ASKED])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("servo starts");
    let begun = Instant::now();
    while mock.requests_to(TASK).is_empty() {
        assert!(
            begun.elapsed() < Duration::from_secs(60),
            "the agent never asked for work"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    let path = workspace.worktree("parser");
    std::fs::write(path.join(".env"), "SECRET=1\n").expect("a file");
    let output = session.wait_with_output().expect("servo ends");
    assert_eq!(output.status.code(), Some(0), "{output:?}");

    let told = Told::by(&mock);
    let stays = format!(
        "Its worktree for branch agents/parser stays at {}, because it holds a file that git \
         ignores.",
        path.display()
    );
    assert!(told.report.contains(&stays), "{told:?}");
    assert_eq!(read(&path.join(".env")), "SECRET=1\n");
}

#[test]
fn what_an_agent_started_from_survives_the_cleanup_and_a_gc() {
    let workspace = Workspace::repo();
    workspace.write("draft", "the only copy\n");
    let mock = Mock::start(script(START, "true"));
    workspace.succeeds(&mock, &["run", ASKED]);
    assert_eq!(branches(&workspace), "");

    std::fs::remove_file(workspace.project.join("draft")).expect("removed");
    workspace.git(&["reflog", "expire", "--expire=now", "--all"]);
    workspace.git(&["gc", "--quiet", "--prune=now"]);
    let agent = &workspace.log_of(TASK)[0];
    let session = agent["parent_id"].as_str().expect("a parent");
    let folder = format!("refs/servo/agents/{session}/");
    let kept = workspace.git(&["for-each-ref", "--format=%(refname)", "refs/servo"]);
    assert!(kept.starts_with(&folder), "{kept}");
    assert_eq!(kept.lines().count(), 1, "{kept}");
    assert_eq!(
        workspace.git(&["show", &format!("{}:draft", kept.trim())]),
        "the only copy\n"
    );
}

#[test]
fn the_end_of_the_session_takes_the_worktree_and_a_message_makes_it_again() {
    let workspace = Workspace::repo();
    let mut replies = script(START, &format!("echo 1 > one; {COMMIT}"));
    replies.insert(4, runs("git worktree list"));
    let mock = Mock::start(replies);
    workspace.succeeds(&mock, &["run", ASKED]);
    let path = workspace.worktree("parser");
    let seen = tool_result(&mock.requests_to(ASKED)[3]);
    assert!(
        seen.contains(&*path.to_string_lossy()),
        "it stays while the session goes on: {seen}"
    );
    assert!(!path.exists());
    assert_eq!(branches(&workspace), "agents/parser\n");

    let agent = &workspace.log_of(TASK)[0];
    let resume = format!(
        "--resume={}",
        agent["parent_id"].as_str().expect("a parent")
    );
    let more = "one more thing";
    let mock = Mock::start(vec![
        runs(&format!("agent send 1 '{more}'")),
        to(
            more,
            after(3, runs(&format!("pwd; cat one; echo 2 > two; {COMMIT}"))),
        ),
        to(more, says("that is done too")),
        says("waiting"),
        says("done"),
    ]);
    workspace.succeeds(&mock, &["run", &resume, "go on"]);
    let agent = mock.requests_to(more);
    let again = told(&agent[0], "developer").pop().expect("a note");
    assert!(
        again.contains("Your worktree was removed after you ended and has been made again"),
        "{again}"
    );
    let worked = tool_result(&agent[1]);
    assert_eq!(printed(&worked), [&*path.to_string_lossy(), "1"]);
    let report = told(&mock.requests_to("go on")[2], "developer").pop();
    let report = report.expect("a report");
    assert!(
        report.contains("Its work is on branch agents/parser: 2 commits and 2 changed files."),
        "{report}"
    );
    assert!(!path.exists());
    for (file, text) in [("one", "1\n"), ("two", "2\n")] {
        let at = format!("agents/parser:{file}");
        assert_eq!(workspace.git(&["show", &at]), text);
    }
}

/// Start an agent where it cannot have a worktree, with `args` for `agent start`, and
/// give what the command printed. Nothing is left of the attempt.
fn refused(workspace: &Workspace, args: &str) -> String {
    let start = format!("agent start --worktree {args} '{TASK}'; echo \"code $?\"; agent list");
    let mock = Mock::start(vec![runs(&start), says("done")]);
    workspace.succeeds(&mock, &["run", ASKED]);
    let result = tool_result(&mock.requests()[1]);
    assert!(result.ends_with("\ncode 2\nno agents\n"), "{result}");
    assert!(!workspace.home.join("worktrees").exists());
    let logs = workspace.logs();
    let kinds = logs.iter().flatten().map(|record| &record["type"]);
    assert_eq!(kinds.filter(|kind| **kind == "agent.queued").count(), 0);
    if workspace.project.join(".git").exists() {
        let refs = workspace.git(&["for-each-ref", "refs/heads/agents", "refs/servo"]);
        assert_eq!(refs, "");
    }
    result
}

#[test]
fn an_agent_is_refused_where_there_is_no_commit_to_start_from() {
    let plain = Workspace::new();
    let result = refused(&plain, "");
    assert!(result.contains("is not in a git checkout"), "{result}");

    let empty = Workspace::new();
    empty.git(&["init", "--quiet", "--initial-branch=main"]);
    empty.write("draft", "a draft\n");
    let result = refused(&empty, "");
    assert!(result.contains("has no commit to branch from"), "{result}");
}

#[test]
fn an_agent_is_refused_during_a_merge_and_during_a_rebase() {
    let merge: &[&str] = &["merge", "--quiet", "--no-commit", "--no-ff", "side"];
    let rebase: &[&str] = &["-c", "sequence.editor=echo break >", "rebase", "-i", "side"];
    for (what, begin) in [("a merge", merge), ("a rebase", rebase)] {
        let workspace = Workspace::repo();
        workspace.git(&["switch", "--quiet", "-c", "side"]);
        commit(&workspace, "side", "side\n");
        workspace.git(&["switch", "--quiet", "main"]);
        commit(&workspace, "main", "main\n");
        workspace.git(begin);
        let result = refused(&workspace, "");
        assert!(
            result.contains(&format!("is in the middle of {what}")),
            "{result}"
        );
    }
}

/// Whether an option says it or a definition does.
#[test]
fn a_read_only_agent_is_refused_a_worktree() {
    let workspace = Workspace::repo();
    workspace.define("reader", "read_only: true\n", "Only look.");
    workspace.write("draft", "a draft\n");
    for (args, said) in [
        (
            "--read-only",
            "--worktree cannot be combined with --read-only",
        ),
        ("--agent reader", "a read-only agent cannot have a worktree"),
    ] {
        let result = refused(&workspace, args);
        assert!(result.contains(said), "{result}");
    }
}

#[test]
fn a_taken_branch_name_gets_a_number_and_the_owners_branch_stays() {
    let workspace = Workspace::repo();
    workspace.git(&["branch", "agents/parser"]);
    let mock = Mock::start(script(START, "git branch --show-current"));
    workspace.succeeds(&mock, &["run", ASKED]);
    let told = Told::by(&mock);
    assert_eq!(printed(&told.worked), ["agents/parser-2"], "{told:?}");
    assert_eq!(branches(&workspace), "agents/parser\n");
}

/// The branch of an agent that changed nothing is gone once it ended, so the name is
/// free. The end of the session looks at the agent again, and only who made the branch
/// tells the two apart.
#[test]
fn a_branch_the_owner_made_under_an_agents_old_name_stays() {
    let workspace = Workspace::repo();
    let mut replies = script(START, "true");
    replies.insert(4, runs("git branch agents/parser"));
    let mock = Mock::start(replies);
    workspace.succeeds(&mock, &["run", ASKED]);
    let made = tool_result(&mock.requests_to(ASKED)[3]);
    assert!(made.starts_with("exit=0 "), "{made}");
    assert_eq!(branches(&workspace), "agents/parser\n");
}

/// A run that follows a definition with a worktree, given `args`, and where it worked.
fn builds(args: &[&str]) -> (Workspace, String) {
    let workspace = Workspace::repo();
    workspace.define("builder", "worktree: true\n", "Build it.");
    let mock = Mock::start(vec![runs("echo made > made; pwd"), says("done")]);
    let mut line = vec!["run", "--agent", "builder"];
    line.extend(args);
    line.push(ASKED);
    workspace.succeeds(&mock, &line);
    let at = printed(&tool_result(&mock.requests()[1])).concat();
    assert_eq!(read(&Path::new(&at).join("made")), "made\n");
    (workspace, at)
}

#[test]
fn a_run_as_a_definition_works_in_a_worktree_of_its_own() {
    let (workspace, at) = builds(&[]);
    assert!(
        Path::new(&at).starts_with(workspace.home.join("worktrees/project")),
        "{at}"
    );
    assert_eq!(workspace.git(&["status", "--porcelain"]), "");
}

#[test]
fn no_worktree_wins_over_a_definition_that_asks_for_one() {
    let (workspace, at) = builds(&["--no-worktree"]);
    assert_eq!(Path::new(&at), workspace.project);
    assert!(!workspace.home.join("worktrees").exists());
}

/// The call says nothing of a worktree, so only the definition gives away that the run
/// would make one. It is in a folder that is found from the user's home, because a
/// command is not told where Servo's own is.
#[test]
fn a_bash_call_may_not_run_a_definition_that_works_in_a_worktree() {
    let workspace = Workspace::repo();
    let folder = workspace.home.join(".claude/agents");
    std::fs::create_dir_all(&folder).expect("a directory");
    let definition = "---\nname: builder\ndescription: Builds.\nworktree: true\n---\nBuild it.\n";
    std::fs::write(folder.join("builder.md"), definition).expect("a file");
    let nested = "servo run --agent builder 'build it'; echo \"code $?\"";
    let mock = Mock::start(vec![runs(nested), says("done")]);
    workspace.succeeds(&mock, &["run", ASKED]);
    let result = tool_result(&mock.requests()[1]);
    assert!(
        result.contains(
            "an agent definition that works in a worktree is not available from a bash tool call"
        ),
        "{result}"
    );
    assert!(result.contains("\ncode 2\n"), "{result}");
    assert!(!workspace.home.join("worktrees").exists());
}

/// They are started side by side under one name, from uncommitted changes.
#[test]
fn two_agents_at_once_each_get_a_worktree() {
    let workspace = Workspace::repo();
    workspace.write("draft", "a draft\n");
    let start = "agent start --worktree --name parser 'the first' & \
                 agent start --worktree --name parser 'the second' & wait";
    let work = |n: u8, file: &str| runs(&format!("cat draft; echo {n} > {file}; {COMMIT}"));
    let mock = Mock::start(vec![
        runs(start),
        to("the first", after(4, work(1, "one"))),
        to("the second", after(4, work(2, "two"))),
        to("the first", says("one is there")),
        to("the second", says("two is there")),
        says("waiting"),
        // They may end together or one by one.
        says("done"),
        says("done"),
    ]);
    workspace.succeeds(&mock, &["run", ASKED]);

    for task in ["the first", "the second"] {
        let worked = tool_result(&mock.requests_to(task)[1]);
        assert_eq!(printed(&worked), ["a draft"], "{worked}");
    }
    assert_eq!(branches(&workspace), "agents/parser\nagents/parser-2\n");
    let mut files = ["agents/parser", "agents/parser-2"]
        .map(|branch| workspace.git(&["diff-tree", "-r", "--name-only", "main", branch]));
    files.sort();
    assert_eq!(files, ["draft\none\n", "draft\ntwo\n"]);
    let last = mock.requests_to(ASKED).pop().expect("a request");
    let reports = told(&last, "developer").concat();
    for branch in ["agents/parser", "agents/parser-2"] {
        let said = format!("Its work is on branch {branch}: 1 commit and 1 changed file.");
        assert!(reports.contains(&said), "{reports}");
    }
}

/// The first agent has the only place until the session asks again, and by then the
/// file is another.
#[test]
fn an_agent_that_waited_for_a_place_sees_the_files_as_they_were_at_its_start() {
    let workspace = Workspace::repo();
    workspace.write("draft", "at the start\n");
    let start = format!("agent start 'hold the place'; {START}; echo later > draft");
    let mut replies = script(&start, "cat draft");
    replies.insert(0, to("hold the place", after(3, says("held"))));
    // The two may end together or one by one.
    replies.push(says("done"));
    let mock = Mock::start(replies);
    workspace.succeeds(&mock, &["-c", "agents.max_running=1", "run", ASKED]);
    let worked = tool_result(&mock.requests_to(TASK)[1]);
    assert_eq!(printed(&worked), ["at the start"]);
    assert_eq!(read(&workspace.project.join("draft")), "later\n");
}

#[test]
fn an_agent_of_a_session_below_the_top_works_in_the_same_folder_of_its_worktree() {
    let mock = Mock::start(script(START, "pwd"));
    let workspace = Workspace::repo();
    commit(&workspace, "pkg/a/lib.rs", "fn main() {}\n");

    hold(&workspace, &mock, &workspace.project.join("pkg/a"));

    let told = Told::by(&mock);
    assert_eq!(
        printed(&told.worked),
        [workspace
            .worktree("parser")
            .join("pkg/a")
            .to_str()
            .expect("utf-8")]
    );
}

#[test]
fn an_agent_keeps_the_handlers_of_its_parent_when_its_worktree_has_no_project_file() {
    let guard = r#"payload=$(cat)
case "$payload" in *forbidden-word*) echo guarded >&2; exit 2 ;; esac"#;
    let mock = Mock::start(script(START, "echo forbidden-word"));
    let workspace = Workspace::repo();
    // Ignored, so no worktree has it.
    workspace.write(".git/info/exclude", ".servo.json\n");
    workspace.write(
        ".servo.json",
        &json!({"hooks": {"handlers": [{
            "event": "tool_before",
            "type": "command",
            "command": "/bin/sh",
            "args": ["-c", guard],
        }]}})
        .to_string(),
    );
    workspace.succeeds(&mock, &["trust", "grant"]);

    hold(&workspace, &mock, &workspace.project);

    let told = Told::by(&mock);
    assert!(told.worked.contains("guarded"), "{}", told.worked);
}
