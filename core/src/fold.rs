//! Folding the committed log back into a session.
//!
//! The log is the source of truth: a resumed session, a reconnected frontend,
//! and the next model request are all derived from it rather than from state the
//! harness kept in memory. The rules are the table in
//! `spec/tech/protocols.md`; anything the log does not answer is absent on
//! purpose rather than guessed.

use servo_agent_sdk::{
    ApprovalRecord, AssistantBlock, ContentPart, ContextEdit, Escalation, Event, EventPayload,
    Message, NetworkGrant, QuestionRecord, ReapedRecord, SessionInfo, SessionSnapshot, ToolCall,
    TurnRecord, answered_calls, display_safe,
};

use crate::shell::result_header;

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
    // The model reads the words a command wrote, not the terminal's instructions
    // about how to draw them: a coloured test run would otherwise be tokens spent
    // on a colour no model can see. The surface keeps them, because it can.
    let output = display_safe(output);
    let output = output.as_ref();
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

/// The message a command a person ran becomes: the command, then what a
/// `tool.finished` of the same outcome folds to, inside one `shell` block.
///
/// One function for the live session and the fold, so a resume rebuilds the bytes
/// the live request carried. What a person typed and what the command printed are
/// both the model's input, and the block is the only thing that says where they
/// end: the command goes in an attribute with its markup escaped, and the output
/// has its `shell` tags neutralized the way `context_files` blocks do, so neither
/// can close the block early or open a second one.
// The fields `tool_result_text` takes, and the command they were the result of;
// a bundle struct would only rename them at the two places that build the text.
#[allow(clippy::too_many_arguments)]
#[must_use]
pub(crate) fn shell_message_text(
    command: &str,
    exit_code: Option<i32>,
    signal: Option<i32>,
    timed_out: bool,
    interrupted: bool,
    duration_ms: u64,
    output: &str,
) -> String {
    let result = tool_result_text(
        exit_code,
        signal,
        timed_out,
        interrupted,
        duration_ms,
        output,
    );
    let result = neutralised(result.trim_end_matches('\n'));
    let command = display_safe(command);
    let command = command
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\r', "&#13;")
        .replace('\n', "&#10;");
    format!("<shell command=\"{command}\">\n{result}\n</shell>")
}

/// `text` with the tags of a `shell` block turned into text that is not one, in
/// whatever case they are written: the model does not read tags the way a parser
/// does, and `</SHELL>` closes a block as well as `</shell>` does.
pub(crate) fn neutralised(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('<') {
        out.push_str(&rest[..at]);
        let tag = &rest[at..];
        let starts = |name: &str| {
            tag.get(..name.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(name))
        };
        if starts("</shell") {
            out.push_str("<\\/");
            rest = &tag[2..];
        } else if starts("<shell") {
            out.push_str("<\\");
            rest = &tag[1..];
        } else {
            out.push('<');
            rest = &tag[1..];
        }
    }
    out.push_str(rest);
    out
}

/// Replace one recorded string with the text a surface may safely draw.
fn safe(value: &mut String) {
    if let std::borrow::Cow::Owned(clean) = display_safe(value) {
        *value = clean;
    }
}

pub(crate) fn safe_string(value: String) -> String {
    display_safe(&value).into_owned()
}

fn safe_content(mut content: Vec<ContentPart>) -> Vec<ContentPart> {
    for part in &mut content {
        match part {
            ContentPart::Text { text } => safe(text),
            ContentPart::Image {
                media_type, name, ..
            } => {
                safe(media_type);
                if let Some(name) = name {
                    safe(name);
                }
            }
            ContentPart::Document {
                media_type, name, ..
            } => {
                safe(media_type);
                safe(name);
            }
            _ => {}
        }
    }
    content
}

fn safe_call(mut call: ToolCall) -> ToolCall {
    safe(&mut call.name);
    safe(&mut call.arguments_raw);
    call
}

