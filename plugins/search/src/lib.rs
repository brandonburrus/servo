//! Web search: pages that match a query, through a service that the owner chose.
//!
//! The model has two commands. `fetch` reads one page, and needs nothing. `search` finds
//! them. The first search of an owner who chose no service offers Exa's free trial, or to set
//! up a service of their own, and then runs. When the limit of the trial is reached, the search
//! waits until they set one up or go on without. A search goes to the chosen service and to no
//! other, and what comes back is data that nobody vouches for.

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    GivenAgent, Manifest, NarrowRule, Plugin, PluginConfig, Registry, Result, SessionCtx,
    SessionEndAnswer, SessionEndHook, SessionEndInput,
};

use crate::command::SearchCommand;
use crate::fetch::{Fetch, Known, Pages, Typed};
use crate::http::Web;
use crate::settings::Settings;

mod arguments;
mod command;
mod fetch;
mod given;
mod http;
mod services;
mod settings;
mod setup;
mod state;
mod text;
mod trial;

pub use given::check;

/// The plugin id, which is also the config entry it is switched off under.
pub const ID: &str = "search";

/// All of it is the owner's to decide: a project could otherwise choose who gets every query.
const NARROW: &[NarrowRule] = &[
    NarrowRule::user_only("strategy"),
    NarrowRule::user_only("exa"),
    NarrowRule::user_only("firecrawl"),
    NarrowRule::user_only("tavily"),
    NarrowRule::user_only("searxng"),
    NarrowRule::user_only("page_service"),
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
            "Searches the web through a service you choose, and reads web pages.",
        );
        manifest.narrow = NARROW.into();
        manifest
    }

    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        if let Some(agent) = config.host().extension::<GivenAgent>() {
            let agent = agent.described();
            return match &agent.web {
                Some(web) => given::add(registry, config, web),
                None => Ok(()),
            };
        }
        let settings = Settings::read(config)?;
        for name in settings.variables() {
            registry.secret_env(name);
        }
        let known = Arc::new(Known::default());
        let search = Arc::new(SearchCommand {
            settings,
            known: Arc::clone(&known),
            secrets: config.host().secrets(),
            web: Web::default(),
            variable: |name| std::env::var(name).ok(),
            given: None,
        });
        registry.command(Arc::clone(&search) as _);
        registry.command(Arc::new(Fetch::new(
            Arc::clone(&known),
            Some(Arc::new(Pages(search))),
        )));
        registry.hook_user_message(Arc::new(Typed(known)));
        registry.hook_session_end(Arc::new(Forgets));
        Ok(())
    }

    #[cfg(feature = "schema")]
    fn config_schema(&self) -> Option<serde_json::Value> {
        Some(servo_agent_plugin_sdk::settings_schema::<Settings>())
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
