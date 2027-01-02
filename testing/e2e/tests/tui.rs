//! The terminal surface under a real terminal.
//!
//! Everything under `plugins/tui` is testable without a TTY except the part that
//! makes it a surface: raw mode, the alternate screen, and keystrokes arriving as
//! `crossterm` events. That is what these tests cover, by putting the real binary
//! behind a pty and typing at it.

#![cfg(unix)]

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use servo_agent_core::host::HostFiles;
use servo_agent_e2e::common::agents::{self, Workspace, asks, never, runs, to, told};
use servo_agent_e2e::common::harness::{self, WHO, process_of};
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::scenario::{Assert, Reply};
use servo_agent_e2e::common::screen::Screen;

#[path = "tui/attachments.rs"]
mod attachments;
#[path = "tui/auto.rs"]
mod auto;
#[path = "tui/auto_merge.rs"]
mod auto_merge;
#[path = "tui/backup.rs"]
mod backup;
#[path = "tui/browse.rs"]
mod browse;
#[path = "tui/composing.rs"]
mod composing;
#[path = "tui/cost.rs"]
mod cost;
#[path = "tui/diff.rs"]
mod diff;
#[path = "tui/forks.rs"]
mod forks;
#[path = "tui/goals.rs"]
mod goals;
#[path = "tui/handoff.rs"]
mod handoff;
#[path = "tui/mcp.rs"]
mod mcp;
#[path = "tui/mentions.rs"]
mod mentions;
#[path = "tui/packages.rs"]
mod packages;
#[path = "tui/pages.rs"]
mod pages;
#[path = "tui/permissions.rs"]
mod permissions;
#[path = "tui/plans.rs"]
mod plans;
#[path = "tui/providers.rs"]
mod providers;
#[path = "tui/references.rs"]
mod references;
#[path = "tui/search.rs"]
mod search;
#[path = "tui/teaching.rs"]
mod teaching;
#[path = "tui/usage.rs"]
mod usage;
#[cfg(target_os = "linux")]
#[path = "tui/voice.rs"]
mod voice;

/// The corner of the status row that is there as soon as the surface has drawn, and
/// stays there: what a test waits for when it means "the surface is up". The session may
/// not be, which [`Surface::wait_until_ready`] is for.
const SETTLED: &str = "Enter Newline";

/// How long the surface has to reach a state before the test calls it stuck.
const PATIENCE: Duration = Duration::from_secs(20);

/// How long after something came on screen the next key is typed.
///
/// A box takes no key that was typed before it was on screen, and the surface knows that
/// it is only once it has drawn the frame and found no key left to read. A test sees the
/// frame before that, and types faster than anyone can.
const REACTION: Duration = Duration::from_millis(30);

/// What a terminal says to the query the surface makes once its first frame is up.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Terminal {
    /// It has no enhanced keys, and says what it is, which every terminal does.
    Plain,
    /// It speaks the kitty keyboard protocol.
    Kitty,
    /// What [`Terminal::Plain`] says, only this long after it is asked.
    Late(Duration),
    /// Nothing, so the surface gives up on it after two seconds.
    Silent,
}

/// A running interactive surface, and everything it has printed.
struct Surface {
    child: Box<dyn portable_pty::Child + Send + Sync>,
    master: Box<dyn portable_pty::MasterPty + Send>,
    /// Shared with the reader, which answers the terminal queries a surface makes.
    keys: Arc<Mutex<Box<dyn Write + Send>>>,
    seen: mpsc::Receiver<String>,
    screen: Screen,
    /// Everything the surface wrote, unread: the screen keeps what a person sees,
    /// and a sequence that draws nothing, such as a clipboard request, is only here.
    raw: String,
    /// When it wrote last, as far as the test has read.
    wrote: Instant,
    /// The processes of its sessions, which end with it at the latest.
    hosts: harness::Hosts,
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

    /// [`Surface::start`], in a terminal that speaks the kitty keyboard protocol:
    /// it answers the surface's query for enhanced keys, so the surface asks it to
    /// report every key, and a test can then send the escape codes such a terminal
    /// sends for a modifier going down and up.
    fn start_kitty(home: &Path, mock: &Mock) -> Self {
        Self::launch("servo", home, home, &[], mock, |_| {}, Terminal::Kitty)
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
        Self::launch(binary, cwd, home, args, mock, env, Terminal::Plain)
    }

    /// Start `binary` under a pty, in a terminal that answers as `terminal` does.
    // `start_env`'s arguments and the one more that says which terminal this is; a
    // struct would only rename them at two call sites.
    #[allow(clippy::too_many_arguments)]
    fn launch(
        binary: &str,
        cwd: &Path,
        home: &Path,
        args: &[&str],
        mock: &Mock,
        env: impl FnOnce(&mut CommandBuilder),
        terminal: Terminal,
    ) -> Self {
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: 24,
                cols: 80,
                pixel_width: 0,
                pixel_height: 0,
            })
            .expect("a pty");

        let (program, (name, value)) = harness::in_a_terminal(binary);
        let mut command = CommandBuilder::new(program);
        command.cwd(cwd);
        command.env_clear();
        let path = harness::path();
        let path = std::iter::once(harness::notifiers()).chain(std::env::split_paths(&path));
        command.env("PATH", std::env::join_paths(path).expect("a path"));
        command.env("HOME", home);
        command.env("TERM", "xterm-256color");
        command.env("SERVO_MODEL", "mock/scenario");
        command.env("SERVO_BASE_URL", mock.base_url());
        command.env("SERVO_API_KEY_ENV", "MOCK_API_KEY");
        command.env("MOCK_API_KEY", "scenario-key");
        // No test reaches models.dev: a model the config gives no window is unknown.
        command.env("SERVO_MODELS_DEV_URL", "");
        command.env(name, value);
        env(&mut command);
        let hosts = harness::Hosts::of(|name| command.get_env(name).map(ToOwned::to_owned));
        for arg in args {
            command.arg(*arg);
        }

        let child = pair
            .slave
            .spawn_command(command)
            .expect("the binary starts under a pty");
        let mut reader = pair.master.try_clone_reader().expect("a reader");
        let keys = Arc::new(Mutex::new(pair.master.take_writer().expect("a writer")));

        let (send, seen) = mpsc::channel();
        let answering = Arc::clone(&keys);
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
                // The query is `CSI ? u` followed by a device-attributes request: a
                // terminal that speaks the protocol answers the first with its flags,
                // and every terminal answers the second.
                let answer: &[u8] = match terminal {
                    Terminal::Plain | Terminal::Late(_) => b"\x1b[?62c",
                    Terminal::Kitty => b"\x1b[?0u\x1b[?62c",
                    Terminal::Silent => b"",
                };
                if text.contains("\u{1b}[?u") {
                    let answering = Arc::clone(&answering);
                    let reply = move || {
                        let mut keys = answering.lock().expect("the key writer");
                        let _ = keys.write_all(answer);
                        let _ = keys.flush();
                    };
                    match terminal {
                        // Beside the reader, which goes on showing what is drawn.
                        Terminal::Late(after) => {
                            std::thread::spawn(move || {
                                std::thread::sleep(after);
                                reply();
                            });
                        }
                        _ => reply(),
                    }
                }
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
            raw: String::new(),
            wrote: Instant::now(),
            hosts,
        }
    }

    /// Read until the surface has written `escape`, or fail saying what it wrote
    /// last. The place a colour is asserted, since the screen has only characters.
    fn wait_for_paint(&mut self, escape: &str) {
        let deadline = Instant::now() + PATIENCE;
        while !self.raw.contains(escape) {
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(
                !left.is_zero(),
                "the surface never wrote `{escape}`; it showed:\n{}",
                self.screen.text()
            );
            match self.seen.recv_timeout(left.min(Duration::from_millis(200))) {
                Ok(chunk) => self.take(&chunk),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    panic!("the surface exited before writing `{escape}`")
                }
            }
        }
    }

    /// Take in what the surface wrote.
    fn take(&mut self, chunk: &str) {
        self.raw.push_str(chunk);
        self.screen.feed(chunk);
        self.wrote = Instant::now();
    }

    /// Type at the surface, the way a keyboard does.
    fn type_at(&mut self, text: &str) {
        std::thread::sleep(REACTION.saturating_sub(self.wrote.elapsed()));
        let mut keys = self.keys.lock().expect("the key writer");
        keys.write_all(text.as_bytes())
            .expect("the pty takes the keys");
        keys.flush().expect("the pty flushes");
    }

    /// Keep reading what the surface writes for `window`, so the screen holds
    /// the frame it drew after a key.
    fn settle(&mut self, window: Duration) {
        let until = Instant::now() + window;
        loop {
            while let Ok(chunk) = self.seen.try_recv() {
                self.take(&chunk);
            }
            if Instant::now() >= until {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Page back down to the newest row and follow it again.
    fn follow_newest(&mut self) {
        self.type_at(&"\x1b[6~".repeat(8));
        self.settle(Duration::from_millis(200));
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
                Ok(chunk) => self.take(&chunk),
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

    /// Read until the selected row starts with `wanted`.
    fn wait_for_selected(&mut self, wanted: &str) {
        let deadline = Instant::now() + PATIENCE;
        while !self.screen.selects(wanted) {
            assert!(
                Instant::now() < deadline,
                "the surface never selected `{wanted}`; it showed:\n{}",
                self.screen.text()
            );
            self.settle(Duration::from_millis(20));
        }
    }

    /// Read until there is a session a prompt goes to at once.
    fn wait_until_ready(&mut self) {
        let deadline = Instant::now() + PATIENCE;
        while !self.screen.is_ready() {
            assert!(
                Instant::now() < deadline,
                "the surface never named its model; it showed:\n{}",
                self.screen.text()
            );
            self.settle(Duration::from_millis(10));
        }
    }

    /// Read until no turn is running. A reply on screen is not the end of its
    /// turn: the finish is written to the log after it, and until then ctrl-c
    /// stops the turn instead of leaving. The surface has no word for idle, so
    /// this is the absence of the key it names only while a turn runs.
    fn wait_until_idle(&mut self) {
        self.wait_until_gone(&alternate_key());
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
                Ok(chunk) => self.take(&chunk),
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

    /// Press `key` until `wanted` is on screen.
    ///
    /// For the first key at a page that a command opened by itself. It goes to the line
    /// under the page when it is read before the surface found that no key is left from
    /// before, which takes a busy machine longer than [`REACTION`]. One that went there
    /// stays there as a draft.
    fn press_until(&mut self, key: &str, wanted: &str) {
        let deadline = Instant::now() + PATIENCE;
        while !self.screen.text().contains(wanted) {
            assert!(
                Instant::now() < deadline,
                "the surface never showed `{wanted}` after {key:?}; it showed:\n{}",
                self.screen.text()
            );
            self.type_at(key);
            let pressed = Instant::now();
            while pressed.elapsed() < Duration::from_secs(1) && !self.screen.text().contains(wanted)
            {
                self.settle(Duration::from_millis(20));
            }
        }
    }

    /// Press `key` until `unwanted` leaves the screen.
    ///
    /// The approval box ignores `Enter` until it has been open for a moment, so
    /// a test that pressed it once had to sleep first. Repeating it while the box
    /// stays up waits for the same state without betting on a fixed delay.
    ///
    /// The presses are spaced by time and not by what is drawn: the surface draws for
    /// every key, so one press for each chunk can be typed faster than it is read, and
    /// a box takes no key until there is none left to read.
    fn press_until_gone(&mut self, key: &str, unwanted: &str) {
        let deadline = Instant::now() + PATIENCE;
        while self.screen.text().contains(unwanted) {
            assert!(
                Instant::now() < deadline,
                "the surface never dropped `{unwanted}` after {key:?}; it showed:\n{}",
                self.screen.text()
            );
            self.type_at(key);
            let pressed = Instant::now();
            while pressed.elapsed() < Duration::from_millis(100)
                && self.screen.text().contains(unwanted)
            {
                match self.seen.recv_timeout(Duration::from_millis(20)) {
                    Ok(chunk) => self.take(&chunk),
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
    }

    /// Take the row a list has marked, which comes to `wanted`.
    ///
    /// A list takes no `Enter` until it has stood for half a second, like the
    /// approval box. A press that came early did nothing, and the next is far enough behind it
    /// not to answer what the first one brought up.
    fn take_the_row(&mut self, wanted: &str) {
        let deadline = Instant::now() + PATIENCE;
        while !self.screen.text().contains(wanted) {
            assert!(
                Instant::now() < deadline,
                "taking a row never came to `{wanted}`; it showed:\n{}",
                self.screen.text()
            );
            std::thread::sleep(Duration::from_millis(600));
            self.type_at("\r");
            let pressed = Instant::now();
            while pressed.elapsed() < Duration::from_secs(2) && !self.screen.text().contains(wanted)
            {
                match self.seen.recv_timeout(Duration::from_millis(20)) {
                    Ok(chunk) => self.take(&chunk),
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        panic!("the surface exited before `{wanted}`")
                    }
                }
            }
        }
    }

    /// Press `key` until `choice` is the one marked in the question that is up.
    ///
    /// A question ignores an arrow until the surface has it on screen with nothing left
    /// to read, and the one about trust for a moment after that, so the key is pressed
    /// again until the choice is marked. Each press is given longer than that moment to
    /// have worked, or the next would move the mark on.
    fn mark(&mut self, key: &str, choice: &str) {
        let deadline = Instant::now() + PATIENCE;
        while !self.screen.selects(choice) {
            assert!(
                Instant::now() < deadline,
                "the surface never marked `{choice}`; it showed:\n{}",
                self.screen.text()
            );
            self.type_at(key);
            let pressed = Instant::now();
            while pressed.elapsed() < Duration::from_millis(700) && !self.screen.selects(choice) {
                self.settle(Duration::from_millis(20));
            }
        }
    }

    /// Wait until the row that starts with `row` is the marked one.
    fn wait_for_mark(&mut self, row: &str) {
        let deadline = Instant::now() + PATIENCE;
        while !self.screen.selects(row) {
            assert!(
                Instant::now() < deadline,
                "`{row}` was never marked; the surface showed:\n{}",
                self.screen.text()
            );
            self.settle(Duration::from_millis(20));
        }
    }

    /// Mark `Trust`, the first choice of the question asked before a session.
    fn mark_trust(&mut self) {
        self.mark("\u{1b}[B", "Trust");
    }

    /// Say that the project is trusted, at the question asked before a session.
    fn trust_the_project(&mut self) {
        self.wait_for("Trust this project");
        self.mark_trust();
        self.type_at("\r");
    }

    /// Take `Stop` in the question before leaving, and say what the surface exited with.
    ///
    /// It ignores an `Enter` that comes soon after the question or another `Enter`, so
    /// each press here is given longer than that to have worked before the next.
    fn stop_and_leave(&mut self) -> i32 {
        self.mark("\u{1b}[B", "Stop");
        let deadline = Instant::now() + PATIENCE;
        while self.child.try_wait().expect("the child's status").is_none() {
            assert!(
                Instant::now() < deadline,
                "the surface did not leave; it showed:\n{}",
                self.screen.text()
            );
            self.type_at("\r");
            let pressed = Instant::now();
            while pressed.elapsed() < Duration::from_millis(700)
                && self.child.try_wait().expect("the child's status").is_none()
            {
                self.settle(Duration::from_millis(20));
            }
        }
        self.wait_for_exit()
    }

    /// Read until the row that holds `name` says all of `wanted` too, and return it. A
    /// frame can arrive in pieces, so a name on screen is not yet its whole row.
    fn wait_for_row(&mut self, name: &str, wanted: &[&str]) -> String {
        let deadline = Instant::now() + PATIENCE;
        loop {
            let screen = self.screen.text();
            if let Some(row) = screen.lines().find(|row| row.contains(name))
                && wanted.iter().all(|wanted| row.contains(wanted))
            {
                return row.to_owned();
            }
            assert!(
                Instant::now() < deadline,
                "no row of `{name}` ever said {wanted:?}; the surface showed:\n{screen}"
            );
            self.settle(Duration::from_millis(20));
        }
    }

    /// Everything the surface printed, read out after it has exited.
    ///
    /// A pty hands over its last bytes before it closes, so a test that reads once
    /// the process is gone takes what is still in the reader rather than whatever
    /// happened to arrive first.
    fn printed(&mut self) -> String {
        while let Ok(chunk) = self.seen.recv_timeout(Duration::from_millis(200)) {
            self.take(&chunk);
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
        ..Reply::default()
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
        ..Reply::default()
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
    surface.wait_until_ready();
    surface.type_at("\u{3}\u{3}");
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
    surface.wait_until_ready();

    // Both lines in one write, so the quit is behind the send in the same batch
    // and asks about the turn it started. Stopping a running turn is an
    // interruption, which is the status the surface owes.
    surface.type_at("say hello\r/quit\r");
    surface.wait_for("Still running: 1 turn");
    assert_eq!(surface.stop_and_leave(), 3);

    let kept = only_session(scratch.path());
    // Read from the bytes: the test's screen does not put the cursor back where it was
    // before the surface, as a terminal does, so the line has no one place on it.
    surface.printed();
    assert!(
        surface.raw.contains("Resume with: ")
            && surface
                .raw
                .contains(&format!("servo session resume {kept}")),
        "the run kept session {kept} and never said so; it wrote:\n{}",
        surface.raw
    );
}

/// A rate limit is waited out with a countdown and the endpoint's reason on the
/// activity row, and leaves nothing behind when the next attempt answers. A limit
/// that no attempt can outlast is one error, at once, and not a warning as well.
#[test]
fn a_rate_limit_counts_down_and_a_spent_limit_is_one_error() {
    let limited = |retry_after_s: u64, message: &str| Reply {
        status: Some(429),
        retry_after_s: Some(retry_after_s),
        error_body: Some(serde_json::json!({"error": {"message": message}})),
        ..Reply::default()
    };
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![
        limited(3, "slow down"),
        Reply {
            text: Some("the second attempt answered".to_owned()),
            ..Reply::default()
        },
        limited(1_463_171, "monthly limit reached"),
        Reply {
            text: Some("the limit was raised".to_owned()),
            ..Reply::default()
        },
    ]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_for(SETTLED);

    surface.type_at("first\r");
    surface.wait_for_row("Retrying in ", &["s, attempt 2 of 6: slow down"]);
    surface.wait_for("the second attempt answered");
    surface.wait_until_idle();
    let screen = surface.screen.text();
    assert!(!screen.contains("Retrying"), "{screen}");
    assert!(!screen.contains("Error:"), "{screen}");

    surface.type_at("second\r");
    surface.wait_for("a wait of 16d 22h.");
    surface.wait_until_idle();
    // The answer to one more line is drawn after all the failed turn had to say.
    surface.type_at("third\r");
    surface.wait_for("the limit was raised");
    let screen = surface.screen.text();
    assert_eq!(
        screen.matches("monthly limit reached").count(),
        1,
        "{screen}"
    );
    assert_eq!(screen.matches("Error:").count(), 1, "{screen}");
    assert!(!screen.contains("Warning:"), "{screen}");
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
        ..Reply::default()
    }]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();
    surface.type_at("say hello\r");
    surface.wait_for("Hello from the scripted model.");
    surface.wait_until_idle();
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());

    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
    surface.wait_for("Resume with: servo session resume ");
}

#[test]
fn ctrl_c_stops_a_turn_that_is_still_running() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![slow_reply()]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();

    surface.type_at("ask something slow\r");
    // The turn is drawn as a sent turn while the reply is still being written,
    // which is what says it is in flight: the surface has no idle word for it.
    surface.wait_for("\u{25c6}  ask something slow");
    // The alternate-submit key is the status row's word for a turn still running (the
    // harness terminal cannot tell Ctrl+Enter from Enter, so it names Alt+Enter). Waiting on
    // a key hint that is up either way — `Ctrl+O Browse` is — returns before the
    // turn has even started, which measures typing a key and not stopping one.
    surface.wait_for(&alternate_key());

    surface.type_at("\u{3}");
    surface.wait_until_gone(&alternate_key());

    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 3, "an interrupted session exits 3");
}

/// A session with a job going asks before it ends it: a cancelled question leaves
/// both alone, `/quit` and an idle Ctrl-C ask alike, and stopping ends the job too.
#[test]
fn quitting_with_a_job_running_asks_before_it_ends_it() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![
        running_for(
            "job start --name sleeper -- sh -c 'echo $$ > job.pid; exec sleep 300'",
            "Start a job",
        ),
        saying("the job is up"),
    ]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();
    surface.type_at("start it\r");
    surface.wait_for("the job is up");
    surface.wait_until_idle();
    surface.wait_for("Background Jobs: 1");
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());

    surface.type_at("/quit\r");
    surface.wait_for("Still running: 1 job");
    surface.wait_for("end everything and quit");
    surface.type_at("\u{1b}");
    surface.wait_until_gone("Still running");
    surface.wait_for("Background Jobs: 1");

    surface.type_at("\u{3}\u{3}");
    surface.wait_for("Still running: 1 job");
    // The second row is the one that stays.
    surface.mark("j", "Cancel");
    surface.type_at("\r");
    surface.wait_until_gone("Still running");

    let alive = || process_of(&scratch.path().join("job.pid")).is_some();
    assert!(alive(), "a cancelled question stopped nothing");
    surface.type_at("\u{3}\u{3}");
    surface.wait_for("Still running: 1 job");
    assert_eq!(surface.stop_and_leave(), 0);
    assert!(!alive(), "the job went with the session");
}

/// Nobody is there to answer a question a signal would raise.
#[test]
fn a_termination_signal_with_a_job_running_does_not_ask() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![
        running_for("job start --name sleeper -- sleep 300", "Start a job"),
        saying("the job is up"),
    ]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();
    surface.type_at("start it\r");
    surface.wait_for("Background Jobs: 1");
    surface.wait_until_idle();

    signal(&surface, "-TERM");
    assert_eq!(surface.wait_for_exit(), 0, "the session goes on");
    surface.printed();
    assert!(!surface.raw.contains("Still running"), "it left unasked");
}

/// `/agents` opens over a session that has started none, says so, and closes.
#[test]
fn the_agents_screen_opens_over_a_session_without_agents() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();
    surface.type_at("/agents\r");
    surface.wait_for("No agents yet.");
    surface.type_at("\u{1b}");
    surface.wait_for(SETTLED);
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
    assert_eq!(mock.received(), 0, "looking spends no turn");
}

/// The surface over a workspace's project.
fn over(workspace: &Workspace, args: &[&str], mock: &Mock) -> Surface {
    let (project, home) = (&workspace.project, &workspace.home);
    Surface::start_env("servo", project, home, args, mock, |command| {
        command.env("SERVO_HOME", home);
        command.env("GIT_CONFIG_GLOBAL", "/dev/null");
    })
}

/// A command that says which process it is in `<name>.pid` and then never ends.
fn stays(name: &str) -> Reply {
    runs(&format!("echo {WHO} > {name}.pid; exec sleep 300"))
}

