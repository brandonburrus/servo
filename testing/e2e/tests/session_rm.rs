//! Deleting a session for good, across real processes.

#![cfg(unix)]

use std::fs;

use servo_agent_e2e::common::agents::{Workspace, says, stderr};
use servo_agent_e2e::common::mock::Mock;

#[test]
fn a_session_goes_with_its_worktree_unless_there_is_work_in_it() {
    let work = Workspace::repo();
    let mock = Mock::start(vec![
        says("The parser."),
        says("The lexer."),
        says("Tests."),
    ]);
    work.succeeds(&mock, &["run", "--worktree=parser", "look at the parser"]);
    work.succeeds(&mock, &["run", "--worktree=lexer", "look at the lexer"]);
    work.succeeds(&mock, &["run", "look at the tests"]);
    let [parser, lexer, tests] = [
        "look at the parser",
        "look at the lexer",
        "look at the tests",
    ]
    .map(|t| work.session_of(t));
    let list = work.git(&["worktree", "list", "--porcelain"]);
    let place = |name: &str| {
        let mut places = list
            .lines()
            .filter_map(|line| line.strip_prefix("worktree "));
        let place = places.find(|place| place.ends_with(name));
        std::path::PathBuf::from(place.expect("its worktree"))
    };
    let (clean, changed) = (place("parser"), place("lexer"));
    fs::write(changed.join("draft"), "d").expect("written");

    // Nobody is there to answer, so nothing goes.
    let asked = work.servo(&mock, &["session", "rm", &parser]);
    assert_eq!(asked.status.code(), Some(2), "{}", stderr(&asked));
    let shown = String::from_utf8_lossy(&asked.stdout).into_owned();
    assert!(
        shown.contains("2 messages") && shown.contains("servo usage"),
        "{shown}"
    );
    assert!(clean.exists());

    let gone = work.succeeds(&mock, &["session", "rm", "--yes", &parser, &lexer]);
    let said = String::from_utf8_lossy(&gone.stdout).into_owned();
    assert!(
        said.contains("Stays: its worktree, with uncommitted work"),
        "{said}"
    );
    assert!(!clean.exists() && changed.join("draft").exists());
    for id in [&parser, &lexer] {
        assert!(!work.home.join("sessions").join(id).exists());
        let found = work.servo(&mock, &["session", "export", id]);
        assert_eq!(found.status.code(), Some(2));
    }
    let listed = work.succeeds(&mock, &["session", "ls", "--all", "--json"]);
    let listed = String::from_utf8_lossy(&listed.stdout).into_owned();
    assert_eq!(listed.lines().count(), 1, "{listed}");
    assert!(listed.contains(&tests));

    work.succeeds(&mock, &["session", "keep", &tests]);
    let kept = work.servo(&mock, &["session", "rm", "--yes", &tests]);
    assert_eq!(kept.status.code(), Some(1));
    assert!(
        stderr(&kept).contains("you are keeping"),
        "{}",
        stderr(&kept)
    );
}

#[test]
fn a_command_of_the_model_cannot_delete() {
    let work = Workspace::repo();
    let mock = Mock::start(Vec::new());
    for verb in ["rm", "remove", "delete"] {
        let mut command = work.command(&mock);
        command.env("SERVO_BASH", "1");
        let refused = command.args(["session", verb, "--yes", "01ABC"]).output();
        let refused = refused.expect("servo runs");
        assert_eq!(refused.status.code(), Some(2));
        assert!(stderr(&refused).contains("not available from a bash tool call"));
    }
}

#[test]
fn a_fork_goes_with_the_worktree_it_was_given() {
    let work = Workspace::repo();
    let mock = Mock::start(vec![says("The parser.")]);
    work.succeeds(&mock, &["run", "look at the parser"]);
    let source = work.session_of("look at the parser");
    let worktrees = || {
        let list = work.git(&["worktree", "list", "--porcelain"]);
        list.matches("worktree ").count()
    };
    let before = worktrees();
    let forked = work.succeeds(&mock, &["session", "fork", &source]);
    let forked = String::from_utf8_lossy(&forked.stdout).into_owned();
    let fork = forked
        .split_once(" into ")
        .and_then(|(_, rest)| rest.split(['.', '\n']).next())
        .expect("its id");
    assert_eq!(worktrees(), before + 1, "the fork has its own");

    let gone = work.succeeds(&mock, &["session", "rm", "--yes", fork]);
    let said = String::from_utf8_lossy(&gone.stdout).into_owned();
    assert!(!said.contains("Stays"), "{said}");
    assert_eq!(worktrees(), before);
    assert!(
        work.git(&["for-each-ref", "refs/servo/forks"])
            .trim()
            .is_empty()
    );
    assert!(work.home.join("sessions").join(&source).exists());
}
