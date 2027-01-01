//! What a person at a client types, completed where the workspace and the plugins are.

use std::panic::AssertUnwindSafe;
use std::sync::Arc;

use async_trait::async_trait;
use futures::FutureExt as _;
use servo_agent_plugin_sdk::protocol::connection::Complete;
use servo_agent_plugin_sdk::{
    CommandDoc, Completions, ConfigAdmin, Error, FrontendServices, PickItem, PluginAdmin, Result,
    SessionControl, Sessions, StorageAdmin, SwitchTo, Switched, UpdateAdmin, WorktreeAdmin,
};

use super::server::Shared;
use crate::names::index::bounded;

pub(super) async fn complete(shared: Arc<Shared>, asked: Complete) -> Result<Completions> {
    match asked {
        Complete::File { typed } => shared.session.complete(&typed).await,
        Complete::Reference { typed } => shared.session.complete_reference(&typed).await,
        Complete::Session { typed, all } => shared.session.complete_session(&typed, all).await,
        Complete::Arguments { command, typed } => {
            let Some(command) = shared.surfaces.command(&command) else {
                return Err(Error::Invalid(format!("there is no /{command}")));
            };
            let session = Arc::clone(&shared.session);
            let services = Reading(shared);
            let answering = command.completions(&typed, &services, session);
            // A plugin's panic costs its list and not the connection.
            let rows = AssertUnwindSafe(answering).catch_unwind().await;
            Ok(Completions::new(bounded(rows.unwrap_or_default())))
        }
        _ => Err(Error::Invalid("that completes nothing".to_owned())),
    }
}

/// What a command that completes its arguments is given: the host's data, and none of the
/// client's screen.
struct Reading(Arc<Shared>);

#[async_trait]
impl FrontendServices for Reading {
    fn print(&self, _: &str) {}

    async fn ask(&self, _: &str) -> Result<String> {
        Ok(String::new())
    }

    async fn pick(&self, _: &str, _: Vec<PickItem>) -> Result<Option<usize>> {
        Ok(None)
    }

    fn sessions(&self) -> Arc<dyn Sessions> {
        self.0.frontend.sessions()
    }

    fn control(&self) -> Option<Arc<dyn SessionControl>> {
        self.0.frontend.control()
    }

    fn config(&self) -> Option<Arc<dyn ConfigAdmin>> {
        self.0.frontend.config()
    }

    fn plugins(&self) -> Option<Arc<dyn PluginAdmin>> {
        self.0.frontend.plugins()
    }

    fn worktrees(&self) -> Option<Arc<dyn WorktreeAdmin>> {
        self.0.frontend.worktrees()
    }

    fn storage(&self) -> Option<Arc<dyn StorageAdmin>> {
        self.0.frontend.storage()
    }

    fn updates(&self) -> Option<Arc<dyn UpdateAdmin>> {
        self.0.frontend.updates()
    }

    async fn switch_to(&self, _: SwitchTo) -> Result<Switched> {
        Err(Error::Invalid(
            "completing a command's arguments opens no session".to_owned(),
        ))
    }

    fn slash_docs(&self) -> Vec<CommandDoc> {
        self.0.surfaces.docs()
    }

    fn quit(&self) {}
}
