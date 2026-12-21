//! Starting a server as a child process that speaks MCP on its standard input and output.

use std::collections::VecDeque;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use rmcp::transport::TokioChildProcess;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{ChildStderr, Command};

use crate::client::{self, Client, StartError};

/// How many of a server's last stderr lines are kept to explain a failure.
const TAIL_LINES: usize = 20;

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
/// is read line by line into the returned tail and the debug log.
pub(crate) struct Start<'a> {
    pub(crate) server: &'a str,
    pub(crate) program: &'a str,
    pub(crate) args: &'a [String],
    pub(crate) env: &'a [(String, String)],
    pub(crate) cwd: &'a Path,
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

async fn drain(server: String, stderr: ChildStderr, tail: Arc<StderrTail>) {
    let mut lines = BufReader::new(stderr).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        tracing::debug!(target: "servo_mcp", server = %server, "{line}");
        tail.push(line);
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

    #[tokio::test]
    async fn a_program_that_exits_at_once_fails_with_what_it_wrote_to_stderr() {
        let error = start(
            Start {
                server: "s",
                program: "sh",
                args: &["-c".into(), "echo 'no token set' >&2; exit 3".into()],
                env: &[],
                cwd: Path::new("."),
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
