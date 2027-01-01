//! The owner's automations for an app. The `automations` plugin knows what they are, and the
//! service that starts them has the same ones.

use std::sync::Arc;

use jiff::{Timestamp, ZonedDateTime};
use servo_agent_core::{ProjectConfigPolicy, RedactionBoundary, SessionStore, plugin_config};
use servo_agent_plugin_automations::{self as automations, Automations};
use servo_agent_plugin_sdk::protocol::rpc::{
    AutomationCreated, AutomationDetail, AutomationNews, AutomationOf, AutomationOffer,
    AutomationStart, AutomationTrial, AutomationTurnedOn, CreateAutomation, ListAutomations,
    LookAtAutomation, NewAutomationStart, OwnAutomations, ReadAutomation, ReadAutomationNews,
    ReadAutomationOf, RemoveAutomation, RunAutomation, TestAutomation, TurnOffAutomation,
    TurnOnAutomation,
};
use servo_agent_plugin_sdk::{EmptyResult, Error, ErrorCode, RpcError};

use super::pulling;
use super::widgets::refused as in_its_words;
use super::workspaces::{Result, beside};
use super::{App, failure};
use crate::app;
use crate::automation::host::Runs;
use crate::manager::for_a_person;
use crate::verbs::Load;

/// `why` something was not done, in the words of the plugin.
fn refused(why: String) -> RpcError {
    in_its_words(Error::Invalid(why))
}

impl App {
    /// The automations, with what hides secrets, unless the owner turned them off.
    async fn automations(self: &Arc<Self>) -> Result<(Automations, RedactionBoundary)> {
        let app = Arc::clone(self);
        beside(move || {
            let sources = app.sources(None, ProjectConfigPolicy::UserOnly)?;
            let loaded = app::load_from(&sources, Load::Listing);
            let (sources, setup, set) = loaded.map_err(|error| failure(&error))?;
            if !set
                .enabled()
                .any(|plugin| plugin.id == automations::PLUGIN_ID)
            {
                return Err(RpcError::of(
                    ErrorCode::NotAvailable,
                    "the automations plugin is turned off",
                    "run servo plugin enable automations, or set automations.disabled to false",
                ));
            }
            let host = app::host_context(&sources);
            let config = plugin_config(&setup.plugins, automations::PLUGIN_ID, &host);
            let all = automations::automations(&config, Arc::new(Runs)).map_err(in_its_words)?;
            Ok((all, set.redaction()))
        })
        .await
    }

    /// The same for somebody who may change them.
    async fn automations_to_change(self: &Arc<Self>) -> Result<(Automations, RedactionBoundary)> {
        for_a_person("no automation is changed").map_err(in_its_words)?;
        self.automations().await
    }
}

/// Take the secrets out of `texts`.
fn hide<'a>(hide: &RedactionBoundary, texts: impl Iterator<Item = &'a mut String>) {
    for text in texts {
        *text = hide.redact_text(text);
    }
}

pub(super) async fn list(app: Arc<App>, _: ListAutomations) -> Result<OwnAutomations> {
    let (all, redact) = app.automations().await?;
    let mut listed = all.own(&ZonedDateTime::now()).await.map_err(refused)?;
    hide(&redact, listed.texts_mut());
    Ok(listed)
}

pub(super) async fn news(app: Arc<App>, _: ReadAutomationNews) -> Result<AutomationNews> {
    let (all, _) = app.automations_to_change().await?;
    beside(move || all.ran_since(Timestamp::now()).map_err(refused)).await
}

pub(super) async fn read(app: Arc<App>, asked: ReadAutomation) -> Result<AutomationDetail> {
    let (all, redact) = app.automations().await?;
    let detail = all.detail(&asked.name, &ZonedDateTime::now()).await;
    let mut detail = detail.map_err(refused)?;
    hide(&redact, detail.texts_mut());
    Ok(detail)
}

pub(super) async fn of(app: Arc<App>, asked: ReadAutomationOf) -> Result<AutomationOf> {
    let (home, session) = (app.home.clone(), asked.session.clone());
    let run = beside(move || Ok(SessionStore::new(&home).automation_of(&session))).await?;
    let Some(run) = run else {
        return Ok(AutomationOf::new(None, None));
    };
    // One that was deleted since, or is off with the plugin, still started it.
    let Ok((all, redact)) = app.automations().await else {
        return Ok(AutomationOf::new(Some(run), None));
    };
    let item = all.item_of(&run.name, &asked.session);
    let mut of = AutomationOf::new(Some(run), item);
    hide(&redact, of.texts_mut());
    Ok(of)
}

pub(super) async fn look(app: Arc<App>, asked: LookAtAutomation) -> Result<AutomationOffer> {
    let (all, redact) = app.automations_to_change().await?;
    let offer = all.offer(&asked.name, &ZonedDateTime::now()).await;
    let mut offer = offer.map_err(refused)?;
    hide(&redact, offer.texts_mut());
    Ok(offer)
}

pub(super) async fn turn_on(app: Arc<App>, asked: TurnOnAutomation) -> Result<AutomationTurnedOn> {
    let (all, _) = app.automations_to_change().await?;
    let digest = asked.digest.as_deref();
    let now = ZonedDateTime::now();
    let on = all.turn_on_seen(&asked.name, digest, &now);
    on.await.map_err(refused)
}

pub(super) async fn turn_off(app: Arc<App>, asked: TurnOffAutomation) -> Result<EmptyResult> {
    let (all, _) = app.automations_to_change().await?;
    all.turn_off(&asked.name).await.map_err(refused)?;
    Ok(EmptyResult::new())
}

pub(super) async fn run(app: Arc<App>, asked: RunAutomation) -> Result<AutomationStart> {
    let (all, _) = app.automations_to_change().await?;
    let now = ZonedDateTime::now();
    let started = all.start_now(&asked.name, asked.past_limits, &now);
    started.await.map_err(refused)
}

pub(super) async fn test(app: Arc<App>, asked: TestAutomation) -> Result<AutomationTrial> {
    let (all, redact) = app.automations_to_change().await?;
    let digest = asked.digest.as_deref();
    let now = ZonedDateTime::now();
    let trial = all.try_seen(&asked.name, digest, &now);
    let mut trial = trial.await.map_err(refused)?;
    hide(&redact, trial.texts_mut());
    Ok(trial)
}

pub(super) async fn remove(app: Arc<App>, asked: RemoveAutomation) -> Result<EmptyResult> {
    let (all, _) = app.automations_to_change().await?;
    all.remove(&asked.name).await.map_err(refused)?;
    Ok(EmptyResult::new())
}

pub(super) async fn create(app: Arc<App>, asked: CreateAutomation) -> Result<AutomationCreated> {
    let (all, _) = app.automations_to_change().await?;
    let repository = match &asked.start {
        NewAutomationStart::Github { .. } => Some(pulling::on_github(&app, &asked.cwd).await?),
        _ => None,
    };
    let now = ZonedDateTime::now();
    let created = all.create_from(&asked, repository.as_ref(), &now);
    created.await.map_err(refused)
}
