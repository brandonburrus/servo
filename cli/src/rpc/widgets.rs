//! The owner's widgets for an app. The `widgets` plugin knows what they are, and asks here for
//! a sandbox to try one in.

use std::sync::Arc;

use servo_agent_core::{ProjectConfigPolicy, RedactionBoundary};
use servo_agent_plugin_sdk::protocol::rpc::{
    ListWidgets, LookAtWidget, OwnWidgets, RemoveWidget, SetWidget, TurnOnWidget, WidgetOffer,
};
use servo_agent_plugin_sdk::{EmptyResult, Error, ErrorCode, RpcError};
use servo_agent_plugin_widgets::Library;

use super::workspaces::{Result, beside};
use super::{App, failure, refusal};
use crate::app;
use crate::manager::for_a_person;
use crate::verbs::Load;

/// `error` in the words of the plugin alone, which are whole sentences.
pub(super) fn refused(error: Error) -> RpcError {
    let mut said = refusal(error.clone());
    error.message().clone_into(&mut said.message);
    if let Some(data) = &mut said.data {
        data.message.clone_from(&said.message);
    }
    said
}

const PLUGIN: &str = servo_agent_plugin_widgets::ID;

impl App {
    /// What hides secrets, unless the owner turned widgets off.
    async fn widgets(self: &Arc<Self>) -> Result<RedactionBoundary> {
        let app = Arc::clone(self);
        beside(move || {
            let sources = app.sources(None, ProjectConfigPolicy::UserOnly)?;
            let loaded = app::load_from(&sources, Load::Listing);
            let (_, _, set) = loaded.map_err(|error| failure(&error))?;
            if !set.enabled().any(|it| it.id == PLUGIN) {
                return Err(RpcError::of(
                    ErrorCode::NotAvailable,
                    "the widgets plugin is turned off",
                    "run servo plugin enable widgets, or set widgets.disabled to false",
                ));
            }
            Ok(set.redaction())
        })
        .await
    }

    /// The widgets, for somebody who may change them.
    async fn widgets_to_change(self: &Arc<Self>) -> Result<(&Library, RedactionBoundary)> {
        for_a_person("no widget is changed").map_err(refused)?;
        Ok((&self.widgets, self.widgets().await?))
    }
}

pub(super) async fn list(app: Arc<App>, _: ListWidgets) -> Result<OwnWidgets> {
    let hide = app.widgets().await?;
    let mut listed = app.widgets.list().await.map_err(refused)?;
    for widget in &mut listed.widgets {
        widget.about = hide.redact_text(&widget.about);
        widget.problem = widget.problem.take().map(|text| hide.redact_text(&text));
        for text in widget.facts.iter_mut().flat_map(|line| line.texts_mut()) {
            *text = hide.redact_text(text);
        }
    }
    Ok(listed)
}

pub(super) async fn look(app: Arc<App>, asked: LookAtWidget) -> Result<WidgetOffer> {
    let (widgets, hide) = app.widgets_to_change().await?;
    let mut offer = widgets.look(&asked.name).await.map_err(refused)?;
    for text in offer.texts_mut() {
        *text = hide.redact_text(text);
    }
    Ok(offer)
}

pub(super) async fn turn_on(app: Arc<App>, asked: TurnOnWidget) -> Result<EmptyResult> {
    let (widgets, _) = app.widgets_to_change().await?;
    widgets.turn_on(asked).await.map_err(refused)?;
    Ok(EmptyResult::default())
}

pub(super) async fn set(app: Arc<App>, asked: SetWidget) -> Result<EmptyResult> {
    let (widgets, _) = app.widgets_to_change().await?;
    widgets.set(asked).await.map_err(refused)?;
    Ok(EmptyResult::default())
}

pub(super) async fn remove(app: Arc<App>, asked: RemoveWidget) -> Result<EmptyResult> {
    let (widgets, _) = app.widgets_to_change().await?;
    widgets.remove(asked.name).await.map_err(refused)?;
    Ok(EmptyResult::default())
}
