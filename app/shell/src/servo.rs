//! The `servo rpc` of each window, which its page talks to, one message to a line.

use crate::shell_env;
use serde::Serialize;
use std::{
    collections::HashMap,
    io::{self, BufRead, BufReader, Read, Write},
    path::PathBuf,
    process::{Child, ChildStdin, Command, Stdio},
    sync::{Mutex, OnceLock, PoisonError, mpsc},
    thread,
    time::{Duration, Instant},
};
use tauri::ipc::Channel;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Said {
    Lines(Vec<String>),
    /// It ended, and this is the end of what it wrote to its standard error.
    Over(String),
}

struct Running {
    child: Child,
    input: Option<ChildStdin>,
}

#[derive(Default)]
pub struct Servo {
    /// By the label of the window.
    running: Mutex<HashMap<String, Running>>,
    shell: OnceLock<shell_env::Read>,
}

/// How many lines go to the page at once.
const MOST_LINES: usize = 500;
/// How much of its standard error is kept.
const MOST_SAID: usize = 4096;
/// How long one that nobody needs any more has to end.
const ENDS: Duration = Duration::from_secs(10);

impl Servo {
    fn running(&self) -> std::sync::MutexGuard<'_, HashMap<String, Running>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Start it, in place of one that runs. It says whether the login shell answered.
    pub fn start(&self, window: &str, heard: Channel<Said>) -> Result<bool, String> {
        self.end(window);
        let shell = self.shell.get_or_init(shell_env::read);
        let path = shell
            .environment
            .iter()
            .find(|(name, _)| name == "PATH")
            .map(|(_, it)| it.as_str());
        let program = program(path)
            .ok_or("Servo was not found. Install it from getservo.dev, then open the app again.")?;
        let mut command = Command::new(program);
        command
            .arg("rpc")
            .env_clear()
            .envs(shell.environment.iter().cloned());
        if let Some(home) = std::env::home_dir() {
            command.current_dir(home);
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| format!("Servo did not start: {error}"))?;
        let (output, errors) = (child.stdout.take(), child.stderr.take());
        let input = child.stdin.take();
        let running = Running { child, input };
        self.running().insert(window.to_owned(), running);
        let said = thread::spawn(move || errors.map(last_of).unwrap_or_default());
        let (send, lines) = mpsc::sync_channel::<String>(4 * MOST_LINES);
        thread::spawn(move || {
            for line in output
                .into_iter()
                .flat_map(|it| BufReader::new(it).split(b'\n'))
                .map_while(Result::ok)
            {
                if send
                    .send(String::from_utf8_lossy(&line).into_owned())
                    .is_err()
                {
                    break;
                }
            }
        });
        thread::spawn(move || {
            // What waits already goes in one message, because each one costs the page a turn.
            while let Ok(first) = lines.recv() {
                let more = lines.try_iter().take(MOST_LINES - 1);
                let all = std::iter::once(first).chain(more).collect();
                let _ = heard.send(Said::Lines(all));
            }
            let _ = heard.send(Said::Over(said.join().unwrap_or_default()));
        });
        Ok(shell.is_of_shell)
    }

    pub fn send(&self, window: &str, line: &str) -> io::Result<()> {
        let mut running = self.running();
        let input = running
            .get_mut(window)
            .and_then(|it| it.input.as_mut())
            .ok_or(io::ErrorKind::BrokenPipe)?;
        input.write_all(line.as_bytes())?;
        input.write_all(b"\n")?;
        input.flush()
    }

    /// Close what it reads, and wait a moment for it to end.
    pub fn close(&self, window: &str) {
        // The others go on meanwhile.
        let Some(Running { mut child, input }) = self.running().remove(window) else {
            return;
        };
        drop(input);
        let until = Instant::now() + Duration::from_secs(2);
        while Instant::now() < until && matches!(child.try_wait(), Ok(None)) {
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// Let it end by itself, without waiting. One that does not is stopped.
    pub fn end(&self, window: &str) {
        let running = self.running().remove(window);
        if let Some(Running { mut child, input }) = running {
            // It may be renewing the sign-in to GitHub, which would be lost if it were cut off.
            drop(input);
            thread::spawn(move || {
                let until = Instant::now() + ENDS;
                while Instant::now() < until && matches!(child.try_wait(), Ok(None)) {
                    thread::sleep(Duration::from_millis(10));
                }
                let _ = child.kill();
                let _ = child.wait();
            });
        }
    }
}

/// The one in the app, or else the one that a terminal would find.
fn program(path: Option<&str>) -> Option<PathBuf> {
    let own = std::env::current_exe()
        .ok()?
        .parent()?
        .parent()?
        .join("Helpers/servo");
    if own.is_file() {
        return Some(own);
    }
    std::env::split_paths(path?)
        .map(|folder| folder.join("servo"))
        .find(|it| it.is_file())
}

fn last_of(mut from: impl Read) -> String {
    let mut kept = Vec::new();
    let mut part = [0; 4096];
    while let Ok(n @ 1..) = from.read(&mut part) {
        kept.extend_from_slice(&part[..n]);
        let extra = kept.len().saturating_sub(MOST_SAID);
        kept.drain(..extra);
    }
    String::from_utf8_lossy(&kept).trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_keeps_only_the_end_of_what_was_said() {
        let long = format!("{}the end\n", "x".repeat(3 * MOST_SAID));
        let kept = last_of(long.as_bytes());
        assert!(kept.ends_with("xthe end"));
        assert!(kept.len() < MOST_SAID);
        assert_eq!(last_of(&b""[..]), "");
    }

    #[test]
    fn sending_without_a_servo_is_an_error() {
        let error = Servo::default().send("main", "{}").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
    }

    #[test]
    fn the_servo_of_a_terminal_is_found_on_its_path() {
        assert_eq!(program(Some("/nowhere")), None);
        assert_eq!(program(None), None);
    }
}
