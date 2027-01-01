//! What a host is started with, and what it answers.

use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use servo_agent_core::{ProjectConfigPolicy, ProjectWalk};
use servo_agent_plugin_sdk::{
    GivenAgent, PermissionMode, ReasoningEffort, SessionId, SessionSource, Warning, WorktreeChoice,
};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command};

use super::run::Run;
use crate::app::Given;
use crate::args::Fail;

/// What a host is started with, on its standard input. It asks for nothing after this.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Start {
    pub(crate) session: Asked,
    /// What the command line says of every config read, such as `-c`.
    pub(crate) given: Given,
    /// What came of asking whether the project is trusted.
    pub(crate) project: ProjectConfigPolicy,
    /// What was found in the project for that, so that the host does not walk it again.
    pub(crate) walk: ProjectWalk,
    /// `--permissions`.
    pub(crate) permissions: Option<PermissionMode>,
    /// `--effort`.
    pub(crate) effort: Option<ReasoningEffort>,
    /// `--read-only`.
    pub(crate) read_only: bool,
    /// What a plugin opens it for.
    #[serde(default)]
    pub(crate) purpose: Option<String>,
    /// Whether it only reads where that can be enforced.
    #[serde(default)]
    pub(crate) read_only_if_held: bool,
    /// The one command that its model can run.
    #[serde(default)]
    pub(crate) only_command: Option<String>,
    /// The session whose handoff its first message is.
    #[serde(default)]
    pub(crate) handed_off_from: Option<SessionId>,
    /// `--name`.
    pub(crate) name: Option<String>,
    /// `--base`: where the branch of the worktree asked for starts.
    pub(crate) base: Option<String>,
    /// `--agent`, which the host reads. That of a run was read already.
    pub(crate) agent: Option<String>,
    /// What the session is opened to do, when nobody goes to it.
    pub(crate) run: Option<Run>,
    /// Where it is asked for. A run says that for itself.
    #[serde(default)]
    pub(crate) source: Option<SessionSource>,
    /// The `servo` that starts it. The host itself runs from a copy of that.
    #[serde(default)]
    pub(crate) program: Option<PathBuf>,
}

impl Start {
    /// Open `session` as it is, with nothing else asked of it.
    pub(crate) fn plain(session: Asked, given: Given, project: ProjectConfigPolicy) -> Self {
        Self {
            session,
            given,
            project,
            walk: ProjectWalk::default(),
            permissions: None,
            effort: None,
            read_only: false,
            purpose: None,
            read_only_if_held: false,
            only_command: None,
            handed_off_from: None,
            name: None,
            base: None,
            agent: None,
            run: None,
            source: Some(SessionSource::Terminal),
            program: super::program().ok(),
        }
    }
}

impl Start {
    /// Whether its host says itself what it waits for.
    pub(super) fn speaks(&self) -> bool {
        self.run.as_ref().is_some_and(|run| !run.from_screen)
    }

    /// Where the session is started.
    pub(super) fn source(&self) -> Option<SessionSource> {
        match &self.run {
            Some(run) if run.started_by.is_some() => Some(SessionSource::Automation),
            Some(run) if !run.from_screen => Some(SessionSource::Run),
            _ => self.source,
        }
    }
}

/// The session a host is to open.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Asked {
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
        /// What the command that it was started for exits with.
        code: u8,
    },
}

impl From<&Fail> for Answer {
    fn from(fail: &Fail) -> Self {
        Self::Failed {
            problem: fail.to_string(),
            hint: fail.hint().to_owned(),
            code: fail.code(),
        }
    }
}

/// Where a host that is ready is found.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Ready {
    pub(super) session: SessionId,
    pub(super) socket: PathBuf,
    /// What the person should be told of how it opened, and of where it works.
    pub(super) warnings: Vec<Warning>,
    pub(super) notes: Vec<String>,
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
    /// Its process, or `0`, which is none, once that has ended.
    pub(super) fn pid(&self) -> u32 {
        self.0.as_ref().and_then(|host| host.id()).unwrap_or(0)
    }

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

/// The name under which a key that came in a file goes to a host, beside its [`Start`]. The
/// host does not inherit it, and the file is gone.
const KEY: &str = "key";

/// What a host is told on its standard input.
fn told(start: &Start, key: Option<&str>) -> serde_json::Result<Vec<u8>> {
    let mut told = serde_json::to_value(start)?;
    if let (Some(key), Some(fields)) = (key, told.as_object_mut()) {
        fields.insert(KEY.to_owned(), key.into());
    }
    serde_json::to_vec(&told)
}

