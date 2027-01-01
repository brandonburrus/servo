//! What a session tells an owner who may be looking elsewhere: that it needs them, that
//! it stopped with an error, or that its work is over.

#[cfg(feature = "schema")]
use std::borrow::Cow;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

mod notice;

pub use notice::{Notifications, NotifyMethod, OwnerNotice, OwnerNotices};

/// Why a session wants its owner's attention.
///
/// A surface ignores a kind it does not know, so a new one never breaks an older reader.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum AttentionKind {
    /// Something waits for the owner and does not go on without them.
    NeedsYou,
    /// A turn failed, or a limit or a hook fault stopped it.
    Error,
    /// The work the owner asked for is over, that of its agents included.
    Finished,
    /// A kind this build does not know, preserved verbatim.
    #[doc(hidden)]
    Other(String),
}

impl AttentionKind {
    /// Decode the wire string, keeping an unknown one.
    #[must_use]
    pub fn new(raw: impl Into<String>) -> Self {
        let value = raw.into();
        match value.as_str() {
            "needs_you" => Self::NeedsYou,
            "error" => Self::Error,
            "finished" => Self::Finished,
            _ => Self::Other(value),
        }
    }

    /// The wire string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::NeedsYou => "needs_you",
            Self::Error => "error",
            Self::Finished => "finished",
            Self::Other(raw) => raw,
        }
    }
}

impl Serialize for AttentionKind {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for AttentionKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(Self::new)
    }
}

#[cfg(feature = "schema")]
impl schemars::JsonSchema for AttentionKind {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("AttentionKind")
    }

    fn json_schema(_generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "string",
        })
    }
}

/// What the owner is needed for.
///
/// Each has one fixed line, because the line can show on a locked screen: it says what
/// kind of thing waits and never what was asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum OwnerNeed {
    /// A command waits to be allowed, or to run again with more access.
    Permission,
    /// A question waits for its answer.
    Question,
    /// The OS keychain waits to be unlocked.
    Keychain,
}

impl OwnerNeed {
    /// The line the owner is shown.
    #[must_use]
    pub fn line(self) -> &'static str {
        match self {
            Self::Permission => "Needs you: permission",
            Self::Question => "Needs you: question",
            Self::Keychain => "Needs you: keychain",
        }
    }
}

/// What a plugin tells an owner who may be looking elsewhere.
///
/// Each has one fixed line, for the same reason as an [`OwnerNeed`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum OwnerNews {
    /// Auto-Merge does nothing more until the owner has looked.
    AutoMergePaused,
    /// Auto-Merge merged a pull request.
    AutoMerged,
    /// The session's goal is not worked on until the owner has answered.
    GoalNeedsYou,
    /// The model wrote a plan, which waits for the owner's answer.
    PlanNeedsYou,
}

impl OwnerNews {
    /// The line the owner is shown.
    #[must_use]
    pub fn line(self) -> &'static str {
        match self {
            Self::AutoMergePaused => "Needs you: Auto-Merge is paused",
            Self::AutoMerged => "Auto-Merge merged a pull request",
            Self::GoalNeedsYou => "Needs you: the goal needs input",
            Self::PlanNeedsYou => "Needs you: a plan to approve",
        }
    }

    /// The setting of notifications that it goes by.
    #[must_use]
    pub fn kind(self) -> AttentionKind {
        match self {
            Self::AutoMergePaused | Self::GoalNeedsYou | Self::PlanNeedsYou => {
                AttentionKind::NeedsYou
            }
            Self::AutoMerged => AttentionKind::Finished,
        }
    }
}

/// How a session stands: whether its work is over, and whether anything is left in it.
///
/// The default claims nothing, so a session that cannot say is never taken for one that
/// is done.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default)]
#[non_exhaustive]
pub struct Standing {
    /// No turn runs, no message is queued, no agent works, no wake is armed, and
    /// every agent's result has been read. A question that waits belongs to a turn or an
    /// agent, so a session with one is not finished. A job on its own does not count.
    pub finished: bool,
    /// Finished, and also no job and no command of the owner's at work.
    ///
    /// The session does not see the slash commands that a surface or its host runs, so
    /// whoever acts on this has to know about those.
    pub empty: bool,
    /// The session has recorded something the owner did: a message, a command, an agent
    /// they started, a name, a reload, or a choice of model or permissions.
    pub used: bool,
}

impl Standing {
    with_fields!(
        with_finished => finished: bool,
        with_empty => empty: bool,
        with_used => used: bool,
    );
}

#[cfg(test)]
mod tests;
