//! The log cut into the steps a person takes a session apart by.
//!
//! Every record ends up on a step. One that has none of its own goes on the step it is
//! about, by the ids it names, and one that names nothing goes on the step before it, so
//! that whoever reads all the steps has read the whole log.

use servo_agent_plugin_sdk::NETWORK_DENIED;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use servo_agent_plugin_sdk::{
    ApprovalId, AssistantBlock, BlobRef, COMPACTION_PURPOSE, CallId, ContentPart, ContextOp, Event,
    EventPayload, HookPoint, InspectedAgent, InspectedStep, InvocationId, MsgId, NoticeKind,
    PermissionId, REVIEW_PURPOSE, ReqId, SentRequests, SentReview, SessionId, Sha256Hex, StepKind,
    StoredRecord, ToolDefinition, TurnReason, WakeTrigger, hook_words,
};

use crate::clock::{local_clock, millis_of};
use crate::decision::{Kept, kept_at};
use crate::own_text;
use crate::replay;
use crate::session::KEPT_DIR;

/// The code of the warning that follows a turn that failed.
const TURN_FAILED: &str = "turn.failed";

/// The hooks that run before a command does.
const BEFORE_A_CALL: &[HookPoint] = &[HookPoint::ToolBefore, HookPoint::PermissionRequest];

/// The lines of a log, by `seq`.
pub(super) type Lines = BTreeMap<u64, Arc<str>>;

/// One log to take apart.
pub(super) struct Log<'a> {
    pub(super) events: &'a Arc<[Arc<Event>]>,
    pub(super) lines: &'a Lines,
    /// The session's directory, which has the blobs its records cite. A session that keeps
    /// no log has none.
    pub(super) dir: Option<&'a Path>,
}

impl Log<'_> {
    /// What reads the requests it recorded.
    pub(super) fn sent(&self) -> SentRequests {
        let Some(dir) = self.dir.map(Path::to_path_buf) else {
            return SentRequests::default();
        };
        let events = Arc::clone(self.events);
        let reviews = dir.join(KEPT_DIR);
        let session = dir.clone();
        SentRequests::new(move |seq| {
            // Rebuilding a request takes the events in one stretch, which is copied for as
            // long as that takes.
            let until = events.iter().take_while(|event| event.seq() <= Some(seq));
            let log: Vec<Event> = until.map(|event| Event::clone(event)).collect();
            replay::sent(&dir, &log, seq)
                .map_err(|error| servo_agent_plugin_sdk::Error::Other(error.to_string()))
        })
        .with_reviews(move |req_id| sent_review(&reviews, req_id))
        .with_asides(move |req_id| own_text::read(&session, req_id))
    }

    /// The steps of the log. An agent it starts is added to `agents`, below `parent`.
    pub(super) fn steps(
        &self,
        agents: &mut Vec<InspectedAgent>,
        parent: Option<usize>,
    ) -> Vec<InspectedStep> {
        let mut reader = Reader {
            log: self,
            agents,
            parent,
            steps: Vec::new(),
            merged: HashSet::new(),
            head: None,
            turn: None,
            prompt: None,
            tools: None,
            asked: HashMap::new(),
            cut: Vec::new(),
            compacting: None,
            hooks: Vec::new(),
            running: None,
            ids: HashMap::new(),
        };
        let first = self.events.iter().find_map(|event| match &event.payload {
            EventPayload::ModelRequest { tools_blob, .. } => Some(tools_blob.clone()),
            _ => None,
        });
        for event in self.events.iter() {
            reader.read(event, first.as_ref());
        }
        reader.leave_hooks();
        reader.leave_cut();
        let mut steps = reader.into_steps();
        replaced(&mut steps, self.events);
        unsent_thinking(&mut steps);
        steps
    }
}

/// Say of each thought that the provider would not take back from which step on it is not
/// sent, unless something else had taken it out before.
fn unsent_thinking(steps: &mut [InspectedStep]) {
    for at in 0..steps.len() {
        let refused = steps[at]
            .events
            .iter()
            .any(|event| matches!(event.payload, EventPayload::ThinkingDropped { .. }));
        if !refused {
            continue;
        }
        // It covers every reply before it.
        for step in &mut steps[..at] {
            if step.kind == StepKind::Thinking && step.replaced_by.is_none_or(|by| by > at) {
                step.replaced_by = Some(at);
            }
        }
    }
}

