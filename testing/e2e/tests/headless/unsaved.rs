//! `--no-session`: what is left once a run has ended, what is left when it was cut off,
//! and who sees it meanwhile.

use std::path::Path;
use std::process::Command;

use serde_json::json;
use servo_agent_e2e::common::agents::{
    COMMIT, Running, Workspace, asks, git, never, runs, says, stderr, to, wait_until,
};
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::scenario::Reply;

/// Waits for every agent of the session it runs in.
const UNTIL_DONE: &str = "while agent list | grep -Eq 'queued|running'; do sleep 0.05; done";

/// How many entries `directory` of the home has.
fn entries(workspace: &Workspace, directory: &str) -> usize {
    std::fs::read_dir(workspace.home.join(directory)).map_or(0, Iterator::count)
}

fn nothing_is_left(workspace: &Workspace) {
    assert_eq!(entries(workspace, "sessions"), 0);
    assert_eq!(entries(workspace, "deleted"), 0);
}

/// Whether the process whose id is in `file` is there.
fn alive(file: &Path) -> bool {
    let pid = std::fs::read_to_string(file).expect("a process id");
    let kill = Command::new("kill").args(["-0", pid.trim()]).output();
    kill.expect("kill runs").status.success()
}

/// Wait until `servo` has exited, which it has although nobody asked how yet.
fn ended(servo: &Running) {
    wait_until("the process has exited", || {
        let ps = Command::new("ps")
            .args(["-o", "stat=", "-p", &servo.pid().to_string()])
            .output()
            .expect("ps runs");
        let state = String::from_utf8_lossy(&ps.stdout).trim().to_owned();
        state.is_empty() || state.starts_with('Z')
    });
}

/// A run that is not saved, in the middle of a command and with an agent that ended. The
/// command's process id is in `busy`.
fn working(workspace: &Workspace, mock: &Mock) -> Running {
    let servo = workspace.spawn(mock, &["run", "--no-session", "lead the work"]);
    let busy = workspace.project.join("busy");
    wait_until("the run is in its command", || {
        std::fs::read_to_string(&busy).is_ok_and(|pid| pid.ends_with('\n'))
    });
    assert_eq!(entries(workspace, "sessions"), 2);
    servo
}

/// What [`working`] is answered.
fn work() -> Mock {
    working_on("exec sleep 60")
}

/// The same with the rest of the command, once its process id is in `busy`.
fn working_on(rest: &str) -> Mock {
    let command = &format!("ask 'dig here'; echo $$ > busy; {rest}");
    Mock::start(vec![
        to("lead the work", asks(command)),
        to("dig here", says("dug")),
        to("lead the work", says("done")),
    ])
}

#[test]
fn a_run_that_ended_leaves_no_session_and_neither_do_its_agents() {
    let failure = Reply {
        status: Some(400),
        ..Reply::default()
    };
    for (last, code) in [(says("done"), 0), (failure, 1)] {
        let workspace = Workspace::new();
        let mock = Mock::start(vec![
            to("lead the work", asks("ask 'dig here'")),
            to("dig here", says("dug")),
            to("lead the work", last),
        ]);
        let output = workspace.servo(&mock, &["run", "--no-session", "lead the work"]);
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        assert!(!stderr(&output).contains("deleted"), "{}", stderr(&output));
        nothing_is_left(&workspace);
    }
}

#[test]
fn a_run_a_limit_stopped_is_deleted_and_is_not_told_to_resume() {
    let workspace = Workspace::new();
    let mock = Mock::start(vec![runs("true"), says("never asked")]);
    let args = [
        "-c",
        "budgeting.limits.requests=1",
        "run",
        "--no-session",
        "work",
    ];
    let output = workspace.servo(&mock, &args);
    assert_eq!(output.status.code(), Some(4), "{output:?}");
    let said = stderr(&output);
    assert!(said.contains("in your config, then run it again"), "{said}");
    assert!(!said.contains("resume"), "{said}");
    nothing_is_left(&workspace);
}

