//! Starting a server as a child process that speaks MCP on its standard input and output.

use std::collections::VecDeque;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use rmcp::RoleClient;
use rmcp::transport::{IntoTransport, TokioChildProcess};
use servo_agent_plugin_sdk::helpers::groups;
use servo_agent_plugin_sdk::{BASE_ENV, Confinement, SpawnSpec, Stdin};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;

use crate::client::{self, Client, ElicitationBridge, Failed, Stale, StartError};
use crate::confined::ConfinedProcess;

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
/// The program runs with this process's environment, or the part of it that anything may
/// have, plus `env`, in `cwd`, as the leader
/// of its own process group so stopping it stops what it launched too. Its stderr
/// is read in bounded lines into the returned tail and the debug log. When
/// `pid_dir` is present its group is recorded so a later `servo` can reap it if
/// this process is killed.
pub(crate) struct Start<'a> {
    pub(crate) server: &'a str,
    pub(crate) program: &'a str,
    /// The program as a message may name it, before its variables were filled in.
    pub(crate) shown: &'a str,
    pub(crate) args: &'a [String],
    pub(crate) env: &'a [(String, String)],
    /// Whether it gets no more of this process's environment than [`BASE_ENV`].
    pub(crate) only_base_env: bool,
    pub(crate) cwd: &'a Path,
    pub(crate) pid_dir: Option<&'a Path>,
    /// What it runs in, unless it may do what any program of the owner's may.
    pub(crate) confinement: Option<Confinement>,
}

pub(crate) async fn start(
    start: Start<'_>,
    project_root: Option<&Path>,
    stale: Arc<Stale>,
    elicitation: Arc<ElicitationBridge>,
) -> Result<(Client, Arc<StderrTail>), StartError> {
    let Start {
        server,
        program,
        shown,
        args,
        env,
        only_base_env,
        cwd,
        pid_dir,
        confinement,
    } = start;
    if let Some(confinement) = confinement {
        // Which session it is in is for commands to know, which run Servo's own.
        let confinement = confinement.with_env_of(|name| !name.starts_with("SERVO_"));
        let spec = SpawnSpec::new(program, cwd)
            .with_args(args.to_vec())
            .with_env(env.to_vec())
            .with_stdin(Stdin::Piped)
            .with_errors_apart(true);
        let mut child = confinement.spawn(spec).await.map_err(|error| {
            let said = error.to_string().replace(program, shown);
            StartError::Permanent(no_folder(cwd).unwrap_or(said))
        })?;
        let stderr = child.errors();
        let transport = ConfinedProcess::new(child)
            .map_err(|error| StartError::Permanent(spawn_problem(shown, cwd, &error)))?;
        record(pid_dir, server, transport.id()).await;
        let served = serve(transport, stderr, server, project_root, stale, elicitation).await;
        return served.map_err(|error| match error {
            // A sandbox names the program that it could not start.
            StartError::Program(program_failed) if confinement.is_sandboxed() => {
                let hide = |text: String| text.replace(program, shown);
                StartError::Program(Failed {
                    detail: hide(program_failed.detail),
                    ended: program_failed.ended,
                    wrote: program_failed.wrote.map(hide),
                    advice: Some(sandbox_advice(server)),
                })
            }
            other => other,
        });
    }
    let mut command = Command::new(program);
    if only_base_env {
        let kept = BASE_ENV.iter();
        command
            .env_clear()
            .envs(kept.filter_map(|name| Some((name, std::env::var_os(name)?))));
    }
    command
        .args(args)
        .envs(env.iter().map(|(k, v)| (k, v)))
        .current_dir(cwd);
    let (transport, stderr) = TokioChildProcess::builder(command)
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| StartError::Permanent(spawn_problem(shown, cwd, &error)))?;
    record(pid_dir, server, transport.id()).await;
    serve(transport, stderr, server, project_root, stale, elicitation).await
}

/// Record the group of a server that just started, so that a later `servo` can end it.
async fn record(dir: Option<&Path>, server: &str, pid: Option<u32>) {
    let (Some(dir), Some(pid)) = (dir.map(Path::to_path_buf), pid) else {
        return;
    };
    let label = server.to_owned();
    let recording = tokio::task::spawn_blocking(move || groups::record(&dir, &label, pid));
    if let Ok(Err(error)) = recording.await {
        tracing::warn!(
            target: "servo_mcp",
            server,
            "could not record the server's process group: {error}"
        );
    }
}

/// What to do when it is the sandbox that keeps a server from starting.
fn sandbox_advice(server: &str) -> String {
    format!(
        "It runs in the sandbox, because a project defines it. To let it run outside, name \
         {server} for this project in mcp.outside_sandbox of your user config."
    )
}

/// Run the handshake with a program that has started.
async fn serve<T, E, A>(
    transport: T,
    stderr: Option<impl AsyncRead + Send + Unpin + 'static>,
    server: &str,
    project_root: Option<&Path>,
    stale: Arc<Stale>,
    elicitation: Arc<ElicitationBridge>,
) -> Result<(Client, Arc<StderrTail>), StartError>
where
    T: IntoTransport<RoleClient, E, A>,
    E: std::error::Error + Send + Sync + 'static,
{
    let tail = Arc::new(StderrTail::default());
    let draining =
        stderr.map(|stderr| tokio::spawn(drain(server.to_owned(), stderr, Arc::clone(&tail))));
    match client::serve(transport, server, stale, project_root, elicitation).await {
        Ok(client) => Ok((client, tail)),
        Err(error) => {
            let (detail, ended) = error.detail()?;
            // The program's own message is the best explanation, and it is
            // usually still in flight when the handshake notices the exit. Stderr
            // ends when the program does, so wait for that, but not for long: a
            // program that is still running has nothing more to say yet.
            if let Some(draining) = draining {
                let _ = tokio::time::timeout(Duration::from_millis(500), draining).await;
            }
            Err(StartError::Program(Failed {
                detail,
                ended,
                wrote: Some(tail.text()).filter(|text| !text.is_empty()),
                advice: None,
            }))
        }
    }
}

/// That there is nothing at `cwd` to start a program in, which the system reports as it does
/// a program that is missing.
fn no_folder(cwd: &Path) -> Option<String> {
    let place = crate::screen::place(cwd);
    (!cwd.is_dir()).then(|| format!("there is no folder {place} to start it in"))
}

fn spawn_problem(program: &str, cwd: &Path, error: &std::io::Error) -> String {
    if let Some(problem) = no_folder(cwd) {
        return problem;
    }
    match error.kind() {
        std::io::ErrorKind::NotFound => format!("{program} was not found on PATH"),
        std::io::ErrorKind::PermissionDenied => format!("{program} is not executable"),
        _ => format!("{program} could not be started: {error}"),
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

async fn drain<R: AsyncRead + Unpin>(server: String, mut reader: R, tail: Arc<StderrTail>) {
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
mod tests;
