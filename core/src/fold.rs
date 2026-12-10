//! Folding the committed log back into a session.
//!
//! The log is the source of truth: a resumed session, a reconnected frontend,
//! and the next model request are all derived from it rather than from state the
//! harness kept in memory. The rules are the table in
//! `spec/tech/protocols.md`; anything the log does not answer is absent on
//! purpose rather than guessed.

use servo_protocol::{
    CallId, Event, EventPayload, Message, MsgId, ReapOutcome, SessionId, Sha256Hex, TurnId,
    TurnReason,
};

use crate::shell::result_header;

/// What `session.created` said about the session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionInfo {
    pub session_id: SessionId,
    pub cwd: String,
    pub model: String,
    pub provider: String,
    pub api: String,
    pub executor: String,
    pub servo_version: String,
    pub system_prompt_sha256: Sha256Hex,
}

/// One turn, ended or in flight.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnRecord {
    pub turn_id: TurnId,
    pub reason: Option<TurnReason>,
}

/// One process group a previous run left behind, as the log recorded it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReapedRecord {
    pub pid: u32,
    pub outcome: ReapOutcome,
    /// Why nothing was signalled, when nothing was.
    pub reason: Option<String>,
}

/// Everything the log says, in the shape a frontend or the next request needs.
#[derive(Clone, Debug, Default, PartialEq)]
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
}

impl SessionSnapshot {
    /// The text of the last assistant message, if the session has one.
    #[must_use]
    pub fn last_assistant_text(&self) -> Option<String> {
        self.messages
            .iter()
            .rev()
            .find_map(|message| match message {
                Message::Assistant { content, .. } => Some(content.clone()),
                _ => None,
            })
    }
}

/// The text a tool result carries. A call that produced no result at all — it
/// was interrupted, its arguments would not parse, or it never ran — has no
/// header, because there is no exit to report.
#[must_use]
pub fn tool_result_text(
    exit_code: Option<i32>,
    signal: Option<i32>,
    timed_out: bool,
    interrupted: bool,
    duration_ms: u64,
    output: &str,
) -> String {
    if interrupted {
        // The interrupt line says why there is no exit code; whatever the command
        // produced before it stopped still has to reach the model, which is how a
        // recovery note explains what became of the call. An interrupt with no
        // output renders as the line alone, the way a call that never ran does.
        let mut text = "interrupted by user".to_owned();
        if !output.is_empty() {
            text.push('\n');
            text.push_str(output);
        }
        return text;
    }
    // A command killed by a signal has no exit code of its own; the shell reports
    // it as `128 + signal`, and the header says which signal it was.
    let code = match (exit_code, signal) {
        (Some(code), _) => code,
        (None, Some(signal)) => 128 + signal,
        (None, None) => return output.to_owned(),
    };
    let mut text = result_header(code, signal, timed_out, duration_ms);
    if !output.is_empty() {
        text.push('\n');
        text.push_str(output);
    }
    text
}

