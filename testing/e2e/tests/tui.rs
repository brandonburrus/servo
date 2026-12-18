//! The terminal surface under a real terminal.
//!
//! Everything under `plugins/tui` is testable without a TTY except the part that
//! makes it a surface: raw mode, the alternate screen, and keystrokes arriving as
//! `crossterm` events. That is what these tests cover, by putting the real binary
//! behind a pty and typing at it.

#![cfg(unix)]

#[allow(unused_imports)]
mod common;

use std::io::{Read, Write};
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use common::harness;
use common::mock::Mock;
use common::scenario::{Assert, Reply};
use common::screen::Screen;
use portable_pty::{CommandBuilder, PtySize, native_pty_system};

/// How long the surface has to reach a state before the test calls it stuck.
/// The corner of the status row that is there as soon as the surface has drawn, and
/// stays there: what a test waits for when it means "the surface is up".
const SETTLED: &str = "Shift+Enter newline";

const PATIENCE: Duration = Duration::from_secs(20);

/// A running interactive surface, and everything it has printed.
struct Surface {
    child: Box<dyn portable_pty::Child + Send + Sync>,
    master: Box<dyn portable_pty::MasterPty + Send>,
    keys: Box<dyn Write + Send>,
    seen: mpsc::Receiver<String>,
    screen: Screen,
}

impl Surface {
    /// Start `servo` with no arguments, which is the interactive surface.
    fn start(home: &Path, mock: &Mock) -> Self {
        Self::start_with("servo", home, home, &[], mock)
    }

    /// [`Surface::start`], with the fixture plugin linked in.
    fn start_fixture(home: &Path, mock: &Mock) -> Self {
        Self::start_with("servo-fixture", home, home, &[], mock)
    }

    /// [`Surface::start`], in a directory that is not the home and with arguments.
    ///
    /// A resume typed in one project continues a session stored in another, and
    /// the settings that decide which surface starts are the ones where the
    /// session runs, so the two directories have to be different to tell them
    /// apart.
    fn start_in(cwd: &Path, home: &Path, args: &[&str], mock: &Mock) -> Self {
        Self::start_with("servo", cwd, home, args, mock)
    }

    fn start_with(binary: &str, cwd: &Path, home: &Path, args: &[&str], mock: &Mock) -> Self {
        Self::start_env(binary, cwd, home, args, mock, |_| {})
    }

    /// [`Surface::start_with`], with the environment adjusted before the spawn.
    fn start_env(
        binary: &str,
        cwd: &Path,
        home: &Path,
        args: &[&str],
        mock: &Mock,
        env: impl FnOnce(&mut CommandBuilder),
    ) -> Self {
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: 24,
                cols: 80,
                pixel_width: 0,
                pixel_height: 0,
            })
            .expect("a pty");

        let mut command = CommandBuilder::new(harness::binary(binary));
        command.cwd(cwd);
        command.env_clear();
        command.env("PATH", std::env::var_os("PATH").unwrap_or_default());
        command.env("HOME", home);
        command.env("TERM", "xterm-256color");
        command.env("SERVO_MODEL", "mock/scenario");
        command.env("SERVO_BASE_URL", mock.base_url());
        command.env("SERVO_API_KEY_ENV", "MOCK_API_KEY");
        command.env("MOCK_API_KEY", "scenario-key");
        // No test reaches models.dev: a model the config gives no window is unknown.
        command.env("SERVO_MODELS_DEV_URL", "");
        env(&mut command);
        for arg in args {
            command.arg(*arg);
        }

        let child = pair
            .slave
            .spawn_command(command)
            .expect("the binary starts under a pty");
        let mut reader = pair.master.try_clone_reader().expect("a reader");
        let keys = pair.master.take_writer().expect("a writer");

        let (send, seen) = mpsc::channel();
        std::thread::spawn(move || {
            let mut buffer = [0u8; 4096];
            let mut carry = Vec::new();
            while let Ok(read) = reader.read(&mut buffer) {
                if read == 0 {
                    break;
                }
                let Some(text) = decode(&mut carry, &buffer[..read]) else {
                    continue;
                };
                if send.send(text).is_err() {
                    break;
                }
            }
        });

        Self {
            child,
            master: pair.master,
            keys,
            seen,
            screen: Screen::new(80, 24),
        }
    }

    /// Type at the surface, the way a keyboard does.
    fn type_at(&mut self, text: &str) {
        self.keys
            .write_all(text.as_bytes())
            .expect("the pty takes the keys");
        self.keys.flush().expect("the pty flushes");
    }

    /// Read until `wanted` has appeared, or fail saying what did.
    fn wait_for(&mut self, wanted: &str) {
        let deadline = Instant::now() + PATIENCE;
        while !self.screen.text().contains(wanted) {
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(
                !left.is_zero(),
                "the surface never showed `{wanted}`; it showed:\n{}",
                self.screen.text()
            );
            match self.seen.recv_timeout(left.min(Duration::from_millis(200))) {
                Ok(chunk) => self.screen.feed(&chunk),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    panic!(
                        "the surface exited before showing `{wanted}`; it showed:\n{}",
                        self.screen.text()
                    )
                }
            }
        }
    }

    /// Read until `unwanted` has disappeared, or fail saying what is still
    /// there. The other half of `wait_for`: a surface that shows a hint while it
    /// is busy is one a test can wait on for being finished.
    fn wait_until_gone(&mut self, unwanted: &str) {
        let deadline = Instant::now() + PATIENCE;
        while self.screen.text().contains(unwanted) {
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(
                !left.is_zero(),
                "the surface never dropped `{unwanted}`; it showed:\n{}",
                self.screen.text()
            );
            match self.seen.recv_timeout(left.min(Duration::from_millis(200))) {
                Ok(chunk) => self.screen.feed(&chunk),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    panic!(
                        "the surface exited while `{unwanted}` was still up; it showed:\n{}",
                        self.screen.text()
                    )
                }
            }
        }
    }

    /// Everything the surface printed, read out after it has exited.
    ///
    /// A pty hands over its last bytes before it closes, so a test that reads once
    /// the process is gone takes what is still in the reader rather than whatever
    /// happened to arrive first.
    fn printed(&mut self) -> String {
        while let Ok(chunk) = self.seen.recv_timeout(Duration::from_millis(200)) {
            self.screen.feed(&chunk);
        }
        self.screen.text()
    }

    /// Wait for the process to exit and say what it exited with.
    fn wait_for_exit(&mut self) -> i32 {
        let deadline = Instant::now() + PATIENCE;
        loop {
            if let Some(status) = self.child.try_wait().expect("the child's status") {
                return status.exit_code().try_into().unwrap_or(-1);
            }
            assert!(
                Instant::now() < deadline,
                "the surface did not exit; it showed:\n{}",
                self.screen.text()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.master;
    }
}

/// What a read decoded, holding back the bytes of a character it ended inside.
///
/// A pty hands over whatever has been written, not whole lines or whole
/// characters, so both halves of a multi-byte character can land in different
/// reads. Decoding each read on its own would replace both halves.
fn decode(carry: &mut Vec<u8>, read: &[u8]) -> Option<String> {
    carry.extend_from_slice(read);
    let cut = match std::str::from_utf8(carry) {
        Ok(_) => carry.len(),
        Err(error) if error.error_len().is_none() => error.valid_up_to(),
        // Bytes that will never be a character are shown for what they are.
        Err(_) => carry.len(),
    };
    if cut == 0 {
        return None;
    }
    let text = String::from_utf8_lossy(&carry[..cut]).into_owned();
    carry.drain(..cut);
    Some(text)
}

/// A reply that takes long enough for an interrupt to land mid-turn.
fn slow_reply() -> Reply {
    Reply {
        assert: Assert::default(),
        text: Some("too late".to_owned()),
        tool_calls: Vec::new(),
        status: None,
        retry_after_s: None,
        delay_ms: 5_000,
    }
}

/// The one session the store holds, by the name its directory has.
fn only_session(home: &Path) -> String {
    let root = home.join(".servo/sessions");
    let mut found: Vec<String> = std::fs::read_dir(&root)
        .unwrap_or_else(|error| panic!("reading {}: {error}", root.display()))
        .map(|entry| entry.expect("a directory entry").path())
        .filter(|path| path.join("meta.json").is_file())
        .map(|path| {
            path.file_name()
                .expect("a directory has a name")
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    found.sort();
    assert_eq!(found.len(), 1, "the store holds {} sessions", found.len());
    found.remove(0)
}

/// A resume runs in the directory its session was stored in, so the settings its
/// surface starts with are that directory's config and not the one where the
/// resume was typed.
#[test]
fn a_resume_typed_in_another_project_reads_the_settings_of_its_own() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let home = scratch.path().join("home");
    let stored = scratch.path().join("stored");
    let typed = scratch.path().join("typed");
    for directory in [&home, &stored, &typed] {
        std::fs::create_dir_all(directory).expect("a project directory");
    }
    // The project the resume is typed in has settings that do not load. Its
    // neighbour's are fine, so a resume that reads the right one starts anyway.
    std::fs::write(typed.join(".servo.json"), "{ this is not json").expect("a broken config");

    let mock = Mock::start(vec![Reply {
        assert: Assert::default(),
        text: Some("the first answer".to_owned()),
        tool_calls: Vec::new(),
        status: None,
        retry_after_s: None,
        delay_ms: 0,
    }]);
    let mut first = Surface::start_in(&stored, &home, &["run", "--json", "hi"], &mock);
    assert_eq!(
        first.wait_for_exit(),
        0,
        "the session ran where it was started"
    );
    drop(first);

    let id = only_session(&home);
    let mut surface = Surface::start_in(&typed, &home, &["session", "resume", &id], &mock);
    surface.wait_for(SETTLED);
    surface.type_at("\u{3}");
    assert_eq!(
        surface.wait_for_exit(),
        0,
        "the resume read the settings of the directory its session runs in"
    );
}

/// A send followed straight by a quit reaches the close before the surface has
/// folded the record the send wrote. A run that keeps a session has to name it:
/// the resume line is the only pointer to the log, and the log is the way back.
#[test]
fn a_quit_straight_after_a_send_names_the_session_it_kept() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![slow_reply()]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_for(SETTLED);

    // Both lines in one write, so the quit is behind the send in the same batch
    // and the turn it started is still running when the surface closes. Quitting
    // on a running turn is an interruption, which is the status the surface owes.
    surface.type_at("say hello\r/quit\r");
    assert_eq!(surface.wait_for_exit(), 3);

    let kept = only_session(scratch.path());
    let printed = surface.printed();
    assert!(
        printed.contains(&format!("Resume with: servo session resume {kept}")),
        "the run kept session {kept} and never said so; it printed:\n{printed}"
    );
}

#[test]
fn a_typed_line_gets_a_streamed_reply_and_ctrl_c_leaves() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![Reply {
        assert: Assert::default(),
        text: Some("Hello from the scripted model.".to_owned()),
        tool_calls: Vec::new(),
        status: None,
        retry_after_s: None,
        delay_ms: 0,
    }]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_for(SETTLED);
    surface.type_at("say hello\r");
    surface.wait_for("Hello from the scripted model.");
    surface.wait_for(SETTLED);
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());

    surface.type_at("\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
    surface.wait_for("Resume with: servo session resume ");
}

