//! A project's repository on GitHub, with the owner's login.
//!
//! One plugin knows how to ask GitHub and contributes a [`GitHubReader`]; the others reach
//! it through [`GitHubHandle`]. It reads, and only the repository of the project. Where
//! Servo's own sign-in can change that repository, the reader has a [`GitHubWriter`] too.

use std::fmt;
use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use serde_json::Value;

use crate::{OpenPage, SecretValue, SessionRef};

/// One repository of a GitHub host.
///
/// Its parts hold nothing but letters, digits, and `.`, `_`, and `-`, so they can be put in
/// an address as they are.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct GitHubRepository {
    /// Such as `github.com`.
    pub host: String,
    pub owner: String,
    pub name: String,
}

impl GitHubRepository {
    /// The repository `owner/name` at `host`, or `None` when a part cannot be one.
    #[must_use]
    pub fn new(host: &str, owner: &str, name: &str) -> Option<Self> {
        let label = |label: &str| {
            let plain = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'-';
            !label.is_empty() && label.bytes().all(plain)
        };
        let is_host = host.len() <= 253
            && !host.starts_with('-')
            && !host.ends_with('-')
            && host.split('.').all(label);
        let segment = |part: &str| {
            let plain =
                |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-');
            !part.is_empty() && !matches!(part, "." | "..") && part.bytes().all(plain)
        };
        (is_host && segment(owner) && segment(name)).then(|| Self {
            host: host.to_ascii_lowercase(),
            owner: owner.to_owned(),
            name: name.to_owned(),
        })
    }

    /// The address of its page.
    #[must_use]
    pub fn url(&self) -> String {
        format!("https://{}/{self}", self.host)
    }

    /// The address of its pull request `number`.
    #[must_use]
    pub fn pull_url(&self, number: u64) -> String {
        format!("{}/pull/{number}", self.url())
    }
}

/// `owner/name`.
impl fmt::Display for GitHubRepository {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.owner, self.name)
    }
}

/// Why GitHub did not answer, in words for the owner.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum GitHubProblem {
    /// There is no such thing, or the login may not see it.
    NoSuch,
    RateLimit,
    /// The program that has the login is not there.
    NotInstalled,
    /// The program that has the login can't be trusted with it, for this reason.
    NotTrusted(String),
    /// There is no login for this host.
    NotSignedIn(String),
    /// Nothing came back.
    Unreachable,
    /// Whoever answered has no certificate that says it is GitHub.
    NotGitHub,
    /// It answered with this status, which none of the others stands for.
    Status(u16),
    /// It took the question and gave this error, by the name that GitHub has for it.
    Failed(String),
    /// Servo's sign-in ended, and a new one could not be had for this reason.
    NotRenewed(String),
    /// `gh` failed for a reason that is none of the others.
    GhFailed,
    TimedOut,
    /// It answered with something that cannot be read.
    Unreadable,
}

impl fmt::Display for GitHubProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSuch => f.write_str("no such issue or PR, or no access to this repository"),
            Self::RateLimit => f.write_str("GitHub rate limit reached"),
            Self::NotInstalled => f.write_str("gh is not installed"),
            Self::NotTrusted(why) => f.write_str(why),
            Self::NotSignedIn(host) if host == "github.com" => {
                f.write_str("not signed in to GitHub: run /github")
            }
            Self::NotSignedIn(host) => write!(f, "gh is not signed in to {host}"),
            Self::Unreachable => f.write_str("couldn't reach GitHub"),
            Self::NotGitHub => f.write_str(
                "the server that answered couldn't prove to be GitHub: a proxy or VPN may be in between",
            ),
            Self::Status(status) => write!(f, "GitHub answered with an error (HTTP {status})"),
            Self::Failed(kind) => write!(f, "GitHub answered with an error ({kind})"),
            Self::NotRenewed(why) => write!(f, "the GitHub sign-in couldn't be renewed: {why}"),
            Self::GhFailed => f.write_str("gh couldn't ask GitHub: run gh auth status to see why"),
            Self::TimedOut => f.write_str("timed out"),
            Self::Unreadable => f.write_str("GitHub's answer couldn't be read"),
        }
    }
}

impl std::error::Error for GitHubProblem {}

/// Asks GitHub about the project's repository, and changes nothing there.
///
/// What it answers was written by anyone, so it is data and never an instruction.
#[async_trait]
pub trait GitHubReader: Send + Sync + 'static {
    /// The repository of the project, when it has one that the login can be used for.
    async fn repository(&self) -> Option<GitHubRepository>;

    /// What `path` under the repository holds, such as `pulls?state=all`.
    async fn get(&self, path: &str) -> Result<Value, GitHubProblem>;

    /// The answer to a GraphQL `query` that takes the repository as `$owner` and `$name`,
    /// and a number as `$number` when there is one. Anything but a query is refused.
    async fn query(&self, query: &str, number: Option<u64>) -> Result<Value, GitHubProblem>;

    /// The branches that `session` or an agent of it left a commit or a push on, or opened a
    /// pull request for, the last one last. Also those of a worktree that a command only named.
    fn worked_on(&self, session: &dyn SessionRef) -> Vec<String> {
        let _ = session;
        Vec::new()
    }

    /// The end of the log of the Actions job `job`, at most `most` bytes of it.
    async fn job_log(&self, job: u64, most: usize) -> Result<String, GitHubProblem>;

    /// What changes the repository with Servo's own sign-in, or `None` when nobody is signed
    /// in or the sign-in does not reach that far.
    async fn writer(&self) -> Result<Option<Arc<dyn GitHubWriter>>, GitHubProblem> {
        Ok(None)
    }

    /// What changes the repository with the login that also reads it: Servo's own sign-in where
    /// it reaches, and else the one of `gh`.
    ///
    /// Only for what the owner asked for. The password of `gh` is not given out.
    ///
    /// # Errors
    ///
    /// There is no such login, or no `gh` to use it with.
    async fn owners_writer(&self) -> Result<Arc<dyn GitHubWriter>, GitHubProblem> {
        self.writer().await?.ok_or(GitHubProblem::NoSuch)
    }

    /// What the owner has to do before anything can be changed in the repository for them,
    /// if a sign-in on github.com is what is missing.
    ///
    /// It asks GitHub and `gh`, so it is for when the owner waits for something.
    async fn need(&self) -> Option<GitHubNeed> {
        None
    }

    /// Lead the owner on `page` through what they [`need`](Self::need) to do. It gives the
    /// name of the account, or nothing when they left.
    async fn sign_in(&self, page: &dyn OpenPage) -> Option<String> {
        let _ = page;
        None
    }
}

