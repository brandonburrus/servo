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
    ApprovalId, CallId, Event, EventPayload, InspectedMessage, Inspection, InvocationId, MsgId,
    StoredRecord,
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
    let held: HashMap<MsgId, (&'static str, usize)> = sized(
        snapshot
            .messages
            .iter()
            .enumerate()
            .map(|(at, message)| (snapshot.ids.get(at).and_then(Option::as_ref), message)),
    )
    .into_iter()
    .map(|size| (size.id, (size.role, size.bytes)))
    .collect();

    let mut ledger = Ledger::default();
    for event in events {
        let Some(seq) = event.seq else {
            continue;
        };
        match &event.payload {
            EventPayload::UserMessage { msg_id, .. }
            | EventPayload::DeveloperMessage { msg_id, .. } => {
                ledger.open(&held, msg_id, event, seq);
            }
            EventPayload::ShellFinished {
                msg_id, command, ..
            } => {
                if let Some(position) = ledger.open(&held, msg_id, event, seq) {
                    ledger.messages[position].commands.push(command.clone());
                }
            }
            EventPayload::ModelResponse {
                msg_id, tool_calls, ..
            } => {
                if let Some(position) = ledger.open(&held, msg_id, event, seq) {
                    for call in tool_calls {
                        ledger.calls.insert(call.call_id.clone(), position);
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
            EventPayload::ContextEdit { msg_ids, .. } => {
                // One record per message, however many times the edit names it.
                let named: BTreeSet<usize> = msg_ids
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
mod tests {
    use std::sync::Arc;

    use servo_agent_sdk::{
        ApprovalBy, ApprovalDecision, BlobRef, ContentPart, ContextOp, Escalation, FinishReason,
        ReqId, ToolCall, TurnId, TurnReason, Usage,
    };

    use super::*;
    use crate::DiscardEvents;

    fn committed(seq: u64, payload: EventPayload) -> Event {
        Event::committed(seq, "2026-12-09T10:00:00.000Z", payload)
    }

    fn user(msg_id: &str, text: &str) -> EventPayload {
        EventPayload::UserMessage {
            msg_id: MsgId::from(msg_id),
            content: vec![ContentPart::Text {
                text: text.to_owned(),
            }],
            steered: false,
        }
    }

    fn call(call_id: &str) -> ToolCall {
        ToolCall {
            call_id: CallId::from(call_id),
            name: "bash".to_owned(),
            arguments_raw: r#"{"command":"ls","description":"list"}"#.to_owned(),
        }
    }

    fn response(msg_id: &str, text: &str, calls: Vec<ToolCall>, interrupted: bool) -> EventPayload {
        EventPayload::ModelResponse {
            req_id: ReqId::from("req_1"),
            msg_id: MsgId::from(msg_id),
            reasoning: None,
            text: text.to_owned(),
            tool_calls: calls,
            finish_reason: FinishReason::new(FinishReason::STOP),
            usage: Usage::default(),
            latency_ms: 5,
            thought_ms: None,
            raw_blob: BlobRef::new("sha256:raw"),
            interrupted,
            reasoning_details: None,
            reasoning_field: None,
            served: None,
        }
    }

    fn started(call_id: &str, command: &str) -> EventPayload {
        EventPayload::ToolStarted {
            call_id: CallId::from(call_id),
            description: "run it".to_owned(),
            command: command.to_owned(),
            timeout_s: 30,
            shell: None,
        }
    }

    fn finished(call_id: &str) -> EventPayload {
        EventPayload::ToolFinished {
            call_id: CallId::from(call_id),
            exit_code: Some(0),
            signal: None,
            timed_out: false,
            interrupted: false,
            shell_reset: false,
            cwd: None,
            duration_ms: 12,
            output_inline: "a.txt".to_owned(),
            output_path: None,
            output_bytes: 5,
            output_lines: 1,
            binary: false,
        }
    }

    fn kinds(message: &InspectedMessage) -> Vec<(u64, &str)> {
        message
            .records
            .iter()
            .map(|record| (record.seq, record.kind.as_str()))
            .collect()
    }

    /// A turn lists the person's message and the model's, each from the record that
    /// wrote it, and the model's carries its calls, what they ran, and what it cost.
    #[test]
    fn a_turn_lists_each_message_with_what_it_ran_and_the_records_about_it() {
        let events = vec![
            committed(1, user("msg_1", "list the tree")),
            committed(
                2,
                EventPayload::TurnStarted {
                    turn_id: TurnId::from("turn_1"),
                },
            ),
            committed(
                3,
                response(
                    "msg_2",
                    "checking",
                    vec![call("call_1"), call("call_2")],
                    false,
                ),
            ),
            committed(4, started("call_1", "ls -la")),
            committed(5, finished("call_1")),
            committed(6, started("call_2", "cargo test")),
            committed(7, finished("call_2")),
            committed(8, response("msg_3", "done", Vec::new(), false)),
        ];
        let inspection = inspect(&events);
        assert_eq!(inspection.unread, None);
        let ids: Vec<&str> = inspection
            .messages
            .iter()
            .map(|message| message.id.as_str())
            .collect();
        assert_eq!(ids, ["msg_1", "msg_2", "msg_3"]);

        let [first, second, third] = &inspection.messages[..] else {
            panic!("three messages");
        };
        assert_eq!(
            (first.role.as_str(), first.seq, first.kind.as_str()),
            ("user", 1, "user.message")
        );
        assert_eq!(first.bytes, "list the tree".len());
        assert_eq!(first.tokens, estimate_tokens(first.bytes));
        assert!(first.commands.is_empty());
        assert_eq!(kinds(first), [(1, "user.message")]);

        assert_eq!(
            (second.role.as_str(), second.seq, second.kind.as_str()),
            ("assistant", 3, "model.response")
        );
        assert_eq!(second.commands, ["ls -la", "cargo test"]);
        assert_eq!(
            kinds(second),
            [
                (3, "model.response"),
                (4, "tool.started"),
                (5, "tool.finished"),
                (6, "tool.started"),
                (7, "tool.finished"),
            ],
            "its calls are read in the order they ran"
        );
        // Its text, its calls' arguments and their results: more than its text alone.
        assert!(second.bytes > "checking".len(), "{} bytes", second.bytes);
        assert!(second.bytes > first.bytes);
        assert_eq!(kinds(third), [(8, "model.response")]);
        assert!(third.commands.is_empty());
    }

    /// A refused call has a record and no command: it never ran.
    #[test]
    fn a_vetoed_call_has_its_record_and_ran_nothing() {
        let events = vec![
            committed(1, user("msg_1", "delete it")),
            committed(2, response("msg_2", "", vec![call("call_1")], false)),
            committed(
                3,
                EventPayload::ToolVetoed {
                    call_id: CallId::from("call_1"),
                    plugin: "guard".to_owned(),
                    reason: "no".to_owned(),
                },
            ),
        ];
        let inspection = inspect(&events);
        let message = &inspection.messages[1];
        assert!(message.commands.is_empty());
        assert_eq!(kinds(message), [(2, "model.response"), (3, "tool.vetoed")]);
    }

    /// A command a call invoked, and the approval it asked for, are about the message
    /// that made the call, from the request to the decision.
    #[test]
    fn invocations_and_approvals_belong_to_the_message_that_made_the_call() {
        let events = vec![
            committed(1, user("msg_1", "go")),
            committed(2, response("msg_2", "", vec![call("call_1")], false)),
            committed(3, started("call_1", "servo skill load x")),
            committed(
                4,
                EventPayload::CommandInvoked {
                    call_id: Some(CallId::from("call_1")),
                    invocation_id: InvocationId::from("inv_1"),
                    name: "skill".to_owned(),
                    argv: vec!["load".to_owned()],
                },
            ),
            committed(
                5,
                EventPayload::ApprovalRequested {
                    approval_id: ApprovalId::from("apr_1"),
                    call_id: CallId::from("call_1"),
                    kind: servo_agent_sdk::ESCALATION_KIND.to_owned(),
                    detail: Escalation {
                        exit_code: Some(1),
                        denials: Vec::new(),
                        grant: None,
                    },
                },
            ),
            committed(
                6,
                EventPayload::ApprovalResolved {
                    approval_id: ApprovalId::from("apr_1"),
                    decision: ApprovalDecision::Deny,
                    by: ApprovalBy::User,
                },
            ),
            committed(
                7,
                EventPayload::CommandFinished {
                    invocation_id: InvocationId::from("inv_1"),
                    exit_code: 0,
                    duration_ms: 3,
                },
            ),
            committed(8, finished("call_1")),
            // An invocation no bash call hosted is about no message.
            committed(
                9,
                EventPayload::CommandInvoked {
                    call_id: None,
                    invocation_id: InvocationId::from("inv_2"),
                    name: "x".to_owned(),
                    argv: Vec::new(),
                },
            ),
            committed(
                10,
                EventPayload::CommandFinished {
                    invocation_id: InvocationId::from("inv_2"),
                    exit_code: 0,
                    duration_ms: 1,
                },
            ),
        ];
        let inspection = inspect(&events);
        assert_eq!(
            kinds(&inspection.messages[1]),
            [
                (2, "model.response"),
                (3, "tool.started"),
                (4, "command.invoked"),
                (5, "approval.requested"),
                (6, "approval.resolved"),
                (7, "command.finished"),
                (8, "tool.finished"),
            ]
        );
        assert_eq!(kinds(&inspection.messages[0]), [(1, "user.message")]);
    }

    /// An edit is about every message it names, once, so the view of one message says
    /// it was dropped; an id the transcript does not hold is no one's.
    #[test]
    fn a_context_edit_is_about_each_message_it_names_once() {
        let events = vec![
            committed(1, user("msg_1", "first")),
            committed(2, response("msg_2", "second", Vec::new(), false)),
            committed(
                3,
                EventPayload::ContextEdit {
                    op: ContextOp::Drop,
                    msg_ids: vec![
                        MsgId::from("msg_1"),
                        MsgId::from("msg_1"),
                        MsgId::from("msg_9"),
                    ],
                    text: None,
                },
            ),
        ];
        let inspection = inspect(&events);
        assert_eq!(
            kinds(&inspection.messages[0]),
            [(1, "user.message"), (3, "context.edit")]
        );
        assert_eq!(kinds(&inspection.messages[1]), [(2, "model.response")]);
    }

    /// A reply that was interrupted before its call started still lists, with the
    /// call the transcript dropped nowhere to be found.
    #[test]
    fn an_interrupted_reply_lists_without_the_call_that_never_started() {
        let events = vec![
            committed(1, user("msg_1", "go")),
            committed(2, response("msg_2", "partial", vec![call("call_1")], true)),
            committed(
                3,
                EventPayload::TurnFinished {
                    turn_id: TurnId::from("turn_1"),
                    reason: TurnReason::Interrupted,
                    stopped_by: None,
                },
            ),
        ];
        let inspection = inspect(&events);
        assert_eq!(inspection.messages.len(), 2);
        let reply = &inspection.messages[1];
        assert!(reply.commands.is_empty());
        assert_eq!(
            reply.bytes,
            "partial".len(),
            "the dropped call adds nothing"
        );
        assert_eq!(kinds(reply), [(2, "model.response")]);
    }

    /// A session with no message yet lists none, and a transient event is no record.
    #[test]
    fn nothing_committed_is_nothing_listed() {
        assert!(inspect(&[]).messages.is_empty());
        let transient = Event::transient(user("msg_1", "never committed"));
        assert!(inspect(&[transient]).messages.is_empty());
    }

    /// The size is the one `context` reports, because both are the one rule: a tool
    /// result is counted into the message that made the call.
    #[test]
    fn a_messages_size_is_the_size_context_reports() {
        let events = vec![
            committed(1, user("msg_1", "list the tree")),
            committed(
                2,
                response("msg_2", "checking", vec![call("call_1")], false),
            ),
            committed(3, started("call_1", "ls")),
            committed(4, finished("call_1")),
        ];
        let snapshot = fold(events.clone());
        let expected = sized(
            snapshot
                .messages
                .iter()
                .enumerate()
                .map(|(at, message)| (snapshot.ids[at].as_ref(), message)),
        );
        let inspection = inspect(&events);
        assert_eq!(inspection.messages.len(), expected.len());
        for (listed, size) in inspection.messages.iter().zip(&expected) {
            assert_eq!((&listed.id, listed.bytes), (&size.id, size.bytes));
        }
        let tool_result = snapshot.messages[2].text().len();
        assert_eq!(
            inspection.messages[1].bytes,
            "checking".len() + call("call_1").arguments_raw.len() + tool_result
        );
    }

    fn log_of(events: &[Event]) -> String {
        events
            .iter()
            .map(|event| serde_json::to_string(event).expect("an event serializes") + "\n")
            .collect()
    }

    fn fanout_over(events: Vec<Event>, log: Option<&Path>) -> Arc<Fanout> {
        let fanout = Fanout::new(Arc::new(DiscardEvents), Arc::new(DiscardEvents), 8, events);
        if let Some(log) = log {
            fanout.set_log(log.to_path_buf());
        }
        fanout
    }

    fn turn() -> Vec<Event> {
        vec![
            committed(1, user("msg_1", "list the tree")),
            committed(
                2,
                response("msg_2", "checking", vec![call("call_1")], false),
            ),
            committed(3, started("call_1", "ls")),
            committed(4, finished("call_1")),
        ]
    }

    /// Each record comes back as the line the log holds, byte for byte, including
    /// what a parse would have dropped: that is why it is read and not re-serialized.
    #[tokio::test]
    async fn each_record_is_the_line_the_log_holds_verbatim() {
        let dir = tempfile::tempdir().expect("temp dir");
        let log = dir.path().join("events.jsonl");
        let events = turn();
        let mut text = log_of(&events);
        // A field this build does not know, written by a later one: a re-serialized
        // record would lose it, and the stored line has it.
        text = text.replacen(
            r#""type":"user.message""#,
            r#""type":"user.message","from_the_future":"kept""#,
            1,
        );
        std::fs::write(&log, &text).expect("the log is written");

        let inspection = inspect_fanout(&fanout_over(events, Some(&log))).await;
        assert_eq!(inspection.unread, None);
        let stored: Vec<&str> = text.lines().collect();
        for message in &inspection.messages {
            for record in &message.records {
                assert_eq!(
                    record.json.as_deref(),
                    Some(stored[record.seq as usize - 1]),
                    "seq {}",
                    record.seq
                );
            }
        }
        assert!(
            inspection.messages[0].records[0]
                .json
                .as_deref()
                .is_some_and(|line| line.contains("from_the_future")),
        );
    }

    /// A record the log has no line for is reported as missing, not drawn empty, and
    /// the lines it does have still come back.
    #[tokio::test]
    async fn a_record_the_log_has_no_line_for_has_none() {
        let dir = tempfile::tempdir().expect("temp dir");
        let log = dir.path().join("events.jsonl");
        let events = turn();
        // The log holds the first record and a torn fourth, and lost the middle two.
        let lines = log_of(&events);
        let mut kept = lines.lines();
        let first = kept.next().expect("a first line");
        let torn = &lines.lines().nth(3).expect("a fourth line")[..20];
        std::fs::write(&log, format!("{first}\n{torn}")).expect("the log is written");

        let inspection = inspect_fanout(&fanout_over(events, Some(&log))).await;
        assert_eq!(inspection.unread, None, "the log was readable");
        let json: Vec<(u64, bool)> = inspection
            .messages
            .iter()
            .flat_map(|message| &message.records)
            .map(|record| (record.seq, record.json.is_some()))
            .collect();
        assert_eq!(json, [(1, true), (2, false), (3, false), (4, false)]);
    }

    /// A log that does not exist holds no line, and a session with no log path says it
    /// keeps none, once.
    #[tokio::test]
    async fn a_session_with_no_log_says_so_once() {
        let inspection = inspect_fanout(&fanout_over(turn(), None)).await;
        assert_eq!(
            inspection.unread.as_deref(),
            Some("this session keeps no log on disk")
        );
        assert!(
            inspection
                .messages
                .iter()
                .flat_map(|message| &message.records)
                .all(|record| record.json.is_none())
        );
    }

    /// A log that has gone from under a session that holds committed events is a log
    /// that was lost, and the inspection says so rather than naming every record
    /// missing one at a time.
    #[tokio::test]
    async fn a_log_that_has_gone_is_said_once_and_the_messages_still_list() {
        let dir = tempfile::tempdir().expect("temp dir");
        let gone = dir.path().join("events.jsonl");
        let inspection = inspect_fanout(&fanout_over(turn(), Some(&gone))).await;
        let why = inspection.unread.expect("the log is gone");
        assert!(why.contains("events.jsonl"), "{why}");
        assert_eq!(inspection.messages.len(), 2);
        assert!(inspection.messages[0].records[0].json.is_none());
    }

    /// A line of the log that is not a record is said once, with its number, and the
    /// records the log does hold still come back.
    #[tokio::test]
    async fn a_damaged_line_is_named_and_the_other_records_still_come_back() {
        let dir = tempfile::tempdir().expect("temp dir");
        let log = dir.path().join("events.jsonl");
        let events = turn();
        let lines = log_of(&events);
        let mut kept: Vec<&str> = lines.lines().collect();
        kept[1] = "{ this line was damaged after the session opened";
        std::fs::write(&log, kept.join("\n") + "\n").expect("the log is written");

        let inspection = inspect_fanout(&fanout_over(events, Some(&log))).await;
        assert_eq!(
            inspection.unread.as_deref(),
            Some("line 2 of the log is not a record, so a record may be missing or misread")
        );
        let held: Vec<(u64, bool)> = inspection
            .messages
            .iter()
            .flat_map(|message| &message.records)
            .map(|record| (record.seq, record.json.is_some()))
            .collect();
        assert_eq!(held, [(1, true), (2, false), (3, true), (4, true)]);
    }

    /// The first few damaged lines are named and the rest are counted, so a log damaged
    /// in many places does not hand the person a page of numbers.
    #[test]
    fn damage_names_the_first_few_lines_and_counts_the_rest() {
        assert_eq!(damage(&[]), None);
        assert_eq!(
            damage(&[3]).as_deref(),
            Some("line 3 of the log is not a record, so a record may be missing or misread")
        );
        assert_eq!(
            damage(&[3, 9]).as_deref(),
            Some("lines 3, 9 of the log are not records, so records may be missing or misread")
        );
        assert_eq!(
            damage(&[1, 2, 3, 4, 5, 6, 7]).as_deref(),
            Some(
                "lines 1, 2, 3, 4, 5 and 2 more of the log are not records, so records may be missing or misread"
            )
        );
    }

    /// A message steered into a running turn is a message like any other: listed, with
    /// its record, in the place the log put it.
    #[test]
    fn a_steered_message_is_listed_where_the_log_put_it() {
        let steered = EventPayload::UserMessage {
            msg_id: MsgId::from("msg_3"),
            content: vec![ContentPart::Text {
                text: "use the v2 api".to_owned(),
            }],
            steered: true,
        };
        let events = vec![
            committed(1, user("msg_1", "start the build")),
            committed(2, response("msg_2", "", vec![call("call_1")], false)),
            committed(3, started("call_1", "make")),
            committed(4, finished("call_1")),
            committed(5, steered),
            committed(6, response("msg_4", "on it", Vec::new(), false)),
        ];
        let inspection = inspect(&events);
        let listed: Vec<(&str, &str)> = inspection
            .messages
            .iter()
            .map(|message| (message.id.as_str(), message.role.as_str()))
            .collect();
        assert_eq!(
            listed,
            [
                ("msg_1", "user"),
                ("msg_2", "assistant"),
                ("msg_3", "user"),
                ("msg_4", "assistant")
            ]
        );
        assert_eq!(kinds(&inspection.messages[2]), [(5, "user.message")]);
    }

    /// A very long record comes back whole through the whole path: nothing between the
    /// log and the page caps it.
    #[tokio::test]
    async fn a_very_long_record_is_listed_whole() {
        let dir = tempfile::tempdir().expect("temp dir");
        let log = dir.path().join("events.jsonl");
        let events = vec![committed(1, user("msg_1", &"word ".repeat(60_000)))];
        std::fs::write(&log, log_of(&events)).expect("the log is written");
        let inspection = inspect_fanout(&fanout_over(events, Some(&log))).await;
        let line = inspection.messages[0].records[0]
            .json
            .as_deref()
            .expect("the line is read");
        assert!(line.len() > 300_000, "{} bytes", line.len());
        assert!(line.ends_with(r#"word "}]}"#), "the end of it is there");
    }

    /// A context edit names every message at once: each record shares the edit's one
    /// line instead of holding a copy of a huge line for every name.
    #[tokio::test]
    async fn records_from_one_long_context_edit_share_its_line() {
        let dir = tempfile::tempdir().expect("temp dir");
        let log = dir.path().join("events.jsonl");
        let mut events: Vec<Event> = (1..=100)
            .map(|at| committed(at, user(&format!("msg_{at}"), "said")))
            .collect();
        let named: Vec<MsgId> = (1..=100)
            .map(|at| MsgId::from(format!("msg_{at}")))
            .collect();
        events.push(committed(
            101,
            EventPayload::ContextEdit {
                op: ContextOp::Drop,
                msg_ids: named,
                text: Some("x".repeat(1_000_000)),
            },
        ));
        std::fs::write(&log, log_of(&events)).expect("the log is written");
        let inspection = inspect_fanout(&fanout_over(events, Some(&log))).await;
        let shared = inspection.messages[0].records[1]
            .json
            .as_ref()
            .expect("the edit's line is read");
        assert_eq!(inspection.messages.len(), 100);
        for message in &inspection.messages {
            let line = message.records[1]
                .json
                .as_ref()
                .expect("the edit's line is read");
            assert!(
                Arc::ptr_eq(shared, line),
                "{} copied the edit's line",
                message.id
            );
        }
    }

    /// Developer messages and finished shell commands are folded messages too, so
    /// they are listed with their records and the command the shell message became.
    #[test]
    fn developer_and_shell_messages_are_listed_with_their_records() {
        let events = vec![
            committed(
                1,
                EventPayload::DeveloperMessage {
                    msg_id: MsgId::from("dev_1"),
                    content: "wake up".to_owned(),
                    trigger: None,
                },
            ),
            committed(
                2,
                EventPayload::ShellFinished {
                    shell_id: CallId::from("sh_1"),
                    msg_id: MsgId::from("sh_msg_1"),
                    command: "echo hello".to_owned(),
                    exit_code: Some(0),
                    signal: None,
                    timed_out: false,
                    interrupted: false,
                    duration_ms: 3,
                    output_inline: "hello\n".to_owned(),
                    output_path: None,
                    output_bytes: 6,
                    output_lines: 1,
                    binary: false,
                },
            ),
        ];
        let inspection = inspect(&events);
        let listed: Vec<(&str, &str, &str)> = inspection
            .messages
            .iter()
            .map(|message| {
                (
                    message.id.as_str(),
                    message.role.as_str(),
                    message.kind.as_str(),
                )
            })
            .collect();
        assert_eq!(
            listed,
            [
                ("dev_1", "developer", "developer.message"),
                ("sh_msg_1", "user", "shell.finished")
            ]
        );
        assert_eq!(inspection.messages[0].records[0].seq, 1);
        assert_eq!(inspection.messages[1].records[0].seq, 2);
        assert!(inspection.messages[0].bytes > 0);
        assert!(inspection.messages[1].bytes > 0);
        assert!(inspection.messages[0].commands.is_empty());
        assert_eq!(inspection.messages[1].commands, ["echo hello"]);
    }

    /// A log that exists and cannot be read is the reason the lines are missing, said
    /// once, and the messages are still listed.
    #[cfg(unix)]
    #[tokio::test]
    async fn an_unreadable_log_is_said_once_and_the_messages_still_list() {
        let dir = tempfile::tempdir().expect("temp dir");
        let log = dir.path().join("events.jsonl");
        // A directory where the log should be is something that exists and is not a
        // file the store will open.
        std::fs::create_dir(&log).expect("a directory");
        let inspection = inspect_fanout(&fanout_over(turn(), Some(&log))).await;
        assert!(inspection.unread.is_some(), "{inspection:?}");
        assert_eq!(inspection.messages.len(), 2);
        assert!(inspection.messages[0].records[0].json.is_none());
    }

    /// A session with nothing committed reads nothing, whatever its log path says.
    #[tokio::test]
    async fn a_session_with_no_message_reads_no_log() {
        let dir = tempfile::tempdir().expect("temp dir");
        let log = dir.path().join("events.jsonl");
        std::fs::create_dir(&log).expect("a directory that would fail to read");
        let inspection = inspect_fanout(&fanout_over(Vec::new(), Some(&log))).await;
        assert_eq!(inspection, Inspection::default());
    }

    /// The fanout names its log once; a later path is ignored because the log does not
    /// move.
    #[test]
    fn the_fanout_keeps_the_first_log_path_it_is_told() {
        let fanout = fanout_over(Vec::new(), None);
        assert_eq!(fanout.log(), None);
        fanout.set_log("/first/events.jsonl".into());
        fanout.set_log("/second/events.jsonl".into());
        assert_eq!(fanout.log(), Some(Path::new("/first/events.jsonl")));
    }
}
