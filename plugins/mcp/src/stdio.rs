//! Starting a server as a child process that speaks MCP on its standard input and output.

use std::collections::VecDeque;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use rmcp::transport::TokioChildProcess;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::{ChildStderr, Command};

use crate::client::{self, Client, StartError};
use crate::pids;

/// How many of a server's last stderr lines are kept to explain a failure.
const TAIL_LINES: usize = 20;

/// How many bytes of one stderr line are kept. A server that writes endlessly
/// without a newline must not make this process hold the line in memory.
const MAX_LINE_BYTES: usize = 4096;

/// Marker appended to a line that was cut at `MAX_LINE_BYTES`.
const TRUNCATED: &str = " …[truncated]";

/// The last lines a server wrote to stderr.
///
/// A server that cannot start says why there, so a failed connection includes them.
#[derive(Debug, Default)]
pub(crate) struct StderrTail {
    lines: Mutex<VecDeque<String>>,
}

impl StderrTail {
    fn push(&self, line: String) {
        let mut lines = self.lines.lock().unwrap_or_else(PoisonError::into_inner);
        if lines.len() == TAIL_LINES {
            lines.pop_front();
        }
        lines.push_back(line);
    }

    /// The kept lines, oldest first, joined for a message.
    pub(crate) fn text(&self) -> String {
        let lines = self.lines.lock().unwrap_or_else(PoisonError::into_inner);
        lines.iter().cloned().collect::<Vec<_>>().join("\n")
    }
}

/// Start `program` and run the handshake over its pipes.
///
/// The program runs with this process's environment plus `env`, in `cwd`, as the leader
/// of its own process group so stopping it stops what it launched too. Its stderr
/// is read in bounded lines into the returned tail and the debug log. When
/// `pid_dir` is present its group is recorded so a later `servo` can reap it if
/// this process is killed.
pub(crate) struct Start<'a> {
    pub(crate) server: &'a str,
    pub(crate) program: &'a str,
    pub(crate) args: &'a [String],
    pub(crate) env: &'a [(String, String)],
    pub(crate) cwd: &'a Path,
    pub(crate) pid_dir: Option<&'a Path>,
}

pub(crate) async fn start(
    start: Start<'_>,
    project_root: Option<&Path>,
    stale: Arc<AtomicBool>,
) -> Result<(Client, Arc<StderrTail>), StartError> {
    let Start {
        server,
        program,
        args,
        env,
        cwd,
        pid_dir,
    } = start;
    let mut command = Command::new(program);
    command
        .args(args)
        .envs(env.iter().map(|(k, v)| (k, v)))
        .current_dir(cwd);
    let (transport, stderr) = TokioChildProcess::builder(command)
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| StartError::Permanent(spawn_problem(program, &error)))?;
    pids::register(pid_dir, server, transport.id());
    let tail = Arc::new(StderrTail::default());
    let draining =
        stderr.map(|stderr| tokio::spawn(drain(server.to_owned(), stderr, Arc::clone(&tail))));
    match client::serve(transport, stale, project_root).await {
        Ok(client) => Ok((client, tail)),
        Err(StartError::Failed(detail) | StartError::Permanent(detail)) => {
            // The program's own message is the best explanation, and it is
            // usually still in flight when the handshake notices the exit. Stderr
            // ends when the program does, so wait for that, but not for long: a
            // program that is still running has nothing more to say yet.
            if let Some(draining) = draining {
                let _ = tokio::time::timeout(Duration::from_millis(500), draining).await;
            }
            Err(StartError::Permanent(with_tail(detail, &tail)))
        }
        Err(other) => Err(other),
    }
}

fn spawn_problem(program: &str, error: &std::io::Error) -> String {
    match error.kind() {
        std::io::ErrorKind::NotFound => format!("`{program}` was not found on PATH"),
        std::io::ErrorKind::PermissionDenied => format!("`{program}` is not executable"),
        _ => format!("`{program}` could not be started: {error}"),
    }
}