/// Say of each step that an edit took out which one that was, and of each edit how much it
/// took out.
///
/// It reads the edits the way [`EditContextPolicy`](servo_agent_plugin_sdk::EditContextPolicy)
/// applies them, so what is said to be gone is what the model is not sent.
fn replaced(steps: &mut [InspectedStep], events: &[Arc<Event>]) {
    let mut edits: Vec<(u64, usize)> = Vec::new();
    for (at, step) in steps.iter().enumerate() {
        for (event, record) in step.events.iter().zip(&step.records) {
            if matches!(event.payload, EventPayload::ContextEdit { .. }) {
                edits.push((record.seq, at));
            }
        }
    }
    if edits.is_empty() {
        return;
    }
    edits.sort_unstable();
    let sizes = super::sizes(events);
    let by_seq: HashMap<u64, &Event> = events
        .iter()
        .filter_map(|event| Some((event.seq()?, &**event)))
        .collect();
    let mut pinned: HashSet<&MsgId> = HashSet::new();
    // Which edit has a message, as its place in `edits`.
    let mut taken: HashMap<&MsgId, usize> = HashMap::new();
    let mut first: HashMap<&MsgId, usize> = HashMap::new();
    let mut bytes = vec![0; steps.len()];
    for (place, (seq, at)) in edits.iter().enumerate() {
        let Some(EventPayload::ContextEdit { edit }) = by_seq.get(seq).map(|event| &event.payload)
        else {
            continue;
        };
        match (edit.op, &edit.text) {
            (ContextOp::Pin, _) => pinned.extend(&edit.msg_ids),
            (ContextOp::Unpin, _) => {
                for id in &edit.msg_ids {
                    pinned.remove(id);
                }
            }
            (ContextOp::Drop, _) | (ContextOp::Summarize, Some(_)) => {
                let mut folded = HashSet::new();
                for id in edit.msg_ids.iter().filter(|id| !pinned.contains(id)) {
                    match taken.insert(id, place) {
                        Some(before) => {
                            folded.insert(before);
                        }
                        None => {
                            first.insert(id, *at);
                            bytes[*at] += sizes.get(id).map_or(0, |(_, bytes)| *bytes);
                        }
                    }
                }
                // A summary that this one took in was all that was sent of what it had.
                for before in folded {
                    let (seq, summary) = edits[before];
                    if let Some(EventPayload::ContextEdit { edit }) =
                        by_seq.get(&seq).map(|event| &event.payload)
                    {
                        bytes[*at] += edit.text.as_ref().map_or(0, String::len);
                    }
                    let still = taken.values().any(|has| edits[*has].1 == summary);
                    let summary = &mut steps[summary];
                    if summary.kind == StepKind::Compaction
                        && !still
                        && summary.replaced_by.is_none()
                    {
                        summary.replaced_by = Some(*at);
                    }
                }
            }
            _ => {}
        }
    }
    for (step, bytes) in steps.iter_mut().zip(bytes) {
        step.replaced_bytes = bytes;
        let by = step
            .messages()
            .map(|id| first.get(id).copied())
            .collect::<Option<Vec<usize>>>();
        if let Some(by) = by.and_then(|by| by.last().copied()) {
            step.replaced_by = Some(by);
        }
    }
}

/// What a later record can name an earlier one by.
#[derive(PartialEq, Eq, Hash)]
enum Named {
    Call(CallId),
    Invocation(InvocationId),
    Approval(ApprovalId),
    Permission(PermissionId),
    Other(String),
}

struct Reader<'a> {
    log: &'a Log<'a>,
    agents: &'a mut Vec<InspectedAgent>,
    parent: Option<usize>,
    /// Every step that was begun. A step keeps its place here while the log is read, so
    /// that everything that names one by it stays right.
    steps: Vec<InspectedStep>,
    /// The places of those whose events went to another one, which are no steps any more.
    merged: HashSet<usize>,
    /// The message the steps come after now.
    head: Option<usize>,
    /// The message that opened the turn that runs.
    turn: Option<usize>,
    prompt: Option<(Sha256Hex, usize)>,
    /// The blob of the tools in force, which is none for the ones every build has.
    tools: Option<(Option<BlobRef>, usize)>,
    /// The tries at each request that has no reply yet.
    asked: HashMap<ReqId, Vec<Arc<Event>>>,
    /// The tries that were cut off, until something says what came of them.
    cut: Vec<Arc<Event>>,
    /// What hooks did about a call or a message that no record named yet.
    hooks: Vec<(HookPoint, Arc<Event>)>,
    /// The command that began last.
    running: Option<usize>,
    /// The compaction that is not over, and whether a summary took a place in it.
    compacting: Option<(usize, bool)>,
    ids: HashMap<Named, usize>,
}

