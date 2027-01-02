//! What each event of a log means for a person: which block it starts, and which it changes.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use servo_agent_plugin_sdk::protocol::{
    CommandFacts, CommandNews, PlanFacts, WorkflowFacts, WorkflowNews,
};
use servo_agent_plugin_sdk::view::{
    AgentBlock, AnswerBlock, AttachedFile, Block, BlockId, BlockKind, BlockPart, BlockState,
    CanvasNote, CommandBlock, CommandOutput, CommandState, Counts, FailureBlock, GrantBlock,
    HookBlock, McpViewNews, NamedFile, NoteAbout, NoteBlock, OutsideBlock, PermissionBlock,
    PicturesBlock, Problem, PullNote, QuestionBlock, ReplyBlock, SandboxBlock, ServoCommand,
    SkillBlock, ThoughtBlock, TurnEndBlock, UserBlock, WarningBlock,
};
use servo_agent_plugin_sdk::{
    AgentState, ApprovalId, AssistantBlock, CallId, Composing, ContentPart, ErrorKind, Event,
    EventPayload, ExecOutcome, FinishReason, GrantDecision, GrantId, GrantRequest, InvocationId,
    MemoryCounts, ModelNames, MsgId, NoticeKind, PERMISSIONS_ID, PermissionAccess, PermissionId,
    PermissionMode, QuestionId, QuestionOutcome, QuestionStep, ReapOutcome, ReportedAgent, ReqId,
    ReviewResult, StoppedBy, ToolCall, ToolCallDelta, TransientPayload, TurnId, TurnReason, Usage,
    WakeTrigger, agent_answers, asked_line, display_safe, ended_caption, format_usd, held_line,
    hook_caption, hook_words, is_memory_alone, is_opening_text, is_skill_name, memory_sentence,
    memory_touches, model_error_hint, noted_agents, outside_words, question_in_brief,
    sending_session, skill_turns, split_mentions, wake_caption, woken_by,
};

use super::{Entry, output};
use crate::clock::millis_of;

/// How many of the Servo commands that a command ran are told by name.
const SERVO_MOST: u64 = 8;
/// The most characters of [`Block::text`] where the block has the whole elsewhere.
const LINE_MOST: usize = 200;
/// The place of a line that is there only until something is over.
const PASSING: u64 = u64::MAX;

/// What changed, for whoever watches.
#[derive(Clone, Debug)]
pub(crate) enum Said {
    Block(Arc<Block>),
    /// This block changed, and is not in memory any more.
    Again(BlockId),
    Text {
        id: BlockId,
        part: BlockPart,
        add: String,
    },
    Removed(BlockId),
    Plan(Box<PlanFacts>),
}

/// What is kept of a block beside its events, because they are too many to go through again.
#[derive(Clone, Debug, Default)]
pub(super) struct Fact {
    /// What the commands inside a command did.
    inside: Counts,
    /// How many Servo commands it ran.
    ran: u64,
    /// The tokens of a turn.
    tokens: (u64, u64),
}

/// A question of a workflow.
#[derive(Debug)]
struct WorkflowAsks {
    order: u64,
    /// The last block that belongs to it, which is the one with its choices once that is there.
    last: u64,
    news: WorkflowNews,
}

/// The blocks of one session, as of the last event.
#[derive(Debug, Default)]
pub(crate) struct Fold {
    /// Only the events of some blocks are gone through, to make those again.
    again: bool,
    entries: Vec<Entry>,
    facts: HashMap<u64, Fact>,
    /// The blocks that are not finished, and those of the turn that runs.
    held: BTreeMap<u64, Block>,
    /// The `seq` of the last event of the log, and of the one that is gone through now, or 0.
    last: u64,
    now: u32,
    at: Option<String>,

    turn: Option<Turn>,
    /// The turns gone through, by the `seq` they started with. Only to make blocks again.
    turns_seen: HashMap<u32, TurnId>,
    /// The messages since the last turn ended, and the blocks of those no turn has begun for.
    heard: Vec<(u32, MsgId)>,
    opening: Vec<u64>,
    request: Option<Request>,
    calls: HashMap<CallId, u64>,
    /// The start of a control sequence in the output of a call, until its end arrives.
    sequences: HashMap<CallId, String>,
    /// The Servo commands that run, and in which block.
    inside: HashMap<InvocationId, (u64, Option<Inside>)>,
    /// The block of each open question, and whether it goes with the turn that is running.
    questions: HashMap<QuestionId, (u64, bool)>,
    permissions: HashMap<PermissionId, (u64, bool)>,
    approvals: HashMap<ApprovalId, u64>,
    /// The same for the questions about ports.
    grants: HashMap<GrantId, (u64, bool)>,
    /// The files that the owner is asked whether a call may download.
    wanted: HashMap<GrantId, CallId>,
    /// How many it may, until its command is over.
    taking: HashMap<u64, u64>,
    agents: HashMap<String, Agent>,
    /// The owner's last message.
    user: Option<u64>,
    /// What the sessions that wrote to this one are called, by ID, and the event that said so.
    senders: BTreeMap<String, (u32, Option<String>)>,
    /// The owner's message that set the newest goal, and the line that started the newest workflow.
    goal: Option<u64>,
    workflow: Option<u64>,
    /// The newest plan of the session, as it stands.
    plan: Option<PlanFacts>,
    /// The newest question of a workflow, until it has an answer.
    workflow_asks: Option<WorkflowAsks>,
    /// The answers gone through, by `seq`. Only to make blocks again.
    workflow_answers: HashMap<u32, String>,
    /// The model in use, and the event that last said which one the owner chose.
    model: String,
    main: Option<(u32, String)>,
    /// The event that said last which provider and model are asked, and which.
    asked: Option<(u32, String, String)>,
    /// Whether anybody has said anything. What is set before that is how the session starts.
    begun: bool,
    /// The call that the reviewer held back, until the owner is asked about it.
    flagged: Option<CallId>,
    /// What the last failed request said, until the next turn.
    failure: Option<String>,
    /// The line that says that a compaction runs.
    compacting: Option<u64>,
    said: Vec<Change>,
}

#[derive(Debug)]
enum Change {
    Block(u64),
    Text(u64, BlockPart, String),
    Removed(u64),
    Plan,
}

#[derive(Debug)]
struct Turn {
    seq: u32,
    id: TurnId,
    began: Option<u64>,
    input: u64,
    output: u64,
}

/// The request whose answer is due or has just arrived.
#[derive(Debug)]
struct Request {
    seq: u32,
    id: ReqId,
    at: Option<String>,
    /// What has arrived of the answer, by its place.
    parts: Vec<Part>,
}

/// A part of a reply that is being written.
#[derive(Debug)]
struct Part {
    index: Option<u32>,
    of: PartOf,
    /// Whether there is a block for it yet.
    shown: bool,
}

#[derive(Debug)]
enum PartOf {
    /// With the blank text it starts with, for which no block is made.
    Reply(String),
    Thought(String),
    Call(u32, Box<Composing>),
}

/// What a command inside another one counts as.
#[derive(Clone, Copy, Debug)]
enum Inside {
    Job,
    Mcp,
    AgentStarted,
    WebPage,
    Browser,
    Picture,
}

#[derive(Debug, Default)]
struct Agent {
    queued: Option<u32>,
    ended: Option<u32>,
    label: Option<String>,
    state: Option<AgentState>,
    began: Option<u64>,
    over: Option<u64>,
}

impl Fold {
    /// A fold that makes some blocks again from their events alone.
    pub(super) fn again() -> Self {
        Self {
            again: true,
            begun: true,
            ..Self::default()
        }
    }

    pub(super) fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub(super) fn fact(&self, order: u64) -> Option<&Fact> {
        self.facts.get(&order)
    }

    /// The block at `order`, if it is still in memory.
    pub(super) fn in_memory(&self, order: u64) -> Option<Block> {
        let block = self.held.get(&order)?;
        Some(self.finished(order, block))
    }

    pub(super) fn at(&self, order: u64) -> Option<usize> {
        self.entries
            .binary_search_by_key(&order, |entry| entry.order)
            .ok()
    }

    /// The plan that is written, waits, or is worked on.
    pub(super) fn plan(&self) -> Option<Box<PlanFacts>> {
        let open = self.plan.as_ref().filter(|plan| plan.is_open());
        open.cloned().map(Box::new)
    }

    /// The `seq` of the last event of the log.
    pub(crate) fn position(&self) -> u64 {
        self.last
    }

    /// The block of `entry`, once the events of it were gone through.
    pub(super) fn take(&mut self, entry: &Entry, fact: Option<&Fact>) -> Option<Block> {
        let mut block = self.held.remove(&entry.order)?;
        let answer = |seq| self.workflow_answers.get(seq);
        if let Some(text) = entry.links.iter().find_map(answer) {
            block.text.clone_from(text);
        }
        block.seq = entry.seqs();
        block.turn = None;
        if entry.turn > 0 {
            block.turn = self.turns_seen.get(&entry.turn).cloned();
        }
        complete(&mut block, fact);
        Some(block)
    }

    /// `block` with what is kept beside it.
    fn finished(&self, order: u64, block: &Block) -> Block {
        let mut block = block.clone();
        if let Some(at) = self.at(order) {
            block.seq = self.entries[at].seqs();
        }
        complete(&mut block, self.facts.get(&order));
        block
    }