/// Wait until `ready`, which is something no screen shows.
fn wait_until(surface: &Surface, what: &str, ready: impl Fn() -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !ready() {
        assert!(
            Instant::now() < deadline,
            "{what} never happened; the surface showed:\n{}",
            surface.screen.text()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Whether the process that wrote `<name>.pid` in the project is there. One that has
/// not written it yet is not.
fn alive(workspace: &Workspace, name: &str) -> bool {
    process_of(&workspace.project.join(format!("{name}.pid"))).is_some()
}

/// `/agents start` takes the options of `agent start` and needs no model to do it. The
/// answer is a turn of the conversation, and the model is told who asked for it.
#[test]
fn an_agent_the_owner_starts_from_the_prompt_answers_in_the_conversation() {
    let workspace = Workspace::new();
    let mock = Mock::start(vec![
        to("count the files", says("there are three")),
        says("so it is three files"),
    ]);
    let mut surface = over(&workspace, &[], &mock);
    surface.wait_until_ready();
    surface.type_at("/agents start --name counter --model mock/other count the files\r");
    surface.wait_for("Started agent 1 (counter)");
    surface.wait_for("so it is three files");
    surface.wait_until_idle();
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());

    let requests = mock.requests();
    assert_eq!(requests.len(), 2, "the agent's, and the turn its answer is");
    assert_eq!(requests[0]["model"], "other");
    assert_eq!(told(&requests[0], "user"), ["count the files"]);
    let facts = told(&requests[1], "developer").join("\n");
    assert!(facts.contains("- started agent 1 (counter)"), "{facts}");
    assert!(facts.contains("agent 1 (counter) finished"), "{facts}");
    let answers = told(&requests[1], "user").join("\n");
    assert!(answers.contains("count the files"), "{answers}");
    assert!(answers.contains("there are three"), "{answers}");

    surface.type_at("/quit\r");
    assert_eq!(surface.wait_for_exit(), 0, "nothing is left to ask about");
    surface.printed();
    assert!(!surface.raw.contains("Still running"), "it left unasked");
}

/// The count beside the prompt is of jobs and agents apart, stays while the session is
/// idle, and follows each as it ends.
#[test]
fn agents_at_work_are_counted_beside_the_prompt_as_jobs_are() {
    let workspace = Workspace::new();
    let mock = Mock::start(vec![
        to(
            "read the parser",
            runs("until test -e go; do sleep 0.05; done"),
        ),
        to("read the parser", says("it is fine")),
        runs(
            "job start --name sleeper -- sh -c 'until test -e end; do sleep 0.05; done'; \
             agent start --name reader 'read the parser'",
        ),
        says("both are up"),
        says("noted"),
    ]);
    let mut surface = over(&workspace, &[], &mock);
    surface.wait_until_ready();
    surface.type_at("look into it\r");
    surface.wait_for("both are up");
    surface.wait_until_idle();
    surface.wait_for("Agents: 1 / Background Jobs: 1");

    workspace.write("end", "");
    surface.wait_until_gone("Background Jobs");
    surface.wait_for("Agents: 1");

    workspace.write("go", "");
    surface.wait_for("noted");
    surface.wait_until_gone("Agents: 1");
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
}

/// A reload changes what an agent already at work may read, from its next command.
#[test]
fn a_guarded_file_added_by_a_reload_is_kept_from_an_agent_at_work() {
    if !harness::has_sandbox() {
        return;
    }
    let workspace = Workspace::new();
    workspace.configure(&serde_json::json!({"sandbox": {"mode": harness::SANDBOX}}));
    workspace.write("secrets/key", "owner only\n");
    workspace.write("read.sh", "cat secrets/key\n");
    let mock = Mock::start(vec![
        // Not before the owner has reloaded and spoken again.
        to(
            "do it",
            servo_agent_e2e::common::agents::after(4, runs("sh read.sh")),
        ),
        to("do it", says("that is all")),
        runs("agent start 'do it'"),
        says("it is working"),
        says("carrying on"),
        says("noted"),
    ]);
    let mut surface = over(&workspace, &[], &mock);
    surface.wait_until_ready();
    surface.type_at("lead it\r");
    surface.wait_for("it is working");
    surface.wait_until_idle();

    workspace.configure(&serde_json::json!({
        "sandbox": {"mode": harness::SANDBOX},
        "permissions": {"files": {"secrets/**": {"read": "deny"}}},
    }));
    surface.type_at("/reload\r");
    surface.wait_for("Reloaded config");
    surface.type_at("go on\r");
    servo_agent_e2e::common::agents::wait_until("the agent's command to end", || {
        mock.requests_to("do it").len() == 2
    });

    let told = mock
        .requests_to("do it")
        .pop()
        .expect("a request")
        .to_string();
    // As macOS and Linux say it.
    let said = ["Operation not permitted", "Permission denied"];
    assert!(said.iter().any(|said| told.contains(said)), "{told}");
    assert!(!told.contains("owner only"), "{told}");
}

/// The owner's whole journey over an agent the model started: see it in the list, open
/// it while it works, tell it something, go back, and stop it. The model learns of both
/// at its next request, which neither of them starts.
#[test]
fn the_owner_watches_messages_and_stops_an_agent_the_model_started() {
    let workspace = Workspace::new();
    let mock = Mock::start(vec![
        to(
            "read the parser",
            runs("until test -e go; do sleep 0.05; done; echo went on"),
        ),
        to("read the parser", stays("reader")),
        runs("agent start --name reader 'read the parser'"),
        says("the reader is on it"),
        says("noted"),
    ]);
    let mut surface = over(&workspace, &[], &mock);
    surface.wait_until_ready();
    surface.type_at("look into it\r");
    surface.wait_for("the reader is on it");
    surface.wait_until_idle();

    surface.type_at("/agents\r");
    surface.wait_for("Running");
    surface.wait_for("\u{25c6} reader");
    // This narrow, a row opens on its details first, and the conversation from there.
    surface.type_at("\r");
    surface.wait_for_row("Now", &["work with an agent"]);
    surface.wait_for_row("State", &["Running"]);
    surface.wait_for_row("Cost", &["1 request"]);
    surface.type_at("\r");
    surface.wait_for("Agents \u{203a} reader  running");
    surface.wait_for("read the parser");
    surface.wait_for("Executing");
    surface.type_at("skip the tests\r");
    surface.wait_for("Delivered: reader reads it before its next request");
    workspace.write("go", "");
    wait_until(&surface, "the agent's second command", || {
        alive(&workspace, "reader")
    });
    let second = mock
        .requests_to("read the parser")
        .pop()
        .expect("a request");
    assert_eq!(
        told(&second, "user"),
        ["read the parser", "skip the tests"],
        "the message is on the agent's next request"
    );
    // The conversation is live: what the agent did next is on it without a key.
    surface.wait_for("went on");
    surface.wait_for("\u{25c6}  skip the tests");

    surface.type_at("\u{1b}");
    surface.wait_for_row("Number", &["1"]);
    surface.type_at("x");
    surface.wait_for("Stop reader?");
    surface.wait_for("Keep it running");
    surface.type_at("\u{1b}[B");
    assert!(alive(&workspace, "reader"), "asking stops nothing");
    surface.type_at("\r");
    surface.wait_for("Stopped reader");
    surface.wait_for_row("State", &["Stopped"]);
    assert!(!alive(&workspace, "reader"), "its command went with it");
    surface.type_at("\u{1b}");
    surface.wait_for("\u{2013} reader");
    surface.type_at("\u{1b}");
    surface.wait_for(SETTLED);

    surface.type_at("and now\r");
    surface.wait_for("noted");
    surface.wait_until_idle();
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    let asked = mock.requests_to("look into it");
    assert_eq!(asked.len(), 3, "neither the message nor the stop asked");
    let facts = told(&asked[2], "developer").join("\n");
    assert!(
        facts.contains("- sent a message to agent 1 (reader)"),
        "{facts}"
    );
    assert!(facts.contains("agent 1 (reader) was stopped"), "{facts}");
    let words = told(&asked[2], "user");
    assert!(words.contains(&"and now".to_owned()), "{words:?}");
    assert!(words.contains(&"skip the tests".to_owned()), "{words:?}");
    assert!(
        words
            .iter()
            .any(|text| text.contains("stopped by the user")),
        "{words:?}"
    );

    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// Everything the list and its details say: an agent below an agent, one that waits for a
/// slot, one with a branch of its own, and one that is only asked not to write.
#[test]
fn the_list_shows_nesting_the_queue_a_branch_and_read_only() {
    let workspace = Workspace::repo();
    workspace.configure(&serde_json::json!({
        "agents": { "max_running": 1, "allow_unenforced_read_only": true },
        "sandbox": { "mode": "none" },
    }));
    // The lead has ended its turn and holds no slot, so the digger has the only one.
    let mock = Mock::start(vec![
        to("lead the way", runs("agent start --name digger 'dig here'")),
        to("lead the way", says("the digger is at it")),
        to("dig here", stays("digger")),
    ]);
    let mut surface = over(&workspace, &[], &mock);
    surface.trust_the_project();
    surface.wait_until_ready();
    surface.type_at("/agents start --name lead lead the way\r");
    surface.wait_for("Started agent 1 (lead)");
    wait_until(&surface, "the agent below the agent", || {
        alive(&workspace, "digger")
    });
    surface.type_at("/agents start --name builder --worktree build it\r");
    surface.wait_for("Started agent 2 (builder)");
    surface.type_at("/agents start --name looker --read-only look at it\r");
    surface.wait_for("Started agent 3 (looker)");

    surface.type_at("/agents\r");
    surface.wait_for("\u{25c6} lead");
    surface.wait_for("\u{25c6}   digger");
    surface.wait_for("\u{25c7} builder");
    // The first list can be from before the last start.
    surface.wait_for("\u{25c7} looker");
    // The newest is first, and the arrows go on through the others' details. The cursor stays
    // on the row it was on when that one came in late, so it goes there by Home.
    surface.type_at("\u{1b}[H");
    surface.type_at("\r");
    surface.wait_for("Agents \u{203a} looker");
    surface.wait_for_row("State", &["Waiting to start"]);
    surface.wait_for_row("Can", &["read only, but nothing here enforces that"]);
    surface.type_at("\u{1b}[C");
    surface.wait_for("Agents \u{203a} builder");
    surface.wait_for("agents/builder");
    surface.type_at("\u{1b}[C");
    surface.wait_for("Agents \u{203a} lead");
    surface.wait_for_row("State", &["Running"]);
    let lead = surface.screen.text();
    assert!(
        !lead.contains("enforced") && !lead.contains("agents/"),
        "{lead}"
    );
    surface.type_at("\u{1b}[C");
    surface.wait_for_row("Started", &["by lead"]);

    surface.type_at("\u{1b}");
    surface.wait_for("\u{25c7} builder");
    surface.type_at("\u{1b}");
    surface.wait_for(SETTLED);
    surface.type_at("/quit\r");
    surface.wait_for("Still running: 4 agents");
    assert_eq!(surface.stop_and_leave(), 0);
    assert!(!alive(&workspace, "digger"));
    assert_eq!(mock.received(), 3, "what was queued never started");
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
}

/// `/jobs` shows the commands and no agent, follows a log as it grows, and stops one only
/// for a yes.
#[test]
fn the_owner_reads_a_growing_log_and_stops_the_job() {
    let workspace = Workspace::new();
    let mock = Mock::start(vec![
        to("read the parser", stays("reader")),
        runs(&format!(
            "job start --name server -- sh -c 'echo {WHO} > server.pid; echo listening; \
             until test -e go; do sleep 0.05; done; echo reloaded; exec sleep 300'; \
             agent start --name reader 'read the parser'"
        )),
        says("both are up"),
    ]);
    let mut surface = over(&workspace, &[], &mock);
    surface.wait_until_ready();
    surface.type_at("look into it\r");
    surface.wait_for("both are up");
    surface.wait_until_idle();
    wait_until(&surface, "the job at work", || alive(&workspace, "server"));

    surface.type_at("/jobs\r");
    surface.wait_for("\u{25cf} server");
    assert!(
        !surface.screen.text().contains("reader"),
        "agents are in /agents"
    );
    // This narrow, the log is what opens, and says how the job stands.
    surface.type_at("\r");
    surface.wait_for_row("State", &["Running"]);
    surface.wait_for("listening");
    workspace.write("go", "");
    surface.wait_for("reloaded");

    surface.type_at("x");
    surface.wait_for("Stop server?");
    surface.wait_for("Keep it running");
    surface.type_at("\u{1b}[B");
    assert!(alive(&workspace, "server"), "asking stops nothing");
    surface.type_at("\r");
    surface.wait_for("Stopped server");
    assert!(!alive(&workspace, "server"));
    assert!(alive(&workspace, "reader"), "the agent goes on");
    surface.type_at("\u{3}");
    surface.wait_for(SETTLED);

    surface.type_at("/quit\r");
    surface.wait_for("Still running: 1 agent");
    assert_eq!(surface.stop_and_leave(), 0);
    assert_eq!(mock.received(), 3, "looking spends no turn");
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
}

/// An agent the owner defined is offered in `/agents`, and starts with the task typed there.
#[test]
fn the_owner_starts_a_defined_agent_from_the_list() {
    let workspace = Workspace::new();
    let definitions = workspace.home.join("agents");
    std::fs::create_dir_all(&definitions).expect("a folder for definitions");
    std::fs::write(
        definitions.join("reviewer.md"),
        "---\nname: reviewer\ndescription: Reviews a change.\n---\nRead the diff first.",
    )
    .expect("a definition");
    let mock = Mock::start(vec![to("check the parser", stays("reviewer"))]);
    let mut surface = over(&workspace, &[], &mock);
    surface.wait_until_ready();
    surface.type_at("/agents\r");
    surface.wait_for("+ reviewer");
    surface.type_at("\r");
    surface.wait_for("Reviews a change.");
    surface.type_at("\r");
    surface.wait_for("What should the reviewer do?");
    surface.type_at("check the parser");
    surface.wait_for("\u{203a} check the parser");
    surface.type_at("\r");
    surface.wait_for("Started agent 1 (reviewer)");
    wait_until(&surface, "the reviewer at work", || {
        alive(&workspace, "reviewer")
    });
    surface.type_at("\u{3}");
    surface.wait_for(SETTLED);

    surface.type_at("/quit\r");
    surface.wait_for("Still running: 1 agent");
    assert_eq!(surface.stop_and_leave(), 0);
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
}

/// Interrupting is about the turn, and an agent works by itself.
#[test]
fn interrupting_a_turn_leaves_its_agents_at_work() {
    let workspace = Workspace::new();
    let mock = Mock::start(vec![
        to("work alone", stays("alone")),
        runs("agent start --name alone 'work alone'; sleep 60"),
    ]);
    let mut surface = over(&workspace, &[], &mock);
    surface.wait_until_ready();
    surface.type_at("send one\r");
    wait_until(&surface, "the agent at work", || alive(&workspace, "alone"));

    surface.type_at("\u{3}");
    surface.wait_until_idle();
    surface.type_at("/agents\r");
    surface.wait_for("\u{25c6} alone");
    assert!(alive(&workspace, "alone"));
    surface.type_at("\u{1b}");
    surface.wait_for(SETTLED);

    surface.type_at("/quit\r");
    surface.wait_for("Still running: 1 agent");
    assert_eq!(
        surface.stop_and_leave(),
        3,
        "an interrupted session exits 3"
    );
    assert!(!alive(&workspace, "alone"));
    assert_eq!(mock.received(), 2, "nothing asked the model again");
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
}

/// Leaving with agents at work says how many and stops them only for a yes.
#[test]
fn quitting_with_agents_running_asks_before_it_ends_them() {
    let workspace = Workspace::new();
    let mock = Mock::start(vec![
        to(
            "first task",
            runs("until test -e go; do sleep 0.05; done; echo went on"),
        ),
        to("first task", stays("first")),
        to("second task", stays("second")),
    ]);
    let mut surface = over(&workspace, &[], &mock);
    surface.wait_until_ready();
    surface.type_at("/agents start first task\r");
    surface.wait_for("Started agent 1");
    surface.type_at("/agents start second task\r");
    surface.wait_for("Started agent 2");
    wait_until(&surface, "the second agent at work", || {
        alive(&workspace, "second")
    });

    surface.type_at("/quit\r");
    surface.wait_for("Still running: 2 agents");
    // The second row is the one that stays.
    surface.mark("j", "Cancel");
    surface.type_at("\r");
    surface.wait_until_gone("Still running");
    assert!(
        alive(&workspace, "second"),
        "a cancelled question ends nothing"
    );
    workspace.write("go", "");
    wait_until(&surface, "the first agent going on", || {
        alive(&workspace, "first")
    });

    surface.type_at("/quit\r");
    surface.wait_for("Still running: 2 agents");
    assert_eq!(surface.stop_and_leave(), 0);
    for name in ["first", "second"] {
        assert!(!alive(&workspace, name), "{name} outlived the surface");
    }
    assert_eq!(mock.received(), 3, "no agent asked again");
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
}

/// The Enter that sends `/quit` may still be down when the question comes up, and this
/// terminal reports each repeat of it as a new press. `Stop` is the row it would take.
#[test]
fn holding_enter_on_quit_does_not_end_the_work() {
    let workspace = Workspace::new();
    let mock = Mock::start(vec![to("a long task", stays("agent"))]);
    let mut surface = over(&workspace, &[], &mock);
    surface.wait_until_ready();
    surface.type_at("/agents start a long task\r");
    wait_until(&surface, "the agent at work", || alive(&workspace, "agent"));

    surface.type_at("/quit");
    let held = Instant::now();
    while held.elapsed() < Duration::from_millis(1_200) {
        surface.type_at("\r");
        surface.settle(Duration::from_millis(40));
    }
    surface.wait_for("Still running: 1 agent");
    assert!(alive(&workspace, "agent"));

    assert_eq!(surface.stop_and_leave(), 0, "a press by itself is a yes");
    assert!(!alive(&workspace, "agent"));
}

/// An agent of an earlier run is still there to be read, and is nothing to ask about.
#[test]
fn a_resumed_session_lists_its_ended_agents_and_opens_their_transcripts() {
    let workspace = Workspace::new();
    let mock = Mock::start(vec![
        asks("ask --name reader 'read the parser'"),
        says("the parser is fine"),
        says("all good"),
    ]);
    workspace.succeeds(&mock, &["run", "look into it"]);

    let mut surface = over(&workspace, &["session", "resume"], &mock);
    surface.wait_for("all good");
    surface.type_at("/agents\r");
    surface.wait_for("\u{2713} reader");
    surface.type_at("\r");
    surface.wait_for("Its answer");
    surface.wait_for("the parser is fine");
    surface.type_at("\r");
    surface.wait_for("Agents \u{203a} reader  finished");
    surface.wait_for("\u{25c6}  read the parser");
    surface.wait_for("the parser is fine");
    surface.type_at("\u{1b}");
    surface.wait_for("Its answer");
    surface.type_at("\u{1b}");
    surface.wait_for("\u{2713} reader");
    surface.type_at("\u{1b}");
    surface.wait_for(SETTLED);

    surface.type_at("/quit\r");
    assert_eq!(surface.wait_for_exit(), 0);
    surface.printed();
    assert!(!surface.raw.contains("Still running"), "it left unasked");
    assert_eq!(mock.received(), 3, "looking spends no turn");
}

/// Send an OS termination signal to the surface process, not a key to its pty.
fn signal(surface: &Surface, flag: &str) {
    let pid = surface.child.process_id().expect("the surface's pid");
    let sent = std::process::Command::new("kill")
        .arg(flag)
        .arg(pid.to_string())
        .status()
        .expect("running kill");
    assert!(sent.success(), "kill {flag} {pid} failed");
}

/// A terminal keeps the alternate screen and the raw mode until the surface
/// restores it. `timeout`, CI cancellation, and `docker stop` send SIGTERM;
/// a terminal sends SIGHUP or SIGQUIT. Every one must leave the terminal usable
/// and exit 3 rather than die of the signal.
#[test]
fn termination_signals_restore_the_terminal_and_exit_three() {
    for flag in ["-TERM", "-HUP", "-QUIT"] {
        let scratch = tempfile::TempDir::new().expect("a scratch directory");
        let mock = Mock::start(Vec::new());
        let mut surface = Surface::start(scratch.path(), &mock);
        surface.wait_until_ready();

        signal(&surface, flag);
        assert_eq!(surface.wait_for_exit(), 3, "{flag} exits 3");
        surface.printed();
        assert!(
            surface.raw.contains("\u{1b}[?1049l"),
            "{flag} never left the alternate screen; it wrote:\n{}",
            surface.raw
        );
        assert!(
            surface.raw.contains("\u{1b}[?25h"),
            "{flag} never showed the cursor again; it wrote:\n{}",
            surface.raw
        );
        assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    }
}

/// A project whose trust takes as long to look up as a test wants: the store of what is
/// trusted is a pipe, and whoever reads one waits for the end of what is written to it.
struct Unsettled {
    store: PathBuf,
    /// The pipe, once the surface reads it: opening one waits for the other end.
    opened: mpsc::Receiver<std::io::Result<std::fs::File>>,
}

impl Unsettled {
    /// Make `home`, which is the project too, one of these.
    fn at(home: &Path) -> Self {
        let store = home.join(".servo/trust.json");
        std::fs::create_dir_all(store.parent().expect("a parent")).expect("a servo home");
        std::fs::create_dir_all(home.join(".git")).expect("a git directory");
        let made = std::process::Command::new("mkfifo")
            .arg(&store)
            .status()
            .expect("mkfifo runs");
        assert!(made.success());
        let (send, opened) = mpsc::channel();
        let pipe = store.clone();
        std::thread::spawn(move || send.send(std::fs::OpenOptions::new().write(true).open(pipe)));
        Self { store, opened }
    }

    /// Wait until the surface looks the project up, which it goes on doing for as long as
    /// what this returns is open.
    fn asked(&self) -> std::fs::File {
        self.opened
            .recv_timeout(PATIENCE)
            .expect("the project's trust is looked up")
            .expect("the pipe opens")
    }

    /// Say that nothing is trusted, so the surface has to ask.
    fn settle(&self, pipe: std::fs::File) {
        self.settle_as(pipe, r#"{"version": 2, "trusted": []}"#);
    }

    /// Say that the store holds `trusted`.
    fn settle_as(&self, mut pipe: std::fs::File, trusted: &str) {
        // Put in its place before the read ends: whoever reads the store next finds a file.
        let beside = self.store.with_extension("new");
        std::fs::write(&beside, trusted).expect("a trust store");
        std::fs::rename(&beside, &self.store).expect("the store takes the pipe's place");
        pipe.write_all(trusted.as_bytes()).expect("it is read");
    }

    /// Whether the person was taken to have trusted the project.
    fn granted(&self) -> bool {
        std::fs::read_to_string(&self.store)
            .expect("a trust store")
            .contains("content_sha256")
    }
}

/// What a surface wrote after it left its own screen, without the cursor it turned back
/// on: what the person's shell is left with.
fn left_behind(surface: &mut Surface) -> String {
    surface.printed();
    let (_, after) = surface
        .raw
        .rsplit_once("\u{1b}[?1049l")
        .unwrap_or_else(|| panic!("it never left a screen of its own:\n{}", surface.raw));
    after.replace("\u{1b}[?25h", "")
}

/// Settling the project can take as long as the project is large, and whoever asks the
/// surface to go does not wait for it: here it never ends.
#[test]
fn a_termination_signal_does_not_wait_for_the_project_to_be_settled() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let project = Unsettled::at(scratch.path());
    let mock = Mock::start(Vec::new());
    let mut surface = Surface::start(scratch.path(), &mock);
    let _unanswered = project.asked();

    signal(&surface, "-TERM");

    assert_eq!(surface.wait_for_exit(), 3);
    assert_eq!(left_behind(&mut surface), "", "there is nothing to say");
}

/// The surface is there while the project is looked up, and what is sent to it then waits
/// where it can be seen. It goes once there is a session to take it, and once only.
#[test]
fn a_line_sent_before_the_project_is_settled_waits_and_is_sent_once() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let project = Unsettled::at(scratch.path());
    let mock = Mock::start(vec![saying("first answer"), saying("second answer")]);
    let mut surface = Surface::start(scratch.path(), &mock);
    let pipe = project.asked();
    surface.wait_for(SETTLED);
    assert!(
        !surface.screen.text().contains("mock/scenario"),
        "no model is known yet:\n{}",
        surface.screen.text()
    );
    surface.type_at("the first question\r");
    surface.wait_for("Queued Messages");
    surface.wait_for("the first question");
    surface.wait_for("Checking project trust");
    surface.type_at("a draft");
    surface.wait_for("a draft");
    assert_eq!(mock.received(), 0, "there is no session to send it to");

    project.settle(pipe);
    surface.trust_the_project();
    surface.wait_for("first answer");
    surface.wait_until_gone("Queued Messages");
    surface.wait_until_idle();
    assert!(
        surface.screen.text().contains("a draft"),
        "the line being written is still there:\n{}",
        surface.screen.text()
    );
    surface.type_at(" of the second\r");
    surface.wait_for("second answer");
    surface.wait_until_idle();
    assert_eq!(mock.received(), 2, "each line was sent once");
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());

    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
    let log = session_log(scratch.path());
    for line in ["the first question", "a draft of the second"] {
        let said = log
            .lines()
            .filter(|event| event.contains(r#""type":"user.message""#) && event.contains(line));
        assert_eq!(said.count(), 1, "{log}");
    }
}

/// The question comes up when the lookup ends, which can be in the middle of a sentence.
/// The rest of it, with the `Enter` at its end, grants nothing and sends nothing, and all
/// of it is in the prompt after the answer.
#[test]
fn a_sentence_the_trust_question_comes_up_in_grants_nothing_and_is_kept() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let project = Unsettled::at(scratch.path());
    let mock = Mock::start(Vec::new());
    let mut surface = Surface::start(scratch.path(), &mock);
    let pipe = project.asked();
    surface.type_at("fix the js");
    surface.wait_for("fix the js");

    project.settle(pipe);
    surface.wait_for("Trust this project");
    surface.type_at("on parser\r");
    surface.trust_the_project();
    surface.wait_until_ready();
    surface.wait_for("fix the json parser");
    assert!(
        project.granted(),
        "only the choice that was marked grants it"
    );
    surface.settle(Duration::from_millis(300));
    assert_eq!(mock.received(), 0, "it was not sent");
    surface.type_at("\u{3}");
    surface.wait_until_gone("fix the json parser");
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// Leaving takes the terminal back as it was, however early: nothing is on the shell's
/// screen, the keys are reported as they were, and no session was made.
#[test]
fn leaving_before_there_is_a_session_leaves_nothing_behind() {
    for leave in ["\u{3}", "held\r/quit\r"] {
        let scratch = tempfile::TempDir::new().expect("a scratch directory");
        let project = Unsettled::at(scratch.path());
        let mock = Mock::start(Vec::new());
        let mut surface = Surface::start_kitty(scratch.path(), &mock);
        let _unanswered = project.asked();
        surface.wait_for_paint("\u{1b}[>");
        surface.type_at(leave);
        assert_eq!(surface.wait_for_exit(), 0, "{leave:?}");
        assert_eq!(left_behind(&mut surface), "", "{leave:?}");
        let (_, after) = surface.raw.rsplit_once("\u{1b}[>").expect("keys in full");
        assert!(after.contains("\u{1b}[<1u"), "{leave:?}: {after:?}");
        let sessions = scratch.path().join(".servo/sessions");
        let made: Vec<_> = std::fs::read_dir(&sessions)
            .map(|made| made.map(|entry| entry.expect("an entry").path()).collect())
            .unwrap_or_default();
        assert!(made.is_empty(), "{leave:?} left {made:?}");
        assert!(
            !scratch.path().join(".servo/history").exists(),
            "{leave:?}: whoever leaves has let go of what they had sent"
        );
        assert_eq!(mock.received(), 0, "{leave:?}");
    }
}

/// The surface takes the terminal before anything else it does, and what was typed until
/// then is still there to be read.
#[test]
fn what_is_typed_before_the_surface_is_up_is_in_the_prompt() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.type_at("typed blind");
    surface.wait_until_ready();
    surface.wait_for("typed blind");
    surface.type_at("\u{3}\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// A terminal that never says what it can do is drawn on all the same. Its keys are read
/// once the surface has given up on it, and whoever leaves before that is not kept.
#[test]
fn a_terminal_that_never_answers_is_drawn_on_and_left_all_the_same() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    let silent = || {
        let home = scratch.path();
        Surface::launch("servo", home, home, &[], &mock, |_| {}, Terminal::Silent)
    };
    let mut surface = silent();
    surface.wait_for_paint("\u{1b}[?u");
    assert!(
        surface.screen.text().contains(SETTLED),
        "the frame does not wait for what the terminal says:\n{}",
        surface.screen.text()
    );
    surface.type_at("still here");
    surface.wait_until_ready();
    assert!(
        !surface.screen.text().contains("still here"),
        "no key is read before the terminal has answered or been given up on:\n{}",
        surface.screen.text()
    );
    surface.wait_for("still here");
    surface.type_at("\u{3}\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);

    let mut surface = silent();
    surface.wait_until_ready();
    signal(&surface, "-TERM");
    assert_eq!(surface.wait_for_exit(), 3);
    assert_eq!(left_behind(&mut surface), "");
}

/// Have a session end when its terminal is lost, beside what the user config says already.
fn end_with_the_terminal(home: &Path) {
    let path = home.join(".servo/config.json");
    std::fs::create_dir_all(path.parent().expect("a parent")).expect("a servo home");
    let mut config: serde_json::Value = match std::fs::read_to_string(&path) {
        Ok(config) => serde_json::from_str(&config).expect("a config"),
        Err(_) => serde_json::json!({}),
    };
    config["session"] = serde_json::json!({ "on_disconnect": "stop" });
    std::fs::write(&path, config.to_string()).expect("a user config");
}

/// An OS signal landing mid-turn stops the turn and closes the session as
/// interrupted, the same way Ctrl-C does, for a person who has it end with its terminal.
#[test]
fn a_termination_signal_interrupts_a_running_turn() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    end_with_the_terminal(scratch.path());
    let mock = Mock::start(vec![slow_reply()]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();
    surface.type_at("ask something slow\r");
    surface.wait_for("\u{25c6}  ask something slow");
    // The line is on screen before the turn that it starts.
    let give_up = Instant::now() + PATIENCE;
    while mock.requests().is_empty() {
        assert!(Instant::now() < give_up, "the turn never began");
        std::thread::sleep(Duration::from_millis(10));
    }

    signal(&surface, "-TERM");
    assert_eq!(surface.wait_for_exit(), 3, "a signalled session exits 3");
    let id = only_session(scratch.path());
    let log = std::fs::read_to_string(
        scratch
            .path()
            .join(".servo/sessions")
            .join(&id)
            .join("events.jsonl"),
    )
    .expect("the session log");
    assert!(
        log.lines().any(|line| {
            line.contains(r#""type":"turn.finished""#) && line.contains(r#""reason":"interrupted""#)
        }),
        "the signalled turn never finished as interrupted; its log:\n{log}"
    );
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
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
        tool_calls: vec![servo_agent_e2e::common::scenario::ToolCall {
            name: "bash".to_owned(),
            arguments: serde_json::json!({ "command": command, "description": description }),
        }],
        status: None,
        retry_after_s: None,
        delay_ms: 0,
        ..Reply::default()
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
    surface.wait_until_ready();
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

    surface.type_at("\u{3}");
    // Stopped is five beats' worth of quiet; the last change starts the window.
    // The call's own patience bounds the wait, not a wall-clock bound on a loaded
    // runner.
    let stop_deadline = Instant::now() + PATIENCE;
    let mut seen = count();
    let mut quiet_since = Instant::now();
    while quiet_since.elapsed() < Duration::from_millis(500) {
        assert!(
            Instant::now() < stop_deadline,
            "the child never stopped writing; the surface showed:\n{}",
            surface.screen.text()
        );
        std::thread::sleep(Duration::from_millis(20));
        let now = count();
        if now != seen {
            seen = now;
            quiet_since = Instant::now();
        }
    }
    assert!(
        surface
            .child
            .try_wait()
            .expect("the surface's status")
            .is_none(),
        "the surface is still open while the child stops"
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

    surface.wait_until_gone(&alternate_key());
    surface.type_at("\u{3}\u{3}");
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
        tool_calls: vec![servo_agent_e2e::common::scenario::ToolCall {
            name: "bash".to_owned(),
            arguments: serde_json::json!({ "command": command, "description": description }),
        }],
        status: None,
        retry_after_s: None,
        delay_ms: 0,
        ..Reply::default()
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
    killed.wait_until_ready();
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

    // Whatever the process of the session can answer, it answers by closing what it
    // started. Only a kill leaves the child's command behind.
    killed.hosts.kill();
    assert_eq!(killed.wait_for_exit(), 1, "its session is gone");
    let before = count();
    let deadline = Instant::now() + PATIENCE;
    while count() <= before {
        assert!(
            Instant::now() < deadline,
            "the child's command did not outlive the surface, so there is nothing to settle"
        );
        std::thread::sleep(Duration::from_millis(50));
    }

    let mut resumed = Surface::start_with(
        "servo-fixture",
        scratch.path(),
        scratch.path(),
        &["session", "resume"],
        &mock,
    );
    resumed.wait_until_ready();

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
    resumed.type_at("\u{3}\u{3}");
    resumed.wait_for_exit();
    assert_eq!(mock.received(), 2, "neither session asked the model again");
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
}

/// The key the status row names for the alternate submit on a terminal that cannot
/// send Ctrl+Enter, which is what the harness's terminal is: a Mac keyboard calls
/// Alt Option.
fn alternate_key() -> String {
    format!(
        "{}+Enter",
        if cfg!(target_os = "macos") {
            "Option"
        } else {
            "Alt"
        }
    )
}

/// The cap a Mac keyboard calls Option, which the status row draws for Alt.
fn alt() -> &'static str {
    if cfg!(target_os = "macos") {
        "Option"
    } else {
        "Alt"
    }
}

/// A person's `keybinds.json`, put where the surface reads it: the home the harness
/// gives the process is the directory its `.servo` lives in.
fn write_keybinds(home: &Path, text: &str) {
    let servo = home.join(".servo");
    std::fs::create_dir_all(&servo).expect("a servo home");
    std::fs::write(servo.join("keybinds.json"), text).expect("a keybinds file");
}

/// The keys a person moved are the keys that work, and the status row teaches the
/// keys that work: the line is written over two rows with the key the file named,
/// and what the model is sent has the break in it.
#[test]
fn a_keybinds_file_moves_a_key_and_the_status_row_teaches_the_new_one() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    write_keybinds(scratch.path(), r#"{ "prompt": { "newline": "alt+j" } }"#);
    let mock = Mock::start(vec![saying("both lines arrived")]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_for(&format!("{}+J Newline", alt()));
    assert!(
        !surface.screen.text().contains("\\ Enter"),
        "the row teaches the key that works, not the one that was given up:\n{}",
        surface.screen.text()
    );

    // Alt+J reaches a terminal that cannot report modifiers as an escape and a J.
    surface.type_at("first\u{1b}jsecond\r");
    surface.wait_for("both lines arrived");
    surface.wait_for(&format!("{}+J Newline", alt()));
    finished(&mut surface);

    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    assert_eq!(
        last_message(&mock.requests()[0]),
        ("user".to_owned(), "first\nsecond".to_owned())
    );
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// A key the file takes from an action that held it is said so on opening, naming
/// both actions, and the surface opens and answers all the same.
#[test]
fn a_keybinds_conflict_is_said_on_opening_and_the_surface_still_works() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    write_keybinds(
        scratch.path(),
        r#"{ "prompt": { "cursor_left": ["left", "ctrl+b"] } }"#,
    );
    let mock = Mock::start(vec![saying("still here")]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();
    for named in [
        "keybinds.json",
        "ctrl+b",
        "prompt.cursor_left",
        "transcript.page_up",
    ] {
        assert!(
            surface.screen.text().contains(named),
            "the warning names `{named}`:\n{}",
            surface.screen.text()
        );
    }

    surface.type_at("say hello\r");
    surface.wait_for("still here");
    surface.wait_until_idle();
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// A file that cannot be read is said so, with where it went wrong, and every key
/// is the default one: a surface that would not open over a typo is a surface the
/// typo cannot be fixed from.
#[test]
fn a_keybinds_file_that_cannot_be_read_leaves_the_default_keys() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    write_keybinds(scratch.path(), "{\n  \"prompt\": {\n    \"newline\" 1 }\n}");
    let mock = Mock::start(vec![saying("the defaults held")]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();
    for named in ["keybinds.json", "line 3", "default keys"] {
        assert!(
            surface.screen.text().contains(named),
            "the warning says `{named}`:\n{}",
            surface.screen.text()
        );
    }

    surface.type_at("say hello\r");
    surface.wait_for("the defaults held");
    surface.wait_until_idle();
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// The whole journey of the screen that lists the keys: open it, narrow it by what
/// a person types, give a row a new key, close it, and use the key in the same
/// session; then start again and find the file still says so.
#[test]
fn the_keybinds_screen_moves_a_key_for_this_session_and_the_next() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![saying("both lines arrived")]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();

    surface.type_at("/keybinds\r");
    surface.wait_for("/ to search");
    surface.wait_for("Enter Rebind");
    surface.type_at("/");
    surface.wait_for("Key, action, or context");
    surface.type_at("new line");
    // The count once it is all typed, with the space so that the count of the whole
    // list does not end with it: the field's row and the question's.
    surface.wait_for(" 2 of ");
    assert!(
        !surface.screen.text().contains("Cursor left"),
        "typing narrowed the list:\n{}",
        surface.screen.text()
    );

    surface.take_the_row("Press the new key for New line, replacing Shift+Enter");
    // Alt+J reaches a terminal that cannot report modifiers as an escape and a J.
    surface.type_at("\u{1b}j");
    surface.wait_for(&format!("New line is now {}+J", alt()));
    let kept = std::fs::read_to_string(scratch.path().join(".servo/keybinds.json"))
        .expect("the change is written as it is made");
    assert!(kept.contains("alt+j"), "{kept}");

    surface.type_at("\u{1b}");
    surface.wait_for("Esc Close");
    surface.type_at("\u{1b}");
    surface.wait_for(&format!("{}+J Newline", alt()));
    assert!(
        !surface.screen.text().contains("Esc Close"),
        "the screen is closed:\n{}",
        surface.screen.text()
    );

    // The key works now, in the session that moved it.
    surface.type_at("first\u{1b}jsecond\r");
    surface.wait_for("both lines arrived");
    surface.wait_until_idle();
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    assert_eq!(
        last_message(&mock.requests()[0]),
        ("user".to_owned(), "first\nsecond".to_owned())
    );
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);

    // And a new session starts from the file.
    let again = Mock::start(Vec::new());
    let mut next = Surface::start(scratch.path(), &again);
    next.wait_for(&format!("{}+J Newline", alt()));
    next.type_at("\u{3}\u{3}");
    assert_eq!(next.wait_for_exit(), 0);
}

/// A key another action runs is asked about before it moves: Esc keeps it where it
/// was and writes nothing, Enter moves it and the new owner answers to it at once.
#[test]
fn the_keybinds_screen_asks_before_it_takes_a_key_from_another_action() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![saying("moved")]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();
    let file = scratch.path().join(".servo/keybinds.json");

    surface.type_at("/keybinds cursor left\r");
    surface.wait_for("Esc Back");
    surface.take_the_row("Press the new key for Cursor left");
    // Ctrl+B pages the transcript up until something else takes it.
    surface.type_at("\u{2}");
    surface.wait_for("Ctrl+B already runs Page up");
    surface.wait_for("Page up keeps PageUp");
    surface.wait_for("Enter Move");
    surface.type_at("\u{1b}");
    surface.wait_for("Page up keeps Ctrl+B");
    assert!(!file.exists(), "keeping it writes nothing");

    surface.type_at("\r");
    surface.wait_for("Press the new key for Cursor left");
    surface.type_at("\u{2}");
    surface.wait_for("Ctrl+B already runs Page up");
    surface.type_at("\r");
    surface.wait_for("Cursor left is now Ctrl+B, and Page up no longer runs on it");
    let kept = std::fs::read_to_string(&file).expect("the move is written");
    assert!(
        kept.contains("cursor_left") && kept.contains("page_up"),
        "{kept}"
    );

    surface.type_at("\u{1b}");
    surface.wait_for("Esc Close");
    surface.type_at("\u{1b}");
    surface.wait_for(SETTLED);
    // Ctrl+B moves the cursor now: the X lands between the two letters.
    surface.type_at("ab\u{2}X\r");
    surface.wait_for("moved");
    finished(&mut surface);
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    assert_eq!(
        last_message(&mock.requests()[0]),
        ("user".to_owned(), "aXb".to_owned())
    );
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// Wait until the turn or command in flight has ended. The status row offers the
/// queue key only while one runs, and the hints `SETTLED` names are there throughout,
/// so a test that types or leaves straight after a reply would otherwise land on a
/// turn that is still finishing.
fn finished(surface: &mut Surface) {
    surface.wait_until_gone(&alternate_key());
}

/// A reply that asks for one command.
fn running(command: &str) -> Reply {
    Reply {
        assert: Assert::default(),
        text: None,
        tool_calls: vec![servo_agent_e2e::common::scenario::ToolCall {
            name: "bash".to_owned(),
            arguments: serde_json::json!({
                "command": command,
                "description": "Wait for the build",
            }),
        }],
        status: None,
        retry_after_s: None,
        delay_ms: 0,
        ..Reply::default()
    }
}

/// A reply that says something and stops.
fn saying(text: &str) -> Reply {
    Reply {
        assert: Assert::default(),
        text: Some(text.to_owned()),
        tool_calls: Vec::new(),
        status: None,
        retry_after_s: None,
        delay_ms: 0,
        ..Reply::default()
    }
}

/// The role and the words of the last message a request carried.
fn last_message(request: &serde_json::Value) -> (String, String) {
    let last = agents::newest(request);
    (
        last["role"].as_str().unwrap_or("?").to_owned(),
        last["content"].as_str().unwrap_or_default().to_owned(),
    )
}

/// The whole steering journey, against the real binary and a scripted model: a
/// line typed while a command runs says on the field what `Enter` will do, waits
/// in its own dock once sent, and reaches the model on its next request inside the
/// same turn, after the command's result.
#[test]
fn a_line_typed_over_a_running_turn_steers_it_by_default() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![running("sleep 3"), saying("the v2 api is in")]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();

    surface.type_at("start the build\r");
    surface.wait_for("Executing");
    surface.type_at("use the v2 api");
    surface.wait_for("use the v2 api");
    assert!(
        !surface.screen.text().contains("Steer \u{276f}"),
        "a terminal that cannot report a held modifier gets the arrow alone"
    );
    surface.type_at("\r");
    surface.wait_for("Steering Messages");

    surface.wait_for("the v2 api is in");
    surface.wait_until_gone("Steering Messages");
    surface.wait_for("\u{25c6}  use the v2 api");
    surface.wait_for(SETTLED);
    surface.wait_until_idle();

    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    let requests = mock.requests();
    assert_eq!(requests.len(), 2, "one turn, two rounds");
    let before = &requests[1]["messages"].as_array().expect("messages");
    assert_eq!(
        before[before.len() - 2]["role"],
        "tool",
        "the steered words follow the command's result"
    );
    assert_eq!(
        last_message(&requests[1]),
        ("user".to_owned(), "use the v2 api".to_owned())
    );

    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// The same line, with the setting asking for the queue: the field says `Queue`,
/// the line waits under the queue's heading and runs as a turn of its own, and the
/// running turn's next request never carries it.
#[test]
fn a_line_typed_over_a_running_turn_queues_when_the_config_says_to() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    std::fs::create_dir_all(scratch.path().join(".servo")).expect("a config directory");
    std::fs::write(
        scratch.path().join(".servo/config.json"),
        r#"{"tui": {"submit_while_running": "queue"}}"#,
    )
    .expect("a user config");
    let mock = Mock::start(vec![
        running("sleep 3"),
        saying("first answer"),
        saying("second answer"),
    ]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();

    surface.type_at("start the build\r");
    surface.wait_for("Executing");
    surface.type_at("then update the docs");
    surface.wait_for("then update the docs");
    assert!(
        !surface.screen.text().contains("Queue \u{276f}"),
        "a terminal that cannot report a held modifier gets the arrow alone"
    );
    surface.type_at("\r");
    surface.wait_for("Queued Messages");

    surface.wait_for("second answer");
    surface.wait_for(SETTLED);
    surface.wait_until_idle();

    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    let requests = mock.requests();
    assert_eq!(requests.len(), 3, "two turns, the first with two rounds");
    assert_eq!(
        last_message(&requests[1]).0,
        "tool",
        "the running turn did not read the queued line"
    );
    assert_eq!(
        last_message(&requests[2]),
        ("user".to_owned(), "then update the docs".to_owned())
    );

    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// Two lines wait behind a turn when the process is killed. They are in the log, without
/// the key one of them held, and the session goes on without them: nothing sends them
/// again but a person.
#[test]
fn lines_queued_when_the_process_is_killed_are_kept_and_not_sent() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    std::fs::create_dir_all(scratch.path().join(".servo")).expect("a config directory");
    std::fs::write(
        scratch.path().join(".servo/config.json"),
        r#"{"tui": {"submit_while_running": "queue"}}"#,
    )
    .expect("a user config");
    let mock = Mock::start(vec![slow_reply(), saying("picked up")]);
    let mut killed = Surface::start(scratch.path(), &mock);
    killed.wait_for(SETTLED);
    killed.type_at("start the build\r");
    killed.wait_for(&alternate_key());
    killed.type_at("then update the docs\r");
    killed.wait_for("Queued Messages");
    killed.type_at("then sign in with scenario-key\r");
    let waiting = |log: &str| {
        let log = log
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).expect("a record"))
            .collect::<Vec<_>>();
        let was_read = |queued: &serde_json::Value| {
            log.iter().any(|record| {
                record["type"] == "user.message" && record["queue_id"] == queued["queue_id"]
            })
        };
        log.iter()
            .filter(|record| record["type"] == "message.queued" && !was_read(record))
            .map(|record| record["text"].as_str().expect("its words").to_owned())
            .collect::<Vec<_>>()
    };
    let deadline = Instant::now() + PATIENCE;
    while waiting(&session_log(scratch.path())).len() < 2 {
        assert!(
            Instant::now() < deadline,
            "the second line was never logged; the surface showed:\n{}",
            killed.screen.text()
        );
        killed.settle(Duration::from_millis(50));
    }
    // A kill the session cannot answer: its own ending would be a stop.
    killed.hosts.kill();
    assert_eq!(killed.wait_for_exit(), 1, "its session is gone");

    let log = session_log(scratch.path());
    assert!(!log.contains("scenario-key"), "{log}");
    let kept = waiting(&log);
    assert_eq!(kept[0], "then update the docs");
    assert!(kept[1].starts_with("then sign in with "), "{kept:?}");

    let mut resumed = Surface::start_in(
        scratch.path(),
        scratch.path(),
        &["session", "resume"],
        &mock,
    );
    resumed.wait_for("Not sent: then update the docs");
    resumed.wait_for("Not sent: then sign in with ");
    resumed.type_at("go on\r");
    resumed.wait_for("picked up");
    resumed.wait_until_idle();
    resumed.wait_for("Not sent: then update the docs");
    resumed.type_at("\u{3}\u{3}");
    assert_eq!(resumed.wait_for_exit(), 0);

    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    let requests = mock.requests();
    assert_eq!(requests.len(), 2, "one turn in each process");
    assert_eq!(
        last_message(&requests[1]),
        ("user".to_owned(), "go on".to_owned())
    );
    let sent = requests[1].to_string();
    assert!(!sent.contains("update the docs"), "{sent}");
    let log = session_log(scratch.path());
    assert_eq!(waiting(&log), kept, "nothing became of them: {log}");
    assert!(!log.contains("message.withdrawn"), "{log}");
}

/// The keys that open the next of the messages that wait, and the newest of them.
const OPEN_FIRST: &str = "\u{1b}[1;3A";
const OPEN_LAST: &str = "\u{1b}[1;3B";

/// Have `Enter` queue what is typed over a running turn.
fn queues_by_default(home: &Path) {
    std::fs::create_dir_all(home.join(".servo")).expect("a config directory");
    std::fs::write(
        home.join(".servo/config.json"),
        r#"{"tui": {"submit_while_running": "queue"}}"#,
    )
    .expect("a user config");
}

/// Two messages wait behind a turn, and each is changed before the model reads it. They are
/// read as they were changed, and in the order they were sent.
#[test]
fn messages_that_wait_can_be_changed_before_the_model_reads_them() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    queues_by_default(scratch.path());
    let mock = Mock::start(vec![
        running("until [ -e built ]; do sleep 0.05; done"),
        saying("built"),
        saying("documented"),
        saying("tested"),
    ]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();
    surface.type_at("start the build\r");
    surface.wait_for("Executing");
    surface.type_at("write the docs\r");
    surface.wait_for("\u{25c6}  write the docs");
    surface.type_at("write the tests\r");
    surface.wait_for("\u{25c6}  write the tests");
    surface.type_at("a draft");
    surface.wait_for("\u{2502} a draft");

    for (open, message, change) in [
        (OPEN_FIRST, "write the docs", " in French"),
        (OPEN_LAST, "write the tests", " twice"),
    ] {
        surface.type_at(open);
        surface.wait_for("Editing queued message");
        surface.wait_for(&format!("\u{2502} {message}"));
        surface.wait_until_gone(&format!("\u{25c6}  {message}"));
        surface.type_at(change);
        surface.wait_for(&format!("\u{2502} {message}{change}"));
        surface.type_at("\r");
        surface.wait_for(&format!("\u{25c6}  {message}{change}"));
        surface.wait_for("\u{2502} a draft");
        surface.wait_until_gone("Editing queued message");
    }

    std::fs::write(scratch.path().join("built"), "").expect("the build ends");
    surface.wait_for("tested");
    surface.wait_until_idle();
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    let requests = mock.requests();
    let read: Vec<_> = requests[2..].iter().map(last_message).collect();
    let said = |text: &str| ("user".to_owned(), text.to_owned());
    assert_eq!(
        read,
        [
            said("write the docs in French"),
            said("write the tests twice")
        ]
    );
    surface.wait_for("\u{2502} a draft");
    surface.type_at("\u{3}\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// Quitting sends nothing of what waits. It is there when the session is opened again, and
/// goes when the person sends it.
#[test]
fn a_message_that_waited_at_the_quit_can_be_sent_after_a_resume() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    queues_by_default(scratch.path());
    let mock = Mock::start(vec![slow_reply(), saying("documented")]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();
    surface.type_at("start the build\r");
    surface.wait_for(&alternate_key());
    surface.type_at("write the docs\r");
    surface.wait_for("\u{25c6}  write the docs");
    surface.type_at("/quit\r");
    surface.wait_for("Still running: 1 turn");
    surface.stop_and_leave();
    assert_eq!(mock.received(), 1);

    let resume = || {
        let args = ["session", "resume"];
        Surface::start_in(scratch.path(), scratch.path(), &args, &mock)
    };
    let mut resumed = resume();
    resumed.wait_for("Not sent: write the docs");
    resumed.wait_until_idle();
    assert_eq!(mock.received(), 1, "nothing sends it but a person");
    resumed.type_at(OPEN_FIRST);
    resumed.wait_for("Editing unsent message");
    resumed.wait_for("\u{2502} write the docs");
    resumed.type_at("\r");
    resumed.wait_for("documented");
    resumed.wait_until_idle();
    assert!(!resumed.screen.text().contains("Not sent"));
    assert_eq!(
        last_message(&mock.requests()[1]),
        ("user".to_owned(), "write the docs".to_owned())
    );
    resumed.type_at("\u{3}\u{3}");
    assert_eq!(resumed.wait_for_exit(), 0);

    let mut again = resume();
    again.wait_until_ready();
    again.wait_for("documented");
    assert!(!again.screen.text().contains("Not sent"));
    again.type_at("\u{3}\u{3}");
    assert_eq!(again.wait_for_exit(), 0);
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
}

/// The cursor's shape in NORMAL, in INSERT, and as the terminal has it.
const BLOCK: &str = "\u{1b}[2 q";
const BAR: &str = "\u{1b}[6 q";
const OWN: &str = "\u{1b}[0 q";

/// A home whose user config turns vim editing on.
fn vim_home() -> tempfile::TempDir {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    std::fs::create_dir_all(scratch.path().join(".servo")).expect("a config directory");
    std::fs::write(
        scratch.path().join(".servo/config.json"),
        r#"{"tui": {"editing_mode": "vim"}}"#,
    )
    .expect("a user config");
    scratch
}

/// With vim editing on, the line is edited in two modes that the status row and
/// the cursor's shape both name, `Enter` sends from NORMAL, and a running turn
/// takes two presses of `Esc` from INSERT.
#[test]
fn vim_editing_has_two_modes_and_shows_which() {
    let scratch = vim_home();
    let mock = Mock::start(vec![saying("got the line"), running("sleep 30")]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();
    surface.wait_for("INSERT");
    surface.wait_for_paint(BAR);

    surface.type_at("fix teh old bug");
    surface.wait_for("fix teh old bug");
    surface.type_at("\u{1b}");
    surface.wait_for("NORMAL");
    surface.wait_for_paint(BLOCK);
    // To the second word, change it, and delete the third.
    surface.type_at("0wcwthe\u{1b}");
    surface.wait_for("fix the old bug");
    surface.type_at("wdw");
    surface.wait_for("fix the bug");
    surface.type_at("u");
    surface.wait_for("fix the old bug");
    surface.type_at(".");
    surface.wait_for("fix the bug");
    surface.type_at("\r");
    surface.wait_for("got the line");
    surface.wait_until_idle();
    assert_eq!(
        last_message(&mock.requests()[0]),
        ("user".to_owned(), "fix the bug".to_owned())
    );
    surface.wait_for("INSERT");

    surface.type_at("wait here\r");
    surface.wait_for("Executing");
    surface.type_at("\u{1b}");
    surface.wait_for("NORMAL");
    surface.wait_for("Executing");
    surface.type_at("\u{1b}");
    surface.wait_until_gone("Executing");
    surface.wait_until_idle();

    surface.raw.clear();
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 3, "an interrupted session exits 3");
    surface.settle(Duration::from_millis(200));
    let last = [BLOCK, BAR, OWN]
        .into_iter()
        .max_by_key(|shape| surface.raw.rfind(shape));
    assert_eq!(
        last,
        Some(OWN),
        "the shape is given back: {:?}",
        surface.raw
    );
}

/// The editor has the terminal's own cursor, the mode is kept while it runs, and
/// what it wrote is one step to undo.
#[test]
fn the_editor_has_the_terminals_own_cursor_and_the_mode_is_kept() {
    let scratch = vim_home();
    let mock = Mock::start(Vec::new());
    let mut surface = Surface::start_env(
        "servo",
        scratch.path(),
        scratch.path(),
        &[],
        &mock,
        |command| {
            command.env("EDITOR", "printf '<editor>'; printf 'written there' >");
        },
    );
    surface.wait_until_ready();
    surface.type_at("a draft");
    surface.type_at("\u{1b}");
    surface.wait_for("NORMAL");
    surface.wait_for_paint(BLOCK);
    surface.raw.clear();
    surface.type_at("\u{5}");
    surface.wait_for("written there");
    surface.wait_for("NORMAL");
    surface.wait_for_paint(BLOCK);
    let editor = surface.raw.find("<editor>").expect("the editor ran");
    let own = surface.raw.find(OWN).expect("the shape is given back");
    let block = surface.raw.rfind(BLOCK).expect("and taken again");
    assert!(own < editor && editor < block, "{:?}", surface.raw);
    // Nor is the editor sent reports of its focus.
    let quiet = surface.raw.find(NO_FOCUS).expect("the reports are off");
    let reports = surface.raw.rfind(FOCUS).expect("and on again");
    assert!(quiet < editor && editor < reports, "{:?}", surface.raw);
    surface.type_at("u");
    surface.wait_for("a draft");
    surface.type_at("\u{3}");
    surface.wait_until_gone("a draft");
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// Without the setting no shape is ever written, and `Esc` leaves the line alone.
#[test]
fn vim_editing_is_off_until_the_config_turns_it_on() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();
    surface.type_at("one");
    surface.type_at("\u{1b}");
    // A letter that came with it would be one held with Alt.
    surface.settle(Duration::from_millis(100));
    surface.type_at("xi");
    surface.wait_for("onexi");
    let shown = surface.screen.text();
    assert!(
        !shown.contains("INSERT") && !shown.contains("NORMAL"),
        "{shown}"
    );
    surface.type_at("\u{3}");
    surface.wait_until_gone("onexi");
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
    surface.settle(Duration::from_millis(200));
    let shape = (0..=6).find(|shape| surface.raw.contains(&format!("\u{1b}[{shape} q")));
    assert_eq!(shape, None, "no shape: {:?}", surface.raw);
}

/// How a person types is not a project's to set, and only the two modes are one.
#[test]
fn a_project_cannot_turn_vim_editing_on_and_no_other_mode_is_taken() {
    for (file, value, said) in [
        (".servo.json", "vim", "tui.editing_mode"),
        (
            ".servo/config.json",
            "emacs",
            "tui.editing_mode is emacs, which is not an editing mode",
        ),
    ] {
        let scratch = tempfile::TempDir::new().expect("a scratch directory");
        let home = scratch.path().join("home");
        let project = scratch.path().join("project");
        let base = if file == ".servo.json" {
            &project
        } else {
            &home
        };
        for directory in [&home.join(".servo"), &project] {
            std::fs::create_dir_all(directory).expect("a directory");
        }
        std::fs::write(
            base.join(file),
            format!(r#"{{"tui": {{"editing_mode": "{value}"}}}}"#),
        )
        .expect("a config");
        let mock = Mock::start(Vec::new());
        let mut surface = Surface::start_in(&project, &home, &[], &mock);
        surface.settle(Duration::from_millis(1500));
        let raw = surface.raw.replace("\r\n", " ");
        assert!(raw.contains(said), "{file}: {raw}");
        assert!(raw.contains(file), "the file is named: {raw}");
    }
}

/// A terminal that cannot send Ctrl+Enter still reaches the alternate submit:
/// Alt+Enter is an escape and an Enter. With `Enter` steering, it queues the line
/// instead, and the status row names it before it is pressed.
#[test]
fn alt_enter_queues_a_line_when_enter_steers() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![
        running("sleep 3"),
        saying("first answer"),
        saying("second answer"),
    ]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();

    surface.type_at("start the build\r");
    surface.wait_for("Executing");
    surface.type_at("then update the docs");
    surface.wait_for(&format!("{} Queue", alternate_key()));
    surface.type_at("\u{1b}\r");
    surface.wait_for("Queued Messages");

    surface.wait_for("second answer");
    surface.wait_for(SETTLED);
    surface.wait_until_idle();

    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    let requests = mock.requests();
    assert_eq!(requests.len(), 3, "two turns, the first with two rounds");
    assert_eq!(
        last_message(&requests[1]).0,
        "tool",
        "the running turn did not read the queued line"
    );
    assert_eq!(
        last_message(&requests[2]),
        ("user".to_owned(), "then update the docs".to_owned())
    );

    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// In a terminal that speaks the kitty keyboard protocol the surface asks for every
/// key, so it hears a modifier go down and up on its own. The send control then
/// follows the key: with Option or Ctrl held the line does the other thing, and the
/// word and the tone say so. `Ctrl+Enter` arrives as its own key there and queues.
#[test]
fn the_arrow_follows_the_held_modifier_where_the_terminal_reports_it() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![
        running("sleep 3"),
        saying("first answer"),
        saying("second answer"),
    ]);
    let mut surface = Surface::start_kitty(scratch.path(), &mock);
    surface.wait_until_ready();

    surface.type_at("start the build\r");
    surface.wait_for("Executing");
    surface.type_at("then update the docs");
    surface.wait_for("Steer \u{276f}");
    surface.wait_for("Ctrl+Enter Queue");

    // The left Alt key down (modifiers 3: alt) and up (modifiers 1, event type 3).
    surface.type_at("\u{1b}[57443;3u");
    surface.wait_for("Queue \u{276f}");
    surface.type_at("\u{1b}[57443;1:3u");
    surface.wait_until_gone("Queue \u{276f}");
    surface.wait_for("Steer \u{276f}");

    // The left Ctrl key down, and then Enter with it held: Ctrl+Enter is a key of its
    // own in this terminal, and it queues.
    surface.type_at("\u{1b}[57442;5u");
    surface.wait_for("Queue \u{276f}");
    surface.type_at("\u{1b}[13;5u");
    surface.wait_for("Queued Messages");
    surface.type_at("\u{1b}[57442;1:3u");

    surface.wait_for("second answer");
    surface.wait_for(SETTLED);
    surface.wait_until_idle();

    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    let requests = mock.requests();
    assert_eq!(requests.len(), 3, "two turns, the first with two rounds");
    assert_eq!(
        last_message(&requests[1]).0,
        "tool",
        "the running turn did not read the queued line"
    );
    assert_eq!(
        last_message(&requests[2]),
        ("user".to_owned(), "then update the docs".to_owned())
    );

    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// Reporting every key sends the keys that type text as escape codes too. A shifted
/// character arrives as the key and the character it makes, and the field gets the
/// character, so typing still works in a terminal that reports keys in full.
#[test]
fn a_shifted_character_still_types_where_the_terminal_reports_every_key() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    let mut surface = Surface::start_kitty(scratch.path(), &mock);
    surface.wait_until_ready();

    surface.type_at("hello");
    // Shift+1 is key 49 with the shifted character 33, and Shift+a key 97 with 65.
    surface.type_at("\u{1b}[49:33;2u\u{1b}[97:65;2u");
    surface.wait_for("hello!A");

    surface.type_at("\u{3}");
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// A line that opens with `/` belongs to the surface: the command the build
/// registered runs there, and the session never hears about it.
#[test]
fn a_slash_command_runs_in_the_surface_and_is_not_a_turn() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    let mut surface = Surface::start_fixture(scratch.path(), &mock);
    surface.wait_until_ready();

    surface.type_at("/fixture-thing two words\r");
    surface.wait_for("the fixture slash command ran: two words");
    surface.wait_for(SETTLED);
    assert_eq!(
        mock.received(),
        0,
        "a slash command is not sent to the model"
    );

    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// A skill is a slash command: it is listed by `/help`, and typing its name sends
/// the skill, then the arguments, to the model as the next turn.
#[test]
fn a_skill_typed_by_name_is_sent_to_the_model_as_the_turn() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let dir = scratch.path().join(".servo/skills/demo");
    std::fs::create_dir_all(&dir).expect("a skill directory");
    std::fs::write(
        dir.join("SKILL.md"),
        "---\nname: demo\ndescription: Demonstrates a skill.\n---\n\nDo the demo steps.\n",
    )
    .expect("a skill file");
    let mock = Mock::start(vec![Reply {
        assert: Assert::default(),
        text: Some("The demo ran.".to_owned()),
        tool_calls: Vec::new(),
        status: None,
        retry_after_s: None,
        delay_ms: 0,
        ..Reply::default()
    }]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();

    // The command list the field opens says which of its rows is a skill.
    surface.type_at("/de");
    surface.wait_for("[Skill] Demonstrates a skill.");
    surface.type_at("\u{7f}\u{7f}\u{7f}");
    surface.wait_until_gone("[Skill] Demonstrates a skill.");

    // `/help` lists the skills last, under a heading that says what they are.
    surface.type_at("/help\r");
    surface.wait_for("Skills");
    surface.type_at("\x1b[F");
    surface.take_the_row("Demonstrates a skill.");
    let help = surface.screen.text();
    surface.press_until_gone("\u{1b}", "╭ Help ");
    surface.wait_for(SETTLED);
    assert_eq!(mock.received(), 0, "listing skills is not a turn");
    assert!(
        !help.contains("[args]"),
        "no placeholder for a skill with no hint:\n{help}"
    );
    assert!(
        !help.contains("[Skill]"),
        "the table does not repeat the kind:\n{help}"
    );

    surface.follow_newest();
    surface.type_at("/demo fix the bug\r");
    surface.wait_for("The demo ran.");
    surface.wait_until_idle();
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    // The model was given the whole skill; the person is shown one line saying
    // a skill was loaded, and what they typed.
    let shown = surface.screen.text();
    assert!(shown.contains("/demo fix the bug"), "{shown}");
    assert!(shown.contains("Loaded 1 skill"), "{shown}");
    assert!(
        !shown.contains("Do the demo steps.") && !shown.contains("Full skill path"),
        "the skill's text is not dumped into the transcript:\n{shown}"
    );

    let requests = mock.requests();
    assert_eq!(requests.len(), 1, "one command, one turn");
    let user = requests[0]["messages"]
        .as_array()
        .and_then(|messages| messages.iter().rfind(|message| message["role"] == "user"))
        .expect("a user message")
        .to_string();
    assert!(user.contains("Do the demo steps."), "{user}");
    assert!(user.contains("Full skill path: "), "{user}");
    assert!(user.contains("ARGUMENTS: fix the bug"), "{user}");

    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// A skill the model loads with `skill <name>` is one line saying so, in place of the
/// command and the skill's text, and a group that loaded one says how many.
#[test]
fn a_skill_the_model_loads_is_one_line_and_not_its_text() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let dir = scratch.path().join(".servo/skills/demo");
    std::fs::create_dir_all(&dir).expect("a skill directory");
    std::fs::write(
        dir.join("SKILL.md"),
        "---\nname: demo\ndescription: Demonstrates a skill.\n---\n\nDo the demo steps.\n",
    )
    .expect("a skill file");
    let mock = Mock::start(vec![
        Reply {
            assert: Assert::default(),
            text: None,
            tool_calls: vec![servo_agent_e2e::common::scenario::ToolCall {
                name: "bash".to_owned(),
                arguments: serde_json::json!({
                    "command": "skill demo",
                    "description": "Load the demo skill",
                }),
            }],
            status: None,
            retry_after_s: None,
            delay_ms: 0,
            ..Reply::default()
        },
        Reply {
            assert: Assert::default(),
            text: Some("Loaded and done.".to_owned()),
            tool_calls: Vec::new(),
            status: None,
            retry_after_s: None,
            delay_ms: 0,
            ..Reply::default()
        },
    ]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();

    surface.type_at("use the demo skill\r");
    surface.wait_for("Loaded and done.");
    surface.wait_for(SETTLED);
    surface.wait_until_idle();
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    let shown = surface.screen.text();
    assert!(shown.contains("Loaded 1 skill"), "{shown}");
    assert!(
        !shown.contains("Do the demo steps.") && !shown.contains("skill demo"),
        "neither the skill's text nor the command that printed it:\n{shown}"
    );

    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// The frontmatter that says who may invoke a skill shapes the slash commands: a
/// hint is what `/help` shows after the name, a skill only the model may load is not
/// typed, and a skill held back from the model is still sent when its name is.
#[test]
fn skill_frontmatter_decides_what_can_be_typed_and_what_help_shows() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let skills = scratch.path().join(".servo/skills");
    for (name, extra) in [
        ("fix", "argument-hint: [issue-number]"),
        ("quiet", "user-invocable: false"),
        ("deploy", "disable-model-invocation: true"),
    ] {
        let dir = skills.join(name);
        std::fs::create_dir_all(&dir).expect("a skill directory");
        std::fs::write(
            dir.join("SKILL.md"),
            format!(
                "---\nname: {name}\ndescription: The {name} skill. It does a great many things \
                 that no single row of a list could say in full.\n{extra}\n---\n\nBody of {name}.\n"
            ),
        )
        .expect("a skill file");
    }
    let mock = Mock::start(vec![Reply {
        assert: Assert::default(),
        text: Some("Deployed.".to_owned()),
        tool_calls: Vec::new(),
        status: None,
        retry_after_s: None,
        delay_ms: 0,
        ..Reply::default()
    }]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();

    surface.type_at("/help\r");
    surface.wait_for("Skills");
    surface.type_at("\x1b[F");
    surface.take_the_row("The fix skill.");
    // Each skill is one row of the list, its description cut where the row ends.
    let help = surface.screen.text();
    assert!(!help.contains("/quiet"), "only the model loads it:\n{help}");
    let rows: Vec<&str> = help.lines().collect();
    for command in ["/deploy", "/fix"] {
        let row = rows.iter().find(|row| row.contains(command));
        let row = row.unwrap_or_else(|| panic!("`{command}` has a row:\n{help}"));
        assert!(
            row.contains("The ") && row.contains('…') && !row.contains("[Skill]"),
            "{command} is cut and not tagged: {row}"
        );
    }
    surface.type_at("/fix");
    surface.take_the_row("/fix [issue-number]");
    surface.press_until_gone("\u{1b}", "╭ Help ");
    surface.wait_for(SETTLED);
    surface.type_at("/quiet\r");
    surface.wait_for("there is no /quiet");
    surface.wait_for(SETTLED);
    assert_eq!(mock.received(), 0);

    surface.type_at("/deploy now\r");
    surface.wait_for("Deployed.");
    surface.wait_until_idle();
    let requests = mock.requests();
    assert_eq!(requests.len(), 1);
    let sent = requests[0].to_string();
    assert!(
        sent.contains("Body of deploy."),
        "a person may run it: {sent}"
    );
    assert!(sent.contains("ARGUMENTS: now"), "{sent}");
    assert!(
        sent.contains("- quiet: The quiet skill.") && sent.contains("- fix: The fix skill."),
        "the prompt names the skills the model may load: {sent}"
    );
    assert!(
        !sent.contains("The deploy skill."),
        "and not the one held back from it: {sent}"
    );

    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// What the session says as it opens is news until the person starts working:
/// the first line they send takes it off the screen.
#[test]
fn a_startup_warning_clears_when_the_first_line_is_sent() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    for dir in [".servo/skills/twin", ".agents/skills/twin"] {
        let dir = scratch.path().join(dir);
        std::fs::create_dir_all(&dir).expect("a skill directory");
        std::fs::write(
            dir.join("SKILL.md"),
            "---\nname: twin\ndescription: Two homes, one name.\n---\n\nBody.\n",
        )
        .expect("a skill file");
    }
    let mock = Mock::start(vec![Reply {
        assert: Assert::default(),
        text: Some("Hello back.".to_owned()),
        tool_calls: Vec::new(),
        status: None,
        retry_after_s: None,
        delay_ms: 0,
        ..Reply::default()
    }]);
    // The only warning, also on a computer that cannot run the sandbox.
    let args = ["-c", "sandbox.mode=none"];
    let mut surface = Surface::start_in(scratch.path(), scratch.path(), &args, &mock);
    surface.wait_for("share a name");
    surface.wait_until_ready();

    // A command is not the first line: the warning is still there to be read
    // after one, which is what a person looking into it would type. The command
    // answers in a few lines so the warning stays on a 24-row screen until it is
    // cleared.
    surface.type_at("/permissions nope\r");
    surface.wait_for("does not take nope");
    assert!(
        surface.screen.text().contains("were not loaded"),
        "a command does not clear it:\n{}",
        surface.screen.text()
    );

    surface.type_at("hello\r");
    surface.wait_for("Hello back.");
    assert!(
        !surface.screen.text().contains("share a name"),
        "the first line sent took it away:\n{}",
        surface.screen.text()
    );
    surface.wait_until_idle();

    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// What the surface said as it opened is about the process, so a session started
/// from inside it does not say it again.
#[test]
fn a_new_session_does_not_repeat_the_warnings_the_surface_opened_with() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    for dir in [".servo/skills/twin", ".agents/skills/twin"] {
        let dir = scratch.path().join(dir);
        std::fs::create_dir_all(&dir).expect("a skill directory");
        std::fs::write(
            dir.join("SKILL.md"),
            "---\nname: twin\ndescription: Two homes, one name.\n---\n\nBody.\n",
        )
        .expect("a skill file");
    }
    let mock = Mock::start(Vec::new());
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_for("share a name");
    surface.wait_until_ready();

    // Keys are handled in order, so once the second command has answered the
    // first has finished replacing the session.
    surface.type_at("/new\r");
    surface.type_at("/permissions\r");
    surface.wait_for_mark("Mode");
    assert!(
        !surface.screen.text().contains("share a name"),
        "the new session said it again:\n{}",
        surface.screen.text()
    );

    surface.type_at("\u{1b}");
    surface.wait_for(SETTLED);
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// Has the terminal report whether it is in front, and no longer.
const FOCUS: &str = "\u{1b}[?1004h";
const NO_FOCUS: &str = "\u{1b}[?1004l";

/// The shell would print each report at its prompt.
#[test]
fn a_panic_and_the_end_turn_the_reports_of_focus_off() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    let home = scratch.path();
    // The command panics in this process, and not in the session's.
    let mut surface = Surface::start_env("servo-fixture", home, home, &[], &mock, |command| {
        command.env("FIXTURE_IN_PROCESS", "1");
    });
    surface.wait_until_ready();
    surface.wait_for_paint(FOCUS);
    assert!(!surface.raw.contains(NO_FOCUS));

    // Caught, so the surface takes the terminal back.
    surface.raw.clear();
    surface.type_at("/fixture-thing panic\r");
    surface.wait_for_paint(FOCUS);
    let off = surface.raw.find(NO_FOCUS).expect("the panic turned it off");
    let on = surface.raw.find(FOCUS).expect("it is on again");
    assert!(off < on, "{:?}", surface.raw);
    surface.wait_for("panicked");
    // Asking where the cursor is races the reader of the keys for the answer.
    assert!(!surface.raw.contains("\u{1b}[6n"), "{:?}", surface.raw);

    surface.raw.clear();
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
    surface.printed();
    assert!(surface.raw.contains(NO_FOCUS), "{:?}", surface.raw);
}

/// A command that has a warning to give shows it as the surface shows every
/// other warning, with the `▲` mark and `Warning:` label, then a `✦ Hint:` row,
/// and not as the plain Markdown of a command's output.
#[test]
fn a_warning_from_a_command_is_drawn_as_a_warning() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let dead = scratch.path().join(".servo/sessions/20260101-120000-dead");
    std::fs::create_dir_all(&dead).expect("a session directory");
    std::fs::write(dead.join("events.jsonl"), "this is not an event\n").expect("a broken log");
    let mock = Mock::start(Vec::new());
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();

    surface.type_at("/resume anything\r");
    surface.wait_for("skipped 20260101-120000-dead");
    let screen = surface.screen.text();
    let row = screen
        .lines()
        .find(|row| row.contains("skipped 20260101-120000-dead"))
        .expect("a row for the warning");
    assert!(
        row.trim_start().starts_with("▲  Warning:"),
        "the warning has the warning's mark and label: {row:?}\n{screen}"
    );
    assert!(
        screen.contains("✦  Hint: check that the session directory is readable"),
        "the warning has its hint below it:\n{screen}"
    );

    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// A skill whose name is a command the build already has gives way to it: the
/// command still runs, and no turn is sent.
#[test]
fn a_skill_named_like_a_command_does_not_take_its_name() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let dir = scratch.path().join(".servo/skills/help");
    std::fs::create_dir_all(&dir).expect("a skill directory");
    std::fs::write(
        dir.join("SKILL.md"),
        "---\nname: help\ndescription: Not the help command.\n---\n\nSKILL BODY\n",
    )
    .expect("a skill file");
    let mock = Mock::start(Vec::new());
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();

    surface.type_at("/help\r");
    surface.wait_for("Background work");
    surface.press_until_gone("\u{1b}", "Background work");
    surface.wait_for(SETTLED);
    assert_eq!(mock.received(), 0, "/help is still the help command");

    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// F105/S377: `list` is `ls` at the surface too. Each slash command that lists
/// answers to both spellings, and a word that is neither is still refused.
#[test]
fn list_is_ls_on_the_slash_commands_that_list() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    let mut surface = Surface::start_fixture(scratch.path(), &mock);
    surface.wait_until_ready();

    // Each step waits for text only its own output prints, so a step cannot pass
    // on what an earlier one left on the screen.
    surface.type_at("/plugin list\r");
    surface.wait_for("fixture_api");
    surface.wait_for(SETTLED);

    surface.type_at("/permissions list\r");
    surface.wait_for_mark("Mode");
    surface.type_at("\u{1b}");
    surface.wait_for(SETTLED);

    surface.type_at("/plugin lst\r");
    surface.wait_for("(or list)");
    surface.wait_for(SETTLED);

    surface.type_at("/quit\r");
    assert_eq!(surface.wait_for_exit(), 0);
    assert_eq!(mock.received(), 0, "listing is a surface command");
}

/// `/reload` rebuilds the session's prompt and slash commands, and `/plugin`
/// lists contributions, writes the user config, and has the session use it at once.
#[test]
fn reload_and_plugin_work_from_the_surface() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    let mut surface = Surface::start_fixture(scratch.path(), &mock);
    surface.wait_until_ready();

    surface.type_at("/reload\r");
    surface.wait_for("Reloaded config, plugins, and the system prompt");
    surface.wait_for(SETTLED);

    surface.type_at("/plugin ls\r");
    surface.wait_for("fixture_api");
    surface.wait_for("fixture-ext");
    surface.wait_for(SETTLED);

    let config = scratch.path().join(".servo/config.json");
    let written = || std::fs::read_to_string(&config).expect("the user config");

    // Each step waits for text no earlier step printed, so a step cannot pass on
    // what is already on the screen. Slash commands run one at a time, so the one
    // typed after a change sees the commands it left.
    surface.type_at("/plugin disable hello\r");
    surface.wait_for("hello is off");
    surface.wait_for(SETTLED);
    assert!(written().contains("\"disabled\""), "{}", written());

    surface.type_at("/fixture-thing gone\r");
    surface.wait_for("there is no /fixture-thing");
    surface.wait_for(SETTLED);

    surface.type_at("/plugin enable hello\r");
    surface.wait_for("hello is on");
    surface.wait_for(SETTLED);
    assert!(!written().contains("\"disabled\""), "{}", written());

    surface.type_at("/fixture-thing back\r");
    surface.wait_for("the fixture slash command ran: back");
    surface.wait_for(SETTLED);

    // A reload warns about a setting it ignores and about a change to how
    // commands are confined, without refusing either.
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

/// `-c` reaches every config read the surface makes: what it starts with, the
/// session it opens, the child that session starts, and what a `/reload` reads
/// again.
#[test]
fn a_command_line_override_reaches_the_surface_its_child_and_a_reload() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let reply = |text: &str, tool_calls| Reply {
        assert: Assert {
            body: Some(r#""servo_tag":\s*"from-the-flag""#.to_owned()),
            ..Assert::default()
        },
        text: Some(text.to_owned()),
        tool_calls,
        status: None,
        retry_after_s: None,
        delay_ms: 0,
        usage: None,
        ..Reply::default()
    };
    let delegate = servo_agent_e2e::common::scenario::ToolCall {
        name: "bash".to_owned(),
        arguments: serde_json::json!({
            "command": "delegate child work",
            "description": "Ask a child session",
        }),
    };
    let mock = Mock::start(vec![
        reply("", vec![delegate]),
        reply("the child looked", Vec::new()),
        reply("the parent answered", Vec::new()),
        reply("and again after the reload", Vec::new()),
    ]);
    let overrides = [
        "-c",
        "providers.mock.extra_body.servo_tag=from-the-flag",
        "-c",
        "btw.disabled=true",
    ];

    let mut surface = Surface::start_with(
        "servo-fixture",
        scratch.path(),
        scratch.path(),
        &overrides,
        &mock,
    );
    surface.wait_until_ready();
    surface.type_at("/btw anything\r");
    surface.wait_for("there is no /btw");
    surface.wait_for(SETTLED);
    surface.type_at("start the child\r");
    surface.wait_for("the parent answered");
    surface.wait_for(SETTLED);
    surface.type_at("/reload\r");
    surface.wait_for("Reloaded");
    surface.wait_for(SETTLED);
    surface.type_at("once more\r");
    surface.wait_for("and again after the reload");
    surface.wait_for(SETTLED);
    surface.type_at("/quit\r");
    assert_eq!(surface.wait_for_exit(), 0);

    assert_eq!(mock.received(), 4);
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
}

/// A limit a `/reload` brings is judged by what the session and the child it started
/// had sent by then, and raising it lets the session go on.
#[test]
fn a_budget_reaches_an_open_session_with_a_reload() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![
        running("delegate look around"),
        saying("the child looked"),
        saying("the parent answered"),
        saying("under the higher limit"),
    ]);
    let config = scratch.path().join(".servo/config.json");
    let limit = |requests: u64| {
        let text = format!(r#"{{"budgeting": {{"limits": {{"requests": {requests}}}}}}}"#);
        std::fs::write(&config, text).expect("a changed user config");
    };
    let mut surface = Surface::start_fixture(scratch.path(), &mock);
    surface.wait_until_ready();
    surface.type_at("start the child\r");
    surface.wait_for("the parent answered");
    surface.wait_for(SETTLED);

    limit(3);
    surface.type_at("/reload\r");
    surface.wait_for("Reloaded");
    surface.wait_for(SETTLED);
    surface.type_at("go on\r");
    surface.wait_for("budget reached: 3 of 3 requests");
    // The model never had it, so it is the person's to send again or to drop.
    surface.wait_for("\u{2502} go on");
    surface.type_at("\u{3}");
    surface.wait_until_gone("\u{2502} go on");
    surface.wait_for(SETTLED);

    limit(4);
    surface.type_at("/reload\r");
    surface.type_at("go on again\r");
    surface.wait_for("under the higher limit");
    surface.wait_for(SETTLED);
    surface.type_at("/quit\r");
    assert_eq!(surface.wait_for_exit(), 0);
    assert_eq!(mock.received(), 4);
}

/// The settings the surface reloads once the trust question is answered are the
/// ones the command line asked for too.
#[test]
fn a_command_line_override_holds_once_the_trust_question_is_answered() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let home = scratch.path().join("home");
    let project = scratch.path().join("project");
    for directory in [&home, &project] {
        std::fs::create_dir_all(directory).expect("a directory");
    }
    std::fs::create_dir_all(project.join(".git")).expect("a git directory");
    std::fs::write(project.join(".servo.json"), r#"{"secrets": {}}"#).expect("a project config");
    let mock = Mock::start(Vec::new());

    let mut surface = Surface::start_in(&project, &home, &["-c", "btw.disabled=true"], &mock);
    surface.wait_for("Trust this project and load its config?");
    surface.trust_the_project();
    surface.wait_until_ready();
    surface.type_at("/btw anything\r");
    surface.wait_for("there is no /btw");
    surface.wait_for(SETTLED);
    surface.type_at("/quit\r");
    assert_eq!(surface.wait_for_exit(), 0);
    assert_eq!(mock.received(), 0, "a refused slash command asks nothing");
}

/// A configured hook handler runs at startup, again on `/reload` without a
/// `session_end` between, and its `session_end` fires once when the surface quits.
#[test]
fn hook_handlers_follow_the_surface_through_reload_and_quit() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let payloads = scratch.path().join("hook-payloads.jsonl");
    let config = scratch.path().join(".servo/config.json");
    std::fs::create_dir_all(config.parent().expect("the config directory"))
        .expect("a config directory");
    let script = "cat >> \"$1\"; printf '\\n' >> \"$1\"";
    std::fs::write(
        &config,
        serde_json::json!({
            "hooks": { "handlers": [
                {
                    "event": "session_start",
                    "type": "command",
                    "command": "/bin/sh",
                    "args": ["-c", script, "sh", payloads.to_string_lossy()],
                },
                {
                    "event": "session_end",
                    "type": "command",
                    "command": "/bin/sh",
                    "args": ["-c", script, "sh", payloads.to_string_lossy()],
                },
            ]}
        })
        .to_string(),
    )
    .expect("the user config");

    let mock = Mock::start(vec![Reply {
        assert: Assert::default(),
        text: Some("hello from the model".to_owned()),
        tool_calls: Vec::new(),
        status: None,
        retry_after_s: None,
        delay_ms: 0,
        usage: None,
        ..Reply::default()
    }]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();
    let written = || {
        std::fs::read_to_string(&payloads)
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };

    surface.type_at("hello\r");
    surface.wait_for("hello from the model");
    surface.wait_until_idle();
    let deadline = Instant::now() + PATIENCE;
    while written().is_empty() {
        assert!(Instant::now() < deadline, "startup hook never wrote");
        std::thread::sleep(Duration::from_millis(20));
    }

    surface.type_at("/reload\r");
    surface.wait_for("Reloaded");
    surface.wait_for(SETTLED);
    let deadline = Instant::now() + PATIENCE;
    while written().len() < 2 {
        assert!(
            Instant::now() < deadline,
            "reload hook never wrote: {:?}",
            written()
        );
        std::thread::sleep(Duration::from_millis(20));
    }

    surface.type_at("/quit\r");
    assert_eq!(surface.wait_for_exit(), 0);
    let lines = written();
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert!(
        lines[0].contains(r#""hook_event_name":"session_start""#)
            && lines[0].contains(r#""source":"startup""#),
        "{lines:?}"
    );
    assert!(
        lines[1].contains(r#""hook_event_name":"session_start""#)
            && lines[1].contains(r#""source":"reload""#),
        "{lines:?}"
    );
    assert!(
        lines[2].contains(r#""hook_event_name":"session_end""#),
        "{lines:?}"
    );
    assert_eq!(mock.received(), 1, "only the first turn reached the model");
}

/// `/config` reads and writes the user config from the surface: a set is written
/// with the file's comments kept and says when it applies, a refused value
/// leaves the file alone, and an unset takes the key back out. None of it is a
/// model turn.
#[test]
fn config_reads_and_writes_the_user_file_from_the_surface() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    let config = scratch.path().join(".servo/config.json");
    std::fs::create_dir_all(config.parent().expect("a parent")).expect("a servo home");
    std::fs::write(&config, "{\n  // the person's own note\n}\n").expect("a config");
    let written = || std::fs::read_to_string(&config).expect("the user config");
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();

    // Each step waits for text no earlier step printed.
    surface.type_at("/config set tui.transcript_verbosity full\r");
    surface.wait_for("Saved tui.transcript_verbosity, for your next session");
    surface.wait_for(SETTLED);
    assert!(
        written().contains("\"transcript_verbosity\": \"full\""),
        "{}",
        written()
    );
    assert!(
        written().contains("// the person's own note"),
        "{}",
        written()
    );

    surface.type_at("/config set bash.default_timeout_s 45\r");
    surface.wait_for("Saved bash.default_timeout_s");
    surface.wait_for(SETTLED);

    surface.type_at("/config get bash.default_timeout_s\r");
    surface.wait_for("is set to 45");
    surface.wait_for(SETTLED);

    surface.type_at("/config set bash.max_timeout_s soon\r");
    surface.wait_for("whole number");
    surface.wait_for(SETTLED);
    assert!(!written().contains("soon"), "{}", written());

    surface.type_at("/config unset tui.transcript_verbosity\r");
    surface.wait_for("tui.transcript_verbosity is back to its default");
    surface.wait_for(SETTLED);
    assert!(!written().contains("transcript_verbosity"), "{}", written());

    surface.type_at("/quit\r");
    assert_eq!(surface.wait_for_exit(), 0);
    assert_eq!(mock.received(), 0, "config is a surface command");
}

/// The two pages: a plugin is found by its command, turned off after a question, and its
/// settings open on top and are changed there. All of it reaches the file and the session.
#[test]
fn the_plugin_and_config_pages_change_the_session_they_are_open_in() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    let config = scratch.path().join(".servo/config.json");
    std::fs::create_dir_all(config.parent().expect("a parent")).expect("a servo home");
    std::fs::write(&config, "{\n  // the person's own note\n}\n").expect("a config");
    let written = || std::fs::read_to_string(&config).expect("the user config");
    let mut surface = Surface::start_fixture(scratch.path(), &mock);
    surface.wait_until_ready();

    // `Enter` on a page this narrow shows the details first.
    surface.type_at("/plugin\r");
    surface.wait_for("Lets the model start other agents");
    surface.type_at("/fixture-thing\r");
    surface.wait_for("1 of 1");
    surface.type_at("\r");
    surface.wait_for("Servo, built in");
    surface.type_at("\r");
    surface.wait_for("Turn off hello?");
    surface.type_at("\u{1b}[B\r");
    surface.wait_for("hello is off");
    assert!(written().contains("\"disabled\": true"), "{}", written());
    surface.type_at("\r");
    surface.wait_for("hello is on");
    assert!(!written().contains("\"disabled\": true"), "{}", written());

    surface.press_until_gone("\u{1b}", "Plugins");
    surface.type_at("/plugin\r");
    surface.wait_for("Lets the model start other agents");
    surface.type_at("/worktree\r");
    surface.wait_for("1 of 1");
    surface.type_at("s");
    surface.wait_for("Settings of worktree");
    surface.wait_for("worktree.auto");
    surface.type_at("\r");
    surface.wait_for("Applies");
    surface.type_at("\r");
    surface.wait_for("Enter Choose");
    surface.type_at("\u{1b}[A\r");
    surface.wait_for("Saved worktree.auto");
    assert!(written().contains("\"auto\": true"), "{}", written());
    assert!(
        written().contains("// the person's own note"),
        "{}",
        written()
    );
    surface.type_at("u");
    surface.wait_for("worktree.auto is back to its default");
    assert!(!written().contains("\"auto\""), "{}", written());
    surface.press_until_gone("\u{1b}", "Settings of worktree");
    surface.wait_for("Plugins");
    surface.press_until_gone("\u{1b}", "Plugins");

    surface.type_at("/config\r");
    surface.wait_for("All settings");
    surface.type_at("/max_timeout_s\r");
    surface.wait_for("1 of 1");
    surface.type_at("\r");
    surface.wait_for("3600, the default");
    surface.type_at("\r");
    surface.wait_for("Enter Save");
    surface.type_at("x\r");
    surface.wait_for("This has to be a number");
    surface.type_at("\u{7f}\u{7f}\r");
    surface.wait_for("Saved bash.max_timeout_s");
    assert!(
        written().contains("\"max_timeout_s\": 360"),
        "{}",
        written()
    );

    surface.press_until_gone("\u{1b}", "Settings");
    surface.type_at("/quit\r");
    assert_eq!(surface.wait_for_exit(), 0);
    assert_eq!(mock.received(), 0, "neither page asks a model");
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
    surface.wait_until_ready();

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

/// A home whose provider key is in a keychain that is locked: the backend is a named
/// pipe, so a read blocks until [`unlock`] answers it, the way an unlock prompt does.
/// Gives back the pipe.
fn locked_keychain(home: &Path, mock: &Mock) -> std::path::PathBuf {
    let config = home.join(".servo/config.json");
    std::fs::create_dir_all(config.parent().expect("a parent")).expect("a servo home");
    std::fs::write(
        &config,
        format!(
            r#"{{"providers":{{"mock":{{"api":"chat_completions","base_url":"{}"}}}}}}"#,
            mock.base_url()
        ),
    )
    .expect("a config");
    let backend = home.join("secrets-backend.json");
    let made = std::process::Command::new("mkfifo")
        .arg(&backend)
        .status()
        .expect("mkfifo runs");
    assert!(made.success());
    backend
}

/// Answer the read a [`locked_keychain`] is holding, and every one after it: the pipe
/// is replaced by a plain file before the read it holds is let go, so a later read,
/// such as the title generator's, finds the keychain open.
fn unlock(backend: &Path) {
    let entries = r#"{"servo-agent/provider/mock":"sk-surface-e2e"}"#;
    let mut held = std::fs::OpenOptions::new()
        .write(true)
        .open(backend)
        .expect("the held read opens the pipe");
    let open = backend.with_extension("open");
    std::fs::write(&open, entries).expect("the open keychain");
    std::fs::rename(&open, backend).expect("it replaces the pipe");
    held.write_all(entries.as_bytes())
        .expect("the keychain answers");
}

/// A surface whose provider key is in `backend`, the keychain [`locked_keychain`] made.
fn start_locked(home: &Path, mock: &Mock, backend: &Path) -> Surface {
    Surface::start_env("servo-fixture", home, home, &[], mock, |command| {
        command.env("SERVO_SECRETS_TEST_BACKEND", backend);
        command.env_remove("SERVO_API_KEY_ENV");
    })
}

const KEYCHAIN_WAIT: &str = "Waiting for you to unlock the keychain";

/// A turn whose key is behind a locked keychain says so above the field, and goes on
/// once the keychain answers.
#[test]
fn a_turn_blocked_on_the_keychain_says_it_is_waiting() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![Reply {
        text: Some("unlocked now".to_owned()),
        ..Reply::default()
    }]);
    let backend = locked_keychain(scratch.path(), &mock);
    let mut surface = start_locked(scratch.path(), &mock, &backend);
    surface.wait_for(SETTLED);
    surface.type_at("hello\r");
    surface.wait_for(KEYCHAIN_WAIT);

    unlock(&backend);
    surface.wait_for("unlocked now");
    surface.wait_until_gone(KEYCHAIN_WAIT);

    surface.type_at("/quit\r");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// A home whose keychain is open, while another servo has the turn at it: gives back the
/// keychain, and the lock which that turn is.
fn keychain_of_another(home: &Path, mock: &Mock) -> (std::path::PathBuf, std::fs::File) {
    let backend = locked_keychain(home, mock);
    std::fs::remove_file(&backend).expect("no pipe");
    std::fs::write(
        &backend,
        r#"{"servo-agent/provider/mock":"sk-surface-e2e"}"#,
    )
    .expect("an open keychain");
    let lock = std::fs::File::create(home.join(".servo/secrets-index.lock")).expect("a lock file");
    lock.lock().expect("a free lock");
    (backend, lock)
}

/// The keychain can be held up by the prompt of another servo, whose lock is waited for.
/// That is a wait for the person all the same.
#[test]
fn a_turn_behind_the_keychain_prompt_of_another_servo_says_it_is_waiting() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![Reply {
        text: Some("my turn now".to_owned()),
        ..Reply::default()
    }]);
    let (backend, lock) = keychain_of_another(scratch.path(), &mock);
    let mut surface = start_locked(scratch.path(), &mock, &backend);
    surface.wait_for(SETTLED);
    surface.type_at("hello\r");
    surface.wait_for(KEYCHAIN_WAIT);

    drop(lock);
    surface.wait_for("my turn now");
    surface.wait_until_gone(KEYCHAIN_WAIT);

    surface.type_at("/quit\r");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// Nobody needs the key once the person has left, however they do, and whoever has the
/// keychain can keep it for hours.
#[test]
fn leaving_at_the_keychain_does_not_wait_for_it() {
    type Leave = fn(&mut Surface) -> i32;
    let leaves: [Leave; 2] = [
        |surface| {
            surface.type_at("/quit\r");
            surface.wait_for("Still running: 1 turn");
            surface.stop_and_leave()
        },
        |surface| {
            signal(surface, "-TERM");
            surface.wait_for_exit()
        },
    ];
    for leave in leaves {
        for ours in [false, true] {
            let scratch = tempfile::TempDir::new().expect("a scratch directory");
            let mock = Mock::start(Vec::new());
            let (backend, _lock) = match ours {
                true => (locked_keychain(scratch.path(), &mock), None),
                false => {
                    let (backend, lock) = keychain_of_another(scratch.path(), &mock);
                    (backend, Some(lock))
                }
            };
            end_with_the_terminal(scratch.path());
            let mut surface = start_locked(scratch.path(), &mock, &backend);
            surface.wait_for(SETTLED);
            surface.type_at("hello\r");
            surface.wait_for(KEYCHAIN_WAIT);
            assert_eq!(leave(&mut surface), 3, "our own prompt: {ours}");
            assert_eq!(mock.received(), 0);
        }
    }
}

/// The surface still reads keys while the keychain is locked: what is typed shows in
/// the field, and Ctrl-C stops the turn without a request being made. The message comes
/// back ahead of what was typed.
#[test]
fn a_turn_blocked_on_the_keychain_can_be_stopped() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    let backend = locked_keychain(scratch.path(), &mock);
    let mut surface = start_locked(scratch.path(), &mock, &backend);
    surface.wait_for(SETTLED);
    surface.type_at("hello\r");
    surface.wait_for(KEYCHAIN_WAIT);

    surface.type_at("/qu");
    surface.wait_for("/qu");
    // Keys are answered in order, so the turn has been told to stop once what was
    // typed after the Ctrl-C is in the field. The menu has had the word all along.
    surface.type_at("\u{3}it");
    surface.wait_for("\u{2502} hello");
    surface.wait_for("\u{2502} /quit");
    let shown = surface.screen.text();
    let row = |line: &str| shown.lines().position(|row| row.contains(line));
    assert_eq!(
        row("\u{2502} /quit"),
        row("\u{2502} hello").map(|row| row + 1)
    );

    unlock(&backend);
    surface.wait_until_gone(KEYCHAIN_WAIT);
    surface.wait_until_idle();
    surface.type_at("\u{3}");
    surface.wait_until_gone("\u{2502} hello");
    surface.type_at("/quit\r");
    surface.wait_for_exit();
    assert_eq!(mock.received(), 0, "a stopped turn asks nothing");
}

/// Nothing is written down before the key is known, so only the person has what was sent
/// meanwhile. Stopping the turn gives it back, and the prompt that still stands is the one
/// that serves the next message.
#[test]
fn lines_sent_while_the_keychain_is_locked_are_not_lost_when_the_turn_is_stopped() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![saying("answered")]);
    let backend = locked_keychain(scratch.path(), &mock);
    let mut surface = start_locked(scratch.path(), &mock, &backend);
    surface.wait_for(SETTLED);
    surface.type_at("hello\r");
    surface.wait_for(KEYCHAIN_WAIT);
    surface.type_at("queued words\u{1b}\r");
    surface.wait_for("queued words");
    surface.type_at("steered words\r");
    surface.wait_for("Steering Messages");

    surface.type_at("\u{3}");
    surface.wait_for("3 messages were not sent because you asked to stop");
    surface.wait_until_gone("Queued Messages");
    let shown = surface.screen.text();
    assert_eq!(shown.matches("not sent").count(), 1, "{shown}");
    let row = |line: &str| shown.lines().position(|row| row.contains(line));
    let first = row("\u{2502} hello").expect("it is back in the prompt");
    assert_eq!(row("\u{2502} queued words"), Some(first + 1), "{shown}");
    assert_eq!(row("\u{2502} steered words"), Some(first + 2), "{shown}");
    let log = session_log_with_children(scratch.path());
    assert!(!log.contains("words"), "{log}");

    unlock(&backend);
    surface.type_at("\r");
    surface.wait_for("answered");
    surface.wait_until_idle();
    assert_eq!(
        last_message(&mock.requests()[0]).1,
        "hello\nqueued words\nsteered words"
    );
    assert_eq!(mock.received(), 1);
    surface.type_at("/quit\r");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// A link in a reply is written as one a terminal can open, and reads as before.
#[test]
fn a_link_in_a_reply_is_written_as_a_terminal_link() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![saying(
        "Read [the guide](https://example.com/guide). It is open: **https://example.com/pull/271**",
    )]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();

    turn(
        &mut surface,
        "where is it",
        "the guide (https://example.com/guide)",
    );
    surface.wait_for_paint(";https://example.com/guide\u{1b}\\t\u{1b}]8;;\u{1b}\\");
    // An address written out is one too, in bold as well.
    surface.wait_for_paint(";https://example.com/pull/271\u{1b}\\h\u{1b}]8;;\u{1b}\\");

    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// The wheel moves whatever box is up: a page scrolls, and a picker's cursor moves.
#[test]
fn the_wheel_moves_a_page_and_a_picker() {
    // An SGR mouse report of a wheel notch towards the bottom, mid-screen.
    const NOTCH_DOWN: &str = "\x1b[<65;40;12M";
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();

    surface.type_at("/changelog\r");
    surface.wait_for_mark(&format!("● {}", env!("CARGO_PKG_VERSION")));
    // Enough to reach the oldest release, in fewer than the 1024 bytes crossterm
    // reads at once: what is left over a read waits for the next byte to arrive.
    surface.type_at(&NOTCH_DOWN.repeat(60));
    surface.wait_for_mark("0.1.0");
    surface.type_at("\u{1b}");
    surface.wait_until_gone("╭ Changelog ");

    // The list opens on the theme in use, `auto`, and one notch is one row.
    surface.type_at("/theme\r");
    surface.wait_for("Enter Choose");
    surface.type_at(&NOTCH_DOWN.repeat(2));
    surface.take_the_row("The theme is now light");
    let config = std::fs::read_to_string(scratch.path().join(".servo/config.json"))
        .expect("the theme was saved");
    assert!(config.contains("\"light\""), "{config}");

    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// From the space after `/fork` its turns are listed, and `Enter` takes one that was moved
/// to and then runs the line.
#[test]
fn a_turn_to_fork_is_chosen_from_the_list_under_the_prompt() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![saying("one is done"), saying("two is done")]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();
    for (line, reply) in [("plant it\r", "one is done"), ("water it\r", "two is done")] {
        surface.type_at(line);
        surface.wait_for(reply);
        surface.wait_until_idle();
    }

    surface.type_at("/fork ");
    surface.wait_for("2  water it");
    surface.wait_for("1  plant it");
    surface.type_at("\u{1b}[B\u{1b}[B\r");
    surface.wait_for("/fork 1");
    surface.type_at("\r");
    surface.wait_for("Forked at turn 1. This is the copy");
    surface.wait_until_idle();

    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
}

/// Past a command's name the command offers what can follow: `Tab` takes a row,
/// and `Enter` runs the line as typed.
#[test]
fn a_commands_arguments_are_completed_as_they_are_typed() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();

    // `renam` begins `rename`. A line no row begins with would only complete if Tab
    // landed before its own, empty answer replaced the rows for a shorter one.
    surface.type_at("/help renam");
    surface.wait_for("/help renam");
    surface.wait_for("Arguments");
    surface.type_at("\t");
    surface.wait_for("/help rename");
    surface.wait_until_gone("Arguments");
    surface.type_at("\r");
    surface.wait_for("Names this session for");
    surface.wait_for(SETTLED);

    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
    assert_eq!(mock.received(), 0, "completing asks the model nothing");
}

/// `/inspect` lists every step of the session, opens what became of one, its records and
/// the request it came from, and backs out a step at a time. Like any page it
/// spends no turn, and it answers a session that has not said anything yet.
#[test]
fn inspect_lists_the_steps_and_opens_what_is_behind_one() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![running("echo from-the-tool"), saying("all done")]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();

    // Nothing is committed yet, so there is nothing to look through and no page.
    surface.type_at("/inspect\r");
    surface.wait_for("This session has no messages yet");
    surface.wait_for(SETTLED);

    turn(&mut surface, "run it", "all done");
    let spent = mock.received();
    assert_eq!(spent, 2, "the command's turn took two requests");

    // One message, with the command it ran and the reply under it. The page opens on the
    // last step.
    surface.type_at("/inspect\r");
    surface.wait_for("Inspect · 1 message · ");
    surface.wait_for("System prompt");
    surface.wait_for("run it");
    surface.wait_for("all done");
    surface.wait_for("Esc Close");

    // The next view has only the command.
    surface.type_at("\t");
    surface.type_at("\r");
    surface.wait_for("$ echo from-the-tool");
    surface.wait_for("Worked");
    surface.wait_for("Esc Back");

    // Its records are laid out, and then are the lines of the log.
    surface.type_at("r");
    surface.wait_for("› Records");
    surface.wait_for("model.request");
    surface.type_at("\u{1b}[F");
    surface.wait_for("tool.finished");
    surface.type_at("r");
    surface.wait_for("› Exact lines");
    surface.wait_for(r#""type":"model.request""#);
    surface.type_at("r");

    // What the model was sent for it can be shown to be what was sent.
    surface.type_at("m");
    surface.wait_for("› Sent to the model");
    surface.wait_for("matches the hash");
    surface.type_at("r");
    surface.wait_for("› Exact body");
    surface.type_at("m");

    // Esc goes back to the list, and the next one closes the page.
    surface.type_at("\u{1b}");
    surface.wait_until_gone("Esc Back");
    surface.wait_for("Esc Close");
    surface.type_at("\u{1b}");
    surface.wait_for(SETTLED);
    surface.wait_until_gone("Inspect · 1 message");
    assert_eq!(mock.received(), spent, "a page spends no turn");

    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// `/changelog` opens on the release that runs, goes into one, and finds a change of the
/// first release from there. The notes are the binary's own, and no turn is spent.
#[test]
fn changelog_has_every_release_and_finds_a_change_in_any() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();

    surface.type_at("/changelog\r");
    surface.wait_for_mark(&format!("● {}", env!("CARGO_PKG_VERSION")));
    surface.wait_for("Esc Close");
    // The oldest release is there too, however many no longer fit on the screen.
    surface.type_at("\u{1b}[F");
    surface.wait_for_mark("0.1.0");
    surface.type_at("\u{1b}[H");
    surface.wait_for_mark(&format!("● {}", env!("CARGO_PKG_VERSION")));
    surface.type_at("\r");
    surface.wait_for(&format!("╭ Changelog › {} ─", env!("CARGO_PKG_VERSION")));
    surface.wait_for("Esc Back");
    surface.type_at("\u{1b}");
    surface.wait_for("Esc Close");

    surface.type_at("/canonical servo-owned\r");
    surface.wait_for("0.1.0: Added");
    surface.type_at("\u{1b}");
    surface.wait_until_gone("0.1.0: Added");
    surface.wait_for_mark("0.1.0");
    surface.wait_for("Esc Close");
    surface.type_at("\u{1b}");
    surface.wait_for(SETTLED);
    surface.wait_until_gone("╭ Changelog ");
    assert_eq!(mock.received(), 0, "a page spends no turn");

    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// A page opens over a turn that is running, and the turn goes on behind it: nothing
/// it commits while the page is up is lost, and what it said is on screen when the
/// page closes.
#[test]
fn a_page_opens_over_a_running_turn_and_the_turn_finishes_behind_it() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![running("sleep 2"), saying("finished behind the page")]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();

    surface.type_at("start the build\r");
    surface.wait_for("Executing");
    surface.type_at("/inspect\r");
    surface.wait_for("Inspect · 1 message");
    // The command is still running when the page opens. Wait until the turn has had
    // time to finish and ask the model again, with the page still up.
    let deadline = Instant::now() + PATIENCE;
    while mock.received() < 2 {
        assert!(
            Instant::now() < deadline,
            "the turn never reached its answer"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        !surface.screen.text().contains("finished behind the page"),
        "the conversation behind a page is not redrawn:\n{}",
        surface.screen.text()
    );

    surface.type_at("\u{1b}");
    surface.wait_for("finished behind the page");
    surface.wait_for(SETTLED);

    // The records of the turn that ran behind the page are all there.
    surface.type_at("/inspect\r");
    surface.wait_for("Inspect · 1 message");
    surface.wait_for("finished behind the page");
    surface.type_at("\t");
    surface.type_at("\r");
    surface.wait_for("$ sleep 2");
    surface.type_at("\u{1b}");
    surface.wait_for("Esc Close");
    surface.type_at("\u{1b}");
    // The status row stays visible under a page, so `SETTLED` alone would let
    // the interrupt below reach the page and close it instead of quitting.
    surface.wait_until_gone("Inspect · 1 message");
    surface.wait_for(SETTLED);
    surface.wait_until_idle();

    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// `/help` is answered from the registry, so what it lists is what can be typed,
/// including the commands other plugins contributed, and choosing one writes it in the
/// prompt and runs nothing.
#[test]
fn help_lists_the_commands_this_build_has_and_writes_the_one_chosen() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let agents = scratch.path().join(".servo/agents");
    std::fs::create_dir_all(&agents).expect("an agents directory");
    std::fs::write(
        agents.join("checker.md"),
        "---\nname: checker\ndescription: Checks the work.\n---\n\nCheck it twice.\n",
    )
    .expect("an agent file");
    let workflow = scratch.path().join(".servo/workflows/tidy-cart");
    std::fs::create_dir_all(&workflow).expect("a workflow directory");
    std::fs::write(
        workflow.join("WORKFLOW.md"),
        "---\nname: tidy-cart\ndescription: Tidy the cart.\n---\n\n# Sweep\n\nSweep it.\n",
    )
    .expect("a workflow file");
    let mock = Mock::start(Vec::new());
    let mut surface = Surface::start_fixture(scratch.path(), &mock);
    surface.wait_until_ready();

    surface.type_at("/help\r");
    // The topics, each with its commands.
    surface.wait_for("Files and git");
    surface.wait_for("/worktree");

    // The edge is part of the count, for the whole list can have 41.
    let one = "\u{2570} 1 found";
    // A search finds what a plugin of this build added, which names no topic.
    surface.type_at("/fixture-thing");
    surface.wait_for(one);
    surface.wait_for_mark("/fixture-thing");
    surface.type_at("\u{1b}");
    surface.wait_until_gone(one);

    // A workflow is a command of its own and one that `/workflows` lists, and is there once.
    surface.type_at("/tidy-cart");
    surface.wait_for(one);
    surface.wait_for_mark("/tidy-cart");
    surface.type_at("\u{1b}");
    surface.wait_until_gone(one);

    // An agent of the person's own shows its instructions, and is written ready for a task.
    surface.type_at("/checker");
    surface.wait_for(one);
    surface.take_the_row("Check it twice.");
    surface.type_at("\r");
    surface.wait_until_gone("Check it twice.");
    surface.wait_for("/agents start --agent checker");
    surface.wait_until_gone("Opening help");
    assert_eq!(mock.received(), 0, "help is answered by the surface");

    // The first takes the line away, and the second leaves.
    surface.type_at("\u{3}");
    surface.wait_until_gone("/agents start");
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// `/help <skill>` names the skill's metadata and its reference files, and
/// `/help <command> <subcommand>` reaches a nested command with or without its
/// slashes.
#[test]
fn help_explains_a_skill_and_a_nested_command_by_path() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let dir = scratch.path().join(".servo/skills/fix");
    std::fs::create_dir_all(dir.join("references")).expect("a references directory");
    std::fs::write(
        dir.join("SKILL.md"),
        "---\nname: fix\ndescription: Fix a bug.\nargument-hint: [issue-number]\ndisable-model-invocation: true\n---\n\nBody of fix.\n",
    )
    .expect("a skill file");
    std::fs::write(dir.join("references/guide.md"), "guide\n").expect("a reference file");
    let mock = Mock::start(Vec::new());
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();

    surface.type_at("/help fix\r");
    surface.wait_for("Scope: global");
    surface.wait_for("Argument hint: [issue-number]");
    surface.wait_for("Invocation: you only; the model cannot invoke it");
    let skill = surface.screen.text();
    assert!(skill.contains("Reference files"), "{skill}");
    assert!(
        skill.contains("./references/guide.md"),
        "the reference file is listed: {skill}"
    );
    assert_eq!(mock.received(), 0, "help is answered by the surface");

    surface.type_at("/help jobs\r");
    surface.wait_for("Subcommands");
    surface.wait_for("/jobs kill <id>");
    surface.wait_for(SETTLED);

    surface.type_at("/help /jobs list\r");
    surface.wait_for("Prints them as a table");
    surface.wait_for(SETTLED);

    surface.type_at("/help jobs kill\r");
    surface.wait_for("Stops the job with the given id.");
    assert_eq!(mock.received(), 0, "help is answered by the surface");

    surface.type_at("\u{3}\u{3}");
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
        ..Reply::default()
    }]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();

    surface.type_at("/new\r");
    surface.wait_for(SETTLED);
    // The first Enter finishes the name, the second runs it.
    surface.type_at("/he\r\r");
    surface.wait_for("Background work");
    surface.wait_for("/mcp");
    surface.press_until_gone("\u{1b}", "Background work");
    surface.wait_for(SETTLED);

    surface.type_at("\u{3}\u{3}");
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

/// The frontend is up before the project's config is read, so what is wrong with it is
/// said by the command line, once the terminal is the person's again.
#[test]
fn a_project_config_that_does_not_load_is_said_in_the_persons_own_terminal() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let home = scratch.path().join("home");
    let project = scratch.path().join("project");
    for directory in [&home, &project] {
        std::fs::create_dir_all(directory).expect("a directory");
    }
    std::fs::write(project.join(".servo.json"), "{ this is not json").expect("a project config");
    let mock = Mock::start(Vec::new());

    let mut surface = Surface::start_in(&project, &home, &[], &mock);

    assert_eq!(surface.wait_for_exit(), 2);
    let printed = surface.printed();
    let said = left_behind(&mut surface);
    assert!(!surface.screen.alternate(), "it wrote:\n{}", surface.raw);
    // The path in this line can be wider than the screen.
    assert!(said.contains("is not valid JSON"), "{printed}");
    let hint = printed.lines().find(|line| line.starts_with("Hint:"));
    assert!(
        hint.is_some_and(|hint| hint.contains("fix the syntax")),
        "the way to fix it is a line of its own:\n{printed}"
    );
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
    surface.wait_for("Esc Decline");
    assert!(
        !surface.screen.text().contains(SETTLED) && !surface.screen.text().contains("❯"),
        "the prompt inbox is replaced, not shown beside the question: {}",
        surface.screen.text()
    );
    surface.trust_the_project();
    surface.wait_until_ready();
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);

    let trust = std::fs::read_to_string(home.join(".servo/trust.json")).expect("a trust store");
    let value: serde_json::Value = serde_json::from_str(&trust).expect("json");
    assert_eq!(value["version"], 2);
    let root = project.canonicalize().expect("canonical project");
    assert_eq!(
        value["trusted"][0]["root"],
        root.to_string_lossy().as_ref(),
        "{trust}"
    );
    let digest = value["trusted"][0]["content_sha256"]
        .as_str()
        .expect("a content digest");
    assert_eq!(digest.len(), 64, "{trust}");
    assert!(
        digest
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)),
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
    surface.trust_the_project();
    surface.wait_until_ready();
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);

    let trust = std::fs::read_to_string(home.join(".servo/trust.json")).expect("a trust store");
    let value: serde_json::Value = serde_json::from_str(&trust).expect("json");
    assert_eq!(value["version"], 2);
    let root = project.canonicalize().expect("canonical project");
    assert_eq!(value["trusted"][0]["root"], root.to_string_lossy().as_ref());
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
    surface.trust_the_project();
    surface.wait_until_ready();
    assert!(
        surface.screen.alternate(),
        "the session starts on the same alternate screen"
    );
    assert_eq!(
        surface.screen.alternate_switches(),
        switches,
        "the surface left and re-entered the alternate screen between the question and the session"
    );
    surface.type_at("\u{3}\u{3}");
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
    surface.trust_the_project();
    surface.wait_until_ready();
    surface.type_at("\u{3}\u{3}");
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
    surface.wait_for("Decline and quit");
    surface.type_at("\u{1b}");
    assert_eq!(surface.wait_for_exit(), 0);
    let project = project.canonicalize().expect("a canonical project");
    assert_eq!(
        left_behind(&mut surface).trim_end(),
        format!(
            "servo quit because project {} is not trusted; run servo trust grant there to trust it",
            project.display()
        )
    );
    assert!(
        !home.join(".servo/trust.json").exists(),
        "declining must not write the trust store"
    );
}

/// The question can come up in the middle of a line. What is typed then grants nothing,
/// however long the question has stood, and the question stays for a person to answer.
#[test]
fn a_line_typed_at_the_trust_question_grants_nothing() {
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
    surface.type_at("fix the json parser\r");
    surface.settle(Duration::from_millis(700));
    surface.type_at("fix the json parser\r");
    // Keys are read in order, so a mark on the first choice says that the line before
    // the arrow was read, and that it had marked nothing.
    surface.mark_trust();
    assert!(
        surface.screen.text().contains("Trust this project"),
        "the question is still up:\n{}",
        surface.screen.text()
    );
    assert!(
        !home.join(".servo/trust.json").exists(),
        "a typed line must not write the trust store"
    );

    surface.type_at("\u{1b}");
    assert_eq!(surface.wait_for_exit(), 0);
    assert!(!home.join(".servo/trust.json").exists());
    assert_eq!(mock.received(), 0, "the line was sent to nobody");
}

/// A terminal can take long to say what it can do, or never say it, and no key is read
/// until then. What was typed before the surface read any grants nothing, however long
/// the question has stood by the time it does.
#[test]
fn keys_typed_before_a_slow_terminal_is_read_grant_nothing() {
    for terminal in [
        Terminal::Late(Duration::from_millis(1500)),
        Terminal::Silent,
    ] {
        let scratch = tempfile::TempDir::new().expect("a scratch directory");
        let home = scratch.path().join("home");
        let project = scratch.path().join("project");
        for directory in [&home, &project] {
            std::fs::create_dir_all(directory).expect("a directory");
        }
        std::fs::create_dir_all(project.join(".git")).expect("a git directory");
        let mock = Mock::start(Vec::new());

        let mut surface = Surface::launch("servo", &project, &home, &[], &mock, |_| {}, terminal);
        surface.wait_for("Trust this project");
        // Down, as for a completion list or the history, and Enter.
        surface.type_at("\u{1b}[B\r");
        // Past the two seconds a terminal that says nothing is given.
        surface.settle(Duration::from_secs(3));
        assert!(
            !home.join(".servo/trust.json").exists(),
            "keys typed ahead must not write the trust store"
        );
        assert!(
            surface.screen.text().contains("Trust this project"),
            "the question is still up:\n{}",
            surface.screen.text()
        );

        surface.trust_the_project();
        surface.wait_until_ready();
        assert!(home.join(".servo/trust.json").exists());
        surface.type_at("\u{3}\u{3}");
        assert_eq!(surface.wait_for_exit(), 0);
    }
}

/// A picker can be moved with letters a person gave it, and this question cannot: they
/// are what a line is typed with. The arrows still answer it.
#[test]
fn the_trust_question_takes_no_letter_a_person_gave_the_picker() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let home = scratch.path().join("home");
    let project = scratch.path().join("project");
    for directory in [&home, &project] {
        std::fs::create_dir_all(directory).expect("a directory");
    }
    std::fs::create_dir_all(project.join(".git")).expect("a git directory");
    std::fs::write(project.join(".servo.json"), r#"{"secrets": {}}"#).expect("a project config");
    write_keybinds(&home, r#"{ "picker": { "next": "n", "previous": "p" } }"#);
    let mock = Mock::start(Vec::new());

    let mut surface = Surface::start_in(&project, &home, &[], &mock);
    surface.wait_for("Trust this project and load its config?");
    surface.wait_for("Press \u{2191} or \u{2193} to choose, then Enter");
    surface.settle(Duration::from_millis(700));
    surface.type_at("n\r");
    surface.mark_trust();
    assert!(
        !home.join(".servo/trust.json").exists(),
        "`n` marked nothing for Enter to take"
    );
    surface.type_at("\r");
    surface.wait_until_ready();
    assert!(home.join(".servo/trust.json").exists());
    // The first takes the letter out of the prompt, where it went, and the second leaves.
    surface.type_at("\u{3}\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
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
    surface.wait_for("Decline and open without its config");
    surface.type_at("\u{1b}");
    surface.wait_until_ready();
    surface.wait_for("skipped config");
    surface.wait_for("run servo trust grant");
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
    assert!(
        !home.join(".servo/trust.json").exists(),
        "declining must not write the trust store"
    );
}

/// Lines sent ahead of the trust question were written for a project that has its
/// config. Declining leaves the surface running without it, so none of them go: the
/// words are back in the prompt, and the command is in the history, where it cannot be
/// run together with them.
#[test]
fn lines_sent_before_a_project_is_declined_come_back_and_nothing_runs() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let home = scratch.path().join("home");
    let project = scratch.path().join("project");
    for directory in [&home, &project.join(".git")] {
        std::fs::create_dir_all(directory).expect("a directory");
    }
    let lookup = Unsettled::at(&home);
    std::fs::write(
        home.join(".servo/config.json"),
        r#"{"trust": {"deny_behavior": "no_config"}}"#,
    )
    .expect("a user config");
    std::fs::write(project.join(".servo.json"), r#"{"secrets": {}}"#).expect("a project config");
    let mock = Mock::start(vec![saying("understood")]);

    let mut surface = Surface::start_in(&project, &home, &[], &mock);
    let pipe = lookup.asked();
    surface.wait_for(SETTLED);
    surface.type_at("!touch ran-unasked\r");
    surface.wait_for("!touch ran-unasked");
    surface.type_at("explain this\r");
    surface.wait_for("explain this");
    lookup.settle(pipe);
    surface.wait_for("Trust this project and load its config?");
    surface.type_at("\u{1b}");
    surface.wait_until_ready();
    surface.wait_for("1 command was not run");
    surface.settle(Duration::from_millis(500));
    assert_eq!(mock.received(), 0, "nothing was sent");
    assert!(!project.join("ran-unasked").exists(), "nothing ran");

    // The words go when the person says so, and the command is there to be asked for.
    surface.type_at("\r");
    surface.wait_for("understood");
    surface.wait_until_idle();
    surface.type_at("\u{1b}[A\u{1b}[A");
    surface.wait_for("!touch ran-unasked");
    assert!(!project.join("ran-unasked").exists(), "recalled, not run");
    assert_eq!(mock.received(), 1);

    surface.type_at("\u{3}\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// A session that will not open leaves no prompt to give lines back to. They go to the
/// input history in the order they were typed, unsent, the terminal says so next to why
/// there is no session, and Up finds them the next time.
#[test]
fn lines_sent_before_a_start_that_fails_or_is_declined_are_recalled_the_next_time() {
    for (name, exit, because) in [("failed", 2, "sessions"), ("declined", 0, "is not trusted")] {
        let scratch = tempfile::TempDir::new().expect("a scratch directory");
        let home = scratch.path().join("home");
        let project = scratch.path().join("project");
        for directory in [&home, &project.join(".git")] {
            std::fs::create_dir_all(directory).expect("a directory");
        }
        let lookup = Unsettled::at(&home);
        // No session can be made where a file is in the way of them all.
        let sessions = home.join(".servo/sessions");
        std::fs::write(&sessions, "").expect("a file in the way");
        let mock = Mock::start(Vec::new());

        let mut surface = Surface::start_in(&project, &home, &[], &mock);
        let pipe = lookup.asked();
        surface.wait_for(SETTLED);
        for line in ["explain this", "!touch ran-unasked"] {
            surface.type_at(line);
            surface.type_at("\r");
            surface.wait_for(line);
        }
        surface.type_at("half a thought");
        surface.wait_for("half a thought");
        lookup.settle(pipe);
        surface.wait_for("Trust this project");
        match name {
            "declined" => surface.type_at("\u{1b}"),
            _ => surface.trust_the_project(),
        }
        assert_eq!(surface.wait_for_exit(), exit, "{name}");

        let said = left_behind(&mut surface);
        let (kept, why) = said.split_once('\n').expect("two lines");
        assert_eq!(
            kept.trim_end(),
            "servo kept 2 unsent lines in input history; \
             Up brings them back the next time it opens",
            "{name}"
        );
        assert!(why.contains(because), "{name}: {why}");
        assert_eq!(
            std::fs::read_to_string(home.join(".servo/history")).expect("a history"),
            "explain this\n!touch ran-unasked\n",
            "{name}: in the order they were typed, without the draft"
        );
        let held: Vec<_> = std::fs::read_dir(&project)
            .expect("the project")
            .map(|entry| entry.expect("an entry").file_name())
            .collect();
        assert_eq!(held, [".git"], "{name}: nothing is written in the project");

        std::fs::remove_file(&sessions).expect("out of the way");
        let mut surface = Surface::start_in(&project, &home, &[], &mock);
        if name == "declined" {
            surface.trust_the_project();
        }
        surface.wait_until_ready();
        surface.type_at("\u{1b}[A");
        surface.wait_for("!touch ran-unasked");
        surface.type_at("\u{1b}[A");
        surface.wait_for("explain this");
        leave_from(&mut surface, 0);
        assert_eq!(mock.received(), 0, "{name}");
        assert!(!project.join("ran-unasked").exists(), "{name}");
    }
}

/// A surface on a trusted project that took as long to look up as it took to send
/// `lines`, which wait for it. The project is `scratch/project`.
fn sent_early(scratch: &Path, mock: &Mock, lines: &[&str]) -> Surface {
    let home = scratch.join("home");
    let project = scratch.join("project");
    for directory in [&home, &project.join(".git")] {
        std::fs::create_dir_all(directory).expect("a directory");
    }
    headless(&project, &home, mock, &["trust", "grant"], "");
    let store = home.join(".servo/trust.json");
    let trusted = std::fs::read_to_string(&store).expect("the grant is stored");
    std::fs::remove_file(&store).expect("the store makes way for a pipe");
    let lookup = Unsettled::at(&home);
    let mut surface = Surface::start_in(&project, &home, &[], mock);
    let pipe = lookup.asked();
    surface.wait_for(SETTLED);
    for (ahead, line) in lines.iter().enumerate() {
        surface.type_at(&format!("{line}\r"));
        // The dock shows two lines and counts the rest.
        match ahead {
            0 | 1 => surface.wait_for(&format!("\u{25c6}  {line}")),
            _ => surface.wait_for(&format!("+ {} more", ahead - 1)),
        }
    }
    lookup.settle_as(pipe, &trusted);
    surface
}

/// Wait for a command of the surface's to make `file`.
fn made(surface: &mut Surface, file: &Path) {
    let deadline = Instant::now() + PATIENCE;
    while !file.exists() {
        assert!(
            Instant::now() < deadline,
            "{} was never made:\n{}",
            file.display(),
            surface.screen.text()
        );
        surface.settle(Duration::from_millis(20));
    }
}

const TWO_KEPT: &str = "2 commands were not run";

/// Leave a surface whose prompt is empty or holds a line, which exits as its last turn
/// ended: `code`.
fn leave_from(surface: &mut Surface, code: i32) {
    surface.type_at("\u{3}\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), code);
}

#[test]
fn held_lines_behind_work_that_succeeds_run_in_order() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let project = scratch.path().join("project");
    let mock = Mock::start(vec![saying("understood")]);

    let lines = ["!touch first", "say it", "!touch last"];
    let mut surface = sent_early(scratch.path(), &mock, &lines);
    surface.wait_for("understood");
    made(&mut surface, &project.join("last"));
    assert!(project.join("first").exists());
    assert_eq!(mock.received(), 1);
    surface.wait_until_idle();
    leave_from(&mut surface, 0);
}

#[test]
fn held_commands_behind_a_cancelled_command_do_not_run() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let project = scratch.path().join("project");
    let mock = Mock::start(Vec::new());

    let lines = ["!touch started; sleep 30", "!touch one", "!touch two"];
    let mut surface = sent_early(scratch.path(), &mock, &lines);
    made(&mut surface, &project.join("started"));
    surface.type_at("\u{3}");
    surface.wait_for(TWO_KEPT);
    surface.settle(Duration::from_millis(500));
    assert!(!project.join("one").exists(), "nothing behind it ran");
    assert!(!project.join("two").exists(), "nothing behind it ran");
    leave_from(&mut surface, 0);
}

#[test]
fn a_held_command_that_exits_non_zero_holds_commands_and_sends_words() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let project = scratch.path().join("project");
    let mock = Mock::start(vec![saying("understood")]);

    let lines = ["!exit 101", "!touch one", "explain it", "!touch two"];
    let mut surface = sent_early(scratch.path(), &mock, &lines);
    surface.wait_for("understood");
    surface.wait_for(TWO_KEPT);
    surface.wait_until_idle();
    surface.settle(Duration::from_millis(500));
    assert!(!project.join("one").exists(), "held back for good");
    assert!(
        !project.join("two").exists(),
        "a turn that went well between"
    );
    assert_eq!(mock.received(), 1, "the words went");
    leave_from(&mut surface, 0);
}

#[test]
fn held_commands_behind_an_interrupted_turn_do_not_run() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let project = scratch.path().join("project");
    let mock = Mock::start(vec![Reply {
        delay_ms: 30_000,
        ..saying("late")
    }]);

    let lines = ["take your time", "!touch one", "!touch two"];
    let mut surface = sent_early(scratch.path(), &mock, &lines);
    let deadline = Instant::now() + PATIENCE;
    while mock.received() == 0 {
        assert!(Instant::now() < deadline, "{}", surface.screen.text());
        surface.settle(Duration::from_millis(20));
    }
    assert!(!project.join("one").exists(), "the turn is running");
    surface.type_at("\u{1b}");
    surface.wait_for(TWO_KEPT);
    surface.settle(Duration::from_millis(500));
    assert!(!project.join("one").exists(), "nothing behind it ran");
    assert!(!project.join("two").exists(), "nothing behind it ran");
    leave_from(&mut surface, 3);
}

#[test]
fn held_commands_behind_a_failed_turn_do_not_run() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let project = scratch.path().join("project");
    let mock = Mock::start(vec![Reply {
        status: Some(400),
        ..Reply::default()
    }]);

    let lines = ["hello there", "!touch one", "!touch two"];
    let mut surface = sent_early(scratch.path(), &mock, &lines);
    surface.wait_for(TWO_KEPT);
    surface.settle(Duration::from_millis(500));
    assert!(!project.join("one").exists(), "nothing behind it ran");
    assert!(!project.join("two").exists(), "nothing behind it ran");
    leave_from(&mut surface, 1);
}

/// The commands that act on the session are a plugin's, so what they say of their own work
/// is all the surface has to go on. Each of these answers with a word and holds the next.
#[test]
fn held_lines_behind_session_commands_that_did_their_work_are_sent() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![saying("understood"), saying("done with that")]);

    let lines = [
        "hello there",
        "/rename parser",
        "/model mock/scenario",
        "/effort",
        "say it",
    ];
    let mut surface = sent_early(scratch.path(), &mock, &lines);
    surface.wait_for("done with that");
    let sent = last_message(&mock.requests()[1]);
    assert_eq!(sent.1, "say it", "it went once every command had said so");
    surface.wait_until_idle();
    leave_from(&mut surface, 0);
}

