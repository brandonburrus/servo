//! Setting providers up for an app, and the models that a new session could ask.

use std::path::PathBuf;
use std::sync::Arc;

use servo_agent_sdk::protocol::rpc::{
    AddProvider, CheckProvider, DefaultModelSet, ListChoices, ListModels, ListProviders,
    ListReviewers, ProviderList, ProviderTested, RemoveProvider, SetDefaultModel, SetProviderKey,
    TestProvider,
};
use servo_agent_sdk::{
    Error, ModelOffers, ProviderAdded, ProviderAdmin as _, ProviderChecked, ProviderChoices,
    ProviderRemoved, ReviewerChoices, RpcError,
};

use super::{App, failure, refusal};
use crate::args::Fail;
use crate::providers::admin::Admin;

type Result<T> = std::result::Result<T, RpcError>;

/// The refusal of an [`Admin`], which writes a failure and its hint as one line.
fn told(error: Error) -> RpcError {
    match &error {
        Error::Other(line) => match Fail::read(line, "") {
            fail if fail.hint().is_empty() => refusal(error),
            fail => failure(&fail),
        },
        _ => refusal(error),
    }
}

impl App {
    /// Sets providers up in the owner's config, whatever a project says.
    fn admin(&self) -> Admin {
        Admin::of_the_owner(&self.projects)
    }

    /// Reads the config as a session in `folder` does, or only the owner's.
    fn admin_in(&self, folder: Option<PathBuf>) -> Result<Admin> {
        match folder {
            None => Ok(self.admin()),
            Some(folder) if folder.is_absolute() => {
                Ok(Admin::in_folder(Some(folder), &self.projects))
            }
            Some(folder) => {
                let problem = format!("{} is not a whole path", folder.display());
                Err(refusal(Error::Invalid(problem)))
            }
        }
    }
}

pub(super) async fn list(app: Arc<App>, asked: ListProviders) -> Result<ProviderList> {
    let admin = app.admin_in(asked.cwd)?;
    let (providers, needs) = tokio::join!(admin.providers(), admin.needs_setup());
    Ok(ProviderList::new(
        providers.map_err(told)?,
        needs.map_err(told)?,
    ))
}

pub(super) async fn choices(app: Arc<App>, _: ListChoices) -> Result<ProviderChoices> {
    app.admin().choices().await.map_err(told)
}

pub(super) async fn check(app: Arc<App>, asked: CheckProvider) -> Result<ProviderChecked> {
    let admin = app.admin();
    admin.check(&asked.setup).await.map_err(told)
}

pub(super) async fn add(app: Arc<App>, asked: AddProvider) -> Result<ProviderAdded> {
    let admin = app.admin();
    admin.add(&asked.setup).await.map_err(told)
}

pub(super) async fn set_key(app: Arc<App>, asked: SetProviderKey) -> Result<ProviderChecked> {
    let admin = app.admin();
    admin.set_key(asked.name, asked.key).await.map_err(told)
}

pub(super) async fn reviewers(app: Arc<App>, asked: ListReviewers) -> Result<ReviewerChoices> {
    let admin = app.admin();
    let choices = match &asked.setup {
        Some(setup) => admin.first_reviewers(setup).await,
        None => admin.reviewers_beside_default().await,
    };
    choices.map_err(told)
}

pub(super) async fn remove(app: Arc<App>, asked: RemoveProvider) -> Result<ProviderRemoved> {
    let admin = app.admin();
    admin.remove(&asked.name).await.map_err(told)
}

pub(super) async fn test(app: Arc<App>, asked: TestProvider) -> Result<ProviderTested> {
    let said = app.admin().test(&asked.name).await;
    said.map(ProviderTested::new).map_err(told)
}

pub(super) async fn models(app: Arc<App>, asked: ListModels) -> Result<ModelOffers> {
    let admin = app.admin_in(asked.cwd)?;
    admin.models(asked.refresh).await.map_err(told)
}

pub(super) async fn set_default(app: Arc<App>, asked: SetDefaultModel) -> Result<DefaultModelSet> {
    let saved = app.admin().set_default(asked.model, asked.effort).await;
    saved.map(DefaultModelSet::new).map_err(told)
}
