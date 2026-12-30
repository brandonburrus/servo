//! What Servo changes on GitHub, with the owner's sign-in or their `gh`.
//!
//! Each request is fixed here: the repository and the number are those that the owner turned
//! auto-merge on for, and nothing in one is an address or a path from GitHub or the model.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use serde_json::{Value, json};
use servo_agent_sdk::{GitHubMethod, GitHubProblem, GitHubRefusal, GitHubRepository, GitHubWriter};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWriteExt as _};
use tokio::process::Command;

use crate::pull::line;

/// How long one request may take.
const ASKING: Duration = Duration::from_secs(30);
/// The most that is read of an answer, in bytes.
const ANSWER: u64 = 1024 * 1024;

/// Why GitHub did not do it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Refusal {
    /// What it answered with, if it answered.
    pub(crate) status: Option<u16>,
    /// Its reason, or ours, on one line.
    pub(crate) says: String,
}

impl Refusal {
    pub(crate) fn new(says: impl Into<String>) -> Self {
        Self {
            status: None,
            says: says.into(),
        }
    }
}

/// What became of a merge that was asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Merging {
    /// GitHub works on it, under this name.
    Pending(String),
    Merged(String),
    /// It waits in the merge queue.
    Queued,
    Refused(String),
}

/// The login that something is changed with.
#[derive(Clone)]
pub(crate) enum Login {
    /// Servo's own sign-in, which reaches the repository.
    Servo(Arc<dyn GitHubWriter>),
    Gh {
        program: PathBuf,
        /// Where it runs, which is no folder of the project.
        folder: PathBuf,
    },
}

/// The owner's login, for one repository.
#[derive(Clone)]
pub(crate) struct Writer {
    pub(crate) login: Login,
    pub(crate) repository: GitHubRepository,
}

impl Writer {
    /// Resolve the thread `id` of a review.
    pub(crate) async fn resolve(&self, id: &str) -> Result<(), Refusal> {
        let query = "mutation($id: ID!) { resolveReviewThread(input: { threadId: $id }) \
                     { thread { isResolved } } }";
        self.mutate(query, json!({ "id": id })).await.map(drop)
    }

    /// Answer in the thread `id` of a review.
    pub(crate) async fn reply(&self, id: &str, text: &str) -> Result<(), Refusal> {
        let query = "mutation($id: ID!, $body: String!) { addPullRequestReviewThreadReply(\
                     input: { pullRequestReviewThreadId: $id, body: $body }) { comment { id } } }";
        let with = json!({ "id": id, "body": text });
        self.mutate(query, with).await.map(drop)
    }

    /// Say `text` in the conversation of a pull request.
    pub(crate) async fn comment(&self, number: u64, text: &str) -> Result<(), Refusal> {
        let path = format!("issues/{number}/comments");
        self.request(GitHubMethod::Post, &path, json!({ "body": text }))
            .await
            .map(drop)
    }

    /// Have GitHub Actions run a job again that failed.
    pub(crate) async fn rerun(&self, job: u64) -> Result<(), Refusal> {
        let path = format!("actions/jobs/{job}/rerun");
        self.request(GitHubMethod::Post, &path, json!({}))
            .await
            .map(drop)
    }

    /// Open a pull request for `branch`, and say its number.
    pub(crate) async fn open(
        &self,
        branch: &str,
        base: &str,
        title: &str,
        body: &str,
        draft: bool,
    ) -> Result<u64, Refusal> {
        let with =
            json!({ "head": branch, "base": base, "title": title, "body": body, "draft": draft });
        let answer = self.request(GitHubMethod::Post, "pulls", with).await?;
        let number = answer.get("number").and_then(Value::as_u64);
        number.ok_or_else(unreadable)
    }

    /// Turn off GitHub's own auto-merge for the pull request with this `id`.
    pub(crate) async fn leave_merging_to_us(&self, id: &str) -> Result<(), Refusal> {
        let query = "mutation($id: ID!) { disablePullRequestAutoMerge(input: \
                     { pullRequestId: $id }) { pullRequest { id } } }";
        self.mutate(query, json!({ "id": id })).await.map(drop)
    }

