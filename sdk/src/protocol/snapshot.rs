//! What the log says about a session, folded forward.
//!
//! A snapshot is derived, never stored: a resumed session, a reconnected
//! frontend, and a plugin's `TurnStart` hook all read the same fold. The types
//! live here rather than in the core because a hook receives them across the
//! plugin boundary, and plugins may depend only on this crate.

use crate::protocol::{
    ApprovalRecord, CallId, ContextOp, Event, EventPayload, Message, MsgId, QuestionRecord,
    ReapOutcome, ReasoningEffort, SessionId, Sha256Hex, TurnId, TurnReason,
};

/// What `session.created` said about the session.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct SessionInfo {
    pub session_id: SessionId,
    pub cwd: String,
    pub model: String,
    pub provider: String,
    pub api: String,
    pub executor: String,
    pub servo_version: String,
    pub system_prompt_sha256: Sha256Hex,
    pub reasoning_effort: Option<ReasoningEffort>,
}

impl SessionInfo {
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        session_id: SessionId,
        cwd: String,
        model: String,
        provider: String,
        api: String,
        executor: String,
        servo_version: String,
        system_prompt_sha256: Sha256Hex,
        reasoning_effort: Option<ReasoningEffort>,
    ) -> Self {
        Self {
            session_id,
            cwd,
            model,
            provider,
            api,
            executor,
            servo_version,
            system_prompt_sha256,
            reasoning_effort,
        }
    }
}

/// One turn, ended or in flight.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct TurnRecord {
    pub turn_id: TurnId,
    pub reason: Option<TurnReason>,
}

impl TurnRecord {
    #[must_use]
    pub fn new(turn_id: TurnId, reason: Option<TurnReason>) -> Self {
        Self { turn_id, reason }
    }
}

/// One process group a previous run left behind, as the log recorded it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct ReapedRecord {
    pub pid: u32,
    pub outcome: ReapOutcome,
    /// Why nothing was signalled, when nothing was.
    pub reason: Option<String>,
    /// The descendant session the group belonged to, when a resumed session
    /// settled it on that session's behalf; `None` for the session's own command.
    pub session_id: Option<SessionId>,
}

impl ReapedRecord {
    #[must_use]
    pub fn new(
        pid: u32,
        outcome: ReapOutcome,
        reason: Option<String>,
        session_id: Option<SessionId>,
    ) -> Self {
        Self {
            pid,
            outcome,
            reason,
            session_id,
        }
    }
}

/// One `context.edit` the log recorded, in the shape a context policy reads it.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct ContextEdit {
    pub op: ContextOp,
    pub msg_ids: Vec<MsgId>,
    /// The summary, for [`ContextOp::Summarize`] and for nothing else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

impl ContextEdit {
    #[must_use]
    pub fn new(op: ContextOp, msg_ids: Vec<MsgId>, text: Option<String>) -> Self {
        Self { op, msg_ids, text }
    }
}

/// Everything the log says, in the shape a frontend or the next request needs.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct SessionSnapshot {
    pub session: Option<SessionInfo>,
    /// The transcript a provider would be sent next.
    pub messages: Vec<Message>,
    /// The id behind each message, parallel to `messages`. A tool result has
    /// none: the log addresses it by `tool_call_id`.
    pub ids: Vec<Option<MsgId>>,
    pub turns: Vec<TurnRecord>,
    /// The id of the last message the log records, for resuming numbering.
    pub last_message_id: Option<MsgId>,
    pub warnings: Vec<String>,
    /// Model failures, as `<kind>: <message>`.
    pub model_errors: Vec<String>,
    /// One per `model.retry`, as `<kind> after attempt <n>`.
    pub retries: Vec<String>,
    /// Commands a dead process left running, and what opening the session did
    /// with them. The turn's own result says only that it was interrupted.
    pub reaped: Vec<ReapedRecord>,
    /// The `context.edit` records, in log order. They change what a context
    /// policy shows the model; `messages` stays the whole transcript.
    pub edits: Vec<ContextEdit>,
    /// Every approval the log records, in the order they were asked.
    pub approvals: Vec<ApprovalRecord>,
    /// Every owner question the log records, in the order they were asked.
    pub questions: Vec<QuestionRecord>,
}

impl SessionSnapshot {
    #[allow(clippy::too_many_arguments)]
    #[must_use]
    pub fn new(
        session: Option<SessionInfo>,
        messages: Vec<Message>,
        ids: Vec<Option<MsgId>>,
        turns: Vec<TurnRecord>,
        last_message_id: Option<MsgId>,
        warnings: Vec<String>,
        model_errors: Vec<String>,
        retries: Vec<String>,
        reaped: Vec<ReapedRecord>,
        edits: Vec<ContextEdit>,
        approvals: Vec<ApprovalRecord>,
        questions: Vec<QuestionRecord>,
    ) -> Self {
        Self {
            session,
            messages,
            ids,
            turns,
            last_message_id,
            warnings,
            model_errors,
            retries,
            reaped,
            edits,
            approvals,
            questions,
        }
    }

    /// The text of the last assistant message, if the session has one.
    #[must_use]
    pub fn last_assistant_text(&self) -> Option<String> {
        self.messages
            .iter()
            .rev()
            .find_map(|message| match message {
                Message::Assistant { .. } => Some(message.text()),
                _ => None,
            })
    }
}

/// The calls the log has a result for.
///
/// A `model.response` is committed before the calls it announced run, so this is
/// read from the whole log first: a reply cut short keeps only the calls the log
/// can pair with a result, which is what the live transcript carries forward.
///
/// A `tool.vetoed` counts. A refused call was answered with its denial, and a
/// reply cut short keeps it for the same reason it keeps a result.
#[must_use]
pub fn answered_calls<'a>(events: impl IntoIterator<Item = &'a Event>) -> Vec<CallId> {
    events
        .into_iter()
        .filter_map(|event| match &event.payload {
            EventPayload::ToolFinished { call_id, .. } => Some(call_id.clone()),
            EventPayload::ToolVetoed { call_id, .. } => Some(call_id.clone()),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests;
