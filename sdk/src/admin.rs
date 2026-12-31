//! What a surface and the host share when listing or toggling plugins.
//!
//! These are host-side administration data, not wire types: a frontend asks its
//! manager to list or toggle plugins, and the manager validates against the
//! running session before it writes config.

use std::path::PathBuf;

use crate::frontend::PromptAdornmentSlot;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::plugin::ConfigScope;

/// One hook contribution: its point and chain phase.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct HookListing {
    /// The hook point name, e.g. `session.start`.
    pub point: String,
    /// Phase within the point, lower runs first.
    pub phase: String,
}

impl HookListing {
    /// A hook at `point`, running in `phase`.
    #[must_use]
    pub fn new(point: impl Into<String>, phase: impl Into<String>) -> Self {
        Self {
            point: point.into(),
            phase: phase.into(),
        }
    }
}

/// One prompt-block contribution: its id and order.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PluginPromptListing {
    /// The block id inside its plugin.
    pub id: String,
    /// Render order, lower first.
    pub order: i32,
}

impl PluginPromptListing {
    /// The prompt block `id`, drawn at `order`.
    #[must_use]
    pub fn new(id: impl Into<String>, order: i32) -> Self {
        Self {
            id: id.into(),
            order,
        }
    }
}

/// One prompt-adornment contribution: its id, slot, and order.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PluginAdornmentListing {
    /// The adornment id inside its plugin.
    pub id: String,
    /// The slot around the prompt it draws in.
    pub slot: PromptAdornmentSlot,
    /// Order within the slot, lower first.
    pub order: i32,
}

impl PluginAdornmentListing {
    /// The adornment `id`, drawn in `slot` at `order`.
    #[must_use]
    pub fn new(id: impl Into<String>, slot: PromptAdornmentSlot, order: i32) -> Self {
        Self {
            id: id.into(),
            slot,
            order,
        }
    }
}

/// One live status contribution: its id and plugin priority.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PluginStatusListing {
    /// The status id inside its plugin.
    pub id: String,
    /// The plugin's manifest priority; lower wins.
    pub priority: i32,
}

impl PluginStatusListing {
    /// The status `id` at `priority`.
    #[must_use]
    pub fn new(id: impl Into<String>, priority: i32) -> Self {
        Self {
            id: id.into(),
            priority,
        }
    }
}

/// One contribution of a plugin, as a listing shows it: its kind and what it is called.
///
/// [`Contributions::listed`](crate::Contributions::listed) yields these.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ContributionListing {
    Command(String),
    Hook(HookListing),
    Prompt(PluginPromptListing),
    Frontend(String),
    SlashCommand(String),
    PromptAdornment(PluginAdornmentListing),
    Status(PluginStatusListing),
    Dictation(String),
    ChangeSource(String),
    SpendingSource(String),
    SecretStore(String),
    Redactor(String),
    Executor(String),
    /// A provider or decision api.
    Provider(String),
    ContextPolicy(String),
    ExternalCommand(String),
}

/// Every kind of contribution one plugin made, in registration order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PluginContributionsListing {
    /// Model-facing command names.
    pub commands: Vec<String>,
    /// Hooks with their point and phase.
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
    /// Ids of the sources of spoken text.
    pub dictations: Vec<String>,
    /// Ids of the sources of what changed in the files.
    pub change_sources: Vec<String>,
    /// Ids of the sources of what was spent.
    pub spending_sources: Vec<String>,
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

impl PluginContributionsListing {
    with_fields!(
        with_commands => commands: Vec<String>,
        with_hooks => hooks: Vec<HookListing>,
        with_prompts => prompts: Vec<PluginPromptListing>,
        with_frontends => frontends: Vec<String>,
        with_slash_commands => slash_commands: Vec<String>,
        with_prompt_adornments => prompt_adornments: Vec<PluginAdornmentListing>,
        with_statuses => statuses: Vec<PluginStatusListing>,
        with_dictations => dictations: Vec<String>,
        with_change_sources => change_sources: Vec<String>,
        with_spending_sources => spending_sources: Vec<String>,
        with_secret_stores => secret_stores: Vec<String>,
        with_redactors => redactors: Vec<String>,
        with_executors => executors: Vec<String>,
        with_providers => providers: Vec<String>,
        with_context_policies => context_policies: Vec<String>,
        with_external_commands => external_commands: Vec<String>,
    );

