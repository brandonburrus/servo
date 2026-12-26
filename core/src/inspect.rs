//! The session as the log holds it: every committed message with what it cost, what it
//! ran, and the records it was written from.
//!
//! This is what a surface shows when a person wants to see a session as it is stored
//! and not as it reads. It is built from the committed events alone, so it answers while
//! a turn runs and shows the same session after a resume; the lines behind the events
//! are read from the log on disk, verbatim, because a record re-serialized from what was
//! parsed is not guaranteed to be the record that was written.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use servo_agent_sdk::{
    ApprovalId, AssistantBlock, CallId, Event, EventPayload, InspectedMessage, Inspection,
    InvocationId, MsgId, PermissionId, StoredRecord,
};

use crate::events::Fanout;
use crate::fold::{fold, sized};
use crate::prompt::estimate_tokens;
use crate::store::raw_records;

/// What the session committed, with the lines behind it read from the log on disk.
///
/// The events are the fanout's own, so what is listed is what the session has
/// committed this instant, and a record is read from disk only for a message that is
/// listed. A log that cannot be read leaves every record without its line and says why
/// once, on the inspection, rather than failing the view of messages it can still show.
pub(crate) async fn inspect_fanout(fanout: &Fanout) -> Inspection {
    let mut inspection = inspect(&fanout.committed());
    let wanted = seqs(&inspection);
    if wanted.is_empty() {
        return inspection;
    }
    let Some(path) = fanout.log().map(Path::to_path_buf) else {
        inspection.unread = Some("this session keeps no log on disk".to_owned());
        return inspection;
    };
    // A log can be long and the read is blocking, so it is not done on the task that
    // answers a surface that is drawing.
    match tokio::task::spawn_blocking(move || raw_records(&path, &wanted)).await {
        Ok(Ok(raw)) => {
            attach(&mut inspection, &raw.lines);
            inspection.unread = damage(&raw.damaged);
        }
        Ok(Err(error)) => inspection.unread = Some(error.to_string()),
        Err(error) => inspection.unread = Some(format!("the log could not be read: {error}")),
    }
    inspection
}

/// What to tell a person about lines of the log that are not records, or nothing when
/// there are none. The first few are named: a log damaged in many places says so, and
/// the person is not handed a page of line numbers.
fn damage(damaged: &[usize]) -> Option<String> {
    const NAMED: usize = 5;
    let (first, rest) = damaged.split_at(damaged.len().min(NAMED));
    let numbers = first
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    let more = match rest.len() {
        0 => String::new(),
        left => format!(" and {left} more"),
    };
    match damaged.len() {
        0 => None,
        1 => Some(format!(
            "line {numbers} of the log is not a record, so a record may be missing or misread"
        )),
        _ => Some(format!(
            "lines {numbers}{more} of the log are not records, so records may be missing or misread"
        )),
    }
}

