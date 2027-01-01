//! Answers other plugins' questions about the project's repository.
//!
//! What they may ask is fixed to that repository and to reading: a path under it, a GraphQL
//! query, or the log of a job. What changes it is in [`crate::writer`].

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;
use servo_agent_plugin_sdk::{
    GitHubNeed, GitHubProblem, GitHubReader, GitHubRepository, GitHubWriter, OpenPage, SessionRef,
};

use crate::asker::Asker;
use crate::repository::{Finder, Repository};
use crate::signing;
use crate::worked::worked_on;
use crate::writer::Reach;

/// How long one question may take.
const ASKING: Duration = Duration::from_secs(20);

/// How long the log of a job may take, which can be long.
const READING_A_LOG: Duration = Duration::from_secs(60);

#[derive(Debug)]
pub(crate) struct Reader {
    finder: Arc<Finder>,
    github: Asker,
    folder: PathBuf,
    /// Whether the host is one of GitHub's, once it was asked.
    known: tokio::sync::OnceCell<bool>,
    reach: Reach,
}

impl Reader {
    pub(crate) fn new(finder: Arc<Finder>, github: Asker, folder: &Path) -> Self {
        Self {
            finder,
            github,
            folder: folder.to_owned(),
            known: tokio::sync::OnceCell::new(),
            reach: Reach::default(),
        }
    }

    /// The project's repository, and how far Servo's sign-in reaches there.
    pub(crate) async fn project(&self) -> Option<(&Repository, &Reach)> {
        Some((self.found().await?, &self.reach))
    }

    async fn found(&self) -> Option<&Repository> {
        let found = self.finder.repository().await?;
        // Only then is the owner's login used there.
        let known = self.known.get_or_init(|| async {
            let github = &self.github;
            github.knows(&self.folder, &found.host, ASKING).await
        });
        known.await.then_some(found)
    }

    async fn wanted(&self) -> Result<&Repository, GitHubProblem> {
        self.found().await.ok_or(GitHubProblem::NoSuch)
    }
}

#[async_trait]
impl GitHubReader for Reader {
    async fn repository(&self) -> Option<GitHubRepository> {
        let Repository { host, owner, name } = self.found().await?;
        GitHubRepository::new(host, owner, name)
    }

    async fn get(&self, path: &str) -> Result<Value, GitHubProblem> {
        let repository = self.wanted().await?;
        if !stays_inside(path) {
            return Err(GitHubProblem::NoSuch);
        }
        let said = self.github.get(&self.folder, repository, path, ASKING);
        read(&said.await?)
    }

    async fn query(&self, query: &str, number: Option<u64>) -> Result<Value, GitHubProblem> {
        let repository = self.wanted().await?;
        if !only_reads(query) {
            return Err(GitHubProblem::NoSuch);
        }
        let said = self
            .github
            .query(&self.folder, repository, query, number, ASKING);
        read(&said.await?)
    }

    fn worked_on(&self, session: &dyn SessionRef) -> Vec<String> {
        let kept = session.plugin_dir(crate::ID);
        kept.and_then(|kept| worked_on(&kept).ok())
            .unwrap_or_default()
    }

    async fn job_log(&self, job: u64, most: usize) -> Result<String, GitHubProblem> {
        let repository = self.wanted().await?;
        let said = self
            .github
            .job_log(&self.folder, repository, job, most, READING_A_LOG);
        Ok(String::from_utf8_lossy(&said.await?).into_owned())
    }

    async fn face(&self, address: &str, most: usize) -> Result<Vec<u8>, GitHubProblem> {
        let repository = self.wanted().await?;
        self.github.face(repository, address, most, ASKING).await
    }

    async fn writer(&self) -> Result<Option<Arc<dyn GitHubWriter>>, GitHubProblem> {
        let repository = self.wanted().await?;
        let Some(account) = self.github.account_for(repository) else {
            return Ok(None);
        };
        let writer = self.reach.writer(account, repository).await?;
        Ok(writer.map(|writer| Arc::new(writer) as Arc<dyn GitHubWriter>))
    }

    async fn owners_writer(&self) -> Result<Arc<dyn GitHubWriter>, GitHubProblem> {
        if let Some(servo) = self.writer().await? {
            return Ok(servo);
        }
        let repository = self.wanted().await?;
        let gh = self.github.gh_writer(&self.folder, repository)?;
        Ok(Arc::new(gh))
    }

    async fn need(&self) -> Option<GitHubNeed> {
        let repository = self.found().await?;
        let account = self.github.account_for(repository)?;
        let need = match account.login().await {
            None => GitHubNeed::SignIn,
            // One that can't say now is not what is missing.
            Some(_) => match self.reach.writer(account, repository).await {
                Ok(None) => GitHubNeed::Repository,
                _ => return None,
            },
        };
        let gh = account.gh(&self.folder).await;
        gh.is_none().then_some(need)
    }

    async fn sign_in(&self, page: &dyn OpenPage) -> Option<String> {
        let repository = self.found().await?;
        let account = self.github.account_for(repository)?;
        let login = match account.login().await {
            Some(login) => login,
            None => signing::enter(account, page).await?,
        };
        let goes_on = signing::choose(account, &login, &self.reach, repository, page);
        goes_on.await.then_some(login)
    }
}

fn read(said: &[u8]) -> Result<Value, GitHubProblem> {
    serde_json::from_slice(said).map_err(|_| GitHubProblem::Unreadable)
}

/// Whether `path` is one under the repository, and stays there however it is read.
pub(crate) fn stays_inside(path: &str) -> bool {
    let (place, _) = path.split_once('?').unwrap_or((path, ""));
    let plain = |byte: u8| byte.is_ascii_graphic() && !matches!(byte, b'\\' | b'#' | b'{' | b'}');
    let segment = |part: &str| !matches!(part.to_ascii_lowercase().as_str(), "" | "." | "..");
    path.bytes().all(plain)
        && place.split('/').all(segment)
        && !place.to_ascii_lowercase().contains("%2e")
}

/// Whether `query` is one GraphQL query. An operation of another kind has to be named by its
/// kind, wherever it stands. A text in the query may hold any word.
fn only_reads(query: &str) -> bool {
    let mut outside = String::with_capacity(query.len());
    let mut chars = query.chars();
    while let Some(c) = chars.next() {
        outside.push(c);
        if c != '"' {
            continue;
        }
        loop {
            match chars.next() {
                Some('\\') => drop(chars.next()),
                Some('"') => break,
                Some('\n') | None => return false,
                Some(_) => {}
            }
        }
    }
    // A text of several lines, or a comment, could hide where the next text begins.
    let plain = !outside.contains("\"\"") && !outside.contains('#');
    let mut words = outside.split(|c: char| !c.is_ascii_alphanumeric() && c != '_');
    plain
        && query.starts_with("query")
        && words.all(|word| !matches!(word, "mutation" | "subscription"))
}

#[cfg(test)]
mod tests;
