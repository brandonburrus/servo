//! What Servo changes on GitHub, with the owner's sign-in or their `gh`.
//!
//! Each request is fixed here: the repository and the number are those that the owner turned
//! auto-merge on for, and nothing in one is an address or a path from GitHub or the model.

use std::sync::Arc;

use serde_json::{Value, json};
use servo_agent_plugin_sdk::{GitHubMethod, GitHubProblem, GitHubRefusal, GitHubWriter};

use crate::pull::line;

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

/// The owner's login, for one repository: Servo's own sign-in, or the one of `gh`.
#[derive(Clone)]
pub(crate) struct Writer(pub(crate) Arc<dyn GitHubWriter>);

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
        self.0.mutate(query, variables).await.map_err(Refusal::from)
    }

    async fn request(
        &self,
        method: GitHubMethod,
        path: &str,
        body: Value,
    ) -> Result<Value, Refusal> {
        self.0.send(method, path, body).await.map_err(Refusal::from)
    }
}

fn unreadable() -> Refusal {
    Refusal::new("GitHub's answer couldn't be read")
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
            (GitHubProblem::NotSignedIn(_), _) => problem.to_string(),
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

#[cfg(test)]
mod tests;