/// The messages `events` committed, each with the records about it, and no line of the
/// log attached yet.
///
/// What is listed is what the transcript holds: a message the fold dropped is not here,
/// and the records of its calls are not attributed to anyone.
pub(crate) fn inspect(events: &[Event]) -> Inspection {
    let snapshot = fold(events.iter().cloned());
    // The endpoint that was last asked says how much of the reasoning is sent back.
    let (api, echo) = events
        .iter()
        .rev()
        .find_map(|event| match &event.payload {
            EventPayload::ModelRequest { api, dialect, .. } => {
                Some((api.as_str(), dialect.reasoning_echo))
            }
            _ => None,
        })
        .unwrap_or_default();
    let held: HashMap<MsgId, (&'static str, usize)> = sized(
        snapshot
            .messages
            .iter()
            .enumerate()
            .map(|(at, message)| (snapshot.ids.get(at).and_then(Option::as_ref), message)),
        api,
        echo,
    )
    .into_iter()
    .map(|size| (size.id, (size.role, size.bytes)))
    .collect();

    let mut ledger = Ledger::default();
    for event in events {
        let Some(seq) = event.seq() else {
            continue;
        };
        match &event.payload {
            EventPayload::UserMessage { msg_id, .. }
            | EventPayload::OutsideMessage { msg_id, .. }
            | EventPayload::DeveloperMessage { msg_id, .. }
            | EventPayload::AgentReport { msg_id, .. } => {
                ledger.open(&held, msg_id, event, seq);
            }
            EventPayload::ShellFinished {
                msg_id, command, ..
            } => {
                if let Some(position) = ledger.open(&held, msg_id, event, seq) {
                    ledger.messages[position].commands.push(command.clone());
                }
            }
            EventPayload::ModelResponse { msg_id, blocks, .. } => {
                if let Some(position) = ledger.open(&held, msg_id, event, seq) {
                    for block in blocks {
                        if let AssistantBlock::ToolCall(call) = block {
                            ledger.calls.insert(call.call_id.clone(), position);
                        }
                    }
                }
            }
            EventPayload::ToolStarted {
                call_id, command, ..
            } => {
                if let Some(&position) = ledger.calls.get(call_id) {
                    ledger.messages[position].commands.push(command.clone());
                    ledger.note(position, event, seq);
                }
            }
            EventPayload::ToolFinished { call_id, .. }
            | EventPayload::ToolVetoed { call_id, .. } => {
                if let Some(&position) = ledger.calls.get(call_id) {
                    ledger.note(position, event, seq);
                }
            }
            EventPayload::CommandInvoked {
                call_id: Some(call_id),
                invocation_id,
                ..
            } => {
                if let Some(&position) = ledger.calls.get(call_id) {
                    ledger.invocations.insert(invocation_id.clone(), position);
                    ledger.note(position, event, seq);
                }
            }
            EventPayload::CommandFinished { invocation_id, .. } => {
                if let Some(&position) = ledger.invocations.get(invocation_id) {
                    ledger.note(position, event, seq);
                }
            }
            EventPayload::ApprovalRequested {
                approval_id,
                call_id,
                ..
            } => {
                if let Some(&position) = ledger.calls.get(call_id) {
                    ledger.approvals.insert(approval_id.clone(), position);
                    ledger.note(position, event, seq);
                }
            }
            EventPayload::ApprovalResolved { approval_id, .. } => {
                if let Some(&position) = ledger.approvals.get(approval_id) {
                    ledger.note(position, event, seq);
                }
            }
            EventPayload::PermissionRequested {
                permission_id,
                call_id: Some(call_id),
                ..
            } => {
                if let Some(&position) = ledger.calls.get(call_id) {
                    ledger.permissions.insert(permission_id.clone(), position);
                    ledger.note(position, event, seq);
                }
            }
            EventPayload::PermissionResolved { permission_id, .. } => {
                if let Some(&position) = ledger.permissions.get(permission_id) {
                    ledger.note(position, event, seq);
                }
            }
            EventPayload::ContextEdit { edit } => {
                // One record per message, however many times the edit names it.
                let named: BTreeSet<usize> = edit
                    .msg_ids
                    .iter()
                    .filter_map(|id| ledger.at.get(id).copied())
                    .collect();
                for position in named {
                    ledger.note(position, event, seq);
                }
            }
            _ => {}
        }
    }
    let mut inspection = Inspection::default();
    inspection.messages = ledger.messages;
    inspection
}

/// Where each record went, as the events are read in log order.
#[derive(Default)]
struct Ledger {
    messages: Vec<InspectedMessage>,
    /// The position of each listed message.
    at: HashMap<MsgId, usize>,
    /// The message that made each call, which its start, its end, the commands it
    /// invoked and the approvals it asked for are all about.
    calls: HashMap<CallId, usize>,
    invocations: HashMap<InvocationId, usize>,
    approvals: HashMap<ApprovalId, usize>,
    permissions: HashMap<PermissionId, usize>,
}

impl Ledger {
    /// List the message `event` wrote, when the transcript holds it, and return where.
    fn open(
        &mut self,
        held: &HashMap<MsgId, (&'static str, usize)>,
        msg_id: &MsgId,
        event: &Event,
        seq: u64,
    ) -> Option<usize> {
        let (role, bytes) = *held.get(msg_id)?;
        let mut message = InspectedMessage::new(msg_id.clone(), role, seq, kind_of(event));
        message.bytes = bytes;
        message.tokens = estimate_tokens(bytes);
        self.messages.push(message);
        let position = self.messages.len() - 1;
        self.at.insert(msg_id.clone(), position);
        self.note(position, event, seq);
        Some(position)
    }

    /// Record that `event` is about the message at `position`.
    fn note(&mut self, position: usize, event: &Event, seq: u64) {
        self.messages[position]
            .records
            .push(StoredRecord::new(seq, kind_of(event), None));
    }
}

/// The type an event is stored under, which is the tag of its payload.
fn kind_of(event: &Event) -> String {
    serde_json::to_value(&event.payload)
        .ok()
        .and_then(|value| value.get("type")?.as_str().map(str::to_owned))
        // Never a blank: a record with no type to show says it has none.
        .unwrap_or_else(|| "unknown".to_owned())
}

/// Every record the inspection lists, which is the set of lines to read.
fn seqs(inspection: &Inspection) -> BTreeSet<u64> {
    inspection
        .messages
        .iter()
        .flat_map(|message| message.records.iter().map(|record| record.seq))
        .collect()
}

/// Give each record the line the log holds for it. A seq the log had no line for
/// stays without one, which is how a surface knows to say so.
fn attach(inspection: &mut Inspection, lines: &BTreeMap<u64, std::sync::Arc<str>>) {
    for record in inspection
        .messages
        .iter_mut()
        .flat_map(|message| message.records.iter_mut())
    {
        record.json = lines.get(&record.seq).cloned();
    }
}

#[cfg(test)]
mod tests;