    /// Go through one event, which nobody watches.
    pub(crate) fn apply(&mut self, event: &Event) {
        self.go_through(event);
        self.said.clear();
        self.let_go();
    }

    /// Go through one event, and say what it changed.
    pub(crate) fn watched(&mut self, event: &Event) -> Vec<Said> {
        self.go_through(event);
        let said = std::mem::take(&mut self.said);
        let mut told = Vec::with_capacity(said.len());
        for (at, change) in said.iter().enumerate() {
            let again = |later: &Change| matches!((change, later), (Change::Block(a), Change::Block(b) | Change::Removed(b)) if a == b);
            if said[at + 1..].iter().any(again) {
                continue;
            }
            told.push(match change {
                Change::Block(order) => self.said_now(*order),
                Change::Text(order, part, add) => Said::Text {
                    id: BlockId::at(*order),
                    part: *part,
                    add: add.clone(),
                },
                Change::Removed(order) => Said::Removed(BlockId::at(*order)),
                Change::Plan => match &self.plan {
                    Some(plan) => Said::Plan(Box::new(plan.clone())),
                    None => continue,
                },
            });
        }
        self.let_go();
        told
    }

    /// Go on after a gap: `committed` is what the log got since the last event, and `under_way`
    /// all that is written of what is not in the log yet. Says which blocks changed.
    pub(crate) fn go_on(&mut self, committed: &[Arc<Event>], under_way: &[Event]) -> Vec<Said> {
        committed.iter().for_each(|event| self.go_through(event));
        self.now = 0;
        self.unwritten();
        self.unprinted();
        under_way.iter().for_each(|event| self.go_through(event));
        let mut told = Vec::new();
        let mut seen = HashSet::new();
        let mut is_planned = false;
        for change in std::mem::take(&mut self.said) {
            let order = match change {
                Change::Block(order) | Change::Text(order, ..) | Change::Removed(order) => order,
                Change::Plan => {
                    is_planned = true;
                    continue;
                }
            };
            if seen.insert(order) {
                told.push(self.said_now(order));
            }
        }
        if is_planned && let Some(plan) = &self.plan {
            told.push(Said::Plan(Box::new(plan.clone())));
        }
        self.let_go();
        told
    }

    /// The block at `order` as it is now.
    fn said_now(&self, order: u64) -> Said {
        let id = BlockId::at(order);
        match self.in_memory(order) {
            Some(block) => Said::Block(Arc::new(block)),
            None if self.at(order).is_some() => Said::Again(id),
            None => Said::Removed(id),
        }
    }

    /// Nothing more happens in this log: whatever is unfinished was left like that.
    pub(crate) fn over(&mut self) {
        self.now = 0;
        self.leave_unfinished();
        let live: Vec<u64> = self.live().collect();
        for order in live {
            self.change(order, |block| {
                // A command of the owner goes on when a turn ends, and here it ends too.
                if let BlockKind::Shell(it) = &mut block.kind {
                    it.ran = CommandState::Stopped;
                }
                block.state = BlockState::Done;
            });
        }
        self.said.clear();
    }

    #[cfg(test)]
    pub(super) fn held_none(&self) -> bool {
        self.held.is_empty()
    }

    /// Whether the block at `order` is a question that has no answer yet.
    pub(super) fn is_asked(&self, order: u64) -> bool {
        self.questions.values().any(|(at, _)| *at == order)
    }

    fn live(&self) -> impl Iterator<Item = u64> {
        let live = self.held.iter();
        let live = live.filter(|(_, block)| block.state == BlockState::Live);
        live.map(|(order, _)| *order)
    }

    /// Forget the blocks that can be made again.
    fn let_go(&mut self) {
        if self.turn.is_none() && !self.again {
            self.held.retain(|_, block| block.state == BlockState::Live);
        }
    }

    fn go_through(&mut self, event: &Event) {
        self.now = 0;
        if let Some(stamp) = &event.stamp {
            self.last = stamp.seq;
            // A log of more events than this has no blocks past them.
            let Ok(now) = u32::try_from(stamp.seq) else {
                return;
            };
            self.now = now;
            self.at = Some(stamp.ts.clone());
        }
        match &event.payload {
            EventPayload::Transient(payload) => self.passing(payload),
            payload => self.committed(payload),
        }
    }

    fn millis(&self) -> Option<u64> {
        self.at.as_deref().and_then(millis_of)
    }

    // ---- The index ----

    /// Put a block of `kind` at `order`, made from the events `links` and this one, in place
    /// of any that is there.
    fn put(&mut self, order: u64, kind: BlockKind, text: impl Into<String>, links: &[u32]) {
        let mut block = Block::new(BlockId::at(order), kind, text);
        block.at.clone_from(&self.at);
        block.turn = self.turn.as_ref().map(|turn| turn.id.clone());
        let mut links: Vec<u32> = links.iter().copied().filter(|seq| *seq > 0).collect();
        links.extend((self.now > 0).then_some(self.now));
        links.sort_unstable();
        links.dedup();
        let entry = Entry {
            order,
            turn: self.turn.as_ref().map_or(0, |turn| turn.seq),
            links: links.into(),
        };
        match self.entries.binary_search_by_key(&order, |it| it.order) {
            Ok(at) => self.entries[at] = entry,
            Err(at) => self.entries.insert(at, entry),
        }
        self.held.insert(order, block);
        self.said.push(Change::Block(order));
    }

    /// Put a block that this event alone starts.
    fn add(&mut self, kind: BlockKind, text: impl Into<String>) -> u64 {
        let order = self.here(0);
        self.put(order, kind, text, &[]);
        order
    }

    /// The order of the block at `place` of those that this event starts.
    fn here(&self, place: u64) -> u64 {
        BlockId::new(u64::from(self.now), place).order()
    }

    /// Change the block at `order` for what this event says. One that is not in memory is
    /// changed when it is made again.
    fn change(&mut self, order: u64, change: impl FnOnce(&mut Block)) {
        let Some(at) = self.at(order) else {
            return;
        };
        let entry = &mut self.entries[at];
        if self.now > 0 && !entry.links.contains(&self.now) {
            let mut links = std::mem::take(&mut entry.links).into_vec();
            links.push(self.now);
            entry.links = links.into();
        }
        if let Some(block) = self.held.get_mut(&order) {
            change(block);
        }
        self.said.push(Change::Block(order));
    }

    fn remove(&mut self, order: u64) {
        let Some(at) = self.at(order) else {
            return;
        };
        self.entries.remove(at);
        self.held.remove(&order);
        self.facts.remove(&order);
        self.said.push(Change::Removed(order));
    }

    // ---- What the log holds ----

