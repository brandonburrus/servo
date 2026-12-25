//! What a host is started with, and what it answers.

use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use servo_agent_core::{ConfigOverride, ProjectConfigPolicy};
use servo_agent_sdk::{PermissionMode, SessionId, Warning, WorktreeChoice};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::process::{Child, Command};

use crate::args::Fail;

/// What a host is started with, on its standard input. It asks for nothing after this.
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Start {
    pub(super) session: Asked,
    /// The command line's `-c`.
    pub(super) overrides: Vec<ConfigOverride>,
    /// What came of asking whether the project is trusted.
    pub(super) project: ProjectConfigPolicy,
    /// `--permissions`.
    pub(super) permissions: Option<PermissionMode>,
}

/// The session a host is to open.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Asked {
    Stored {
        id: SessionId,
        model: Option<String>,
    },
    New {
        cwd: Option<PathBuf>,
        model: Option<String>,
        worktree: WorktreeChoice,
        unsaved: bool,
    },
}

/// The one line a host answers.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Answer {
    Ready(Ready),
    /// Another process has the session.
    Locked,
    Failed {
        problem: String,
        hint: String,
    },
}

/// Where a host that is ready is found.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Ready {
    pub(super) session: SessionId,
    pub(super) socket: PathBuf,
    /// What the person should be told of how it opened.
    pub(super) warnings: Vec<Warning>,
}

/// What came of starting a host.
#[derive(Debug)]
pub(super) enum Launched {
    Ready(Starting, Ready),
    /// Another process has the session.
    Locked,
}

/// A host this process started. Dropping it ends the host, unless it was let go.
#[derive(Debug)]
pub(super) struct Starting(Option<Box<Child>>);

impl Starting {
    /// The host goes on by itself from here.
    pub(super) fn let_go(mut self) {
        // Once it ends, the runtime clears away what is left of it.
        self.0.take();
    }
}

impl Drop for Starting {
    fn drop(&mut self) {
        if let Some(host) = &mut self.0 {
            let _ = host.start_kill();
        }
    }
}

/// Start `host`, tell it what `start` says, and wait up to `limit` for its answer.
pub(super) async fn launch(
    mut host: Command,
    start: &Start,
    limit: Duration,
) -> Result<Launched, Fail> {
    let cannot = |problem: String| Fail::new(problem, HINT);
    let start = serde_json::to_vec(start)
        .map_err(|error| cannot(format!("the session's process cannot be told: {error}")))?;
    host.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = host.spawn().map_err(|error| {
        let program = host.as_std().get_program().display();
        cannot(format!(
            "the session's process {program} could not be started: {error}"
        ))
    })?;
    let (stdin, stdout, stderr) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    let starting = Starting(Some(Box::new(child)));
    let answered = async {
        if let Some(mut stdin) = stdin {
            // One that ended already has said why, or says nothing at all.
            let _ = stdin.write_all(&start).await;
        }
        let mut line = String::new();
        if let Some(stdout) = stdout {
            // What cannot be read is no answer either.
            let _ = BufReader::new(stdout).read_line(&mut line).await;
        }
        let mut last_words = String::new();
        if line.is_empty()
            && let Some(mut stderr) = stderr
        {
            let _ = stderr.read_to_string(&mut last_words).await;
        }
        (line, last_words)
    };
    let (line, last_words) = tokio::time::timeout(limit, answered).await.map_err(|_| {
        let limit = limit.as_secs_f32();
        cannot(format!(
            "the session's process did not answer within {limit} seconds"
        ))
    })?;
    if line.is_empty() {
        let said = match last_words.trim() {
            "" => String::new(),
            words => format!(": {words}"),
        };
        return Err(cannot(format!(
            "the session's process ended before it was ready{said}"
        )));
    }
    match serde_json::from_str(&line) {
        Ok(Answer::Ready(ready)) => Ok(Launched::Ready(starting, ready)),
        Ok(Answer::Locked) => Ok(Launched::Locked),
        Ok(Answer::Failed { problem, hint }) => Err(Fail::new(problem, hint)),
        Err(error) => Err(cannot(format!(
            "what the session's process answered could not be understood: {error}"
        ))),
    }
}

/// What to do about a host that did not start, when it did not say itself.
pub(super) const HINT: &str = "try again, and run servo doctor if it happens again";

#[cfg(test)]
mod tests;
