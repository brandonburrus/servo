//! `servo session move` across real processes: what a moved session, its agents, and
//! a fork of it do the next time they run.

#![cfg(unix)]

use std::path::Path;
use std::process::Output;

use serde_json::Value;
use servo_agent_e2e::common::agents::{COMMIT, Workspace, asks, runs, says, to};
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::scenario::Reply;

/// `servo <args>` started in `folder`, which has to exit with 0.
fn from(work: &Workspace, mock: &Mock, folder: &Path, args: &[&str]) -> Output {
    let mut command = work.command(mock);
    let output = command.current_dir(folder).args(args).output();
    let output = output.expect("servo runs");
    assert!(output.status.success(), "{args:?}: {output:?}");
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    output
}

/// What a refused `servo <args>` said on stderr.
fn refused(output: &Output) -> String {
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// The log of the session `id`.
fn log(work: &Workspace, id: &str) -> Vec<Value> {
    work.logs()
        .into_iter()
        .find(|log| log[0]["session_id"] == id)
        .expect("a session")
}

/// A project is renamed. Once moved, its session resumes there, its agent goes on there,
/// the model is told once and shown the instructions again, and a fork of a turn from
/// before the move works there too.
#[test]
fn a_moved_session_and_its_agent_go_on_in_the_new_folder() {
    let work = Workspace::repo();
    let parent = |reply| to("repair the parser", reply);
    let child = |reply| to("say hi", reply);
    // The continued agent answers late, after the turn that asked it has ended.
    let asked = Reply {
        delay_ms: 2_000,
        ..runs("pwd")
    };
    let mock = Mock::start(vec![
        parent(asks("cat docs/notes.txt; ask 'say hi'")),
        child(says("hi")),
        parent(says("one")),
        parent(runs("cat docs/notes.txt; agent send 1 'where are you'")),
        parent(says("two")),
        child(asked),
        child(says("here")),
        parent(says("noted")),
    ]);
    let api = work.home.join("api");
    std::fs::create_dir_all(api.join("docs")).expect("a folder");
    std::fs::write(api.join("docs/AGENTS.md"), "RULE-ABOUT-DOCS\n").expect("a rule");
    std::fs::write(api.join("docs/notes.txt"), "notes\n").expect("a file");
    from(&work, &mock, &api, &["trust", "grant"]);
    from(&work, &mock, &api, &["run", "repair the parser"]);
    let id = work.session_of("repair the parser");
    let agent = work.session_of("say hi");
    let moved = work.home.join("moved");
    std::fs::rename(&api, &moved).expect("the folder moves");
    let moved_path = moved.to_str().expect("utf8");

    let mut inside = work.command(&mock);
    inside.env("SERVO_BASH", "1");
    let output = inside.args(["session", "move", &id, moved_path]).output();
    let said = refused(&output.expect("servo runs"));
    assert!(
        said.contains("not available from a bash tool call"),
        "{said}"
    );

    let said = work.succeeds(&mock, &["session", "move", &id, moved_path]);
    let said = String::from_utf8_lossy(&said.stdout).into_owned();
    let line = format!(
        "Moved {id} from {} to {}.",
        work.shown(&api),
        work.shown(Path::new(moved_path))
    );
    assert!(said.contains(&line), "{said}");
    assert!(
        log(&work, &agent)
            .iter()
            .any(|r| r["type"] == "session.moved")
    );
    let listed = work.succeeds(&mock, &["session", "ls", "--all", "--json"]);
    let listed = String::from_utf8_lossy(&listed.stdout).into_owned();
    let row = listed
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).expect("a row"))
        .find(|row| row["id"] == id.as_str())
        .expect("the session is listed");
    assert_eq!(row["cwd"], moved_path);

    from(&work, &mock, &moved, &["trust", "grant"]);
    work.succeeds(&mock, &["run", "-r", &id, "run the tests"]);

    let requests = mock.requests_to("run the tests");
    let last = requests.last().expect("a request").to_string();
    assert_eq!(
        last.matches("This session's folder changed").count(),
        1,
        "{last}"
    );
    assert_eq!(last.matches("RULE-ABOUT-DOCS").count(), 2, "{last}");
    let continued = log(&work, &agent);
    let printed = continued
        .iter()
        .rfind(|record| record["type"] == "tool.finished")
        .expect("the agent ran pwd");
    assert!(printed.to_string().contains(moved_path), "{printed}");

    let forked = work.succeeds(&mock, &["session", "fork", &id, "--at", "1"]);
    let forked = String::from_utf8_lossy(&forked.stdout).into_owned();
    let fork = forked
        .split(" into ")
        .nth(1)
        .and_then(|rest| rest.split('.').next())
        .expect("the new id");
    let records = log(&work, fork);
    let record = records.iter().rfind(|r| r["type"] == "session.moved");
    assert_eq!(record.expect("the fork records it")["to"], moved_path);
}