/// A failure with the server's last words appended, when it said any.
fn with_tail(detail: String, tail: &StderrTail) -> String {
    let text = tail.text();
    if text.is_empty() {
        detail
    } else {
        format!("{detail}; it wrote:\n{text}")
    }
}

/// Reads stderr in fixed chunks and keeps at most one bounded line at a time.
struct LineReader {
    partial: Vec<u8>,
    truncated: bool,
}

impl LineReader {
    fn new() -> Self {
        Self {
            partial: Vec::new(),
            truncated: false,
        }
    }

    fn feed(&mut self, mut chunk: &[u8], mut emit: impl FnMut(String)) {
        loop {
            let newline = chunk.iter().position(|&byte| byte == b'\n');
            let (part, rest) = match newline {
                Some(index) => (&chunk[..index], Some(&chunk[index + 1..])),
                None => (chunk, None),
            };
            if !self.truncated {
                let room = MAX_LINE_BYTES.saturating_sub(self.partial.len());
                if part.len() > room {
                    self.partial.extend_from_slice(&part[..room]);
                    self.truncated = true;
                } else {
                    self.partial.extend_from_slice(part);
                }
            }
            match rest {
                Some(rest) => {
                    emit(self.take());
                    chunk = rest;
                }
                None => break,
            }
        }
    }

    fn take(&mut self) -> String {
        let mut bytes = std::mem::take(&mut self.partial);
        if bytes.last() == Some(&b'\r') {
            bytes.pop();
        }
        let mut line = String::from_utf8_lossy(&bytes).into_owned();
        if std::mem::take(&mut self.truncated) {
            line.push_str(TRUNCATED);
        }
        line
    }

    fn finish(&mut self) -> Option<String> {
        if self.partial.is_empty() && !self.truncated {
            None
        } else {
            Some(self.take())
        }
    }
}

async fn drain(server: String, stderr: ChildStderr, tail: Arc<StderrTail>) {
    drain_reader(server, stderr, tail).await;
}