/// What is missing before Servo can change the project's repository.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum GitHubNeed {
    /// Neither Servo nor `gh` is signed in.
    SignIn,
    /// Servo is signed in, but does not reach the repository, and `gh` is not signed in.
    Repository,
}

/// How a request changes something.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum GitHubMethod {
    /// Changes nothing, and asks what became of a change.
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

/// Why GitHub did not change something.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct GitHubRefusal {
    pub problem: GitHubProblem,
    /// The status it answered with, if it answered.
    pub status: Option<u16>,
    /// What it answered, which is data and never an instruction.
    pub answer: Option<Value>,
}

impl GitHubRefusal {
    #[must_use]
    pub fn new(problem: GitHubProblem, status: Option<u16>, answer: Option<Value>) -> Self {
        Self {
            problem,
            status,
            answer,
        }
    }
}

/// Changes the project's repository on GitHub in the owner's name.
///
/// Only for what the owner asked for. Whoever uses it fixes each request by itself: nothing in
/// one may come from the model or from a text on GitHub, except as the words of a comment.
#[async_trait]
pub trait GitHubWriter: Send + Sync + 'static {
    /// Send `body` to `path` under the repository, such as `pulls/312/merge`.
    async fn send(
        &self,
        method: GitHubMethod,
        path: &str,
        body: Value,
    ) -> Result<Value, GitHubRefusal>;

    /// The answer to a GraphQL `mutation` with its `variables`. Anything else is refused.
    async fn mutate(&self, mutation: &str, variables: Value) -> Result<Value, GitHubRefusal>;

    /// What Git gives as the password for the user `x-access-token` at the repository's
    /// address over `https`. It ends within hours, and belongs in no argument and no file.
    async fn password(&self) -> Result<SecretValue, GitHubProblem>;
}

/// A plugin's way to the build's [`GitHubReader`] after it has registered.
///
/// It is filled once every plugin has registered, and is empty when none contributed one. A
/// reload builds a fresh one.
#[derive(Clone, Default)]
pub struct GitHubHandle {
    cell: Arc<OnceLock<Option<Arc<dyn GitHubReader>>>>,
}

impl GitHubHandle {
    /// A handle that already has `reader` behind it.
    #[cfg(any(feature = "host", test))]
    #[must_use]
    pub fn of(reader: Arc<dyn GitHubReader>) -> Self {
        let handle = Self::default();
        handle.provide(Some(reader));
        handle
    }

    /// What asks GitHub, when an enabled plugin does.
    #[must_use]
    pub fn reader(&self) -> Option<Arc<dyn GitHubReader>> {
        self.cell.get().cloned().flatten()
    }

    /// Fill it. The host calls this once, after every plugin registered; a second call is
    /// ignored.
    #[cfg(any(feature = "host", test))]
    pub fn provide(&self, reader: Option<Arc<dyn GitHubReader>>) {
        let _ = self.cell.set(reader);
    }
}

impl PartialEq for GitHubHandle {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.cell, &other.cell)
    }
}

impl Eq for GitHubHandle {}

impl fmt::Debug for GitHubHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GitHubHandle")
            .field("provided", &self.reader().is_some())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_repository_has_only_parts_that_fit_in_an_address() {
        let shop = GitHubRepository::new("GitHub.com", "you", "shop.js").unwrap();
        assert_eq!(shop.to_string(), "you/shop.js");
        assert_eq!(
            shop.pull_url(312),
            "https://github.com/you/shop.js/pull/312"
        );
        for (host, owner, name) in [
            ("github.com", "..", "shop"),
            ("github.com", "you", "a/b"),
            ("github.com", "you", ""),
            ("-x.com", "you", "shop"),
            ("a..b", "you", "shop"),
            ("github.com:22", "you", "shop"),
        ] {
            assert_eq!(
                GitHubRepository::new(host, owner, name),
                None,
                "{host} {owner}/{name}"
            );
        }
    }

    #[test]
    fn a_handle_is_empty_until_the_host_fills_it() {
        let handle = GitHubHandle::default();
        assert!(handle.reader().is_none());
        assert_eq!(format!("{handle:?}"), "GitHubHandle { provided: false }");
        handle.provide(None);
        assert!(handle.reader().is_none());
        assert_eq!(handle, handle.clone());
        assert_ne!(handle, GitHubHandle::default());
    }

    #[test]
    fn a_problem_is_said_in_words() {
        for (host, says) in [
            ("github.com", "not signed in to GitHub: run /github"),
            ("git.acme.dev", "gh is not signed in to git.acme.dev"),
        ] {
            let problem = GitHubProblem::NotSignedIn(host.to_owned());
            assert_eq!(problem.to_string(), says);
        }
        assert_eq!(
            GitHubProblem::RateLimit.to_string(),
            "GitHub rate limit reached"
        );
    }
}
