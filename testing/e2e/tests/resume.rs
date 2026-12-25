//! Bringing a stored session back across real processes: from the terminal and from
//! `servo run`, by id, by the words of a title, and from another folder.

#![cfg(unix)]

use servo_agent_e2e::common::agents::{Workspace, says};
use servo_agent_e2e::common::mock::Mock;

/// `servo -r` opens the session its words, its id, or nothing at all names, with the
/// conversation it already had, and `servo session resume` does the same.
#[test]
fn a_session_opens_in_the_terminal_by_title_by_id_and_as_the_latest() {
    let work = Workspace::repo();
    let mock = Mock::start(vec![
        says("The parser is fixed."),
        says("The docs are tidy."),
    ]);
    work.succeeds(&mock, &["trust", "grant"]);
    work.succeeds(&mock, &["run", "repair the parser"]);
    work.succeeds(&mock, &["run", "tidy the docs"]);
    let parser = work.session_of("repair the parser");

    // First, because reopening the other session makes that one the latest.
    for args in [&["-r"][..], &["session", "resume"][..]] {
        work.terminal(&mock, args).wait_for("The docs are tidy.");
    }
    for args in [
        &["-r", "parser"][..],
        &["-r", &parser][..],
        &["session", "resume", "parser"][..],
    ] {
        let terminal = work.terminal(&mock, args);
        terminal.wait_for("The parser is fixed.");
        assert!(!terminal.text().contains("The docs are tidy."), "{args:?}");
    }
    assert_eq!(work.logs().len(), 2, "a resume starts no session");
}

/// A run continues the session named after `-r`, and a forgotten task sends nothing.
#[test]
fn a_run_continues_the_session_named_after_the_flag() {
    let work = Workspace::repo();
    let mock = Mock::start(vec![says("one"), says("two"), says("three")]);
    work.succeeds(&mock, &["run", "repair the parser"]);
    work.succeeds(&mock, &["run", "tidy the docs"]);
    let parser = work.session_of("repair the parser");

    work.succeeds(&mock, &["run", "-r", &parser, "run the tests"]);

    let log = serde_json::to_string(&work.log_of("repair the parser")).expect("a log");
    assert!(log.contains("run the tests"), "{log}");

    let alone = work.servo(&mock, &["run", "-r", &parser]);
    let said = String::from_utf8_lossy(&alone.stderr).into_owned();
    assert_eq!(alone.status.code(), Some(2), "{said}");
    assert!(said.contains("looks like a session id"), "{said}");
    assert_eq!(mock.requests().len(), 3, "the lone id was not sent");
}
