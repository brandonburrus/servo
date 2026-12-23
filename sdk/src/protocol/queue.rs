//! A message a person sent that the model has not read yet.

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
    /// What it says, redacted. Taking it back gives the text as it was typed.
    pub text: String,
    /// The names of the files attached to it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<String>,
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
        }
    }

    with_fields!(
        with_steering => steering: bool,
        with_attachments => attachments: Vec<String>,
    );
}