    /// Take the pull request with this `id` out of the merge queue.
    pub(crate) async fn leave_queue(&self, id: &str) -> Result<(), Refusal> {
        let query = "mutation($id: ID!) { dequeuePullRequest(input: { id: $id }) \
                     { mergeQueueEntry { id } } }";
        self.mutate(query, json!({ "id": id })).await.map(drop)
    }

    /// Merge the pull request if its last commit is still `head`, under every rule of the
    /// repository.
    pub(crate) async fn merge(
        &self,
        number: u64,
        head: &str,
        method: &str,
    ) -> Result<Merging, Refusal> {
        let with = json!({ "sha": head, "merge_method": method, "bypass_rules": false });
        let path = format!("pulls/{number}/merge-async");
        match self.request(GitHubMethod::Put, &path, with).await {
            Ok(answer) => merging(&answer),
            // An enterprise server that is too old merges while it is asked.
            Err(refusal) if refusal.status == Some(404) => {
                let path = format!("pulls/{number}/merge");
                let with = json!({ "sha": head, "merge_method": method });
                let answer = self.request(GitHubMethod::Put, &path, with).await?;
                let commit = answer.get("sha").and_then(Value::as_str);
                Ok(Merging::Merged(commit.ok_or_else(unreadable)?.to_owned()))
            }
            Err(refusal) => Err(refusal),
        }
    }

    /// What became of the merge that GitHub calls `name`.
    pub(crate) async fn merged(&self, number: u64, name: &str) -> Result<Merging, Refusal> {
        let plain = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'-';
        if name.is_empty() || !name.bytes().all(plain) {
            return Err(unreadable());
        }
        let path = format!("pulls/{number}/merge-async/{name}");
        merging(&self.request(GitHubMethod::Get, &path, Value::Null).await?)
    }

    async fn mutate(&self, query: &str, variables: Value) -> Result<Value, Refusal> {
        match &self.login {
            Login::Servo(servo) => servo.mutate(query, variables).await.map_err(Refusal::from),
            Login::Gh { program, folder } => {
                let body = json!({ "query": query, "variables": variables });
                self.run(program, folder, &["graphql"], body).await
            }
        }
    }

    async fn request(
        &self,
        method: GitHubMethod,
        path: &str,
        body: Value,
    ) -> Result<Value, Refusal> {
        match &self.login {
            Login::Servo(servo) => servo.send(method, path, body).await.map_err(Refusal::from),
            Login::Gh { program, folder } => {
                let path = format!("repos/{}/{path}", self.repository);
                let method = match method {
                    GitHubMethod::Post => "POST",
                    GitHubMethod::Put => "PUT",
                    GitHubMethod::Patch => "PATCH",
                    GitHubMethod::Delete => "DELETE",
                    _ => "GET",
                };
                self.run(program, folder, &["--method", method, &path], body)
                    .await
            }
        }
    }