    fn committed(&mut self, payload: &EventPayload) {
        match payload {
            EventPayload::SessionCreated {
                provider, model, ..
            } => {
                self.asks(provider, model);
                self.chosen(format!("{provider}/{model}"));
            }
            EventPayload::SessionResumed {
                model: Some(model),
                provider,
                ..
            } => {
                let known = self.asked.as_ref().map(|(_, provider, _)| provider.clone());
                self.asks(&provider.clone().or(known).unwrap_or_default(), model);
                let model = match provider {
                    Some(provider) => format!("{provider}/{model}"),
                    None => model.clone(),
                };
                if self.model != model {
                    self.set(
                        NoteAbout::Model,
                        format!("Model: {model}"),
                        vec![model.clone()],
                    );
                }
                self.chosen(model);
            }
            EventPayload::ModelChanged {
                provider,
                model,
                reason,
                from,
                ..
            } => {
                self.asks(provider, model);
                let model = format!("{provider}/{model}");
                if reason.is_owner() {
                    self.set(
                        NoteAbout::Model,
                        format!("Model: {model}"),
                        vec![model.clone()],
                    );
                    return self.chosen(model);
                }
                let left = from.as_ref();
                let left = left.map(|from| format!("{}/{}", from.provider, from.model));
                self.backed_up(payload, left.into_iter().chain([model.clone()]).collect());
                self.model = model;
            }
            EventPayload::ModelBackupSkipped {
                provider, model, ..
            } => self.backed_up(payload, vec![format!("{provider}/{model}")]),
            EventPayload::ReasoningChanged { reasoning_effort } => {
                let effort = reasoning_effort.as_ref().map(ToString::to_string);
                let effort = effort.unwrap_or_else(|| "the model's own".to_owned());
                self.set(NoteAbout::Effort, format!("Effort: {effort}"), Vec::new());
            }
            EventPayload::PermissionModeChanged { mode } => {
                let mode: &PermissionMode = mode;
                let text = format!("Permission mode: {}", mode.as_str());
                self.set(NoteAbout::Mode, text, Vec::new());
            }
            EventPayload::BudgetChanged { cost_micros } => {
                self.set(NoteAbout::Budget, budget_words(*cost_micros), Vec::new());
            }
            EventPayload::SessionRenamed {
                title,
                generated: false,
            } => {
                let text = format!("Renamed to {}", safe(title));
                self.set(NoteAbout::Name, text, Vec::new());
            }
            EventPayload::SessionAsked {
                title,
                question,
                problem,
                ..
            } => {
                let unanswered = problem.as_ref().map_or("", |_| " (not answered)");
                let line = asked_line(title.as_deref(), question);
                self.note(NoteAbout::Session, safe(&format!("{line}{unanswered}")));
            }
            EventPayload::SessionHeld {
                from,
                title,
                limits,
                instead_of,
            } => {
                self.senders
                    .insert(from.to_string(), (self.now, title.as_deref().map(safe)));
                if let Some(before) = instead_of {
                    let line = held_line(title.as_deref(), *before, limits.mode);
                    self.note(NoteAbout::Session, safe(&line));
                }
            }
            EventPayload::UserMessage {
                msg_id,
                content,
                typed,
                drafted,
                keyed: _,
                steered,
                queue_id,
            } => {
                let (message, files, skills) =
                    said_by_owner(content, typed.as_deref().filter(|_| !drafted));
                let mut user = UserBlock::default();
                user.msg_id = Some(msg_id.clone());
                user.files = files;
                user.attachments = content.iter().filter_map(AttachedFile::of).collect();
                user.skills = skills;
                user.steered = *steered;
                user.queue_id.clone_from(queue_id);
                if *drafted {
                    user.handed_off = Some(safe(typed.as_deref().unwrap_or_default()));
                }
                let text = line_or(&message, "A message with files");
                user.message = message;
                self.message(msg_id, BlockKind::User(user), text);
                self.user = Some(self.here(0));
            }
            EventPayload::OutsideMessage {
                msg_id,
                content,
                from,
                steered,
                queue_id,
            } => {
                let content = outside_words(content);
                let mut outside = OutsideBlock::default();
                outside.msg_id = Some(msg_id.clone());
                let sender = sending_session(from).and_then(|id| self.senders.get(id).cloned());
                let (named_by, title) = sender.unwrap_or_default();
                outside.from = title.unwrap_or_else(|| safe(from));
                outside.message = words(content);
                outside.attachments = content.iter().filter_map(AttachedFile::of).collect();
                outside.steered = *steered;
                outside.queue_id.clone_from(queue_id);
                let text = format!("From {}: {}", outside.from, line(&outside.message));
                let order = self.message(msg_id, BlockKind::Outside(outside), text);
                self.needs(order, named_by);
            }
            EventPayload::DeveloperMessage {
                content,
                quiet: true,
                ..
            } => self.names_agents(content),
            EventPayload::DeveloperMessage {
                content,
                trigger,
                steered,
                ..
            } => self.told_by_servo(content, trigger.as_ref(), *steered),
            EventPayload::HookContext { quiet: true, .. } => {}
            EventPayload::HookContext { handler, .. } if is_opening_text(handler) => {}
            EventPayload::HookContext {
                event,
                name,
                content,
                ..
            } => {
                let words = hook_words(content).map_or(content.as_str(), |(_, words)| words);
                let hook = HookBlock::new(safe(name), *event, safe(words.trim()));
                let text = safe(&hook_caption(*event, name, content));
                self.add(BlockKind::Hook(hook), text);
            }
            EventPayload::AgentQueued { id, label, .. } => {
                let agent = Agent {
                    queued: Some(self.now),
                    label: Some(safe(label)),
                    began: self.millis(),
                    ..Agent::default()
                };
                self.agents.insert(id.clone(), agent);
            }
            EventPayload::AgentEnded {
                id,
                state,
                reported: false,
                ..
            } => {
                let (now, over) = (self.now, self.millis());
                let agent = self.agents.entry(id.clone()).or_default();
                agent.ended = Some(now);
                agent.state = Some(*state);
                agent.over = over;
            }
            EventPayload::AgentReport {
                content, agents, ..
            } => self.reported(content, agents),
            EventPayload::TurnStarted { turn_id } => self.turn_started(turn_id),
            EventPayload::TurnFinished {
                turn_id,
                reason,
                stopped_by,
            } => self.turn_finished(turn_id, *reason, stopped_by.as_ref()),
            EventPayload::ModelRequest {
                req_id,
                provider,
                model,
                ..
            } => {
                self.asks(provider, model);
                self.unwritten();
                self.request = Some(Request {
                    seq: self.now,
                    id: req_id.clone(),
                    at: self.at.clone(),
                    parts: Vec::new(),
                });
            }
            EventPayload::ModelRetry { .. } => self.unwritten(),
            EventPayload::ModelResponse {
                req_id,
                blocks,
                thought_ms,
                finish_reason,
                usage,
                interrupted,
                ..
            } => {
                let cut = match finish_reason.as_str() {
                    _ if *interrupted => Some("interrupted"),
                    FinishReason::STOP | FinishReason::TOOL_CALLS => None,
                    other => Some(other),
                };
                self.answered(req_id, blocks, *thought_ms, cut, usage);
            }
            EventPayload::ModelError {
                error_kind,
                status,
                message,
                ..
            } => {
                self.unwritten();
                self.failure = Some(message.clone());
                let mut failure = FailureBlock::default();
                failure.hint = Some(model_error_hint(error_kind, *status).to_owned());
                failure.retryable = passes(error_kind.as_str(), *status);
                failure.cause = Some(ErrorKind::new(safe(error_kind.as_str())));
                let mut said_by = 0;
                if let Some((seq, provider, model)) = &self.asked {
                    said_by = *seq;
                    failure.provider = Some(safe(provider));
                    failure.model = Some(safe(model));
                }
                let text = format!("the model failed: {}", safe(message));
                let order = self.here(0);
                self.put(order, BlockKind::Failure(failure), text, &[said_by]);
            }
            _ => self.done(payload),
        }
    }

    /// From this event on, `model` of `provider` is asked.
    fn asks(&mut self, provider: &str, model: &str) {
        self.asked = Some((self.now, provider.to_owned(), model.to_owned()));
    }

