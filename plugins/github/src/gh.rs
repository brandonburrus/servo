//! Asking GitHub through `gh`, which holds the owner's login.
//!
//! It runs on the host, outside the sandbox, so what is asked is fixed here: requests
//! to the host and the repository that were found, with no shell. Only [`Gh::change`] changes
//! something. What `gh` prints
//! about a failure is read for its kind and never shown.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::Value;
use servo_agent_plugin_sdk::GitHubRefusal;
use servo_agent_plugin_sdk::helpers::program::{self, Missing};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWriteExt as _};
use tokio::process::Command;

use crate::repository::Repository;

pub(crate) use servo_agent_plugin_sdk::GitHubProblem as Problem;

/// The most that is read of an answer, in bytes. A hundred pull requests with long texts are
/// a few million.
pub(crate) const ANSWER_MAX: u64 = 16 * 1024 * 1024;
/// The most that is read of what went wrong.
const PROBLEM_MAX: u64 = 64 * 1024;
/// What `gh` exits with when it has no login for a host.
const NOT_SIGNED_IN: i32 = 4;

/// What `gh` says when nothing came back.
const CUT_OFF: [&str; 5] = [
    "error connecting to",
    "dial tcp",
    "no such host",
    "connection re",
    "timeout",
];

/// The `gh` program.
#[derive(Clone, Debug, Default)]
pub(crate) struct Gh {
    /// Where it is, for whoever has found it already.
    program: Option<PathBuf>,
}

impl Gh {
    /// The one at this path.
    pub(crate) fn at(program: impl Into<PathBuf>) -> Self {
        Self {
            program: Some(program.into()),
        }
    }

    /// Whether there is one that can be used for work in `folder`.
    pub(crate) fn is_there(&self, folder: &Path) -> Result<(), Problem> {
        match self.program {
            Some(_) => Ok(()),
            None => program::find("gh", folder).map(drop).map_err(no_gh),
        }
    }

    /// What `path` under `repository` holds.
    pub(crate) async fn get(
        &self,
        folder: &Path,
        repository: &Repository,
        path: &str,
        limit: Duration,
    ) -> Result<Vec<u8>, Problem> {
        let Repository { host, owner, name } = repository;
        let path = format!("repos/{owner}/{name}/{path}");
        let args = ["api", "--method", "GET", "--hostname", host, &path];
        self.run(folder, host, &args, limit).await
    }

    /// The answer to the GraphQL `query` about `repository`, which is `$owner` and `$name`
    /// in it, and `number`, which is `$number`.
    pub(crate) async fn query(
        &self,
        folder: &Path,
        repository: &Repository,
        query: &str,
        number: Option<u64>,
        limit: Duration,
    ) -> Result<Vec<u8>, Problem> {
        let Repository { host, owner, name } = repository;
        let query = format!("query={query}");
        let owner = format!("owner={owner}");
        let name = format!("name={name}");
        let mut args = vec![
            "api",
            "graphql",
            "--hostname",
            host,
            "-f",
            &query,
            "-f",
            &owner,
            "-f",
            &name,
        ];
        let number = number.map(|number| format!("number={number}"));
        if let Some(number) = &number {
            args.extend(["-F", number]);
        }
        self.run(folder, host, &args, limit).await
    }

    /// The last `most` bytes of the log of an Actions job.
    pub(crate) async fn job_log(
        &self,
        folder: &Path,
        repository: &Repository,
        job: u64,
        most: usize,
        limit: Duration,
    ) -> Result<Vec<u8>, Problem> {
        let Repository { host, owner, name } = repository;
        let path = format!("repos/{owner}/{name}/actions/jobs/{job}/logs");
        let args = ["api", "--method", "GET", "--hostname", host, &path];
        self.run_for(folder, host, &args, limit, Wanted::End(most))
            .await
    }

    /// Whether `gh` has a login for `host`, which makes it one of GitHub's.
    pub(crate) async fn knows(&self, folder: &Path, host: &str, limit: Duration) -> bool {
        let args = [
            "auth",
            "status",
            "--hostname",
            host,
            "--json",
            "hosts",
            "--jq",
            // One that could not be checked in time is still a login.
            r#"[.hosts[][] | select(.state != "error")] | length"#,
        ];
        let answer = self.run(folder, host, &args, limit).await;
        let count = answer.ok().and_then(|it| String::from_utf8(it).ok());
        count.is_some_and(|count| count.trim().parse().is_ok_and(|count: u32| count > 0))
    }

