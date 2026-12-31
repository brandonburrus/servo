//! The one incremental transcript reducer.
//!
//! Live sessions, resumed logs, frontends, and snapshot readers all fold the
//! same committed events through [`Transcript`]. Nothing here reads a clock,
//! touches the filesystem, or talks to a provider: it is a pure state machine
//! from events to conversation state, and [`Transcript::apply`] reports what
//! changed so a view can patch only the affected suffix.

use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

/// How the message that tells the model its folder changed begins. A plugin that
/// remembers what the model was shown starts again from there.
pub const FOLDER_MOVED_NOTE: &str = "This session's folder changed";

use crate::protocol::{
    ApprovalRecord, AssistantBlock, CallId, ContentPart, ContextEdit, Escalation, Event,
    EventPayload, ExecOutcome, ForkWorkspace, ForkedFiles, Message, MsgId, NetworkGrant,
    QuestionRecord, ReapedRecord, SessionInfo, SessionSnapshot, ShellRecord, ToolCall, TurnRecord,
    display_safe,
};

/// One entry in the conversation. Tool results have no message id of their own:
/// the log addresses them by `tool_call_id`.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub struct TranscriptEntry {
    pub id: Option<MsgId>,
    pub message: Message,
}

impl TranscriptEntry {
    #[must_use]
    pub fn new(id: Option<MsgId>, message: Message) -> Self {
        Self { id, message }
    }
}

/// What one [`Transcript::apply`] changed.
///
/// `first_changed` is the lowest entry index whose message or id changed, or
/// where an appended entry starts. History-only events leave it `None`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Change {
    pub first_changed: Option<usize>,
    pub appended: usize,
    pub session_changed: bool,
    pub history_changed: bool,
}

impl Change {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.first_changed.is_none() && !self.session_changed && !self.history_changed
    }

    with_fields!(
        with_first_changed => first_changed: Option<usize>,
        with_appended => appended: usize,
        with_session_changed => session_changed: bool,
        with_history_changed => history_changed: bool,
    );
}

/// What the model of a fork is told beside its new folder: whose files it has, what they
/// are, and what is not among them.
fn told_of_fork(fork: &ForkWorkspace) -> String {
    let source = safe_string(fork.source.clone());
    let branch = fork.branch.clone().map_or_else(String::new, |branch| {
        format!(", on branch {}", safe_string(branch))
    });
    let files = match fork.files {
        ForkedFiles::Turn => {
            "they were at the end of the conversation above, and not as they are there now"
        }
        _ => {
            "they were when the fork was made, which may not be how the conversation above left \
             them"
        }
    };
    let copied = match fork.base {
        Some(_) => {
            " The branch starts with a commit of the changes that were not committed there, so a \
             push or a pull request from it would include them."
        }
        None => "",
    };
    let except = match fork.included.is_empty() {
        true => String::new(),
        false => {
            let names = fork.included.iter().map(|name| safe_string(name.clone()));
            format!(", except {}", crate::joined(&names.collect::<Vec<_>>()))
        }
    };
    format!(
        " This session is a fork: a copy of the conversation in another session, which goes on \
         in {source}. This folder is a git worktree of its own{branch}. Its files started as \
         those in {source}, as {files}.{copied} Files that git ignores were not copied{except}, so dependencies \
         may have to be installed again. Work only in this folder: where the conversation names a path below \
         {source}, use the same path here."
    )
}

/// A conversation folded from committed events.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Transcript {
    session: Option<SessionInfo>,
    /// Shared, because what a session and those who show it hold is the same conversation.
    entries: Vec<Arc<TranscriptEntry>>,
    last_message_id: Option<MsgId>,
    turns: Vec<TurnRecord>,
    warnings: Vec<String>,
    model_errors: Vec<String>,
    retries: Vec<String>,
    reaped: Vec<ReapedRecord>,
    edits: Vec<ContextEdit>,
    approvals: Vec<ApprovalRecord>,
    questions: Vec<QuestionRecord>,
    /// Calls that have a result. A reply cut short keeps only these.
    #[serde(skip)]
    answered: HashSet<CallId>,
    /// Messages steered into a running turn, which a context view marks.
    #[serde(default)]
    steered: BTreeSet<MsgId>,
    /// Messages of the owner's that were for agents.
    directions: BTreeSet<MsgId>,
    /// The folder the session was moved from and the one it has, until the model
    /// is told.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    moved: Option<(String, String)>,
    /// Where the session was put when it was made as a fork, until the model is told.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    forked: Option<ForkWorkspace>,
    /// Interrupted replies waiting for results that may still arrive, as
    /// `(entry index, original blocks)`.
    #[serde(skip)]
    cut_short: Vec<(usize, Vec<AssistantBlock>)>,
    /// Number of entries that carry an id, kept incrementally so a request can
    /// record it without scanning the transcript.
    #[serde(skip)]
    identified: usize,
    /// Rolling hash of the identified ids in transcript order.
    #[serde(skip)]
    ids_hash: u64,
}

