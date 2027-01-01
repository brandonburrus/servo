//! Changing the project's repository with the owner's sign-in, or with their `gh`.
//!
//! The sign-in reaches only the repositories that the owner chose for Servo's app, and there
//! only what the owner may do themselves. So GitHub is asked first whether it reaches this
//! one, and whoever wants to change something goes another way when it does not.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use serde_json::{Value, json};
use servo_agent_plugin_sdk::{
    GitHubMethod, GitHubProblem, GitHubRefusal, GitHubWriter, SecretValue,
};
use tokio::sync::Mutex;

use crate::account::Account;
use crate::api::{Asked, Change};
use crate::gh::Gh;
use crate::reader::stays_inside;
use crate::repository::{GITHUB, Repository};

/// How long one request may take.
const ASKING: Duration = Duration::from_secs(30);

/// How long it is taken for granted how far the sign-in reaches. The owner can be choosing
/// the repository right now.
const GOOD_FOR: Duration = Duration::from_secs(60);

/// How many are listed on a page, and how many pages are read.
const PAGE: usize = 100;
const PAGES: usize = 20;

/// How far the sign-in reached when GitHub was last asked.
#[derive(Debug, Default)]
pub(crate) struct Reach(Mutex<Option<(Instant, bool)>>);

impl Reach {
    /// What changes `repository`, if the sign-in of `account` can.
    pub(crate) async fn writer(
        &self,
        account: &Account,
        repository: &Repository,
    ) -> Result<Option<Writer>, GitHubProblem> {
        let writer = Writer {
            account: account.clone(),
            repository: repository.clone(),
        };
        // A sign-out counts at once. One that can't be renewed now is still there.
        if matches!(account.token(None).await, Ok(None)) {
            return Ok(None);
        }
        let mut known = self.0.lock().await;
        let reaches = match *known {
            Some((asked, reaches)) if asked.elapsed() < GOOD_FOR => reaches,
            before => match (writer.reaches().await, before) {
                (Ok(reaches), _) => {
                    *known = Some((Instant::now(), reaches));
                    reaches
                }
                // What is asked for next says that GitHub is away.
                (Err(_), Some((_, reaches))) => reaches,
                (Err(problem), None) => return Err(problem),
            },
        };
        Ok(reaches.then_some(writer))
    }

    /// Whether the sign-in reaches `repository` now, for an owner who may just have chosen it.
    pub(crate) async fn look(
        &self,
        account: &Account,
        repository: &Repository,
    ) -> Result<bool, GitHubProblem> {
        let writer = Writer {
            account: account.clone(),
            repository: repository.clone(),
        };
        let reaches = writer.reaches().await?;
        *self.0.lock().await = Some((Instant::now(), reaches));
        Ok(reaches)
    }
}

/// The owner's sign-in, for one repository on github.com.
#[derive(Clone, Debug)]
pub(crate) struct Writer {
    account: Account,
    repository: Repository,
}

impl Writer {
    /// Whether the owner chose the repository for Servo's app, which may write there, and may
    /// push to it themselves.
    async fn reaches(&self) -> Result<bool, GitHubProblem> {
        let Repository { owner, name, .. } = &self.repository;
        let full = format!("{owner}/{name}");
        let installed = self
            .find("user/installations", "installations", |one| {
                let login = one.pointer("/account/login").and_then(Value::as_str);
                login.is_some_and(|login| login.eq_ignore_ascii_case(owner))
            })
            .await?;
        let Some(installed) = installed else {
            return Ok(false);
        };
        let writes = |what: &str| installed["permissions"][what] == "write";
        let is_on = installed.get("suspended_at").is_none_or(Value::is_null);
        let Some(id) = installed["id"].as_u64() else {
            return Err(GitHubProblem::Unreadable);
        };
        if !is_on || !writes("contents") || !writes("pull_requests") {
            return Ok(false);
        }
        let path = format!("user/installations/{id}/repositories");
        let chosen = self
            .find(&path, "repositories", |one| {
                let named = one["full_name"].as_str();
                named.is_some_and(|named| named.eq_ignore_ascii_case(&full))
            })
            .await?;
        Ok(chosen.is_some_and(|one| one["permissions"]["push"] == true))
    }

