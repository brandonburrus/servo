//! Putting a session out of sight and bringing it back, across real processes.

#![cfg(unix)]

use serde_json::Value;
use servo_agent_e2e::common::agents::{Workspace, says, stderr};
use servo_agent_e2e::common::mock::Mock;

fn out(work: &Workspace, mock: &Mock, args: &[&str]) -> String {
    let ran = work.succeeds(mock, args);
    String::from_utf8_lossy(&ran.stdout).into_owned()
}

#[test]
fn an_archived_session_is_passed_over_found_and_brought_back_by_use() {
    let work = Workspace::repo();
    let mock = Mock::start(vec![
        says("The first."),
        says("The second."),
        says("Again the first."),
        says("The second is back."),
    ]);
    work.succeeds(&mock, &["run", "look at the parser"]);
    work.succeeds(&mock, &["run", "look at the lexer"]);
    let second = work.session_of("look at the lexer");
    let said = out(&work, &mock, &["session", "archive", &second]);
    assert!(said.starts_with(&format!("Archived {second}")), "{said}");

    let shown = out(&work, &mock, &["session", "ls"]);
    assert!(
        shown.contains("parser") && !shown.contains("lexer"),
        "{shown}"
    );
    let shown = out(&work, &mock, &["session", "ls", "--all"]);
    assert!(!shown.contains("lexer"), "{shown}");
    let above = work.project.parent().expect("a folder above it");
    let listed = |set: &[(&str, &str)]| {
        let mut command = work.command(&mock);
        command.args(["session", "ls", "--all"]).env("HOME", above);
        let output = command.envs(set.iter().copied()).output();
        String::from_utf8(output.expect("servo runs").stdout).expect("text")
    };
    let shown = listed(&[]);
    assert!(shown.contains("  ~/project  "), "for a person: {shown}");
    let whole = work.project.display().to_string();
    let shown = listed(&[("SERVO_BASH", "1")]);
    assert!(shown.contains(&whole), "for a model: {shown}");
    let shown = out(&work, &mock, &["session", "ls", "--archived", "--json"]);
    let row: Value = serde_json::from_str(&shown).expect("one session");
    assert_eq!(
        (&row["id"], &row["archived"]),
        (&second.as_str().into(), &true.into())
    );
    let found = out(&work, &mock, &["session", "search", "--json", "the lexer"]);
    let found: Value = serde_json::from_str(found.lines().next().expect("a match")).expect("JSON");
    assert_eq!(found["archived"], true);

    // Without an id, it is the one before it that goes on.
    let again = out(&work, &mock, &["run", "--resume", "--", "go on"]);
    assert!(again.contains("Again the first."), "{again}");
    let id = format!("--resume={second}");
    let back = out(&work, &mock, &["run", &id, "go on"]);
    assert!(back.contains("The second is back."), "{back}");
    let shown = out(&work, &mock, &["session", "ls"]);
    assert!(shown.contains("lexer"), "{shown}");
    let said = out(&work, &mock, &["session", "unarchive", &second]);
    assert_eq!(said, format!("{second} was not archived.\n"));
}

#[test]
fn a_command_of_the_model_cannot_archive() {
    let work = Workspace::repo();
    let mock = Mock::start(Vec::new());
    for verb in ["archive", "unarchive"] {
        let mut command = work.command(&mock);
        command.env("SERVO_BASH", "1");
        let refused = command.args(["session", verb, "01ABC"]).output();
        let refused = refused.expect("servo runs");
        assert_eq!(refused.status.code(), Some(2));
        assert!(
            stderr(&refused).contains("not available from a bash tool call"),
            "{refused:?}"
        );
    }
}