#[test]
fn ctrl_c_stops_a_turn_that_is_still_running() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![slow_reply()]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_for(SETTLED);

    surface.type_at("ask something slow\r");
    // The turn is drawn as a sent turn while the reply is still being written,
    // which is what says it is in flight: the surface has no idle word for it.
    surface.wait_for("\u{25c6} ask something slow");
    // The queue key is the status row's word for a turn still running. Waiting on
    // a key hint that is up either way — `Ctrl+O output` is — returns before the
    // turn has even started, which measures typing a key and not stopping one.
    surface.wait_for("Ctrl+Enter");

    let asked = Instant::now();
    surface.type_at("\u{3}");
    surface.wait_until_gone("Ctrl+Enter");
    assert!(
        asked.elapsed() < Duration::from_secs(2),
        "the turn took {:?} to stop",
        asked.elapsed()
    );

    surface.type_at("\u{3}");
    assert_eq!(surface.wait_for_exit(), 3, "an interrupted session exits 3");
}

/// Ctrl-C reaches the child a `delegate` is waiting on, even through a shim that
/// ignores SIGINT: the child's command stops while the surface is still open,
/// rather than once the parent's shell gives up and kills the shim.
#[test]
fn ctrl_c_stops_the_child_a_delegate_is_waiting_on() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let bash = |command: &str, description: &str| Reply {
        assert: Assert::default(),
        text: None,
        tool_calls: vec![common::scenario::ToolCall {
            name: "bash".to_owned(),
            arguments: serde_json::json!({ "command": command, "description": description }),
        }],
        status: None,
        retry_after_s: None,
        delay_ms: 0,
    };
    // The parent's call ignores SIGINT, and the shim inherits that, so only the
    // session can stop the child in time. The child runs in the parent's directory,
    // which is the scratch directory.
    let mock = Mock::start(vec![
        bash("trap '' INT; delegate keep writing", "Ask a child session"),
        bash(
            "while :; do echo beat >> beats.txt; sleep 0.1; done",
            "Keep writing",
        ),
    ]);
    let mut surface = Surface::start_fixture(scratch.path(), &mock);
    surface.wait_for(SETTLED);
    surface.type_at("start the child\r");

    let beats = scratch.path().join("beats.txt");
    let count = || std::fs::read_to_string(&beats).map_or(0, |text| text.lines().count());
    let deadline = Instant::now() + PATIENCE;
    while count() < 3 {
        assert!(
            Instant::now() < deadline,
            "the child never started writing; the surface showed:\n{}",
            surface.screen.text()
        );
        std::thread::sleep(Duration::from_millis(50));
    }

    let asked = Instant::now();
    surface.type_at("\u{3}");
    // Stopped is five beats' worth of quiet; the time it stopped is the last beat
    // seen before that.
    let mut seen = count();
    let mut grew = asked;
    while grew.elapsed() < Duration::from_millis(500) {
        assert!(
            asked.elapsed() < Duration::from_secs(10),
            "the child never stopped writing"
        );
        std::thread::sleep(Duration::from_millis(20));
        let now = count();
        if now != seen {
            seen = now;
            grew = Instant::now();
        }
    }
    let stopped = grew.duration_since(asked);
    eprintln!("the child stopped writing {stopped:?} after ctrl-c");
    assert!(
        surface
            .child
            .try_wait()
            .expect("the surface's status")
            .is_none(),
        "the surface is still open while the child stops"
    );
    assert!(
        stopped < Duration::from_millis(1_500),
        "the child kept writing for {stopped:?} after ctrl-c"
    );

    let sessions = scratch.path().join(".servo/sessions");
    let child_log = || {
        std::fs::read_dir(&sessions)
            .ok()?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .find(|path| {
                std::fs::read_to_string(path.join("meta.json"))
                    .is_ok_and(|meta| meta.contains("\"parent_id\""))
            })
            .and_then(|path| std::fs::read_to_string(path.join("events.jsonl")).ok())
    };
    let interrupted = |log: &str| {
        log.lines().any(|line| {
            line.contains(r#""type":"turn.finished""#) && line.contains(r#""reason":"interrupted""#)
        })
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let log = child_log();
        if log.as_deref().is_some_and(interrupted) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the child's turn never finished as interrupted; its log:\n{}",
            log.unwrap_or_default()
        );
        std::thread::sleep(Duration::from_millis(50));
    }

    surface.wait_until_gone("Ctrl+Enter");
    surface.type_at("\u{3}");
    assert_eq!(surface.wait_for_exit(), 3, "an interrupted session exits 3");
    assert_eq!(mock.received(), 2, "neither turn asked the model again");
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
}