/// An open session and an agent's own are refused, and so is a folder that is not there.
#[test]
fn a_session_that_cannot_move_is_refused() {
    let work = Workspace::repo();
    let mock = Mock::start(vec![asks("ask 'say hi'"), says("hi"), says("one")]);
    work.succeeds(&mock, &["trust", "grant"]);
    work.succeeds(&mock, &["run", "repair the parser"]);
    let id = work.session_of("repair the parser");
    let agent = work.session_of("say hi");
    let home = work.home.to_str().expect("utf8");

    let said = refused(&work.servo(&mock, &["session", "move", &agent, home]));
    assert!(said.contains("is an agent of session"), "{said}");
    let said = refused(&work.servo(&mock, &["session", "move", &id, "nowhere"]));
    assert!(said.contains("does not exist"), "{said}");
    let said = refused(&work.servo(&mock, &["session", "move", &id]));
    assert!(said.contains("takes a session id and a folder"), "{said}");

    let terminal = work.terminal(&mock, &["-r", &id]);
    refused(&work.servo(&mock, &["session", "move", &id, home]));
    drop(terminal);
    assert!(!log(&work, &id).iter().any(|r| r["type"] == "session.moved"));
}

/// A worktree is tied to the repository's old path, so a moved agent that had one goes
/// on from its branch.
#[test]
fn a_moved_agent_with_a_worktree_goes_on_from_its_branch() {
    let work = Workspace::repo();
    let parent = |reply| to("greet me", reply);
    let child = |reply| to("do the work", reply);
    // Each time the agent answers after the turn that asked it has ended.
    let later = |command: &str| Reply {
        delay_ms: 2_000,
        ..runs(command)
    };
    let makes = format!("echo made-by-the-agent > made && {COMMIT}");
    let mock = Mock::start(vec![
        parent(runs("agent start --worktree --name parser 'do the work'")),
        parent(says("waiting")),
        child(later(&makes)),
        child(says("it is done")),
        parent(says("done")),
        parent(runs("agent send 1 'look again'")),
        parent(says("asked")),
        child(later("cat made; git rev-parse --git-common-dir")),
        child(says("still there")),
        parent(says("noted")),
    ]);
    from(&work, &mock, &work.project, &["trust", "grant"]);
    from(&work, &mock, &work.project, &["run", "greet me"]);
    let id = work.session_of("greet me");
    let agent = work.session_of("do the work");
    // Beside the old one, not in SERVO_HOME, where the sandbox writes nothing.
    let moved = work.project.with_file_name("renamed");
    std::fs::rename(&work.project, &moved).expect("the repository moves");

    let moved_path = moved.to_str().expect("utf8");
    from(&work, &mock, &moved, &["session", "move", &id, moved_path]);
    from(&work, &mock, &moved, &["trust", "grant"]);
    from(&work, &mock, &moved, &["run", "-r", &id, "carry on"]);

    let continued = log(&work, &agent);
    let printed = continued
        .iter()
        .rfind(|record| record["type"] == "tool.finished")
        .expect("the agent looked again")
        .to_string();
    assert!(printed.contains("made-by-the-agent"), "{printed}");
    assert!(printed.contains(moved_path), "{printed}");
}