    /// Put `entry` with the others of its kind.
    pub fn push(&mut self, entry: ContributionListing) {
        match entry {
            ContributionListing::Command(name) => self.commands.push(name),
            ContributionListing::Hook(hook) => self.hooks.push(hook),
            ContributionListing::Prompt(prompt) => self.prompts.push(prompt),
            ContributionListing::Frontend(id) => self.frontends.push(id),
            ContributionListing::SlashCommand(name) => self.slash_commands.push(name),
            ContributionListing::PromptAdornment(adornment) => {
                self.prompt_adornments.push(adornment);
            }
            ContributionListing::Status(status) => self.statuses.push(status),
            ContributionListing::Dictation(id) => self.dictations.push(id),
            ContributionListing::ChangeSource(id) => self.change_sources.push(id),
            ContributionListing::SpendingSource(id) => self.spending_sources.push(id),
            ContributionListing::SecretStore(id) => self.secret_stores.push(id),
            ContributionListing::Redactor(id) => self.redactors.push(id),
            ContributionListing::Executor(id) => self.executors.push(id),
            ContributionListing::Provider(api) => self.providers.push(api),
            ContributionListing::ContextPolicy(id) => self.context_policies.push(id),
            ContributionListing::ExternalCommand(name) => self.external_commands.push(name),
        }
    }
}

/// One installed plugin as an administration listing shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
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
    /// Why the session that was asked about cannot do without it, as a sentence for the
    /// person. `None` when it can be turned off, and in a listing that is about no session.
    pub needed: Option<String>,
    /// Whether it reads the project's other sessions.
    pub reads_sessions: bool,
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

    /// A disabled, optional plugin with no contributions yet.
    #[must_use]
    pub fn new(
        id: impl Into<String>,
        version: impl Into<String>,
        description: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            version: version.into(),
            description: description.into(),
            enabled: false,
            required: false,
            owns_frontend: false,
            needed: None,
            reads_sessions: false,
            contributions: PluginContributionsListing::default(),
        }
    }

    with_fields!(
        with_enabled => enabled: bool,
        with_required => required: bool,
        with_owns_frontend => owns_frontend: bool,
        with_needed => needed: Option<String>,
        with_reads_sessions => reads_sessions: bool,
        with_contributions => contributions: PluginContributionsListing,
    );
}

/// When a plugin state change reaches the running session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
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
#[non_exhaustive]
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

impl PluginRuntimeView {
    with_fields!(
        with_active_frontend => active_frontend: Option<String>,
        with_provider_api => provider_api: Option<String>,
        with_executor => executor: Option<String>,
        with_context_policy => context_policy: Option<String>,
    );
}

/// When a change to one user-config key reaches a running `servo`.
///
/// Ordered from soonest to latest, so the latest of several keys is their
/// maximum.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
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
#[non_exhaustive]
pub struct ConfigEntry {
    /// The key path as it is typed, with a segment holding a dot quoted.
    pub key: String,
    /// The value the file holds there.
    pub value: serde_json::Value,
}

impl ConfigEntry {
    /// The value stored under `key`.
    #[must_use]
    pub fn new(key: impl Into<String>, value: serde_json::Value) -> Self {
        Self {
            key: key.into(),
            value,
        }
    }
}

/// What the value of a [`ConfigSetting`] is, which is how a person is asked for one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ConfigSettingKind {
    /// One of these.
    Choice(Vec<String>),
    /// `true` or `false`.
    Switch,
    Number,
    Text,
    /// A list or an object, written as JSON.
    Json,
}

/// One setting a person can change, whether or not their config sets it.
///
/// A map whose names the person chooses, such as `providers`, is one setting.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ConfigSetting {
    /// The key path as it is typed.
    pub key: String,
    /// What it does, as an editor shows it in the config file.
    pub about: String,
    pub kind: ConfigSettingKind,
    /// What it is when nothing sets it. `None` when no one value says that, and `about`
    /// may then say it in words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<serde_json::Value>,
    /// What the user config file sets it to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set: Option<serde_json::Value>,
    /// What wins over the user config file for the session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overridden: Option<ConfigOverridden>,
    /// When a change to it reaches a running `servo`.
    pub apply: ConfigApply,
}

impl ConfigSetting {
    /// The setting `key`, which nothing sets and which has no default.
    #[must_use]
    pub fn new(
        key: impl Into<String>,
        about: impl Into<String>,
        kind: ConfigSettingKind,
        apply: ConfigApply,
    ) -> Self {
        Self {
            key: key.into(),
            about: about.into(),
            kind,
            default: None,
            set: None,
            overridden: None,
            apply,
        }
    }

