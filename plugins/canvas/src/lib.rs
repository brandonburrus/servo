//! Canvas: what an agent shows and uses in an app.
//!
//! It has the `browser` command, which passes each line to the browser of the Servo app that
//! has the session open. The app reads the line and does what it says, and the session asks
//! its owner about each site. The command comes and goes with the app.
//!
//! It also has the `canvas` command, which shows pages that the model writes, and those that
//! other plugins offer, beside the conversation.

mod browser;
mod bundle;
mod command;
mod folder;
mod gate;
mod hub;
mod pages;
mod sites;
mod store;
mod styles;

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    BrowserLink, CanvasLink, Manifest, Plugin, PluginConfig, Registry, Result, SessionCanvases,
};

use browser::BrowserCommand;
use command::CanvasCommand;
use hub::{Gates, Hub};
use sites::Sites;

pub use folder::page_in;

/// The id of the plugin.
pub const ID: &str = "canvas";

/// The plugin.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    Arc::new(Canvas::default())
}

#[derive(Default)]
struct Canvas {
    /// They stay when a reload registers all of this again, as the pages do that go through them.
    gates: Arc<Gates>,
}

#[async_trait]
impl Plugin for Canvas {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            ID,
            env!("CARGO_PKG_VERSION"),
            "Lets the model show pages and use the browser in the Servo app.",
        )
        .with_narrow(sites::NARROW)
    }

    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        let sites = Sites::of(config)?;
        if let Some(link) = config.host().extension::<BrowserLink>() {
            registry.command(Arc::new(BrowserCommand(link.clone())));
        }
        if let Some(link) = config.host().extension::<CanvasLink>() {
            let hub = Arc::new(Hub::new(link.clone(), Arc::clone(&self.gates), sites));
            registry.service::<dyn SessionCanvases>(hub.clone());
            registry.command(Arc::new(CanvasCommand(hub)));
        }
        Ok(())
    }

    fn config_schema(&self) -> Option<serde_json::Value> {
        Some(sites::schema())
    }
}

#[cfg(test)]
mod tests;
