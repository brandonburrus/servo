//! The session as the log holds it: every committed message with what it cost, what it
//! ran, and the records it was written from.
//!
//! This is what a surface shows when a person wants to see a session as it is stored
//! and not as it reads. It is built from the committed events alone, so it answers while
//! a turn runs and shows the same session after a resume; the lines behind the events
//! are read from the log on disk, verbatim, because a record re-serialized from what was
//! parsed is not guaranteed to be the record that was written.

use std::borrow::Borrow;
use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::Arc;

use servo_agent_plugin_sdk::{
    ApprovalId, AssistantBlock, CallId, EVENTS_FILE, Event, EventPayload, InspectedAgent,
    InspectedMessage, Inspection, InvocationId, MsgId, PermissionId, SessionId, StoredRecord,
    Transcript,
};

use crate::events::Fanout;
use crate::fold::sized;
use crate::prompt::estimate_tokens;
use crate::store::{SessionStore, StoreError, raw_records};

mod steps;

/// What the session committed, with the lines behind it read from the log on disk, and
/// what each agent below it did.
///
/// The events are the fanout's own, so what is listed is what the session has
/// committed this instant. A log that cannot be read leaves every record without its line
/// and says why once, on the inspection, rather than failing the view of messages it can
/// still show.
pub(crate) async fn inspect_fanout(fanout: &Fanout) -> Inspection {
    let events = shared(fanout.committed());
    let path = fanout.log().map(Path::to_path_buf);
    // A log can be long, there can be one for each agent, and the reads are blocking, so it
    // is not done on the task that answers a surface that is drawing.
    match tokio::task::spawn_blocking(move || inspect_log(&events, path.as_deref())).await {
        Ok(inspection) => inspection,
        Err(error) => {
            let mut inspection = Inspection::default();
            inspection.unread = Some(format!("the log could not be read: {error}"));
            inspection
        }
    }
}

/// What the session `id` of `store` committed, with the lines behind it and what each agent
/// below it did. It only reads.
pub(crate) fn inspect_stored(
    store: &SessionStore,
    id: &SessionId,
) -> Result<Inspection, StoreError> {
    let log = store.dir(id)?.join(EVENTS_FILE);
    let events = shared(store.committed(id)?);
    if events.is_empty() {
        return Err(StoreError::NotFound(id.clone()));
    }
    Ok(inspect_log(&events, Some(&log)))
}

/// `events` as the one list that everything read from them shares, so that a log is held
/// once however many steps show it.
fn shared(events: Vec<Event>) -> Arc<[Arc<Event>]> {
    events.into_iter().map(Arc::new).collect()
}

/// `events` taken apart, with the lines of the log at `path`.
fn inspect_log(events: &Arc<[Arc<Event>]>, path: Option<&Path>) -> Inspection {
    let mut inspection = inspect(events);
    if events.is_empty() {
        return inspection;
    }
    let (lines, unread) = match path {
        Some(path) => lines_of(path, events),
        None => (
            steps::Lines::new(),
            Some("this session keeps no log on disk".to_owned()),
        ),
    };
    inspection.unread = unread;
    attach(&mut inspection, &lines);
    let dir = path.and_then(Path::parent);
    let log = steps::Log {
        events,
        lines: &lines,
        dir,
    };
    inspection.steps = log.steps(&mut inspection.agents, None);
    inspection.sent = log.sent();
    if let Some(dir) = dir {
        read_agents(&mut inspection.agents, dir);
    }
    inspection
}

/// Read the log of each of `agents`, and of the ones those started, which are added.
///
/// `dir` is the directory of the session at the top. Every session it started has one
/// beside it.
fn read_agents(agents: &mut Vec<InspectedAgent>, dir: &Path) {
    let Some(root) = dir.parent() else {
        return;
    };
    let store = SessionStore::at(root);
    let mut seen: Vec<SessionId> = dir
        .file_name()
        .and_then(|name| name.to_str())
        .map(SessionId::from)
        .into_iter()
        .collect();
    let mut at = 0;
    while at < agents.len() {
        if let Some(session) = steps::next(&agents[at], &seen) {
            seen.push(session.clone());
            read_agent(agents, at, &store, &session);
        }
        at += 1;
    }
}

fn read_agent(
    agents: &mut Vec<InspectedAgent>,
    at: usize,
    store: &SessionStore,
    session: &SessionId,
) {
    let read = store
        .dir(session)
        .and_then(|dir| Ok((dir, shared(store.committed(session)?))));
    let (dir, events) = match read {
        Ok(read) => read,
        Err(error) => {
            agents[at].unread = Some(error.to_string());
            return;
        }
    };
    if events.is_empty() {
        // One that waits for a slot, or whose folder is gone.
        agents[at].unread = Some("there is no log of it".to_owned());
        return;
    }
    let (lines, unread) = lines_of(&dir.join(EVENTS_FILE), &events);
    let log = steps::Log {
        events: &events,
        lines: &lines,
        dir: Some(&dir),
    };
    let steps = log.steps(agents, Some(at));
    agents[at].steps = steps;
    agents[at].unread = unread;
    agents[at].sent = log.sent();
}

/// The line of each of `events` in the log at `path`, and what is wrong with it.
fn lines_of(path: &Path, events: &[Arc<Event>]) -> (steps::Lines, Option<String>) {
    let wanted = events.iter().filter_map(|event| event.seq()).collect();
    match raw_records(path, &wanted) {
        Ok(raw) => (raw.lines, damage(&raw.damaged)),
        Err(error) => (steps::Lines::new(), Some(error.to_string())),
    }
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
pub(crate) fn inspect<E: Borrow<Event>>(events: &[E]) -> Inspection {
    let held = sizes(events);

    let mut ledger = Ledger::default();
    for event in events.iter().map(Borrow::borrow) {
        let Some(seq) = event.seq() else {
            continue;
        };
        match &event.payload {
            EventPayload::UserMessage { msg_id, .. }
            | EventPayload::OutsideMessage { msg_id, .. }
            | EventPayload::DeveloperMessage { msg_id, .. }
            | EventPayload::AgentReport { msg_id, .. }
            | EventPayload::QuestionAnswered { msg_id, .. }
            | EventPayload::HookContext { msg_id, .. }
            | EventPayload::AgentDirections { msg_id, .. } => {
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

/// What each message the transcript holds adds to a request: its role, and how many bytes.
fn sizes<E: Borrow<Event>>(events: &[E]) -> HashMap<MsgId, (&'static str, usize)> {
    let snapshot = Transcript::from_events_ref(events.iter().map(Borrow::borrow)).into_snapshot();
    // The endpoint that was last asked says how much of the reasoning is sent back.
    let (api, echo) = events
        .iter()
        .rev()
        .find_map(|event| match &event.borrow().payload {
            EventPayload::ModelRequest { api, dialect, .. } => {
                Some((api.as_str(), dialect.reasoning_echo))
            }
            _ => None,
        })
        .unwrap_or_default();
    sized(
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
    .collect()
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
        let mut message =
            InspectedMessage::new(msg_id.clone(), role, seq, event.payload.event_type());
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
        self.messages[position].records.push(StoredRecord::new(
            seq,
            event.payload.event_type(),
            None,
        ));
    }
}

/// Give each record the line the log holds for it. A seq the log had no line for
/// stays without one, which is how a surface knows to say so.
fn attach(inspection: &mut Inspection, lines: &steps::Lines) {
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
