//! Finding a session by what was said in it, from another folder and across real processes.

#![cfg(unix)]

use serde_json::Value;
use servo_agent_e2e::common::agents::{Workspace, runs, says, stderr};
use servo_agent_e2e::common::mock::Mock;

#[test]
fn a_session_is_found_by_its_prompt_its_reply_and_its_command_and_not_by_output() {
    let work = Workspace::repo();
    let mock = Mock::start(vec![
        runs("echo ze''bra; true limiter"),
        says("I swapped the token bucket for a window."),
        says("Nothing to say."),
    ]);
    work.succeeds(&mock, &["run", "Make the login test steady"]);
    work.succeeds(&mock, &["run", "Say hello"]);
    let id = work.session_of("Make the login test steady");

    for words in ["LOGIN", "\"token bucket\"", "limiter true"] {
        let found = work.succeeds(&mock, &["session", "search", words]);
        let shown = String::from_utf8_lossy(&found.stdout).into_owned();
        assert_eq!(shown.lines().filter(|line| line.contains(&id)).count(), 1);
        assert!(!shown.contains("Say hello"), "{words}: {shown}");
    }
    let none = work.succeeds(&mock, &["session", "search", "zebra"]);
    let shown = String::from_utf8_lossy(&none.stdout).into_owned();
    assert_eq!(shown, "No session matches.\n");

    let json = work.succeeds(&mock, &["session", "search", "--json", "--here", "bucket"]);
    let match_: Value = serde_json::from_slice(&json.stdout).expect("one object");
    assert_eq!(match_["session_id"], id.as_str());
    assert_eq!(match_["kind"], "reply");
    assert_eq!(match_["line"], "I swapped the token bucket for a window.");
}

#[test]
fn a_command_of_the_model_cannot_search() {
    let work = Workspace::repo();
    let mock = Mock::start(Vec::new());
    let mut command = work.command(&mock);
    command.env("SERVO_BASH", "1");
    let refused = command.args(["session", "search", "login"]).output();
    let refused = refused.expect("servo runs");
    assert_eq!(refused.status.code(), Some(2));
    assert!(
        stderr(&refused).contains("not available from a bash tool call"),
        "{refused:?}"
    );
}
