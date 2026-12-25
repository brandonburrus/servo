//! A message a person sent that the model has not read yet.

use std::ops::Range;

use serde::{Deserialize, Serialize};

use crate::protocol::{TurnId, id_type};

id_type! {
    /// Names one queued message, so it can be taken back.
    QueueId
}

/// One message that waits for the session to read it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct QueuedInput {
    pub id: QueueId,
    /// The turn that will read it: one of its own, or the running turn when it was
    /// steered.
    pub turn_id: TurnId,
    /// Whether it was steered into the running turn, which reads it at its next
    /// round.
    #[serde(default)]
    pub steering: bool,
    /// What it says, redacted. Taking it back gives the text as it was typed. One that came
    /// from somewhere else says where first, and cannot be taken back.
    pub text: String,
    /// The names of the files attached to it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<String>,
    /// Where in `text` are the names that are read when it is sent, in bytes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expand: Vec<Range<usize>>,
}

impl QueuedInput {
    /// The message `id`, which opens `turn_id` and says `text`.
    #[must_use]
    pub fn new(id: QueueId, turn_id: TurnId, text: impl Into<String>) -> Self {
        Self {
            id,
            turn_id,
            steering: false,
            text: text.into(),
            attachments: Vec::new(),
            expand: Vec::new(),
        }
    }

    with_fields!(
        with_steering => steering: bool,
        with_attachments => attachments: Vec<String>,
        with_expand => expand: Vec<Range<usize>>,
    );
}

/// One message that waited when the session was last open, and that nobody has sent
/// since.
///
/// It stays until a person sends it, takes it back, or drops it: a session that is opened
/// again starts nothing by itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct UnsentInput {
    pub id: QueueId,
    /// What it says, redacted, as for [`QueuedInput::text`].
    pub text: String,
    /// The names of the files attached to it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<String>,
    /// Where in `text` are the names that are read when it is sent, in bytes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expand: Vec<Range<usize>>,
}

impl UnsentInput {
    /// The message `id`, which says `text`.
    #[must_use]
    pub fn new(id: QueueId, text: impl Into<String>) -> Self {
        Self {
            id,
            text: text.into(),
            attachments: Vec::new(),
            expand: Vec::new(),
        }
    }

    with_fields!(
        with_attachments => attachments: Vec<String>,
        with_expand => expand: Vec<Range<usize>>,
    );
}

/// Why a queued message was not sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Withdrawal {
    /// Somebody took it back, to edit it or to keep it.
    Taken,
    /// Somebody dropped it.
    Dropped,
    /// A hook refused it, or a skill it names could not be loaded.
    Refused,
    /// Its turn was interrupted before the message was sent.
    Interrupted,
}

impl Withdrawal {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Taken => "taken",
            Self::Dropped => "dropped",
            Self::Refused => "refused",
            Self::Interrupted => "interrupted",
        }
    }
}
