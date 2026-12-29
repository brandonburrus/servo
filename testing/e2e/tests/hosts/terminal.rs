//! A terminal window with Servo in it, whose sessions run in processes of their own.

use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use servo_agent_e2e::common::harness;
use servo_agent_e2e::common::mock::Mock;
use servo_agent_e2e::common::screen::Screen;

use super::PATIENCE;

/// What is on screen as soon as the surface takes keys, and stays there.
const SETTLED: &str = "Shift+Enter Newline";

/// Its columns and rows, wide enough that no error is cut off.
const LARGE: (u16, u16) = (240, 24);

/// What is on screen for as long as a turn runs.
const BUSY: &str = "Alt+Enter";

pub(crate) struct Terminal {
    child: Box<dyn portable_pty::Child + Send + Sync>,
    window: Option<Window>,
    /// How many columns and rows the window has.
    size: (u16, u16),
    seen: mpsc::Receiver<Vec<u8>>,
    written: Vec<u8>,
}

/// What a window holds of its terminal. The programs in it are told when all of it is gone.
struct Window {
    _master: Box<dyn MasterPty + Send>,
    keys: Box<dyn Write + Send>,
    closing: Arc<AtomicBool>,
    reading: JoinHandle<()>,
}

impl Terminal {
    /// Open a window on the test build.
    pub(crate) fn open(home: &Path, mock: &Mock, args: &[&str]) -> Self {
        Self::of(&harness::binary("servo-fixture"), home, mock, args, |_| {})
    }

    /// Open a window on `program`, after `adjust` had a say in its environment.
    pub(crate) fn of(
        program: &Path,
        home: &Path,
        mock: &Mock,
        args: &[&str],
        adjust: impl FnOnce(&mut CommandBuilder),
    ) -> Self {
        Self::sized(LARGE, program, home, mock, args, adjust)
    }

    /// [`Self::of`], with as many columns and rows as `size` has.
    pub(crate) fn sized(
        size: (u16, u16),
        program: &Path,
        home: &Path,
        mock: &Mock,
        args: &[&str],
        adjust: impl FnOnce(&mut CommandBuilder),
    ) -> Self {
        let (cols, rows) = size;
        let of_pty = PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        };
        let pair = native_pty_system().openpty(of_pty).expect("a pty");
        let mut command = CommandBuilder::new(program);
        // The same environment as any other process of the suite.
        for (name, value) in
            harness::command_for("servo-fixture", home, &mock.base_url()).get_envs()
        {
            command.env(name, value.unwrap_or_default());
        }
        command.cwd(home);
        command.env("TERM", "xterm-256color");
        command.env("FIXTURE_COPIES", "1");
        adjust(&mut command);
        command.args(args);
        let child = pair.slave.spawn_command(command).expect("it starts");

