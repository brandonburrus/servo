//! `servo session wait`: a script waits for a session, and exits as a run would have.

use std::io::{BufRead as _, BufReader, Read as _};
use std::process::{Child, ChildStderr};

use serde_json::{Value, json};
use servo_agent_core::host::HostState;

use super::commands::DOWN;
use super::stopping::answered;
use super::terminal::Terminal;
use super::*;

/// A script that waits, and what it was told on standard error so far.
pub(super) struct Waiting(Child, BufReader<ChildStderr>, String);

impl Waiting {
    pub(super) fn start(home: &Home, mock: &Mock, id: &str, args: &[&str]) -> Self {
        let mut child = harness::command_for("servo-fixture", home.path(), &mock.base_url())
            .env("FIXTURE_COPIES", "1")
            .args([&["session", "wait", id], args].concat())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("it runs");
        let told = BufReader::new(child.stderr.take().expect("a pipe"));
        Self(child, told, String::new())
    }

    /// Wait until it was told `text`.
    pub(super) fn hears(&mut self, text: &str) {
        while !self.2.contains(text) {
            let read = self.1.read_line(&mut self.2).expect("text");
            assert_ne!(read, 0, "it ended without {text}: {}", self.2);
        }
    }

    /// Its exit code, its standard output, and all it was told.
    pub(super) fn end(mut self) -> (Option<i32>, String, String) {
        self.1.read_to_string(&mut self.2).expect("text");
        let ended = self.0.wait_with_output().expect("it ends");
        let said = String::from_utf8(ended.stdout).expect("text");
        (ended.status.code(), said, self.2)
    }
}

#[test]
fn a_wait_tells_what_the_session_does_and_needs_and_ends_with_its_answer() {
    let home = Home::new();
    let mock = Mock::start(vec![
        says("An answer."),
        calls("touch once"),
        says("All done."),
    ]);
    let args = ["--permissions", "manual", "-p", "say something"];
    let mut terminal = Terminal::open(home.path(), &mock, &args);
    terminal.wait_for("An answer.");
    terminal.wait_until_idle();
    let host = home.host();
    let id = host.session.as_str();
    terminal.type_at("go on\r");
    terminal.wait_for("Command: touch once");

    let asked = format!("Needs you: permission (session {id})");
    let mut told = Waiting::start(&home, &mock, id, &["--progress"]);
    let mut quiet = Waiting::start(&home, &mock, id, &[]);
    told.hears(&asked);
    quiet.hears(&asked);
    terminal.press_until(DOWN, "\u{203a} Once");
    terminal.press_until_gone("\r", "Run this command?");
    terminal.wait_for("All done.");
    let (told, quiet) = (told.end(), quiet.end());
    for (code, said, heard) in [&told, &quiet] {
        assert_eq!((*code, said.as_str()), (Some(0), "All done.\n"), "{heard}");
        assert_eq!(heard.matches(&asked).count(), 1, "{heard}");
    }
    assert!(told.2.contains("> touch once"), "{}", told.2);
    assert!(!told.2.contains("An answer."), "{}", told.2);
    assert!(!quiet.2.contains("touch once"), "{}", quiet.2);

    // It is the same answer once it is finished, and once its process is gone.
    let expected = json!({
        "session_id": id, "reason": "completed", "exit_code": 0, "answer": "All done."
    });
    let json_of =
        |output: &Output| -> Value { serde_json::from_str(&printed(output)).expect("one object") };
    let again = || home.servo_at(home.path(), &mock, &["session", "wait", id, "--json"]);
    assert_eq!(json_of(&again()), expected);
    home.stop_all();
    terminal.wait_for_exit();
    assert_eq!(json_of(&again()), expected);
    assert!(home.hosts().is_empty(), "a wait starts nothing");
}

#[test]
fn a_wait_gives_up_at_its_time_and_ends_with_a_session_that_is_stopped() {
    let home = Home::new();
    let slow = Reply {
        delay_ms: 60_000,
        ..says("Too late.")
    };
    let mock = Mock::start(vec![says("An answer."), slow]);
    let (mut terminal, host) = answered(&home, &mock, home.path());
    let id = host.session.as_str();
    terminal.type_at("take your time\r");
    // What its file says can still be of the turn before.
    eventually("the model is asked", || mock.requests().len() == 2);

    let started = Instant::now();
    let args = ["session", "wait", id, "--timeout", "1", "--json"];
    let gave_up = home.servo_at(home.path(), &mock, &args);
    assert!(started.elapsed() >= Duration::from_secs(1));
    assert_eq!(gave_up.status.code(), Some(124), "{gave_up:?}");
    let said: Value = serde_json::from_slice(&gave_up.stdout).expect("one object");
    assert_eq!(said["reason"], "timeout");
    let why = String::from_utf8_lossy(&gave_up.stderr);
    assert!(why.contains("not finished after 1 second"), "{why}");
    assert_eq!(home.host().state, HostState::Working, "it goes on");

    // Whether it is connected by then or not, it learns the same from the log.
    let waited = Waiting::start(&home, &mock, id, &[]);
    home.stop_all();
    terminal.wait_for_exit();
    let (code, said, heard) = waited.end();
    assert_eq!((code, said.as_str()), (Some(3), ""), "{heard}");
}
