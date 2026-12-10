//! A plugin that exists to be installed by the tests.
//!
//! The reference plugin used to ship as `plugins/hello`, which meant every build
//! carried a plugin no product used. This one is behind the `servo-cli`
//! `fixtures` feature instead: the end-to-end suite installs it so a hosted
//! command can be invoked for real, and no released binary does.
//!
//! It is written the way a third-party plugin would be, against
//! `servo-plugin-api` only, so it exercises the seam an outside plugin uses.

use std::sync::Arc;

use servo_plugin_api::{Manifest, Plugin, PluginConfig, Registry, Result};

/// The fixture plugin, for the composition root that installs it.
///
/// A function rather than a public type: the caller only ever needs the handle,
/// and the point of the crate is that the registry treats it like any other.
#[must_use]
pub fn fixture_plugin() -> Arc<dyn Plugin> {
    Arc::new(Fixture)
}

#[derive(Clone, Copy, Debug, Default)]
struct Fixture;

impl Plugin for Fixture {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            "hello",
            env!("CARGO_PKG_VERSION"),
            "A test-only plugin that proves the registry seam works",
        )
    }

    fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        // The `hello` command and its prompt block land with the slices that host
        // them; a plugin that contributes nothing has to be a shape the host copes
        // with, so this crate proves that too.
        config.expect_no_settings()?;
        let _ = registry;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use servo_plugin_api::API_VERSION;

    #[test]
    fn the_fixture_identifies_itself() {
        let manifest = fixture_plugin().manifest();
        assert_eq!(manifest.id, "hello");
        assert_eq!(manifest.api_version, API_VERSION);
    }

    #[test]
    fn the_fixture_registers_without_settings() {
        let mut registry = Registry::new("hello");
        fixture_plugin()
            .register(&mut registry, &PluginConfig::default())
            .expect("registering the fixture does not fail");
    }
}
