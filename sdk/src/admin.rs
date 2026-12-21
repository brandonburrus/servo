//! What a surface and the host share when listing or toggling plugins.
//!
//! These are host-side administration data, not wire types: a frontend asks its
//! manager to list or toggle plugins, and the manager validates against the
//! running session before it writes config.

use std::path::PathBuf;

use crate::frontend::PromptAdornmentSlot;

use serde_json::Value;

use crate::plugin::ConfigScope;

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

/// One prompt-adornment contribution: its id, slot, and order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginAdornmentListing {
    /// The adornment id inside its plugin.
    pub id: String,
    /// The slot around the prompt it draws in.
    pub slot: PromptAdornmentSlot,
    /// Order within the slot, lower first.
    pub order: i32,
}

/// One live status contribution: its id and plugin priority.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginStatusListing {
    /// The status id inside its plugin.
    pub id: String,
    /// The plugin's manifest priority; lower wins.
    pub priority: i32,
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
    /// Prompt adornments with their slot and order.
    pub prompt_adornments: Vec<PluginAdornmentListing>,
    /// Live statuses with their id and priority.
    pub statuses: Vec<PluginStatusListing>,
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

/// One theme a person can select, as a listing reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemeEntry {
    /// The name it is selected by: a built-in's own, or the stem of its file.
    pub name: String,
    /// The file a user theme is read from, or `None` for a built-in.
    pub path: Option<PathBuf>,
    /// Why selecting it would fail: a user theme's file that does not load, or a
    /// file named like a built-in, which the built-in shadows.
    pub error: Option<String>,
}

/// The themes a person can select.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ThemeList {
    /// The built-ins in their own order, then the user files by name.
    pub entries: Vec<ThemeEntry>,
    /// What decides the theme a new `servo` starts on above the user config
    /// file, which is why writing the key would not change it: `SERVO_THEME` or
    /// `-c theme=...`. `None` when the file is what decides.
    pub overridden_by: Option<String>,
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

/// A change to one key below a plugin's block in a config file.
#[derive(Clone, Debug, PartialEq)]
pub enum SettingChange {
    /// Store this value, replacing any value already at the path.
    Set(Value),
    /// Delete the key. A key that is not there is not an error.
    Remove,
}

/// A change a surface asks the host to make to a plugin's settings on disk.
///
/// The host owns the write because it knows where each file is, which project is
/// trusted, and how to edit a file without disturbing its comments.
#[derive(Clone, Debug, PartialEq)]
pub struct SettingEdit {
    /// The plugin whose block changes.
    pub plugin: String,
    /// The keys below the plugin's block: `["servers", "github"]` for
    /// `<plugin>.servers.github`. Never empty.
    pub path: Vec<String>,
    /// What to do at the path.
    pub change: SettingChange,
    /// Which kind of file is written.
    pub scope: ConfigScope,
    /// For [`ConfigScope::Project`], the project file to edit, which must be one the
    /// session's configuration reads. `None` writes the project root's `.servo.json`.
    /// Always `None` for [`ConfigScope::User`].
    pub file: Option<PathBuf>,
}

/// What an edit did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingEditReport {
    /// The file that was written, or would have been.
    pub file: PathBuf,
    /// Whether its content changed.
    pub changed: bool,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn edit(change: SettingChange, scope: ConfigScope, file: Option<&str>) -> SettingEdit {
        SettingEdit {
            plugin: "mcp".to_owned(),
            path: vec!["servers".to_owned(), "github".to_owned()],
            change,
            scope,
            file: file.map(PathBuf::from),
        }
    }

    /// Every field is part of what is asked of the host, so a difference in any one
    /// of them is a different request.
    #[test]
    fn edits_differing_in_any_field_are_different_requests() {
        let base = edit(SettingChange::Remove, ConfigScope::User, None);

        assert_ne!(
            base,
            edit(SettingChange::Remove, ConfigScope::Project, None)
        );
        assert_ne!(
            base,
            edit(SettingChange::Remove, ConfigScope::User, Some("/u.json"))
        );
        assert_ne!(
            base,
            edit(SettingChange::Set(json!(null)), ConfigScope::User, None)
        );
        let mut other_path = base.clone();
        other_path.path.pop();
        assert_ne!(base, other_path);
        let mut other_plugin = base.clone();
        other_plugin.plugin = "jobs".to_owned();
        assert_ne!(base, other_plugin);
    }

    /// `Set` carries the value as written, including values that look empty.
    #[test]
    fn setting_to_null_is_not_removing() {
        assert_ne!(SettingChange::Set(Value::Null), SettingChange::Remove);
        assert_eq!(
            SettingChange::Set(json!({ "a": [1, 2] })),
            SettingChange::Set(json!({ "a": [1, 2] }))
        );
    }

    #[test]
    fn a_report_names_the_file_and_whether_it_changed() {
        let report = SettingEditReport {
            file: PathBuf::from("/repo/.servo.json"),
            changed: true,
        };
        assert_eq!(report.clone(), report);
        assert_ne!(
            report,
            SettingEditReport {
                changed: false,
                ..report.clone()
            }
        );
    }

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
