//! Voice input for an app on the same machine. Only text comes out of it.

use serde::{Deserialize, Serialize};

use crate::Warning;

/// Ask whether a recording could start.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadVoice {}

/// Download what voice input needs. The answer comes once it is there, and [`VoiceProgress`]
/// on the way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct InstallVoice {}

/// Delete everything that was downloaded for it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct RemoveVoice {}

/// Listen, because a person asked for it with a click or a key.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct StartVoice {}

/// Stop listening. The last words still settle before [`VoiceEnded`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct StopVoice {}

/// Stop listening and drop the words that are not settled, or stop a download, which goes on
/// from there another time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CancelVoice {}

/// Whether a recording could start.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "state", rename_all = "snake_case")]
#[non_exhaustive]
pub enum VoiceState {
    /// The owner turned the `voice` plugin off.
    Off,
    /// There is no speech program for this machine, or this Servo was built without voice input.
    Unsupported,
    /// Something has to be downloaded first.
    NotInstalled(VoiceFiles),
    /// This app is downloading it.
    Installing(VoiceProgress),
    /// Another Servo on this machine listens, or did a moment ago.
    InUse(VoiceReady),
    Ready(VoiceReady),
}

/// How a recording is made.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct VoiceReady {
    /// Whether one lasts for as long as its key or button is held, as `voice.record` says.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub holds: bool,
}

impl VoiceReady {
    #[must_use]
    pub fn new(holds: bool) -> Self {
        Self { holds }
    }
}

/// What voice input downloads, for the person to agree to.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct VoiceFiles {
    pub files: Vec<VoiceFile>,
}

impl VoiceFiles {
    #[must_use]
    pub fn new(files: Vec<VoiceFile>) -> Self {
        Self { files }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct VoiceFile {
    pub name: String,
    pub bytes: u64,
    /// Where it is downloaded from.
    pub url: String,
    pub license: String,
    /// The page that describes it.
    pub page: String,
}

impl VoiceFile {
    #[must_use]
    pub fn new(name: impl Into<String>, bytes: u64) -> Self {
        Self {
            name: name.into(),
            bytes,
            ..Self::default()
        }
    }

    with_fields!(
        with_url => url: String,
        with_license => license: String,
        with_page => page: String,
    );
}

/// How far a download is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct VoiceProgress {
    /// How many bytes are here.
    pub bytes: u64,
    pub total: u64,
}

impl VoiceProgress {
    #[must_use]
    pub fn new(bytes: u64, total: u64) -> Self {
        Self { bytes, total }
    }
}

/// What was said since the last of these.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct VoiceText {
    /// Goes after everything that settled before it, with no space added.
    pub settled: String,
    /// The words that can still change. They take the place of those of the last message.
    pub pending: String,
}

impl VoiceText {
    #[must_use]
    pub fn new(settled: impl Into<String>, pending: impl Into<String>) -> Self {
        Self {
            settled: settled.into(),
            pending: pending.into(),
        }
    }
}

/// How loud it is, at most 20 times a second.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct VoiceLevel {
    /// From 0, silence, to 100, in even steps for the ear.
    pub level: u8,
    /// Whether the model still loads. What is said is kept, and its words come after that.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub loading: bool,
}

impl VoiceLevel {
    #[must_use]
    pub fn new(level: u8) -> Self {
        Self {
            level,
            loading: false,
        }
    }

    with_fields!(with_loading => loading: bool);
}

/// Something the person should know, such as a muted microphone. The recording goes on, or
/// ends by itself, as at the time limit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct VoiceWarned {
    pub warning: Warning,
}

impl VoiceWarned {
    #[must_use]
    pub fn new(warning: Warning) -> Self {
        Self { warning }
    }
}

/// The recording is over, and nothing more is said about it. What settled stays.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct VoiceEnded {
    /// Why it could not go on. Left out when it was stopped, or reached its time limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<Warning>,
}

impl VoiceEnded {
    #[must_use]
    pub fn new(problem: Option<Warning>) -> Self {
        Self { problem }
    }
}
