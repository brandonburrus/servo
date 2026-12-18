//! What a surface and the host share when listing or toggling plugins.
//!
//! These are host-side administration data, not wire types: a frontend asks its
//! manager to list or toggle plugins, and the manager validates against the
//! running session before it writes config.

/// One hook contribution: its point and chain priority.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HookListing {
    /// The hook point name, e.g. `session.start`.
    pub point: String,
    /// Order within the point, lower first.
    pub priority: i32,
}

/// One prompt-block contribution: its id and order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginPromptListing {
    /// The block id inside its plugin.
    pub id: String,
    /// Render order, lower first.
    pub order: i32,
}

/// Every kind of contribution one plugin made, in registration order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PluginContributionsListing {
    /// Model-facing command names.
    pub commands: Vec<String>,
    /// Hooks with their point and priority.
    pub hooks: Vec<HookListing>,
    /// Prompt blocks with their id and order.
    pub prompts: Vec<PluginPromptListing>,
    /// Frontend ids.
    pub frontends: Vec<String>,
    /// Slash-command names.
    pub slash_commands: Vec<String>,
    /// Secret-store ids.
    pub secret_stores: Vec<String>,
    /// Redactor ids.
    pub redactors: Vec<String>,
    /// Executor ids (`sandbox.mode` values).
    pub executors: Vec<String>,
    /// Provider apis (`providers.*.api` values).
    pub providers: Vec<String>,
    /// Context-policy ids.
    pub context_policies: Vec<String>,
    /// External command names.
    pub external_commands: Vec<String>,
}

/// One installed plugin as an administration listing shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginListing {
    /// The plugin id from its manifest.
    pub id: String,
    /// The plugin version.
    pub version: String,
    /// What the plugin says it does.
    pub description: String,
    /// Whether the effective configuration leaves it enabled.
    pub enabled: bool,
    /// Whether the build cannot run without it.
    pub required: bool,
    /// Whether it supplies a frontend, which stays true while it is disabled and
    /// contributes nothing.
    pub owns_frontend: bool,
    /// Every contribution it made while enabled; empty when disabled.
    pub contributions: PluginContributionsListing,
}

impl PluginListing {
    /// Whether a state change to this plugin can enter a live session only by
    /// starting a new surface.
    #[must_use]
    pub fn needs_new_surface(&self) -> bool {
        self.owns_frontend || !self.contributions.frontends.is_empty()
    }

    /// How a successful toggle of this plugin reaches the running session.
    #[must_use]
    pub fn apply(&self) -> PluginApply {
        if self.needs_new_surface() {
            PluginApply::NextSession
        } else {
            PluginApply::Reload
        }
    }
}

/// When a plugin state change reaches the running session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PluginApply {
    /// Config is written now; rebuilt contributions arrive on the next `/reload`.
    Reload,
    /// Config is written now; the change only enters a new session/surface.
    NextSession,
}

impl PluginApply {
    /// The short phrase a listing or result prints.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Reload => "after /reload",
            Self::NextSession => "next session",
        }
    }
}

/// What the running session currently depends on, for refusal and applicability.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PluginRuntimeView {
    /// The frontend id this surface started.
    pub active_frontend: Option<String>,
    /// The provider api the session's model uses.
    pub provider_api: Option<String>,
    /// The executor id (`sandbox.mode`) the session runs under.
    pub executor: Option<String>,
    /// The context policy id the session uses.
    pub context_policy: Option<String>,
}

/// When a change to one user-config key reaches a running `servo`.
///
/// Ordered from soonest to latest, so the latest of several keys is their
/// maximum.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ConfigApply {
    /// A running session picks it up on its next `/reload`.
    Reload,
    /// Sessions opened from now on read it; a running one keeps what it had.
    NextSession,
    /// Read once per process, so only a new `servo` sees it.
    Restart,
}

impl ConfigApply {
    /// The short phrase a result prints.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Reload => "after /reload",
            Self::NextSession => "next session",
            Self::Restart => "restart",
        }
    }
}

impl From<PluginApply> for ConfigApply {
    fn from(apply: PluginApply) -> Self {
        match apply {
            PluginApply::Reload => Self::Reload,
            PluginApply::NextSession => Self::NextSession,
        }
    }
}

/// One leaf of the user config, as a listing reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigEntry {
    /// The key path as it is typed, with a segment holding a dot quoted.
    pub key: String,
    /// The value the file holds there.
    pub value: serde_json::Value,
}

/// The result of setting or removing one user-config key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigChange {
    /// The key path as it is typed.
    pub key: String,
    /// Where the user config was written, when a path is known.
    pub config_path: Option<String>,
    /// Whether the file changed (false when it already held that state).
    pub changed: bool,
    /// When the change reaches a running `servo`.
    pub apply: ConfigApply,
}

/// The result of enabling or disabling one plugin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginToggle {
    /// The plugin's resulting row after the config write.
    pub plugin: PluginListing,
    /// Where the user config was written, when a path is known.
    pub config_path: Option<String>,
    /// Whether the config write changed the file (false when already in state).
    pub changed: bool,
    /// When the change reaches the running session.
    pub apply: PluginApply,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_config_timing_names_itself() {
        assert_eq!(ConfigApply::Reload.as_str(), "after /reload");
        assert_eq!(ConfigApply::NextSession.as_str(), "next session");
        assert_eq!(ConfigApply::Restart.as_str(), "restart");
    }

    #[test]
    fn the_latest_timing_is_the_largest() {
        let timings = [
            ConfigApply::NextSession,
            ConfigApply::Reload,
            ConfigApply::Restart,
        ];
        assert_eq!(timings.iter().max(), Some(&ConfigApply::Restart));
        assert!(ConfigApply::Reload < ConfigApply::NextSession);
    }

    #[test]
    fn a_plugin_timing_maps_onto_the_config_one() {
        assert_eq!(ConfigApply::from(PluginApply::Reload), ConfigApply::Reload);
        assert_eq!(
            ConfigApply::from(PluginApply::NextSession),
            ConfigApply::NextSession
        );
    }
}
