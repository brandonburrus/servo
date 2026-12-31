//! Memory through the real binary: what one session saves, the next one starts with, and
//! the owner has the last word on all of it.

#![cfg(unix)]

use serde_json::json;
use servo_agent_e2e::common::agents::{Workspace, runs, says, told};
use servo_agent_e2e::common::mock::Mock;

const SAVES: &str = "memory save staging-port 'Staging is on port 8443' <<'END'\n\
                     The load balancer drops 443.\nEND";
const FACT: &str = "Staging is on port 8443";

fn workspace(memory: &serde_json::Value) -> Workspace {
    let work = Workspace::new();
    work.configure(&json!({
        "sandbox": {"mode": "none"},
        "session": {"auto_title": false},
        "memory": memory,
    }));
    work
}

fn stdout(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// A folder outside git is enough. What the first run saves is one line of what the second
/// starts with, and the rest is a command away.
#[test]
fn a_note_of_one_session_is_there_in_the_next() {
    let work = workspace(&json!({}));
    let first = Mock::start(vec![runs(SAVES), says("noted")]);
    work.succeeds(&first, &["run", "remember the port"]);
    assert!(!first.requests()[0].to_string().contains(FACT));
    let answer = told(&first.requests()[1], "tool").concat();
    assert!(answer.contains("saved staging-port"), "{answer}");

    let second = Mock::start(vec![runs("memory show staging-port"), says("read it")]);
    work.succeeds(&second, &["run", "which port"]);
    let asked = second.requests();
    let listed = told(&asked[0], "user").concat();
    assert!(listed.contains(FACT), "{listed}");
    assert!(!listed.contains("The load balancer"), "{listed}");
    let read = told(&asked[1], "tool").concat();
    assert!(read.contains("The load balancer drops 443."), "{read}");

    // Nothing of it is in the project.
    let there = std::fs::read_dir(&work.project).expect("the project");
    assert_eq!(there.count(), 0);

    let mock = Mock::start(Vec::new());
    let listed = stdout(&work.succeeds(&mock, &["memory"]));
    assert!(listed.contains(FACT), "{listed}");
    let found = work.succeeds(&mock, &["memory", "search", "balancer", "--json"]);
    let found: serde_json::Value = serde_json::from_slice(&found.stdout).expect("JSON");
    assert_eq!(found["memories"][0]["name"], "staging-port");
    work.succeeds(&mock, &["memory", "rm", "staging-port"]);
    let shown = work.servo(&mock, &["memory", "show", "staging-port"]);
    assert_eq!(shown.status.code(), Some(1), "{shown:?}");
}

/// Only the model's own line changes a note, so a file that it runs can't.
#[test]
fn a_script_a_loop_and_a_job_save_nothing() {
    let work = workspace(&json!({}));
    let save = "memory save staging-port 'Staging is on port 8443'";
    let mock = Mock::start(vec![
        runs(&format!("printf '%s' \"{save}\" > save.sh; sh save.sh")),
        runs("for n in a b; do memory save $n 'Staging is on port 8443'; done"),
        runs(&format!(
            "job start --exclude -- {save}; sleep 1; job logs 1"
        )),
        says("it was refused"),
    ]);
    work.succeeds(&mock, &["run", "remember it"]);
    let told: Vec<String> = told(&mock.requests()[3], "tool");
    assert!(
        told[0].contains("was not on the model's own line"),
        "{told:?}"
    );
    assert!(told[1].contains("write it out on the line"), "{told:?}");
    assert!(told[2].contains("can't run in a job"), "{told:?}");
    let listed = stdout(&work.succeeds(&Mock::start(Vec::new()), &["memory", "ls", "-j"]));
    let listed: serde_json::Value = serde_json::from_str(&listed).expect("JSON");
    assert_eq!(listed["memories"], json!([]));
}

/// The transcript says what was saved, and the owner takes it back on the page.
#[test]
fn what_was_saved_is_said_and_can_be_undone() {
    let work = workspace(&json!({}));
    let mock = Mock::start(vec![runs(SAVES), says("noted")]);
    let mut terminal = work.terminal(&mock, &[]);
    terminal.enter("remember the port");
    terminal.wait_for("noted");
    terminal.wait_for("Saved 1 memory: Staging is on port 8443");
    terminal.enter("/memory");
    terminal.wait_for("1 memory");
    terminal.wait_for("The load balancer drops 443.");
    terminal.press("d");
    terminal.wait_for("Removed staging-port, and u brings it back");
    terminal.press("u");
    terminal.wait_for("The load balancer drops 443.");
}

/// The editor that a page opens gets every key from the first on, as it does from the prompt.
#[test]
fn the_editor_of_a_note_reads_what_is_typed() {
    let work = workspace(&json!({}));
    let mock = Mock::start(vec![runs(SAVES), says("noted")]);
    let typed = work.home.join("typed");
    let mut command = work.command(&mock);
    let editor = format!("head -n 1 > '{}'; :", typed.display());
    command.env("EDITOR", editor);
    let mut terminal = Workspace::terminal_of(&command);
    terminal.enter("remember the port");
    terminal.wait_for("Saved 1 memory: Staging is on port 8443");
    terminal.enter("/memory");
    terminal.wait_for("The load balancer drops 443.");
    terminal.press("e");
    // The shell makes the file as it starts the editor.
    let give_up = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !typed.exists() {
        assert!(std::time::Instant::now() < give_up, "no editor was opened");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    // A key at a time, as somebody types.
    for key in ["i", "n", "s", "\r"] {
        terminal.press(key);
    }
    terminal.wait_for("staging-port is as it was");
    let typed = std::fs::read_to_string(typed).expect("what the editor read");
    assert_eq!(typed, "ins\n");
}

/// With `approve`, what the model saves is in no session until the owner agrees.
#[test]
fn a_change_waits_for_the_owner() {
    let work = workspace(&json!({"approve": "model"}));
    let mock = Mock::start(vec![runs(SAVES), says("asked")]);
    let mut terminal = work.terminal(&mock, &[]);
    terminal.enter("remember the port");
    terminal.wait_for("Asked to save 1 memory: Staging is on port 8443");
    terminal.wait_for("1 memory to approve");

    let before = Mock::start(vec![says("no idea")]);
    work.succeeds(&before, &["run", "which port"]);
    assert!(!before.requests()[0].to_string().contains(FACT));

    terminal.enter("/memory");
    // The list is there before the details are, and what was not read is not approved.
    terminal.wait_for("The load balancer drops 443.");
    terminal.press("\r");
    terminal.wait_for("Approved staging-port");
    let after = Mock::start(vec![says("8443")]);
    work.succeeds(&after, &["run", "which port"]);
    assert!(after.requests()[0].to_string().contains(FACT));
}

/// Eight requests without a save, and then two more times eight: it is said twice and never
/// again, also when each message is a process of its own.
#[test]
fn a_long_session_is_reminded_twice() {
    let work = Workspace::new();
    work.configure(&json!({
        "sandbox": {"mode": "none"},
        "session": {"auto_title": false},
    }));
    let reminder = "Look back at this session";
    let eight = || {
        let mut turn: Vec<_> = (0..7).map(|at| runs(&format!("echo {at}"))).collect();
        turn.push(says("done"));
        Mock::start(turn)
    };
    let mut told_of = Vec::new();
    for at in 0..4 {
        let model = eight();
        let args: &[&str] = match at {
            0 => &["run", "work"],
            _ => &["run", "--resume", "--json", "go on"],
        };
        work.succeeds(&model, args);
        told_of.push(model.requests()[0].to_string().matches(reminder).count());
    }
    assert_eq!(told_of, [0, 1, 2, 2]);

    // What is not saved leaves nothing behind, so there is nothing to remind of.
    let model = eight();
    work.succeeds(&model, &["run", "--no-session", "work"]);
    assert!(
        model
            .requests()
            .iter()
            .all(|request| !request.to_string().contains(reminder))
    );
}
