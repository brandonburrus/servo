//! What a session's context holds, as a command that reports or edits it reads it.

use std::borrow::Cow;

use serde::{Deserialize, Serialize};

use crate::protocol::{ContextEdit, MsgId};

/// One message a context edit can name.
///
/// A tool result has no entry of its own: its size is counted into the assistant
/// message that made the call, which is also what an edit of that message
/// removes.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextEntry {
    pub id: MsgId,
    /// `user` or `assistant`.
    pub role: Cow<'static, str>,
    /// The text this message adds to the transcript, in bytes, with the results
    /// of its tool calls: what dropping it would take out.
    pub bytes: usize,
    /// A user message delivered into a turn that was already running. It sits
    /// inside that turn rather than opening one, so a caller that looks for where
    /// the last turn began must not stop at it.
    pub steered: bool,
}

/// What a session's context holds and how full it is, for a command that
/// reports it or edits it.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextInfo {
    /// Every message an edit can name, in transcript order.
    pub entries: Vec<ContextEntry>,
    /// The input tokens the model last reported for a request, when one has.
    pub last_input_tokens: Option<u64>,
    /// The model's context window in tokens, when the config states it.
    pub limit: Option<u64>,
    /// The summarizer model's context window in tokens, when it is known, so
    /// what that model is given can be sized to it.
    pub summarizer_limit: Option<u64>,
    /// The edits made so far, in log order.
    pub edits: Vec<ContextEdit>,
    /// Whether the model's endpoint has a prompt cache this session speaks of:
    /// false when its `caching.mode` is `none`, and for a context no session
    /// built. An edit or a compaction says what it does to that cache only when
    /// this is set.
    pub prompt_cache: bool,
    /// Whether the endpoint's last answer was a refusal to take the request for
    /// being longer than the model's window. Set when such a failure ends a
    /// turn and cleared by the next reply, so a surface can say why the meter
    /// is full even though no reply reported a count.
    pub rejected_for_length: bool,
}

#[cfg(test)]
mod tests;