impl Reader<'_> {
    fn read(&mut self, event: &Arc<Event>, first_tools: Option<&Option<BlobRef>>) {
        let event = Arc::clone(event);
        let over = match &event.payload {
            EventPayload::TurnStarted { .. } | EventPayload::SessionResumed { .. } => true,
            // One that has its summaries ends with whatever is done next. Until then, a
            // compaction and a turn can go on side by side.
            EventPayload::ModelRequest { .. }
            | EventPayload::ModelResponse { .. }
            | EventPayload::ToolStarted { .. }
            | EventPayload::CommandInvoked { .. } => {
                self.compacting.is_some_and(|(_, edited)| edited)
            }
            _ => false,
        };
        if over {
            self.compacting = None;
        }
        if matches!(event.payload, EventPayload::TurnFinished { .. }) {
            self.leave_hooks();
        }
        match &event.payload {
            EventPayload::SessionCreated {
                system_prompt_sha256,
                system_prompt_blob,
                ..
            } => {
                self.open(StepKind::Session, "", &event);
                self.prompt(system_prompt_sha256, system_prompt_blob, &event);
                if let Some(blob) = first_tools {
                    self.tools(blob.as_ref(), &event);
                }
            }
            EventPayload::SessionRenamed { .. } if !self.steps.is_empty() => self.note(0, &event),
            EventPayload::SessionResumed {
                system_prompt_sha256,
                system_prompt_blob,
                ..
            }
            | EventPayload::SessionReloaded {
                system_prompt_sha256,
                system_prompt_blob,
                ..
            }
            | EventPayload::PromptRenewed {
                system_prompt_sha256,
                system_prompt_blob,
                ..
            } => {
                self.open(StepKind::Event, "", &event);
                self.prompt(system_prompt_sha256, system_prompt_blob, &event);
            }

            EventPayload::MessageQueued { queue_id, text, .. } => {
                // It is on the message once there is one. Until then it waits, and is a step
                // of its own only if nothing ever comes of it.
                let step = self.open(StepKind::Event, text, &event);
                self.ids.insert(Named::Other(queue_id.to_string()), step);
            }
            EventPayload::MessageWithdrawn { queue_id, .. } => {
                self.note_at(&Named::Other(queue_id.to_string()), &event);
            }
            EventPayload::UserMessage {
                content, queue_id, ..
            }
            | EventPayload::OutsideMessage {
                content, queue_id, ..
            } => {
                let queued = queue_id
                    .as_ref()
                    .and_then(|id| self.ids.remove(&Named::Other(id.to_string())));
                let step = self.head(&words(content), &event);
                self.hooked(step, &[HookPoint::UserMessage]);
                if let Some(queued) = queued {
                    self.merge(queued, step);
                }
            }
            EventPayload::DeveloperMessage { content, quiet, .. } => {
                // What the model is told beside a message is a part of it, and the step
                // keeps the words of whoever wrote that.
                let beside = self.last().filter(|at| {
                    let step = &self.steps[*at];
                    step.kind == StepKind::Message
                        && step
                            .events
                            .iter()
                            .any(|event| matches!(&event.payload, EventPayload::UserMessage { .. }))
                });
                match beside.filter(|_| *quiet) {
                    Some(step) => self.note(step, &event),
                    None => {
                        self.head(content, &event);
                    }
                }
            }
            EventPayload::QuestionAnswered { said, .. } => {
                self.head(&said.content, &event);
            }
            EventPayload::AgentDirections { content, .. } => {
                self.head(&words(content), &event);
            }
            EventPayload::AgentReport { content, .. } => {
                // The notice that agents ended comes right before what they said, and the two
                // are one message to whoever reads them.
                let notice = self.last().filter(|at| {
                    let step = &self.steps[*at];
                    step.kind == StepKind::Message
                        && step.events.last().is_some_and(|event| {
                            matches!(
                                &event.payload,
                                EventPayload::DeveloperMessage {
                                    trigger: Some(WakeTrigger::Agents { .. }),
                                    ..
                                }
                            )
                        })
                });
                match notice {
                    Some(step) => {
                        content.clone_into(&mut self.steps[step].text);
                        self.note(step, &event);
                    }
                    None => {
                        self.head(content, &event);
                    }
                }
            }
            EventPayload::HookContext {
                event: point,
                content,
                ..
            } => {
                let words = hook_words(content).map_or(content.as_str(), |(_, words)| words);
                match point {
                    // Nothing of the turn that it is for is written down yet, or the model
                    // goes on because of it.
                    HookPoint::SessionStart | HookPoint::PreTurnEnd => {
                        self.head(words, &event);
                    }
                    _ => {
                        self.open(StepKind::Message, words, &event);
                    }
                }
            }
            EventPayload::TurnStarted { .. } => {
                self.turn = self.head;
                self.note_to(self.turn, &event);
            }
            EventPayload::TurnFinished { reason, .. } => {
                let opener = self.turn.take();
                self.note_to(opener, &event);
                if !matches!(reason, TurnReason::Completed) {
                    self.ended(opener, *reason, &event);
                }
                self.leave_cut();
            }

            EventPayload::ModelRequest {
                req_id, tools_blob, ..
            } => {
                self.tools(tools_blob.as_ref(), &event);
                let carried = [
                    self.prompt.as_ref().map(|(_, step)| *step),
                    self.tools.as_ref().map(|(_, step)| *step),
                ];
                for step in carried.into_iter().flatten() {
                    self.steps[step].requests += 1;
                }
                self.asked
                    .entry(req_id.clone())
                    .or_default()
                    .push(Arc::clone(&event));
            }
            EventPayload::ModelRetry { req_id, .. } | EventPayload::ModelError { req_id, .. } => {
                let asked = self.asked.get(req_id).cloned().unwrap_or_default();
                let step = self.open(StepKind::Event, "", &event);
                self.answers(step, &asked);
                self.cut_before(step);
                if matches!(&event.payload, EventPayload::ModelError { .. }) {
                    self.asked.remove(req_id);
                }
            }
            EventPayload::ModelResponse { req_id, blocks, .. } => {
                let asked = self.asked.remove(req_id).unwrap_or_default();
                let from = self.steps.len();
                for block in blocks {
                    self.block(block, &event);
                }
                if self.steps.len() == from {
                    self.open(StepKind::Reply, "", &event);
                }
                for step in from..self.steps.len() {
                    self.answers(step, &asked);
                }
                self.cut_before(from);
            }
            EventPayload::ModelUnfinished {
                req_id,
                purpose: None,
                ..
            } => {
                let reply = self.steps.iter().position(|step| {
                    step.events.iter().any(|event| {
                        matches!(&event.payload, EventPayload::ModelResponse { req_id: of, .. } if of == req_id)
                    })
                });
                match reply {
                    Some(step) => self.note(step, &event),
                    None => self.cut.push(event),
                }
            }

            EventPayload::ToolStarted { call_id, .. } => {
                let step = self.about(Some(&Named::Call(call_id.clone())), &event);
                self.hooked(step, BEFORE_A_CALL);
                self.running = Some(step);
            }
            EventPayload::ToolVetoed { call_id, .. } => {
                let step = self.about(Some(&Named::Call(call_id.clone())), &event);
                self.hooked(step, BEFORE_A_CALL);
            }
            EventPayload::ToolFinished { call_id, .. } => {
                // The hooks after a command run before its end is written down.
                let step = self.about(Some(&Named::Call(call_id.clone())), &event);
                self.hooked(step, &[HookPoint::ToolAfter]);
            }
            EventPayload::ShellStarted {
                shell_id, command, ..
            } => {
                let step = self.open(StepKind::Shell, command, &event);
                self.ids.insert(Named::Call(shell_id.clone()), step);
            }
            EventPayload::ShellFinished {
                shell_id, command, ..
            } => {
                let shell = Named::Call(shell_id.clone());
                if self.ids.contains_key(&shell) {
                    self.note_at(&shell, &event);
                } else {
                    self.open(StepKind::Shell, command, &event);
                }
            }
            EventPayload::CommandInvoked {
                call_id,
                invocation_id,
                ..
            } => {
                let call = call_id.clone().map(Named::Call);
                let step = self.about(call.as_ref(), &event);
                self.ids
                    .insert(Named::Invocation(invocation_id.clone()), step);
            }
            EventPayload::CommandFinished { invocation_id, .. } => {
                self.note_at(&Named::Invocation(invocation_id.clone()), &event);
            }
            EventPayload::ApprovalRequested {
                approval_id,
                call_id,
                ..
            } => {
                let step = self.about(Some(&Named::Call(call_id.clone())), &event);
                self.ids.insert(Named::Approval(approval_id.clone()), step);
            }
            EventPayload::ApprovalResolved { approval_id, .. } => {
                let step = self.about(Some(&Named::Approval(approval_id.clone())), &event);
                self.hooked(step, &[HookPoint::PermissionRequest]);
            }
            EventPayload::ModelSideRequest {
                req_id, purpose, ..
            } if purpose == REVIEW_PURPOSE => {
                // The review it is part of is recorded next, and says what it was about.
                let step = self.open(StepKind::Event, "", &event);
                self.ids.insert(asked_as(req_id), step);
            }
            EventPayload::ModelSideRequest { purpose, .. }
            | EventPayload::ModelUnfinished {
                purpose: Some(purpose),
                ..
            } if purpose == COMPACTION_PURPOSE => {
                // Every summary is asked for before the first is put in place.
                self.compacting = self.compacting.filter(|(_, edited)| !edited);
                self.compaction(&event);
            }
            EventPayload::ContextEdit { edit } if edit.op == ContextOp::Summarize => {
                let step = self.compaction(&event);
                self.compacting = Some((step, true));
            }
            EventPayload::Warning { code, .. } if code == NoticeKind::Compaction.as_str() => {
                self.compaction(&event);
                self.compacting = None;
            }
            // The host says the same of the turn that just ended, with what to do about it.
            EventPayload::Warning { code, .. }
                if code == TURN_FAILED
                    && self
                        .last()
                        .is_some_and(|at| self.steps[at].kind == StepKind::End) =>
            {
                self.note_to(self.last(), &event);
            }
            EventPayload::Notice {
                kind: NoticeKind::Compaction,
                ..
            } if self.compacting.is_some() => {
                self.compaction(&event);
                self.compacting = None;
            }
            EventPayload::PermissionReviewed {
                call_id,
                line,
                req_ids,
                ..
            } => {
                let known = call_id
                    .as_ref()
                    .and_then(|call| self.ids.get(&Named::Call(call.clone())).copied());
                let step = match known {
                    Some(step) => {
                        self.note(step, &event);
                        step
                    }
                    // One of a job, which belongs to no call.
                    None => self.open(StepKind::Event, line, &event),
                };
                for req_id in req_ids {
                    if let Some(asked) = self.ids.remove(&asked_as(req_id)) {
                        self.merge(asked, step);
                    }
                }
            }
            EventPayload::PermissionRequested {
                permission_id,
                call_id,
                line,
                ..
            } => {
                let step = match call_id {
                    Some(call) => self.about(Some(&Named::Call(call.clone())), &event),
                    // One that an agent or a shell of the person's asked.
                    None => self.open(StepKind::Event, line, &event),
                };
                self.ids
                    .insert(Named::Permission(permission_id.clone()), step);
            }
            EventPayload::PermissionResolved { permission_id, .. } => {
                let step = self.about(Some(&Named::Permission(permission_id.clone())), &event);
                self.hooked(step, &[HookPoint::PermissionRequest]);
            }
            EventPayload::QuestionRequested {
                question_id,
                call_id,
                ..
            } => {
                let step = self.about(Some(&Named::Call(call_id.clone())), &event);
                self.ids.insert(Named::Other(question_id.to_string()), step);
            }
            EventPayload::QuestionResolved { question_id, .. } => {
                self.note_at(&Named::Other(question_id.to_string()), &event);
            }
            EventPayload::McpElicitationRequested {
                server,
                request_id,
                message,
                ..
            } => {
                let step = self.open(StepKind::Event, message, &event);
                self.ids.insert(elicitation(server, request_id), step);
            }
            EventPayload::McpElicitationResolved {
                server, request_id, ..
            } => self.note_at(&elicitation(server, request_id), &event),

            EventPayload::AgentQueued { id, label, .. } => {
                let known = Named::Other(format!("agent {id}"));
                if self.ids.contains_key(&known) {
                    // It is told to go on. Its own row has the whole of what it did.
                    let agent = self
                        .ids
                        .get(&known)
                        .and_then(|step| self.steps[*step].agent);
                    let step = self.open(StepKind::Event, label, &event);
                    self.steps[step].agent = agent;
                } else {
                    let step = self.agent(label, &event);
                    self.ids.insert(known, step);
                }
            }
            EventPayload::ChildSpawned {
                child_id, agent_id, ..
            } => {
                let known = agent_id
                    .as_ref()
                    .and_then(|id| self.ids.get(&Named::Other(format!("agent {id}"))).copied());
                let step = match known {
                    Some(step) => {
                        self.note(step, &event);
                        step
                    }
                    None => self.agent("", &event),
                };
                if let Some(agent) = self.steps[step].agent {
                    self.agents[agent].session = Some(child_id.clone());
                }
            }
            EventPayload::AgentEnded {
                id,
                state,
                child_id,
                ..
            } => {
                let known = Named::Other(format!("agent {id}"));
                let agent = self
                    .ids
                    .get(&known)
                    .and_then(|step| self.steps[*step].agent);
                if let Some(agent) = agent {
                    self.agents[agent].state = Some(*state);
                    if let Some(child) = child_id {
                        self.agents[agent].session = Some(child.clone());
                    }
                }
                self.note_at(&known, &event);
            }

            EventPayload::HookCompleted { event: point, .. } => match point {
                // What it was about is written down next.
                HookPoint::UserMessage
                | HookPoint::ToolBefore
                | HookPoint::PermissionRequest
                | HookPoint::ToolAfter => self.hooks.push((*point, event)),
                HookPoint::TurnStart | HookPoint::TurnEnd => {
                    self.note_to(self.turn.or(self.head), &event);
                }
                _ => self.note_to(self.last(), &event),
            },
            EventPayload::PluginEvent { kind, data, .. } if kind == NETWORK_DENIED => {
                // Several commands can run at once, and the host says which one asked.
                let call = data.get("command_id").and_then(serde_json::Value::as_str);
                let call = call.map(|id| Named::Call(CallId::from(id)));
                let step = call.and_then(|call| self.ids.get(&call).copied());
                let step = step.or(self.running);
                self.note_to(step.or(self.last()), &event);
            }
            EventPayload::ThinkingDropped { .. } => {
                // The try that was refused comes right before it, and is why.
                let retry = self.last().filter(|at| {
                    let last = self.steps[*at].events.last();
                    last.is_some_and(|last| matches!(last.payload, EventPayload::ModelRetry { .. }))
                });
                match retry {
                    Some(step) => self.note(step, &event),
                    None => {
                        self.open(StepKind::Event, "", &event);
                    }
                }
            }
            // What a run wrote down beside the step it was at.
            EventPayload::PluginEvent { .. }
            | EventPayload::CommandReaped { .. }
            | EventPayload::SteerRefused { .. }
            | EventPayload::RunStarted { .. }
            | EventPayload::RunResult { .. }
            | EventPayload::RunEnded { .. } => {
                self.note_to(self.last(), &event);
            }
            _ => {
                self.open(StepKind::Event, "", &event);
            }
        }
    }

    /// Begin a step with `event`.
    fn open(&mut self, kind: StepKind, text: &str, event: &Arc<Event>) -> usize {
        let mut step = InspectedStep::new(kind, text);
        step.under = self.head;
        step.at_ms = event.ts().and_then(millis_of);
        step.clock = event.ts().and_then(local_clock).unwrap_or_default();
        self.steps.push(step);
        let at = self.steps.len() - 1;
        self.note(at, event);
        at
    }

    /// Put `event` on the compaction that goes on, or on one that begins with it.
    fn compaction(&mut self, event: &Arc<Event>) -> usize {
        if let Some((step, _)) = self.compacting {
            self.note(step, event);
            return step;
        }
        let step = self.open(StepKind::Compaction, "", event);
        self.compacting = Some((step, false));
        step
    }

    /// Put what the hooks at `points` did on the step at `at`, which they turned out to be
    /// about.
    fn hooked(&mut self, at: usize, points: &[HookPoint]) {
        let hooks = std::mem::take(&mut self.hooks);
        for (point, event) in hooks {
            match points.contains(&point) {
                true => self.note(at, &event),
                false => self.hooks.push((point, event)),
            }
        }
    }

    /// Put the hooks that nothing was heard of after on the last step.
    fn leave_hooks(&mut self) {
        for (_, event) in std::mem::take(&mut self.hooks) {
            self.note_to(self.last(), &event);
        }
    }

    /// Put the tries that were cut off on the step at `at`, which says what came of them.
    fn cut_before(&mut self, at: usize) {
        for event in std::mem::take(&mut self.cut) {
            self.note(at, &event);
        }
    }

    /// Put the tries that nothing came of on the last step.
    fn leave_cut(&mut self) {
        for event in std::mem::take(&mut self.cut) {
            self.note_to(self.last(), &event);
        }
    }

    /// Begin the step of the turn of `opener` having ended early, with the tries at the
    /// request that ended it when it was one.
    fn ended(&mut self, opener: Option<usize>, reason: TurnReason, event: &Arc<Event>) {
        let failed = |step: &InspectedStep| {
            step.kind == StepKind::Event
                && step.events.last().is_some_and(|event| {
                    matches!(
                        event.payload,
                        EventPayload::ModelRetry { .. } | EventPayload::ModelError { .. }
                    )
                })
        };
        // The last of them first.
        let tries: Vec<usize> = match reason {
            TurnReason::Error => (0..self.steps.len())
                .rev()
                .filter(|at| !self.merged.contains(at))
                .take_while(|at| failed(&self.steps[*at]))
                .collect(),
            _ => Vec::new(),
        };
        let request = self.last().and_then(|at| self.steps[at].request);
        let step = self.open(StepKind::End, "", event);
        self.steps[step].under = opener.or(self.steps[step].under);
        if let Some(&first) = tries.last() {
            self.steps[step].request = request;
            self.steps[step].at_ms = self.steps[first].at_ms;
            self.steps[step].clock = self.steps[first].clock.clone();
        }
        for at in tries {
            self.merge(at, step);
        }
    }

    /// Begin a step that the ones after it answer to.
    fn head(&mut self, text: &str, event: &Arc<Event>) -> usize {
        let step = self.open(StepKind::Message, text, event);
        self.steps[step].under = None;
        self.head = Some(step);
        step
    }

    /// Put `event` on the step at `at`, in its place among the ones it has.
    fn note(&mut self, at: usize, event: &Arc<Event>) {
        let Some(seq) = event.seq() else {
            return;
        };
        let mut record = StoredRecord::new(
            seq,
            event.payload.event_type(),
            self.log.lines.get(&seq).cloned(),
        );
        record.at_ms = event.ts().and_then(millis_of);
        record.clock = event.ts().and_then(local_clock).unwrap_or_default();
        let step = &mut self.steps[at];
        let place = step.records.partition_point(|record| record.seq < seq);
        if step
            .records
            .get(place)
            .is_some_and(|record| record.seq == seq)
        {
            return;
        }
        step.records.insert(place, record);
        step.events.insert(place, Arc::clone(event));
    }

    /// Put `event` on the step `at`, or on one of its own when there is none.
    fn note_to(&mut self, at: Option<usize>, event: &Arc<Event>) {
        match at {
            Some(at) => self.note(at, event),
            None => {
                self.open(StepKind::Event, "", event);
            }
        }
    }

    /// Put `event` on the step `named` names, or on one of its own when none is known.
    fn note_at(&mut self, named: &Named, event: &Arc<Event>) {
        self.about(Some(named), event);
    }

    fn about(&mut self, named: Option<&Named>, event: &Arc<Event>) -> usize {
        match named.and_then(|named| self.ids.get(named).copied()) {
            Some(step) => {
                self.note(step, event);
                step
            }
            None => self.open(StepKind::Event, "", event),
        }
    }

    /// Give what the step at `from` has to the one at `to`. It keeps its place until the
    /// list is done, so that no other step moves.
    ///
    /// Only a message that waited, a request of a review, or a try at a request is merged
    /// so, and what came meanwhile stays where it is.
    fn merge(&mut self, from: usize, to: usize) {
        self.merged.insert(from);
        for event in std::mem::take(&mut self.steps[from].events) {
            self.note(to, &event);
        }
    }

    /// The last step that was not merged into another.
    fn last(&self) -> Option<usize> {
        (0..self.steps.len())
            .rev()
            .find(|at| !self.merged.contains(at))
    }

    /// The steps without those that were merged, with each named by its place among them.
    fn into_steps(self) -> Vec<InspectedStep> {
        let mut places = Vec::with_capacity(self.steps.len());
        let mut kept = Vec::with_capacity(self.steps.len() - self.merged.len());
        for (at, mut step) in self.steps.into_iter().enumerate() {
            places.push(kept.len());
            if !self.merged.contains(&at) {
                // It is under one that came before it.
                step.under = step.under.map(|under| places[under]);
                kept.push(step);
            }
        }
        kept
    }

    /// One block of a reply, as the step it is.
    fn block(&mut self, block: &AssistantBlock, event: &Arc<Event>) {
        match block {
            AssistantBlock::Reasoning(thought) if thought.text.trim().is_empty() => {}
            AssistantBlock::Reasoning(thought) => {
                self.open(StepKind::Thinking, &thought.text, event);
            }
            AssistantBlock::Text(said) if said.text.trim().is_empty() => {}
            AssistantBlock::Text(said) => {
                self.open(StepKind::Reply, &said.text, event);
            }
            AssistantBlock::ToolCall(call) => {
                let asked: serde_json::Value =
                    serde_json::from_str(&call.arguments_raw).unwrap_or_default();
                let says = asked
                    .get("description")
                    .or_else(|| asked.get("command"))
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or(&call.arguments_raw);
                let step = self.open(StepKind::Command, says, event);
                self.ids.insert(Named::Call(call.call_id.clone()), step);
            }
            _ => {}
        }
    }

    /// Say that the step at `at` came of the request that was tried as `asked`.
    fn answers(&mut self, at: usize, asked: &[Arc<Event>]) {
        self.steps[at].request = asked.last().and_then(|event| event.seq());
        for event in asked {
            self.note(at, event);
        }
    }

    /// Begin a step for the prompt in `blob`, unless it is the one in force.
    fn prompt(&mut self, sha256: &Sha256Hex, blob: &BlobRef, event: &Arc<Event>) {
        if self.prompt.as_ref().is_some_and(|(held, _)| held == sha256) {
            return;
        }
        let seq = event.seq().unwrap_or_default();
        let text = match self.log.dir {
            Some(dir) => replay::blob_text(dir, blob, seq, "system prompt")
                .unwrap_or_else(|error| format!("It could not be read: {error}")),
            None => "It is not kept for this session".to_owned(),
        };
        let step = self.open(StepKind::SystemPrompt, &text, event);
        self.prompt = Some((sha256.clone(), step));
    }

    /// Begin a step for the tools in `blob`, unless they are the ones in force. Its text is
    /// the list as JSON.
    fn tools(&mut self, blob: Option<&BlobRef>, event: &Arc<Event>) {
        if self
            .tools
            .as_ref()
            .is_some_and(|(held, _)| held.as_ref() == blob)
        {
            return;
        }
        let seq = event.seq().unwrap_or_default();
        let tools = match (blob, self.log.dir) {
            (None, _) => Ok(replay::uncited_tools()),
            (Some(blob), Some(dir)) => {
                replay::blob_json::<Vec<ToolDefinition>>(dir, blob, seq, "tools")
                    .map_err(|error| format!("They could not be read: {error}"))
            }
            (Some(_), None) => Err("They are not kept for this session".to_owned()),
        };
        let text = match tools {
            Ok(tools) => serde_json::to_string(&tools).unwrap_or_default(),
            Err(why) => why,
        };
        let step = self.open(StepKind::Tools, &text, event);
        self.tools = Some((blob.cloned(), step));
    }

    /// Begin the step of an agent that nothing was heard of before.
    fn agent(&mut self, label: &str, event: &Arc<Event>) -> usize {
        let mut agent = InspectedAgent::new(label);
        agent.parent = self.parent;
        self.agents.push(agent);
        let step = self.open(StepKind::Agent, label, event);
        self.steps[step].agent = Some(self.agents.len() - 1);
        step
    }
}