    /// The commands, and what was asked and said about them.
    fn done(&mut self, payload: &EventPayload) {
        match payload {
            EventPayload::ToolStarted {
                call_id,
                description,
                command,
                shell,
                ..
            } => {
                let order = match self.calls.get(call_id) {
                    Some(order) => *order,
                    None => {
                        let order = self.here(0);
                        let mut call = CommandBlock::default();
                        call.call_id = Some(call_id.clone());
                        self.put(order, BlockKind::Command(call), "", &[]);
                        self.calls.insert(call_id.clone(), order);
                        order
                    }
                };
                let at = self.at.clone();
                self.command(order, |block, it| {
                    it.command = safe(command);
                    it.description = Some(safe(description)).filter(|it| !it.trim().is_empty());
                    it.shell = shell.as_deref().map(safe);
                    it.ran = CommandState::Running;
                    block.at = at;
                    block.state = BlockState::Live;
                });
            }
            EventPayload::ToolFinished {
                call_id,
                outcome,
                cwd,
                annotations,
                parts,
                ..
            } => {
                self.sequences.remove(call_id);
                let Some(order) = self.calls.get(call_id).copied() else {
                    return;
                };
                let dir = cwd.as_deref().map(safe);
                let now = self.now;
                let mut memories = memory_touches(annotations);
                for touch in &mut memories {
                    touch.name = safe(&touch.name);
                    touch.about = safe(&touch.about);
                }
                self.command(order, |block, it| {
                    it.dir = dir;
                    it.memories = memories;
                    it.pictures = parts.iter().filter_map(AttachedFile::of).collect();
                    ended(block, it, outcome, now);
                });
                self.loaded_skill(order);
            }
            EventPayload::PicturesShown {
                pictures, compare, ..
            } => {
                let mut shown = PicturesBlock::default();
                shown.compare = *compare;
                shown.pictures.clone_from(pictures);
                for picture in &mut shown.pictures {
                    picture.name = line(&safe(&picture.name));
                    picture.caption = picture.caption.as_deref().map(|it| line(&safe(it)));
                }
                let names: Vec<_> = shown.pictures.iter().map(|it| it.name.as_str()).collect();
                let text = names.join(", ");
                self.add(BlockKind::Pictures(shown), text);
            }
            EventPayload::ToolVetoed {
                call_id,
                plugin,
                reason,
                ..
            } => self.vetoed(call_id, plugin, reason),
            EventPayload::PermissionReviewed {
                call_id, result, ..
            } => {
                let flagged = call_id.clone();
                self.flagged = flagged.filter(|_| *result == ReviewResult::Flag);
            }
            EventPayload::ShellStarted {
                shell_id, command, ..
            } => {
                self.begun = true;
                let mut shell = CommandBlock::default();
                shell.call_id = Some(shell_id.clone());
                shell.command = safe(command);
                shell.ran = CommandState::Running;
                let text = format!("!{}", line(&shell.command));
                let order = self.add(BlockKind::Shell(shell), text);
                self.change(order, |block| block.state = BlockState::Live);
                self.calls.insert(shell_id.clone(), order);
            }
            EventPayload::ShellFinished {
                shell_id, outcome, ..
            } => {
                self.sequences.remove(shell_id);
                if let Some(order) = self.calls.remove(shell_id) {
                    let now = self.now;
                    self.command(order, |block, it| ended(block, it, outcome, now));
                }
            }
            EventPayload::CommandInvoked {
                call_id: Some(call_id),
                invocation_id,
                name,
                argv,
            } => self.invoked(call_id, invocation_id, name, argv),
            EventPayload::CommandFinished {
                invocation_id,
                exit_code,
                ..
            } => {
                let Some((order, Some(kind))) = self.inside.remove(invocation_id) else {
                    return;
                };
                let taken = match kind {
                    Inside::Browser => self.taking.remove(&order).unwrap_or_default(),
                    _ => 0,
                };
                if *exit_code == 0 {
                    let counts = &mut self.facts.entry(order).or_default().inside;
                    let count = match kind {
                        Inside::Job => &mut counts.jobs,
                        Inside::Mcp => &mut counts.mcp_calls,
                        Inside::WebPage => &mut counts.web_pages,
                        Inside::AgentStarted => &mut counts.agents_started,
                        Inside::Picture => &mut counts.pictures,
                        Inside::Browser if taken > 0 => &mut counts.downloads,
                        Inside::Browser => &mut counts.browser,
                    };
                    *count += taken.max(1);
                    self.counted(order);
                }
            }
            EventPayload::QuestionRequested {
                question_id,
                call_id,
                question,
                title,
                choices,
                multiple,
                allow_blank,
                own_words,
                look,
                page,
                steps,
                later,
                agent,
            } => {
                if let Some(order) = self.calls.get(call_id).copied() {
                    self.facts.entry(order).or_default().inside.questions += 1;
                    self.counted(order);
                }
                let mut asked =
                    QuestionBlock::new(question_id.clone(), call_id.clone(), safe(question));
                asked.title = title.as_deref().map(safe);
                asked.choices = choices.iter().map(|choice| safe(choice)).collect();
                asked.multiple = *multiple;
                asked.allow_blank = *allow_blank;
                asked.own_words = *own_words;
                asked.look = look.clone();
                asked.steps.clone_from(steps);
                let steps = asked.steps.iter_mut().flat_map(QuestionStep::texts_mut);
                for text in asked.look.texts_mut().chain(steps) {
                    *text = safe(text);
                }
                asked.later = *later;
                // As it is written: a surface has to show what would mislead the owner.
                asked.page = page.as_deref().cloned();
                asked.agent.clone_from(agent);
                let text = match asked.look.markdown {
                    true => line(&question_in_brief(&asked.question)),
                    false => line(&asked.question),
                };
                let before = self.entries.last().map(|entry| entry.order);
                let order = self.ask(BlockKind::Question(Box::new(asked)), text);
                if let Some(asks) = self.workflow_asks.as_mut()
                    && Some(asks.last) == before
                {
                    asks.last = order;
                }
                self.questions.insert(
                    question_id.clone(),
                    (order, !look.is_beside && !later && agent.is_none()),
                );
            }
            EventPayload::QuestionResolved {
                question_id,
                outcome,
                said,
            } => {
                if let Some((order, _)) = self.questions.remove(question_id) {
                    self.change(order, |block| {
                        block.state = BlockState::Done;
                        if let BlockKind::Question(asked) = &mut block.kind {
                            asked.outcome = Some(*outcome);
                        }
                    });
                }
                if let Some(refusal) = said.as_ref().and_then(|said| said.refusal()) {
                    let note = NoteBlock::new(NoteAbout::Other);
                    self.add(BlockKind::Note(note), safe(&refusal));
                }
            }
            EventPayload::QuestionAnswered {
                msg_id,
                question_id,
                said,
            } => {
                if let Some(answer) = &said.answer {
                    let name = safe(&said.name());
                    let text = format!("Your answer to {name}");
                    let answer =
                        AnswerBlock::new(msg_id.clone(), question_id.clone(), name, safe(answer));
                    self.message(msg_id, BlockKind::Answer(answer), text);
                }
            }
            // The line and what it is made of stay as they are written: a surface has to show
            // what would mislead the owner, and the parts are named by where they stand.
            EventPayload::PermissionRequested {
                permission_id,
                call_id,
                line: asks,
                items,
                unreadable,
                rerun,
                agent,
                shell,
                view,
            } => {
                // The owner answers for that line now, and not the reviewer.
                self.flagged = None;
                let mut asked = PermissionBlock::new(permission_id.clone(), asks);
                asked.call_id.clone_from(call_id);
                asked.items.clone_from(items);
                asked.unreadable.clone_from(unreadable);
                asked.rerun = *rerun;
                asked.agent.clone_from(agent);
                asked.shell.clone_from(shell);
                asked.view.clone_from(view);
                let text = format!("May this run? {}", line(asks));
                let order = self.ask(BlockKind::Permission(asked), text);
                let of_turn = call_id.is_some();
                self.permissions
                    .insert(permission_id.clone(), (order, of_turn));
            }
            EventPayload::PermissionResolved {
                permission_id,
                answer,
                by,
                reason,
                keyed: _,
            } => {
                if let Some((order, _)) = self.permissions.remove(permission_id) {
                    self.change(order, |block| {
                        block.state = BlockState::Done;
                        if let BlockKind::Permission(asked) = &mut block.kind {
                            asked.answer = Some(*answer);
                            asked.by = Some(*by);
                            asked.reason = reason.as_deref().map(safe);
                        }
                    });
                }
            }
            EventPayload::ApprovalRequested {
                approval_id,
                call_id,
                detail,
            } => {
                let asked = SandboxBlock::new(approval_id.clone(), call_id.clone(), detail.clone());
                let text = "The sandbox stopped a command. Run it again with more access?";
                let order = self.ask(BlockKind::Sandbox(asked), text);
                self.approvals.insert(approval_id.clone(), order);
            }
            EventPayload::ApprovalResolved {
                approval_id,
                decision,
                by,
            } => {
                if let Some(order) = self.approvals.remove(approval_id) {
                    self.change(order, |block| {
                        block.state = BlockState::Done;
                        if let BlockKind::Sandbox(asked) = &mut block.kind {
                            asked.answer = Some(*decision);
                            asked.by = Some(*by);
                        }
                    });
                }
            }
            EventPayload::GrantRequested {
                grant_id,
                call_id,
                request,
                agent,
            } => {
                let mut asked = GrantBlock::new(grant_id.clone(), request.clone());
                asked.call_id.clone_from(call_id);
                asked.agent.clone_from(agent);
                let order = self.ask(BlockKind::Grant(asked), request.question());
                self.grants
                    .insert(grant_id.clone(), (order, call_id.is_some()));
                if let (GrantRequest::Download { .. }, Some(call)) = (request, call_id) {
                    self.wanted.insert(grant_id.clone(), call.clone());
                }
            }
            EventPayload::GrantResolved {
                grant_id,
                decision,
                by,
            } => {
                let wanted = self.wanted.remove(grant_id);
                if *decision != GrantDecision::Deny
                    && let Some(order) = wanted.and_then(|call| self.calls.get(&call).copied())
                {
                    *self.taking.entry(order).or_default() += 1;
                }
                if let Some((order, _)) = self.grants.remove(grant_id) {
                    self.change(order, |block| {
                        block.state = BlockState::Done;
                        if let BlockKind::Grant(asked) = &mut block.kind {
                            asked.answer = Some(*decision);
                            asked.by = Some(*by);
                        }
                    });
                }
            }
            EventPayload::PermissionRemembered {
                pattern, access, ..
            } => {
                let what = match access {
                    None => pattern.clone(),
                    Some(PermissionAccess::Read) => format!("reading {pattern}"),
                    Some(_) => format!("writing {pattern}"),
                };
                let text = format!("Allowed for this session: {}", safe(&what));
                self.note(NoteAbout::Permission, text);
            }
            _ => self.noted(payload),
        }
    }

    /// What the session says of itself.
    fn noted(&mut self, payload: &EventPayload) {
        match payload {
            EventPayload::PluginError {
                plugin,
                point,
                message,
            } => {
                let text = format!("{plugin} failed at {}: {message}", point.as_str());
                let hint = format!(
                    "check the {plugin} configuration, or update or disable the plugin if it keeps failing"
                );
                self.warn(None, &text, Some(&hint));
            }
            EventPayload::ChildSpawned {
                agent_id: None,
                child_id,
                ..
            } => self.note(NoteAbout::Session, format!("started session {child_id}")),
            EventPayload::CommandReaped {
                pid,
                outcome,
                reason,
                session_id,
            } => {
                let owner = match session_id {
                    Some(session) => format!("session {}", safe(session.as_str())),
                    None => "the last session".to_owned(),
                };
                match outcome {
                    ReapOutcome::Stopped => self.note(
                        NoteAbout::Job,
                        format!("stopped the command {owner} left running (process group {pid})"),
                    ),
                    ReapOutcome::Unverified => {
                        let reason = reason.as_deref().unwrap_or("it could not be confirmed");
                        let text = format!(
                            "could not confirm the command {owner} left was stopped ({reason}): process group {pid} may still be running"
                        );
                        let hint = format!(
                            "check whether process group {pid} is still running and stop it before continuing"
                        );
                        self.warn(None, &text, Some(&hint));
                    }
                    _ => {}
                }
            }
            // The failed request said it already.
            EventPayload::Warning { code, message, .. }
                if code == "turn.failed" && self.failure.as_ref() == Some(message) => {}
            EventPayload::Warning {
                code,
                message,
                hint,
            } => {
                if code == NoticeKind::Compaction.as_str() {
                    self.compacted();
                }
                self.warn(Some(code), message, hint.as_deref());
            }
            EventPayload::Notice {
                kind: NoticeKind::Compaction,
                message,
                ..
            } => {
                self.compacted();
                self.note(NoteAbout::Compaction, safe(message));
            }
            EventPayload::Notice {
                kind: NoticeKind::Feedback,
                message,
                models,
            } => {
                let mut note = NoteBlock::new(NoteAbout::Other);
                note.models.clone_from(models);
                self.add(BlockKind::Note(note), safe(message));
            }
            EventPayload::PluginEvent { plugin, kind, data } => {
                if let Some(canvas) = CanvasNote::read(plugin, kind, data) {
                    return self.canvas(canvas);
                }
                if let Some(news) = McpViewNews::read(plugin, kind, data) {
                    return self.mcp_view(news);
                }
                if let Some(pull) = PullNote::read(plugin, kind, data) {
                    let note = NoteBlock::new(NoteAbout::Other).with_pull(Some(pull));
                    self.add(BlockKind::Note(note), pull.text());
                    return;
                }
                match WorkflowNews::read(plugin, kind, data) {
                    Some(WorkflowNews::Asked {
                        workflow,
                        line,
                        inputs,
                        ..
                    }) => {
                        let facts = WorkflowFacts::new(workflow, inputs);
                        self.workflow = Some(self.ran(&line, CommandFacts::Workflow(facts)));
                    }
                    Some(news) => {
                        if let WorkflowNews::Started {
                            workflow, steps, ..
                        } = &news
                        {
                            self.workflow_began(workflow, steps.len() as u64);
                        }
                        self.workflow_news(news);
                    }
                    None => self.command_news(CommandNews::read(plugin, kind, data)),
                }
            }
            EventPayload::Notice {
                kind: NoticeKind::Goal(_),
                message,
                ..
            } => self.note(NoteAbout::Goal, safe(message)),
            EventPayload::Notice {
                kind: NoticeKind::Plan(plan),
                message,
                ..
            } => {
                let note = NoteBlock::new(NoteAbout::Plan).with_plan(Some(*plan));
                self.add(BlockKind::Note(note), safe(message));
            }
            _ => {}
        }
    }