    with_fields!(
        with_default => default: Option<serde_json::Value>,
        with_set => set: Option<serde_json::Value>,
        with_overridden => overridden: Option<ConfigOverridden>,
    );
}

/// The value that is used in place of the user config file's.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ConfigOverridden {
    pub value: serde_json::Value,
    /// What sets it: the path of a project's file, a variable such as `$SERVO_MODEL`, or
    /// `-c`.
    pub source: String,
}

impl ConfigOverridden {
    #[must_use]
    pub fn new(value: serde_json::Value, source: impl Into<String>) -> Self {
        Self {
            value,
            source: source.into(),
        }
    }
}

/// The result of setting or removing one user-config key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ConfigChange {
    /// The key path as it is typed.
    pub key: String,
    /// Where the user config was written, when a path is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_path: Option<String>,
    /// Whether the file changed (false when it already held that state).
    pub changed: bool,
    /// When the change reaches a running `servo`.
    pub apply: ConfigApply,
}

impl ConfigChange {
    /// A write to `key` that changed nothing and names no file.
    #[must_use]
    pub fn new(key: impl Into<String>, apply: ConfigApply) -> Self {
        Self {
            key: key.into(),
            config_path: None,
            changed: false,
            apply,
        }
    }

    with_fields!(
        with_config_path => config_path: Option<String>,
        with_changed => changed: bool,
    );
}

/// One theme a person can select, as a listing reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ThemeEntry {
    /// The name it is selected by: a built-in's own, or the stem of its file.
    pub name: String,
    /// The file a user theme is read from, or `None` for a built-in.
    pub path: Option<PathBuf>,
    /// Why selecting it would fail: a user theme's file that does not load, or a
    /// file named like a built-in, which the built-in shadows.
    pub error: Option<String>,
}

impl ThemeEntry {
    /// A theme with no file of its own.
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            path: None,
            error: None,
        }
    }

    with_fields!(
        with_path => path: Option<PathBuf>,
        with_error => error: Option<String>,
    );
}

/// The themes a person can select.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ThemeList {
    /// The built-ins in their own order, then the user files by name.
    pub entries: Vec<ThemeEntry>,
    /// What decides the theme a new `servo` starts on above the user config
    /// file, which is why writing the key would not change it: `SERVO_THEME` or
    /// `-c theme=...`. `None` when the file is what decides.
    pub overridden_by: Option<String>,
}

impl ThemeList {
    with_fields!(
        with_entries => entries: Vec<ThemeEntry>,
        with_overridden_by => overridden_by: Option<String>,
    );
}

/// The result of enabling or disabling one plugin.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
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

impl PluginToggle {
    /// A toggle that changed nothing and names no file.
    #[must_use]
    pub fn new(plugin: PluginListing, apply: PluginApply) -> Self {
        Self {
            plugin,
            config_path: None,
            changed: false,
            apply,
        }
    }

    with_fields!(
        with_config_path => config_path: Option<String>,
        with_changed => changed: bool,
    );
}

/// A change to one key below a plugin's block in a config file.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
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
#[non_exhaustive]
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
    /// For [`ConfigScope::Project`], whether the project stays trusted with this change in
    /// it. Set it only for a change that the person made and was shown: they trusted the
    /// files as they were, and Servo asks about every other change to them. The change is
    /// refused when the project is not trusted as it is, and trust is renewed for no more
    /// than this change.
    pub keep_trust: bool,
}

impl SettingEdit {
    /// An edit to the file `scope` names by default.
    #[must_use]
    pub fn new(
        plugin: impl Into<String>,
        path: Vec<String>,
        change: SettingChange,
        scope: ConfigScope,
    ) -> Self {
        Self {
            plugin: plugin.into(),
            path,
            change,
            scope,
            file: None,
            keep_trust: false,
        }
    }

    with_fields!(
        with_file => file: Option<PathBuf>,
        with_keep_trust => keep_trust: bool,
    );
}

/// What an edit did.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SettingEditReport {
    /// The file that was written, or would have been.
    pub file: PathBuf,
    /// Whether its content changed.
    pub changed: bool,
}

impl SettingEditReport {
    /// A report that `file` was left as it was.
    #[must_use]
    pub fn new(file: impl Into<PathBuf>) -> Self {
        Self {
            file: file.into(),
            changed: false,
        }
    }

    with_fields!(with_changed => changed: bool);
}

#[cfg(test)]
mod tests;
