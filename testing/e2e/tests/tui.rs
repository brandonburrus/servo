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

use common::mock::Mock;
use common::scenario::{Assert, Reply};
use common::screen::Screen;
use portable_pty::{CommandBuilder, PtySize, native_pty_system};

/// How long the surface has to reach a state before the test calls it stuck.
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
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: 24,
                cols: 80,
                pixel_width: 0,
                pixel_height: 0,
            })
            .expect("a pty");

        let mut command = CommandBuilder::new(binary());
        command.cwd(home);
        command.env_clear();
        command.env("PATH", std::env::var_os("PATH").unwrap_or_default());
        command.env("HOME", home);
        command.env("TERM", "xterm-256color");
        command.env("SERVO_MODEL", "mock/scenario");
        command.env("SERVO_BASE_URL", mock.base_url());
        command.env("SERVO_API_KEY_ENV", "MOCK_API_KEY");
        command.env("MOCK_API_KEY", "scenario-key");

        let child = pair
            .slave
            .spawn_command(command)
            .expect("the binary starts under a pty");
        let mut reader = pair.master.try_clone_reader().expect("a reader");
        let keys = pair.master.take_writer().expect("a writer");

        let (send, seen) = mpsc::channel();
        std::thread::spawn(move || {
            let mut buffer = [0u8; 4096];
            while let Ok(read) = reader.read(&mut buffer) {
                if read == 0
                    || send
                        .send(String::from_utf8_lossy(&buffer[..read]).into_owned())
                        .is_err()
                {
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

/// The binary under test, found the way the scenario harness finds it.
fn binary() -> std::path::PathBuf {
    if let Some(path) = std::env::var_os("SERVO_BIN") {
        return std::path::PathBuf::from(path);
    }
    let target = std::env::var_os("CARGO_TARGET_DIR").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"),
        std::path::PathBuf::from,
    );
    let binary = target.join("debug").join("servo");
    assert!(
        binary.exists(),
        "{} does not exist; build it first (`cargo build -p servo-cli`, or run the suite with `task test:e2e`)",
        binary.display()
    );
    binary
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
    surface.wait_for("ready");
    surface.type_at("say hello\r");
    surface.wait_for("Hello from the scripted model.");
    surface.wait_for("ready");
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());

    surface.type_at("\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
    surface.wait_for("resume with: servo session resume ");
}

#[test]
fn ctrl_c_stops_a_turn_that_is_still_running() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![slow_reply()]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_for("ready");

    surface.type_at("ask something slow\r");
    surface.wait_for("waiting for the model");

    let asked = Instant::now();
    surface.type_at("\u{3}");
    surface.wait_for("ready");
    assert!(
        asked.elapsed() < Duration::from_secs(2),
        "the turn took {:?} to stop",
        asked.elapsed()
    );

    surface.type_at("\u{3}");
    assert_eq!(surface.wait_for_exit(), 3, "an interrupted session exits 3");
}
