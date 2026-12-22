//! Folding the committed log back into a session.
//!
//! The log is the source of truth: a resumed session, a reconnected frontend,
//! and the next model request are all derived from it rather than from state the
//! harness kept in memory. The rules are the table in
//! `spec/tech/protocols.md`; anything the log does not answer is absent on
//! purpose rather than guessed.

use servo_agent_sdk::{
    ApprovalRecord, ContextEdit, Escalation, Event, EventPayload, NetworkGrant, QuestionRecord,
    ReapedRecord, SessionSnapshot, TurnRecord, display_safe,
};

pub use servo_agent_sdk::tool_result_text;
#[allow(unused_imports)]
pub(crate) use servo_agent_sdk::{neutralised, safe_string, shell_message_text};

fn safe_escalation(mut detail: Escalation) -> Escalation {
    for denial in &mut detail.denials {
        if let std::borrow::Cow::Owned(clean) = display_safe(&denial.operation) {
            denial.operation = clean;
        }
        if let std::borrow::Cow::Owned(clean) = display_safe(&denial.target) {
            denial.target = clean;
        }
    }
    if let Some(grant) = &mut detail.grant {
        for path in &mut grant.write {
            if let std::borrow::Cow::Owned(clean) = display_safe(path) {
                *path = clean;
            }
        }
        if let Some(NetworkGrant::Hosts(hosts)) = &mut grant.network {
            for host in hosts {
                if let std::borrow::Cow::Owned(clean) = display_safe(host) {
                    *host = clean;
                }
            }
        }
    }
    detail
}

/// Fold the committed log into a snapshot.
///
/// The rules live in the SDK's [`servo_agent_sdk::Transcript`], the same
/// reducer a live session and every frontend use; this wrapper only keeps the
/// core's existing signature.
#[must_use]
pub fn fold(events: impl IntoIterator<Item = Event>) -> SessionSnapshot {
    servo_agent_sdk::Transcript::from_events(events).into_snapshot()
}

pub(crate) fn is_history(payload: &EventPayload) -> bool {
    matches!(
        payload,
        EventPayload::TurnStarted { .. }
            | EventPayload::TurnFinished { .. }
            | EventPayload::CommandReaped { .. }
            | EventPayload::Warning { .. }
            | EventPayload::ModelError { .. }
            | EventPayload::ModelRetry { .. }
            | EventPayload::ContextEdit { .. }
            | EventPayload::ApprovalRequested { .. }
            | EventPayload::ApprovalResolved { .. }
            | EventPayload::QuestionRequested { .. }
            | EventPayload::QuestionResolved { .. }
    )
}

/// Add what `payload` says about the session's history, which is everything a
/// snapshot holds besides the session's identity and transcript.
///
/// Shared by [`fold`] and the live session, so a context policy sees the history
/// a reader of the log would.
pub(crate) fn record(snapshot: &mut SessionSnapshot, payload: impl Into<EventPayload>) {
    let payload = payload.into();
    record_ref(snapshot, &payload);
}

/// Add what `payload` says about the session's history, borrowing it.
pub(crate) fn record_ref(snapshot: &mut SessionSnapshot, payload: &EventPayload) {
    match payload {
        EventPayload::TurnStarted { turn_id } => {
            snapshot.turns.push(TurnRecord::new(turn_id.clone(), None));
        }
        EventPayload::TurnFinished {
            turn_id, reason, ..
        } => {
            if let Some(turn) = snapshot
                .turns
                .iter_mut()
                .rev()
                .find(|turn| turn.turn_id == *turn_id)
            {
                turn.reason = Some(reason.clone());
            }
        }
        EventPayload::CommandReaped {
            pid,
            outcome,
            reason,
            session_id,
        } => snapshot.reaped.push(ReapedRecord::new(
            *pid,
            outcome.clone(),
            reason.as_ref().map(|reason| safe_string(reason.clone())),
            session_id
                .as_ref()
                .map(|id| display_safe(id.as_str()).into_owned().into()),
        )),
        EventPayload::Warning { message, .. } => {
            snapshot.warnings.push(safe_string(message.clone()));
        }
        EventPayload::ContextEdit { edit } => {
            snapshot.edits.push(ContextEdit::new(
                edit.op,
                edit.msg_ids.clone(),
                edit.text.as_ref().map(|text| safe_string(text.clone())),
            ));
        }
        EventPayload::ApprovalRequested {
            approval_id,
            call_id,
            detail,
            ..
        } => snapshot.approvals.push(ApprovalRecord::new(
            approval_id.clone(),
            call_id.clone(),
            safe_escalation(detail.clone()),
            None,
        )),
        EventPayload::ApprovalResolved {
            approval_id,
            decision,
            by,
        } => {
            if let Some(record) = snapshot
                .approvals
                .iter_mut()
                .rev()
                .find(|record| record.approval_id == *approval_id)
            {
                record.resolution = Some((*decision, *by));
            }
        }
        EventPayload::QuestionRequested {
            question_id,
            call_id,
            question,
            title,
            choices,
            multiple,
        } => snapshot.questions.push(QuestionRecord::new(
            question_id.clone(),
            call_id.clone(),
            question.clone(),
            title.clone(),
            choices.clone(),
            *multiple,
            None,
        )),
        EventPayload::QuestionResolved {
            question_id,
            outcome,
        } => {
            if let Some(record) = snapshot
                .questions
                .iter_mut()
                .rev()
                .find(|record| record.question_id == *question_id)
            {
                record.outcome = Some(outcome.clone());
            }
        }
        EventPayload::ModelError {
            error_kind: kind,
            message,
            ..
        } => {
            snapshot
                .model_errors
                .push(format!("{}: {}", kind.as_str(), display_safe(message)));
        }
        EventPayload::ModelRetry {
            error_kind: kind,
            attempt,
            ..
        } => snapshot
            .retries
            .push(format!("{} after attempt {attempt}", kind.as_str())),
        _ => {}
    }
}

#[cfg(test)]
mod tests;