/// Each refusal is `Ok` with a word, which is no sign that the work was done.
#[test]
fn a_held_line_behind_a_session_command_that_refused_comes_back() {
    for (line, said) in [
        ("/rename parser", "could not be renamed"),
        ("/effort enormous", "could not be set to enormous"),
        ("/fork", "This session has no finished turn to fork"),
        ("/jobs kill 9", "unknown background job 9"),
    ] {
        let scratch = tempfile::TempDir::new().expect("a scratch directory");
        // Only a listed level can be told from one the endpoint may take.
        let config = scratch.path().join("home/.servo");
        std::fs::create_dir_all(&config).expect("a config directory");
        std::fs::write(
            config.join("config.json"),
            r#"{"providers": {"mock": {"capabilities": {"reasoning": {"efforts": ["low"]}}}}}"#,
        )
        .expect("a config");
        let mock = Mock::start(Vec::new());
        let mut surface = sent_early(scratch.path(), &mock, &[line, "say it"]);
        surface.wait_for(said);
        surface.wait_for("1 message was not sent");
        surface.settle(Duration::from_millis(500));
        assert_eq!(mock.received(), 0, "{line}:\n{}", surface.screen.text());
        leave_from(&mut surface, 0);
    }
}

/// A repository with one commit, at the place [`sent_early`] opens as its project.
fn committed_project(scratch: &Path) -> PathBuf {
    let project = scratch.join("project");
    std::fs::create_dir_all(&project).expect("a directory");
    git_in(&project, &["init", "--quiet", "--initial-branch=main"]);
    std::fs::write(project.join("README"), "hello\n").expect("a file");
    git_in(&project, &["add", "README"]);
    git_in(&project, &["commit", "--quiet", "-m", "first"]);
    project
}