    /// Ask with `gh`, which is `program`.
    async fn run(
        &self,
        program: &Path,
        folder: &Path,
        args: &[&str],
        body: Value,
    ) -> Result<Value, Refusal> {
        let mut command = Command::new(program);
        command
            .args(["api", "--hostname", &self.repository.host])
            .args(args)
            .current_dir(folder)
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
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let sent = match body {
            Value::Null => None,
            body => Some(body.to_string()),
        };
        match sent {
            Some(_) => command.args(["--input", "-"]).stdin(Stdio::piped()),
            None => command.stdin(Stdio::null()),
        };
        let asked = async {
            let mut child = command.spawn().map_err(|error| match error.kind() {
                std::io::ErrorKind::NotFound => Refusal::new("gh is not installed"),
                _ => Refusal::new("gh could not be started"),
            })?;
            let (input, out, errors) =
                (child.stdin.take(), child.stdout.take(), child.stderr.take());
            let send = async {
                if let (Some(mut input), Some(sent)) = (input, sent) {
                    // One that stops reading says why.
                    let _ = input.write_all(sent.as_bytes()).await;
                }
            };
            let ((), out, errors) = tokio::join!(send, bounded(out), bounded(errors));
            let ended = child.wait().await;
            let ended = ended.map_err(|_| Refusal::new("gh could not be started"))?;
            let answer = serde_json::from_slice::<Value>(&out);
            if ended.success() {
                // Some of what is done has no answer.
                return Ok(answer.unwrap_or(Value::Null));
            }
            Err(refusal(
                answer.ok().as_ref(),
                &String::from_utf8_lossy(&errors),
                ended.code() == Some(4),
            ))
        };
        match tokio::time::timeout(ASKING, asked).await {
            Ok(answer) => answer,
            Err(_) => Err(Refusal::new("GitHub didn't answer in time")),
        }
    }
}

fn unreadable() -> Refusal {
    Refusal::new("GitHub's answer couldn't be read")
}

/// The start of what `from` holds. The rest is read, so that whoever writes it can end.
async fn bounded(from: Option<impl AsyncRead + Unpin>) -> Vec<u8> {
    let mut read = Vec::new();
    if let Some(mut from) = from {
        let _ = (&mut from).take(ANSWER).read_to_end(&mut read).await;
        let _ = tokio::io::copy(&mut from, &mut tokio::io::sink()).await;
    }
    read
}

fn refusal(answer: Option<&Value>, errors: &str, no_login: bool) -> Refusal {
    let status = errors
        .split("HTTP ")
        .skip(1)
        .find_map(|rest| rest.get(..3)?.parse().ok());
    if no_login || status == Some(401) {
        return Refusal {
            status,
            says: "gh is not signed in".to_owned(),
        };
    }
    let first = errors.lines().next().map(str::trim).unwrap_or_default();
    let first = first.strip_prefix("gh: ").unwrap_or(first);
    Refusal {
        status,
        says: reason(answer, first),
    }
}

/// The reason in an `answer` of GitHub, or `instead` when it has none, on one line.
fn reason(answer: Option<&Value>, instead: &str) -> String {
    let of = |at: &str| answer?.pointer(at)?.as_str().map(str::to_owned);
    let mut says = of("/message")
        .or_else(|| of("/errors/0/message"))
        .or_else(|| of("/details/message"))
        .or_else(|| Some(instead.to_owned()))
        .filter(|says| !says.is_empty())
        .unwrap_or_else(|| "GitHub refused it".to_owned());
    if let Some(more) = of("/errors/0/message").filter(|more| !says.contains(more.as_str())) {
        says = format!("{says}: {more}");
    }
    line(&says, 200)
}

impl From<GitHubRefusal> for Refusal {
    fn from(refusal: GitHubRefusal) -> Self {
        let GitHubRefusal {
            problem,
            status,
            answer,
            ..
        } = refusal;
        let says = match (&problem, status) {
            (GitHubProblem::NotSignedIn(_), _) => "Servo's sign-in to GitHub has ended".to_owned(),
            // It answered, so the reason is there, or it has none.
            (_, Some(_)) => reason(answer.as_ref(), ""),
            (GitHubProblem::TimedOut, None) => "GitHub didn't answer in time".to_owned(),
            (problem, None) => problem.to_string(),
        };
        Self { status, says }
    }
}

fn merging(answer: &Value) -> Result<Merging, Refusal> {
    let text = |at: &str| answer.pointer(at).and_then(Value::as_str);
    let says = || line(text("/details/message").unwrap_or("GitHub refused it"), 200);
    match text("/status") {
        Some("merged") => Ok(Merging::Merged(
            text("/details/sha").unwrap_or_default().to_owned(),
        )),
        Some("enqueued") => Ok(Merging::Queued),
        Some("failed") => Ok(Merging::Refused(says())),
        Some("pending") => {
            let name = text("/details/uuid").ok_or_else(unreadable)?;
            Ok(Merging::Pending(name.to_owned()))
        }
        _ => Err(unreadable()),
    }
}