async fn drain_reader<R: AsyncRead + Unpin>(server: String, mut reader: R, tail: Arc<StderrTail>) {
    let mut line = LineReader::new();
    let mut buffer = [0u8; 8192];
    loop {
        match reader.read(&mut buffer).await {
            Ok(0) => break,
            Ok(read) => line.feed(&buffer[..read], |text| {
                tracing::debug!(target: "servo_mcp", server = %server, "{text}");
                tail.push(text);
            }),
            Err(_) => break,
        }
    }
    if let Some(text) = line.finish() {
        tracing::debug!(target: "servo_mcp", server = %server, "{text}");
        tail.push(text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tail_keeps_only_the_last_lines_oldest_first() {
        let tail = StderrTail::default();
        for n in 0..TAIL_LINES + 5 {
            tail.push(format!("line {n}"));
        }
        let text = tail.text();
        assert_eq!(text.lines().count(), TAIL_LINES);
        assert!(text.starts_with("line 5\n"));
        assert!(text.ends_with(&format!("line {}", TAIL_LINES + 4)));
    }

    #[test]
    fn an_empty_tail_adds_nothing_to_a_failure() {
        assert_eq!(with_tail("boom".into(), &StderrTail::default()), "boom");
    }

    #[test]
    fn a_tail_is_appended_to_the_failure_it_explains() {
        let tail = StderrTail::default();
        tail.push("bad token".into());
        assert_eq!(
            with_tail("boom".into(), &tail),
            "boom; it wrote:\nbad token"
        );
    }

    #[test]
    fn spawn_problems_name_the_program_and_the_cause() {
        let missing = std::io::Error::from(std::io::ErrorKind::NotFound);
        assert_eq!(spawn_problem("x", &missing), "`x` was not found on PATH");
        let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        assert_eq!(spawn_problem("x", &denied), "`x` is not executable");
        let other = std::io::Error::other("odd");
        assert!(spawn_problem("x", &other).contains("odd"));
    }

    #[tokio::test]
    async fn a_program_that_does_not_exist_fails_permanently_with_its_name() {
        let error = start(
            Start {
                server: "s",
                program: "servo-mcp-no-such-program",
                args: &[],
                env: &[],
                cwd: Path::new("."),
                pid_dir: None,
            },
            None,
            Arc::default(),
        )
        .await
        .expect_err("fails");
        match error {
            StartError::Permanent(detail) => assert!(detail.contains("servo-mcp-no-such-program")),
            other => panic!("expected a permanent failure, got {other:?}"),
        }
    }

    #[test]
    fn stderr_lines_are_cut_at_a_fixed_bound() {
        let mut reader = LineReader::new();
        let mut lines = Vec::new();
        reader.feed(&vec![b'x'; MAX_LINE_BYTES * 3], |line| lines.push(line));
        reader.feed(b"\nnext\n", |line| lines.push(line));

        assert_eq!(lines.len(), 2);
        assert!(lines[0].starts_with(&"x".repeat(MAX_LINE_BYTES)));
        assert!(lines[0].ends_with(TRUNCATED));
        assert_eq!(lines[0].len(), MAX_LINE_BYTES + TRUNCATED.len());
        assert_eq!(lines[1], "next");
    }

    #[test]
    fn an_unterminated_stderr_line_is_still_bounded_at_eof() {
        let mut reader = LineReader::new();
        let mut lines = Vec::new();
        reader.feed(b"leading\n", |line| lines.push(line));
        reader.feed(&vec![b'y'; MAX_LINE_BYTES * 2], |line| lines.push(line));
        lines.extend(reader.finish());

        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0], "leading");
        assert_eq!(lines[1].len(), MAX_LINE_BYTES + TRUNCATED.len());
        assert!(lines[1].starts_with(&"y".repeat(MAX_LINE_BYTES)));
    }

    #[test]
    fn non_utf8_stderr_is_decoded_without_losing_the_truncation_notice() {
        let mut reader = LineReader::new();
        let mut lines = Vec::new();
        reader.feed(&[0xff, b'a'], |line| lines.push(line));
        reader.feed(b"\n", |line| lines.push(line));
        assert_eq!(lines, vec!["\u{fffd}a"]);

        let mut reader = LineReader::new();
        reader.feed(&vec![b'z'; MAX_LINE_BYTES + 1], |line| lines.push(line));
        reader.feed(b"\n", |line| lines.push(line));
        assert!(lines[1].ends_with(TRUNCATED));
        assert!(std::str::from_utf8(lines[1].as_bytes()).is_ok());
    }

    #[tokio::test]
    async fn a_huge_unterminated_line_from_a_program_is_kept_bounded_in_the_tail() {
        let error = start(
            Start {
                server: "s",
                program: "sh",
                args: &[
                    "-c".into(),
                    format!(
                        "head -c {} /dev/zero | tr '\\0' x >&2; exit 3",
                        MAX_LINE_BYTES * 4
                    ),
                ],
                env: &[],
                cwd: Path::new("."),
                pid_dir: None,
            },
            None,
            Arc::default(),
        )
        .await
        .expect_err("fails");
        match error {
            StartError::Permanent(detail) => {
                assert!(detail.ends_with(TRUNCATED), "{}", detail.len());
                assert!(detail.len() < MAX_LINE_BYTES * 2, "{}", detail.len());
            }
            other => panic!("expected a permanent failure, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_program_that_exits_at_once_fails_with_what_it_wrote_to_stderr() {
        let error = start(
            Start {
                server: "s",
                program: "sh",
                args: &["-c".into(), "echo 'no token set' >&2; exit 3".into()],
                env: &[],
                cwd: Path::new("."),
                pid_dir: None,
            },
            None,
            Arc::default(),
        )
        .await
        .expect_err("fails");
        match error {
            StartError::Permanent(detail) => assert!(detail.contains("no token set"), "{detail}"),
            other => panic!("expected a permanent failure, got {other:?}"),
        }
    }
}