    // ---- Messages and turns ----

    fn message(&mut self, id: &MsgId, kind: BlockKind, text: String) -> u64 {
        self.begun = true;
        self.heard.push((self.now, id.clone()));
        let order = self.add(kind, text);
        self.opens(order);
        order
    }

    /// The block at `order` can't be made again without the event `seq` from before it, or 0.
    fn needs(&mut self, order: u64, seq: u32) {
        let Some(at) = self.at(order).filter(|_| seq > 0) else {
            return;
        };
        let entry = &mut self.entries[at];
        if !entry.links.contains(&seq) {
            let mut links = std::mem::take(&mut entry.links).into_vec();
            links.push(seq);
            links.sort_unstable();
            entry.links = links.into();
        }
    }

    /// The block at `order` is part of the next turn, unless it is of the one that runs.
    fn opens(&mut self, order: u64) {
        if self.turn.is_none() {
            self.opening.push(order);
        }
    }

    /// A message of the harness that starts with the agents that the owner's message names.
    fn names_agents(&mut self, content: &str) {
        let names: Vec<String> = noted_agents(content).map(safe).collect();
        if let Some(order) = self.user.filter(|_| !names.is_empty()) {
            self.change(order, |block| {
                if let BlockKind::User(user) = &mut block.kind {
                    user.agents = names;
                }
            });
        }
    }

    fn told_by_servo(&mut self, content: &str, trigger: Option<&WakeTrigger>, steered: bool) {
        self.begun = true;
        match trigger {
            // One that reached a turn that ran already activated nothing.
            Some(trigger) if steered => {
                if let Some(text) = ended_caption(trigger) {
                    let note = NoteBlock::new(NoteAbout::Job);
                    let note = note.with_woken_by(Some(safe(trigger.source())));
                    self.add(BlockKind::Note(note), safe(&text));
                }
            }
            Some(trigger) => {
                let note = NoteBlock::new(NoteAbout::Wake);
                let note = note.with_woken_by(Some(safe(trigger.source())));
                self.add(BlockKind::Note(note), safe(&wake_caption(trigger)));
                self.opens(self.here(0));
            }
            None => self.note(NoteAbout::Other, safe(content)),
        }
        // The last reply of the session that was waited for.
        if let Some((from, reply)) = trigger.and_then(|trigger| woken_by(trigger, content)) {
            let mut outside = OutsideBlock::default();
            outside.from = safe(&from);
            outside.message = safe(reply);
            let text = format!("{}: {}", outside.from, line(&outside.message));
            let order = self.here(1);
            self.put(order, BlockKind::Outside(outside), text, &[]);
            self.opens(order);
        }
    }

    /// One block for what each agent answered.
    fn reported(&mut self, content: &str, agents: &[ReportedAgent]) {
        self.begun = true;
        // Words that cannot be told apart are still an agent's words.
        let answers = agent_answers(content, agents).unwrap_or_else(|| {
            let ids: Vec<&str> = agents.iter().map(|agent| agent.id.as_str()).collect();
            vec![(ids.join(", "), content)]
        });
        for (place, (id, words)) in answers.into_iter().enumerate() {
            let mut block = AgentBlock::default();
            let mut links = Vec::new();
            if let Some(agent) = self.agents.get(&id) {
                links.extend(agent.queued.into_iter().chain(agent.ended));
                block.label.clone_from(&agent.label);
                block.ended = agent.state;
                let took = agent.began.zip(agent.over);
                block.took_ms = took.map(|(from, to)| to.saturating_sub(from));
            }
            let reported = agents.iter().find(|agent| agent.id == id);
            block.session = reported.and_then(|agent| agent.child_id.clone());
            block.markdown = safe(words.trim());
            let named = block.label.as_deref().unwrap_or("an agent");
            let text = match block.ended {
                Some(state) => format!("Agent {id} ({named}): {}", state.as_str()),
                None => format!("Agent {id} ({named})"),
            };
            let finished = block.ended == Some(AgentState::Finished);
            block.agent = id;
            let order = self.here(place as u64);
            self.put(order, BlockKind::Agent(block), text, &links);
            self.change(order, |block| {
                block.folds = finished;
                block.counts.agents_finished = u64::from(finished);
            });
            self.opens(order);
        }
    }

    fn turn_started(&mut self, id: &TurnId) {
        self.begun = true;
        self.compacted();
        self.failure = None;
        self.turn = Some(Turn {
            seq: self.now,
            id: id.clone(),
            began: self.millis(),
            input: 0,
            output: 0,
        });
        if self.again {
            self.turns_seen.insert(self.now, id.clone());
        }
        // The messages that it starts with stand before it in the log.
        for order in std::mem::take(&mut self.opening) {
            if let Some(at) = self.at(order) {
                self.entries[at].turn = self.now;
                if let Some(block) = self.held.get_mut(&order) {
                    block.turn = Some(id.clone());
                }
                self.said.push(Change::Block(order));
            }
        }
    }

    fn turn_finished(&mut self, id: &TurnId, reason: TurnReason, stopped_by: Option<&StoppedBy>) {
        let own = self.turn.as_ref().is_none_or(|turn| turn.id == *id);
        if !own {
            return;
        }
        self.compacted();
        self.leave_unfinished();
        let turn = self.turn.take();
        let mut end = TurnEndBlock::new(reason);
        end.stopped_by = stopped_by.cloned();
        let began = turn.as_ref().and_then(|turn| turn.began);
        let took = began.zip(self.millis());
        end.took_ms = took.map(|(from, to)| to.saturating_sub(from));
        let heard = std::mem::take(&mut self.heard);
        let (mut links, messages): (Vec<u32>, Vec<MsgId>) = heard.into_iter().unzip();
        end.messages = messages;
        links.extend(turn.as_ref().map(|turn| turn.seq));
        let text = match (&end.stopped_by, reason) {
            (Some(stopped), _) => format!(
                "{} stopped the turn: {}",
                safe(&stopped.plugin),
                safe(&stopped.reason)
            ),
            (None, TurnReason::Interrupted) => "The turn was interrupted".to_owned(),
            (None, TurnReason::Error) => "The turn failed".to_owned(),
            (None, _) => "The turn ended".to_owned(),
        };
        let order = self.here(0);
        self.put(order, BlockKind::TurnEnd(end), text, &links);
        if let Some(turn) = turn {
            if turn.input + turn.output > 0 && !self.again {
                let fact = self.facts.entry(order).or_default();
                fact.tokens = (turn.input, turn.output);
            }
            if let Some(at) = self.at(order) {
                self.entries[at].turn = turn.seq;
            }
            if let Some(block) = self.held.get_mut(&order) {
                block.turn = Some(turn.id);
            }
        }
        // A command of the owner goes on without a turn.
        let held = &self.held;
        self.calls.retain(|_, order| {
            matches!(
                held.get(order),
                Some(Block {
                    kind: BlockKind::Shell(_),
                    ..
                })
            )
        });
    }

    /// Nothing more is written or runs in this turn, and nobody answers what it asked.
    fn leave_unfinished(&mut self) {
        self.unwritten();
        self.request = None;
        let live: Vec<u64> = self.live().collect();
        let waits: Vec<u64> = self
            .permissions
            .values()
            .chain(self.grants.values())
            .chain(self.questions.values())
            .filter(|it| !it.1)
            .map(|it| it.0)
            .collect();
        for order in live {
            let Some(block) = self.held.get(&order) else {
                continue;
            };
            match &block.kind {
                BlockKind::Command(it)
                    if matches!(it.ran, CommandState::Writing | CommandState::Waiting) =>
                {
                    self.remove(order);
                }
                BlockKind::Command(_) => self.command(order, |block, it| {
                    it.ran = CommandState::Stopped;
                    block.state = BlockState::Done;
                }),
                // What a plugin asks, too.
                BlockKind::Question(_) if waits.contains(&order) => {}
                BlockKind::Question(_) => self.change(order, |block| {
                    block.state = BlockState::Done;
                    if let BlockKind::Question(asked) = &mut block.kind {
                        asked.outcome = Some(QuestionOutcome::Cancelled);
                    }
                }),
                // One about a background job outlives the turn.
                BlockKind::Permission(_) | BlockKind::Grant(_) if waits.contains(&order) => {}
                BlockKind::Permission(_) | BlockKind::Grant(_) | BlockKind::Sandbox(_) => {
                    self.change(order, |block| block.state = BlockState::Done);
                }
                _ => {}
            }
        }
        self.questions.retain(|_, (_, of_turn)| !*of_turn);
        self.approvals.clear();
        self.permissions.retain(|_, (_, of_turn)| !*of_turn);
        self.grants.retain(|_, (_, of_turn)| !*of_turn);
        self.sequences.clear();
    }

