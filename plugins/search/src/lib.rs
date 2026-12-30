//! Web search: pages that match a query, through a service that the owner chose.
//!
//! The model has one command, `search`. The first search of an owner who chose no service
//! offers Exa's free trial, or to set up a service of their own, and then runs. When the limit
//! of the trial is reached, the search waits until they set one up or go on without. A search
//! goes to the chosen service and to no other, and what comes back is data that nobody vouches
//! for.

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::{
    Manifest, NarrowRule, Plugin, PluginConfig, Registry, Result, SessionCtx, SessionEndAnswer,
    SessionEndHook, SessionEndInput,
};

use crate::command::SearchCommand;
use crate::http::Web;
use crate::settings::Settings;

mod arguments;
mod command;
mod http;
mod services;
mod settings;
mod setup;
mod state;
mod text;
mod trial;

/// The plugin id, which is also the config entry it is switched off under.
pub const ID: &str = "search";

/// All of it is the owner's to decide: a project could otherwise choose who gets every query.
const NARROW: &[NarrowRule] = &[
    NarrowRule::user_only("strategy"),
    NarrowRule::user_only("exa"),
    NarrowRule::user_only("firecrawl"),
    NarrowRule::user_only("tavily"),
    NarrowRule::user_only("searxng"),
];

/// The plugin handle for the composition root.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    Arc::new(Search)
}

#[derive(Debug)]
struct Search;

#[async_trait]
impl Plugin for Search {
    fn manifest(&self) -> Manifest {
        let mut manifest = Manifest::new(
            ID,
            env!("CARGO_PKG_VERSION"),
            "Searches the web through a service you choose.",
        );
        manifest.narrow = NARROW.into();
        manifest
    }

    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        let settings = Settings::read(config)?;
        for name in settings.variables() {
            registry.secret_env(name);
        }
        registry.command(Arc::new(SearchCommand {
            settings,
            secrets: config.host().secrets(),
            web: Web::default(),
            variable: |name| std::env::var(name).ok(),
        }));
        registry.hook_session_end(Arc::new(Forgets));
        Ok(())
    }

    #[cfg(feature = "schema")]
    fn config_schema(&self) -> Option<serde_json::Value> {
        Some(servo_agent_sdk::settings_schema::<Settings>())
    }
}

/// Drops what is held for a session when it ends.
struct Forgets;

#[async_trait]
impl SessionEndHook for Forgets {
    async fn call(&self, _: SessionEndInput, ctx: &SessionCtx) -> Result<SessionEndAnswer> {
        state::forget(ctx.session_id());
        Ok(SessionEndAnswer::Continue)
    }
}

#[cfg(test)]
mod tests;
