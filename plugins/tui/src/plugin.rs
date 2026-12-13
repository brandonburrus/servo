//! Registering the surface.

use std::sync::Arc;

use servo_plugin_api::{Manifest, Plugin, PluginConfig, Registry, Result};

use crate::frontend::Interactive;

/// The terminal frontend as a plugin.
#[derive(Debug)]
pub(crate) struct Tui;

impl Plugin for Tui {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            "tui",
            env!("CARGO_PKG_VERSION"),
            "The terminal surface: an interactive session with a transcript, tool output, and streaming replies",
        )
    }

    fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        config.expect_no_settings()?;
        registry.frontend(Arc::new(Interactive));
        Ok(())
    }
}

/// The plugin, ready to be linked into a build.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    Arc::new(Tui)
}