impl Default for Transcript {
    fn default() -> Self {
        Self {
            session: None,
            entries: Vec::new(),
            last_message_id: None,
            turns: Vec::new(),
            warnings: Vec::new(),
            model_errors: Vec::new(),
            retries: Vec::new(),
            reaped: Vec::new(),
            edits: Vec::new(),
            approvals: Vec::new(),
            questions: Vec::new(),
            answered: HashSet::new(),
            steered: BTreeSet::new(),
            directions: BTreeSet::new(),
            moved: None,
            forked: None,
            cut_short: Vec::new(),
            identified: 0,
            ids_hash: MESSAGE_IDS_HASH_SEED,
        }
    }
}

impl Transcript {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Fold a log, including unnumbered repairs. Callers that have a live
    /// stream of transient deltas filter to committed events first.
    #[must_use]
    pub fn from_events(events: impl IntoIterator<Item = Event>) -> Self {
        let mut transcript = Self::new();
        for event in events {
            transcript.apply(&event.payload);
        }
        transcript.finish();
        transcript
    }

    /// Fold borrowed events, cloning only what the transcript keeps.
    #[must_use]
    pub fn from_events_ref<'a>(events: impl IntoIterator<Item = &'a Event>) -> Self {
        let mut transcript = Self::new();
        for event in events {
            transcript.apply(&event.payload);
        }
        transcript.finish();
        transcript
    }

    /// Rebuild from a materialized snapshot, keeping its ids and history.
    #[must_use]
    pub fn from_snapshot(snapshot: SessionSnapshot) -> Self {
        let mut transcript = Self {
            session: snapshot.session,
            entries: snapshot
                .ids
                .into_iter()
                .zip(snapshot.messages)
                .map(|(id, message)| Arc::new(TranscriptEntry::new(id, message)))
                .collect(),
            last_message_id: snapshot.last_message_id,
            turns: snapshot.turns,
            warnings: snapshot.warnings,
            model_errors: snapshot.model_errors,
            retries: snapshot.retries,
            reaped: snapshot.reaped,
            edits: snapshot.edits,
            approvals: snapshot.approvals,
            questions: snapshot.questions,
            ..Self::default()
        };
        for entry in &transcript.entries {
            if let Some(id) = &entry.id {
                transcript.identified += 1;
                transcript.ids_hash = hash_message_id(transcript.ids_hash, id);
            }
        }
        transcript
    }

    /// Say the folder changed, ahead of the first message after it did. Not where
    /// the record stands: a turn cut off by a crash is closed after it, and
    /// nothing may stand between a call and its result.
    fn tell_of_move(&mut self, change: &mut Change) {
        let Some((from, to)) = self.moved.take() else {
            return;
        };
        let mut content = format!("{FOLDER_MOVED_NOTE} from {from} to {to}.");
        if let Some(fork) = self.forked.take() {
            content.push_str(&told_of_fork(&fork));
        }
        self.push_entry(None, Message::Developer { content });
        change.appended += 1;
    }

    /// Append one entry directly. Only for constructing a partial transcript in
    /// tests or a read-only view; live and replayed logs go through [`Self::apply`].
    #[doc(hidden)]
    pub fn push_entry(&mut self, id: Option<MsgId>, message: Message) {
        if let Some(id) = &id {
            self.last_message_id = Some(id.clone());
            self.identified += 1;
            self.ids_hash = hash_message_id(self.ids_hash, id);
        }
        self.entries
            .push(Arc::new(TranscriptEntry::new(id, message)));
    }

    /// Append one identified message. Only for constructing a partial transcript
    /// in tests or a read-only view; live and replayed logs go through [`Self::apply`].
    #[doc(hidden)]
    pub fn push(&mut self, (id, message): (MsgId, Message)) {
        self.push_entry(Some(id), message);
    }

    /// The ids a log or request can cite, in transcript order.
    pub fn logged_ids(&self) -> impl Iterator<Item = &MsgId> {
        self.entries.iter().filter_map(|entry| entry.id.as_ref())
    }

    /// How many entries carry an id, maintained in O(1).
    #[must_use]
    pub fn message_count(&self) -> usize {
        self.identified
    }

    /// Rolling hash of the identified ids in transcript order, maintained in
    /// O(1) per appended message.
    #[must_use]
    pub fn message_ids_hash(&self) -> u64 {
        self.ids_hash
    }

    /// The calls the latest assistant reply announced, or an empty list when
    /// there is no assistant reply.
    #[must_use]
    pub fn last_reply_calls(&self) -> Vec<ToolCall> {
        self.entries
            .iter()
            .rev()
            .find_map(|entry| match &entry.message {
                Message::Assistant { .. } => Some(entry.message.tool_calls()),
                _ => None,
            })
            .unwrap_or_default()
    }

    /// Tool results that follow the latest assistant reply.
    #[must_use]
    pub fn results_after_last_reply(&self) -> Vec<&CallId> {
        let start = self
            .entries
            .iter()
            .rposition(|entry| matches!(entry.message, Message::Assistant { .. }))
            .map_or(0, |index| index + 1);
        self.entries[start..]
            .iter()
            .filter_map(|entry| match &entry.message {
                Message::Tool { tool_call_id, .. } => Some(tool_call_id),
                _ => None,
            })
            .collect()
    }

    /// Apply one payload and report what moved.
    pub fn apply(&mut self, payload: &EventPayload) -> Change {
        let mut change = Change::default();
        match payload {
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
                self.session = Some(SessionInfo::new(
                    session_id.clone(),
                    safe_string(cwd.clone()),
                    safe_string(model.clone()),
                    safe_string(provider.clone()),
                    safe_string(api.clone()),
                    safe_string(executor.clone()),
                    safe_string(servo_version.clone()),
                    system_prompt_sha256.clone(),
                    reasoning_effort.clone(),
                ));
                change.session_changed = true;
            }
            EventPayload::SessionResumed {
                servo_version,
                system_prompt_sha256,
                model,
                provider,
                reasoning_effort,
                ..
            } => {
                if let Some(session) = self.session.as_mut() {
                    session.servo_version = safe_string(servo_version.clone());
                    session.system_prompt_sha256 = system_prompt_sha256.clone();
                    if let Some(model) = model {
                        session.model = safe_string(model.clone());
                    }
                    if let Some(provider) = provider {
                        session.provider = safe_string(provider.clone());
                    }
                    if let Some(reasoning_effort) = reasoning_effort {
                        session.reasoning_effort = Some(reasoning_effort.clone());
                    }
                    change.session_changed = true;
                }
            }
            EventPayload::PromptRenewed {
                system_prompt_sha256,
                ..
            } => {
                if let Some(session) = self.session.as_mut() {
                    session.system_prompt_sha256 = system_prompt_sha256.clone();
                    change.session_changed = true;
                }
            }
            EventPayload::ReasoningChanged { reasoning_effort } => {
                if let Some(session) = self.session.as_mut() {
                    session.reasoning_effort = reasoning_effort.clone();
                    change.session_changed = true;
                }
            }
            EventPayload::SessionReloaded {
                system_prompt_sha256,
                api,
                executor,
                reasoning_effort_cleared,
                ..
            } => {
                if let Some(session) = self.session.as_mut() {
                    session.system_prompt_sha256 = system_prompt_sha256.clone();
                    if *reasoning_effort_cleared {
                        session.reasoning_effort = None;
                    }
                    if let Some(api) = api {
                        session.api = safe_string(api.clone());
                    }
                    if let Some(executor) = executor {
                        session.executor = safe_string(executor.clone());
                    }
                    change.session_changed = true;
                }
            }
            EventPayload::ModelChanged {
                provider,
                model,
                api,
                ..
            } => {
                if let Some(session) = self.session.as_mut() {
                    session.model = safe_string(model.clone());
                    session.provider = safe_string(provider.clone());
                    session.api = safe_string(api.clone());
                    change.session_changed = true;
                }
            }
            EventPayload::SessionMoved { from, to, fork } => {
                if let Some(session) = self.session.as_mut() {
                    session.cwd = safe_string(to.clone());
                    change.session_changed = true;
                }
                // Told as one move from where the model last knew the folder to be,
                // and not at all when it is back there.
                let from = self
                    .moved
                    .take()
                    .map_or_else(|| safe_string(from.clone()), |(known, _)| known);
                let to = safe_string(to.clone());
                // One that is moved on before its first message is a fork all the same.
                self.forked = fork.clone().or(self.forked.take());
                self.moved = (from != to).then_some((from, to));
            }
            EventPayload::UserMessage {
                typed: _,
                msg_id,
                content,
                steered,
                ..
            } => {
                if *steered {
                    self.steered.insert(msg_id.clone());
                }
                change.first_changed = Some(self.entries.len());
                self.tell_of_move(&mut change);
                self.push_entry(
                    Some(msg_id.clone()),
                    Message::User {
                        content: safe_content(content.clone()),
                        name: None,
                    },
                );
                change.appended += 1;
            }
            EventPayload::OutsideMessage {
                msg_id,
                content,
                from,
                steered,
                ..
            } => {
                if *steered {
                    self.steered.insert(msg_id.clone());
                }
                change.first_changed = Some(self.entries.len());
                self.tell_of_move(&mut change);
                self.push_entry(
                    Some(msg_id.clone()),
                    Message::outside(safe_string(from.clone()), safe_content(content.clone())),
                );
                change.appended += 1;
            }
            EventPayload::DeveloperMessage {
                msg_id,
                content,
                steered,
                ..
            } => {
                if *steered {
                    self.steered.insert(msg_id.clone());
                }
                change.first_changed = Some(self.entries.len());
                self.tell_of_move(&mut change);
                self.push_entry(
                    Some(msg_id.clone()),
                    Message::Developer {
                        content: content.clone(),
                    },
                );
                change.appended += 1;
            }
            EventPayload::AgentReport {
                msg_id, content, ..
            }
            | EventPayload::HookContext {
                msg_id, content, ..
            } => {
                change.first_changed = Some(self.entries.len());
                self.push_entry(
                    Some(msg_id.clone()),
                    Message::Report {
                        content: content.clone(),
                    },
                );
                change.appended += 1;
            }
            EventPayload::AgentDirections {
                msg_id, content, ..
            } => {
                self.directions.insert(msg_id.clone());
                // Words that came into a running turn do not start one: they are steered
                // when the notice before them is.
                let before = self.last_message_id.as_ref();
                if before.is_some_and(|notice| self.steered.contains(notice)) {
                    self.steered.insert(msg_id.clone());
                }
                change.first_changed = Some(self.entries.len());
                self.push_entry(
                    Some(msg_id.clone()),
                    Message::User {
                        content: safe_content(content.clone()),
                        name: None,
                    },
                );
                change.appended += 1;
            }
            EventPayload::ModelResponse {
                msg_id,
                blocks,
                reasoning_details,
                reasoning_field,
                interrupted,
                ..
            } => {
                let original = safe_blocks(blocks.clone());
                let visible = if *interrupted {
                    let visible: Vec<_> = original
                        .iter()
                        .filter(|block| match block {
                            AssistantBlock::ToolCall(call) => self.answered.contains(&call.call_id),
                            _ => true,
                        })
                        .cloned()
                        .collect();
                    self.cut_short.push((self.entries.len(), original));
                    visible
                } else {
                    original
                };
                change.first_changed = Some(self.entries.len());
                // The structured reasoning is echoed back to the endpoint that
                // signed it, so it is carried exactly as recorded.
                self.push_entry(
                    Some(msg_id.clone()),
                    Message::Assistant {
                        blocks: visible,
                        reasoning_details: reasoning_details.clone(),
                        reasoning_field: *reasoning_field,
                        name: None,
                    },
                );
                change.appended += 1;
            }
            EventPayload::ShellFinished {
                msg_id,
                command,
                outcome,
                ..
            } => {
                change.first_changed = Some(self.entries.len());
                self.push_entry(
                    Some(msg_id.clone()),
                    Message::user(shell_message_text(
                        command,
                        outcome.exit_code,
                        outcome.signal,
                        outcome.timed_out,
                        outcome.interrupted,
                        outcome.duration_ms,
                        &outcome.output_inline,
                    )),
                );
                change.appended += 1;
            }
            EventPayload::ToolFinished {
                call_id,
                outcome,
                annotations,
                shell,
                shell_reset,
                parts,
                ..
            } => {
                self.answered.insert(call_id.clone());
                change.first_changed = Some(self.entries.len());
                self.entries.push(Arc::new(TranscriptEntry {
                    id: None,
                    message: Message::Tool {
                        tool_call_id: call_id.clone(),
                        content: std::iter::once(ContentPart::Text {
                            text: in_shell(call_result_text(outcome), shell, *shell_reset),
                        })
                        .chain(parts.iter().cloned())
                        .collect(),
                        is_error: outcome.is_error(),
                        annotations: annotations.clone(),
                    },
                }));
                change.appended += 1;
                self.refresh_cut_short(&mut change);
            }
            EventPayload::ToolVetoed {
                call_id,
                plugin,
                reason,
                content,
            } => {
                let told = match content {
                    Some(content) => display_safe(content).into_owned(),
                    None => format!(
                        "denied by {}: {}",
                        display_safe(plugin),
                        display_safe(reason)
                    ),
                };
                self.answered.insert(call_id.clone());
                change.first_changed = Some(self.entries.len());
                self.entries.push(Arc::new(TranscriptEntry {
                    id: None,
                    message: Message::tool(
                        call_id.clone(),
                        vec![ContentPart::Text { text: told }],
                        true,
                    ),
                }));
                change.appended += 1;
                self.refresh_cut_short(&mut change);
            }
            payload => {
                if self.record(payload) {
                    change.history_changed = true;
                }
            }
        }
        change
    }

    fn refresh_cut_short(&mut self, change: &mut Change) {
        for (index, original) in &self.cut_short {
            let visible: Vec<_> = original
                .iter()
                .filter(|block| match block {
                    AssistantBlock::ToolCall(call) => self.answered.contains(&call.call_id),
                    _ => true,
                })
                .cloned()
                .collect();
            let message = with_blocks(&self.entries[*index].message, visible);
            if self.entries[*index].message != message {
                Arc::make_mut(&mut self.entries[*index]).message = message;
                change.first_changed =
                    Some(change.first_changed.map_or(*index, |at| at.min(*index)));
            }
        }
    }

    /// Drop calls an interrupted reply never got a result for. Called after a
    /// complete log is folded; a live session calls it before reading state.
    pub fn finish(&mut self) {
        let cut_short = std::mem::take(&mut self.cut_short);
        for (index, original) in cut_short {
            let visible: Vec<_> = original
                .into_iter()
                .filter(|block| match block {
                    AssistantBlock::ToolCall(call) => self.answered.contains(&call.call_id),
                    _ => true,
                })
                .collect();
            let entry = Arc::make_mut(&mut self.entries[index]);
            entry.message = with_blocks(&entry.message, visible);
        }
    }

    /// Add what a payload says about the session's history. Returns whether
    /// anything changed.
    fn record(&mut self, payload: &EventPayload) -> bool {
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
                self.edits.push(ContextEdit::new(
                    edit.op,
                    edit.msg_ids.clone(),
                    edit.text.clone().map(safe_string),
                ));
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

    #[must_use]
    pub fn session(&self) -> Option<&SessionInfo> {
        self.session.as_ref()
    }

    /// The turns the log records, oldest first, without building a snapshot.
    #[must_use]
    pub fn turns(&self) -> &[TurnRecord] {
        &self.turns
    }

    #[must_use]
    pub fn entries(&self) -> &[Arc<TranscriptEntry>] {
        &self.entries
    }

    /// Hold the entries that are equal to those of `entries`, which another transcript of
    /// the same conversation holds, together with it. Looks from the newest back to the
    /// first that they hold together already.
    pub fn share(&mut self, entries: &[Arc<TranscriptEntry>]) {
        for (held, other) in self.entries.iter_mut().zip(entries).rev() {
            if Arc::ptr_eq(held, other) {
                break;
            }
            if held == other {
                *held = Arc::clone(other);
            }
        }
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[must_use]
    pub fn messages(&self) -> Vec<Message> {
        self.entries
            .iter()
            .map(|entry| entry.message.clone())
            .collect()
    }

    #[must_use]
    pub fn last_message_id(&self) -> Option<&MsgId> {
        self.last_message_id.as_ref()
    }

    /// The edits of the context, in log order.
    #[must_use]
    pub fn edits(&self) -> &[ContextEdit] {
        &self.edits
    }

    /// Whether the message holds what the owner told agents, and not this session.
    #[must_use]
    pub fn is_directions(&self, id: &MsgId) -> bool {
        self.directions.contains(id)
    }

    /// Whether the message was steered into a running turn.
    #[must_use]
    pub fn is_steered(&self, id: &MsgId) -> bool {
        self.steered.contains(id)
    }

    #[must_use]
    pub fn steered(&self) -> &BTreeSet<MsgId> {
        &self.steered
    }

    /// Build a snapshot, dropping calls an interrupted reply never answered.
    #[must_use]
    pub fn snapshot(&self) -> SessionSnapshot {
        let mut messages: Vec<Message> = self
            .entries
            .iter()
            .map(|entry| entry.message.clone())
            .collect();
        let ids: Vec<Option<MsgId>> = self.entries.iter().map(|entry| entry.id.clone()).collect();
        for (index, original) in &self.cut_short {
            let visible: Vec<_> = original
                .iter()
                .filter(|block| match block {
                    AssistantBlock::ToolCall(call) => self.answered.contains(&call.call_id),
                    _ => true,
                })
                .cloned()
                .collect();
            messages[*index] = with_blocks(&messages[*index], visible);
        }
        SessionSnapshot::new(
            self.session.clone(),
            messages,
            ids,
            self.turns.clone(),
            self.last_message_id.clone(),
            self.warnings.clone(),
            self.model_errors.clone(),
            self.retries.clone(),
            self.reaped.clone(),
            self.edits.clone(),
            self.approvals.clone(),
            self.questions.clone(),
        )
    }

    /// Consume the transcript into the wire-facing snapshot.
    #[must_use]
    pub fn into_snapshot(self) -> SessionSnapshot {
        let (messages, ids) = self
            .entries
            .into_iter()
            .map(|entry| {
                let entry = Arc::unwrap_or_clone(entry);
                (entry.message, entry.id)
            })
            .unzip();
        SessionSnapshot::new(
            self.session,
            messages,
            ids,
            self.turns,
            self.last_message_id,
            self.warnings,
            self.model_errors,
            self.retries,
            self.reaped,
            self.edits,
            self.approvals,
            self.questions,
        )
    }
}

/// The initial state of the rolling message-id hash (FNV-1a 64-bit).
pub const MESSAGE_IDS_HASH_SEED: u64 = 0xcbf2_9ce4_8422_2325;

/// Fold one message id into a rolling ids hash.
#[must_use]
pub fn hash_message_id(state: u64, id: &MsgId) -> u64 {
    let mut hash = state;
    for byte in id.as_str().as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash ^= 0xff;
    hash.wrapping_mul(0x0000_0100_0000_01b3)
}

/// The rolling hash of a sequence of message ids.
#[must_use]
pub fn message_ids_hash<'a>(ids: impl IntoIterator<Item = &'a MsgId>) -> u64 {
    ids.into_iter().fold(MESSAGE_IDS_HASH_SEED, hash_message_id)
}