#[test]
fn an_answer_is_still_checked_and_streamed_when_nothing_is_kept() {
    let workspace = Workspace::new();
    workspace.configure(&json!({"providers": {"mock": {"models": {"scenario": {
        "capabilities": {"request_params": ["response_format"]}
    }}}}}));
    workspace.write("s.json", r#"{"type": "object", "required": ["count"]}"#);
    let args = [
        "run",
        "--no-session",
        "--max-requests",
        "5",
        "--output-schema",
        "s.json",
        "--json",
        "count",
    ];
    let mock = Mock::start(vec![runs("true"), says(r#"{"count": 3}"#)]);
    let output = workspace.succeeds(&mock, &args);
    let printed = String::from_utf8(output.stdout).expect("text");
    let last: serde_json::Value =
        serde_json::from_str(printed.lines().last().expect("events")).expect("JSON");
    assert_eq!(last["type"], "run.result");
    assert_eq!(last["value"], json!({"count": 3}));
    nothing_is_left(&workspace);
}

#[test]
fn what_a_killed_run_left_is_stopped_and_deleted_by_the_next_servo() {
    for next in ["run", "terminal"] {
        let workspace = Workspace::new();
        let mock = work();
        working(&workspace, &mock).kill();
        let busy = workspace.project.join("busy");
        assert!(alive(&busy) && entries(&workspace, "sessions") == 2);

        let mock = Mock::start(vec![says("hello")]);
        if next == "run" {
            workspace.succeeds(&mock, &["run", "greet"]);
            assert_eq!(entries(&workspace, "sessions"), 1);
        } else {
            let _terminal = workspace.terminal(&mock, &[]);
            wait_until("the run is deleted", || workspace.logs().is_empty());
        }
        wait_until("its command is stopped", || !alive(&busy));
        assert_eq!(entries(&workspace, "deleted"), 0);
    }
}

#[test]
fn an_interrupted_run_is_deleted_and_an_impatient_one_by_the_next_servo() {
    let interrupt = |pid: u32| {
        let sent = Command::new("kill")
            .args(["-INT", &pid.to_string()])
            .status();
        assert!(sent.expect("kill runs").success());
    };
    // One interrupt lets the run end by itself.
    let workspace = Workspace::new();
    let mock = work();
    let servo = working(&workspace, &mock);
    interrupt(servo.pid());
    ended(&servo);
    drop(servo);
    nothing_is_left(&workspace);

    // The second does not wait for a command that is slow to stop.
    let workspace = Workspace::new();
    let mock = working_on("trap 'echo > told' INT TERM; while :; do sleep 0.1; done");
    let servo = working(&workspace, &mock);
    interrupt(servo.pid());
    let told = workspace.project.join("told");
    wait_until("the command is told to stop", || told.exists());
    interrupt(servo.pid());
    let busy = workspace.project.join("busy");
    ended(&servo);
    drop(servo);
    assert_eq!(
        entries(&workspace, "sessions"),
        2,
        "nothing was deleted yet"
    );
    workspace.succeeds(&Mock::start(vec![says("hello")]), &["run", "greet"]);
    assert_eq!(entries(&workspace, "sessions"), 1);
    wait_until("its command is stopped", || !alive(&busy));
}

#[test]
fn a_run_that_is_still_going_is_seen_by_nobody_and_deleted_by_nobody() {
    let workspace = Workspace::new();
    let mock = work();
    let servo = working(&workspace, &mock);
    let ids: Vec<String> = std::fs::read_dir(workspace.home.join("sessions"))
        .expect("the store")
        .map(|entry| {
            entry
                .expect("a session")
                .file_name()
                .into_string()
                .expect("text")
        })
        .collect();

    let other = Mock::start(vec![says("hello")]);
    let listed = workspace.succeeds(&other, &["session", "ls", "--all", "--json"]);
    let used = workspace.succeeds(&other, &["usage", "--json"]);
    for output in [listed, used] {
        let printed = String::from_utf8(output.stdout).expect("text");
        assert!(ids.iter().all(|id| !printed.contains(id)), "{printed}");
        assert!(!printed.contains("scenario"), "{printed}");
    }
    let refused = workspace.servo(&other, &["run", "-r", "go on"]);
    assert_eq!(refused.status.code(), Some(2), "{refused:?}");
    for id in &ids {
        let refused = workspace.servo(&other, &["run", &format!("-r={id}"), "go on"]);
        assert_eq!(refused.status.code(), Some(2), "{refused:?}");
        let said = stderr(&refused);
        assert!(said.contains("from a run that is not saved"), "{said}");
    }
    for args in [["fork", &ids[0]].as_slice(), &["rename", &ids[0], "mine"]] {
        let refused = workspace.servo(&other, &[&["session"], args].concat());
        assert_ne!(refused.status.code(), Some(0), "{refused:?}");
        let said = stderr(&refused);
        assert!(said.contains("from a run that is not saved"), "{said}");
    }

    workspace.succeeds(&other, &["run", "greet"]);
    assert!(
        ids.iter()
            .all(|id| workspace.home.join("sessions").join(id).exists())
    );
    assert!(alive(&workspace.project.join("busy")));
    drop(servo);
}

#[test]
fn a_run_that_is_not_saved_asks_for_no_title() {
    let workspace = Workspace::new();
    workspace.configure(&json!({"session": {"auto_title": true}}));
    let mock = Mock::start(vec![says("hello")]);
    workspace.succeeds(&mock, &["run", "--no-session", "greet"]);
    assert_eq!(mock.received(), 1);
}

#[test]
fn a_worktree_and_its_branch_outlive_the_run() {
    let workspace = Workspace::repo();
    let mock = Mock::start(vec![runs("echo made > made.txt"), says("done")]);
    let args = ["run", "--no-session", "--worktree=parser", "make it"];
    workspace.succeeds(&mock, &args);
    nothing_is_left(&workspace);
    let list = workspace.git(&["worktree", "list", "--porcelain"]);
    let path = list
        .lines()
        .filter_map(|line| line.strip_prefix("worktree "))
        .find(|path| path.ends_with("parser"))
        .unwrap_or_else(|| panic!("the worktree is in {list}"));
    assert!(Path::new(path).join("made.txt").exists());
}

#[test]
fn what_an_agent_started_from_is_kept_only_as_the_last_copy() {
    let refs = |workspace: &Workspace| {
        let refs = workspace.git(&["for-each-ref", "--format=%(refname)", "refs/servo"]);
        refs.trim().to_owned()
    };
    for (dirty, change) in [(false, false), (true, true), (true, false)] {
        let workspace = Workspace::repo();
        if dirty {
            workspace.write("draft", "not committed\n");
        }
        let command = format!("agent start --worktree --name builder 'build it'\n{UNTIL_DONE}");
        let work = match change {
            true => format!("echo built > built; {COMMIT}"),
            false => "true".to_owned(),
        };
        let mock = Mock::start(vec![
            to("lead the work", runs(&command)),
            to("build it", runs(&work)),
            to("build it", says("built")),
            to("lead the work", says("done")),
            to("lead the work", says("done")),
        ]);
        let output = workspace.succeeds(&mock, &["run", "--no-session", "lead the work"]);
        nothing_is_left(&workspace);
        let (refs, said) = (refs(&workspace), stderr(&output));
        // An agent that changed nothing has no branch left, so nothing else has what the
        // owner had not committed.
        if dirty && !change {
            assert!(refs.ends_with("/builder"), "{refs}");
            assert!(
                said.contains(&format!("git update-ref --no-deref -d {refs} deletes it")),
                "{said}"
            );
            let draft = workspace.git(&["show", &format!("{refs}:draft")]);
            assert_eq!(draft, "not committed\n");
        } else {
            assert_eq!(refs, "", "{said}");
            assert!(!said.contains("refs/servo"), "{said}");
        }
    }
}

#[test]
fn the_worktree_of_an_agent_a_crash_cut_off_stays_and_is_named() {
    let workspace = Workspace::repo();
    let mock = Mock::start(vec![
        to(
            "lead the work",
            runs("agent start --worktree --name builder 'build it'; exec sleep 60"),
        ),
        to("build it", runs("echo built > built.txt")),
        to("build it", never()),
    ]);
    let servo = workspace.spawn(&mock, &["run", "--no-session", "lead the work"]);
    wait_until("the agent has worked", || {
        mock.requests_to("build it").len() == 2
    });
    servo.kill();

    let mock = Mock::start(vec![says("hello")]);
    let output = workspace.succeeds(&mock, &["run", "greet"]);
    let path = workspace.worktree("builder");
    let said = stderr(&output);
    let named = format!("an agent's worktree stays at {}", workspace.shown(&path));
    assert!(said.contains(&named), "{said}");
    assert!(path.join("built.txt").exists());
    let branch = git(&path, &["branch", "--show-current"]);
    assert_eq!(branch.trim(), "agents/builder");
    assert_eq!(entries(&workspace, "sessions"), 1);
}

/// The run's own listener for signals has ended by then, and git can take its time.
#[test]
fn a_deletion_that_waits_for_git_can_be_interrupted() {
    let workspace = Workspace::repo();
    let shims = workspace.home.join("shims");
    std::fs::create_dir_all(&shims).expect("a directory");
    let real = Command::new("sh").args(["-c", "command -v git"]).output();
    let real = String::from_utf8(real.expect("sh runs").stdout).expect("a path");
    let waiting = workspace.home.join("waiting");
    let shim = format!(
        "#!/bin/sh\ncase \"$*\" in *refs/servo/agents/*) echo > '{}'; exec sleep 60;; esac\n\
         exec '{}' \"$@\"\n",
        waiting.display(),
        real.trim()
    );
    let git = shims.join("git");
    std::fs::write(&git, shim).expect("written");
    let executable = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(&git, executable).expect("executable");

    let mock = Mock::start(vec![says("hello")]);
    let mut command = workspace.command(&mock);
    let path = std::env::var("PATH").expect("a path");
    command.env("PATH", format!("{}:{path}", shims.display()));
    let mut servo = command
        .args(["run", "--no-session", "greet"])
        .spawn()
        .expect("servo starts");
    wait_until("the deletion asks git", || waiting.exists());
    let sent = Command::new("kill")
        .args(["-INT", &servo.id().to_string()])
        .status();
    assert!(sent.expect("kill runs").success());
    assert_eq!(servo.wait().expect("it ends").code(), Some(3));
    assert_eq!(entries(&workspace, "sessions"), 1);

    let greeted = Mock::start(vec![says("hello")]);
    workspace.succeeds(&greeted, &["run", "--no-session", "greet"]);
    nothing_is_left(&workspace);
}