/// A prompt written for the branch goes to the model once the checkout is on it.
#[test]
fn a_held_prompt_behind_a_branch_switch_is_sent_on_the_new_branch() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let project = committed_project(scratch.path());
    let mock = Mock::start(vec![running("git branch --show-current"), saying("done")]);

    let lines = ["/branch feature", "say where you are"];
    let mut surface = sent_early(scratch.path(), &mock, &lines);
    surface.wait_for("Switched to new branch");
    surface.wait_for("done");
    let requests = mock.requests();
    assert_eq!(last_message(&requests[0]).1, "say where you are");
    let answered = last_message(&requests[1]).1;
    assert!(answered.contains("feature"), "{answered}");
    assert_eq!(
        git_in(&project, &["branch", "--show-current"]).trim(),
        "feature"
    );
    surface.wait_until_idle();
    leave_from(&mut surface, 0);
}

/// `/undo` asks before it restores anything, so what it prints afterwards is no sign by
/// itself. The prompt behind it goes out once the files are back, and comes back when
/// they were kept.
#[test]
fn a_held_prompt_behind_an_undo_is_sent_once_the_files_are_back() {
    // The question starts on `Keep`, with `Restore` under it.
    let down = "\u{1b}[B";
    for restored in [false, true] {
        let scratch = tempfile::TempDir::new().expect("a scratch directory");
        let project = committed_project(scratch.path());
        let mock = Mock::start(vec![
            running("printf 'changed\\n' > README"),
            saying("the readme is edited"),
            saying("the second attempt"),
        ]);

        let lines = ["edit the readme", "/undo", "try another way"];
        let mut surface = sent_early(scratch.path(), &mock, &lines);
        surface.wait_for("\u{201c}edit the readme\u{201d}");
        surface.press_until("r", "before this change?");
        if restored {
            surface.type_at(down);
        }
        surface.press_until_gone("\r", "before this change?");
        if !restored {
            surface.type_at("\u{1b}");
        }
        let readme = || std::fs::read_to_string(project.join("README")).expect("the file");
        if restored {
            surface.wait_for("the second attempt");
            let request = &mock.requests()[2];
            assert_eq!(
                told(request, "user").last().expect("a line"),
                "try another way"
            );
            let (role, note) = last_message(request);
            assert_eq!(role, "developer");
            assert!(note.starts_with("The user ran /undo"), "{note}");
            assert_eq!(readme(), "hello\n");
        } else {
            surface.wait_for("1 message was not sent");
            surface.settle(Duration::from_millis(500));
            assert_eq!(mock.received(), 2, "{}", surface.screen.text());
            assert_eq!(readme(), "changed\n");
        }
        surface.wait_until_idle();
        leave_from(&mut surface, 0);
    }
}

