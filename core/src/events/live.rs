//! What a session has under way that its log does not hold yet.
//!
//! A surface that was there from the start has seen every piece of the reply that is
//! arriving. One that joins has not, and the pieces are in no log. The fanout keeps
//! this beside its record, under the same lock, so a joining surface is given both as
//! of one moment.
//!
//! It keeps events rather than a state of its own: the pieces that were broadcast,
//! joined, are what a surface already knows how to read.

use std::collections::VecDeque;
use std::sync::Arc;

use servo_agent_sdk::{
    ApprovalId, CallId, Event, EventPayload, GrantId, PermissionId, QuestionId, QueuedInput,
    TransientPayload, UnsentInput,
};
use tokio::time::Instant;

/// How much of a running command's output is kept, in bytes. A surface shows the end
/// of it, and the whole is in the log or a file once the command has ended.
const OUTPUT_KEPT: usize = 64 * 1024;

/// What is under way, as of the last event.
#[derive(Default)]
pub(super) struct Live {
    /// The reply so far: `model.delta` payloads, joined where they continue.
    reply: Vec<TransientPayload>,
    /// The output so far of each command that has written some.
    output: VecDeque<Output>,
    /// Requests nobody has answered.
    waiting: Vec<(Request, Arc<Event>)>,
    /// Messages nobody has read.
    queue: Vec<QueuedInput>,
    /// Those that wait for a person to send them.
    unsent: Vec<UnsentInput>,
    /// When the turn that is running started, here and in milliseconds since the Unix
    /// epoch.
    turn_since: Option<(Instant, u64)>,
}

#[derive(PartialEq, Eq)]
enum Request {
    Approval(ApprovalId),
    Question(QuestionId),
    Permission(PermissionId),
    Grant(GrantId),
}

struct Output {
    call: CallId,
    /// Whether a person ran it, so it is `shell.output` and not `tool.output`.
    shell: bool,
    data: String,
}

impl Live {
    /// Take in the next event, in the order the session wrote it.
    pub(super) fn apply(&mut self, event: &Arc<Event>) {
        match &event.payload {
            EventPayload::Transient(payload) => self.apply_transient(payload),
            // A new request is a new reply, and a finished one is in the log.
            EventPayload::ModelRequest { .. }
            | EventPayload::ModelResponse { .. }
            | EventPayload::ModelRetry { .. }
            | EventPayload::ModelError { .. } => self.reply.clear(),
            EventPayload::ToolFinished { call_id, .. }
            | EventPayload::ToolVetoed { call_id, .. } => self.ended(call_id),
            EventPayload::ShellFinished { shell_id, .. } => self.ended(shell_id),
            EventPayload::TurnStarted { .. } => {
                self.turn_since = Some((Instant::now(), super::unix_us() / 1_000));
            }
            EventPayload::TurnFinished { .. } => {
                self.turn_since = None;
                self.reply.clear();
                // What a person runs beside the turn goes on.
                self.output.retain(|output| output.shell);
            }
            EventPayload::ApprovalRequested { approval_id, .. } => self
                .waiting
                .push((Request::Approval(approval_id.clone()), Arc::clone(event))),
            EventPayload::QuestionRequested { question_id, .. } => self
                .waiting
                .push((Request::Question(question_id.clone()), Arc::clone(event))),
            EventPayload::PermissionRequested { permission_id, .. } => self.waiting.push((
                Request::Permission(permission_id.clone()),
                Arc::clone(event),
            )),
            EventPayload::GrantRequested { grant_id, .. } => self
                .waiting
                .push((Request::Grant(grant_id.clone()), Arc::clone(event))),
            EventPayload::ApprovalResolved { approval_id, .. } => {
                self.answered(&Request::Approval(approval_id.clone()));
            }
            EventPayload::QuestionResolved { question_id, .. } => {
                self.answered(&Request::Question(question_id.clone()));
            }
            EventPayload::PermissionResolved { permission_id, .. } => {
                self.answered(&Request::Permission(permission_id.clone()));
            }
            EventPayload::GrantResolved { grant_id, .. } => {
                self.answered(&Request::Grant(grant_id.clone()));
            }
            _ => {}
        }
    }