/// The text the result of a `bash` call carries.
fn call_result_text(outcome: &ExecOutcome) -> String {
    let Some(job) = &outcome.job else {
        return tool_result_text(
            outcome.exit_code,
            outcome.signal,
            outcome.timed_out,
            outcome.interrupted,
            outcome.duration_ms,
            &outcome.output_inline,
        );
    };
    let mut text = format!(
        "running job={job} {:.1}s\n[This command reached the default time limit, so it goes on as \
         background job {job}. Nothing was stopped. A wake is armed for it, so you can safely end \
         your turn. `job logs {job}` shows its output and `job kill {job}` stops it.]",
        outcome.duration_ms as f64 / 1000.0
    );
    let output = display_safe(&outcome.output_inline);
    if !output.is_empty() {
        text.push('\n');
        text.push_str(&output);
    }
    text
}

/// The text a tool result carries.
#[must_use]
pub fn tool_result_text(
    exit_code: Option<i32>,
    signal: Option<i32>,
    timed_out: bool,
    interrupted: bool,
    duration_ms: u64,
    output: &str,
) -> String {
    let output = display_safe(output);
    let output = output.as_ref();
    if interrupted {
        let mut text = "interrupted by user".to_owned();
        if !output.is_empty() {
            text.push('\n');
            text.push_str(output);
        }
        return text;
    }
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

/// `result` with what its first line says about the named shell it ran in.
fn in_shell(mut result: String, shell: &ShellRecord, new: bool) -> String {
    if let Some(said) = shell.header(new) {
        let end = result.find('\n').unwrap_or(result.len());
        result.insert_str(end, &format!(" {said}"));
    }
    result
}

/// The header a tool result starts with: the exit code, the signal when there
/// was one, whether it timed out, and how long it took.
#[must_use]
pub fn result_header(
    exit_code: i32,
    signal: Option<i32>,
    timed_out: bool,
    duration_ms: u64,
) -> String {
    let mut header = format!("exit={exit_code}");
    if let Some(signal) = signal {
        header.push_str(&format!(" signal={signal}"));
    }
    if timed_out {
        header.push_str(" timeout");
    }
    header.push_str(&format!(" {:.1}s", duration_ms as f64 / 1000.0));
    header
}

/// The message a command a person ran becomes.
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn shell_message_text(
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

/// The tags of the blocks that Servo puts in a message. No body may hold one.
pub(crate) const BLOCK_TAGS: [&str; 4] = ["file", "skill", "shell", "github-reference"];

/// `body` with anything that could read as a tag of one of the blocks that Servo puts in a
/// message (`file`, `skill`, `shell`, `github-reference`) turned into text that is not one, so
/// that no body closes its own block or forges another.
#[must_use]
pub fn neutralised(body: &str) -> String {
    without_tags(body, &BLOCK_TAGS)
}

/// `body` with anything that could read as one of the two tags a block of one of `tags` is
/// made of turned into text that is not one, whatever case it is written in and whatever
/// follows its name: the model does not read tags the way a parser does, so
/// `<FILE path=` and `</file >` and `<file path = "x">` are as much a forgery of a
/// block as the exact spelling. Any `<file` or `</file` is changed, which also
/// changes the start of a name like `<filename>`: a mark in front of it is a small
/// price against a file that can close its own block.
pub(crate) fn without_tags(body: &str, tags: &[&str]) -> String {
    let named = |rest: &str| {
        tags.iter().any(|tag| {
            rest.get(..tag.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(tag))
        })
    };
    let mut out = String::with_capacity(body.len());
    let mut rest = body;
    while let Some(at) = rest.find('<') {
        out.push_str(&rest[..=at]);
        rest = &rest[at + 1..];
        if named(rest.strip_prefix('/').unwrap_or(rest)) {
            out.push('\\');
        }
    }
    out.push_str(rest);
    out
}

fn safe(value: &mut String) {
    if let std::borrow::Cow::Owned(clean) = display_safe(value) {
        *value = clean;
    }
}

/// Replace one recorded string with the text a surface may safely draw.
#[must_use]
pub fn safe_string(value: String) -> String {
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
            }
            | ContentPart::Audio {
                media_type, name, ..
            } => {
                safe(media_type);
                safe(name);
            }
        }
    }
    content
}

fn safe_call(mut call: ToolCall) -> ToolCall {
    safe(&mut call.name);
    safe(&mut call.arguments_raw);
    call
}

/// `message` with its blocks replaced and everything else it carries kept.
fn with_blocks(message: &Message, visible: Vec<AssistantBlock>) -> Message {
    let mut message = message.clone();
    if let Message::Assistant { blocks, .. } = &mut message {
        *blocks = visible;
    }
    message
}

fn safe_blocks(blocks: Vec<AssistantBlock>) -> Vec<AssistantBlock> {
    blocks
        .into_iter()
        .map(|block| match block {
            AssistantBlock::Text(mut block) => {
                safe(&mut block.text);
                AssistantBlock::Text(block)
            }
            AssistantBlock::Reasoning(mut block) => {
                safe(&mut block.text);
                AssistantBlock::Reasoning(block)
            }
            AssistantBlock::ToolCall(call) => AssistantBlock::ToolCall(safe_call(call)),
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

#[cfg(test)]
mod tests;