/// What the reviewer was sent as `req_id`, as `folder` keeps it.
fn sent_review(folder: &Path, req_id: &ReqId) -> servo_agent_plugin_sdk::Result<SentReview> {
    let gone = |why: String| {
        servo_agent_plugin_sdk::Error::Other(format!(
            "what the reviewer was sent is not here: {why}"
        ))
    };
    let file = kept_at(folder, req_id).ok_or_else(|| gone("its id names no file".to_owned()))?;
    let text = std::fs::read_to_string(file).map_err(|error| gone(error.to_string()))?;
    let kept: Kept = serde_json::from_str(&text).map_err(|error| gone(error.to_string()))?;
    let questions = kept.questions.into_iter();
    Ok(SentReview::new(
        kept.instructions,
        kept.state,
        questions.map(|asked| (asked.id, asked.text)).collect(),
        text,
    ))
}

fn elicitation(server: &str, request: &str) -> Named {
    Named::Other(format!("elicitation {server} {request}"))
}

fn asked_as(req_id: &ReqId) -> Named {
    Named::Other(format!("request {req_id}"))
}

/// The words of a message, with the name of each file where it stands.
fn words(content: &[ContentPart]) -> String {
    content
        .iter()
        .map(|part| match part {
            ContentPart::Text { text } => text.clone(),
            ContentPart::Image { name, .. } => {
                format!("[{}]", name.as_deref().unwrap_or("image"))
            }
            ContentPart::Document { name, .. } | ContentPart::Audio { name, .. } => {
                format!("[{name}]")
            }
            _ => "[file]".to_owned(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The session an agent runs in, when it is not one of `seen` already: a log that names
/// itself, or one above it, is read once.
pub(super) fn next(agent: &InspectedAgent, seen: &[SessionId]) -> Option<SessionId> {
    agent
        .session
        .clone()
        .filter(|session| !seen.contains(session))
}

#[cfg(test)]
mod tests;