fn safe_blocks(blocks: Vec<AssistantBlock>) -> Vec<AssistantBlock> {
    blocks
        .into_iter()
        .map(|block| match block {
            AssistantBlock::Text { text } => AssistantBlock::text(safe_string(text)),
            AssistantBlock::Reasoning { text, opaque } => {
                AssistantBlock::reasoning(safe_string(text), opaque)
            }
            AssistantBlock::ToolCall(call) => AssistantBlock::ToolCall(safe_call(call)),
            _ => block,
        })
        .collect()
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

/// Fold a log into a snapshot. Order the log cannot express is skipped rather
/// than made fatal: a reader must not refuse a whole session over one event.
#[must_use]
pub fn fold(events: impl IntoIterator<Item = Event>) -> SessionSnapshot {
    let events: Vec<Event> = events.into_iter().collect();
    let answered = answered_calls(&events);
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
                reasoning_effort,
                ..
            } => {
                snapshot.session = Some(SessionInfo::new(
                    session_id,
                    safe_string(cwd),
                    safe_string(model),
                    safe_string(provider),
                    safe_string(api),
                    safe_string(executor),
                    safe_string(servo_version),
                    system_prompt_sha256,
                    reasoning_effort,
                ));
            }
            EventPayload::SessionResumed {
                servo_version,
                system_prompt_sha256,
                model,
                provider,
                reasoning_effort,
                ..
            } => {
                // A resume restates what the log cannot be trusted for: the
                // prompt this run sends, and the model, which `-m` may have
                // changed. Everything else is `session.created`'s.
                if let Some(session) = snapshot.session.as_mut() {
                    session.servo_version = safe_string(servo_version);
                    session.system_prompt_sha256 = system_prompt_sha256;
                    if let Some(model) = model {
                        session.model = safe_string(model);
                    }
                    if let Some(provider) = provider {
                        session.provider = safe_string(provider);
                    }
                    if let Some(reasoning_effort) = reasoning_effort {
                        session.reasoning_effort = Some(reasoning_effort);
                    }
                }
            }
            EventPayload::ReasoningChanged { reasoning_effort } => {
                if let Some(session) = snapshot.session.as_mut() {
                    session.reasoning_effort = reasoning_effort;
                }
            }
            EventPayload::SessionReloaded {
                system_prompt_sha256,
                api,
                executor,
                reasoning_effort_cleared,
                ..
            } => {
                if let Some(session) = snapshot.session.as_mut() {
                    session.system_prompt_sha256 = system_prompt_sha256;
                    if reasoning_effort_cleared {
                        session.reasoning_effort = None;
                    }
                    if let Some(api) = api {
                        session.api = safe_string(api);
                    }
                    if let Some(executor) = executor {
                        session.executor = safe_string(executor);
                    }
                }
            }
            EventPayload::ModelChanged {
                provider,
                model,
                api,
            } => {
                // The latest switch is what the session uses now, so a resume
                // reaches the same model the run that wrote it ended on.
                if let Some(session) = snapshot.session.as_mut() {
                    session.model = safe_string(model);
                    session.provider = safe_string(provider);
                    session.api = safe_string(api);
                }
            }
            // `steered` is deliberately not read: where a message sits in the log
            // is already where the model reads it, so a steered one folds exactly
            // like the message that opened its turn.
            EventPayload::UserMessage {
                msg_id, content, ..
            } => {
                snapshot.last_message_id = Some(msg_id.clone());
                snapshot.ids.push(Some(msg_id));
                snapshot.messages.push(Message::User {
                    content: safe_content(content),
                });
            }
            EventPayload::DeveloperMessage {
                msg_id, content, ..
            } => {
                snapshot.last_message_id = Some(msg_id.clone());
                snapshot.ids.push(Some(msg_id));
                snapshot.messages.push(Message::Developer { content });
            }
            EventPayload::ModelResponse {
                msg_id,
                blocks,
                interrupted,
                ..
            } => {
                let blocks = if interrupted {
                    blocks
                        .into_iter()
                        .filter(|block| match block {
                            AssistantBlock::ToolCall(call) => answered.contains(&call.call_id),
                            _ => true,
                        })
                        .collect()
                } else {
                    blocks
                };
                snapshot.last_message_id = Some(msg_id.clone());
                snapshot.ids.push(Some(msg_id));
                snapshot
                    .messages
                    .push(Message::assistant_blocks(safe_blocks(blocks)));
            }
            // A person's command has no call to answer, so it is a message of its
            // own, addressed like any other. `shell.started` alone says nothing the
            // model needs, and a resume closes a start that never finished.
            EventPayload::ShellFinished {
                msg_id,
                command,
                outcome:
                    servo_agent_sdk::protocol::ExecOutcome {
                        exit_code,
                        signal,
                        timed_out,
                        interrupted,
                        duration_ms,
                        output_inline,
                        ..
                    },
                ..
            } => {
                snapshot.last_message_id = Some(msg_id.clone());
                snapshot.ids.push(Some(msg_id));
                snapshot.messages.push(Message::user(shell_message_text(
                    &command,
                    exit_code,
                    signal,
                    timed_out,
                    interrupted,
                    duration_ms,
                    &output_inline,
                )));
            }
            EventPayload::ToolFinished {
                call_id, outcome, ..
            } => {
                snapshot.ids.push(None);
                snapshot.messages.push(Message::tool(
                    call_id,
                    vec![ContentPart::Text {
                        text: tool_result_text(
                            outcome.exit_code,
                            outcome.signal,
                            outcome.timed_out,
                            outcome.interrupted,
                            outcome.duration_ms,
                            &outcome.output_inline,
                        ),
                    }],
                    outcome.is_error(),
                ));
            }
            EventPayload::ToolVetoed {
                call_id,
                plugin,
                reason,
                ..
            } => {
                snapshot.ids.push(None);
                snapshot.messages.push(Message::tool(
                    call_id,
                    vec![ContentPart::Text {
                        text: format!(
                            "denied by {}: {}",
                            display_safe(&plugin),
                            display_safe(&reason)
                        ),
                    }],
                    true,
                ));
            }
            payload => record(&mut snapshot, payload),
        }
    }
    snapshot
}