    fn apply_transient(&mut self, payload: &TransientPayload) {
        match payload {
            TransientPayload::ModelDelta { .. } => {
                if !self
                    .reply
                    .last_mut()
                    .is_some_and(|last| continues(last, payload))
                {
                    self.reply.push(payload.clone());
                }
            }
            TransientPayload::ToolOutput { call_id, data } => self.wrote(call_id, false, data),
            TransientPayload::ShellOutput { shell_id, data } => self.wrote(shell_id, true, data),
            TransientPayload::QueueChanged { queue, unsent } => {
                self.queue.clone_from(queue);
                self.unsent.clone_from(unsent);
            }
            _ => {}
        }
    }

    fn wrote(&mut self, call: &CallId, shell: bool, data: &str) {
        let output = match self.output.iter_mut().find(|output| output.call == *call) {
            Some(output) => output,
            None => {
                self.output.push_back(Output {
                    call: call.clone(),
                    shell,
                    data: String::new(),
                });
                self.output.back_mut().expect("one was just pushed")
            }
        };
        output.data.push_str(data);
        // Cut at twice the size kept, so a command that writes a line at a time does
        // not move the whole tail for each one.
        if output.data.len() > 2 * OUTPUT_KEPT {
            let kept = tail(&output.data).to_owned();
            output.data = kept;
        }
    }

    fn ended(&mut self, call: &CallId) {
        self.output.retain(|output| output.call != *call);
    }

    fn answered(&mut self, request: &Request) {
        self.waiting.retain(|(waits, _)| waits != request);
    }

    /// The reply and output so far, as events that were not broadcast in one piece.
    pub(super) fn events(&self) -> Vec<Event> {
        let output = self.output.iter().map(|output| {
            let data = tail(&output.data).to_owned();
            if output.shell {
                TransientPayload::ShellOutput {
                    shell_id: output.call.clone(),
                    data,
                }
            } else {
                TransientPayload::ToolOutput {
                    call_id: output.call.clone(),
                    data,
                }
            }
        });
        self.reply
            .iter()
            .cloned()
            .chain(output)
            .map(Event::transient)
            .collect()
    }

    /// The requests with no answer yet, oldest first.
    pub(super) fn waiting(&self) -> Vec<Event> {
        self.waiting
            .iter()
            .map(|(_, event)| (**event).clone())
            .collect()
    }

    /// How long the current turn has been running, when one is.
    pub(super) fn turn_ms(&self) -> Option<u64> {
        let ran = self.turn_since?.0.elapsed();
        Some(u64::try_from(ran.as_millis()).unwrap_or(u64::MAX))
    }

    /// When the current turn started, in milliseconds since the Unix epoch.
    pub(super) fn turn_started_at_ms(&self) -> Option<u64> {
        self.turn_since.map(|(_, at)| at)
    }

    /// The messages nobody has read, and those that wait for a person to send them.
    pub(super) fn queue(&self) -> (Vec<QueuedInput>, Vec<UnsentInput>) {
        (self.queue.clone(), self.unsent.clone())
    }
}

/// The last [`OUTPUT_KEPT`] bytes of `text`, from a character boundary on.
fn tail(text: &str) -> &str {
    let from = text.len().saturating_sub(OUTPUT_KEPT);
    &text[text.ceil_char_boundary(from)..]
}

/// Join `next` onto `last` when a reader would, and say whether it was joined.
///
/// Pieces that carry provider metadata stay apart: it belongs to its own chunk.
fn continues(last: &mut TransientPayload, next: &TransientPayload) -> bool {
    let (
        TransientPayload::ModelDelta {
            req_id,
            block,
            reasoning,
            text,
            tool_call_delta,
            opaque: None,
        },
        TransientPayload::ModelDelta {
            req_id: next_req,
            block: next_block,
            reasoning: next_reasoning,
            text: next_text,
            tool_call_delta: next_call,
            opaque: None,
        },
    ) = (last, next)
    else {
        return false;
    };
    if req_id != next_req || block != next_block {
        return false;
    }
    match (
        (reasoning, text, tool_call_delta),
        (next_reasoning, next_text, next_call),
    ) {
        ((Some(said), None, None), (Some(more), None, None))
        | ((None, Some(said), None), (None, Some(more), None)) => {
            said.push_str(more);
            true
        }
        ((None, None, Some(call)), (None, None, Some(more)))
            if call.index == more.index && more.id.is_none() && more.name.is_none() =>
        {
            if let Some(more) = &more.arguments {
                call.arguments.get_or_insert_default().push_str(more);
            }
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests;
