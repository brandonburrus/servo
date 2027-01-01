//! What a run that goes on by itself holds its session to.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{ApprovalPolicy, PermissionMode, SpendLimits};

/// What becomes of a question when nobody is there to answer it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum OnAsk {
    /// It waits for somebody to come and answer it.
    Wait,
    /// It is refused, and the model goes on without what it asked for.
    Refuse,
    /// It ends the run.
    Fail,
}

impl OnAsk {
    /// The choice spelled by a flag.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "wait" => Some(Self::Wait),
            "refuse" => Some(Self::Refuse),
            "fail" => Some(Self::Fail),
            _ => None,
        }
    }
}

/// What a run holds its session to until it ends. After that the session has what its
/// config says again.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct RunTerms {
    /// What the session and everything below it may spend.
    #[serde(default, skip_serializing_if = "SpendLimits::is_empty")]
    pub limits: SpendLimits,
    /// How long the run may take, counted from when it began.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_time_ms: Option<u64>,
    /// The JSON Schema the answer has to fit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<Map<String, Value>>,
    /// What becomes of a question. Absent when whoever started the run did not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_ask: Option<OnAsk>,
    /// How requests to go past the sandbox are answered, when whoever started the run
    /// said so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approve: Option<ApprovalPolicy>,
    /// What started the run, in the words of whoever did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// How long a question waits before it is refused, also while somebody is there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask_timeout_ms: Option<u64>,
    /// How long the run may work, without the time in which a question of it
    /// waits for the owner. After a crash it starts over with the session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_active_ms: Option<u64>,
    /// The mode of the run, in a session that has one of its own: the stricter of the two
    /// holds. What the owner allowed in the session before the run does not count in it, and
    /// neither does what they said there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permissions: Option<PermissionMode>,
    /// The automation whose run it is, when one started it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automation: Option<AutomationRun>,
    /// Which ends the owner is told of. Absent for what their config says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tells: Option<RunTells>,
    /// Whether its commands get no network, whatever the config allows. A sandbox has to be
    /// there to hold them to it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub offline: bool,
}

impl RunTerms {
    with_fields!(
        with_limits => limits: SpendLimits,
        with_max_time_ms => max_time_ms: Option<u64>,
        with_output_schema => output_schema: Option<Map<String, Value>>,
        with_on_ask => on_ask: Option<OnAsk>,
        with_approve => approve: Option<ApprovalPolicy>,
        with_from => from: Option<String>,
        with_ask_timeout_ms => ask_timeout_ms: Option<u64>,
        with_max_active_ms => max_active_ms: Option<u64>,
        with_permissions => permissions: Option<PermissionMode>,
        with_automation => automation: Option<AutomationRun>,
        with_tells => tells: Option<RunTells>,
        with_offline => offline: bool,
    );
}

/// Which ends of a run the owner is told of.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum RunTells {
    /// Each of them.
    #[default]
    Always,
    /// The ones that did not go well.
    Problems,
    Never,
}

/// Text that goes along with a message and is not its sender's: an issue, say, or what a
/// check found.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct OutsideText {
    /// Where it came from, as in [`Input::from`](crate::Input::from).
    pub from: String,
    pub text: String,
}

impl OutsideText {
    #[must_use]
    pub fn new(from: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            from: from.into(),
            text: text.into(),
        }
    }
}

/// What a session is a run of, when an automation started it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AutomationRun {
    pub name: String,
    /// The `id` of the item that started it. Absent for one that a time or a person started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
    /// What kind of thing started it, in words that go on from "it was started by", such as
    /// `a failed check on GitHub`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger: Option<String>,
}

impl AutomationRun {
    /// A run of the automation `name`.
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            item: None,
            trigger: None,
        }
    }

    with_fields!(
        with_item => item: Option<String>,
        with_trigger => trigger: Option<String>,
    );
}

#[cfg(test)]
mod tests;