        let mut output = pair.master.try_clone_reader().expect("a reader");
        let (send, seen) = mpsc::channel();
        let closing = Arc::new(AtomicBool::new(false));
        let closed = Arc::clone(&closing);
        let reading = std::thread::spawn(move || {
            let mut buffer = [0; 4096];
            while let Ok(read) = output.read(&mut buffer) {
                if read == 0 || closed.load(Ordering::SeqCst) {
                    break;
                }
                let _ = send.send(buffer[..read].to_vec());
            }
        });
        Self {
            child,
            window: Some(Window {
                keys: pair.master.take_writer().expect("a writer"),
                _master: pair.master,
                closing,
                reading,
            }),
            size,
            seen,
            written: Vec::new(),
        }
    }

    pub(crate) fn type_at(&mut self, text: &str) {
        let window = self.window.as_mut().expect("the window is open");
        window
            .keys
            .write_all(text.as_bytes())
            .expect("it takes keys");
        window.keys.flush().expect("it takes keys");
    }

    /// What a person sees.
    pub(crate) fn text(&self) -> String {
        self.screen().text()
    }

    fn screen(&self) -> Screen {
        let (columns, rows) = self.size;
        let mut screen = Screen::new(columns.into(), rows.into());
        screen.feed(&String::from_utf8_lossy(&self.written));
        screen
    }

    /// What was written after the screen was given back, as a program that fails says why.
    pub(crate) fn last_words(&self) -> String {
        let written = String::from_utf8_lossy(&self.written);
        let (_, after) = written.rsplit_once("\u{1b}[?1049l").unwrap_or_default();
        after.to_owned()
    }

    /// Each text that the terminal was asked to put on the clipboard.
    pub(crate) fn copied(&self) -> Vec<String> {
        let written = String::from_utf8_lossy(&self.written);
        let asked = written.split("\u{1b}]52;c;").skip(1);
        let asked = asked.filter_map(|asked| asked.split_once('\u{7}'));
        asked
            .map(|(text, _)| {
                let text = STANDARD.decode(text).expect("it is base64");
                String::from_utf8(text).expect("it is text")
            })
            .collect()
    }

    /// Wait until it was asked `times` times.
    pub(crate) fn until_copied(&mut self, times: usize) {
        let give_up = Instant::now() + PATIENCE;
        while self.copied().len() < times {
            assert!(Instant::now() < give_up, "never copied:\n{}", self.text());
            if let Ok(more) = self.seen.recv_timeout(Duration::from_millis(50)) {
                self.written.extend(more);
            }
        }
    }

    /// Say that the window is in front, or that another one is, as a terminal that was asked
    /// to report it does.
    pub(crate) fn comes_to_front(&mut self, is: bool) {
        let written = String::from_utf8_lossy(&self.written);
        assert!(written.contains("\u{1b}[?1004h"), "nobody asked");
        self.type_at(if is { "\u{1b}[I" } else { "\u{1b}[O" });
    }

    /// Each notification that Ghostty was asked to show, as `title: line`.
    pub(crate) fn notified(&self) -> Vec<String> {
        let written = String::from_utf8_lossy(&self.written);
        let asked = written.split("\u{1b}]777;notify;").skip(1);
        let asked = asked.filter_map(|asked| asked.split_once("\u{1b}\\"));
        asked.map(|(said, _)| said.replacen(';', ": ", 1)).collect()
    }

    /// Wait until it was asked to show `times` of them.
    pub(crate) fn until_notified(&mut self, times: usize) {
        let give_up = Instant::now() + PATIENCE;
        while self.notified().len() < times {
            assert!(Instant::now() < give_up, "never told:\n{}", self.text());
            if let Ok(more) = self.seen.recv_timeout(Duration::from_millis(50)) {
                self.written.extend(more);
            }
        }
    }

    /// Read until `so` is true of the screen.
    pub(crate) fn until(&mut self, what: &str, so: impl Fn(&str) -> bool) {
        self.until_screen(what, |screen| so(&screen.text()));
    }

    fn until_screen(&mut self, what: &str, so: impl Fn(&Screen) -> bool) {
        let give_up = Instant::now() + PATIENCE;
        while !so(&self.screen()) {
            assert!(Instant::now() < give_up, "never {what}:\n{}", self.text());
            if let Ok(more) = self.seen.recv_timeout(Duration::from_millis(50)) {
                self.written.extend(more);
                self.written.extend(self.seen.try_iter().flatten());
            }
        }
    }

    /// Take in what was drawn for the next moment, which a clock that runs has a frame in.
    pub(crate) fn catch_up(&mut self) {
        let until = Instant::now() + Duration::from_millis(500);
        while let Ok(more) = self.seen.recv_timeout(until - Instant::now()) {
            self.written.extend(more);
        }
    }

    pub(crate) fn wait_for(&mut self, wanted: &str) {
        self.until(&format!("showed {wanted:?}"), |text| text.contains(wanted));
    }

    pub(crate) fn wait_until_gone(&mut self, unwanted: &str) {
        self.until(&format!("dropped {unwanted:?}"), |text| {
            !text.contains(unwanted)
        });
    }

    /// Press `key` until the screen shows `wanted`: a question takes none until it has stood
    /// long enough to be read. Each press has longer than that to work before the next.
    pub(crate) fn press_until(&mut self, key: &str, wanted: &str) {
        self.press(key, &format!("showed {wanted:?}"), |screen| {
            screen.text().contains(wanted)
        });
    }

    /// Wait until the row that starts with `row` is the marked one.
    pub(crate) fn wait_until_marked(&mut self, row: &str) {
        self.until_screen(&format!("marked {row:?}"), |screen| screen.selects(row));
    }

    /// Press `key` until the row that starts with `row` is the marked one.
    pub(crate) fn mark(&mut self, key: &str, row: &str) {
        self.press(key, &format!("marked {row:?}"), |screen| {
            screen.selects(row)
        });
    }

    /// Press `key` until the screen no longer shows `unwanted`.
    pub(crate) fn press_until_gone(&mut self, key: &str, unwanted: &str) {
        self.press(key, &format!("dropped {unwanted:?}"), |screen| {
            !screen.text().contains(unwanted)
        });
    }

    fn press(&mut self, key: &str, what: &str, so: impl Fn(&Screen) -> bool) {
        let give_up = Instant::now() + PATIENCE;
        while !so(&self.screen()) {
            assert!(Instant::now() < give_up, "never {what}:\n{}", self.text());
            self.type_at(key);
            let pressed = Instant::now();
            while pressed.elapsed() < Duration::from_millis(700) && !so(&self.screen()) {
                if let Ok(more) = self.seen.recv_timeout(Duration::from_millis(20)) {
                    self.written.extend(more);
                }
            }
        }
    }

    /// Wait until a line can be typed.
    pub(crate) fn wait_until_ready(&mut self) {
        self.wait_for(SETTLED);
    }

    /// Wait until no turn runs.
    pub(crate) fn wait_until_idle(&mut self) {
        self.until("became idle", |text| !text.contains(BUSY));
    }

    /// Send the program in the window a signal, by the name `kill` knows it by.
    pub(crate) fn signal(&self, name: &str) {
        super::signal(self.child.process_id().expect("it runs"), name);
    }

    /// The hosts that the program in the window started and that still run.
    pub(crate) fn hosts_it_started(&self) -> usize {
        let own = self.child.process_id().expect("it runs").to_string();
        let listed = std::process::Command::new("ps")
            .args(["-A", "-o", "ppid=,stat=,args="])
            .output()
            .expect("ps runs");
        let listed = String::from_utf8_lossy(&listed.stdout);
        let hosts = listed.lines().filter(|line| {
            let mut words = line.split_whitespace();
            words.next() == Some(own.as_str())
                && words.next().is_some_and(|state| !state.starts_with('Z'))
                && words.next() == Some("servo-host")
        });
        hosts.count()
    }

    /// Close the window, as its close button does.
    pub(crate) fn close(&mut self) {
        let window = self.window.take().expect("the window is open");
        window.closing.store(true, Ordering::SeqCst);
        // Its own end of the reader is let go of with the next thing that is drawn.
        window.reading.join().expect("the reader ended");
    }

    /// Wait until `so`, or until the program has exited, which gives its code.
    pub(crate) fn wait_until(&mut self, so: impl Fn() -> bool) -> Option<u32> {
        let give_up = Instant::now() + PATIENCE;
        while !so() {
            if self.child.try_wait().expect("its status").is_some() {
                return Some(self.wait_for_exit());
            }
            assert!(Instant::now() < give_up, "never so:\n{}", self.text());
            // A program that has more to draw than fits in the pty waits for its reader.
            self.written.extend(self.seen.try_iter().flatten());
            std::thread::sleep(Duration::from_millis(20));
        }
        None
    }

    pub(crate) fn wait_for_exit(&mut self) -> u32 {
        let give_up = Instant::now() + PATIENCE;
        loop {
            // A program that has more to draw than fits in the pty waits for its reader.
            self.written.extend(self.seen.try_iter().flatten());
            if let Some(status) = self.child.try_wait().expect("its status") {
                // Its last words may still be on their way, and say why it ended.
                while let Ok(more) = self.seen.recv_timeout(Duration::from_millis(100)) {
                    self.written.extend(more);
                }
                return status.exit_code();
            }
            assert!(
                Instant::now() < give_up,
                "it did not exit:\n{}",
                self.text()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