    // ---- The reply ----

    /// Take away what was written of a reply that is not going to be finished.
    fn unwritten(&mut self) {
        let Some(request) = &mut self.request else {
            return;
        };
        let seq = u64::from(request.seq);
        let parts = std::mem::take(&mut request.parts);
        for (place, part) in parts.into_iter().enumerate() {
            if part.shown {
                self.remove(BlockId::new(seq, place as u64).order());
            }
        }
    }

    /// Take away what the commands that run have printed.
    fn unprinted(&mut self) {
        self.sequences.clear();
        for (order, block) in &mut self.held {
            if let BlockKind::Command(it) | BlockKind::Shell(it) = &mut block.kind
                && it.ran == CommandState::Running
                && it.output.take().is_some()
            {
                self.said.push(Change::Block(*order));
            }
        }
    }

    /// The whole reply. It says more than what was heard of it, piece by piece.
    fn answered(
        &mut self,
        id: &ReqId,
        blocks: &[AssistantBlock],
        thought_ms: Option<u64>,
        cut: Option<&str>,
        usage: &Usage,
    ) {
        if let Some(turn) = &mut self.turn {
            turn.input += usage.input_tokens;
            turn.output += usage.output_tokens;
        }
        let request = self.request.as_mut().filter(|request| request.id == *id);
        let (seq, asked_at, shown) = match request {
            Some(request) => {
                let parts = std::mem::take(&mut request.parts);
                let shown: Vec<bool> = parts.iter().map(|part| part.shown).collect();
                (request.seq, request.at.clone(), shown)
            }
            None => (self.now, self.at.clone(), Vec::new()),
        };
        let mut time = thought_ms;
        let mut tokens = usage.reasoning_tokens.filter(|tokens| *tokens > 0);
        let mut made = Vec::new();
        for (place, block) in blocks.iter().enumerate() {
            let order = BlockId::new(u64::from(seq), place as u64).order();
            let (kind, text, state) = match block {
                AssistantBlock::Text(it) if !it.text.trim().is_empty() => {
                    let mut reply = ReplyBlock::default();
                    reply.markdown = safe(&it.text);
                    let text = line(&reply.markdown);
                    (BlockKind::Reply(reply), text, BlockState::Done)
                }
                AssistantBlock::Reasoning(it) if !it.text.trim().is_empty() => {
                    let mut thought = ThoughtBlock::default();
                    thought.markdown = safe(&it.text);
                    thought.took_ms = time.take();
                    thought.tokens = tokens.take();
                    let kind = BlockKind::Thought(thought);
                    (kind, "Thought".to_owned(), BlockState::Done)
                }
                AssistantBlock::ToolCall(call) => {
                    self.calls.insert(call.call_id.clone(), order);
                    let command = BlockKind::Command(announced(call));
                    (command, String::new(), BlockState::Live)
                }
                _ => continue,
            };
            made.push(place);
            self.put(order, kind, text, &[seq]);
            let at = asked_at.clone();
            self.change(order, |block| {
                block.at = at;
                block.state = state;
                block.folds = !matches!(block.kind, BlockKind::Reply(_));
                if let BlockKind::Thought(thought) = &block.kind {
                    block.counts.thought_ms = thought.took_ms.unwrap_or_default();
                }
                if let BlockKind::Command(it) = &block.kind {
                    block.text = said_of(it);
                }
            });
        }
        if let Some(cut) = cut {
            let replies = made
                .iter()
                .rev()
                .filter(|place| matches!(blocks.get(**place), Some(AssistantBlock::Text(_))));
            if let Some(place) = replies.copied().next() {
                let order = BlockId::new(u64::from(seq), place as u64).order();
                self.change(order, |block| {
                    if let BlockKind::Reply(reply) = &mut block.kind {
                        reply.cut = Some(cut.to_owned());
                    }
                });
            }
        }
        for (place, _) in shown.iter().enumerate().filter(|(_, shown)| **shown) {
            if !made.contains(&place) {
                self.remove(BlockId::new(u64::from(seq), place as u64).order());
            }
        }
    }

    // ---- What no log holds ----

    fn passing(&mut self, payload: &TransientPayload) {
        match payload {
            TransientPayload::ModelDelta {
                req_id,
                block,
                reasoning,
                text,
                tool_call_delta,
                ..
            } => {
                if self.request.as_ref().is_none_or(|it| it.id != *req_id) {
                    return;
                }
                if let Some(add) = reasoning.as_deref().filter(|add| !add.is_empty()) {
                    self.written(*block, true, &safe(add));
                }
                if let Some(add) = text.as_deref().filter(|add| !add.is_empty()) {
                    self.written(*block, false, &safe(add));
                }
                if let Some(delta) = tool_call_delta {
                    self.composed(*block, delta);
                }
            }
            TransientPayload::ToolOutput { call_id: id, data }
            | TransientPayload::ShellOutput { shell_id: id, data } => self.printed(id, data),
            TransientPayload::Progress {
                kind: NoticeKind::Compaction,
                message,
            } => {
                self.compacted();
                let order = BlockId::new(self.last, PASSING).order();
                let note = BlockKind::Note(NoteBlock::new(NoteAbout::Compaction));
                self.put(order, note, safe(message), &[]);
                self.change(order, |block| block.state = BlockState::Live);
                self.compacting = Some(order);
            }
            _ => {}
        }
    }

    /// A compaction is over, or was given up.
    fn compacted(&mut self) {
        if let Some(order) = self.compacting.take() {
            self.remove(order);
        }
    }

    /// Start the next part of the reply, and give its place. What was written before it is
    /// over, except for a call, since several can be written beside each other.
    fn next_part(&mut self, index: Option<u32>, of: PartOf) -> Option<usize> {
        let request = self.request.as_mut()?;
        let place = request.parts.len();
        let seq = u64::from(request.seq);
        let over = request.parts.last();
        let over = over.is_some_and(|part| part.shown && !matches!(part.of, PartOf::Call(..)));
        request.parts.push(Part {
            index,
            of,
            shown: false,
        });
        if over {
            let order = BlockId::new(seq, place as u64 - 1).order();
            self.change(order, |block| block.state = BlockState::Done);
        }
        Some(place)
    }

    /// `add` is the next piece of the reply, or of a thought.
    fn written(&mut self, index: Option<u32>, thought: bool, add: &str) {
        let parts = self.request.as_ref().map(|request| &request.parts);
        let goes_on = parts.and_then(|parts| {
            let last = parts.last().filter(|part| part.index == index)?;
            let same = match last.of {
                PartOf::Thought(_) => thought,
                PartOf::Reply(_) => !thought,
                PartOf::Call(..) => false,
            };
            same.then(|| parts.len() - 1)
        });
        let place = goes_on.or_else(|| {
            let blank = String::new();
            let of = match thought {
                true => PartOf::Thought(blank),
                false => PartOf::Reply(blank),
            };
            self.next_part(index, of)
        });
        let Some((place, request)) = place.zip(self.request.as_mut()) else {
            return;
        };
        let (seq, at) = (request.seq, request.at.clone());
        let order = BlockId::new(u64::from(seq), place as u64).order();
        let part = &mut request.parts[place];
        if part.shown {
            return self.grow(order, BlockPart::Markdown, add);
        }
        let (PartOf::Reply(blank) | PartOf::Thought(blank)) = &mut part.of else {
            return;
        };
        blank.push_str(add);
        if blank.trim().is_empty() {
            return;
        }
        part.shown = true;
        let markdown = std::mem::take(blank);
        let (kind, text) = if thought {
            let mut it = ThoughtBlock::default();
            it.markdown = markdown;
            (BlockKind::Thought(it), "Thinking")
        } else {
            let mut it = ReplyBlock::default();
            it.markdown = markdown;
            (BlockKind::Reply(it), "Replying")
        };
        self.put(order, kind, text, &[seq]);
        self.change(order, |block| {
            block.at = at;
            block.state = BlockState::Live;
            block.folds = thought;
        });
    }