/// Whether [`record`] keeps anything from `payload`, so a caller that has to
/// clone one first can skip the rest.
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
pub(crate) fn record(snapshot: &mut SessionSnapshot, payload: EventPayload) {
    match payload {
        EventPayload::TurnStarted { turn_id } => {
            snapshot.turns.push(TurnRecord::new(turn_id, None))
        }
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
            session_id,
        } => snapshot.reaped.push(ReapedRecord::new(
            pid,
            outcome,
            reason.map(safe_string),
            session_id.map(|id| display_safe(id.as_str()).into_owned().into()),
        )),
        EventPayload::Warning { message, .. } => snapshot.warnings.push(safe_string(message)),
        EventPayload::ContextEdit { edit } => {
            snapshot.edits.push(ContextEdit::new(
                edit.op,
                edit.msg_ids,
                edit.text.map(safe_string),
            ));
        }
        EventPayload::ApprovalRequested {
            approval_id,
            call_id,
            detail,
            ..
        } => snapshot.approvals.push(ApprovalRecord::new(
            approval_id,
            call_id,
            safe_escalation(detail),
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
                .find(|record| record.approval_id == approval_id)
            {
                record.resolution = Some((decision, by));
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
            question_id,
            call_id,
            question,
            title,
            choices,
            multiple,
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
                .find(|record| record.question_id == question_id)
            {
                record.outcome = Some(outcome);
            }
        }
        EventPayload::ModelError {
            error_kind: kind,
            message,
            ..
        } => {
            snapshot
                .model_errors
                .push(format!("{}: {}", kind.as_str(), display_safe(&message)));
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
