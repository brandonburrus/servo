//! `#123` as a name: the issues and pull requests that finish it, and what one says.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;
use servo_agent_sdk::{Completion, Completions, Error, NameSign, NameSource, Reference, Result};
use tokio::sync::{OnceCell, Semaphore};
use tokio::task::AbortHandle;
use tokio::time::Instant;

use crate::gh::{Gh, Problem};
use crate::repository::{Finder, GITHUB, Repository};
use crate::text;

/// How long one issue may take to be read, and the check of a host.
const ASKING: Duration = Duration::from_secs(5);
/// How long the issues of one state may take to be listed. Nobody waits for that.
const LISTING: Duration = Duration::from_secs(10);
/// How many issues are read at once.
const AT_ONCE: usize = 4;
/// How long a list is taken for what the repository has.
const FRESH: Duration = Duration::from_secs(5 * 60);
/// How long it is taken that there is none, so that a key typed asks no more than that, and a
/// sign-in is soon noticed.
const FAILED: Duration = Duration::from_secs(15);

/// What is kept of each issue in a list.
const KEEP_ROWS: &str = "[.[] | {number, title, state, pull_request: (.pull_request != null)}]";
/// What is kept of an issue that a message names.
const KEEP_ONE: &str = "{title, html_url, pull_request: (.pull_request != null)}";
const KEEP_ONE_WITH_BODY: &str = "{title, html_url, body, pull_request: (.pull_request != null)}";

/// An issue or a pull request, as a row of the list has it.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
struct Listed {
    number: u32,
    title: String,
    state: String,
    pull_request: bool,
}

impl Listed {
    fn row(&self) -> Completion {
        let kind = match (self.state.as_str(), self.pull_request) {
            ("open", false) => "issue",
            ("open", true) => "PR",
            (_, false) => "closed issue",
            (_, true) => "closed PR",
        };
        let label = format!("#{}: {}", self.number, text::title(&self.title));
        Completion::new(self.number.to_string(), kind).with_label(label)
    }
}

/// An issue or a pull request, as a message names it.
#[derive(Debug, Deserialize)]
struct Read {
    title: String,
    html_url: String,
    #[serde(default)]
    body: Option<String>,
    pull_request: bool,
}

/// What is known of the repository's issues. It is only ever in memory.
#[derive(Debug, Default)]
enum List {
    #[default]
    Unread,
    Reading(AbortHandle),
    Known(Instant, Vec<Listed>),
    Failed(Instant, Problem),
    /// The host is none of GitHub's, so there is nothing to list.
    Nowhere,
}

/// The numbers of a project's repository, as names for `#`.
#[derive(Debug)]
pub(crate) struct References {
    asks: Arc<Asks>,
    include_body: bool,
    at_once: Semaphore,
}

/// What a list is read with, beside the session.
#[derive(Debug)]
struct Asks {
    finder: Arc<Finder>,
    gh: Gh,
    folder: PathBuf,
    /// Whether the repository's host is one of GitHub's, asked once.
    is_github: OnceCell<bool>,
    list: Mutex<List>,
}

impl References {
    pub(crate) fn new(finder: Arc<Finder>, gh: Gh, folder: &Path, include_body: bool) -> Self {
        Self {
            asks: Arc::new(Asks {
                finder,
                gh,
                folder: folder.to_owned(),
                is_github: OnceCell::new(),
                list: Mutex::default(),
            }),
            include_body,
            at_once: Semaphore::new(AT_ONCE),
        }
    }

    async fn read(&self, repository: &Repository, number: u32) -> Result<Reference, Problem> {
        let keep = match self.include_body {
            true => KEEP_ONE_WITH_BODY,
            false => KEEP_ONE,
        };
        let Asks { gh, folder, .. } = &*self.asks;
        // Never closed.
        let _one = self.at_once.acquire().await;
        let path = format!("issues/{number}");
        let said = gh.get(folder, repository, &path, keep, ASKING).await?;
        let read: Read = serde_json::from_slice(&said).map_err(|_| Problem::Unreachable)?;
        let kind = match read.pull_request {
            true => "pull_request",
            false => "issue",
        };
        let mut reference = Reference::new("github-reference")
            .with_attribute("kind", kind)
            .with_attribute("number", number.to_string());
        if let Some(url) = text::url(&read.html_url) {
            reference = reference.with_attribute("url", url);
        }
        let body = read.body.as_deref().filter(|_| self.include_body);
        Ok(reference
            .with_attribute("title", text::title(&read.title))
            .with_body(body.and_then(text::body)))
    }
}