    /// The account that `gh` uses for `host`, when it has a login for it.
    pub(crate) async fn login(&self, folder: &Path, host: &str, limit: Duration) -> Option<String> {
        let args = [
            "auth",
            "status",
            "--hostname",
            host,
            "--active",
            "--json",
            "hosts",
            "--jq",
            r#".hosts[][] | select(.state != "error") | .login"#,
        ];
        let said = self.run(folder, host, &args, limit).await.ok()?;
        let said = String::from_utf8(said).ok()?;
        let login = said.lines().next()?.trim();
        let plain = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_');
        // Some logins, such as the one of a workflow, have no plain name.
        let login = if login.bytes().all(plain) { login } else { "" };
        Some(login.to_owned())
    }

    /// The login itself, for what is sent to `host` in the owner's name.
    pub(crate) async fn token(&self, folder: &Path, host: &str, limit: Duration) -> Option<String> {
        let args = ["auth", "token", "--hostname", host];
        let said = self.run(folder, host, &args, limit).await.ok()?;
        let token = String::from_utf8(said).ok()?;
        let token = token.trim();
        (!token.is_empty()).then(|| token.to_owned())
    }

    async fn run(
        &self,
        folder: &Path,
        host: &str,
        args: &[&str],
        limit: Duration,
    ) -> Result<Vec<u8>, Problem> {
        self.run_for(folder, host, args, limit, Wanted::All).await
    }

    /// Have GitHub change what `args` name, to `body` if there is one.
    pub(crate) async fn change(
        &self,
        folder: &Path,
        host: &str,
        args: &[&str],
        body: &Value,
        limit: Duration,
    ) -> Result<Value, GitHubRefusal> {
        let failed = |problem| GitHubRefusal::new(problem, None, None);
        let mut command = self.command(folder).map_err(failed)?;
        command.args(["api", "--hostname", host]).args(args);
        let sent = (!body.is_null()).then(|| body.to_string());
        if sent.is_some() {
            command.args(["--input", "-"]).stdin(Stdio::piped());
        }
        let asked = async {
            let mut child = command.spawn().map_err(|error| failed(not_begun(&error)))?;
            let (input, out) = (child.stdin.take(), child.stdout.take());
            let send = async {
                if let (Some(mut input), Some(sent)) = (input, sent) {
                    // One that stops reading says why.
                    let _ = input.write_all(sent.as_bytes()).await;
                }
            };
            let ((), said, problem) = tokio::join!(
                send,
                bounded(out, ANSWER_MAX),
                bounded(child.stderr.take(), PROBLEM_MAX)
            );
            let ended = child.wait().await.map_err(|_| failed(Problem::GhFailed))?;
            let answer = said.and_then(|said| serde_json::from_slice(&said).ok());
            if ended.success() {
                // Some of what is done has no answer.
                return Ok(answer.unwrap_or(Value::Null));
            }
            let problem = problem.unwrap_or_default();
            let problem = String::from_utf8_lossy(&problem);
            let kind = kind_of(&problem, ended.code(), host);
            Err(GitHubRefusal::new(kind, status_in(&problem), answer))
        };
        let answer = tokio::time::timeout(limit, asked).await;
        answer.unwrap_or_else(|_| Err(failed(Problem::TimedOut)))
    }