/// Read what a host was told, and hold the key that came with it.
pub(super) fn heard(told: &[u8]) -> serde_json::Result<Start> {
    let mut told: serde_json::Value = serde_json::from_slice(told)?;
    let key = told.as_object_mut().and_then(|fields| fields.remove(KEY));
    let start: Start = serde_json::from_value(told)?;
    let described = start.given.agent.as_ref().map(GivenAgent::described);
    match described {
        // The agent has no other, not even one that `servo rpc` was started with.
        Some(agent) => {
            if let Some(key) = &agent.key {
                servo_agent_core::keep_key(key.reveal());
            }
        }
        None => {
            if let Some(key) = key.as_ref().and_then(serde_json::Value::as_str) {
                servo_agent_core::keep_key(key);
            }
        }
    }
    Ok(start)
}

/// The line a host says first, before it does anything else.
pub(super) const RUNNING: &str = "running";

/// How long the system may take to let a host run. macOS looks at a program that it has not
/// run before, one at a time and for seconds when it is busy, which the host cannot help.
const TO_RUN: Duration = Duration::from_secs(60);

/// A host that was started and waits to be told what to open. Dropping it ends it.
#[derive(Debug)]
pub(super) struct Waiting {
    starting: Starting,
    stdin: Option<ChildStdin>,
    stdout: Option<BufReader<ChildStdout>>,
    stderr: Option<ChildStderr>,
}

impl Waiting {
    /// Start `host`. One that `speaks` says itself what it waits for, such as the keychain.
    pub(super) fn start(mut host: Command, speaks: bool) -> Result<Self, Fail> {
        host.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(match speaks {
                true => Stdio::inherit(),
                false => Stdio::piped(),
            });
        let mut child = host.spawn().map_err(|error| {
            let program = host.as_std().get_program().display();
            cannot(format!(
                "the session's process {program} could not be started: {error}"
            ))
        })?;
        Ok(Self {
            stdin: child.stdin.take(),
            stdout: child.stdout.take().map(BufReader::new),
            stderr: child.stderr.take(),
            starting: Starting(Some(Box::new(child))),
        })
    }

    /// Tell it what `start` says, and wait for its answer: up to `limit` from when it runs.
    pub(super) async fn open(self, start: &Start, limit: Duration) -> Result<Launched, Fail> {
        let Self {
            starting,
            stdin,
            mut stdout,
            stderr,
        } = self;
        let start = told(start, servo_agent_core::held_key())
            .map_err(|error| cannot(format!("the session's process cannot be told: {error}")))?;
        let mut line = within(TO_RUN, "start", said(&mut stdout)).await?;
        if !line.is_empty() {
            let answered = async {
                if let Some(mut stdin) = stdin {
                    // One that ended already has said why, or says nothing at all.
                    let _ = stdin.write_all(&start).await;
                }
                said(&mut stdout).await
            };
            line = within(limit, "answer", answered).await?;
        }
        if line.is_empty() {
            let mut last_words = String::new();
            if let Some(mut stderr) = stderr {
                let _ = within(limit, "answer", stderr.read_to_string(&mut last_words)).await?;
            }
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
            // Those were its last words, and it is ending.
            Ok(Answer::Locked) => {
                starting.let_go();
                Ok(Launched::Locked)
            }
            Ok(Answer::Failed {
                problem,
                hint,
                code,
            }) => {
                starting.let_go();
                Err(Fail::new(problem, hint).exiting(code))
            }
            Err(error) => Err(cannot(format!(
                "what the session's process answered could not be understood: {error}"
            ))),
        }
    }
}

/// Start `host`, tell it what `start` says, and wait for its answer.
pub(super) async fn launch(
    host: Command,
    start: &Start,
    limit: Duration,
) -> Result<Launched, Fail> {
    Waiting::start(host, start.speaks())?
        .open(start, limit)
        .await
}

/// The next line a host says, or nothing once it has ended. What cannot be read is no answer
/// either.
async fn said(stdout: &mut Option<BufReader<ChildStdout>>) -> String {
    let mut line = String::new();
    if let Some(stdout) = stdout {
        let _ = stdout.read_line(&mut line).await;
    }
    line
}

/// Wait up to `limit` for a host to do `what`.
async fn within<T>(limit: Duration, what: &str, work: impl Future<Output = T>) -> Result<T, Fail> {
    tokio::time::timeout(limit, work).await.map_err(|_| {
        let limit = limit.as_secs_f32();
        cannot(format!(
            "the session's process did not {what} within {limit} seconds"
        ))
    })
}

fn cannot(problem: String) -> Fail {
    Fail::new(problem, HINT)
}

/// What to do about a host that did not start, when it did not say itself.
pub(super) const HINT: &str = "try again, and run servo doctor if it happens again";

#[cfg(test)]
mod tests;