    /// `delta` is the next piece of a call.
    fn composed(&mut self, index: Option<u32>, delta: &ToolCallDelta) {
        let same = |part: &Part| matches!(&part.of, PartOf::Call(it, _) if *it == delta.index);
        let parts = self.request.as_ref().map(|request| &request.parts);
        let place = parts.and_then(|parts| parts.iter().rposition(same));
        let place =
            place.or_else(|| self.next_part(index, PartOf::Call(delta.index, Box::default())));
        let Some((place, request)) = place.zip(self.request.as_mut()) else {
            return;
        };
        let (seq, at) = (request.seq, request.at.clone());
        let order = BlockId::new(u64::from(seq), place as u64).order();
        let part = &mut request.parts[place];
        let PartOf::Call(_, call) = &mut part.of else {
            return;
        };
        call.merge(delta);
        // A person sees that something is written as soon as it is known to be a command.
        let shows = call.is_bash() || call.command().is_some() || call.description().is_some();
        if !shows {
            return;
        }
        let command = call.command().map(safe).unwrap_or_default();
        let description = call.description().map(safe);
        if !part.shown {
            part.shown = true;
            let mut it = CommandBlock::default();
            it.call_id.clone_from(&delta.id);
            it.command = command;
            it.description = description;
            self.put(order, BlockKind::Command(it), "Writing a command", &[seq]);
            self.change(order, |block| {
                block.at = at;
                block.state = BlockState::Live;
                block.folds = true;
            });
            return;
        }
        let Some(Block {
            kind: BlockKind::Command(it),
            ..
        }) = self.held.get(&order)
        else {
            return;
        };
        let other = it.description != description || (it.call_id.is_none() && delta.id.is_some());
        let add = command.strip_prefix(it.command.as_str()).map(str::to_owned);
        match add {
            Some(add) if !other => {
                if !add.is_empty() {
                    self.grow(order, BlockPart::Command, &add);
                }
            }
            _ => self.command(order, |_, it| {
                it.command = command;
                it.description = description;
                it.call_id = it.call_id.take().or_else(|| delta.id.clone());
            }),
        }
    }

    /// Add to what is being written in the block at `order`.
    fn grow(&mut self, order: u64, part: BlockPart, add: &str) {
        let Some(block) = self.held.get_mut(&order) else {
            return;
        };
        let text = match (&mut block.kind, part) {
            (BlockKind::Reply(it), BlockPart::Markdown) => &mut it.markdown,
            (BlockKind::Thought(it), BlockPart::Markdown) => &mut it.markdown,
            (BlockKind::Command(it), BlockPart::Command) => &mut it.command,
            _ => return,
        };
        text.push_str(add);
        self.said.push(Change::Text(order, part, add.to_owned()));
    }

    fn printed(&mut self, id: &CallId, data: &str) {
        let Some(order) = self.calls.get(id).copied() else {
            return;
        };
        let Some(block) = self.held.get_mut(&order) else {
            return;
        };
        let (BlockKind::Command(it) | BlockKind::Shell(it)) = &mut block.kind else {
            return;
        };
        if it.ran != CommandState::Running {
            return;
        }
        // A surface adds to the output it has, so it is given the first of it whole.
        let first = it.output.is_none();
        let printed = it.output.get_or_insert_with(CommandOutput::default);
        let held = self.sequences.entry(id.clone()).or_default();
        let add = output::add(printed, held, data);
        self.said.push(match first {
            true => Change::Block(order),
            false => Change::Text(order, BlockPart::Output, add),
        });
    }

    // ---- Commands ----

    /// Change the command at `order`, and say of the block what it is then.
    fn command(&mut self, order: u64, change: impl FnOnce(&mut Block, &mut CommandBlock)) {
        self.change(order, |block| {
            // Taken out, so that both can be changed.
            let mut kind = std::mem::replace(&mut block.kind, BlockKind::Unknown);
            if let BlockKind::Command(it) | BlockKind::Shell(it) = &mut kind {
                change(block, it);
                if matches!(kind, BlockKind::Command(_)) {
                    let BlockKind::Command(it) = &kind else {
                        return;
                    };
                    block.text = said_of(it);
                    block.folds = !matches!(
                        it.ran,
                        CommandState::Failed | CommandState::Stopped | CommandState::Refused
                    );
                }
            }
            block.kind = kind;
        });
    }

    /// A command that did nothing but load a skill is that skill.
    fn loaded_skill(&mut self, order: u64) {
        let Some(block) = self.held.get_mut(&order) else {
            return;
        };
        let BlockKind::Command(it) = &block.kind else {
            return;
        };
        let mut words = it.command.split_whitespace();
        let (Some("skill"), Some(name), None) = (words.next(), words.next(), words.next()) else {
            return;
        };
        if it.ran != CommandState::Ok || !is_skill_name(name) {
            return;
        }
        let mut skill = SkillBlock::default();
        skill.name = name.to_owned();
        block.text = format!("Loaded the skill {name}");
        block.kind = BlockKind::Skill(skill);
    }

    fn vetoed(&mut self, call_id: &CallId, plugin: &str, reason: &str) {
        let by_reviewer = self.flagged.take().as_ref() == Some(call_id);
        let (message, hint) = match plugin == PERMISSIONS_ID {
            // The model is told, and looks for another way.
            true if by_reviewer => {
                if let Some(order) = self.calls.get(call_id).copied() {
                    self.remove(order);
                }
                return;
            }
            // It says itself what was refused, and by whom.
            true => (
                safe(reason),
                "/permissions shows what decides each command".to_owned(),
            ),
            false => (
                safe(&format!("{plugin} refused a command: {reason}")),
                format!("adjust the {plugin} policy or change the command, then ask again"),
            ),
        };
        let Some(order) = self.calls.get(call_id).copied() else {
            let mut failure = FailureBlock::default();
            failure.hint = Some(hint);
            self.add(BlockKind::Failure(failure), message);
            return;
        };
        self.command(order, |block, it| {
            it.ran = CommandState::Refused;
            it.problem = Some(Problem::new(message, Some(hint)));
            block.state = BlockState::Done;
        });
    }

    /// A command inside another one started.
    fn invoked(&mut self, call: &CallId, id: &InvocationId, name: &str, argv: &[String]) {
        let Some(order) = self.calls.get(call).copied() else {
            return;
        };
        let kind = Inside::of(name, argv);
        self.inside.insert(id.clone(), (order, kind));
        let fact = self.facts.entry(order).or_default();
        fact.ran += 1;
        if fact.ran > SERVO_MOST {
            return;
        }
        let action = argv.first().map(|word| safe(word));
        let servo = ServoCommand::new(safe(name), action);
        self.command(order, |_, it| it.servo.push(servo));
    }

    /// What the block at `order` counts is different, which no event of it says.
    fn counted(&mut self, order: u64) {
        let now = std::mem::take(&mut self.now);
        self.change(order, |_| {});
        self.now = now;
    }

    // ---- Lines ----

    fn chosen(&mut self, model: String) {
        self.model.clone_from(&model);
        self.main = Some((self.now, model));
    }

    /// Say that the owner set something, unless that is only how the session starts.
    fn set(&mut self, about: NoteAbout, text: String, models: Vec<String>) {
        if self.begun {
            let mut note = NoteBlock::new(about);
            note.models = models;
            self.add(BlockKind::Note(note), text);
        }
    }

    /// Say that another model answers for now, or the one the owner chose does again.
    fn backed_up(&mut self, payload: &EventPayload, models: Vec<String>) {
        let main = self.main.as_ref().map(|(_, model)| model.as_str());
        let Some(text) = payload.backup_note(main, &ModelNames::default()) else {
            return;
        };
        let chosen = self.main.as_ref().map_or(0, |(seq, _)| *seq);
        let mut note = NoteBlock::new(NoteAbout::Model);
        note.models = models;
        let order = self.here(0);
        self.put(order, BlockKind::Note(note), safe(&text), &[chosen]);
    }

    /// Put the line of a slash command that sent the model nothing.
    fn ran(&mut self, line: &str, facts: CommandFacts) -> u64 {
        let line = safe(line);
        let mut user = UserBlock::default();
        user.message.clone_from(&line);
        user.command = Some(facts);
        self.add(BlockKind::User(user), line)
    }

    /// A canvas was shown.
    fn canvas(&mut self, mut canvas: CanvasNote) {
        canvas.title = safe(&canvas.title);
        let text = format!("Canvas: {}", canvas.title);
        let note = NoteBlock::new(NoteAbout::Other).with_canvas(Some(canvas));
        self.add(BlockKind::Note(note), text);
    }

    /// A view of an MCP server came, or had something done.
    fn mcp_view(&mut self, news: McpViewNews) {
        let mut note = NoteBlock::new(NoteAbout::Other);
        let text = match news {
            McpViewNews::Shown(mut view) => {
                for text in [&mut view.server, &mut view.tool, &mut view.title] {
                    *text = safe(text);
                }
                let text = format!("View: {} (mcp-{})", view.title, view.server);
                note = note.with_mcp_view(Some(view));
                text
            }
            McpViewNews::Called {
                title,
                server,
                tool,
                problem,
            } => {
                let did = format!("The view {title} ran mcp-{server} {tool}");
                safe(&problem.map_or(did.clone(), |why| format!("{did}, which failed: {why}")))
            }
            _ => return,
        };
        self.add(BlockKind::Note(note), text);
    }

    fn command_news(&mut self, news: Option<CommandNews>) {
        match news {
            Some(CommandNews::Ran { line, facts, .. }) => {
                self.ran(&line, facts);
            }
            // No message of the owner shows how a plan stands.
            Some(CommandNews::Stands {
                facts: CommandFacts::Plan(plan),
                ..
            }) => {
                self.plan = Some(plan);
                self.said.push(Change::Plan);
            }
            Some(CommandNews::Stands { begins, facts, .. }) => {
                if begins {
                    self.goal = self.user;
                }
                if let Some(order) = self.goal {
                    self.began(order, |command| *command = Some(facts));
                }
            }
            _ => {}
        }
    }

