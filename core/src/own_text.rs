//! What Servo itself asked a model beside the conversation, and what came back, kept in the
//! session's folder so that a person can read it later.
//!
//! The log has the counts of such a request and not its text. What a reviewer is asked has a
//! file of its own kind ([`crate::decision::Kept`]). The contract is
//! `spec/tech/usage-records.md`.

use std::fs::DirBuilder;
use std::io::{self, ErrorKind};
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use servo_agent_plugin_sdk::helpers::files::{Replace, Sync};
use servo_agent_plugin_sdk::{Message, ModelRequest, ReqId, SentAside};

use crate::decision::kept_at;

/// Where the texts are, in the session's folder.
pub(crate) const ASIDES_DIR: &str = "requests";

/// What one request said, after redaction.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct OwnText {
    /// The system prompt. Absent when that was the conversation's own, with the conversation
    /// behind it, as a `/btw` question is asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) instructions: Option<String>,
    pub(crate) input: String,
    /// Absent when no whole answer came.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) answer: Option<String>,
}

impl OwnText {
    /// What `request` says.
    pub(crate) fn of(request: &ModelRequest) -> Self {
        Self {
            instructions: Some(request.system_prompt.clone()),
            input: joined(&request.messages),
            answer: None,
        }
    }

    /// What `request` says after the conversation it goes on from, which the log has.
    pub(crate) fn beside(request: &ModelRequest) -> Self {
        let messages = &request.messages;
        let replied = messages
            .iter()
            .rposition(|message| matches!(message, Message::Assistant { .. }));
        Self {
            instructions: None,
            input: joined(&messages[replied.map_or(0, |at| at + 1)..]),
            answer: None,
        }
    }

    pub(crate) fn answered(self, answer: impl Into<String>) -> Self {
        Self {
            answer: Some(answer.into()),
            ..self
        }
    }

    /// Write it down as `req_id` in the session's folder `session`.
    ///
    /// That folder is not made: a session that was deleted meanwhile stays gone.
    pub(crate) fn keep(&self, session: &Path, req_id: &ReqId) -> io::Result<()> {
        let folder = session.join(ASIDES_DIR);
        let file = kept_at(&folder, req_id)
            .ok_or_else(|| io::Error::new(ErrorKind::InvalidInput, "its id names no file"))?;
        match DirBuilder::new().mode(0o700).create(&folder) {
            Err(error) if error.kind() != ErrorKind::AlreadyExists => return Err(error),
            _ => {}
        }
        let bytes = serde_json::to_vec_pretty(self)?;
        Replace::new(&file).synced(Sync::Not).write(&bytes)
    }
}

fn joined(messages: &[Message]) -> String {
    let texts: Vec<String> = messages.iter().map(Message::text).collect();
    texts.join("\n\n")
}

/// The name of the file of `req_id` within the session's folder.
pub(crate) fn file_of(req_id: &ReqId) -> Option<PathBuf> {
    kept_at(Path::new(ASIDES_DIR), req_id)
}

/// What was sent as `req_id`, as the session's folder `session` keeps it.
pub(crate) fn read(
    session: &Path,
    req_id: &ReqId,
) -> servo_agent_plugin_sdk::Result<Option<SentAside>> {
    let Some(file) = file_of(req_id) else {
        return Ok(None);
    };
    let wrong = |why: String| {
        servo_agent_plugin_sdk::Error::Other(format!("what was sent cannot be read: {why}"))
    };
    let text = match std::fs::read_to_string(session.join(file)) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(wrong(error.to_string())),
    };
    let kept: OwnText = serde_json::from_str(&text).map_err(|error| wrong(error.to_string()))?;
    Ok(Some(SentAside::new(
        kept.instructions,
        kept.input,
        kept.answer,
    )))
}

#[cfg(test)]
mod tests;
