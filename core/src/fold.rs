//! Folding the committed log back into a session.
//!
//! The log is the source of truth: a resumed session, a reconnected frontend,
//! and the next model request are all derived from it rather than from state the
//! harness kept in memory. The rules are the table in
//! `spec/tech/protocols.md`; anything the log does not answer is absent on
//! purpose rather than guessed.

use servo_agent_sdk::TextBlock;
use std::collections::BTreeMap;

use crate::provider::thinking_rule;
use servo_agent_sdk::{
    ApprovalRecord, AssistantBlock, CallId, ContentPart, ContextEdit, Escalation, Event,
    EventPayload, Message, MsgId, NetworkGrant, QuestionRecord, ReapedRecord, ReasoningEcho,
    ReasoningField, SessionSnapshot, TurnRecord, display_safe,
};

pub use servo_agent_sdk::tool_result_text;
#[allow(unused_imports)]
pub(crate) use servo_agent_sdk::{neutralised, safe_string, shell_message_text};

/// One message an edit can name, with what it adds to the transcript.
pub(crate) struct Sized {
    pub(crate) id: MsgId,
    /// `user`, `outside`, `developer`, `report`, or `assistant`.
    pub(crate) role: &'static str,
    /// The text the message adds, in bytes, with the reasoning sent back with it and
    /// the results of its tool calls.
    pub(crate) bytes: usize,
    /// Whether it is an assistant message that called tools.
    pub(crate) tool_calls: bool,
}

/// The length of [`Message::text`] without building it: sizing runs at every tool
/// call, and building the text would copy the whole transcript to count it.
fn text_len(message: &Message) -> usize {
    match message {
        Message::User { content, .. }
        | Message::Outside { content, .. }
        | Message::Tool { content, .. } => content
            .iter()
            .map(|part| match part {
                ContentPart::Text { text } => text.len(),
                _ => 0,
            })
            .sum(),
        Message::Developer { content } | Message::Report { content } => content.len(),
        Message::Assistant { blocks, .. } => blocks
            .iter()
            .map(|block| match block {
                AssistantBlock::Text(TextBlock { text, .. }) => text.len(),
                _ => 0,
            })
            .sum(),
        _ => 0,
    }
}

/// How much of what `message` thought goes back to the model with it, in bytes, on an
/// endpoint of `api` that takes it as `echo`. The encoder decides what goes back, and
/// this says how long that is, so the two change together.
///
/// An API with a thinking rule of its own takes no echo. Its thoughts count as going
/// back even when the rule leaves one out: which ones go is known only once a request
/// is built, and sizing runs at every tool call.
pub(crate) fn echoed_len(message: &Message, api: &str, echo: ReasoningEcho) -> usize {
    let Message::Assistant {
        blocks,
        reasoning_details,
        reasoning_field,
        ..
    } = message
    else {
        return 0;
    };
    let thought = || {
        blocks
            .iter()
            .map(|block| match block {
                AssistantBlock::Reasoning(thought) => thought.text.len(),
                _ => 0,
            })
            .sum()
    };
    if thinking_rule(api).is_some() {
        return match reasoning_field {
            Some(ReasoningField::Native) => thought(),
            _ => 0,
        };
    }
    match echo {
        ReasoningEcho::ReasoningContent | ReasoningEcho::Reasoning => thought(),
        ReasoningEcho::ReasoningDetails => {
            reasoning_details.iter().flatten().map(strings_len).sum()
        }
        ReasoningEcho::None => 0,
        _ if reasoning_field.is_none() => thought(),
        _ => 0,
    }
}

/// The text in `value`, in bytes, without the JSON around it, which no size counts.
fn strings_len(value: &serde_json::Value) -> usize {
    match value {
        serde_json::Value::String(text) => text.len(),
        serde_json::Value::Array(items) => items.iter().map(strings_len).sum(),
        serde_json::Value::Object(fields) => fields.values().map(strings_len).sum(),
        _ => 0,
    }
}

/// The messages an edit can name, in transcript order, and what each adds.
///
/// `messages` pairs each message with the id the log addresses it by. A tool result
/// has none, and neither has a message the log does not hold, so neither gets an
/// entry. A tool result is counted into the assistant message that made its call,
/// which is also what an edit of that message removes, and so is the reasoning that
/// goes back with it on an endpoint of `api` that takes it as `echo`.
///
/// This is the one rule for what a message costs: `context` reports it to the model
/// and `/inspect` shows it to a person, and two copies of it would drift.
pub(crate) fn sized<'a>(
    messages: impl IntoIterator<Item = (Option<&'a MsgId>, &'a Message)>,
    api: &str,
    echo: ReasoningEcho,
) -> Vec<Sized> {
    let mut sizes: Vec<Sized> = Vec::new();
    let mut owners: BTreeMap<&CallId, usize> = BTreeMap::new();
    for (id, message) in messages {
        if let Message::Tool { tool_call_id, .. } = message {
            if let Some(owner) = owners.get(tool_call_id) {
                sizes[*owner].bytes += text_len(message);
            }
            continue;
        }
        let Some(id) = id else {
            continue;
        };
        let mut tool_calls = false;
        let (role, bytes) = match message {
            Message::User { .. } => ("user", text_len(message)),
            Message::Outside { .. } => ("outside", text_len(message)),
            Message::Developer { .. } => ("developer", text_len(message)),
            Message::Report { .. } => ("report", text_len(message)),
            Message::Assistant { blocks, .. } => {
                let mut arguments = 0;
                for block in blocks {
                    if let AssistantBlock::ToolCall(call) = block {
                        owners.insert(&call.call_id, sizes.len());
                        arguments += call.arguments_raw.len();
                        tool_calls = true;
                    }
                }
                (
                    "assistant",
                    text_len(message) + echoed_len(message, api, echo) + arguments,
                )
            }
            Message::Tool { .. } => continue,
            _ => ("unknown", 0),
        };
        sizes.push(Sized {
            id: id.clone(),
            role,
            bytes,
            tool_calls,
        });
    }
    sizes
}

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
                turn.reason = Some(*reason);
            }
        }
        EventPayload::CommandReaped {
            pid,
            outcome,
            reason,
            session_id,
        } => snapshot.reaped.push(ReapedRecord::new(
            *pid,
            *outcome,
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
            ..
        } => snapshot.questions.push(QuestionRecord::new(
            question_id.clone(),
            call_id.clone(),
            safe_string(question.clone()),
            title.clone().map(safe_string),
            choices.iter().cloned().map(safe_string).collect(),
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
                record.outcome = Some(*outcome);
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