/// Lines can come back while the person is writing the next one and has gone to look at
/// what they sent before. What they were writing is kept, under what came back.
#[test]
fn a_draft_is_kept_under_lines_that_come_back_during_a_walk_through_the_history() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![
        Reply {
            status: Some(400),
            delay_ms: 3_000,
            ..Reply::default()
        },
        saying("understood"),
    ]);

    let lines = ["hello there", "explain more", "!touch one"];
    let mut surface = sent_early(scratch.path(), &mock, &lines);
    let deadline = Instant::now() + PATIENCE;
    while mock.received() == 0 {
        assert!(Instant::now() < deadline, "{}", surface.screen.text());
        surface.settle(Duration::from_millis(20));
    }
    surface.type_at("half a thought");
    surface.wait_for("half a thought");
    surface.type_at("\u{1b}[A");
    surface.wait_until_gone("half a thought");
    surface.wait_for("1 command was not run");
    surface.type_at("\r");
    surface.wait_for("understood");
    surface.wait_until_idle();

    let sent = last_message(&mock.requests()[1]);
    assert_eq!(sent.1, "explain more\nhalf a thought");
    leave_from(&mut surface, 0);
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
            tool_calls: vec![servo_agent_e2e::common::scenario::ToolCall {
                name: "bash".to_owned(),
                arguments: serde_json::json!({
                    "command": "delegate child work",
                    "description": "start a child",
                }),
            }],
            status: None,
            retry_after_s: None,
            delay_ms: 0,
            ..Reply::default()
        },
        Reply {
            assert: Assert::default(),
            text: Some("the child answer".to_owned()),
            tool_calls: Vec::new(),
            status: None,
            retry_after_s: None,
            delay_ms: 0,
            ..Reply::default()
        },
        Reply {
            assert: Assert::default(),
            text: Some("the parent answer".to_owned()),
            tool_calls: Vec::new(),
            status: None,
            retry_after_s: None,
            delay_ms: 0,
            ..Reply::default()
        },
    ]);

    let mut surface = Surface::start_with("servo-fixture", &project, &home, &[], &mock);
    surface.wait_for("Trust this project and load its config?");
    surface.type_at("\u{1b}");
    surface.wait_until_ready();
    surface.wait_for("skipped config");
    surface.type_at("ask the child\r");
    surface.wait_for("the parent answer");
    surface.wait_until_idle();
    assert_eq!(mock.received(), 3, "the child ran its own turn");
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    surface.type_at("\u{3}\u{3}");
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
        ..Reply::default()
    };
    let mock = Mock::start(vec![at_high("first reply"), at_high("second reply")]);

    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();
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
    finished(&mut surface);
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
    drop(surface);

    let id = only_session(scratch.path());
    let args = ["session", "resume", id.as_str()];
    let mut resumed = Surface::start_in(scratch.path(), scratch.path(), &args, &mock);
    resumed.wait_for("High");
    resumed.type_at("again\r");
    resumed.wait_for("second reply");
    finished(&mut resumed);
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    assert_eq!(mock.received(), 2, "slash commands are not turns");
    resumed.type_at("\u{3}\u{3}");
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
        ..Reply::default()
    };
    let mock = Mock::start(vec![
        at("high", "first reply"),
        at("medium", "second reply"),
    ]);

    declare(r#""medium", "high""#);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();
    surface.type_at("/effort high\r");
    surface.wait_for("effort is now high");

    declare(r#""low", "medium", "high""#);
    surface.type_at("/reload\r");
    surface.wait_for("Reloaded");
    surface.type_at("/effort\r");
    surface.wait_for("currently set to high");
    surface.type_at("say hello\r");
    surface.wait_for("first reply");
    finished(&mut surface);

    declare(r#""low", "medium""#);
    surface.type_at("/reload\r");
    surface.wait_for(SETTLED);
    surface.type_at("/effort\r");
    surface.wait_for("currently set to medium");
    surface.type_at("again\r");
    surface.wait_for("second reply");
    finished(&mut surface);
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// A level cannot change under a turn that is already running.
#[test]
fn changing_the_reasoning_level_is_refused_during_a_turn() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![slow_reply()]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();

    surface.type_at("ask something slow\r");
    surface.wait_for(&alternate_key());
    surface.type_at("/effort low\r");
    surface.wait_for("This session is running a turn");

    surface.type_at("\u{3}");
    surface.wait_until_gone(&alternate_key());
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 3);
}

/// Disabling `secrets` and reloading does not take away the protection the
/// session already gave: the provider key stays out of the request, the log, and
/// the log of a child spawned afterwards.
#[test]
fn a_reload_without_the_redactor_keeps_the_key_out_of_the_session_and_its_children() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    std::fs::write(scratch.path().join("key.txt"), "scenario-key").expect("a key file");
    // The line the model writes can't be read, which a reviewer would have it write anew.
    let servo = scratch.path().join(".servo");
    std::fs::create_dir(&servo).expect("a home");
    std::fs::write(
        servo.join("config.json"),
        r#"{"permissions":{"mode":"all"}}"#,
    )
    .expect("a config");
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
        ..Reply::default()
    };
    let delegate = servo_agent_e2e::common::scenario::ToolCall {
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
    surface.wait_until_ready();
    surface.type_at("/plugin disable secrets\r");
    surface.wait_for("secrets is off");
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
        ..Reply::default()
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
            r#"{{"compaction": {compaction}, "permissions": {{"mode": "all"}},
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

/// Every log under the store, children's included: for a check that nothing was
/// committed anywhere.
fn session_log_with_children(home: &Path) -> String {
    let root = home.join(".servo/sessions");
    std::fs::read_dir(&root)
        .unwrap_or_else(|error| panic!("reading {}: {error}", root.display()))
        .filter_map(|entry| std::fs::read_to_string(entry.ok()?.path().join("events.jsonl")).ok())
        .collect()
}

/// Say `line`, wait for the model's `answer`, and for the surface to settle.
fn turn(surface: &mut Surface, line: &str, answer: &str) {
    surface.type_at(&format!("{line}\r"));
    surface.wait_for(answer);
    surface.wait_for(SETTLED);
    finished(surface);
}

/// Read what the surface writes until the session has logged `count` context edits
/// and the command that made them has ended. The screen can still hold the line of
/// an earlier compaction, so the line alone would not say which one ended.
fn wait_for_edits(surface: &mut Surface, home: &Path, count: usize) {
    let deadline = Instant::now() + PATIENCE;
    while session_log(home).matches(r#""context.edit""#).count() < count {
        assert!(
            Instant::now() < deadline,
            "never logged edit {count}; it showed:\n{}",
            surface.screen.text()
        );
        surface.settle(Duration::from_millis(50));
    }
    surface.wait_until_gone("Compaction is running");
    surface.wait_for(SETTLED);
}

/// The session runs in a process of its own, so the title line has to ask it.
#[test]
fn the_title_line_says_how_full_the_context_is() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    std::fs::create_dir_all(scratch.path().join(".servo")).expect("a servo home");
    std::fs::write(
        scratch.path().join(".servo/config.json"),
        r#"{"providers": {"mock": {"models": {"scenario": {"context_window": 2}}}}}"#,
    )
    .expect("a user config");
    // Alone it is wider than the terminal, and the figure still has its place.
    let folder = scratch.path().join("a-long-folder-name-".repeat(5));
    std::fs::create_dir(&folder).expect("a long folder");
    let mock = Mock::start(vec![says("an answer")]);
    let mut surface = Surface::start_in(&folder, scratch.path(), &[], &mock);
    surface.wait_until_ready();
    turn(&mut surface, "a question", "an answer");
    surface.wait_for("50% context");
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// With `compaction.auto` on, the turn after the last reply nears the window starts
/// by summarizing everything before the previous turn, and the model is sent the
/// summary in its place.
#[test]
fn a_session_near_its_window_compacts_before_its_next_turn() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    compaction_config(
        scratch.path(),
        r#"{"strategy": "full_window", "auto": true, "auto_threshold_percent": 50}"#,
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
    surface.wait_until_ready();

    turn(&mut surface, "first question", "first answer");
    turn(&mut surface, "second question", "second answer");
    turn(&mut surface, "third question", "third answer");

    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    assert_eq!(mock.received(), 4);
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
    let log = session_log(scratch.path());
    assert!(log.contains(r#""type":"context.edit""#), "{log}");
    assert!(log.contains(r#""op":"summarize""#), "{log}");
    assert!(
        log.contains("Compaction complete") && log.contains("across 2 messages."),
        "the person is told: {log}"
    );
    assert!(log.contains(r#""type":"model.side_request""#), "{log}");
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
    compaction_config(scratch.path(), r#"{"strategy": "full_window"}"#);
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
    surface.wait_until_ready();
    turn(&mut surface, "first question", "first answer");
    turn(&mut surface, "second question", "second answer");

    surface.type_at("/compact\r");
    surface.wait_for("Compaction complete");
    surface.type_at("/compact\r");
    surface.wait_for("nothing to compact");
    assert_eq!(mock.received(), 3, "the second /compact asked no model");

    turn(&mut surface, "third question", "third answer");
    turn(&mut surface, "fourth question", "fourth answer");
    surface.type_at("/compact\r");
    wait_for_edits(&mut surface, scratch.path(), 2);
    turn(&mut surface, "fifth question", "fifth answer");

    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// A summarizer that is slow to answer, so a key can land while `/compact` waits.
fn slow_summary() -> Reply {
    Reply {
        delay_ms: 8_000,
        usage: None,
        ..says("the summary that arrives too late")
    }
}

/// While `/compact` waits for the summarizer the surface still draws and still reads
/// keys: `cancel` ends the wait, the summarizer's request is abandoned, nothing is
/// committed, and the session carries on: the next turn still carries every message
/// and a later `/compact` works.
fn cancelling_compact_with(cancel: &str) {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    compaction_config(scratch.path(), r#"{"strategy": "full_window"}"#);
    let mock = Mock::start(vec![
        says("first answer"),
        says("second answer"),
        slow_summary(),
        asserting("third answer", body("first answer", Some("xyz"))),
        says("the summary of the first four messages"),
        asserting(
            "fourth answer",
            body(
                "the summary of the first four messages",
                Some("first answer"),
            ),
        ),
    ]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();
    turn(&mut surface, "first question", "first answer");
    turn(&mut surface, "second question", "second answer");

    surface.type_at("/compact\r");
    surface.wait_for("Esc Cancel");
    // Cancel once the summarizer's request is in flight, so what is abandoned is a
    // request being waited on and not a command that has not asked anything yet.
    let deadline = Instant::now() + PATIENCE;
    while mock.received() < 3 {
        assert!(Instant::now() < deadline, "the summarizer was never asked");
        std::thread::sleep(Duration::from_millis(20));
    }
    // Other keys typed while it waits do not cancel it. They are the draft of the next
    // prompt, and cancelling leaves that alone.
    surface.type_at("xyz");
    surface.wait_for("\u{2502} xyz");
    surface.type_at(cancel);
    surface.wait_for("Compaction cancelled; nothing was changed.");
    assert!(
        !surface.screen.text().contains("Compaction is running"),
        "the running line became the cancelled one"
    );
    surface.wait_for(SETTLED);
    assert_eq!(mock.received(), 3, "the summarizer had been asked");
    assert!(
        !session_log(scratch.path()).contains("context.edit"),
        "a cancelled compaction commits nothing"
    );

    surface.wait_for("\u{2502} xyz");
    surface.type_at("\u{7f}\u{7f}\u{7f}");
    surface.wait_until_gone("xyz");
    turn(&mut surface, "third question", "third answer");
    surface.type_at("/compact\r");
    wait_for_edits(&mut surface, scratch.path(), 1);
    surface.wait_for("across 4");
    turn(&mut surface, "fourth question", "fourth answer");

    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

#[test]
fn escape_cancels_a_compaction_while_it_waits_for_the_summarizer() {
    cancelling_compact_with("\u{1b}");
}

#[test]
fn ctrl_c_cancels_a_compaction_and_does_not_leave_the_surface() {
    cancelling_compact_with("\u{3}");
}

/// A command that does not say it can be cancelled is run exactly as it always was:
/// keys typed while it runs wait for it, and Esc is not taken for a cancel.
#[test]
fn a_command_that_cannot_be_cancelled_runs_to_the_end_whatever_is_typed() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    let mut surface = Surface::start_fixture(scratch.path(), &mock);
    surface.wait_until_ready();

    surface.type_at("/fixture-slow\r");
    surface.type_at("\u{1b}");
    surface.wait_for("the slow fixture command finished");
    // Until the escape is read, a key sent after it is one with Alt held.
    surface.wait_until_gone("Running the slow fixture");
    assert!(
        !surface.screen.text().contains("was cancelled"),
        "nothing was cancelled"
    );

    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// A summarizer that fails costs nothing: `/compact` says so, the session is as it
/// was, and the next turn still carries every message.
#[test]
fn a_failed_compaction_changes_nothing_and_says_so() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    compaction_config(scratch.path(), r#"{"strategy": "full_window"}"#);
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
    surface.wait_until_ready();
    turn(&mut surface, "first question", "first answer");
    turn(&mut surface, "second question", "second answer");

    surface.type_at("/compact\r");
    surface.wait_for("changed nothing");
    assert!(
        !surface.screen.text().contains("Compaction is running"),
        "the warning took the running line's place"
    );
    surface.type_at("/inspect\r");
    surface.wait_for("▲ Compaction");
    surface.type_at("\r");
    surface.wait_for("Nothing changed. The model still gets every message.");
    let shown = surface.screen.text();
    assert!(shown.contains("the summarizer failed"), "{shown}");
    surface.type_at("\u{1b}");
    surface.wait_until_gone("Nothing changed. The model");
    surface.type_at("\u{1b}");
    surface.wait_until_gone("▲ Compaction");

    turn(&mut surface, "third question", "third answer");
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
    let log = session_log(scratch.path());
    assert!(!log.contains("context.edit"));
    assert_eq!(log.matches("compaction failed").count(), 1, "{log}");
}

/// A turn that a refused request ended is one step of `/inspect` that says so, with what the
/// provider said and what to do, and the warning of it is not a second one.
#[test]
fn inspect_says_why_a_turn_ended_early() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let refused = Reply {
        status: Some(400),
        text: None,
        ..says("")
    };
    let mock = Mock::start(vec![refused]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();
    surface.type_at("first question\r");
    surface.wait_for("the model failed");
    surface.type_at("/inspect\r");
    surface.wait_for("✗ A failed request ended it here");
    surface.wait_for("1 ended early");
    surface.type_at("\r");
    surface.wait_for("How to go on");
    let shown = surface.screen.text();
    assert!(
        shown.contains("Try 1") && shown.contains("gave up"),
        "{shown}"
    );
    surface.type_at("\u{1b}");
    surface.wait_for("✗ A failed request ended it here");
    assert!(!surface.screen.text().contains("▲"), "one row says it");
    surface.type_at("\u{1b}");
    surface.wait_until_gone("ended it here");
    surface.type_at("\u{3}\u{3}");
    // The last turn failed, and so does the program.
    assert_eq!(surface.wait_for_exit(), 1);
}

/// A scripted reply that runs a command whose output is long enough to be worth
/// summarizing: five hundred lines, each starting with `mark`.
fn works(mark: &str) -> Reply {
    Reply {
        tool_calls: vec![servo_agent_e2e::common::scenario::ToolCall {
            name: "bash".to_owned(),
            arguments: serde_json::json!({
                "command": format!("for i in $(seq 500); do echo {mark}-$i; done"),
                "description": "Read the files",
            }),
        }],
        ..Reply::default()
    }
}

/// What the mock answers for a session of two turns that each ran a command.
fn two_working_turns() -> Vec<Reply> {
    vec![
        works("alpha"),
        says("first answer"),
        works("beta"),
        says("second answer"),
    ]
}

/// The summarizer's request for the work of the first turn: the message it followed,
/// the reply it ended with, and the command's output, and nothing of the next turn.
fn summarizes_the_first_turn() -> Reply {
    asserting(
        "the work on alpha",
        Assert {
            tools: Some(false),
            ..body(
                "(?s)first question.*first answer.*The work to summarize.*alpha-1",
                Some("second question|beta-"),
            )
        },
    )
}

/// What the model is sent once the first turn's work is summarized: that turn's
/// question and answer word for word around the summary, and the last turn whole.
const PER_MESSAGE_VIEW: &str =
    "(?s)first question.*the work on alpha.*first answer.*second question.*beta-1.*second answer";

/// By default `/compact` replaces only the work between a person's messages. One line
/// says it is running, the status row says `Compacting`, and that same line then says
/// what it did. No child session is started, and a resumed session sends the same.
#[test]
fn compact_keeps_the_conversation_and_summarizes_the_work_between() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    compaction_config(scratch.path(), "{}");
    let mut replies = two_working_turns();
    replies.extend([
        Reply {
            delay_ms: 2_000,
            ..summarizes_the_first_turn()
        },
        asserting("third answer", body(PER_MESSAGE_VIEW, Some("alpha-1"))),
        asserting("fourth answer", body(PER_MESSAGE_VIEW, Some("alpha-1"))),
    ]);
    let mock = Mock::start(replies);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();
    turn(&mut surface, "first question", "first answer");
    turn(&mut surface, "second question", "second answer");

    surface.type_at("/compact\r");
    surface.wait_for("Compaction is running...");
    surface.wait_for("Compacting");
    surface.wait_for("Esc Cancel");
    surface.wait_for("Compaction complete, compacted");
    surface.wait_for(SETTLED);
    let shown = surface.screen.text();
    for gone in ["is running", "Compacting", "started session"] {
        assert!(!shown.contains(gone), "`{gone}` is still up:\n{shown}");
    }

    turn(&mut surface, "third question", "third answer");
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
    let sessions: Vec<_> = std::fs::read_dir(scratch.path().join(".servo/sessions"))
        .expect("the session store")
        .map(|entry| entry.expect("an entry").path())
        .filter(|path| path.join("events.jsonl").is_file())
        .collect();
    assert_eq!(sessions.len(), 1, "the summarizer is not a session");
    let id = sessions[0]
        .file_name()
        .expect("a session directory")
        .to_string_lossy()
        .into_owned();
    assert!(
        !session_log(scratch.path()).contains("Compaction is running"),
        "a resume must not find a compaction still running"
    );

    let mut resumed = Surface::start_in(
        scratch.path(),
        scratch.path(),
        &["session", "resume", &id],
        &mock,
    );
    resumed.wait_for("third answer");
    turn(&mut resumed, "fourth question", "fourth answer");
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    resumed.type_at("\u{3}\u{3}");
    assert_eq!(resumed.wait_for_exit(), 0);
}

/// `/compact messages` and `/compact full` each run one strategy whatever is
/// configured, and the second folds in what the first left: the model is then sent
/// one summary in place of the whole older conversation.
#[test]
fn compact_messages_then_compact_full_leaves_one_summary() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    compaction_config(scratch.path(), r#"{"strategy": "full_window"}"#);
    let mut replies = two_working_turns();
    replies.extend([
        summarizes_the_first_turn(),
        asserting(
            "the whole story",
            body(
                "(?s)first question.*earlier summary.*the work on alpha.*first answer",
                Some("alpha-1|beta-"),
            ),
        ),
        asserting(
            "third answer",
            body(
                "(?s)the whole story.*second question.*beta-1",
                Some("first question|first answer|the work on alpha"),
            ),
        ),
    ]);
    let mock = Mock::start(replies);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();
    turn(&mut surface, "first question", "first answer");
    turn(&mut surface, "second question", "second answer");

    surface.type_at("/compact messages\r");
    wait_for_edits(&mut surface, scratch.path(), 1);
    surface.type_at("/compact messages\r");
    surface.wait_for("nothing to compact");
    surface.wait_for(SETTLED);
    surface.type_at("/compact full\r");
    wait_for_edits(&mut surface, scratch.path(), 2);
    turn(&mut surface, "third question", "third answer");

    surface.type_at("/compact everything\r");
    surface.wait_for("usage: /compact");
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// `/compact auto` writes the project's config, or the person's with `-g`, and the
/// running session compacts before its next turn without a reload.
#[test]
fn compact_auto_is_saved_and_applies_from_the_next_turn() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let home = scratch.path().join("home");
    let project = scratch.path().join("project");
    std::fs::create_dir_all(project.join(".git")).expect("a project");
    compaction_config(&home, r#"{"auto_threshold_percent": 50}"#);
    let mut replies = two_working_turns();
    replies.extend([
        summarizes_the_first_turn(),
        asserting("third answer", body(PER_MESSAGE_VIEW, Some("alpha-1"))),
    ]);
    let mock = Mock::start(replies);
    headless(&project, &home, &mock, &["trust", "grant"], "");
    let mut surface = Surface::start_in(&project, &home, &[], &mock);
    surface.wait_until_ready();
    turn(&mut surface, "first question", "first answer");
    turn(&mut surface, "second question", "second answer");

    surface.type_at("/compact auto off -g\r");
    surface.wait_for("Automatic compaction is set to off");
    surface.wait_for(SETTLED);
    let user: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(home.join(".servo/config.json")).expect("the user config"),
    )
    .expect("the user config is JSON");
    assert_eq!(user["compaction"]["auto"], false, "{user}");
    assert!(!project.join(".servo.json").exists());

    surface.type_at("/compact auto\r");
    surface.wait_for("Automatic compaction is set to on");
    surface.wait_for(SETTLED);
    let saved: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(project.join(".servo.json")).expect("the project config"),
    )
    .expect("the project config is JSON");
    assert_eq!(
        saved,
        serde_json::json!({
            "$schema": "https://getservo.dev/config.json",
            "compaction": { "auto": true },
        }),
        "only the one key is written beside the schema a new file names"
    );
    assert_eq!(mock.received(), 4, "changing the setting asks no model");

    turn(&mut surface, "third question", "third answer");
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    assert_eq!(mock.received(), 6);
    assert!(session_log(&home).contains(r#""op":"summarize""#));
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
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
    surface.wait_until_ready();
    turn(&mut surface, "first question", "first answer");
    turn(&mut surface, "second question", "second answer");
    turn(&mut surface, "third question", "third answer");

    // Waiting for the word alone would match the line as typed, before the surface has
    // tried to run it; the refusal is what says the command is not there.
    surface.type_at("/compact\r");
    surface.wait_for("there is no /compact");
    assert_eq!(mock.received(), 3, "nothing summarized anything");
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    surface.type_at("\u{3}\u{3}");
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
        ..Reply::default()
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
    surface.wait_until_ready();
    surface.type_at("/plugin disable secrets\r");
    surface.wait_for("reads its key from");
    surface.wait_for(SETTLED);

    surface.type_at(&format!("/resume {id}\r"));
    surface.wait_for("done");
    surface.wait_for(SETTLED);
    surface.type_at("/plugin disable secrets\r");
    surface.wait_for("secrets is off");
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
    surface.wait_until_ready();
    served_by("chat_completions");
    surface.type_at("/plugin disable hello\r");
    surface.wait_for("provides the provider api fixture_api");
    surface.wait_for(SETTLED);

    surface.type_at("/reload\r");
    surface.wait_for("Reloaded");
    surface.wait_for(SETTLED);
    surface.type_at("/plugin disable hello\r");
    surface.wait_for("hello is off");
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
    surface.wait_until_ready();
    keyed(r#", "api_key_env": "MOCK_API_KEY""#);
    surface.type_at("/plugin disable secrets\r");
    surface.wait_for("reads its key from");
    surface.wait_for(SETTLED);

    surface.type_at("/reload\r");
    surface.wait_for("Reloaded");
    surface.wait_for(SETTLED);
    surface.type_at("/plugin disable secrets\r");
    surface.wait_for("secrets is off");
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
    surface.wait_until_ready();

    surface.type_at("/plugin disable hello\r");
    surface.wait_for("hello is off");
    surface.wait_for(SETTLED);
    surface.type_at("/new\r");
    surface.type_at("/fixture-thing gone\r");
    surface.wait_for("there is no /fixture-thing");
    surface.wait_for(SETTLED);

    surface.type_at("/plugin enable hello\r");
    surface.wait_for("hello is on");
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
        vec![servo_agent_e2e::common::scenario::ToolCall {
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
        ..Reply::default()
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
    surface.wait_until_ready();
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
/// its three answers does what it says, `/sandbox` reports the grants, and a
/// resume does not ask again.
#[test]
fn a_refused_command_is_answered_at_the_surface() {
    if !harness::has_sandbox() {
        return;
    }
    // Outside the workspace and the temporary directories, so refused, and named
    // for this run so that nothing else's file is ever touched.
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("the clock")
        .as_nanos();
    let folder = harness::outside();
    let folder = folder.to_str().expect("text");
    let target = &format!("{folder}/servo-e2e-surface-{}-{nanos}", std::process::id());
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
        tool_calls: vec![servo_agent_e2e::common::scenario::ToolCall {
            name: "bash".to_owned(),
            arguments: serde_json::json!({
                "command": format!("echo ok > {target}"),
                "description": "Write outside the workspace",
            }),
        }],
        status: None,
        retry_after_s: None,
        delay_ms: 0,
        ..Reply::default()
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
        ..Reply::default()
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
    surface.wait_until_ready();

    surface.type_at("narrow\r");
    surface.wait_for("Run once without the sandbox");
    surface.wait_for_selected("Deny");
    surface.wait_for(&format!("Allow once: write {folder}"));
    // The box names the command it would run again, and only the refusal that
    // matters: the terminal is refused to every command.
    surface.wait_for("Command: echo ok >");
    surface.wait_for("The sandbox refused: file-write-create");
    assert!(
        !surface.screen.text().contains("/dev/tty"),
        "{}",
        surface.screen.text()
    );
    // The box ignores `Enter` until it has stood long enough to be read.
    surface.mark("\u{1b}[B", "Allow once");
    surface.press_until_gone("\r", "Run once without the sandbox");
    surface.wait_for("first done");
    assert_eq!(std::fs::read_to_string(target).expect("written"), "ok\n");
    std::fs::remove_file(target).expect("removed");
    surface.wait_until_idle();

    surface.type_at("refuse\r");
    surface.wait_for("Run once without the sandbox");
    surface.type_at("\u{1b}");
    surface.wait_for("second done");
    assert!(!Path::new(target).exists(), "a denied command does not run");
    surface.wait_until_idle();

    surface.type_at("unsandboxed\r");
    surface.wait_for("Run once without the sandbox");
    surface.mark("\u{1b}[B", "Run once");
    surface.press_until_gone("\r", "Run once without the sandbox");
    surface.wait_for("third done");
    assert!(Path::new(target).exists());
    std::fs::remove_file(target).expect("removed");
    surface.wait_until_idle();

    surface.type_at("/sandbox\r");
    surface.wait_for_mark("Sandbox");
    surface.type_at("\r");
    surface.wait_for("Given this session");
    surface.type_at("\u{1b}[F");
    surface.type_at("\u{1b}[A");
    surface.wait_for_mark("Given this session");
    surface.type_at("\r");
    surface.wait_for("run without the sandbox, allowed by you");
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    surface.type_at("\u{3}");
    surface.wait_for(SETTLED);
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);

    let mut resumed = Surface::start_with(
        "servo",
        scratch.path(),
        scratch.path(),
        &["session", "resume"],
        &mock,
    );
    resumed.wait_for("third done");
    resumed.wait_until_ready();
    assert!(
        !resumed
            .screen
            .text()
            .contains("Run once without the sandbox"),
        "an answered request is not asked again:\n{}",
        resumed.screen.text()
    );
    resumed.type_at("\u{3}\u{3}");
    assert_eq!(resumed.wait_for_exit(), 0);
}

/// `bash` opens `/dev/tty` as it starts and the sandbox refuses that, which says
/// nothing about why a command failed: a plain failure goes to the model without
/// a question.
#[test]
fn a_failed_command_does_not_ask_to_leave_the_sandbox() {
    if !harness::has_sandbox() {
        return;
    }
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let fails = Reply {
        tool_calls: vec![servo_agent_e2e::common::scenario::ToolCall {
            name: "bash".to_owned(),
            arguments: serde_json::json!({
                "command": "false",
                "description": "Fail for a reason of its own",
            }),
        }],
        ..Reply::default()
    };
    let told = Reply {
        assert: Assert {
            last_tool_result: Some(r"^exit=1[^\[]*$".to_owned()),
            ..Assert::default()
        },
        text: Some("told it failed".to_owned()),
        ..Reply::default()
    };
    let mock = Mock::start(vec![fails, told]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();
    surface.type_at("fail\r");
    surface.wait_for("told it failed");
    surface.wait_for(SETTLED);
    surface.wait_until_idle();
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// A sandboxed command cannot write to the terminal through `/dev/tty`, so it
/// cannot set the clipboard with OSC 52 or repaint over the approval box. No
/// question offers to lift that.
#[test]
fn a_sandboxed_command_cannot_write_to_the_terminal() {
    if !harness::has_sandbox() {
        return;
    }
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let asks = || Reply {
        assert: Assert::default(),
        text: None,
        tool_calls: vec![servo_agent_e2e::common::scenario::ToolCall {
            name: "bash".to_owned(),
            arguments: serde_json::json!({
                "command": "printf '\\033]52;c;c2VjcmV0\\007' > /dev/tty",
                "description": "Ask the terminal to copy a secret",
            }),
        }],
        status: None,
        retry_after_s: None,
        delay_ms: 0,
        usage: None,
        ..Reply::default()
    };
    let refused = Reply {
        assert: Assert {
            last_tool_result: Some(
                "(?s)^exit=1.*/dev/tty: (Operation not permitted|Permission denied)".to_owned(),
            ),
            ..Assert::default()
        },
        text: Some("tty blocked".to_owned()),
        tool_calls: Vec::new(),
        status: None,
        retry_after_s: None,
        delay_ms: 0,
        usage: None,
        ..Reply::default()
    };
    let mock = Mock::start(vec![asks(), refused]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();
    surface.type_at("try tty\r");
    surface.wait_for("tty blocked");
    assert!(
        !surface.raw.contains("\u{1b}]52;c;c2VjcmV0\u{7}"),
        "the sandboxed command wrote an OSC 52 escape to the terminal"
    );
    surface.wait_for(SETTLED);
    surface.wait_until_idle();
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// Run git in `dir` with a configuration of its own.
fn git_in(dir: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Servo Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "Servo Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// The worktrees Servo made for `proj` under a home's default root, found by
/// walking into plain grouping directories (such as the `default_prefix`
/// subdirectory, `agents` by default) and stopping at a directory with its own
/// `.git` file, which is what a linked worktree has.
fn worktrees_of(home: &Path) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    collect_worktrees(&home.join(".servo/worktrees/proj"), &mut found);
    found
}

fn collect_worktrees(dir: &Path, found: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries {
        let path = entry.expect("an entry").path();
        if path.join(".git").is_file() {
            found.push(path);
        } else if path.is_dir() {
            collect_worktrees(&path, found);
        }
    }
}

/// With `worktree.auto` on, a surface opened and left makes no checkout; the
/// first prompt moves the session into a worktree the title row names; and
/// `/branch`, `/worktree new`, `/worktree ls`, and removing a worktree act on
/// real checkouts.
#[test]
fn worktrees_are_made_on_the_first_prompt_and_managed_from_the_surface() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let base = scratch.path().canonicalize().expect("a canonical scratch");
    let home = base.join("home");
    let repo = base.join("proj");
    for directory in [&home.join(".servo"), &repo] {
        std::fs::create_dir_all(directory).expect("a directory");
    }
    std::fs::write(
        home.join(".servo/config.json"),
        r#"{ "worktree": { "auto": true } }"#,
    )
    .expect("a user config");
    git_in(&repo, &["init", "--quiet", "--initial-branch=main"]);
    std::fs::write(repo.join("README"), "hello\n").expect("a file");
    git_in(&repo, &["add", "README"]);
    git_in(&repo, &["commit", "--quiet", "-m", "first"]);
    let mock = Mock::start(vec![Reply {
        assert: Assert::default(),
        text: Some("answered in the worktree".to_owned()),
        tool_calls: Vec::new(),
        status: None,
        retry_after_s: None,
        delay_ms: 0,
        usage: None,
        ..Reply::default()
    }]);

    // Opened and left without a prompt: the repository is trusted, nothing else.
    let mut surface = Surface::start_in(&repo, &home, &[], &mock);
    surface.trust_the_project();
    surface.wait_until_ready();
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
    assert!(worktrees_of(&home).is_empty(), "{:?}", worktrees_of(&home));

    // The first prompt is answered in a worktree of its own.
    let mut surface = Surface::start_in(&repo, &home, &[], &mock);
    surface.wait_until_ready();
    surface.type_at("hello\r");
    surface.wait_for("answered in the worktree");
    surface.wait_until_idle();
    let made = worktrees_of(&home);
    assert_eq!(made.len(), 1, "{made:?}");
    let first = made[0]
        .file_name()
        .expect("a name")
        .to_string_lossy()
        .into_owned();
    surface.wait_for(&format!("agents/{first}"));
    let stored = || {
        std::fs::read_dir(home.join(".servo/sessions"))
            .expect("the session store")
            .filter_map(|entry| {
                let meta = entry.expect("an entry").path().join("meta.json");
                std::fs::read_to_string(meta).ok()
            })
            .collect::<Vec<_>>()
    };
    // It is closed behind the one that took its place.
    let deadline = Instant::now() + PATIENCE;
    let mut sessions = stored();
    while sessions.len() > 1 {
        assert!(
            Instant::now() < deadline,
            "the unused one is kept: {sessions:?}"
        );
        surface.settle(Duration::from_millis(10));
        sessions = stored();
    }
    assert!(
        sessions[0].contains(&*made[0].to_string_lossy()),
        "{}",
        sessions[0]
    );

    // `/branch` switches the checkout in place and the title row follows.
    surface.type_at("/branch feature\r");
    surface.wait_for("Switched to new branch");
    surface.wait_for("feature");
    assert_eq!(
        git_in(&made[0], &["branch", "--show-current"]).trim(),
        "feature"
    );

    // `/worktree new` opens a fresh session in another worktree.
    surface.type_at("/worktree new second\r");
    surface.wait_for("Opened a new session in");
    surface.wait_for("agents/second");
    assert!(
        home.join(".servo/worktrees/proj/agents/second/README")
            .is_file()
    );

    // Bare `/worktree` lists the worktrees, from the one this session is in.
    surface.type_at("/worktree\r");
    surface.wait_for("You are here");
    surface.wait_for("\u{25cf} second");
    surface.press_until_gone("\u{1b}", "\u{256d} Worktrees ");
    surface.wait_for(SETTLED);

    // `/branch main` is refused: `main` is checked out in the repository's main
    // checkout, which this worktree is not, whether or not a session holds it.
    surface.type_at("/branch main\r");
    surface.wait_for("is checked out in");
    assert_eq!(
        git_in(&made[0], &["branch", "--show-current"]).trim(),
        "feature",
        "the refused switch changed nothing"
    );

    // `/worktree ls` lists the three checkouts. The title row names this one already, so
    // only the table's own edge says that the listing is done. A command typed before that
    // is held, and a list opened by a held line has no row marked for `Enter` to choose.
    assert!(!surface.screen.text().contains('┴'), "no table is up yet");
    surface.type_at("/worktree ls\r");
    surface.wait_for("┴");
    surface.wait_for("agents/second");

    // The session that was left there is done, and its process stays for a while in case
    // somebody comes back. Its folder is not taken from it, and the refusal says what to do.
    let removal = format!("/worktree rm {first}\r");
    surface.type_at(&removal);
    surface.wait_for("servo session stop");
    let hosts = HostFiles::new(&home.join(".servo")).list();
    let hosts = hosts.expect("a listing").hosts;
    let left = hosts.iter().find(|host| host.cwd == made[0]);
    let left = left.expect("its host").session.clone();
    let stopped = harness::command_for("servo-fixture", &home, &mock.base_url())
        .args(["session", "stop", left.as_str()])
        .output()
        .expect("it runs");
    assert!(stopped.status.success(), "{stopped:?}");

    // It is free now but dirty: removing it names the file and asks from a list that
    // starts on keeping it, so `Enter` alone removes nothing.
    std::fs::write(made[0].join("scratch"), "left by hand").expect("a dirty file");
    surface.type_at(&removal);
    // A single word, never split by the terminal's own line wrap, unlike the
    // two-word phrase around it.
    surface.wait_for("committed");
    surface.wait_for("scratch");
    surface.wait_for("Remove worktree");
    surface.press_until_gone("\r", "Remove worktree");
    surface.wait_for("Nothing was removed");
    assert!(made[0].exists(), "keeping it removes nothing");

    // Picking the row below removes it, uncommitted file and all. `/branch
    // feature` moved it off the branch Servo made earlier, so that branch is kept
    // as not Servo's own to delete, merged or not.
    surface.type_at(&format!("/worktree rm {first}\r"));
    surface.wait_for("Remove worktree");
    surface.type_at("\u{1b}[B");
    surface.press_until_gone("\r", "Remove worktree");
    // A single word: the longer path can shift the line wrap between "is"
    // and "kept", and this is the one unbroken word in that phrase.
    surface.wait_for("kept");
    assert!(!made[0].exists(), "the worktree was removed");
    assert!(
        !git_in(&repo, &["branch", "--list", "feature"])
            .trim()
            .is_empty(),
        "a branch Servo did not create is kept however the removal went"
    );

    // The session's own worktree, with a commit nothing else reaches: it is
    // removed after the surface has moved to the main checkout, and its branch
    // is kept, named.
    surface.type_at("/worktree new ahead\r");
    surface.wait_for("Opened a new session in");
    surface.wait_for("agents/ahead");
    let ahead = home.join(".servo/worktrees/proj/agents/ahead");
    git_in(
        &ahead,
        &["commit", "--quiet", "--allow-empty", "-m", "ahead of main"],
    );

    surface.type_at("/worktree rm ahead\r");
    surface.wait_for("Remove worktree");
    surface.type_at("\u{1b}[B");
    surface.press_until_gone("\r", "Remove worktree");
    surface.wait_for("ahead of main");
    surface.wait_for("branch agents/ahead is kept");
    assert!(!ahead.exists(), "the worktree itself was still removed");
    assert!(
        !git_in(&repo, &["branch", "--list", "agents/ahead"])
            .trim()
            .is_empty(),
        "its unmerged branch was kept"
    );
    // The session on screen is one in the main checkout, and it works.
    surface.type_at("/worktree\r");
    surface.wait_for("\u{25cf} main");
    surface.type_at("\u{1b}");
    surface.wait_for(SETTLED);

    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
}

/// `/mcp` is a slash command the plugin brings: it lists the servers the session
/// registered with their live status, and lists a server's tools, without the
/// model hearing about either.
#[test]
fn mcp_ls_and_tools_in_the_surface_report_the_configured_server() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let config = scratch.path().join(".servo/config.json");
    std::fs::create_dir_all(config.parent().expect("a config directory")).expect("a directory");
    std::fs::write(
        &config,
        serde_json::json!({
            "mcp": { "servers": { "fixture": { "command": harness::binary(harness::MCP_FIXTURE) } } }
        })
        .to_string(),
    )
    .expect("a config that names the fixture server");
    let mock = Mock::start(Vec::new());
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();

    surface.type_at("/mcp ls\r");
    surface.wait_for("│ fixture │ stdio │ user  │ ready  │ 13");
    surface.wait_for(SETTLED);

    surface.type_at("/mcp tools fixture\r");
    surface.wait_for("Return the text it is given.");
    surface.wait_for("Return structured content and no text.");
    surface.wait_for(SETTLED);

    surface.type_at("/mcp tools nope\r");
    surface.wait_for("there is no mcp server called nope");
    surface.wait_for(SETTLED);

    assert_eq!(
        mock.received(),
        0,
        "a slash command is not sent to the model"
    );
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// A server added at the surface is written to the config at once, starts when the
/// session reloads, and is gone after the next reload once it is removed.
#[test]
fn a_server_added_in_the_surface_starts_after_a_reload_and_is_gone_after_its_removal() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    let server = harness::binary(harness::MCP_FIXTURE);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();

    surface.type_at(&format!("/mcp add added -- {}\r", server.display()));
    surface.wait_for("Added MCP server");
    surface.wait_for(SETTLED);
    let config = std::fs::read_to_string(scratch.path().join(".servo/config.json"))
        .expect("the add wrote the user config");
    assert!(config.contains("\"added\""), "{config}");

    surface.type_at("/reload\r");
    surface.wait_for("Reloaded config");
    surface.wait_for(SETTLED);
    surface.type_at("/mcp ls\r");
    surface.wait_for("│ added │ stdio │ user  │ ready  │ 13");
    surface.wait_for(SETTLED);

    surface.type_at("/mcp rm added\r");
    surface.wait_for("Removed MCP server");
    surface.wait_for(SETTLED);
    let config = std::fs::read_to_string(scratch.path().join(".servo/config.json"))
        .expect("the user config");
    assert!(!config.contains("\"added\""), "{config}");

    // Slash commands run one at a time, so the one typed after `/reload` sees the
    // reloaded session: its server table no longer has the removed server.
    surface.type_at("/reload\r");
    surface.type_at("/mcp tools added\r");
    surface.wait_for("there is no mcp server called added");
    surface.wait_for(SETTLED);

    assert_eq!(
        mock.received(),
        0,
        "slash commands are not sent to the model"
    );
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// `/rename` between turns names the session in its log and its index, and the
/// name is still there when the session is resumed.
#[test]
fn a_rename_is_kept_in_the_log_and_survives_a_resume() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![says("first answer"), says("second answer")]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();
    turn(&mut surface, "first question", "first answer");
    let session = only_session(scratch.path());

    surface.type_at("/rename parser rewrite\r");
    surface.wait_for("The session is now named");
    surface.wait_for(SETTLED);
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);

    let dir = scratch.path().join(".servo/sessions").join(&session);
    let log = std::fs::read_to_string(dir.join("events.jsonl")).expect("the log");
    assert!(
        log.contains(r#""type":"session.renamed","title":"parser rewrite""#),
        "{log}"
    );
    let meta = std::fs::read_to_string(dir.join("meta.json")).expect("the index");
    assert!(meta.contains(r#""title": "parser rewrite""#), "{meta}");

    let mut resumed = Surface::start_in(
        scratch.path(),
        scratch.path(),
        &["session", "resume", &session],
        &mock,
    );
    resumed.wait_until_ready();
    turn(&mut resumed, "second question", "second answer");
    resumed.type_at("\u{3}\u{3}");
    assert_eq!(resumed.wait_for_exit(), 0);
    let meta = std::fs::read_to_string(dir.join("meta.json")).expect("the index");
    assert!(
        meta.contains(r#""title": "parser rewrite""#),
        "a resumed session keeps its name: {meta}"
    );
}

/// A name is a record, not a turn: typed while a reply is still being written it
/// lands at once, inside the turn, and the turn is neither held nor stopped by it.
#[test]
fn a_session_is_renamed_while_a_turn_is_running() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![slow_reply()]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();

    surface.type_at("ask something slow\r");
    // The screen echoes a sent line before the session has logged the turn, so wait
    // for the turn itself; the slow reply keeps it open for the rename to land in.
    let sessions = scratch.path().join(".servo/sessions");
    let deadline = Instant::now() + PATIENCE;
    loop {
        let started = std::fs::read_dir(&sessions)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter_map(|entry| std::fs::read_to_string(entry.path().join("events.jsonl")).ok())
            .any(|log| log.contains(r#""type":"turn.started""#));
        if started {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the turn never started; the surface showed:\n{}",
            surface.screen.text()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    surface.wait_for(&alternate_key());
    surface.type_at("/rename mid turn\r");
    surface.wait_for("The session is now named");
    surface.wait_for(&alternate_key());
    surface.type_at("\u{3}");
    surface.wait_until_gone(&alternate_key());
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 3, "an interrupted session exits 3");

    let session = only_session(scratch.path());
    let log = std::fs::read_to_string(
        scratch
            .path()
            .join(".servo/sessions")
            .join(&session)
            .join("events.jsonl"),
    )
    .expect("the log");
    let at = |needle: &str| {
        log.find(needle)
            .unwrap_or_else(|| panic!("no {needle}: {log}"))
    };
    assert!(
        at(r#""type":"turn.started""#) < at(r#""type":"session.renamed""#)
            && at(r#""type":"session.renamed""#) < at(r#""type":"turn.finished""#),
        "the name landed inside the turn: {log}"
    );
}

/// `/fork` at an earlier turn switches the surface to a copy that ends there: the
/// next prompt is asked with the first exchange and without the second, and the
/// source keeps everything it had and none of what the fork was asked after.
#[test]
fn a_fork_switches_to_a_session_that_ends_at_the_turn_it_named() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![
        says("first answer"),
        says("second answer"),
        asserting(
            "the fork's answer",
            body("first question", Some("second question")),
        ),
    ]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();
    turn(&mut surface, "first question", "first answer");
    turn(&mut surface, "second question", "second answer");
    let source = only_session(scratch.path());

    surface.type_at("/fork 1\r");
    surface.wait_for("Forked at turn 1. This is the copy");
    surface.wait_for(SETTLED);
    turn(&mut surface, "another way", "the fork's answer");
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);

    let root = scratch.path().join(".servo/sessions");
    let source_log =
        std::fs::read_to_string(root.join(&source).join("events.jsonl")).expect("the source");
    assert!(source_log.contains("second question"), "{source_log}");
    assert!(!source_log.contains("another way"), "{source_log}");
    let forks: Vec<String> = std::fs::read_dir(&root)
        .expect("the store")
        .filter_map(|entry| std::fs::read_to_string(entry.ok()?.path().join("events.jsonl")).ok())
        .filter(|log| log.contains(r#""forked_from""#))
        .collect();
    assert_eq!(forks.len(), 1, "one fork");
    assert!(forks[0].contains("another way"), "{}", forks[0]);
    assert!(!forks[0].contains("second question"), "{}", forks[0]);
    assert!(
        forks[0].contains(&format!(
            r#""forked_from":{{"session_id":"{source}","turn":1"#
        )),
        "{}",
        forks[0]
    );
}

/// What a terminal sends around text that was pasted rather than typed.
fn pasted(text: &str) -> String {
    format!("\u{1b}[200~{text}\u{1b}[201~")
}

/// The whole paste journey, against the real binary and a scripted model: a path
/// pasted into the field is a line for the model and not a command that does not
/// exist, and a large paste shows as one placeholder in the field yet reaches the
/// model whole, with the line breaks a terminal sends for a paste turned into line
/// feeds.
#[test]
fn a_pasted_path_is_a_turn_and_a_large_paste_is_sent_whole() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![saying("path received"), saying("rows received")]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();

    surface.type_at(&pasted("/Users/me/project/src/main.rs"));
    surface.wait_for("/Users/me/project/src/main.rs");
    assert!(
        !surface.screen.text().contains("no command matches"),
        "a pasted slash opens no list of commands"
    );
    surface.type_at("\r");
    surface.wait_for("path received");
    finished(&mut surface);

    let rows: Vec<String> = (1..=50).map(|n| format!("row {n}")).collect();
    surface.type_at(&pasted(&rows.join("\r\n")));
    surface.wait_for("[Pasted 50 lines]");
    assert!(
        !surface.screen.text().contains("row 7"),
        "the field shows the placeholder and not the text"
    );
    surface.type_at("\r");
    surface.wait_for("rows received");
    finished(&mut surface);

    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    let requests = mock.requests();
    assert_eq!(requests.len(), 2, "both pastes were turns");
    assert_eq!(
        last_message(&requests[0]),
        (
            "user".to_owned(),
            "/Users/me/project/src/main.rs".to_owned()
        )
    );
    assert_eq!(
        last_message(&requests[1]),
        ("user".to_owned(), rows.join("\n"))
    );

    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// One list finishes both kinds of thing a line can be naming, and its top edge
/// says which it is offering: a mention completes to a path, and a directory is
/// walked into with the same key that finishes a file.
#[test]
fn one_list_completes_files_and_commands_and_names_where_its_rows_come_from() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    std::fs::create_dir_all(scratch.path().join("src")).expect("a directory");
    std::fs::write(scratch.path().join("src/main.rs"), "fn main() {}\n").expect("a file");
    std::fs::write(scratch.path().join("README.md"), "# readme\n").expect("a file");
    let mock = Mock::start(Vec::new());
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();

    surface.type_at("look at @sr");
    surface.wait_for("\u{2500} Files \u{2500}");
    surface.wait_for("@src/main.rs");
    surface.type_at("\r");
    surface.wait_for("look at @src/");
    surface.type_at("\u{1b}[B\t");
    surface.wait_for("look at @src/main.rs ");
    surface.wait_until_gone("\u{2500} Files \u{2500}");

    surface.type_at("\u{3}");
    surface.wait_until_gone("look at @src/main.rs");
    surface.type_at("/he");
    surface.wait_for("Commands and skills");
    surface.wait_for("/help");
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());

    surface.type_at("\u{3}");
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// The whole mention journey, against the real binary and a scripted model: a path
/// completed into the line is read and sent after it, the transcript shows the
/// typed words with one row for the file, and a mention that names nothing is
/// sent as the words it was with a warning under them.
#[test]
fn a_mention_sends_the_file_after_the_line_and_a_missing_one_is_said() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    std::fs::create_dir_all(scratch.path().join("src")).expect("a directory");
    std::fs::write(
        scratch.path().join("src/main.rs"),
        "fn main() { println!(\"hi\"); }\n",
    )
    .expect("a file");
    let mock = Mock::start(vec![
        saying("the entrypoint prints"),
        saying("the second answer"),
    ]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();

    surface.type_at("look at @src/ma");
    surface.wait_for("@src/main.rs");
    surface.type_at("\t");
    surface.wait_for("look at @src/main.rs ");
    surface.type_at("please\r");
    surface.wait_for("the entrypoint prints");
    surface.wait_for("File · src/main.rs, 1 line");
    finished(&mut surface);

    surface.type_at("and @missing.txt\r");
    surface.wait_for("the second answer");
    surface.wait_for("@missing.txt was sent as typed");
    finished(&mut surface);

    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    let requests = mock.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        last_message(&requests[0]),
        (
            "user".to_owned(),
            "look at @src/main.rs please\n\n<file path=\"src/main.rs\">\n\
             fn main() { println!(\"hi\"); }\n\n</file>"
                .to_owned()
        )
    );
    assert_eq!(
        last_message(&requests[1]),
        ("user".to_owned(), "and @missing.txt".to_owned())
    );

    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// A line can name a file and a skill together. Both reach the model, the skill ahead of the
/// line and the file after it, and the person is shown a row for each and the line as typed.
#[test]
fn a_line_sends_the_model_the_skill_and_the_file_it_names() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    std::fs::create_dir_all(scratch.path().join("src")).expect("a directory");
    std::fs::write(scratch.path().join("src/main.rs"), "fn main() {}\n").expect("a file");
    let skill = scratch.path().join(".servo/skills/demo");
    std::fs::create_dir_all(&skill).expect("a skill directory");
    std::fs::write(
        skill.join("SKILL.md"),
        "---\nname: demo\ndescription: Demonstrates a skill.\n---\n\nDo the demo steps.\n",
    )
    .expect("a skill file");
    let mock = Mock::start(vec![saying("the demo ran on the entrypoint")]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();

    surface.type_at("use /demo on @src/ma");
    surface.wait_for("@src/main.rs");
    surface.type_at("\t");
    surface.wait_for("use /demo on @src/main.rs ");
    surface.type_at("now\r");
    surface.wait_for("the demo ran on the entrypoint");
    finished(&mut surface);
    surface.wait_for("File \u{b7} src/main.rs, 1 line");
    surface.wait_for("Loaded 1 skill");
    let shown = surface.screen.text();
    assert_eq!(
        shown.matches("use /demo on @src/main.rs now").count(),
        1,
        "{shown}"
    );
    assert!(!shown.contains("Do the demo steps."), "{shown}");

    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    let requests = mock.requests();
    assert_eq!(requests.len(), 1);
    let (role, sent) = last_message(&requests[0]);
    assert_eq!(role, "user");
    let (loaded, line) = sent.split_once("\n\nARGUMENTS: ").expect("a skill's turn");
    assert!(loaded.contains("Do the demo steps."), "{sent}");
    assert_eq!(
        line,
        "use /demo on @src/main.rs now\n\n<file path=\"src/main.rs\">\nfn main() {}\n\n</file>"
    );

    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// Clearing starts over without losing the conversation: the new screen says nothing of
/// the session that was left, which is kept.
#[test]
fn clear_starts_over_and_keeps_the_session_it_leaves() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![saying("the first answer")]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();
    surface.type_at("first question\r");
    surface.wait_for("the first answer");
    finished(&mut surface);

    surface.type_at("/clear\r");
    surface.wait_until_gone("the first answer");
    let kept = only_session(scratch.path());
    let screen = surface.screen.text();
    assert!(!screen.contains(&kept), "{screen}");
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);

    assert_eq!(only_session(scratch.path()), kept);
}

/// The session that was cleared goes on closing behind the one that took its place, for as
/// long as its hooks take. It holds its log until then, so bringing it back waits for that,
/// and so does the process when the person leaves. All this in a surface that has its
/// sessions in its own process: elsewhere a session that was left simply goes on.
#[test]
fn a_session_closes_behind_the_one_that_took_its_place() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let go = scratch.path().join("go");
    let closed = scratch.path().join("closed");
    let config = scratch.path().join(".servo/config.json");
    std::fs::create_dir_all(config.parent().expect("the config directory"))
        .expect("a config directory");
    let script = "while [ ! -e \"$1\" ]; do sleep 0.05; done; echo closed >> \"$2\"";
    std::fs::write(
        &config,
        serde_json::json!({
            "hooks": { "handlers": [{
                "event": "session_end",
                "type": "command",
                "command": "/bin/sh",
                "args": ["-c", script, "sh", go.to_string_lossy(), closed.to_string_lossy()],
            }]}
        })
        .to_string(),
    )
    .expect("the user config");
    let count = || std::fs::read_to_string(&closed).map_or(0, |text| text.lines().count());

    let mock = Mock::start(vec![
        saying("the first answer"),
        saying("the second answer"),
        saying("the third answer"),
    ]);
    let home = scratch.path();
    let mut surface = Surface::start_env("servo", home, home, &[], &mock, |command| {
        command.env("FIXTURE_IN_PROCESS", "1");
    });
    surface.wait_until_ready();
    surface.type_at("first question\r");
    surface.wait_for("the first answer");
    finished(&mut surface);
    let first = only_session(scratch.path());

    surface.type_at("/clear\r");
    surface.wait_for("Closing first question");
    surface.type_at("second question\r");
    surface.wait_for("the second answer");
    finished(&mut surface);
    assert_eq!(count(), 0, "the first session is still being closed");

    surface.type_at(&format!("/resume {first}\r"));
    surface.wait_for("Closing first question");
    std::fs::write(&go, "").expect("the hook goes on");
    surface.wait_for("the first answer");
    let deadline = Instant::now() + PATIENCE;
    while count() < 2 {
        assert!(Instant::now() < deadline, "both that were left are closed");
        surface.settle(Duration::from_millis(10));
    }

    // A session runs its end hooks only when it has run a turn.
    surface.type_at("third question\r");
    surface.wait_for("the third answer");
    finished(&mut surface);
    std::fs::remove_file(&go).expect("the hook waits again");
    surface.type_at("/quit\r");
    let deadline = Instant::now() + PATIENCE;
    while surface.screen.alternate() {
        assert!(Instant::now() < deadline, "the terminal was not given back");
        surface.settle(Duration::from_millis(10));
    }
    assert_eq!(
        surface
            .child
            .try_wait()
            .expect("the child's status")
            .map(|status| status.exit_code()),
        None,
        "it is still closing the session"
    );
    std::fs::write(&go, "").expect("the hook goes on");
    assert_eq!(surface.wait_for_exit(), 0);
    assert_eq!(count(), 3, "no session is left open");
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
}

/// Leaving a resume gives the terminal back at once, and the process does not end before
/// what a killed servo left running has been stopped.
#[test]
fn leaving_a_resume_early_stops_what_a_killed_session_left_running() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![running_for(
        "while :; do echo beat >> beats.txt; sleep 0.1; done",
        "Keep writing",
    )]);
    let beats = scratch.path().join("beats.txt");
    let count = || std::fs::read_to_string(&beats).map_or(0, |text| text.lines().count());
    let wait_past = |floor: usize| {
        let deadline = Instant::now() + PATIENCE;
        while count() <= floor {
            assert!(Instant::now() < deadline, "the command is not writing");
            std::thread::sleep(Duration::from_millis(50));
        }
    };

    let mut killed = Surface::start(scratch.path(), &mock);
    killed.wait_until_ready();
    killed.type_at("start\r");
    wait_past(2);
    // The session's process stops what it started for every end it can answer. Only a kill
    // leaves the command behind.
    killed.hosts.kill();
    killed.wait_for_exit();
    wait_past(count());

    // Its record as a pipe, so that what was left is still being stopped until the record
    // is written into it, however long the person takes to leave.
    let record = guard_below(scratch.path()).expect("a record of the command");
    let written = std::fs::read(&record).expect("the record");
    std::fs::remove_file(&record).expect("the record goes");
    let made = std::process::Command::new("mkfifo").arg(&record).status();
    assert!(made.expect("mkfifo runs").success());

    let mut resumed = Surface::start_env(
        "servo",
        scratch.path(),
        scratch.path(),
        &["session", "resume"],
        &mock,
        |_| {},
    );
    resumed.wait_for(SETTLED);
    resumed.type_at("\u{3}\u{3}");
    let deadline = Instant::now() + PATIENCE;
    while resumed.screen.alternate() {
        assert!(Instant::now() < deadline, "the terminal was not given back");
        resumed.settle(Duration::from_millis(10));
    }
    assert_eq!(
        resumed
            .child
            .try_wait()
            .expect("the child's status")
            .map(|status| status.exit_code()),
        None,
        "it is still stopping what was left"
    );
    std::fs::write(&record, written).expect("the record is read");
    assert_eq!(resumed.wait_for_exit(), 0);

    let stopped = count();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(count(), stopped, "the command outlived the process");
}

/// The record of a running command that a session below `dir` keeps.
fn guard_below(dir: &Path) -> Option<std::path::PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?.flatten();
    entries.map(|entry| entry.path()).find_map(|path| {
        if path.is_symlink() || !path.is_dir() {
            return path
                .extension()
                .is_some_and(|end| end == "guard")
                .then_some(path);
        }
        guard_below(&path)
    })
}

/// Leave a surface with a key, and wait until the terminal is the person's again, with
/// the process still there.
fn leave_with_work_under_way(surface: &mut Surface) {
    surface.wait_for(SETTLED);
    surface.type_at("\u{3}\u{3}");
    let deadline = Instant::now() + PATIENCE;
    while surface.screen.alternate() {
        assert!(Instant::now() < deadline, "the terminal was not given back");
        surface.settle(Duration::from_millis(10));
    }
    let exited = surface.child.try_wait().expect("the child's status");
    assert!(exited.is_none(), "it is still at work: {exited:?}");
}

/// Signal `surface`, or type a key at it: Ctrl+C is a signal again once the terminal is
/// out of its raw mode.
fn stop_waiting(surface: &mut Surface, stop: &str) {
    match stop.starts_with('-') {
        true => signal(surface, stop),
        false => surface.type_at(stop),
    }
}

/// Nothing is on screen while the process deletes what a crashed run left, so a wait that
/// is long enough to notice says what it is for and how to end it, and ends at the next
/// signal. Nobody has to send one: left alone it sees the work through.
#[test]
fn a_long_wait_after_leaving_says_what_it_is_for_and_ends_at_a_second_signal() {
    use std::os::unix::fs::PermissionsExt;
    let workspace = Workspace::repo();
    let mock = Mock::start(vec![never()]);
    let running = workspace.spawn(&mock, &["run", "--no-session", "greet"]);
    agents::wait_until("the run asks the model", || mock.received() == 1);
    running.kill();
    assert_eq!(workspace.logs().len(), 1);

    // A git that takes until the test says so to look for what the run's agents held.
    let tools = tempfile::TempDir::new().expect("a tools directory");
    let go_on = tools.path().join("go-on");
    let real = std::process::Command::new("sh")
        .args(["-c", "command -v git"])
        .output()
        .expect("sh runs");
    let script = tools.path().join("git");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\ncase \"$*\" in *refs/servo/agents/*)\nn=0\n\
             while [ ! -e '{}' ] && [ $n -lt 600 ]; do sleep 0.1; n=$((n + 1)); done;; esac\n\
             exec '{}' \"$@\"\n",
            go_on.display(),
            String::from_utf8_lossy(&real.stdout).trim()
        ),
    )
    .expect("a tool");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("a mode");
    let path = format!(
        "{}:{}",
        tools.path().display(),
        std::env::var("PATH").unwrap_or_default()
    );

    for stop in ["\u{3}", "-TERM", "-HUP", ""] {
        let mut surface = Surface::start_env(
            "servo",
            &workspace.project,
            &workspace.home,
            &[],
            &mock,
            |command| {
                command.env("SERVO_HOME", &workspace.home);
                command.env("PATH", &path);
            },
        );
        leave_with_work_under_way(&mut surface);
        surface.wait_for("servo is still cleaning up after an earlier run");
        surface.wait_for("press Ctrl+C to stop waiting");
        if stop.is_empty() {
            std::fs::write(&go_on, "").expect("a file");
            assert_eq!(surface.wait_for_exit(), 0);
            assert!(workspace.logs().is_empty(), "the run is deleted");
        } else {
            stop_waiting(&mut surface, stop);
            assert_eq!(surface.wait_for_exit(), 3, "{stop:?}");
            assert_eq!(workspace.logs().len(), 1, "it is left to the next start");
        }
    }
}

/// A session half open can only be put away once it is open, so leaving then waits for
/// it: seen through it is closed, and at a second signal the wait is over.
#[test]
fn leaving_while_the_session_opens_says_so_and_ends_at_a_second_signal() {
    for stop in ["\u{3}", "-TERM", ""] {
        let scratch = tempfile::TempDir::new().expect("a scratch directory");
        // A system prompt that takes until the test says so.
        let pipe = scratch.path().join("prompt");
        let made = std::process::Command::new("mkfifo")
            .arg(&pipe)
            .status()
            .expect("mkfifo runs");
        assert!(made.success());
        let mock = Mock::start(Vec::new());
        let home = scratch.path();
        let mut surface = Surface::start_env("servo-fixture", home, home, &[], &mock, |command| {
            command.env("FIXTURE_PROMPT_WAITS_FOR", &pipe);
        });
        surface.wait_for("Starting a new session");
        leave_with_work_under_way(&mut surface);
        surface.wait_for("servo is still closing the session you left");
        surface.wait_for("press Ctrl+C to stop waiting");
        if stop.is_empty() {
            // Who opens a pipe waits for its other end, and that is all it waits for here.
            let other_end = std::fs::OpenOptions::new().write(true).open(&pipe);
            // Gone before the wait ends, so nothing waits for it again.
            std::fs::remove_file(&pipe).expect("the pipe");
            drop(other_end.expect("it is being read"));
            assert_eq!(surface.wait_for_exit(), 0);
        } else {
            stop_waiting(&mut surface, stop);
            assert_eq!(surface.wait_for_exit(), 3, "{stop:?}");
        }
    }
}

/// Trust that was given is written down whether or not the person stays for it.
#[test]
fn leaving_while_a_trust_answer_is_written_says_so_and_sees_it_through() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let home = scratch.path().join("home");
    let project = scratch.path().join("project");
    for directory in [&home, &project.join(".git")] {
        std::fs::create_dir_all(directory).expect("a directory");
    }
    let mock = Mock::start(Vec::new());
    let mut surface = Surface::start_in(&project, &home, &[], &mock);
    surface.wait_for("Trust this project");
    let store = Unsettled::at(&home);
    surface.trust_the_project();
    let pipe = store.asked();

    leave_with_work_under_way(&mut surface);
    surface.wait_for("servo is still acting on your trust answer");
    surface.wait_for("press Ctrl+C to stop waiting");
    store.settle(pipe);
    assert_eq!(surface.wait_for_exit(), 0);
    assert!(store.granted());
}

/// A fake clipboard tool on the path, named for the platform the test runs on.
fn clipboard_tool(dir: &Path) -> (&'static str, std::path::PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let name = if cfg!(target_os = "macos") {
        "pbcopy"
    } else {
        "wl-copy"
    };
    let copied = dir.join("copied");
    let script = dir.join(name);
    std::fs::write(
        &script,
        format!("#!/bin/sh\ncat > '{}'\n", copied.display()),
    )
    .expect("a tool");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("a mode");
    // A new executable's first run is slow on macOS, and on a busy machine can
    // outlast what the app gives a clipboard tool. Spend that run where nothing is
    // timing it.
    let warmed = std::process::Command::new(&script)
        .stdin(std::process::Stdio::null())
        .status()
        .expect("the tool runs");
    assert!(warmed.success(), "the tool failed: {warmed}");
    std::fs::remove_file(&copied).expect("what that run wrote");
    (name, copied)
}

/// `/copy` pipes the last reply, as the Markdown the model wrote, to the machine's
/// own clipboard tool and says which tool it used, and a number reaches back to an
/// earlier reply.
#[test]
fn copy_pipes_the_reply_as_it_was_written_to_the_clipboard_tool() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let tools = tempfile::TempDir::new().expect("a tools directory");
    let (tool, copied) = clipboard_tool(tools.path());
    let raw = "## Result\n\nrun `cargo test` first";
    let mock = Mock::start(vec![saying(raw), saying("a later answer")]);
    let path = format!(
        "{}:{}",
        tools.path().display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let mut surface = Surface::start_env(
        "servo",
        scratch.path(),
        scratch.path(),
        &[],
        &mock,
        |command| {
            command.env("PATH", &path);
            command.env("WAYLAND_DISPLAY", "wayland-0");
        },
    );
    surface.wait_until_ready();
    surface.type_at("what now\r");
    surface.wait_for("run cargo test first");
    finished(&mut surface);
    surface.type_at("and then\r");
    surface.wait_for("a later answer");
    finished(&mut surface);

    surface.type_at("/copy 2\r");
    surface.wait_for(&format!("with {tool}."));
    let deadline = Instant::now() + PATIENCE;
    while std::fs::read_to_string(&copied).unwrap_or_default() != raw {
        assert!(Instant::now() < deadline, "the tool never got the reply");
        std::thread::sleep(Duration::from_millis(20));
    }

    surface.type_at("/copy 3\r");
    surface.wait_for("there are only 2 replies to copy");
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// Over `ssh` a tool on this machine would fill the wrong clipboard, so the
/// terminal is asked instead, with the reply in base64 in an OSC 52 escape, and
/// the surface says it can only have asked.
/// A line that the screen had to break is copied as the one line it is, and the
/// key that copies in other programs does not stop or quit anything here.
#[test]
fn a_drag_copies_what_it_goes_over() {
    use base64::Engine as _;

    let said = "Every request goes through the same door, and the door counts how many \
                came in during the last minute before it lets one more in.";
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![saying(said)]);
    let mut surface = Surface::start_env(
        "servo",
        scratch.path(),
        scratch.path(),
        &[],
        &mock,
        |command| {
            command.env("SSH_TTY", "/dev/pts/9");
        },
    );
    surface.wait_until_ready();
    surface.type_at("greet\r");
    surface.wait_for("one more in.");
    finished(&mut surface);

    let shown = surface.screen.text();
    let place = |words: &str| {
        let (row, line) = shown
            .lines()
            .enumerate()
            .find(|(_, line)| line.contains(words))
            .expect("the words are on the screen");
        let before = &line[..line.find(words).expect("the words")];
        (before.chars().count() + 1, row + 1)
    };
    let (left, top) = place("Every");
    let (right, bottom) = place("more in.");
    assert_ne!(top, bottom, "the line is broken: {shown}");
    let right = right + "more in.".len() - 1;
    surface.type_at(&format!("\u{1b}[<0;{left};{top}M"));
    surface.type_at(&format!("\u{1b}[<32;{right};{bottom}M"));
    surface.type_at(&format!("\u{1b}[<0;{right};{bottom}m"));
    surface.wait_for("Hold Shift");
    let asked = format!(
        "\u{1b}]52;c;{}\u{7}",
        base64::engine::general_purpose::STANDARD.encode(said)
    );
    assert_eq!(surface.raw.matches(&asked).count(), 1, "{:?}", surface.raw);

    surface.type_at("\u{3}");
    surface.settle(Duration::from_millis(300));
    assert_eq!(surface.raw.matches(&asked).count(), 2, "{:?}", surface.raw);
    assert!(!surface.screen.text().contains("again to quit"));

    surface.type_at("\u{1b}");
    surface.settle(Duration::from_millis(100));
    surface.type_at("\u{3}");
    surface.wait_for("Press Ctrl+C again to quit");
    surface.type_at("\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

#[test]
fn copy_asks_the_terminal_over_ssh() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let tools = tempfile::TempDir::new().expect("a tools directory");
    let (_, copied) = clipboard_tool(tools.path());
    let mock = Mock::start(vec![saying("hello")]);
    let path = format!(
        "{}:{}",
        tools.path().display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let mut surface = Surface::start_env(
        "servo",
        scratch.path(),
        scratch.path(),
        &[],
        &mock,
        |command| {
            command.env("PATH", &path);
            command.env("WAYLAND_DISPLAY", "wayland-0");
            command.env("SSH_TTY", "/dev/pts/9");
        },
    );
    surface.wait_until_ready();
    surface.type_at("greet\r");
    surface.wait_for("hello");
    finished(&mut surface);

    surface.type_at("/copy\r");
    surface.wait_for("Asked the terminal to copy the reply, 5 characters");
    assert!(
        surface.raw.contains("\u{1b}]52;c;aGVsbG8=\u{7}"),
        "the escape went to the terminal"
    );
    assert!(!copied.exists(), "the tool on this machine was not used");
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// The whole shell-escape journey, against the real binary and a scripted model: a
/// line typed with a `!` runs as a command and shows what it printed without
/// spending a turn, Ctrl+C stops one that runs long and hands the surface back, and
/// the model reads what the person ran with the next turn it is sent.
#[test]
fn a_bang_line_runs_a_command_without_a_turn_and_the_model_reads_it_next() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![saying("the command printed output")]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();

    surface.type_at("!printf 'out%s' put");
    surface.wait_for("Enter Run");
    surface.type_at("\r");
    surface.wait_for("$  printf 'out%s' put");
    surface.wait_for("output");
    // Done when its mark says so: Ctrl+C is a stop key while a command runs.
    surface.wait_for("\u{2713}");
    finished(&mut surface);
    assert_eq!(mock.received(), 0, "a command is not a turn");

    surface.type_at("!sleep 30\r");
    surface.wait_for("$  sleep 30");
    surface.type_at("\u{3}");
    surface.wait_for("\u{25a0}");
    finished(&mut surface);

    surface.type_at("what did that print\r");
    surface.wait_for("the command printed output");
    finished(&mut surface);
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());

    let requests = mock.requests();
    assert_eq!(requests.len(), 1);
    let messages = requests[0]["messages"].as_array().expect("messages");
    let said: Vec<String> = messages
        .iter()
        .filter(|message| message["role"] == "user")
        .map(|message| message["content"].as_str().unwrap_or_default().to_owned())
        .collect();
    assert_eq!(said.len(), 3, "two commands and the line: {said:?}");
    assert!(
        said[0].starts_with("<shell command=\"printf 'out%s' put\">") && said[0].contains("output"),
        "{}",
        said[0]
    );
    assert!(
        said[1].starts_with("<shell command=\"sleep 30\">"),
        "{}",
        said[1]
    );
    assert_eq!(said[2], "what did that print");

    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// Writing a prompt in the editor, against the real binary: Ctrl+E hands the
/// terminal over, what the editor leaves in the file replaces the line, the surface
/// is whole again afterwards, and the line goes to the model as it was written.
#[test]
fn ctrl_e_writes_the_line_in_the_editor_and_the_surface_comes_back() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![saying("got the written prompt")]);
    let mut surface = Surface::start_env(
        "servo",
        scratch.path(),
        scratch.path(),
        &[],
        &mock,
        |command| {
            // The editor is whatever `$EDITOR` says, run by a shell with the file after
            // it: this one writes a prompt of two lines into it.
            command.env("EDITOR", "printf 'written in\\nthe editor\\n' >");
        },
    );
    surface.wait_until_ready();
    surface.type_at("a draft to replace");
    surface.wait_for("a draft to replace");

    surface.type_at("\u{5}");
    surface.wait_for("written in");
    surface.wait_for("the editor");
    surface.wait_until_gone("a draft to replace");
    surface.wait_for(SETTLED);

    surface.type_at("\r");
    surface.wait_for("got the written prompt");
    surface.wait_until_idle();
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    assert_eq!(
        last_message(&mock.requests()[0]),
        ("user".to_owned(), "written in\nthe editor".to_owned())
    );

    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// A process that is stopped leaves the shell a terminal that works, and is whole again once
/// it goes on.
#[test]
fn a_stopped_surface_gives_the_terminal_back_until_it_goes_on() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();
    surface.type_at("a draft");
    surface.wait_for("a draft");
    let id = surface.child.process_id().expect("it runs").to_string();
    let signal = |name: &str| {
        let sent = std::process::Command::new("kill")
            .args([name, &id])
            .status();
        assert!(sent.expect("kill runs").success());
    };
    surface.raw.clear();
    signal("-TSTP");
    surface.wait_for_paint("\x1b[?1049l");
    assert!(surface.raw.contains("\x1b[?1003l"), "{:?}", surface.raw);
    let is_stopped = || {
        let state = std::process::Command::new("ps")
            .args(["-o", "stat=", "-p", &id])
            .output()
            .expect("ps runs");
        String::from_utf8_lossy(&state.stdout)
            .trim()
            .starts_with('T')
    };
    let give_up = Instant::now() + PATIENCE;
    while !is_stopped() {
        assert!(Instant::now() < give_up, "it never stopped");
        std::thread::sleep(Duration::from_millis(10));
    }
    surface.raw.clear();
    signal("-CONT");
    surface.wait_for_paint("\x1b[?1049h");
    surface.wait_for("a draft");
    surface.type_at(" goes on");
    surface.wait_for("a draft goes on");
    surface.type_at("\u{3}");
    surface.wait_until_gone("a draft goes on");
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// An editor that fails leaves the line as it was and says so, and a person with no
/// editor is told how to have one.
#[test]
fn a_failed_editor_changes_nothing_and_no_editor_says_how_to_have_one() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    let mut surface = Surface::start_env(
        "servo",
        scratch.path(),
        scratch.path(),
        &[],
        &mock,
        |command| {
            command.env("VISUAL", "exit 4;");
        },
    );
    surface.wait_until_ready();
    surface.type_at("keep this line");
    surface.type_at("\u{5}");
    surface.wait_for("exited with status 4, so the line is as it was");
    surface.wait_for("keep this line");
    // The first Ctrl+C throws the draft away, and the second leaves.
    surface.type_at("\u{3}");
    surface.wait_until_gone("keep this line");
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);

    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();
    surface.type_at("x");
    surface.type_at("\u{5}");
    surface.wait_for("neither $VISUAL nor $EDITOR names an editor");
    surface.wait_for("set one, such as EDITOR=vi");
    surface.type_at("\u{3}");
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// A surface started inside a worktree removes it and carries on from the main
/// checkout: a command that reads the working directory still works.
#[test]
fn the_worktree_servo_was_started_in_can_be_removed() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let base = scratch.path().canonicalize().expect("a canonical scratch");
    let home = base.join("home");
    let repo = base.join("proj");
    for directory in [&home.join(".servo"), &repo] {
        std::fs::create_dir_all(directory).expect("a directory");
    }
    git_in(&repo, &["init", "--quiet", "--initial-branch=main"]);
    git_in(
        &repo,
        &["commit", "--quiet", "--allow-empty", "-m", "first"],
    );
    let mock = Mock::start(Vec::new());

    let mut surface = Surface::start_in(&repo, &home, &[], &mock);
    surface.trust_the_project();
    surface.wait_until_ready();
    surface.type_at("/worktree new fix\r");
    surface.wait_for("Opened a new session in");
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);

    let worktree = home.join(".servo/worktrees/proj/agents/fix");
    let mut surface = Surface::start_in(&worktree, &home, &[], &mock);
    surface.wait_until_ready();
    surface.type_at("/worktree rm agents/fix\r");
    surface.wait_for("Remove worktree");
    surface.type_at("\u{1b}[B");
    surface.press_until_gone("\r", "Remove worktree");
    surface.wait_for("deleted branch");
    assert!(!worktree.exists());
    surface.type_at("/config ls\r");
    surface.wait_for("The user config sets nothing");
    // The surface writes this one itself.
    surface.type_at("/theme light\r");
    surface.wait_for("The theme is now light");
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// The person is told that the worktree is in use and stays in their session, although
/// no list shows the run that uses it.
#[test]
fn a_worktree_an_unsaved_run_works_in_is_not_removed_and_not_left() {
    let workspace = Workspace::repo();
    let mock = Mock::start(vec![runs("echo made > made; exec sleep 60")]);
    let args = ["run", "--no-session", "--worktree=parser", "make it"];
    let run = workspace.spawn(&mock, &args);
    let worktree = workspace.worktree("parser");
    agents::wait_until("the run is in its command", || {
        worktree.join("made").exists()
    });

    let mut surface =
        Surface::start_env("servo", &worktree, &workspace.home, &[], &mock, |command| {
            command.env("SERVO_HOME", &workspace.home);
            command.env("GIT_CONFIG_GLOBAL", "/dev/null");
        });
    surface.trust_the_project();
    surface.wait_for(SETTLED);
    surface.type_at("/worktree ls\r");
    // The number alone: the table wraps the cell around it.
    surface.wait_for(&format!("{})", run.pid()));
    surface.type_at("/worktree rm agents/parser\r");
    surface.wait_for("so it is not removed");
    assert!(worktree.exists());

    // Still the session that works in the worktree.
    surface.type_at("/worktree\r");
    surface.wait_for("You are here");
    surface.type_at("\r");
    // Both are in it: this session, and the run by what it was asked.
    surface.wait_for_row("this one", &["Session"]);
    surface.wait_for_row("make it", &["Session"]);
    surface.press_until_gone("\u{1b}", "\u{256d} Worktrees ");
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
    run.kill();
}

/// What a removal takes is read on a page when it is too long to read around the
/// list, and the list behind it still starts on keeping the worktree.
#[test]
fn a_long_removal_report_opens_on_a_page_before_the_list() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let base = scratch.path().canonicalize().expect("a canonical scratch");
    let home = base.join("home");
    let repo = base.join("proj");
    for directory in [&home.join(".servo"), &repo] {
        std::fs::create_dir_all(directory).expect("a directory");
    }
    git_in(&repo, &["init", "--quiet", "--initial-branch=main"]);
    git_in(
        &repo,
        &["commit", "--quiet", "--allow-empty", "-m", "first"],
    );
    let mock = Mock::start(Vec::new());

    let mut surface = Surface::start_in(&repo, &home, &[], &mock);
    surface.trust_the_project();
    surface.wait_until_ready();
    surface.type_at("/worktree new fix\r");
    surface.wait_for("Opened a new session in");
    // A line sent before the session is there waits for it, and a list that a waiting line
    // opens takes no `Enter` until a row is marked.
    surface.wait_for("⤷ agents/fix");
    surface.wait_until_idle();
    let worktree = home.join(".servo/worktrees/proj/agents/fix");
    for number in 0..12 {
        std::fs::write(worktree.join(format!("note-{number}")), "x").expect("a file");
    }
    surface.type_at("/worktree rm agents/fix\r");
    surface.wait_for("What removing this worktree takes");
    surface.press_until_gone("\u{1b}", "What removing this worktree takes");
    surface.wait_for("Remove worktree");
    surface.press_until_gone("\r", "Remove worktree");
    surface.wait_for("Nothing was removed");
    assert!(worktree.join("note-0").exists());
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// The first prompt moves the session to a fresh checkout, which has neither a file that git
/// does not track nor a change that was not committed. What the prompt names is read where it
/// was typed, and what a later one names is read where the session works.
#[test]
fn the_files_of_the_prompt_that_moves_a_session_are_the_ones_the_person_sees() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let base = scratch.path().canonicalize().expect("a canonical scratch");
    let home = base.join("home");
    let repo = base.join("proj");
    for directory in [&home.join(".servo"), &repo] {
        std::fs::create_dir_all(directory).expect("a directory");
    }
    std::fs::write(
        home.join(".servo/config.json"),
        r#"{ "worktree": { "auto": true } }"#,
    )
    .expect("a user config");
    git_in(&repo, &["init", "--quiet", "--initial-branch=main"]);
    std::fs::write(repo.join("README"), "as committed\n").expect("a file");
    git_in(&repo, &["add", "README"]);
    git_in(&repo, &["commit", "--quiet", "-m", "first"]);
    std::fs::write(repo.join("README"), "as changed\n").expect("a change");
    std::fs::write(repo.join("notes.txt"), "never added\n").expect("an untracked file");
    let mock = Mock::start(vec![saying("read both"), saying("read again")]);

    let mut surface = Surface::start_in(&repo, &home, &[], &mock);
    surface.trust_the_project();
    surface.wait_until_ready();
    turn(&mut surface, "read @notes.txt and @README now", "read both");
    assert_eq!(worktrees_of(&home).len(), 1, "the prompt moved the session");
    turn(&mut surface, "once more @README please", "read again");

    let sent: Vec<String> = mock
        .requests()
        .iter()
        .map(|request| last_message(request).1)
        .collect();
    assert_eq!(
        sent,
        [
            "read @notes.txt and @README now\n\n\
             <file path=\"notes.txt\">\nnever added\n\n</file>\n\n\
             <file path=\"README\">\nas changed\n\n</file>",
            "once more @README please\n\n<file path=\"README\">\nas committed\n\n</file>",
        ]
    );
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// An automatic worktree that does not come out trusted says which file differs,
/// as the one `/worktree new` makes does: here a custom agent has an edit
/// that was trusted but never committed.
#[test]
fn an_automatic_worktree_that_is_not_trusted_says_why() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let base = scratch.path().canonicalize().expect("a canonical scratch");
    let home = base.join("home");
    let repo = base.join("proj");
    let agents = repo.join(".agents/agents");
    for directory in [&home.join(".servo"), &agents] {
        std::fs::create_dir_all(directory).expect("a directory");
    }
    std::fs::write(
        home.join(".servo/config.json"),
        r#"{ "worktree": { "auto": true } }"#,
    )
    .expect("a user config");
    let write = |body: &str| {
        let agent = format!("---\nname: hello\ndescription: Say hello.\n---\n{body}\n");
        std::fs::write(agents.join("hello.md"), agent).expect("an agent");
    };
    write("Say hello.");
    git_in(&repo, &["init", "--quiet", "--initial-branch=main"]);
    git_in(&repo, &["add", ".agents"]);
    git_in(&repo, &["commit", "--quiet", "-m", "first"]);
    write("Say hello twice.");
    let mock = Mock::start(vec![saying("answered in the worktree")]);

    let mut surface = Surface::start_in(&repo, &home, &[], &mock);
    surface.trust_the_project();
    surface.wait_until_ready();
    turn(&mut surface, "hello", "answered in the worktree");
    // One word of the warning, which no wrap can split.
    surface.wait_for("differs");
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// With `worktree.auto` on, a command typed before the first prompt settles where
/// the session belongs first: it runs in the worktree, and the prompt that follows
/// is sent in the same session, so the model is told what the command printed.
#[test]
fn a_command_before_the_first_prompt_runs_in_the_worktree_the_prompt_goes_to() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let base = scratch.path().canonicalize().expect("a canonical scratch");
    let home = base.join("home");
    let repo = base.join("proj");
    for directory in [&home.join(".servo"), &repo] {
        std::fs::create_dir_all(directory).expect("a directory");
    }
    std::fs::write(
        home.join(".servo/config.json"),
        r#"{ "worktree": { "auto": true } }"#,
    )
    .expect("a user config");
    git_in(&repo, &["init", "--quiet", "--initial-branch=main"]);
    std::fs::write(repo.join("README"), "hello\n").expect("a file");
    git_in(&repo, &["add", "README"]);
    git_in(&repo, &["commit", "--quiet", "-m", "first"]);
    let worktrees = home.join(".servo/worktrees/proj");
    let mock = Mock::start(vec![asserting(
        "answered after the command",
        body(
            &format!(
                "<shell command=\\\"pwd\\\">\\n{}",
                worktrees.to_string_lossy()
            ),
            None,
        ),
    )]);

    let mut surface = Surface::start_in(&repo, &home, &[], &mock);
    surface.trust_the_project();
    surface.wait_until_ready();
    surface.type_at("!pwd\r");
    surface.wait_for("\u{2713}");
    finished(&mut surface);
    let made = worktrees_of(&home);
    assert_eq!(made.len(), 1, "the command settled the placement: {made:?}");
    assert_eq!(mock.received(), 0, "a command is not a model request");

    surface.type_at("what did it print\r");
    surface.wait_for("answered after the command");
    surface.wait_until_idle();
    assert_eq!(worktrees_of(&home).len(), 1, "one session, one worktree");
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// A session in which the person only ran commands is a session that went well: it
/// leaves with success, as one that ran no turn does, and so does the one that takes its
/// place when it is cleared.
#[test]
fn a_session_of_only_commands_exits_cleanly_and_can_be_cleared() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();
    surface.type_at("!printf 'done%s' now\r");
    surface.wait_for("donenow");
    // Finished, not just printing: Ctrl+C stops a command that is still running.
    surface.wait_for("\u{2713}");
    finished(&mut surface);
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0, "a command is not a failed turn");
    assert_eq!(mock.received(), 0);

    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();
    surface.type_at("!printf 'again%s' now\r");
    surface.wait_for("againnow");
    surface.wait_for("\u{2713}");
    finished(&mut surface);
    surface.type_at("/clear\r");
    surface.wait_until_gone("againnow");
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// Answer the question asked before a line that reads a secret, where there is a sandbox.
fn past_the_sandbox(surface: &mut Surface) {
    if !harness::has_sandbox() {
        return;
    }
    surface.wait_for("Run once without the sandbox");
    surface.mark("\u{1b}[B", "Run once");
    surface.press_until_gone("\r", "Run once without the sandbox");
}

/// `!servo secret get` is a person's to run: a program it is piped into gets the
/// real value, and the screen, the log, and the model get only the marker, for a
/// value no pattern recognizes. The sandbox keeps a command from the store,
/// so there the person is asked before the line runs: a pipe's status is its last
/// program's, so a refusal inside one would hand that program nothing.
#[test]
fn a_secret_a_person_prints_pipes_whole_and_is_redacted_everywhere_else() {
    const VALUE: &str = "plumorchardlantern";
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![saying("noted")]);
    let mut set = harness::command_for("servo-fixture", scratch.path(), &mock.base_url())
        .args(["secret", "set", "mock/plain"])
        .stdin(std::process::Stdio::piped())
        .spawn()
        .expect("secret set starts");
    set.stdin
        .take()
        .expect("its input")
        .write_all(VALUE.as_bytes())
        .expect("the value is read");
    assert!(set.wait().expect("secret set ends").success());

    let mut surface = Surface::start_fixture(scratch.path(), &mock);
    surface.wait_until_ready();
    surface.type_at("!servo-fixture secret get mock/plain\r");
    past_the_sandbox(&mut surface);
    surface.wait_for("[redacted]");
    finished(&mut surface);
    surface.type_at("!printf 'piped %s bytes' $(servo-fixture secret get mock/plain | wc -c)\r");
    past_the_sandbox(&mut surface);
    surface.wait_for(&format!("piped {} bytes", VALUE.len()));
    finished(&mut surface);
    surface.type_at("what did those print\r");
    surface.wait_for("noted");
    finished(&mut surface);
    surface.type_at("/quit\r");
    assert_eq!(surface.wait_for_exit(), 0);

    assert!(!surface.raw.contains(VALUE), "the screen showed the value");
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    let sent = mock.requests()[0].to_string();
    assert!(sent.contains("[redacted]"), "{sent}");
    assert!(!sent.contains(VALUE), "the model was sent the value");
    let log = std::fs::read_to_string(
        scratch
            .path()
            .join(".servo/sessions")
            .join(only_session(scratch.path()))
            .join("events.jsonl"),
    )
    .expect("the session log");
    assert!(!log.contains(VALUE), "{log}");
}

/// A turn that carried files shows them when its session is resumed in the
/// terminal: the rows are the only place the surface says what was submitted
/// with the words.
#[test]
fn a_resumed_session_shows_the_files_its_turn_carried() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let home = scratch.path().join("home");
    let work = scratch.path().join("work");
    for directory in [&home, &work] {
        std::fs::create_dir_all(directory).expect("a project directory");
    }
    std::fs::write(work.join("shot.png"), b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR").expect("an image");
    std::fs::write(work.join("spec.pdf"), b"%PDF-1.4\n%%EOF\n").expect("a pdf");

    let mock = Mock::start(vec![saying("seen both")]);
    let mut first = Surface::start_in(
        &work,
        &home,
        &[
            "run",
            "--json",
            "--attach",
            "shot.png",
            "--attach",
            "spec.pdf",
            "describe both",
        ],
        &mock,
    );
    assert_eq!(first.wait_for_exit(), 0, "the turn carried both files");
    drop(first);

    let id = only_session(&home);
    let mut surface = Surface::start_in(&work, &home, &["session", "resume", &id], &mock);
    surface.wait_for("describe both");
    surface.wait_for("Image · shot.png");
    surface.wait_for("PDF · spec.pdf");
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// A request the model's window refused is named by the next tool result of the
/// same live session, in the place of a percentage the refused request never
/// reported. The flag lives in the session, not the log, and a headless run has
/// one turn, so only a surface that takes a second line reaches it.
#[test]
fn a_refused_for_length_turn_is_named_by_the_next_tool_result() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![
        Reply {
            status: Some(400),
            error_body: Some(serde_json::json!({"error": {
                "type": "invalid_request_error",
                "code": "context_length_exceeded",
                "message": "the request is longer than the window",
            }})),
            ..Reply::default()
        },
        running("echo hello"),
        asserting(
            "made room",
            Assert {
                last_tool_result: Some(
                    "the endpoint refused the last request as too long for the model".to_owned(),
                ),
                ..Assert::default()
            },
        ),
    ]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();

    surface.type_at("a task that does not fit\r");
    surface.wait_for("the request is longer than the");
    surface.wait_for(SETTLED);
    // One request: a request the window refused is not retried.
    assert_eq!(mock.received(), 1);

    turn(&mut surface, "try again", "made room");

    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    assert_eq!(mock.received(), 3);
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
    let log = session_log(scratch.path());
    assert!(log.contains(r#""error_kind":"context_length""#), "{log}");
}

/// Wait until the mock has been asked `count` times: a request in flight is not
/// something the screen shows, and a test that cancels one has to know it was sent.
fn wait_for_requests(mock: &Mock, count: usize) {
    let deadline = Instant::now() + PATIENCE;
    while mock.received() < count {
        assert!(
            Instant::now() < deadline,
            "the model was asked {} times, not {count}",
            mock.received()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The whole side-question journey against the real binary and a scripted model: a
/// question typed after a turn is answered in a sidebar that closes with Esc and that `/btw`
/// opens again without asking anything, the request carries the conversation and the same tools plus the question, and
/// neither the question nor the answer is in the transcript the next turn sends, in
/// the log, or in a session of their own.
#[test]
fn a_side_question_is_answered_in_a_box_and_leaves_no_trace() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![
        says("the build is green"),
        says("you asked whether the build is green"),
        asserting(
            "all clear",
            body("the build is green", Some("what did I just ask")),
        ),
    ]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();
    turn(&mut surface, "is the build green", "the build is green");

    surface.type_at("/btw what did I just ask\r");
    surface.wait_for("you asked whether the build is green");
    surface.type_at("\u{1b}");
    surface.wait_until_gone("you asked whether the build is green");
    assert!(
        !surface.screen.text().contains("what did I just ask"),
        "the line that asked is still on screen:\n{}",
        surface.screen.text()
    );
    surface.type_at("/btw\r");
    surface.wait_for("you asked whether the build is green");
    surface.type_at("\u{1b}");
    surface.wait_until_gone("you asked whether the build is green");

    turn(&mut surface, "and now", "all clear");
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());

    let requests = mock.requests();
    assert_eq!(
        requests.len(),
        3,
        "the turn, the side question, the next turn"
    );
    assert!(
        requests[0]["tools"].is_array(),
        "the turn offers the tool, or the comparison below proves nothing"
    );
    assert_eq!(
        requests[1]["tools"], requests[0]["tools"],
        "the side question keeps the tool schema, so the provider's cache covers the conversation"
    );
    assert_eq!(
        requests[1]["messages"].as_array().expect("messages").len(),
        4,
        "the system prompt, the turn, its answer, and the question"
    );
    let (role, text) = last_message(&requests[1]);
    assert_eq!(role, "user");
    assert!(text.contains("what did I just ask"), "{text}");
    assert_eq!(
        requests[2]["messages"].as_array().expect("messages").len(),
        4,
        "the next turn is the conversation plus its own line, and nothing of the side question"
    );

    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
    let logs = session_log_with_children(scratch.path());
    assert!(
        !logs.contains("what did I just ask"),
        "the question is in a log"
    );
    assert!(
        !logs.contains("you asked whether the build is green"),
        "the answer is in a log"
    );
    assert_eq!(
        logs.matches(r#""purpose":"btw""#).count(),
        1,
        "what the question used is recorded: {logs}"
    );
    only_session(scratch.path());
}

/// A question asked while a command is running is answered without waiting for it:
/// the box shows the answer while the turn is still going, the request leaves the
/// unfinished call out, and the turn then finishes as if nothing had been asked.
#[test]
fn a_side_question_asked_over_a_running_turn_leaves_the_turn_alone() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![
        running("sleep 3"),
        says("a build script is running"),
        saying("the build finished"),
    ]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();

    surface.type_at("start the build\r");
    surface.wait_for("Executing");
    surface.type_at("/btw what is running\r");
    surface.wait_for("a build script is running");
    assert!(
        surface.screen.text().contains("Executing"),
        "the turn is still going behind the box"
    );
    surface.type_at("\u{1b}");
    surface.wait_until_gone("a build script is running");

    surface.wait_for("the build finished");
    surface.wait_for(SETTLED);
    surface.wait_until_idle();
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());

    let requests = mock.requests();
    assert_eq!(requests.len(), 3, "two rounds and a side question");
    let side = requests[1]["messages"].as_array().expect("messages");
    assert_eq!(
        side.len(),
        3,
        "the system prompt, the turn's line, and the question: the call still running is left out"
    );
    assert!(
        side.iter().all(|message| message["role"] != "tool"),
        "no result the model has not been given yet"
    );
    let round = requests[2]["messages"].as_array().expect("messages");
    assert_eq!(
        round[round.len() - 1]["role"],
        "tool",
        "the turn's second round is the command's result, with nothing of the question"
    );
    assert!(
        !requests[2].to_string().contains("what is running"),
        "the side question is not in the turn's request"
    );

    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// Esc before the answer lands leaves the question out: the prompt is free meanwhile, the
/// status row says when it is answered, and `/btw` opens it to put the answer in the prompt.
#[test]
fn a_side_question_that_was_closed_is_answered_and_put_in_the_prompt() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![
        says("the build is green"),
        Reply {
            delay_ms: 1_500,
            ..says("it was flaky once")
        },
    ]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();
    turn(&mut surface, "is the build green", "the build is green");

    surface.type_at("/btw is it flaky\r");
    wait_for_requests(&mock, 2);
    surface.type_at("\u{1b}");
    surface.wait_for("/btw is still thinking");
    surface.type_at("my draft");
    surface.wait_for("/btw has your answer");
    assert!(!surface.screen.text().contains("it was flaky once"));

    for _ in "my draft".chars() {
        surface.type_at("\u{7f}");
    }
    surface.type_at("/btw\r");
    surface.wait_for("Put in prompt");
    surface.type_at("p");
    surface.wait_for("Nothing was sent");
    assert!(surface.screen.text().contains("it was flaky once"));
    assert_eq!(mock.received(), 2, "nothing was asked of the model for it");
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
}

/// Ctrl+C before the answer lands cancels the question, and the surface
/// carries on: the next turn is answered and its request holds nothing of it.
#[test]
fn ctrl_c_before_the_answer_arrives_cancels_the_question() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![
        says("the build is green"),
        slow_reply(),
        asserting("all clear", body("the build is green", Some("is it flaky"))),
    ]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();
    turn(&mut surface, "is the build green", "the build is green");

    surface.type_at("/btw is it flaky\r");
    wait_for_requests(&mock, 2);
    surface.type_at("\u{3}");
    surface.wait_for("Stopped the side question");

    turn(&mut surface, "and now", "all clear");
    assert!(
        !surface.screen.text().contains("too late"),
        "the answer that was cancelled is never shown"
    );
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
    assert!(!session_log_with_children(scratch.path()).contains("is it flaky"));
}

/// A session with no message has nothing to ask about, and says so rather than
/// opening a box.
#[test]
fn a_side_question_before_any_message_says_there_is_nothing_to_ask_about() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();

    surface.type_at("/btw anything there\r");
    surface.wait_for("nothing to fork");
    assert_eq!(mock.received(), 0, "nothing was asked of the model");

    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// A build with the plugin off has no `/btw`, and nothing is asked of the model.
#[test]
fn a_session_with_the_btw_plugin_disabled_has_no_side_questions() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    std::fs::create_dir_all(scratch.path().join(".servo")).expect("a servo home");
    std::fs::write(
        scratch.path().join(".servo/config.json"),
        r#"{"btw": {"disabled": true}}"#,
    )
    .expect("a user config");
    let mock = Mock::start(vec![says("the build is green")]);
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();
    turn(&mut surface, "is the build green", "the build is green");

    surface.type_at("/btw is it flaky\r");
    surface.wait_for("there is no /btw");
    assert_eq!(mock.received(), 1, "nothing was asked of the model");

    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// A build with the plugin off has none of the session's own commands, and keeps the
/// terminal's.
#[test]
fn a_session_with_the_commands_plugin_disabled_keeps_the_terminals_commands() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    std::fs::create_dir_all(scratch.path().join(".servo")).expect("a servo home");
    std::fs::write(
        scratch.path().join(".servo/config.json"),
        r#"{"commands": {"disabled": true}}"#,
    )
    .expect("a user config");
    let mock = Mock::start(Vec::new());
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_for(SETTLED);

    surface.type_at("/model\r");
    surface.wait_for("there is no /model");
    surface.type_at("/help theme\r");
    surface.wait_for("/theme [name]");

    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// A surface in a terminal that takes 24-bit colour, with no models to ask.
fn start_truecolor(home: &Path, mock: &Mock) -> Surface {
    Surface::start_env("servo", home, home, &[], mock, |command| {
        command.env("COLORTERM", "truecolor");
    })
}

/// The whole journey of choosing a theme by name: the dark page is down when the
/// surface opens, `/theme` with a name repaints it in the other theme's page, says
/// what it did, and leaves the choice in the user config for the next start.
#[test]
fn a_theme_chosen_by_name_repaints_the_page_and_is_saved() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    let mut surface = start_truecolor(scratch.path(), &mock);
    surface.wait_for(SETTLED);
    surface.wait_for_paint("48;2;23;21;28");

    surface.type_at("/theme light-high-contrast\r");
    surface.wait_for("The theme is now light-high-contrast");
    surface.wait_for_paint("48;2;255;255;255");

    let saved = std::fs::read_to_string(scratch.path().join(".servo/config.json"))
        .expect("the choice is written to the user config");
    let saved: serde_json::Value = serde_json::from_str(&saved).expect("the config parses");
    assert_eq!(saved["theme"], "light-high-contrast");

    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// Where the terminal cannot take an exact tone no page is painted at all, and a
/// theme chosen there is still saved and the surface still says so.
#[test]
fn a_terminal_without_24_bit_colour_is_never_given_a_page() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    let mut surface = Surface::start(scratch.path(), &mock);
    surface.wait_until_ready();
    surface.type_at("/theme light\r");
    surface.wait_for("The theme is now light");
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
    let printed = surface.raw.clone();
    assert!(
        !printed.contains("48;2;"),
        "a terminal with no COLORTERM was sent an exact background"
    );
}

/// A name that is not a theme changes nothing: the screen is not repainted, the
/// words name the themes there are, and the config is not written.
#[test]
fn an_unknown_theme_name_is_refused_and_nothing_is_written() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    let mut surface = start_truecolor(scratch.path(), &mock);
    surface.wait_for(SETTLED);
    surface.wait_for_paint("48;2;23;21;28");
    surface.raw.clear();

    surface.type_at("/theme solarized\r");
    surface.wait_for("No theme is named solarized");
    surface.wait_for("light-high-contrast");
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
    surface.printed();
    assert!(
        !surface.raw.contains("48;2;253;246;227"),
        "the light page was painted for a name that is not a theme"
    );
    assert!(
        !scratch.path().join(".servo/config.json").exists(),
        "a refused name wrote the config"
    );
}

/// With no name the list previews each row as the cursor reaches it, and backing
/// out puts the original theme back on the screen and writes nothing.
#[test]
fn the_theme_list_previews_a_row_and_backing_out_restores_the_page() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    let mut surface = start_truecolor(scratch.path(), &mock);
    surface.wait_until_ready();
    surface.type_at("/theme\r");
    surface.wait_for("Enter Choose");

    // From `auto`, the theme in use, over `dark` to `light`.
    surface.type_at("jj");
    surface.wait_for_paint("48;2;253;246;227");

    surface.raw.clear();
    surface.type_at("\u{3}");
    surface.wait_for_paint("48;2;23;21;28");
    surface.wait_until_gone("Enter Choose");
    assert!(
        !scratch.path().join(".servo/config.json").exists(),
        "backing out wrote the config"
    );
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// Taking a row in the list saves it, and the next start opens in it.
#[test]
fn a_theme_taken_from_the_list_is_the_one_the_next_start_opens_in() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(Vec::new());
    let mut surface = start_truecolor(scratch.path(), &mock);
    surface.wait_until_ready();
    surface.type_at("/theme\r");
    surface.wait_for("Enter Choose");
    surface.type_at("jj");
    surface.take_the_row("The theme is now light");
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
    drop(surface);

    let mut again = start_truecolor(scratch.path(), &mock);
    again.wait_for(SETTLED);
    again.wait_for_paint("48;2;253;246;227");
    again.type_at("\u{3}\u{3}");
    assert_eq!(again.wait_for_exit(), 0);
}

/// A theme file in the user themes directory is a theme like any built-in: the
/// config names it by its stem, the surface opens in it, and `/theme` lists it
/// next to the others and switches to it without a restart.
#[test]
fn a_user_theme_file_is_selected_by_its_stem_and_listed_beside_the_built_ins() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let themes = scratch.path().join(".servo/themes");
    std::fs::create_dir_all(&themes).expect("the themes directory");
    std::fs::write(
        themes.join("dusk.json"),
        r##"{ // starts from the dark theme
            "extends": "dark",
            "page": "#102030",
            "roles": { "accent": "#ff00ff" },
        }"##,
    )
    .expect("a theme file");
    std::fs::write(themes.join("broken.json"), r#"{ "roles": {} }"#).expect("a broken file");
    std::fs::write(
        scratch.path().join(".servo/config.json"),
        r#"{ "theme": "dusk" }"#,
    )
    .expect("the user config");
    let mock = Mock::start(Vec::new());

    let mut surface = start_truecolor(scratch.path(), &mock);
    surface.wait_for(SETTLED);
    surface.wait_for_paint("48;2;16;32;48");

    surface.type_at("/theme\r");
    surface.wait_for("Enter Choose");
    surface.wait_for("dusk");
    surface.wait_for("broken");
    surface.wait_for("Cannot be used");
    surface.type_at("\u{3}");
    surface.wait_until_gone("Enter Choose");

    surface.type_at("/theme broken\r");
    surface.wait_for("The theme broken cannot be used");
    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// Have `/undo` ask about the restore point it has marked.
fn ask_to_restore(surface: &mut Surface) {
    surface.wait_for("r Restore");
    surface.type_at("r");
    surface.wait_for("before this change?");
    // It takes no key until it is drawn and there is nothing left to read.
    surface.settle(Duration::from_millis(300));
}

/// Restore to the point `/undo` has marked: the answer below the one that keeps the files.
fn confirm_restore(surface: &mut Surface) {
    ask_to_restore(surface);
    surface.type_at("\u{1b}[B");
    surface.press_until_gone("\r", "before this change?");
}

/// A turn that edits one file and makes another is taken back with `/undo`: the
/// files are as they were before it, the surface names what moved, the model is
/// told at its next message, and the checkout's own git history is untouched.
#[test]
fn undo_restores_the_files_a_turn_changed_and_names_what_it_restored() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let base = scratch.path().canonicalize().expect("a canonical scratch");
    let home = base.join("home");
    let repo = base.join("proj");
    for directory in [&home.join(".servo"), &repo] {
        std::fs::create_dir_all(directory).expect("a directory");
    }
    git_in(&repo, &["init", "--quiet", "--initial-branch=main"]);
    std::fs::write(repo.join("README"), "hello\n").expect("a file");
    git_in(&repo, &["add", "README"]);
    git_in(&repo, &["commit", "--quiet", "-m", "first"]);
    let refs_before = git_in(&repo, &["for-each-ref"]);

    let mock = Mock::start(vec![
        running("printf 'changed\\n' > README && printf 'made\\n' > new.txt"),
        saying("the readme is edited"),
        // After the undo, the model's next message carries what moved.
        asserting("noted", body("The user ran /undo", None)),
    ]);
    let mut surface = Surface::start_in(&repo, &home, &[], &mock);
    surface.trust_the_project();
    surface.wait_until_ready();
    turn(&mut surface, "edit the readme", "the readme is edited");
    assert_eq!(
        std::fs::read_to_string(repo.join("README")).expect("read"),
        "changed\n"
    );
    assert!(repo.join("new.txt").is_file());

    // The page starts on the newest change, and the question starts on keeping the files
    // as they are.
    surface.type_at("/undo\r");
    surface.wait_for("Wait for the build");
    ask_to_restore(&mut surface);
    surface.press_until_gone("\r", "before this change?");
    surface.press_until_gone("\u{1b}", "r Restore");
    surface.wait_for(SETTLED);
    assert_eq!(
        std::fs::read_to_string(repo.join("README")).expect("read"),
        "changed\n",
        "keeping them restores nothing"
    );
    surface.type_at("/undo\r");
    surface.wait_for("Wait for the build");
    confirm_restore(&mut surface);
    surface.wait_for("Restored");
    surface.wait_for("new.txt");
    surface.wait_for(SETTLED);
    assert_eq!(
        std::fs::read_to_string(repo.join("README")).expect("read"),
        "hello\n",
        "the edited file is as it was"
    );
    assert!(!repo.join("new.txt").exists(), "the made file is gone");

    // The model is told, and only once: the mock checks the request it receives.
    turn(&mut surface, "carry on", "noted");
    assert!(mock.failures().is_empty(), "{:?}", mock.failures());

    // Taking the checkpoint and the restore left the checkout's git alone.
    assert_eq!(git_in(&repo, &["status", "--porcelain"]), "");
    assert_eq!(git_in(&repo, &["for-each-ref"]), refs_before);
    assert_eq!(git_in(&repo, &["rev-list", "--count", "HEAD"]).trim(), "1");
    let sessions = home.join(".servo/sessions");
    let kept = std::fs::read_dir(&sessions)
        .expect("the session store")
        .map(|entry| {
            entry
                .expect("an entry")
                .path()
                .join("plugins/checkpoints/repo")
        })
        .filter(|path| path.is_dir())
        .count();
    assert_eq!(kept, 1, "the session kept its shadow repository");

    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// A reply that asks for one command, saying what it is for.
fn running_for(command: &str, description: &str) -> Reply {
    let mut reply = running(command);
    reply.tool_calls[0].arguments["description"] = serde_json::json!(description);
    reply
}

/// A longer journey: two turns of changes with a hand edit between them, an ignored
/// file the model writes to, and three undos. The page is read newest first, an
/// undo reaches back past the person's own edit and brings it back with the next
/// one, and an ignored file is never touched.
#[test]
fn undo_reaches_back_past_a_hand_edit_leaves_ignored_files_alone_and_can_be_undone() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let base = scratch.path().canonicalize().expect("a canonical scratch");
    let home = base.join("home");
    let repo = base.join("proj");
    for directory in [&home.join(".servo"), &repo] {
        std::fs::create_dir_all(directory).expect("a directory");
    }
    git_in(&repo, &["init", "--quiet", "--initial-branch=main"]);
    std::fs::write(repo.join("README"), "hello\n").expect("a file");
    std::fs::write(repo.join(".gitignore"), "build.log\n").expect("an ignore file");
    git_in(&repo, &["add", "README", ".gitignore"]);
    git_in(&repo, &["commit", "--quiet", "-m", "first"]);
    std::fs::write(repo.join("build.log"), "kept\n").expect("an ignored file");
    // Skipped by configuration, not by git: the checkout does not ignore it.
    std::fs::write(
        home.join(".servo/config.json"),
        r#"{ "checkpoints": { "exclude": ["*.dat"] } }"#,
    )
    .expect("a user config");

    let mock = Mock::start(vec![
        running_for(
            "printf 'changed\\n' > README && echo noise >> build.log && echo blob > cache.dat",
            "Edit the readme",
        ),
        saying("first done"),
        running_for("printf 'second\\n' > other.txt", "Make another file"),
        saying("second done"),
    ]);
    let mut surface = Surface::start_in(&repo, &home, &[], &mock);
    surface.trust_the_project();
    surface.wait_until_ready();
    turn(&mut surface, "edit the readme", "first done");
    // The person edits a file while the surface is idle.
    std::fs::write(repo.join("mine.txt"), "by hand\n").expect("a hand edit");
    turn(&mut surface, "make another file", "second done");

    // Newest first: the second call, then what the person did, then the first call.
    surface.type_at("/undo\r");
    surface.wait_for("Make another file");
    surface.wait_for("Changes since the last checkpoint");
    surface.wait_for("Edit the readme");
    confirm_restore(&mut surface);
    surface.wait_for("Removed");
    surface.wait_for(SETTLED);
    assert!(!repo.join("other.txt").exists());
    assert_eq!(
        std::fs::read_to_string(repo.join("mine.txt")).expect("read"),
        "by hand\n",
        "the hand edit came before that call, so it stays"
    );

    // Reaching back past the hand edit takes it away too, and says so; the
    // ignored file is not part of any of it.
    surface.type_at("/undo\r");
    surface.wait_for("/undo to before");
    surface.type_at("\u{1b}[B\u{1b}[B\u{1b}[B");
    confirm_restore(&mut surface);
    // The first undo's report is still on the screen, so wait for words only this
    // one's can hold.
    surface.wait_for("Changed back");
    surface.wait_for(SETTLED);
    assert_eq!(
        std::fs::read_to_string(repo.join("README")).expect("read"),
        "hello\n"
    );
    assert!(!repo.join("mine.txt").exists(), "made after the first call");
    assert_eq!(
        std::fs::read_to_string(repo.join("build.log")).expect("read"),
        "kept\nnoise\n",
        "an ignored file is neither captured nor restored"
    );
    assert_eq!(
        std::fs::read_to_string(repo.join("cache.dat")).expect("read"),
        "blob\n",
        "an excluded file is neither captured nor restored"
    );

    // The newest row is that undo: taking it back puts the edits back.
    surface.type_at("/undo\r");
    surface.wait_for("/undo to before");
    confirm_restore(&mut surface);
    surface.wait_for("Re-created");
    surface.wait_for(SETTLED);
    assert_eq!(
        std::fs::read_to_string(repo.join("README")).expect("read"),
        "changed\n"
    );
    assert_eq!(
        std::fs::read_to_string(repo.join("mine.txt")).expect("read"),
        "by hand\n"
    );
    assert!(!repo.join("other.txt").exists());
    assert_eq!(git_in(&repo, &["rev-list", "--count", "HEAD"]).trim(), "1");

    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}

/// The whole owner-question journey over a real pty: the model asks through
/// `ask-user` with its own title, single-select choices, multi-select choices,
/// and free-form text; the owner answers each on the surface with Enter to
/// submit and Shift+Enter for a newline. Choices move with `j`/`k` and admit
/// optional context through Tab, and every answer returns to the model as
/// ordinary command output.
#[test]
fn a_model_question_is_answered_on_the_surface_and_returns_to_the_model() {
    let scratch = tempfile::TempDir::new().expect("a scratch directory");
    let mock = Mock::start(vec![
        running_for(
            "ask-user -c Staging -c Production \"Which target?\"",
            "Ask the owner for the deploy target",
        ),
        running_for(
            "ask-user -m -t \"Checks\" -c Lint -c Docs \"Which checks should run?\"",
            "Ask the owner which checks to run",
        ),
        running_for(
            "ask-user -t \"Banner text\" \"What should the banner say?\"",
            "Ask the owner for the banner text",
        ),
        saying("recorded your answers"),
    ]);
    let mut surface = Surface::start_kitty(scratch.path(), &mock);
    surface.wait_until_ready();
    surface.type_at("ask me\r");

    surface.wait_for("╭─ Question");
    surface.wait_for("Which target?");
    surface.wait_for_selected("Staging");
    surface.wait_for("Waiting for your answer");
    surface.wait_for("↑↓ Move");
    surface.wait_for("Tab Context");
    assert!(
        !surface.screen.text().contains("? Question"),
        "the box no longer asks a question mark: {}",
        surface.screen.text()
    );
    assert!(
        !surface
            .screen
            .text()
            .contains("information, not permission"),
        "the box no longer carries the approval disclaimer: {}",
        surface.screen.text()
    );
    surface.type_at("j");
    surface.wait_for_selected("Production");
    surface.type_at("k");
    surface.wait_for_selected("Staging");
    surface.type_at("j");
    surface.wait_for_selected("Production");
    surface.wait_for("Tab to add additional context.");
    surface.type_at("\t");
    surface.wait_for("Tab Choices");
    surface.wait_for("Type additional context.");
    surface.type_at("prefer blue");
    surface.wait_for("prefer blue");
    surface.type_at("\u{1b}[13;2u");
    surface.type_at("before release");
    surface.wait_for("before release");
    surface.press_until_gone("\r", "Which target?");

    surface.wait_for("╭─ Checks");
    surface.wait_for("Which checks should run?");
    surface.wait_for_selected("○ Lint");
    surface.wait_for("Space Toggle");
    surface.wait_for("Tab Context");
    surface.type_at("j");
    surface.wait_for_selected("○ Docs");
    surface.type_at(" ");
    surface.wait_for_selected("✓ Docs");
    surface.type_at("k");
    surface.wait_for_selected("○ Lint");
    surface.type_at(" ");
    surface.wait_for_selected("✓ Lint");
    surface.press_until_gone("\r", "╭─ Checks");

    surface.wait_for("╭─ Banner text");
    surface.wait_for("What should the banner say?");
    surface.wait_for("Enter Submit");
    surface.wait_for("Enter Newline");
    surface.type_at("first line");
    surface.type_at("\u{1b}[13;2u");
    surface.type_at("second line");
    surface.wait_for("second line");
    surface.press_until_gone("\r", "╭─ Banner text");
    surface.wait_for("recorded your answers");
    surface.wait_until_idle();
    let screen = surface.screen.text();
    assert!(
        (1..=3).any(|n| screen.contains(&format!("Asked {n} question"))),
        "the folded transcript reports the questions the calls asked: {screen}"
    );

    assert!(mock.failures().is_empty(), "{:?}", mock.failures());
    assert_eq!(mock.received(), 4, "the turn asked the owner three times");
    let requests = mock.requests();
    for (index, expected, why) in [
        (
            1,
            "Production\n\nAdditional context:\nprefer blue\nbefore release\n",
            "the picked choice and optional context return as command output",
        ),
        (
            2,
            "Lint\nDocs\n",
            "the selected choices return in the offered order",
        ),
        (
            3,
            "first line\nsecond line\n",
            "the two-line answer returns as command output",
        ),
    ] {
        let (role, text) = last_message(&requests[index]);
        assert_eq!(role, "tool", "{why}");
        let (status, body) = text
            .split_once('\n')
            .expect("a status line before the output");
        assert!(status.starts_with("exit=0"), "{why}: {status}");
        assert_eq!(body, expected, "{why}");
    }

    let session = scratch
        .path()
        .join(".servo/sessions")
        .join(only_session(scratch.path()));
    let log = std::fs::read_to_string(session.join("events.jsonl")).expect("the log");
    let events: Vec<serde_json::Value> = log
        .lines()
        .map(|line| serde_json::from_str(line).expect("an event"))
        .collect();
    let requested: Vec<&serde_json::Value> = events
        .iter()
        .filter(|event| event["type"] == "question.requested")
        .collect();
    assert_eq!(requested.len(), 3);
    assert_eq!(
        requested[0]["choices"],
        serde_json::json!(["Staging", "Production"])
    );
    assert_eq!(requested[0]["multiple"], false);
    assert!(
        !requested[0]
            .as_object()
            .expect("an event object")
            .contains_key("title")
    );
    assert_eq!(requested[1]["title"], "Checks");
    assert_eq!(requested[1]["multiple"], true);
    assert_eq!(requested[2]["title"], "Banner text");
    assert_eq!(requested[2]["question"], "What should the banner say?");
    assert!(requested.iter().all(|event| event.get("answer").is_none()));
    let resolved: Vec<&serde_json::Value> = events
        .iter()
        .filter(|event| event["type"] == "question.resolved")
        .collect();
    assert_eq!(resolved.len(), 3);
    assert!(resolved.iter().all(|event| event["outcome"] == "answered"));
    assert!(resolved.iter().all(|event| event.get("answer").is_none()));

    surface.type_at("\u{3}\u{3}");
    assert_eq!(surface.wait_for_exit(), 0);
}