    /// The first of the `all` that `path` lists that `is_it`.
    async fn find(
        &self,
        path: &str,
        all: &str,
        is_it: impl Fn(&Value) -> bool,
    ) -> Result<Option<Value>, GitHubProblem> {
        for page in 1..=PAGES {
            let path = format!("{path}?per_page={PAGE}&page={page}");
            let mut said = self.ask(&path).await?;
            let Value::Array(listed) = said[all].take() else {
                return Err(GitHubProblem::Unreadable);
            };
            let is_last = listed.len() < PAGE;
            let found = listed.into_iter().find(&is_it);
            if found.is_some() || is_last {
                return Ok(found);
            }
        }
        Ok(None)
    }

    async fn ask(&self, path: &str) -> Result<Value, GitHubProblem> {
        let mut token = self.token(None).await?;
        let api = self.account.api();
        let mut said = api.ask(&token, Asked::Get(path), ASKING).await;
        if matches!(said, Err(GitHubProblem::NotSignedIn(_))) {
            token = self.token(Some(&token)).await?;
            said = api.ask(&token, Asked::Get(path), ASKING).await;
        }
        serde_json::from_slice(&said?).map_err(|_| GitHubProblem::Unreadable)
    }

    async fn token(&self, refused: Option<&str>) -> Result<String, GitHubProblem> {
        let token = self.account.token(refused).await?;
        token.ok_or_else(|| GitHubProblem::NotSignedIn(GITHUB.to_owned()))
    }

    async fn change(&self, change: Change<'_>) -> Result<Value, GitHubRefusal> {
        let failed = |problem| GitHubRefusal::new(problem, None, None);
        let token = self.token(None).await.map_err(failed)?;
        let api = self.account.api();
        match api.change(&token, change, ASKING).await {
            // Nothing was done with it, so it can be asked for again with a new one.
            Err(refusal) if refusal.status == Some(401) => {
                let token = self.token(Some(&token)).await.map_err(failed)?;
                api.change(&token, change, ASKING).await
            }
            answer => answer,
        }
    }
}

#[async_trait]
impl GitHubWriter for Writer {
    async fn send(
        &self,
        method: GitHubMethod,
        path: &str,
        body: Value,
    ) -> Result<Value, GitHubRefusal> {
        if !stays_inside(path) {
            return Err(GitHubRefusal::new(GitHubProblem::NoSuch, None, None));
        }
        let Repository { owner, name, .. } = &self.repository;
        let path = format!("repos/{owner}/{name}/{path}");
        self.change(Change::Send(method, &path, &body)).await
    }

    async fn mutate(&self, mutation: &str, variables: Value) -> Result<Value, GitHubRefusal> {
        if !mutation.starts_with("mutation") {
            return Err(GitHubRefusal::new(GitHubProblem::NoSuch, None, None));
        }
        self.change(Change::Mutate(mutation, &variables)).await
    }

    async fn password(&self) -> Result<SecretValue, GitHubProblem> {
        self.token(None).await.map(SecretValue::new)
    }
}

/// The login of `gh`, for one repository.
#[derive(Clone, Debug)]
pub(crate) struct GhWriter {
    pub(crate) gh: Gh,
    pub(crate) folder: PathBuf,
    pub(crate) repository: Repository,
}

#[async_trait]
impl GitHubWriter for GhWriter {
    async fn send(
        &self,
        method: GitHubMethod,
        path: &str,
        body: Value,
    ) -> Result<Value, GitHubRefusal> {
        if !stays_inside(path) {
            return Err(GitHubRefusal::new(GitHubProblem::NoSuch, None, None));
        }
        let Repository { host, owner, name } = &self.repository;
        let path = format!("repos/{owner}/{name}/{path}");
        let method = match method {
            GitHubMethod::Post => "POST",
            GitHubMethod::Put => "PUT",
            GitHubMethod::Patch => "PATCH",
            GitHubMethod::Delete => "DELETE",
            _ => "GET",
        };
        let args = ["--method", method, &path];
        self.gh
            .change(&self.folder, host, &args, &body, ASKING)
            .await
    }

    async fn mutate(&self, mutation: &str, variables: Value) -> Result<Value, GitHubRefusal> {
        if !mutation.starts_with("mutation") {
            return Err(GitHubRefusal::new(GitHubProblem::NoSuch, None, None));
        }
        let body = json!({ "query": mutation, "variables": variables });
        let host = &self.repository.host;
        let args = ["graphql"];
        self.gh
            .change(&self.folder, host, &args, &body, ASKING)
            .await
    }

    async fn password(&self) -> Result<SecretValue, GitHubProblem> {
        // Git asks `gh` by itself.
        Err(GitHubProblem::NoSuch)
    }
}

#[cfg(test)]
mod tests;
