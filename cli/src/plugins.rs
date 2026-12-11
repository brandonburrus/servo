//! The plugins this build installs, in the order they register.
//!
//! This list is the composition root: `servo-core` knows how to load plugins but
//! not which ones a surface links, and the desktop surface will never link
//! `servo-tui`. Adding a plugin is a line here, gated by a feature if it is not
//! part of the default build.
//!
//! The order is the load order, so contributions that do not care about
//! `Manifest::priority` still arrive in one predictable order.

use std::sync::Arc;

use servo_core::CorePlugin;
use servo_plugin_api::{Manifest, Plugin, PluginConfig, Registry, Result};

/// The ids this build cannot start a session without.
///
/// Configuring `plugin.<id>.disabled` for one of these is an error rather than a
/// silent no-op: a person who set it meant to turn something off, and the build
/// cannot do that.
pub(crate) const REQUIRED: &[&str] = &["core", "headless"];

/// The plugins this build installs, in load order.
pub(crate) fn builtins() -> Vec<Arc<dyn Plugin>> {
    let mut plugins: Vec<Arc<dyn Plugin>> = vec![Arc::new(CorePlugin), Arc::new(Headless)];
    plugins.extend(fixtures());
    plugins
}

/// The test-only plugin, when this build has the `fixtures` feature.
///
/// A function per feature rather than an attribute on a statement, so the list
/// above reads the same way whichever way the build was configured.
#[cfg(feature = "fixtures")]
fn fixtures() -> Vec<Arc<dyn Plugin>> {
    vec![servo_fixture_plugin::fixture_plugin()]
}

#[cfg(not(feature = "fixtures"))]
fn fixtures() -> Vec<Arc<dyn Plugin>> {
    Vec::new()
}

/// The non-interactive surface: `servo run` prints the event stream and exits.
///
/// A plugin for the same reason the TUI is one. What it registers is a frontend,
/// and frontends are registered when the surface selection lands, so for now it
/// is here to be the second entry in the static list — which is what makes the
/// list a list rather than a constant.
#[derive(Clone, Copy, Debug, Default)]
struct Headless;

impl Plugin for Headless {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            "headless",
            env!("CARGO_PKG_VERSION"),
            "The non-interactive surface: runs a session and prints the stream",
        )
    }

    fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        config.expect_no_settings()?;
        let _ = registry;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids() -> Vec<&'static str> {
        builtins()
            .iter()
            .map(|plugin| plugin.manifest().id)
            .collect()
    }

    #[test]
    fn every_builtin_has_a_usable_unique_id() {
        let ids = ids();
        for id in &ids {
            assert!(Manifest::is_valid_id(id), "`{id}` is not a usable id");
        }
        let mut sorted = ids.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), ids.len(), "ids are unique: {ids:?}");
    }

    #[test]
    fn the_required_ids_are_what_the_build_installs() {
        for id in REQUIRED {
            assert!(ids().contains(id), "`{id}` is required but not installed");
        }
    }

    #[test]
    fn the_static_list_leads_with_core() {
        assert_eq!(ids().first(), Some(&"core"), "core sets the prompt base");
    }
}