/// A servo killed inside a `delegate` leaves the child's command running and the
/// child's turn open, and the terminal surface's resume has to settle both.
///
/// That path settles twice: once before the surface starts, which stops the command
/// and lets every lock go with its verdict still in the child's own file, and again
/// in the resume itself, which has to find that verdict and record it. The headless
/// scenarios settle once, so only this test says whether the second pass carries the
/// sessions below it into the resumed session.
#[test]
fn a_terminal_resume_records_what_a_killed_child_left_running_and_closes_the_child() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let bash = |command: &str, description: &str| Reply {
        assert: Assert::default(),
        text: None,
        tool_calls: vec![common::scenario::ToolCall {
            name: "bash".to_owned(),
            arguments: serde_json::json!({ "command": command, "description": description }),
        }],
        status: None,
        retry_after_s: None,
        delay_ms: 0,
    };
    let mock = Mock::start(vec![
        bash("delegate keep writing", "Ask a child session"),
        bash(
            "while :; do echo beat >> beats.txt; sleep 0.1; done",
            "Keep writing",
        ),
    ]);
    let beats = scratch.path().join("beats.txt");
    let count = || std::fs::read_to_string(&beats).map_or(0, |text| text.lines().count());

    let mut killed = Surface::start_fixture(scratch.path(), &mock);
    killed.wait_for(SETTLED);
    killed.type_at("start the child\r");
    let deadline = Instant::now() + PATIENCE;
    while count() < 3 {
        assert!(
            Instant::now() < deadline,
            "the child never started writing; the surface showed:\n{}",
            killed.screen.text()
        );
        std::thread::sleep(Duration::from_millis(50));
    }

    // The pty's own kill is a hangup, which the surface answers by closing what it
    // started. Only a kill it cannot answer leaves the child's command behind.
    let pid = killed.child.process_id().expect("the surface's pid");
    let sent = std::process::Command::new("kill")
        .arg("-KILL")
        .arg(pid.to_string())
        .status()
        .expect("running kill");
    assert!(sent.success(), "kill -KILL {pid} failed");
    killed.wait_for_exit();
    let before = count();
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        count() > before,
        "the child's command did not outlive the surface, so there is nothing to settle"
    );

    let mut resumed = Surface::start_with(
        "servo-fixture",
        scratch.path(),
        scratch.path(),
        &["session", "resume"],
        &mock,
    );
    resumed.wait_for(SETTLED);

    let quiet = count();
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(
        count(),
        quiet,
        "the resume left the child's command running"
    );

    let sessions = scratch.path().join(".servo/sessions");
    let log_of = |child: bool| {
        std::fs::read_dir(&sessions)
            .ok()?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .find(|path| {
                std::fs::read_to_string(path.join("meta.json"))
                    .is_ok_and(|meta| meta.contains("\"parent_id\"") == child)
            })
            .map(|path| {
                let name = path.file_name().expect("a session directory has a name");
                let log = std::fs::read_to_string(path.join("events.jsonl")).unwrap_or_default();
                (name.to_string_lossy().into_owned(), log)
            })
    };
    let (child, _) = log_of(true).expect("the child's session is stored");
    let recorded = format!(r#""session_id":"{child}""#);
    let deadline = Instant::now() + PATIENCE;
    loop {
        let (_, parent) = log_of(false).expect("the parent's session is stored");
        if parent
            .lines()
            .any(|line| line.contains(r#""type":"command.reaped""#) && line.contains(&recorded))
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the resumed session never recorded the command session {child} left running; its log:\n{parent}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }

    // The child is closed after the parent says what it found, so it is read last.
    let deadline = Instant::now() + PATIENCE;
    loop {
        let listed = harness::command_for("servo-fixture", scratch.path(), &mock.base_url())
            .args(["session", "ls", "--json", "--all"])
            .output()
            .expect("servo lists the sessions");
        let listed = String::from_utf8_lossy(&listed.stdout).into_owned();
        if listed.contains(r#""depth":1,"status":"interrupted""#) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the child's turn was never closed; the listing said:\n{listed}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }

    // Leaving ends the session; its status is not what this test is about.
    resumed.type_at("\u{3}");
    resumed.wait_for_exit();
    assert_eq!(mock.received(), 2, "neither session asked the model again");
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
}

/// A line that opens with `/` belongs to the surface: the command the build
/// registered runs there, and the session never hears about it.
#[test]
fn a_slash_command_runs_in_the_surface_and_is_not_a_turn() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    let mut surface = Surface::start_fixture(scratch.path(), &mock);
    surface.wait_for(SETTLED);

    surface.type_at("/fixture-thing two words\r");
    surface.wait_for("the fixture slash command ran: two words");
    surface.wait_for(SETTLED);
    assert_eq!(
        mock.received(),
        0,
        "a slash command is not sent to the model"
    );

    surface.type_at("\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// `/reload` rebuilds the session's prompt and slash commands, and `/plugin`
/// lists contributions, writes the user config, and points at `/reload`.
#[test]
fn reload_and_plugin_work_from_the_surface() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    let mut surface = Surface::start_fixture(scratch.path(), &mock);
    surface.wait_for(SETTLED);

    surface.type_at("/reload\r");
    surface.wait_for("Reloaded");
    surface.wait_for("The system prompt was re-rendered");
    surface.wait_for(SETTLED);

    surface.type_at("/plugin ls\r");
    surface.wait_for("fixture_api");
    surface.wait_for("fixture-ext");
    surface.wait_for(SETTLED);

    let config = scratch.path().join(".servo/config.json");
    let written = || std::fs::read_to_string(&config).expect("the user config");

    // Each step waits for text no earlier step printed, so a step cannot pass on
    // what is already on the screen. Slash commands run one at a time, so the one
    // typed after `/reload` sees the reloaded table.
    surface.type_at("/plugin disable hello\r");
    surface.wait_for("— disabled");
    surface.wait_for(SETTLED);
    assert!(written().contains("\"disabled\""), "{}", written());

    surface.type_at("/reload\r");
    surface.type_at("/fixture-thing gone\r");
    surface.wait_for("there is no `/fixture-thing`");
    surface.wait_for(SETTLED);

    surface.type_at("/plugin enable hello\r");
    surface.wait_for("— enabled");
    surface.wait_for(SETTLED);
    assert!(!written().contains("\"disabled\""), "{}", written());

    surface.type_at("/reload\r");
    surface.type_at("/fixture-thing back\r");
    surface.wait_for("the fixture slash command ran: back");
    surface.wait_for(SETTLED);

    // A reload says what a start would have warned about, and what it changed
    // about how commands are confined, without refusing either.
    std::fs::write(
        &config,
        r#"{"sandbox": {"mode": "fixture_mode"},
            "providers": {"mock": {"extra_body": {"reasoning_effort": "high"}}}}"#,
    )
    .expect("a changed user config");
    surface.type_at("/reload\r");
    surface.wait_for("extra_body.reasoning_effort is ignored");
    surface.wait_for("sandbox executor changed from");
    surface.wait_for(SETTLED);

    surface.type_at("/quit\r");
    assert_eq!(surface.wait_for_exit(), 0);
    assert_eq!(mock.received(), 0, "reload and plugin are surface commands");
}

/// `/plugin` refuses the same disable the CLI does: the session's provider key is
/// in the store the secrets plugin supplies.
#[test]
fn the_surface_refuses_to_disable_the_store_holding_the_provider_key() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    let config = scratch.path().join(".servo/config.json");
    std::fs::create_dir_all(config.parent().expect("a parent")).expect("a servo home");
    std::fs::write(
        &config,
        format!(
            r#"{{"providers":{{"mock":{{"api":"chat_completions","base_url":"{}"}}}}}}"#,
            mock.base_url()
        ),
    )
    .expect("a config");
    let backend = scratch.path().join("secrets-backend.json");
    let mut set = harness::command_for("servo-fixture", scratch.path(), &mock.base_url())
        .args(["secret", "set", "provider/mock"])
        .env("SERVO_SECRETS_TEST_BACKEND", &backend)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .expect("servo starts");
    set.stdin
        .take()
        .expect("a pipe")
        .write_all(b"sk-surface-e2e\n")
        .expect("the secret is written");
    assert!(set.wait().expect("it exits").success());

    let mut surface = Surface::start_env(
        "servo-fixture",
        scratch.path(),
        scratch.path(),
        &[],
        &mock,
        |command| {
            command.env("SERVO_SECRETS_TEST_BACKEND", &backend);
            command.env_remove("SERVO_API_KEY_ENV");
        },
    );
    surface.wait_for(SETTLED);

    surface.type_at("/plugin disable secrets\r");
    surface.wait_for("reads its key from");
    surface.wait_for(SETTLED);

    surface.type_at("/quit\r");
    assert_eq!(surface.wait_for_exit(), 0);
    assert!(
        !std::fs::read_to_string(&config)
            .expect("the config")
            .contains("disabled"),
        "a refused toggle leaves the config alone"
    );
}

/// `/help` is answered from the registry, so what it lists is what can be typed —
/// including the commands other plugins contributed.
#[test]
fn help_lists_the_commands_this_build_has() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    let mut surface = Surface::start_fixture(scratch.path(), &mock);
    surface.wait_for(SETTLED);

    surface.type_at("/help\r");
    surface.wait_for("/model");
    surface.wait_for("/fixture-thing");
    // The alias suffix is the table's second column, so waiting on it waits for
    // the listing itself rather than for a name the completion list also shows.
    surface.wait_for("alias:");
    assert_eq!(mock.received(), 0, "help is answered by the surface");

    // `/exit` is the other name `/quit` answers to.
    surface.type_at("/exit\r");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// The completion list belongs to the surface, not to the app it was built
/// with. A switched-to session is a fresh app, and a field that offers nothing
/// after it is a field that stopped working for the rest of the run: typing
/// `/he` and submitting runs `/he`, not `/help`.
#[test]
fn a_switched_surface_still_completes() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![Reply {
        assert: Assert::default(),
        text: Some("the first answer".to_owned()),
        tool_calls: Vec::new(),
        status: None,
        retry_after_s: None,
        delay_ms: 0,
    }]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_for(SETTLED);

    surface.type_at("/new\r");
    surface.wait_for(SETTLED);
    // The first Enter finishes the name, the second runs it.
    surface.type_at("/he\r\r");
    surface.wait_for("alias:");

    surface.type_at("\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

#[test]
fn a_character_split_across_two_reads_comes_back_whole() {
    let written = "▌ 日 ok".as_bytes();
    for at in 0..=written.len() {
        let mut carry = Vec::new();
        let mut text = decode(&mut carry, &written[..at]).unwrap_or_default();
        text.push_str(&decode(&mut carry, &written[at..]).unwrap_or_default());
        assert_eq!(text, "▌ 日 ok", "split at {at}");
        assert!(carry.is_empty(), "split at {at} left {carry:?}");
    }
}

/// A project whose config sets a plugin key is not trusted until the user says
/// so at the surface; accepting writes the trust and starts the session.
#[test]
fn a_tui_prompt_can_grant_trust_for_an_untrusted_project() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let home = scratch.path().join("home");
    let project = scratch.path().join("project");
    for directory in [&home, &project] {
        std::fs::create_dir_all(directory).expect("a directory");
    }
    std::fs::create_dir_all(project.join(".git")).expect("a git directory");
    std::fs::write(project.join(".servo.json"), r#"{"secrets": {}}"#).expect("a project config");
    let mock = Mock::start(Vec::new());

    let mut surface = Surface::start_in(&project, &home, &[], &mock);
    surface.wait_for("Trust this project and load its config?");
    // The question box's hints replace the prompt's. One row of them can arrive
    // in several reads, so wait for its last words before reading the screen.
    surface.wait_for("Esc decline");
    assert!(
        !surface.screen.text().contains(SETTLED) && !surface.screen.text().contains("→"),
        "the prompt inbox is replaced, not shown beside the question: {}",
        surface.screen.text()
    );
    surface.type_at("\r");
    surface.wait_for(SETTLED);
    surface.type_at("\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);

    let trust = std::fs::read_to_string(home.join(".servo/trust.json")).expect("a trust store");
    let value: serde_json::Value = serde_json::from_str(&trust).expect("json");
    assert_eq!(value["version"], 1);
    let root = project.canonicalize().expect("canonical project");
    assert_eq!(
        value["trusted_roots"][0],
        root.to_string_lossy().as_ref(),
        "{trust}"
    );
}

/// A repository is a project even when its config only sets safe presentation
/// keys, so the surface asks before loading it.
#[test]
fn a_tui_prompt_asks_trust_for_an_untrusted_repository_with_safe_config() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let home = scratch.path().join("home");
    let project = scratch.path().join("project");
    for directory in [&home, &project] {
        std::fs::create_dir_all(directory).expect("a directory");
    }
    std::fs::create_dir_all(project.join(".git")).expect("a git directory");
    std::fs::write(
        project.join(".servo.json"),
        r#"{"tui": {"bash_verbosity": "command"}}"#,
    )
    .expect("a project config");
    let mock = Mock::start(Vec::new());

    let mut surface = Surface::start_in(&project, &home, &[], &mock);
    surface.wait_for("Trust this project");
    surface.type_at("\r");
    surface.wait_for(SETTLED);
    surface.type_at("\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);

    let trust = std::fs::read_to_string(home.join(".servo/trust.json")).expect("a trust store");
    let value: serde_json::Value = serde_json::from_str(&trust).expect("json");
    let root = project.canonicalize().expect("canonical project");
    assert_eq!(value["trusted_roots"][0], root.to_string_lossy().as_ref());
}

/// The startup question and the session share one alternate screen, so taking
/// the trust answer does not flash the shell in between.
#[test]
fn trusting_a_project_does_not_leave_the_alternate_screen() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let home = scratch.path().join("home");
    let project = scratch.path().join("project");
    for directory in [&home, &project] {
        std::fs::create_dir_all(directory).expect("a directory");
    }
    std::fs::create_dir_all(project.join(".git")).expect("a git directory");
    let mock = Mock::start(Vec::new());

    let mut surface = Surface::start_in(&project, &home, &[], &mock);
    surface.wait_for("Trust this project");
    assert!(
        surface.screen.alternate(),
        "the question is on the alternate screen"
    );
    let switches = surface.screen.alternate_switches();
    assert!(switches > 0, "the alternate screen was entered");
    surface.type_at("\r");
    surface.wait_for(SETTLED);
    assert!(
        surface.screen.alternate(),
        "the session starts on the same alternate screen"
    );
    assert_eq!(
        surface.screen.alternate_switches(),
        switches,
        "the surface left and re-entered the alternate screen between the question and the session"
    );
    surface.type_at("\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// A repository with no `.servo.json` still gets an explicit trust decision
/// before the surface opens.
#[test]
fn a_tui_prompt_asks_trust_for_an_untrusted_repository_without_config() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let home = scratch.path().join("home");
    let project = scratch.path().join("project");
    for directory in [&home, &project] {
        std::fs::create_dir_all(directory).expect("a directory");
    }
    std::fs::create_dir_all(project.join(".git")).expect("a git directory");
    let mock = Mock::start(Vec::new());

    let mut surface = Surface::start_in(&project, &home, &[], &mock);
    surface.wait_for("Trust this project");
    surface.type_at("\r");
    surface.wait_for(SETTLED);
    surface.type_at("\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// Declining the prompt leaves the surface with nothing to start.
#[test]
fn a_tui_prompt_can_decline_trust_and_quit() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let home = scratch.path().join("home");
    let project = scratch.path().join("project");
    for directory in [&home, &project] {
        std::fs::create_dir_all(directory).expect("a directory");
    }
    std::fs::create_dir_all(project.join(".git")).expect("a git directory");
    std::fs::write(project.join(".servo.json"), r#"{"secrets": {}}"#).expect("a project config");
    let mock = Mock::start(Vec::new());

    let mut surface = Surface::start_in(&project, &home, &[], &mock);
    surface.wait_for("Trust this project and load its config?");
    surface.type_at("\u{1b}");
    assert_eq!(surface.wait_for_exit(), 0);
    assert!(
        !home.join(".servo/trust.json").exists(),
        "declining must not write the trust store"
    );
}

/// `trust.deny_behavior = "no_config"` starts the surface with the gated keys
/// skipped, and says so instead of silently ignoring them.
#[test]
fn a_declined_project_with_no_config_starts_and_names_the_skipped_keys() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let home = scratch.path().join("home");
    let project = scratch.path().join("project");
    for directory in [&home, &project] {
        std::fs::create_dir_all(directory).expect("a directory");
    }
    std::fs::create_dir_all(project.join(".git")).expect("a git directory");
    std::fs::create_dir_all(home.join(".servo")).expect("a servo home");
    std::fs::write(
        home.join(".servo/config.json"),
        r#"{"trust": {"deny_behavior": "no_config"}}"#,
    )
    .expect("a user config");
    std::fs::write(project.join(".servo.json"), r#"{"secrets": {}}"#).expect("a project config");
    let mock = Mock::start(Vec::new());

    let mut surface = Surface::start_in(&project, &home, &[], &mock);
    surface.wait_for("Trust this project and load its config?");
    surface.type_at("\u{1b}");
    surface.wait_for(SETTLED);
    surface.wait_for("skipped config keys");
    surface.type_at("\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
    assert!(
        !home.join(".servo/trust.json").exists(),
        "declining must not write the trust store"
    );
}

/// A child session in the same untrusted workspace inherits the surface's
/// `no_config` decision instead of demanding its own trust decision.
#[test]
fn a_child_of_a_no_config_surface_skips_the_untrusted_project_config() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let home = scratch.path().join("home");
    let project = scratch.path().join("project");
    for directory in [&home, &project] {
        std::fs::create_dir_all(directory).expect("a directory");
    }
    std::fs::create_dir_all(project.join(".git")).expect("a git directory");
    std::fs::create_dir_all(home.join(".servo")).expect("a servo home");
    std::fs::write(
        home.join(".servo/config.json"),
        r#"{"trust": {"deny_behavior": "no_config"}}"#,
    )
    .expect("a user config");
    std::fs::write(project.join(".servo.json"), r#"{"secrets": {}}"#).expect("a project config");
    let mock = Mock::start(vec![
        Reply {
            assert: Assert::default(),
            text: None,
            tool_calls: vec![common::scenario::ToolCall {
                name: "bash".to_owned(),
                arguments: serde_json::json!({
                    "command": "delegate child work",
                    "description": "start a child",
                }),
            }],
            status: None,
            retry_after_s: None,
            delay_ms: 0,
        },
        Reply {
            assert: Assert::default(),
            text: Some("the child answer".to_owned()),
            tool_calls: Vec::new(),
            status: None,
            retry_after_s: None,
            delay_ms: 0,
        },
        Reply {
            assert: Assert::default(),
            text: Some("the parent answer".to_owned()),
            tool_calls: Vec::new(),
            status: None,
            retry_after_s: None,
            delay_ms: 0,
        },
    ]);

    let mut surface = Surface::start_with("servo-fixture", &project, &home, &[], &mock);
    surface.wait_for("Trust this project and load its config?");
    surface.type_at("\u{1b}");
    surface.wait_for(SETTLED);
    surface.wait_for("skipped config keys");
    surface.type_at("ask the child\r");
    surface.wait_for("the parent answer");
    assert_eq!(mock.received(), 3, "the child ran its own turn");
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    surface.type_at("\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
    assert!(!home.join(".servo/trust.json").exists());
}

/// The whole `/effort` journey: read the default, change it, send a turn at the
/// new level, be refused one the model lacks, get the level back after a model
/// switch, and find it still in force on a resume.
#[test]
fn a_reasoning_level_chosen_at_the_surface_is_sent_and_remembered() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    std::fs::create_dir_all(scratch.path().join(".servo")).expect("a config directory");
    std::fs::write(
        scratch.path().join(".servo/config.json"),
        r#"{
          "providers": {
            "mock": {
              "capabilities": { "reasoning": { "efforts": ["low", "medium", "high"] } },
              "models": {
                "scenario": { "default_reasoning_effort": "medium" },
                "other": { "default_reasoning_effort": "low" }
              }
            }
          }
        }"#,
    )
    .expect("a user config");
    let at_high = |text: &str| Reply {
        assert: Assert {
            body: Some(r#""reasoning_effort":\s*"high""#.to_owned()),
            ..Assert::default()
        },
        text: Some(text.to_owned()),
        tool_calls: Vec::new(),
        status: None,
        retry_after_s: None,
        delay_ms: 0,
    };
    let mock = Mock::start(vec![at_high("first reply"), at_high("second reply")]);

    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_for(SETTLED);
    surface.wait_for("Medium");
    surface.type_at("/effort\r");
    surface.wait_for("currently set to medium");
    surface.type_at("/effort high\r");
    surface.wait_for("effort is now high");
    surface.wait_for("High");
    surface.type_at("/thinking max\r");
    surface.wait_for("could not be set to max");

    surface.type_at("/model mock/other\r");
    surface.wait_for("Low");
    surface.type_at("/model mock/scenario\r");
    surface.wait_for("High");
    surface.type_at("say hello\r");
    surface.wait_for("first reply");
    surface.wait_for(SETTLED);
    surface.type_at("\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
    drop(surface);

    let id = only_session(scratch.path());
    let args = ["session", "resume", id.as_str()];
    let mut resumed = Surface::start_in(scratch.path(), scratch.path(), &args, &mock);
    resumed.wait_for("High");
    resumed.type_at("again\r");
    resumed.wait_for("second reply");
    resumed.wait_for(SETTLED);
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    assert_eq!(mock.received(), 2, "slash commands are not turns");
    resumed.type_at("\u{3}");
    assert_eq!(resumed.wait_for_exit(), 0);
}

/// A level chosen with `/effort` outlives a `/reload` while the config still
/// declares it, and gives way to the model's default once it does not.
#[test]
fn a_reasoning_level_outlives_a_reload_until_the_config_drops_it() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    std::fs::create_dir_all(scratch.path().join(".servo")).expect("a config directory");
    let declare = |efforts: &str| {
        std::fs::write(
            scratch.path().join(".servo/config.json"),
            format!(
                r#"{{"providers": {{"mock": {{
                    "capabilities": {{ "reasoning": {{ "efforts": [{efforts}] }} }},
                    "models": {{ "scenario": {{ "default_reasoning_effort": "medium" }} }}
                }}}}}}"#
            ),
        )
        .expect("a user config");
    };
    let at = |level: &str, text: &str| Reply {
        assert: Assert {
            body: Some(format!(r#""reasoning_effort":\s*"{level}""#)),
            ..Assert::default()
        },
        text: Some(text.to_owned()),
        tool_calls: Vec::new(),
        status: None,
        retry_after_s: None,
        delay_ms: 0,
    };
    let mock = Mock::start(vec![
        at("high", "first reply"),
        at("medium", "second reply"),
    ]);

    declare(r#""medium", "high""#);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_for(SETTLED);
    surface.type_at("/effort high\r");
    surface.wait_for("effort is now high");

    declare(r#""low", "medium", "high""#);
    surface.type_at("/reload\r");
    surface.wait_for("Reloaded");
    surface.type_at("/effort\r");
    surface.wait_for("currently set to high");
    surface.type_at("say hello\r");
    surface.wait_for("first reply");
    surface.wait_for(SETTLED);

    declare(r#""low", "medium""#);
    surface.type_at("/reload\r");
    surface.wait_for(SETTLED);
    surface.type_at("/effort\r");
    surface.wait_for("currently set to medium");
    surface.type_at("again\r");
    surface.wait_for("second reply");
    surface.wait_for(SETTLED);
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    surface.type_at("\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// A level cannot change under a turn that is already running.
#[test]
fn changing_the_reasoning_level_is_refused_during_a_turn() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![slow_reply()]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_for(SETTLED);

    surface.type_at("ask something slow\r");
    surface.wait_for("Ctrl+Enter");
    surface.type_at("/effort low\r");
    surface.wait_for("This session is running a turn");

    surface.type_at("\u{3}");
    surface.wait_until_gone("Ctrl+Enter");
    surface.type_at("\u{3}");
    assert_eq!(surface.wait_for_exit(), 3);
}

/// Disabling `secrets` and reloading does not take away the protection the
/// session already gave: the provider key stays out of the request, the log, and
/// the log of a child spawned afterwards.
#[test]
fn a_reload_without_the_redactor_keeps_the_key_out_of_the_session_and_its_children() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    std::fs::write(scratch.path().join("key.txt"), "scenario-key").expect("a key file");
    let scrubbed = || Assert {
        body_not: Some("scenario-key".to_owned()),
        ..Assert::default()
    };
    let reply = |text: &str, tool_calls| Reply {
        assert: scrubbed(),
        text: Some(text.to_owned()),
        tool_calls,
        status: None,
        retry_after_s: None,
        delay_ms: 0,
    };
    let delegate = common::scenario::ToolCall {
        name: "bash".to_owned(),
        arguments: serde_json::json!({
            "command": "delegate \"$(cat key.txt)\"",
            "description": "Ask a child session",
        }),
    };
    let mock = Mock::start(vec![
        reply("", vec![delegate]),
        reply("the child looked", Vec::new()),
        reply("the parent answered", Vec::new()),
    ]);

    let mut surface = Surface::start_fixture(scratch.path(), &mock);
    surface.wait_for(SETTLED);
    surface.type_at("/plugin disable secrets\r");
    surface.wait_for("— disabled");
    surface.wait_for(SETTLED);
    surface.type_at("/reload\r");
    surface.wait_for("Reloaded");
    surface.wait_for(SETTLED);
    surface.type_at("remember scenario-key\r");
    surface.wait_for("the parent answered");
    surface.wait_for(SETTLED);
    surface.type_at("/quit\r");
    assert_eq!(surface.wait_for_exit(), 0);

    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    let sessions = scratch.path().join(".servo/sessions");
    let logs: Vec<String> = std::fs::read_dir(&sessions)
        .expect("the session store")
        .map(|entry| entry.expect("an entry").path().join("events.jsonl"))
        .filter(|path| path.is_file())
        .map(|path| std::fs::read_to_string(path).expect("a log"))
        .collect();
    assert_eq!(logs.len(), 2, "the parent and its child");
    for log in &logs {
        assert!(!log.contains("scenario-key"), "{log}");
    }
}

/// A scripted reply that says `text` and asserts nothing about the request.
fn says(text: &str) -> Reply {
    asserting(text, Assert::default())
}

/// A scripted reply that says `text` once the request satisfies `assert`.
fn asserting(text: &str, assert: Assert) -> Reply {
    Reply {
        assert,
        text: Some(text.to_owned()),
        tool_calls: Vec::new(),
        status: None,
        retry_after_s: None,
        delay_ms: 0,
    }
}

/// A request body that must carry `present` and must not carry `absent`.
fn body(present: &str, absent: Option<&str>) -> Assert {
    Assert {
        body: Some(present.to_owned()),
        body_not: absent.map(str::to_owned),
        ..Assert::default()
    }
}

/// The user config the compaction scenarios share: the mock's model has a window of
/// two tokens, and the mock reports one token for every request.
fn compaction_config(home: &Path, compaction: &str) {
    std::fs::create_dir_all(home.join(".servo")).expect("a servo home");
    std::fs::write(
        home.join(".servo/config.json"),
        format!(
            r#"{{"compaction": {compaction},
                "providers": {{"mock": {{"models": {{"scenario": {{"context_window": 2}}}}}}}}}}"#
        ),
    )
    .expect("a user config");
}

/// What the session a person started logged: the one at depth 0, whatever children
/// it started beside it.
fn session_log(home: &Path) -> String {
    let root = home.join(".servo/sessions");
    let logs: Vec<String> = std::fs::read_dir(&root)
        .unwrap_or_else(|error| panic!("reading {}: {error}", root.display()))
        .filter_map(|entry| std::fs::read_to_string(entry.ok()?.path().join("events.jsonl")).ok())
        .filter(|log| log.contains(r#""type":"session.created""#) && log.contains(r#""depth":0"#))
        .collect();
    assert_eq!(logs.len(), 1, "one session at depth 0");
    logs.into_iter().next().expect("one log")
}

/// Say `line`, wait for the model's `answer`, and for the surface to settle.
fn turn(surface: &mut Surface, line: &str, answer: &str) {
    surface.type_at(&format!("{line}\r"));
    surface.wait_for(answer);
    surface.wait_for(SETTLED);
}

/// With `compaction.auto` on, the turn after the last reply nears the window starts
/// by summarizing everything before the previous turn, and the model is sent the
/// summary in its place. The summarizer is a child on the same endpoint here.
#[test]
fn a_session_near_its_window_compacts_before_its_next_turn() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    compaction_config(
        scratch.path(),
        r#"{"auto": true, "auto_threshold_percent": 50}"#,
    );
    let mock = Mock::start(vec![
        says("first answer"),
        says("second answer"),
        // The summarizer's own request: it is told the first exchange and only that,
        // and it is offered no tool to run anything with.
        asserting(
            "the summary of the first exchange",
            Assert {
                tools: Some(false),
                ..body("first question", Some("second question"))
            },
        ),
        // The third turn's request: the summary stands where the first exchange was.
        asserting(
            "third answer",
            body("the summary of the first exchange", Some("first answer")),
        ),
    ]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_for(SETTLED);

    turn(&mut surface, "first question", "first answer");
    turn(&mut surface, "second question", "second answer");
    turn(&mut surface, "third question", "third answer");

    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    assert_eq!(mock.received(), 4);
    surface.type_at("\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
    let log = session_log(scratch.path());
    assert!(log.contains(r#""type":"context.edit""#), "{log}");
    assert!(log.contains(r#""op":"summarize""#), "{log}");
    assert!(
        log.contains("compacted 2 messages"),
        "the person is told: {log}"
    );
    assert!(log.contains(r#""model_role":"summarizer""#), "{log}");
    assert!(
        log.contains("first answer"),
        "the log keeps what the model no longer sees"
    );
}

/// `/compact` summarizes on request even with `auto` off, reports what it did, and
/// says there is nothing to do the second time.
#[test]
fn compact_summarizes_on_request_and_then_has_nothing_left_to_do() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    compaction_config(scratch.path(), "{}");
    let mock = Mock::start(vec![
        says("first answer"),
        says("second answer"),
        says("the summary of the first exchange"),
        asserting(
            "third answer",
            body("the summary of the first exchange", Some("first answer")),
        ),
        says("fourth answer"),
        // The second compaction is told the first summary and what came after it, and
        // is not shown the messages the first summary already stands for. That is the
        // second question onward; the first exchange is only in the summary.
        asserting(
            "the one summary of everything",
            body("earlier summary", Some("first question")),
        ),
        // Afterwards the model is sent that one summary and not the first.
        asserting(
            "fifth answer",
            body(
                "the one summary of everything",
                Some("the summary of the first exchange"),
            ),
        ),
    ]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_for(SETTLED);
    turn(&mut surface, "first question", "first answer");
    turn(&mut surface, "second question", "second answer");

    surface.type_at("/compact\r");
    surface.wait_for("compacted 2 messages");
    surface.type_at("/compact\r");
    surface.wait_for("nothing to compact");
    assert_eq!(mock.received(), 3, "the second /compact asked no model");

    turn(&mut surface, "third question", "third answer");
    turn(&mut surface, "fourth question", "fourth answer");
    surface.type_at("/compact\r");
    surface.wait_for("earlier summary)");
    turn(&mut surface, "fifth question", "fifth answer");

    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    surface.type_at("\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// A summarizer that fails costs nothing: `/compact` says so, the session is as it
/// was, and the next turn still carries every message.
#[test]
fn a_failed_compaction_changes_nothing_and_says_so() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    compaction_config(scratch.path(), "{}");
    let refused = Reply {
        status: Some(400),
        text: None,
        ..says("")
    };
    let mock = Mock::start(vec![
        says("first answer"),
        says("second answer"),
        refused,
        asserting("third answer", body("first answer", None)),
    ]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_for(SETTLED);
    turn(&mut surface, "first question", "first answer");
    turn(&mut surface, "second question", "second answer");

    surface.type_at("/compact\r");
    surface.wait_for("changed nothing");

    turn(&mut surface, "third question", "third answer");
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    surface.type_at("\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
    assert!(!session_log(scratch.path()).contains("context.edit"));
}

/// A build with the plugin off never compacts, however full the context gets, and
/// has no `/compact`.
#[test]
fn a_session_with_compaction_disabled_never_compacts() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    compaction_config(
        scratch.path(),
        r#"{"disabled": true, "auto": true, "auto_threshold_percent": 50}"#,
    );
    let mock = Mock::start(vec![
        says("first answer"),
        says("second answer"),
        asserting("third answer", body("first answer", None)),
    ]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_for(SETTLED);
    turn(&mut surface, "first question", "first answer");
    turn(&mut surface, "second question", "second answer");
    turn(&mut surface, "third question", "third answer");

    // Waiting for the word alone would match the line as typed, before the surface has
    // tried to run it; the refusal is what says the command is not there.
    surface.type_at("/compact\r");
    surface.wait_for("there is no `/compact`");
    assert_eq!(mock.received(), 3, "nothing summarized anything");
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    surface.type_at("\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
    assert!(!session_log(scratch.path()).contains("context.edit"));
}

/// Run `servo-fixture` headlessly with `home` as the user's home, against the
/// config file there rather than the harness's model and key variables.
fn headless(cwd: &Path, home: &Path, mock: &Mock, args: &[&str], stdin: &str) {
    let mut command = harness::command_for("servo-fixture", cwd, &mock.base_url());
    command
        .args(args)
        .env("HOME", home)
        .env(
            "SERVO_SECRETS_TEST_BACKEND",
            home.join("secrets-backend.json"),
        )
        .env_remove("SERVO_MODEL")
        .env_remove("SERVO_API_KEY_ENV")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = command.spawn().expect("servo starts");
    child
        .stdin
        .take()
        .expect("a pipe")
        .write_all(stdin.as_bytes())
        .expect("the input is written");
    let done = child.wait_with_output().expect("it exits");
    assert!(done.status.success(), "{args:?}: {done:?}");
}

/// The interactive fixture in `cwd`, reading the same config [`headless`] does.
fn configured_surface(cwd: &Path, home: &Path, mock: &Mock) -> Surface {
    let backend = home.join("secrets-backend.json");
    Surface::start_env("servo-fixture", cwd, home, &[], mock, |command| {
        command.env("SERVO_SECRETS_TEST_BACKEND", &backend);
        command.env_remove("SERVO_MODEL");
        command.env_remove("SERVO_API_KEY_ENV");
    })
}

/// A user config whose default provider takes its key from the environment, and
/// a second one, `kept`, whose key is in the secret store.
fn two_providers(home: &Path, mock: &Mock) {
    std::fs::create_dir_all(home.join(".servo")).expect("a servo home");
    std::fs::write(
        home.join(".servo/config.json"),
        format!(
            r#"{{"model": {{"default": "mock/scenario"}}, "providers": {{
                "mock": {{"base_url": "{url}", "api_key_env": "MOCK_API_KEY"}},
                "kept": {{"base_url": "{url}"}}
            }}}}"#,
            url = mock.base_url()
        ),
    )
    .expect("a user config");
}

/// `/plugin` judges a change against the workspace of the session it was typed
/// in: what another project's config needs does not hold this one back.
#[test]
fn a_plugin_toggle_is_checked_against_the_sessions_own_workspace() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let home = scratch.path();
    let mock = Mock::start(vec![Reply {
        assert: Assert::default(),
        text: Some("done".to_owned()),
        tool_calls: Vec::new(),
        status: None,
        retry_after_s: None,
        delay_ms: 0,
    }]);
    two_providers(home, &mock);
    let (needy, plain) = (home.join("needy"), home.join("plain"));
    std::fs::create_dir_all(&needy).expect("a project");
    std::fs::create_dir_all(&plain).expect("another project");
    // Only this project summarizes on the provider whose key is stored.
    std::fs::write(
        needy.join(".servo.json"),
        r#"{"model": {"summarizer": "kept/x"}}"#,
    )
    .expect("a project config");
    headless(
        home,
        home,
        &mock,
        &["secret", "set", "provider/kept"],
        "sk-kept-e2e\n",
    );
    headless(&plain, home, &mock, &["run", "--no-stream", "hello"], "");
    let id = only_session(home);
    headless(&needy, home, &mock, &["trust", "grant"], "");

    let mut surface = configured_surface(&needy, home, &mock);
    surface.wait_for(SETTLED);
    surface.type_at("/plugin disable secrets\r");
    surface.wait_for("reads its key from");
    surface.wait_for(SETTLED);

    surface.type_at(&format!("/resume {id}\r"));
    surface.wait_for("done");
    surface.wait_for(SETTLED);
    surface.type_at("/plugin disable secrets\r");
    surface.wait_for("— disabled");
    surface.wait_for(SETTLED);
    surface.type_at("/quit\r");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// Editing the config moves nothing until `/reload`, so `/plugin` goes on
/// refusing what the running session still uses, and allows it afterwards.
#[test]
fn a_provider_the_session_runs_on_is_held_until_a_reload_moves_off_it() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let home = scratch.path();
    let mock = Mock::start(Vec::new());
    let config = home.join(".servo/config.json");
    std::fs::create_dir_all(config.parent().expect("a parent")).expect("a servo home");
    let served_by = |api: &str| {
        std::fs::write(
            &config,
            format!(r#"{{"providers": {{"mock": {{"api": "{api}"}}}}}}"#),
        )
        .expect("a user config");
    };

    served_by("fixture_api");
    let mut surface = Surface::start_fixture(home, &mock);
    surface.wait_for(SETTLED);
    served_by("chat_completions");
    surface.type_at("/plugin disable hello\r");
    surface.wait_for("provides the provider api `fixture_api`");
    surface.wait_for(SETTLED);

    surface.type_at("/reload\r");
    surface.wait_for("Reloaded");
    surface.wait_for(SETTLED);
    surface.type_at("/plugin disable hello\r");
    surface.wait_for("— disabled");
    surface.wait_for(SETTLED);
    surface.type_at("/quit\r");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// The same for where the key came from: the session read it from the store, so
/// the store stays until a reload reads it from somewhere else.
#[test]
fn a_secret_store_the_session_read_its_key_from_is_held_until_a_reload() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let home = scratch.path();
    let mock = Mock::start(Vec::new());
    two_providers(home, &mock);
    let config = home.join(".servo/config.json");
    let keyed = |source: &str| {
        std::fs::write(
            &config,
            format!(
                r#"{{"model": {{"default": "mock/scenario"}},
                    "providers": {{"mock": {{"base_url": "{}"{source}}}}}}}"#,
                mock.base_url()
            ),
        )
        .expect("a user config");
    };

    keyed("");
    headless(
        home,
        home,
        &mock,
        &["secret", "set", "provider/mock"],
        "sk-held-e2e\n",
    );
    let mut surface = configured_surface(home, home, &mock);
    surface.wait_for(SETTLED);
    keyed(r#", "api_key_env": "MOCK_API_KEY""#);
    surface.type_at("/plugin disable secrets\r");
    surface.wait_for("reads its key from");
    surface.wait_for(SETTLED);

    surface.type_at("/reload\r");
    surface.wait_for("Reloaded");
    surface.wait_for(SETTLED);
    surface.type_at("/plugin disable secrets\r");
    surface.wait_for("— disabled");
    surface.wait_for(SETTLED);
    surface.type_at("/quit\r");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// A switch puts up the destination session's slash commands, so a plugin turned
/// off or on since the last session was opened is off or on in the next one.
#[test]
fn a_switched_session_offers_the_commands_of_the_plugins_it_loaded() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    let mut surface = Surface::start_fixture(scratch.path(), &mock);
    surface.wait_for(SETTLED);

    surface.type_at("/plugin disable hello\r");
    surface.wait_for("— disabled");
    surface.wait_for(SETTLED);
    surface.type_at("/new\r");
    surface.type_at("/fixture-thing gone\r");
    surface.wait_for("there is no `/fixture-thing`");
    surface.wait_for(SETTLED);

    surface.type_at("/plugin enable hello\r");
    surface.wait_for("— enabled");
    surface.wait_for(SETTLED);
    surface.type_at("/new\r");
    surface.type_at("/fixture-thing back\r");
    surface.wait_for("the fixture slash command ran: back");
    surface.wait_for(SETTLED);

    surface.type_at("/quit\r");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// Naming a different key variable and reloading does not hand the old one to
/// the model: it is still in the process's environment, so the session and the
/// children it spawns afterwards go on withholding it.
#[test]
fn a_reload_to_another_key_variable_keeps_withholding_the_old_one() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let home = scratch.path();
    let probe = r#"echo "old=${OLD_KEY-withheld} new=${NEW_KEY-withheld}""#;
    let call = |command: &str| {
        vec![common::scenario::ToolCall {
            name: "bash".to_owned(),
            arguments: serde_json::json!({"command": command, "description": "Probe"}),
        }]
    };
    let reply = |result: Option<&str>, text: &str, tool_calls| Reply {
        assert: Assert {
            last_tool_result: result.map(str::to_owned),
            ..Assert::default()
        },
        text: Some(text.to_owned()),
        tool_calls,
        status: None,
        retry_after_s: None,
        delay_ms: 0,
    };
    let withheld = Some("old=withheld new=withheld");
    let mock = Mock::start(vec![
        reply(None, "", call(probe)),
        reply(withheld, "", call("delegate look")),
        reply(None, "", call(probe)),
        reply(withheld, "the child looked", Vec::new()),
        reply(None, "the parent answered", Vec::new()),
    ]);
    let config = home.join(".servo/config.json");
    std::fs::create_dir_all(config.parent().expect("a parent")).expect("a servo home");
    let keyed_by = |variable: &str| {
        std::fs::write(
            &config,
            format!(r#"{{"providers": {{"mock": {{"api_key_env": "{variable}"}}}}}}"#),
        )
        .expect("a user config");
    };

    keyed_by("OLD_KEY");
    let mut surface = Surface::start_env("servo-fixture", home, home, &[], &mock, |command| {
        command.env_remove("SERVO_API_KEY_ENV");
        command.env("OLD_KEY", "sk-old-e2e");
        command.env("NEW_KEY", "sk-new-e2e");
    });
    surface.wait_for(SETTLED);
    keyed_by("NEW_KEY");
    surface.type_at("/reload\r");
    surface.wait_for("Reloaded");
    surface.wait_for(SETTLED);
    surface.type_at("look around\r");
    surface.wait_for("the parent answered");
    surface.wait_for(SETTLED);
    surface.type_at("/quit\r");
    assert_eq!(surface.wait_for_exit(), 0);
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
}

/// The whole approval journey under the real sandbox: the box appears, each of
/// its three answers does what it says, `/permissions` reports the grants, and a
/// resume does not ask again.
#[cfg(target_os = "macos")]
#[test]
fn a_refused_command_is_answered_at_the_surface() {
    // Outside the workspace and the temporary directories, so refused, and named
    // for this run so that nothing else's file is ever touched.
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("the clock")
        .as_nanos();
    let target = &format!(
        "/Users/Shared/servo-e2e-surface-{}-{nanos}",
        std::process::id()
    );
    struct Cleanup<'a>(&'a str);
    impl Drop for Cleanup<'_> {
        fn drop(&mut self) {
            std::fs::remove_file(self.0).ok();
        }
    }
    let _cleanup = Cleanup(target);
    let asks = || Reply {
        assert: Assert::default(),
        text: None,
        tool_calls: vec![common::scenario::ToolCall {
            name: "bash".to_owned(),
            arguments: serde_json::json!({
                "command": format!("echo ok > {target}"),
                "description": "Write outside the workspace",
            }),
        }],
        status: None,
        retry_after_s: None,
        delay_ms: 0,
    };
    let says = |text: &str, result: &str| Reply {
        assert: Assert {
            last_tool_result: Some(result.to_owned()),
            ..Assert::default()
        },
        text: Some(text.to_owned()),
        tool_calls: Vec::new(),
        status: None,
        retry_after_s: None,
        delay_ms: 0,
    };
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![
        asks(),
        says("first done", "(?s)^exit=0.*second time with write access"),
        asks(),
        says("second done", "(?s)^exit=1.*Not rerun: refused by the user"),
        asks(),
        says("third done", "(?s)^exit=0.*second time with no sandbox"),
    ]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_for(SETTLED);

    surface.type_at("narrow\r");
    surface.wait_for("Run once without the sandbox");
    surface.wait_for("› Deny");
    surface.wait_for("Allow once: write /Users/Shared");
    // The box names the command it would run again.
    surface.wait_for("Command: echo ok >");
    // The box ignores `Enter` until it has stood long enough to be read.
    std::thread::sleep(Duration::from_millis(600));
    surface.type_at("\u{1b}[B\r");
    surface.wait_for("first done");
    assert_eq!(std::fs::read_to_string(target).expect("written"), "ok\n");
    std::fs::remove_file(target).expect("removed");
    surface.wait_for(SETTLED);

    surface.type_at("refuse\r");
    surface.wait_for("Run once without the sandbox");
    surface.type_at("\u{1b}");
    surface.wait_for("second done");
    assert!(!Path::new(target).exists(), "a denied command does not run");
    surface.wait_for(SETTLED);

    surface.type_at("unsandboxed\r");
    surface.wait_for("Run once without the sandbox");
    std::thread::sleep(Duration::from_millis(600));
    surface.type_at("\u{1b}[B\u{1b}[B\r");
    surface.wait_for("third done");
    assert!(Path::new(target).exists());
    std::fs::remove_file(target).expect("removed");
    surface.wait_for(SETTLED);

    surface.type_at("/permissions\r");
    surface.wait_for("Granted by you, one run");
    surface.wait_for("no sandbox");
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    surface.type_at("\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);

    let mut resumed = Surface::start_with(
        "servo",
        scratch.path(),
        scratch.path(),
        &["session", "resume"],
        &mock,
    );
    resumed.wait_for("third done");
    resumed.wait_for(SETTLED);
    assert!(
        !resumed
            .screen
            .text()
            .contains("Run once without the sandbox"),
        "an answered request is not asked again:\n{}",
        resumed.screen.text()
    );
    resumed.type_at("\u{3}");
    assert_eq!(resumed.wait_for_exit(), 0);
}