    /// `gh` for work in `folder`. It runs in no folder of the project.
    fn command(&self, folder: &Path) -> Result<Command, Problem> {
        let mut command = match &self.program {
            Some(program) => {
                let mut command = Command::new(program);
                command
                    .current_dir("/")
                    .env("PATH", program::search_path(folder));
                command
            }
            None => program::command("gh", folder).map_err(no_gh)?.into(),
        };
        command
            // Nothing sends the request somewhere else, and nothing asks or adds to what is
            // printed.
            .env_remove("GH_HOST")
            .env_remove("GH_REPO")
            .env_remove("GH_DEBUG")
            .env_remove("GH_FORCE_TTY")
            .env_remove("DEBUG")
            .env_remove("CLICOLOR_FORCE")
            .env("NO_COLOR", "1")
            .env("GH_PROMPT_DISABLED", "1")
            .env("GH_NO_UPDATE_NOTIFIER", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            // A wait that is given up ends it.
            .kill_on_drop(true);
        Ok(command)
    }

    async fn run_for(
        &self,
        folder: &Path,
        host: &str,
        args: &[&str],
        limit: Duration,
        wanted: Wanted,
    ) -> Result<Vec<u8>, Problem> {
        let mut command = self.command(folder)?;
        command.args(args);
        let asked = async {
            let mut child = command.spawn().map_err(|error| not_begun(&error))?;
            let out = child.stdout.take();
            let said = async {
                match wanted {
                    Wanted::All => bounded(out, ANSWER_MAX).await,
                    Wanted::End(most) => end_of(out, most).await,
                }
            };
            let (said, problem) = tokio::join!(said, bounded(child.stderr.take(), PROBLEM_MAX));
            let ended = child.wait().await.map_err(|_| Problem::GhFailed)?;
            match (ended.success(), said) {
                (true, Some(said)) => Ok(said),
                // It ends badly too when nobody reads on.
                (_, None) => Err(Problem::Unreadable),
                (false, Some(_)) => {
                    let problem = problem.unwrap_or_default();
                    let problem = String::from_utf8_lossy(&problem);
                    Err(kind_of(&problem, ended.code(), host))
                }
            }
        };
        match tokio::time::timeout(limit, asked).await {
            Ok(answer) => answer,
            Err(_) => Err(Problem::TimedOut),
        }
    }
}

/// How much of an answer is wanted.
#[derive(Clone, Copy)]
enum Wanted {
    /// All of it, or nothing when it is longer than [`ANSWER_MAX`].
    All,
    /// Its last bytes, whatever its length.
    End(usize),
}

/// The last bytes of something long.
pub(crate) struct End {
    most: usize,
    read: Vec<u8>,
}

impl End {
    pub(crate) fn of(most: usize) -> Self {
        Self {
            most,
            read: Vec::new(),
        }
    }

    pub(crate) fn push(&mut self, piece: &[u8]) {
        self.read.extend_from_slice(piece);
        // Not for each piece, which would move all of it each time.
        if self.read.len() > self.most.saturating_mul(2).max(256 * 1024) {
            self.read.drain(..self.read.len() - self.most);
        }
    }

    pub(crate) fn into_bytes(mut self) -> Vec<u8> {
        self.read.drain(..self.read.len().saturating_sub(self.most));
        self.read
    }
}

/// The last `most` bytes of what `from` holds.
async fn end_of(from: Option<impl AsyncRead + Unpin>, most: usize) -> Option<Vec<u8>> {
    let mut from = from?;
    let mut end = End::of(most);
    let mut read = vec![0; 64 * 1024];
    loop {
        match from.read(&mut read).await.ok()? {
            0 => return Some(end.into_bytes()),
            some => end.push(&read[..some]),
        }
    }
}

/// All that `from` holds, or `None` when that is more than `most` or cannot be read. It stops
/// reading there, so whoever writes on is told that nobody listens.
async fn bounded(from: Option<impl AsyncRead + Unpin>, most: u64) -> Option<Vec<u8>> {
    let mut read = Vec::new();
    let mut from = from?.take(most + 1);
    from.read_to_end(&mut read).await.ok()?;
    (read.len() as u64 <= most).then_some(read)
}

fn no_gh(missing: Missing) -> Problem {
    match missing.refused() {
        Some(_) => Problem::NotTrusted(missing.to_string()),
        None => Problem::NotInstalled,
    }
}

fn not_begun(error: &std::io::Error) -> Problem {
    match error.kind() {
        std::io::ErrorKind::NotFound => Problem::NotInstalled,
        _ => Problem::GhFailed,
    }
}

/// The status in what `gh` says of a failure.
fn status_in(said: &str) -> Option<u16> {
    let mut after = said.split("HTTP ").skip(1);
    after.find_map(|rest| rest.get(..3)?.parse().ok())
}

/// What kind of failure `gh` reports with `said`, such as `gh: Not Found (HTTP 404)`.
fn kind_of(said: &str, code: Option<i32>, host: &str) -> Problem {
    let status = status_in(said);
    if code == Some(NOT_SIGNED_IN) || status == Some(401) {
        return Problem::NotSignedIn(host.to_owned());
    }
    if status == Some(429) || said.to_ascii_lowercase().contains("rate limit") {
        return Problem::RateLimit;
    }
    // What GraphQL says of a repository, with a status that says all is well.
    if said.contains("Could not resolve to a") {
        return Problem::NoSuch;
    }
    match status {
        // Issues can be turned off, deleted, or behind a sign-in of an organization.
        Some(403 | 404 | 410 | 451) => Problem::NoSuch,
        Some(status) => Problem::Status(status),
        None if said.contains("certificate") => Problem::NotGitHub,
        None if CUT_OFF.iter().any(|it| said.contains(it)) => Problem::Unreachable,
        None => Problem::GhFailed,
    }
}

#[cfg(test)]
pub(crate) mod tests;