/// Fold a log into a snapshot. Order the log cannot express is skipped rather
/// than made fatal: a reader must not refuse a whole session over one event.
#[must_use]
pub fn fold(events: impl IntoIterator<Item = Event>) -> SessionSnapshot {
    let events: Vec<Event> = events.into_iter().collect();
    // A `model.response` is committed before the calls it announced run, so the
    // ids that got an answer are read from the whole log first: a reply cut short
    // keeps only the calls the log can pair with a result, which is exactly what
    // the live transcript carries forward.
    let answered: Vec<CallId> = events
        .iter()
        .filter_map(|event| match &event.payload {
            EventPayload::ToolFinished { call_id, .. } => Some(call_id.clone()),
            _ => None,
        })
        .collect();
    let mut snapshot = SessionSnapshot::default();

    for event in events {
        match event.payload {
            EventPayload::SessionCreated {
                session_id,
                cwd,
                model,
                provider,
                api,
                executor,
                servo_version,
                system_prompt_sha256,
                ..
            } => {
                snapshot.session = Some(SessionInfo {
                    session_id,
                    cwd,
                    model,
                    provider,
                    api,
                    executor,
                    servo_version,
                    system_prompt_sha256,
                });
            }
            EventPayload::SessionResumed {
                servo_version,
                system_prompt_sha256,
                model,
                provider,
                ..
            } => {
                // A resume restates what the log cannot be trusted for: the
                // prompt this run sends, and the model, which `-m` may have
                // changed. Everything else is `session.created`'s.
                if let Some(session) = snapshot.session.as_mut() {
                    session.servo_version = servo_version;
                    session.system_prompt_sha256 = system_prompt_sha256;
                    if let Some(model) = model {
                        session.model = model;
                    }
                    if let Some(provider) = provider {
                        session.provider = provider;
                    }
                }
            }
            EventPayload::UserMessage { msg_id, content } => {
                snapshot.last_message_id = Some(msg_id.clone());
                snapshot.ids.push(Some(msg_id));
                snapshot.messages.push(Message::User { content });
            }
            EventPayload::ModelResponse {
                msg_id,
                text,
                tool_calls,
                interrupted,
                ..
            } => {
                let tool_calls = if interrupted {
                    tool_calls
                        .into_iter()
                        .filter(|call| answered.contains(&call.call_id))
                        .collect()
                } else {
                    tool_calls
                };
                snapshot.last_message_id = Some(msg_id.clone());
                snapshot.ids.push(Some(msg_id));
                snapshot.messages.push(Message::Assistant {
                    content: text,
                    tool_calls,
                });
            }
            EventPayload::ToolFinished {
                call_id,
                exit_code,
                signal,
                timed_out,
                interrupted,
                duration_ms,
                output_inline,
                ..
            } => {
                snapshot.ids.push(None);
                snapshot.messages.push(Message::Tool {
                    tool_call_id: call_id,
                    content: tool_result_text(
                        exit_code,
                        signal,
                        timed_out,
                        interrupted,
                        duration_ms,
                        &output_inline,
                    ),
                });
            }
            EventPayload::TurnStarted { turn_id } => snapshot.turns.push(TurnRecord {
                turn_id,
                reason: None,
            }),
            EventPayload::TurnFinished {
                turn_id, reason, ..
            } => {
                if let Some(turn) = snapshot
                    .turns
                    .iter_mut()
                    .rev()
                    .find(|turn| turn.turn_id == turn_id)
                {
                    turn.reason = Some(reason);
                }
            }
            EventPayload::CommandReaped {
                pid,
                outcome,
                reason,
            } => snapshot.reaped.push(ReapedRecord {
                pid,
                outcome,
                reason,
            }),
            EventPayload::Warning { message, .. } => snapshot.warnings.push(message),
            EventPayload::ModelError {
                error_kind: kind,
                message,
                ..
            } => {
                snapshot
                    .model_errors
                    .push(format!("{}: {message}", kind.as_str()));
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
    snapshot
}

#[cfg(test)]
mod tests {
    use servo_protocol::{BlobRef, ContentPart, ErrorKind, FinishReason, ReqId, ToolCall, Usage};

    use super::*;

    fn created() -> EventPayload {
        EventPayload::SessionCreated {
            schema_version: 1,
            session_id: SessionId::from("sess_1"),
            parent_id: None,
            cwd: "/work".to_owned(),
            model: "m".to_owned(),
            provider: "p".to_owned(),
            api: "chat-completions".to_owned(),
            executor: "none".to_owned(),
            servo_version: "0.0.0".to_owned(),
            plugins: Vec::new(),
            system_prompt_sha256: Sha256Hex::new("abc"),
            system_prompt_blob: BlobRef::new("sha256:abc"),
        }
    }

    fn committed(seq: u64, payload: EventPayload) -> Event {
        Event::committed(seq, "2026-12-09T10:00:00.000Z", payload)
    }

    fn user(msg_id: &str, text: &str) -> EventPayload {
        EventPayload::UserMessage {
            msg_id: MsgId::from(msg_id),
            content: vec![ContentPart::Text {
                text: text.to_owned(),
            }],
        }
    }

    fn response(
        req_id: &str,
        msg_id: &str,
        text: &str,
        tool_calls: Vec<ToolCall>,
        interrupted: bool,
    ) -> EventPayload {
        EventPayload::ModelResponse {
            req_id: ReqId::from(req_id),
            msg_id: MsgId::from(msg_id),
            text: text.to_owned(),
            tool_calls,
            finish_reason: FinishReason::new(FinishReason::STOP),
            usage: Usage::default(),
            latency_ms: 5,
            raw_blob: BlobRef::new("sha256:raw"),
            interrupted,
        }
    }

    fn call(call_id: &str) -> ToolCall {
        ToolCall {
            call_id: CallId::from(call_id),
            name: "bash".to_owned(),
            arguments_raw: r#"{"command":"ls","description":"list"}"#.to_owned(),
        }
    }

    fn finished(call_id: &str, exit_code: Option<i32>) -> EventPayload {
        EventPayload::ToolFinished {
            call_id: CallId::from(call_id),
            exit_code,
            signal: None,
            timed_out: false,
            interrupted: false,
            shell_reset: false,
            cwd: None,
            duration_ms: 1200,
            output_inline: "a.txt".to_owned(),
            output_path: None,
            output_bytes: 5,
            output_lines: 1,
            binary: false,
        }
    }

    #[test]
    fn a_turn_folds_to_user_tool_and_assistant_messages() {
        let events = vec![
            committed(1, created()),
            committed(2, user("msg_1", "list the tree")),
            committed(
                3,
                EventPayload::TurnStarted {
                    turn_id: TurnId::from("turn_1"),
                },
            ),
            committed(
                4,
                response("req_1", "msg_2", "checking", vec![call("call_1")], false),
            ),
            committed(5, finished("call_1", Some(0))),
            committed(6, response("req_2", "msg_3", "done", Vec::new(), false)),
            committed(
                7,
                EventPayload::TurnFinished {
                    turn_id: TurnId::from("turn_1"),
                    reason: TurnReason::Completed,
                    stopped_by: None,
                },
            ),
        ];

        let snapshot = fold(events);
        assert_eq!(snapshot.messages.len(), 4);
        assert_eq!(snapshot.messages[0], Message::user("list the tree"));
        assert_eq!(
            snapshot.messages[1],
            Message::Assistant {
                content: "checking".to_owned(),
                tool_calls: vec![call("call_1")],
            }
        );
        assert_eq!(
            snapshot.messages[2],
            Message::Tool {
                tool_call_id: CallId::from("call_1"),
                content: "exit=0 1.2s\na.txt".to_owned(),
            }
        );
        assert_eq!(snapshot.last_assistant_text().as_deref(), Some("done"));
        assert_eq!(snapshot.last_message_id, Some(MsgId::from("msg_3")));
        assert_eq!(snapshot.turns[0].reason, Some(TurnReason::Completed));
        assert_eq!(snapshot.session.as_ref().unwrap().cwd, "/work");
    }

    /// An interrupted reply keeps the calls that started and drops the rest, so
    /// the transcript still has one result per call it claims.
    #[test]
    fn an_interrupted_reply_keeps_only_the_calls_that_answered() {
        let events = vec![
            committed(1, created()),
            committed(2, user("msg_1", "do two things")),
            committed(
                3,
                response(
                    "req_1",
                    "msg_2",
                    "",
                    vec![call("call_1"), call("call_2")],
                    true,
                ),
            ),
            committed(
                4,
                EventPayload::ToolFinished {
                    call_id: CallId::from("call_1"),
                    exit_code: Some(0),
                    signal: None,
                    timed_out: false,
                    interrupted: true,
                    shell_reset: false,
                    cwd: None,
                    duration_ms: 3,
                    output_inline: String::new(),
                    output_path: None,
                    output_bytes: 0,
                    output_lines: 0,
                    binary: false,
                },
            ),
        ];

        let snapshot = fold(events);
        // The reply keeps the call it has a result for, so the transcript stays
        // one result per call; the call that never finished is gone from both ends.
        assert_eq!(
            snapshot.messages[1],
            Message::Assistant {
                content: String::new(),
                tool_calls: vec![call("call_1")],
            }
        );
        assert_eq!(
            snapshot.messages[2],
            Message::Tool {
                tool_call_id: CallId::from("call_1"),
                content: "interrupted by user".to_owned(),
            }
        );
        assert_eq!(snapshot.messages.len(), 3);
    }

    #[test]
    fn a_command_killed_by_a_signal_reports_both_the_code_and_the_signal() {
        assert_eq!(
            tool_result_text(None, Some(9), false, false, 2500, "partial"),
            "exit=137 signal=9 2.5s\npartial"
        );
        assert_eq!(
            tool_result_text(None, Some(9), true, false, 120_000, ""),
            "exit=137 signal=9 timeout 120.0s"
        );
    }

    #[test]
    fn a_tool_result_without_an_exit_code_is_the_note_itself() {
        assert_eq!(
            tool_result_text(None, None, false, false, 0, "invalid arguments: bad"),
            "invalid arguments: bad"
        );
        assert_eq!(
            tool_result_text(Some(1), None, false, true, 5, ""),
            "interrupted by user"
        );
        assert_eq!(
            tool_result_text(Some(1), None, false, true, 5, "some of it"),
            "interrupted by user\nsome of it",
            "an interrupt keeps what the command produced before it stopped"
        );
        assert_eq!(
            tool_result_text(Some(137), Some(9), false, false, 12_345, ""),
            "exit=137 signal=9 12.3s"
        );
        assert_eq!(
            tool_result_text(Some(-1), None, true, false, 0, ""),
            "exit=-1 timeout 0.0s"
        );
    }

    #[test]
    fn failures_and_warnings_are_collected_in_order() {
        let events = vec![
            committed(
                1,
                EventPayload::ModelRetry {
                    req_id: ReqId::from("req_1"),
                    attempt: 1,
                    error_kind: ErrorKind::new(ErrorKind::HTTP_STATUS),
                    status: Some(503),
                    retry_in_ms: 1000,
                },
            ),
            committed(
                2,
                EventPayload::ModelError {
                    req_id: ReqId::from("req_1"),
                    error_kind: ErrorKind::new(ErrorKind::STREAM),
                    status: None,
                    message: "the reply broke".to_owned(),
                },
            ),
            committed(
                3,
                EventPayload::Warning {
                    code: "truncated".to_owned(),
                    message: "reply hit the token limit".to_owned(),
                },
            ),
        ];

        let snapshot = fold(events);
        assert_eq!(snapshot.retries, vec!["http_status after attempt 1"]);
        assert_eq!(snapshot.model_errors, vec!["stream: the reply broke"]);
        assert_eq!(snapshot.warnings, vec!["reply hit the token limit"]);
    }

    /// A resume commits what it did with the previous process's command, so a
    /// later reader sees why the turn's own result says nothing about the shell.
    #[test]
    fn commands_reaped_at_a_resume_are_collected_in_order() {
        let events = vec![
            committed(
                1,
                EventPayload::CommandReaped {
                    pid: 4711,
                    outcome: ReapOutcome::Stopped,
                    reason: None,
                },
            ),
            committed(
                2,
                EventPayload::CommandReaped {
                    pid: 4712,
                    outcome: ReapOutcome::Unverified,
                    reason: Some("the group started 3600s away from the record".to_owned()),
                },
            ),
        ];

        let snapshot = fold(events);
        assert_eq!(
            snapshot.reaped,
            vec![
                ReapedRecord {
                    pid: 4711,
                    outcome: ReapOutcome::Stopped,
                    reason: None,
                },
                ReapedRecord {
                    pid: 4712,
                    outcome: ReapOutcome::Unverified,
                    reason: Some("the group started 3600s away from the record".to_owned()),
                },
            ]
        );
    }

    #[test]
    fn an_empty_log_folds_to_an_empty_snapshot() {
        assert_eq!(fold(Vec::new()), SessionSnapshot::default());
    }

    /// A resume replaces the prompt hash and whatever model this run is using;
    /// the rest of the session's identity is still `session.created`'s.
    #[test]
    fn a_resume_replaces_the_prompt_hash_and_the_model() {
        let events = vec![
            committed(1, created()),
            committed(
                2,
                EventPayload::SessionResumed {
                    recovered_events: 1,
                    dropped_bytes: 9,
                    servo_version: "9.9.9".to_owned(),
                    system_prompt_sha256: Sha256Hex::new("resumed"),
                    system_prompt_blob: BlobRef::new("sha256:resumed"),
                    model: Some("other".to_owned()),
                    provider: Some("elsewhere".to_owned()),
                },
            ),
        ];

        let session = fold(events).session.unwrap();
        assert_eq!(session.system_prompt_sha256, Sha256Hex::new("resumed"));
        assert_eq!(session.model, "other");
        assert_eq!(session.provider, "elsewhere");
        assert_eq!(session.servo_version, "9.9.9");
        // Not the resume's to change: it is a directory and an encoder, not a
        // choice this run makes.
        assert_eq!(session.cwd, "/work");
        assert_eq!(session.api, "chat-completions");
    }

    /// A resume with no override leaves the stored model alone.
    #[test]
    fn a_resume_without_an_override_keeps_the_stored_model() {
        let events = vec![
            committed(1, created()),
            committed(
                2,
                EventPayload::SessionResumed {
                    recovered_events: 1,
                    dropped_bytes: 0,
                    servo_version: "0.0.0".to_owned(),
                    system_prompt_sha256: Sha256Hex::new("abc"),
                    system_prompt_blob: BlobRef::new("sha256:abc"),
                    model: None,
                    provider: None,
                },
            ),
        ];

        let session = fold(events).session.unwrap();
        assert_eq!(session.model, "m");
        assert_eq!(session.provider, "p");
    }
}
