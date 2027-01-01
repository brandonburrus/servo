//! The settings of the config as a surface shows and changes them.

use serde::{Deserialize, Serialize};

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

/// Where a configuration file sits in the lookup order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ConfigScope {
    /// The user's own configuration file.
    #[default]
    User,
    /// A `.servo.json` in the project, admitted by project trust.
    Project,
}

impl ConfigScope {
    /// The word surfaces print for the scope: `user` or `project`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Project => "project",
        }
    }
}

#[cfg(test)]
mod tests;
