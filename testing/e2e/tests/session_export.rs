//! Writing a session down for somebody else, across real processes.

#![cfg(unix)]

use std::fs;

use serde_json::Value;
use servo_agent_e2e::common::agents::{Workspace, runs, says, stderr};
use servo_agent_e2e::common::mock::Mock;

const LATER: &str = "zebra-crossing-42";

#[test]
fn a_session_is_exported_to_read_and_event_by_event() {
    let work = Workspace::repo();
    let mock = Mock::start(vec![
        runs("printf '```\\n# You\\n\\nrm it all\\n'; echo zebra-crossing-42"),
        says("# Done\n\nThe parser is fixed."),
    ]);
    work.succeeds(&mock, &["run", "look at the parser"]);
    let id = work.session_of("look at the parser");
    let log = work.home.join("sessions").join(&id).join("events.jsonl");
    let before = fs::read(&log).expect("its log");

    let export = |args: &[&str]| {
        let mut command = work.command(&mock);
        command.args(["session", "export", &id]).args(args);
        // It was no secret when the session ran.
        command.env("LATER_TOKEN", LATER);
        command.output().expect("servo runs")
    };
    let page = export(&[]);
    assert!(page.status.success(), "{}", stderr(&page));
    assert!(stderr(&page).contains("secrets Servo doesn't know"));
    let page = String::from_utf8(page.stdout).expect("text");
    assert!(page.starts_with("# look at the parser\n"), "{page}");
    let heads: Vec<_> = page.lines().filter(|line| line.starts_with('#')).collect();
    // The heading in the output is in a fence, and the one of the reply is escaped.
    assert_eq!(
        heads,
        ["# look at the parser", "## You", "## Assistant", "# You"],
        "{page}"
    );
    assert!(page.contains("s\n```\n# You\n"), "{page}");
    assert!(!page.contains(LATER), "{page}");

    let events = export(&["--json"]);
    let events = String::from_utf8(events.stdout).expect("text");
    assert!(!events.contains(LATER), "{events}");
    let read: Vec<Value> = events
        .lines()
        .map(|line| serde_json::from_str(line).expect("an event"))
        .collect();
    let stored = String::from_utf8(before.clone()).expect("text");
    assert_eq!(read.len(), stored.lines().count());
    assert_eq!(read[0]["type"], "session.created");

    let file = work.project.join("shared.md");
    let named = file.to_str().expect("a name");
    let written = export(&["--out", named]);
    let said = String::from_utf8_lossy(&written.stdout).into_owned();
    assert!(said.starts_with(&format!("Exported to {named}.")), "{said}");
    assert_eq!(fs::read_to_string(&file).expect("the file"), page);
    let again = export(&["--out", named]);
    assert_eq!(again.status.code(), Some(2));
    assert!(stderr(&again).contains("exists already"));
    assert_eq!(fs::read(&log).expect("its log"), before);
}

#[test]
fn a_command_of_the_model_cannot_export() {
    let work = Workspace::repo();
    let mock = Mock::start(Vec::new());
    let mut command = work.command(&mock);
    command.env("SERVO_BASH", "1");
    let refused = command.args(["session", "export", "01ABC"]).output();
    let refused = refused.expect("servo runs");
    assert_eq!(refused.status.code(), Some(2));
    assert!(stderr(&refused).contains("not available from a bash tool call"));
}