    /// `workflow` runs, with this many steps. It can be another than the owner asked for last.
    fn workflow_began(&mut self, workflow: &str, steps: u64) {
        if let Some(order) = self.workflow.take() {
            self.began(order, |command| {
                if let Some(CommandFacts::Workflow(it)) = command
                    && it.workflow == workflow
                {
                    it.steps = steps;
                }
            });
        }
    }

    fn began(&mut self, order: u64, change: impl FnOnce(&mut Option<CommandFacts>)) {
        self.change(order, |block| {
            if let BlockKind::User(user) = &mut block.kind {
                change(&mut user.command);
            }
        });
    }

    /// Say what happened to a run of a workflow. An answer joins its question, unless
    /// something was said in between.
    fn workflow_news(&mut self, news: WorkflowNews) {
        let text = safe(&news.text());
        let asked = self.workflow_asks.take();
        if self.again {
            // Whether it joined the question is in the links of the block that is wanted, and
            // not here: what was said in between may be missing.
            if matches!(news, WorkflowNews::Answered { .. }) {
                self.workflow_answers.insert(self.now, text.clone());
            }
        } else if let Some(asked) = asked
            && news.answers(&asked.news)
            && self.entries.last().map(|entry| entry.order) == Some(asked.last)
        {
            return self.change(asked.order, |block| block.text = text);
        }
        let is_question = matches!(news, WorkflowNews::Question { .. });
        let note = NoteBlock::new(NoteAbout::Other).with_workflow(news.note());
        let order = self.add(BlockKind::Note(note), text);
        if is_question {
            self.workflow_asks = Some(WorkflowAsks {
                order,
                last: order,
                news,
            });
        }
    }

    fn note(&mut self, about: NoteAbout, text: String) {
        self.add(BlockKind::Note(NoteBlock::new(about)), text);
    }

    fn warn(&mut self, code: Option<&str>, message: &str, hint: Option<&str>) {
        let mut warning = WarningBlock::default();
        warning.code = code.map(str::to_owned);
        warning.hint = hint.map(safe);
        self.add(BlockKind::Warning(warning), safe(message));
    }

    /// Put a question, which waits for its answer.
    fn ask(&mut self, kind: BlockKind, text: impl Into<String>) -> u64 {
        let order = self.add(kind, text);
        self.change(order, |block| block.state = BlockState::Live);
        order
    }
}

impl Inside {
    /// What `name` run with `argv` counts as, if as anything.
    fn of(name: &str, argv: &[String]) -> Option<Self> {
        let first = argv.first()?.as_str();
        let help = matches!(&argv[1..], [flag] if flag == "--help" || flag == "-h");
        if help {
            return None;
        }
        match (name, first) {
            ("job", "start") => Some(Self::Job),
            ("agent", "start") => Some(Self::AgentStarted),
            ("fetch", flag) if flag != "--help" && flag != "-h" => Some(Self::WebPage),
            // Listing the tools of a server, and reading about one, calls nothing on it.
            ("browser", "picture") => Some(Self::Picture),
            ("browser", _) => Some(Self::Browser),
            _ if name.starts_with("mcp-") && !first.starts_with('-') => Some(Self::Mcp),
            _ => None,
        }
    }
}

/// Put in `block` what is kept of it beside its events.
fn complete(block: &mut Block, fact: Option<&Fact>) {
    let none = Fact::default();
    let fact = fact.unwrap_or(&none);
    match &mut block.kind {
        BlockKind::Skill(_) => {
            block.counts = Counts::default();
            block.counts.skills = 1;
        }
        BlockKind::Command(it) => {
            block.counts = Counts::default();
            // One that failed after it saved a memory saved it all the same.
            block.counts.memories = MemoryCounts::of(&it.memories);
            if matches!(it.ran, CommandState::Ok | CommandState::Job) {
                let memories = block.counts.memories;
                block.counts = fact.inside;
                block.counts.memories = memories;
                block.counts.jobs += u64::from(it.ran == CommandState::Job);
                let more = it.memories.is_empty() || !is_memory_alone(&it.command);
                let mut others = block.counts;
                others.memories = MemoryCounts::default();
                if more && others.is_empty() {
                    block.counts.commands = 1;
                }
            }
        }
        BlockKind::TurnEnd(end) if fact.tokens != (0, 0) => {
            (end.input_tokens, end.output_tokens) = fact.tokens;
        }
        _ => {}
    }
}

/// The call that a reply asks for, before anything is known of how it goes.
fn announced(call: &ToolCall) -> CommandBlock {
    let mut it = CommandBlock::default();
    it.call_id = Some(call.call_id.clone());
    it.ran = CommandState::Waiting;
    let arguments: serde_json::Value =
        serde_json::from_str(&call.arguments_raw).unwrap_or_default();
    let read = |name: &str| arguments.get(name).and_then(|value| value.as_str());
    it.command = read("command").map(safe).unwrap_or_default();
    let description = read("description").filter(|text| !text.trim().is_empty());
    it.description = description.map(safe);
    if let Some(dir) = read("dir").filter(|dir| !dir.trim().is_empty()) {
        it.dir = Some(safe(dir));
    }
    it
}

/// How a command ended, in the event `seq`.
fn ended(block: &mut Block, it: &mut CommandBlock, outcome: &ExecOutcome, seq: u32) {
    block.state = BlockState::Done;
    let ran = it.ran == CommandState::Running;
    it.exit_code = outcome.exit_code;
    it.signal = outcome.signal;
    it.timed_out = outcome.timed_out;
    it.took_ms = Some(outcome.duration_ms);
    it.job.clone_from(&outcome.job);
    it.ran = if outcome.job.is_some() {
        CommandState::Job
    } else if outcome.interrupted {
        CommandState::Stopped
    } else if outcome.timed_out || outcome.exit_code != Some(0) || !ran {
        CommandState::Failed
    } else {
        CommandState::Ok
    };
    if ran {
        it.output = output::of(outcome, seq);
        return;
    }
    // One that never ran printed nothing: what stands there says why.
    let said = outcome.output_inline.trim();
    if !said.is_empty() {
        let hint = "nothing to do: the model was told, and can correct its call".to_owned();
        let hint = Some(hint).filter(|_| !outcome.interrupted);
        it.problem = Some(Problem::new(safe(said), hint));
    }
    it.took_ms = None;
}

fn said_of(it: &CommandBlock) -> String {
    if it.ran == CommandState::Ok
        && let Some(said) = memory_sentence(&it.command, &it.memories)
    {
        return line(&said);
    }
    match (&it.description, it.command.trim().is_empty()) {
        (Some(description), _) => line(description),
        (None, false) => line(&it.command),
        (None, true) => "A command".to_owned(),
    }
}

/// What the owner wrote, the files it names, and the skills it loaded.
fn said_by_owner(
    content: &[ContentPart],
    typed: Option<&str>,
) -> (String, Vec<NamedFile>, Vec<String>) {
    let parts = content.iter().filter_map(|part| match part {
        ContentPart::Text { text } => Some(text.as_str()),
        _ => None,
    });
    let text = parts.collect::<Vec<_>>().join(" ");
    let (written, files) = match split_mentions(&text) {
        Some((written, files)) => (written.into_owned(), files),
        None => (text.clone(), Vec::new()),
    };
    let files = files.into_iter().map(|file| {
        NamedFile::new(
            safe(&file.path),
            file.lines,
            file.title.as_deref().map(safe),
        )
        .with_kind(file.kind)
        .with_state(file.state)
        .with_range(file.range)
    });
    let skills = skill_turns(&text).into_iter().map(safe).collect();
    let message = typed.map_or(written.as_str(), |typed| typed);
    (safe(message), files.collect(), skills)
}

/// The text of `content`, without its files.
fn words(content: &[ContentPart]) -> String {
    let words = content.iter().filter_map(|part| match part {
        ContentPart::Text { text } => Some(safe(text.trim())),
        _ => None,
    });
    words.collect::<Vec<_>>().join("\n")
}

/// Whether a request that failed like this can go through as it is, later.
fn passes(kind: &str, status: Option<u16>) -> bool {
    use servo_agent_plugin_sdk::ErrorKind;
    match kind {
        ErrorKind::QUOTA
        | ErrorKind::INVALID_KEY
        | ErrorKind::INVALID_REQUEST
        | ErrorKind::NO_MODEL
        | ErrorKind::CONTEXT_LENGTH => false,
        ErrorKind::HTTP_STATUS => status.is_some_and(|it| it == 408 || it == 429 || it >= 500),
        _ => true,
    }
}

/// `text` without what would act on a terminal, or have words read in another order.
fn safe(text: &str) -> String {
    display_safe(text).into_owned()
}

/// The first line of `text` that says something, cut where it gets long.
fn line(text: &str) -> String {
    let first = text.lines().map(str::trim).find(|line| !line.is_empty());
    let first = first.unwrap_or_default();
    let mut line: String = first.chars().take(LINE_MOST).collect();
    if line.len() < first.len() {
        line.push('…');
    }
    line
}

fn line_or(text: &str, other: &str) -> String {
    let line = line(text);
    match line.is_empty() {
        true => other.to_owned(),
        false => line,
    }
}

/// What the session may cost from here on.
fn budget_words(cost_micros: Option<u64>) -> String {
    match cost_micros {
        Some(micros) => format!("Budget: {}", format_usd(micros as f64 / 1.0e6)),
        None => "Budget: no limit".to_owned(),
    }
}
