//! Servo's settings, and what it can say about itself.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    CommandLevel, ConfigScope, ConfigSetting, PermissionMode, TranscriptVerbosity, Warning,
};

/// Read how much of a conversation the owner wants apps to show.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadAppSettings {
    /// The folder of a session that has not begun, to be told the mode it would start in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
}

/// The settings under `app` in the owner's config.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AppSettings {
    /// How much of a command shows by itself.
    pub bash_verbosity: CommandLevel,
    /// Whether finished work folds.
    pub transcript_verbosity: TranscriptVerbosity,
    /// The mode that a new session in the folder starts in, when its config can be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_mode: Option<PermissionMode>,
}

impl AppSettings {
    #[must_use]
    pub fn new(bash_verbosity: CommandLevel, transcript_verbosity: TranscriptVerbosity) -> Self {
        Self {
            bash_verbosity,
            transcript_verbosity,
            permission_mode: None,
        }
    }

    #[must_use]
    pub fn with_permission_mode(self, permission_mode: Option<PermissionMode>) -> Self {
        Self {
            permission_mode,
            ..self
        }
    }
}

/// List every setting, with what it does and what it is set to.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ListSettings {
    /// The folder that they are for. Left out, only the owner's config is read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
}

impl ListSettings {
    #[must_use]
    pub fn new(cwd: Option<PathBuf>) -> Self {
        Self { cwd }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Settings {
    pub settings: Vec<ConfigSetting>,
    /// What stopped the config of the folder from being read. The owner's own is what is
    /// listed then.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<Warning>,
}

impl Settings {
    #[must_use]
    pub fn new(settings: Vec<ConfigSetting>, warnings: Vec<Warning>) -> Self {
        Self { settings, warnings }
    }
}

/// Set one key of the owner's config, or of a trusted project's. Nothing is written when
/// the result would not be read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SetSetting {
    /// As [`ConfigSetting::key`] has it, or one below that.
    pub key: String,
    pub value: Value,
    #[serde(default)]
    pub scope: ConfigScope,
    /// A folder of the project, for [`ConfigScope::Project`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
}

impl SetSetting {
    #[must_use]
    pub fn new(key: impl Into<String>, value: Value) -> Self {
        Self {
            key: key.into(),
            value,
            scope: ConfigScope::User,
            cwd: None,
        }
    }

    with_fields!(
        with_scope => scope: ConfigScope,
        with_cwd => cwd: Option<PathBuf>,
    );
}

/// Take one key out of the config, as [`SetSetting`] sets it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct UnsetSetting {
    pub key: String,
    #[serde(default)]
    pub scope: ConfigScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
}

impl UnsetSetting {
    #[must_use]
    pub fn new(key: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            scope: ConfigScope::User,
            cwd: None,
        }
    }

    with_fields!(
        with_scope => scope: ConfigScope,
        with_cwd => cwd: Option<PathBuf>,
    );
}

/// The prompts that the owner sent before, from any surface.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ListPrompts {}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Prompts {
    /// At most 1,000, the newest last.
    pub prompts: Vec<String>,
}

impl Prompts {
    #[must_use]
    pub fn new(prompts: Vec<String>) -> Self {
        Self { prompts }
    }
}

/// Prints how many there are, never what they say.
impl std::fmt::Debug for Prompts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Prompts")
            .field("prompts", &self.prompts.len())
            .finish()
    }
}

/// Keep a prompt that the owner sent, so that every surface can bring it back.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AddPrompt {
    pub text: String,
}

impl AddPrompt {
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self { text: text.into() }
    }
}

/// Prints its size, never what it says.
impl std::fmt::Debug for AddPrompt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AddPrompt")
            .field("bytes", &self.text.len())
            .finish()
    }
}

/// Add up what the stored sessions used, by day and model. It reads every log, which can
/// take seconds.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadUsage {
    /// Only the sessions of the project that this folder is in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
}

impl ReadUsage {
    #[must_use]
    pub fn new(cwd: Option<PathBuf>) -> Self {
        Self { cwd }
    }
}

/// What the stored sessions take on the disk.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadStorage {}

/// Check the install, the config, the credentials, and what else Servo needs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct RunDoctor {
    /// The folder to check it for. Left out, the home folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
}

impl RunDoctor {
    #[must_use]
    pub fn new(cwd: Option<PathBuf>) -> Self {
        Self { cwd }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct DoctorReport {
    /// What `servo --version` prints.
    pub version: String,
    /// The worst of all checks.
    pub status: CheckStatus,
    pub checks: Vec<DoctorCheck>,
}

impl DoctorReport {
    #[must_use]
    pub fn new(version: impl Into<String>, status: CheckStatus, checks: Vec<DoctorCheck>) -> Self {
        Self {
            version: version.into(),
            status,
            checks,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct DoctorCheck {
    /// Which check it is, such as `credentials`.
    pub id: String,
    pub status: CheckStatus,
    /// What was found, on one line.
    pub summary: String,
    /// What to do about it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

impl DoctorCheck {
    #[must_use]
    pub fn new(id: impl Into<String>, status: CheckStatus, summary: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            status,
            summary: summary.into(),
            hint: None,
        }
    }

    with_fields!(with_hint => hint: Option<String>);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CheckStatus {
    Pass,
    Warn,
    Fail,
    /// It could not be checked.
    Skip,
}

/// What changed in each release up to this one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadChangelog {}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Changelog {
    /// The newest first.
    pub releases: Vec<ReleaseNotes>,
}

impl Changelog {
    #[must_use]
    pub fn new(releases: Vec<ReleaseNotes>) -> Self {
        Self { releases }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReleaseNotes {
    pub version: String,
    /// As `YYYY-MM-DD`.
    pub date: String,
    pub entries: Vec<ReleaseNote>,
}

impl ReleaseNotes {
    #[must_use]
    pub fn new(
        version: impl Into<String>,
        date: impl Into<String>,
        entries: Vec<ReleaseNote>,
    ) -> Self {
        Self {
            version: version.into(),
            date: date.into(),
            entries,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReleaseNote {
    /// The heading that it stands under, such as `Added`.
    pub kind: String,
    /// What it is called, as Markdown. One without a headline says its first words.
    pub headline: String,
    /// What it says under the headline, as Markdown.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// Whether something that worked before does not any more.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub breaking: bool,
}

impl ReleaseNote {
    #[must_use]
    pub fn new(
        kind: impl Into<String>,
        headline: impl Into<String>,
        text: impl Into<String>,
    ) -> Self {
        Self {
            kind: kind.into(),
            headline: headline.into(),
            text: text.into(),
            breaking: false,
        }
    }

    with_fields!(with_breaking => breaking: bool);
}
