//! What the log says about a session, folded forward.
//!
//! A snapshot is derived, never stored: a resumed session, a reconnected
//! frontend, and a plugin's `TurnStart` hook all read the same fold. The types
//! live here rather than in the core because a hook receives them across the
//! plugin boundary, and plugins may depend only on this crate.

use crate::transcript::{safe, safe_string};
use crate::{
    ApprovalRecord, ContextOp, Error, Escalation, EventPayload, Message, MsgId, NetworkGrant,
    QuestionRecord, ReapOutcome, ReasoningEffort, Result, SessionId, Sha256Hex, TurnId, TurnReason,
    display_safe,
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
    /// The summary, for [`ContextOp::Summarize`], or what a pin of a plugin is for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// The plugin whose pin it sets or withdraws. Only that plugin can withdraw one, and
    /// `text` then says what the pinned messages have, for whoever tries to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
}

impl ContextEdit {
    #[must_use]
    pub fn new(op: ContextOp, msg_ids: Vec<MsgId>, text: Option<String>) -> Self {
        Self {
            op,
            msg_ids,
            text,
            owner: None,
        }
    }

    with_fields!(with_owner => owner: Option<String>);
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

    /// Add what a payload says about the session's history, which is everything here besides
    /// the session and its messages. Returns whether it says anything.
    ///
    /// A live session and every reader of a log go through this, so a context policy sees in
    /// a replay what it saw before.
    pub fn record(&mut self, payload: &EventPayload) -> bool {
        if !is_history(payload.event_type()) {
            return false;
        }
        match payload {
            EventPayload::TurnStarted { turn_id } => {
                self.turns.push(TurnRecord::new(turn_id.clone(), None));
                true
            }
            EventPayload::TurnFinished {
                turn_id, reason, ..
            } => {
                if let Some(turn) = self
                    .turns
                    .iter_mut()
                    .rev()
                    .find(|turn| turn.turn_id == *turn_id)
                {
                    turn.reason = Some(*reason);
                }
                true
            }
            EventPayload::CommandReaped {
                pid,
                outcome,
                reason,
                session_id,
            } => {
                self.reaped.push(ReapedRecord::new(
                    *pid,
                    *outcome,
                    reason.clone().map(safe_string),
                    session_id
                        .as_ref()
                        .map(|id| display_safe(id.as_str()).into_owned().into()),
                ));
                true
            }
            EventPayload::Warning { message, .. } => {
                self.warnings.push(safe_string(message.clone()));
                true
            }
            EventPayload::ContextEdit { edit } => {
                let text = edit.text.clone().map(safe_string);
                self.edits.push(
                    ContextEdit::new(edit.op, edit.msg_ids.clone(), text)
                        .with_owner(edit.owner.clone()),
                );
                true
            }
            EventPayload::ApprovalRequested {
                approval_id,
                call_id,
                detail,
                ..
            } => {
                self.approvals.push(ApprovalRecord::new(
                    approval_id.clone(),
                    call_id.clone(),
                    safe_escalation(detail.clone()),
                    None,
                ));
                true
            }
            EventPayload::ApprovalResolved {
                approval_id,
                decision,
                by,
            } => {
                if let Some(record) = self
                    .approvals
                    .iter_mut()
                    .rev()
                    .find(|record| record.approval_id == *approval_id)
                {
                    record.resolution = Some((*decision, *by));
                }
                true
            }
            EventPayload::QuestionRequested {
                question_id,
                call_id,
                question,
                title,
                choices,
                multiple,
                ..
            } => {
                self.questions.push(QuestionRecord::new(
                    question_id.clone(),
                    call_id.clone(),
                    safe_string(question.clone()),
                    title.clone().map(safe_string),
                    choices.iter().cloned().map(safe_string).collect(),
                    *multiple,
                    None,
                ));
                true
            }
            EventPayload::QuestionResolved {
                question_id,
                outcome,
                ..
            } => {
                if let Some(record) = self
                    .questions
                    .iter_mut()
                    .rev()
                    .find(|record| record.question_id == *question_id)
                {
                    record.outcome = Some(*outcome);
                }
                true
            }
            EventPayload::ModelError {
                error_kind: kind,
                message,
                ..
            } => {
                self.model_errors
                    .push(format!("{}: {}", kind.as_str(), display_safe(message)));
                true
            }
            EventPayload::ModelRetry {
                error_kind: kind,
                attempt,
                ..
            } => {
                self.retries
                    .push(format!("{} after attempt {attempt}", kind.as_str()));
                true
            }
            _ => false,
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

/// The types of the events that [`SessionSnapshot::record`] takes something from.
const HISTORY: [&str; 11] = [
    "turn.started",
    "turn.finished",
    "command.reaped",
    "session.warning",
    "model.error",
    "model.retry",
    "context.edit",
    "approval.requested",
    "approval.resolved",
    "question.requested",
    "question.resolved",
];

/// Whether [`SessionSnapshot::record`] takes something from an event of this type.
#[must_use]
pub fn is_history(event_type: &str) -> bool {
    HISTORY.contains(&event_type)
}

fn safe_escalation(mut detail: Escalation) -> Escalation {
    for denial in &mut detail.denials {
        safe(&mut denial.operation);
        safe(&mut denial.target);
    }
    if let Some(grant) = &mut detail.grant {
        for path in &mut grant.write {
            safe(path);
        }
        if let Some(NetworkGrant::Hosts(hosts)) = &mut grant.network {
            for host in hosts {
                safe(host);
            }
        }
    }
    detail
}

#[cfg(test)]
mod tests;

impl ContextEdit {
    /// Leave `ids` out of the model's view.
    #[must_use]
    pub fn drop_messages(ids: Vec<MsgId>) -> Self {
        Self {
            op: ContextOp::Drop,
            msg_ids: ids,
            text: None,
            owner: None,
        }
    }

    /// Replace `ids` in the model's view with `text`.
    #[must_use]
    pub fn summarize(ids: Vec<MsgId>, text: impl Into<String>) -> Self {
        Self {
            op: ContextOp::Summarize,
            msg_ids: ids,
            text: Some(text.into()),
            owner: None,
        }
    }

    /// Protect `ids` from a later drop or summary.
    #[must_use]
    pub fn pin(ids: Vec<MsgId>) -> Self {
        Self {
            op: ContextOp::Pin,
            msg_ids: ids,
            text: None,
            owner: None,
        }
    }

    /// Withdraw the pin on `ids`.
    #[must_use]
    pub fn unpin(ids: Vec<MsgId>) -> Self {
        Self {
            op: ContextOp::Unpin,
            msg_ids: ids,
            text: None,
            owner: None,
        }
    }

    /// Protect `ids` for `plugin`, which alone can withdraw it. `says` follows the id of a
    /// message for whoever tries to, such as `has the plan that the user approved.`
    #[must_use]
    pub fn pin_for(plugin: impl Into<String>, ids: Vec<MsgId>, says: impl Into<String>) -> Self {
        Self {
            text: Some(says.into()),
            owner: Some(plugin.into()),
            ..Self::pin(ids)
        }
    }

    /// Withdraw every pin of `plugin`.
    #[must_use]
    pub fn release_for(plugin: impl Into<String>) -> Self {
        Self {
            owner: Some(plugin.into()),
            ..Self::unpin(Vec::new())
        }
    }

    /// Refuse an edit that could not do what it says, against the messages the
    /// session holds.
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] naming the first problem: no ids, an id the session
    /// does not hold, or a summary with no text.
    pub fn check(&self, known: &[MsgId]) -> Result<()> {
        let is_release = self.op == ContextOp::Unpin && self.owner.is_some();
        if self.msg_ids.is_empty() && !is_release {
            return Err(Error::Invalid("name at least one message id".to_owned()));
        }
        if let Some(unknown) = self.msg_ids.iter().find(|id| !known.contains(id)) {
            return Err(Error::Invalid(format!(
                "{unknown} is not a message in this session"
            )));
        }
        if self.op == ContextOp::Summarize
            && self
                .text
                .as_deref()
                .is_none_or(|text| text.trim().is_empty())
        {
            return Err(Error::Invalid("a summary needs text".to_owned()));
        }
        Ok(())
    }
}
