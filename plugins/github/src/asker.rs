//! Whom to ask: GitHub itself with the owner's sign-in, or `gh` with its own login.

use std::path::Path;
use std::time::Duration;

use serde_json::json;

use crate::account::Account;
use crate::api::Asked;
use crate::gh::{Gh, Problem};
use crate::repository::{GITHUB, Repository};
use crate::writer::GhWriter;

/// Asks what only reads, in the owner's name.
#[derive(Clone, Debug)]
pub(crate) struct Asker {
    gh: Gh,
    account: Option<Account>,
}

impl Asker {
    pub(crate) fn new(gh: Gh, account: Option<Account>) -> Self {
        Self { gh, account }
    }

    /// What `path` under `repository` holds.
    pub(crate) async fn get(
        &self,
        folder: &Path,
        repository: &Repository,
        path: &str,
        limit: Duration,
    ) -> Result<Vec<u8>, Problem> {
        let Repository { owner, name, .. } = repository;
        let whole = format!("repos/{owner}/{name}/{path}");
        match self.signed_in(repository, Asked::Get(&whole), limit).await {
            Some(answer) => answer,
            None => {
                let said = self.gh.get(folder, repository, path, limit).await;
                self.can_sign_in(repository, said)
            }
        }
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
        let Repository { owner, name, .. } = repository;
        let mut variables = json!({ "owner": owner, "name": name });
        if let Some(number) = number {
            variables["number"] = json!(number);
        }
        let asked = Asked::Query(query, &variables);
        match self.signed_in(repository, asked, limit).await {
            Some(answer) => answer,
            None => {
                let gh = &self.gh;
                let said = gh.query(folder, repository, query, number, limit).await;
                self.can_sign_in(repository, said)
            }
        }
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
        if let Some(account) = self.account_for(repository) {
            match account.token(None).await {
                Ok(Some(token)) => {
                    let api = account.api();
                    return api.job_log(&token, repository, job, most, limit).await;
                }
                Ok(None) => {}
                Err(problem) => return Err(problem),
            }
        }
        self.gh.job_log(folder, repository, job, most, limit).await
    }

    /// The picture of somebody on github.com. It needs no login, whoever has the one for the rest.
    pub(crate) async fn face(
        &self,
        repository: &Repository,
        address: &str,
        most: usize,
        limit: Duration,
    ) -> Result<Vec<u8>, Problem> {
        let account = self.account_for(repository).ok_or(Problem::NoSuch)?;
        account.api().face(address, most, limit).await
    }

    /// What changes `repository` with the login of `gh`.
    ///
    /// # Errors
    ///
    /// There is no `gh` that can be used.
    pub(crate) fn gh_writer(
        &self,
        folder: &Path,
        repository: &Repository,
    ) -> Result<GhWriter, Problem> {
        self.gh.is_there(folder)?;
        Ok(GhWriter {
            gh: self.gh.clone(),
            folder: folder.to_owned(),
            repository: repository.clone(),
        })
    }

    /// `said` by `gh`, with what the owner can do when it has no login: Servo has its own.
    fn can_sign_in(
        &self,
        repository: &Repository,
        said: Result<Vec<u8>, Problem>,
    ) -> Result<Vec<u8>, Problem> {
        said.map_err(|problem| match problem {
            Problem::NotInstalled if self.account_for(repository).is_some() => {
                Problem::NotSignedIn(GITHUB.to_owned())
            }
            problem => problem,
        })
    }

    /// Whether there is a login for `host`, which makes it one of GitHub's.
    pub(crate) async fn knows(&self, folder: &Path, host: &str, limit: Duration) -> bool {
        host == GITHUB || self.gh.knows(folder, host, limit).await
    }

    /// Servo's sign-in is for github.com only.
    pub(crate) fn account_for(&self, repository: &Repository) -> Option<&Account> {
        let account = self.account.as_ref();
        account.filter(|_| repository.is_on_github())
    }

    /// The answer that the owner's sign-in gets, or `None` when there is none.
    async fn signed_in(
        &self,
        repository: &Repository,
        asked: Asked<'_>,
        limit: Duration,
    ) -> Option<Result<Vec<u8>, Problem>> {
        let account = self.account_for(repository)?;
        let api = account.api();
        let token = match account.token(None).await {
            Ok(token) => token?,
            Err(problem) => return Some(Err(problem)),
        };
        match api.ask(&token, asked, limit).await {
            // It ended before its time, so it is renewed, or the sign-in is over.
            Err(Problem::NotSignedIn(_)) => match account.token(Some(&token)).await {
                Ok(token) => Some(api.ask(&token?, asked, limit).await),
                Err(problem) => Some(Err(problem)),
            },
            answer => Some(answer),
        }
    }
}

#[cfg(test)]
mod tests;