/// `text` with everything taken apart that a bot, or GitHub, would act on: a name after an
/// `@`, and a command at the start of a line. A reader sees no difference.
pub(crate) fn harmless(text: &str) -> String {
    /// Drawn as nothing.
    const APART: char = '\u{200b}';
    let mut out = String::with_capacity(text.len() + 16);
    for (at, line) in text.split('\n').enumerate() {
        if at > 0 {
            out.push('\n');
        }
        let body = line.trim_start_matches(|c: char| c.is_whitespace() || "><*-+".contains(c));
        let (lead, body) = line.split_at(line.len() - body.len());
        out.push_str(lead);
        if body.starts_with('/') {
            out.push(APART);
        }
        let mut rest = body;
        while let Some(found) = next_at(rest) {
            let (before, after) = rest.split_at(found);
            out.push_str(before);
            out.push(APART);
            rest = after;
        }
        out.push_str(rest);
    }
    out
}

/// Where the first `@` in `text` ends, also one that is written as an entity of HTML.
fn next_at(text: &str) -> Option<usize> {
    text.char_indices().find_map(|(at, c)| match c {
        '@' => Some(at + 1),
        '&' => {
            let end = at + 1 + text[at + 1..].find(';')?;
            let entity = text[at + 1..end].to_ascii_lowercase();
            let number = match entity.strip_prefix('#') {
                Some(digits) => match digits.strip_prefix('x') {
                    Some(hex) => u32::from_str_radix(hex, 16).ok(),
                    None => digits.parse().ok(),
                },
                None => (entity == "commat").then_some(64),
            };
            (number == Some(64)).then_some(end + 1)
        }
        _ => None,
    })
}

/// The programs that work on GitHub with the person's own login.
pub(crate) struct Programs {
    /// Of `gh` and `git`, each by its whole path.
    found: OnceLock<[Option<PathBuf>; 2]>,
    looking: Mutex<Option<JoinHandle<[Option<PathBuf>; 2]>>>,
}

impl Programs {
    /// The ones on `PATH` now. That is read on a thread, because `PATH` can be long and most
    /// commands of Servo need neither.
    pub(crate) fn look_up() -> Self {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let look = move || ["gh", "git"].map(|name| program_in(&path, name));
        Self {
            found: OnceLock::new(),
            looking: Mutex::new(Some(std::thread::spawn(look))),
        }
    }

    #[cfg(test)]
    pub(crate) fn known(gh: Option<PathBuf>, git: Option<PathBuf>) -> Self {
        Self {
            found: OnceLock::from([gh, git]),
            looking: Mutex::new(None),
        }
    }

    pub(crate) fn gh(&self) -> Option<PathBuf> {
        self.found()[0].clone()
    }

    pub(crate) fn git(&self) -> Option<PathBuf> {
        self.found()[1].clone()
    }

    fn found(&self) -> &[Option<PathBuf>; 2] {
        self.found.get_or_init(|| {
            let mut looking = self.looking.lock().unwrap_or_else(PoisonError::into_inner);
            let looking = looking.take().and_then(|looking| looking.join().ok());
            looking.unwrap_or_default()
        })
    }
}

/// The program `name` as it is found now, by its whole path.
pub(crate) fn program(name: &str) -> Option<PathBuf> {
    program_in(&std::env::var_os("PATH")?, name)
}

fn program_in(path: &OsStr, name: &str) -> Option<PathBuf> {
    std::env::split_paths(path)
        .filter(|folder| folder.is_absolute())
        .map(|folder| folder.join(name))
        .find(|path| is_program(path))
}

fn is_program(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::metadata(path)
            .is_ok_and(|held| held.is_file() && held.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

#[cfg(test)]
mod tests;