impl Drop for References {
    fn drop(&mut self) {
        if let List::Reading(reading) = &*self.asks.list() {
            reading.abort();
        }
    }
}

impl Asks {
    fn list(&self) -> MutexGuard<'_, List> {
        self.list.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The project's repository, if it is one of GitHub's.
    async fn repository(&self) -> Option<&Repository> {
        let repository = self.finder.repository().await?;
        let check = || async {
            let host = &repository.host;
            host == GITHUB || self.gh.knows(&self.folder, host, ASKING).await
        };
        self.is_github
            .get_or_init(check)
            .await
            .then_some(repository)
    }

    /// Read the issues, open ones first and the one that changed last first among each.
    async fn read_list(&self) -> List {
        let Some(repository) = self.repository().await else {
            return List::Nowhere;
        };
        let (open, closed) = tokio::join!(
            self.read_state(repository, "open"),
            self.read_state(repository, "closed")
        );
        let both = open.and_then(|mut rows| {
            rows.extend(closed?);
            Ok(rows)
        });
        match both {
            Ok(rows) => List::Known(Instant::now(), rows),
            Err(problem) => List::Failed(Instant::now(), problem),
        }
    }

    async fn read_state(
        &self,
        repository: &Repository,
        state: &str,
    ) -> Result<Vec<Listed>, Problem> {
        let path = format!("issues?state={state}&sort=updated&direction=desc&per_page=100");
        let said = self
            .gh
            .get(&self.folder, repository, &path, KEEP_ROWS, LISTING)
            .await?;
        serde_json::from_slice(&said).map_err(|_| Problem::Unreachable)
    }
}

#[async_trait]
impl NameSource for References {
    fn id(&self) -> &str {
        crate::ID
    }

    fn sign(&self) -> NameSign {
        NameSign::Hash
    }

    fn holds(&self, name: &str, _quoted: bool) -> bool {
        NameSign::number(&format!("#{name}")).is_some() && !self.asks.finder.has_none()
    }

    async fn complete(&self, typed: &str) -> Completions {
        let nothing = Completions::default().with_absent(true);
        if self.asks.finder.repository().await.is_none() {
            return nothing;
        }
        let mut list = self.asks.list();
        let is_old = match &*list {
            List::Unread => true,
            List::Known(read, _) => read.elapsed() >= FRESH,
            List::Failed(read, _) => read.elapsed() >= FAILED,
            List::Reading(_) | List::Nowhere => false,
        };
        if is_old {
            let asks = Arc::clone(&self.asks);
            // It takes the list only once this has let go of it.
            let reading = tokio::spawn(async move {
                let read = asks.read_list().await;
                *asks.list() = read;
            });
            *list = List::Reading(reading.abort_handle());
        }
        match &*list {
            List::Unread | List::Reading(_) => Completions::default().with_reading(true),
            List::Known(_, rows) => {
                let finish = |listed: &&Listed| listed.number.to_string().starts_with(typed);
                Completions::new(rows.iter().filter(finish).map(Listed::row).collect())
            }
            List::Failed(_, problem) => {
                Completions::default().with_problem(Some(problem.to_string()))
            }
            List::Nowhere => nothing,
        }
    }

    async fn resolve(&self, name: &str) -> Result<Option<Reference>> {
        let Some(number) = NameSign::number(&format!("#{name}")) else {
            return Ok(None);
        };
        let Some(repository) = self.asks.repository().await else {
            return Ok(None);
        };
        let read = self.read(repository, number).await;
        read.map(Some)
            .map_err(|problem| Error::Invalid(problem.to_string()))
    }
}

#[cfg(test)]
mod tests;
