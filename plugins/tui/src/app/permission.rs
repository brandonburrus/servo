//! The question whether a line may run, from its arrival to the owner's answer.
//!
//! What is asked is an [`Ask`] in the conversation's queue, and the first in the
//! queue is the box in the prompt field's place. Five boxes can want that place at
//! once, and they take it in this order:
//!
//! 1. A sandbox approval. There is at most one, and the running call is held on it,
//!    so nothing waits behind it for long.
//! 2. The question about leaving. The person asked for it, and stopping answers
//!    everything behind it, however many questions wait.
//! 3. Grant requests, oldest first: a job asking to listen on a local port. Opening
//!    the sandbox is asked before what runs in it is allowed.
//! 4. Permission questions, oldest first. A line that may not run yet is as good as
//!    not written, so it comes before what a command that does run wants to know.
//! 5. An owner question from `ask-user`.
//!
//! What an agent asks interrupts nobody. It is held, and the status row says so, until
//! the prompt field is empty with nothing in front of it, or the person takes it up with
//! a key ([`KeyAction::AnswerAgent`]). Then it joins the fourth kind, one at a time.
//!
//! Whatever is behind keeps what was typed into it, and has to stand on its own when it
//! comes forward: the `Enter` that closed the box in front must not answer it too. A
//! question takes nothing typed before it was on screen, apart from what refuses it
//! ([`Standing`]).

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use servo_agent_plugin_sdk::{
    ApprovalBy, AskingAgent, AskingShell, AskingView, CallId, PermissionAccess, PermissionAnswer,
    PermissionCause, PermissionDecision, PermissionId, PermissionItem, PermissionKind,
    PermissionMode, PermissionModeSource, PermissionPattern, PermissionReport, ToolCallDelta,
    is_hidden,
};

use servo_agent_plugin_sdk::protocol::WorkflowStart;

use super::{
    Action, AgentAsk, App, Block, Conversation, Front, PATH_CELLS, Standing, cut, shorten,
};
use crate::input::Input;
use crate::keymap::{Context, KeyAction, Keymap};
use crate::view::permission::Row;
use glob::Field;

/// One question, waiting in the prompt slot.
pub(crate) struct Ask {
    id: PermissionId,
    /// The call the line belongs to. A job, or a command a script reached after its
    /// call ended, has none, and outlives the turn.
    call_id: Option<CallId>,
    pub(crate) line: String,
    pub(crate) items: Vec<PermissionItem>,
    pub(crate) unreadable: Option<String>,
    /// The line already ran once, and allowing it runs the whole of it again.
    pub(crate) rerun: bool,
    /// The agent that asks, when it is not this session.
    pub(crate) agent: Option<AskingAgent>,
    /// The folder the call asked to run in, as the model wrote it, when it is not
    /// the session's own. The same line does something else in another project.
    pub(crate) dir: Option<String>,
    /// The named shell it runs in.
    pub(crate) shell: Option<AskingShell>,
    /// The view of an MCP server that asks, and not the model.
    pub(crate) view: Option<AskingView>,
    /// What can be answered, in the order it is drawn. Refusing a line comes first, so a
    /// stray `Enter` allows nothing. A start comes before what refuses it, since the model
    /// was most likely asked for it.
    pub(crate) answers: Vec<PermissionDecision>,
    pub(crate) pick: usize,
    pub(crate) stage: Stage,
    /// Why not, in the owner's words, for the model.
    pub(crate) reason: Input,
    /// The globs an answer that outlasts the line remembers, once one was picked.
    pub(crate) fields: Vec<Field>,
    /// Which of them has the keyboard.
    pub(crate) at: usize,
    /// Since when a key can mark or answer it.
    pub(super) standing: Standing,
    /// Said back by the draw, which is the only thing that knows how tall the text is.
    read: Cell<Read>,
    /// The text of the box as it was last laid out, and the width it was laid out at.
    pub(crate) laid: RefCell<Option<(usize, Arc<Vec<Row>>)>>,
}

/// Work that would begin.
#[derive(Clone, Copy)]
pub(crate) struct Starts<'a> {
    pub(crate) question: &'a str,
    /// What is said of it, a line each.
    pub(crate) about: &'a [String],
    /// The same in parts, when that is a workflow.
    pub(crate) workflow: Option<&'a WorkflowStart>,
}

/// Whether `item` is a workflow that would start.
fn is_start(item: &PermissionItem) -> bool {
    matches!(
        item.cause,
        PermissionCause::Start {
            workflow: Some(_),
            ..
        }
    )
}

/// What the keyboard is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stage {
    /// Picking an answer.
    Answering,
    /// Typing the reason for a refusal.
    Reasoning,
    /// Settling on what this session remembers.
    Remembering,
    /// Settling on what the user config allows from now on.
    Allowing,
}

/// How much of the box's text the reader has been through, as the last draw
/// measured it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Read {
    pub(crate) scroll: usize,
    pub(crate) viewport: usize,
    pub(crate) max_scroll: usize,
    /// Whether the end has been on screen, which every answer that runs the line
    /// waits for.
    pub(crate) whole: bool,
}

impl Ask {
    pub(super) fn new(
        id: PermissionId,
        call_id: Option<CallId>,
        line: String,
        items: Vec<PermissionItem>,
        unreadable: Option<String>,
        rerun: bool,
    ) -> Self {
        let is_start = matches!(items.as_slice(), [item] if is_start(item));
        let mut answers = match is_start {
            true => vec![PermissionDecision::Once],
            false => vec![PermissionDecision::Deny, PermissionDecision::Once],
        };
        // An answer that outlasts the line needs a glob for every part of it.
        if unreadable.is_none()
            && !items.is_empty()
            && items.iter().all(|item| item.suggested.is_some())
        {
            if !is_start {
                answers.push(PermissionDecision::Session);
            }
            if items.iter().all(PermissionItem::can_be_always) {
                answers.push(PermissionDecision::Always);
            }
        }
        if is_start {
            answers.push(PermissionDecision::Deny);
        }
        Self {
            id,
            call_id,
            line,
            items,
            unreadable,
            rerun,
            agent: None,
            dir: None,
            shell: None,
            view: None,
            answers,
            pick: 0,
            stage: Stage::Answering,
            reason: Input::default(),
            fields: Vec::new(),
            at: 0,
            standing: Standing::default(),
            read: Cell::default(),
            laid: RefCell::default(),
        }
    }

    /// The same question, asked by `agent`.
    pub(super) fn asked_by(mut self, agent: Option<AskingAgent>) -> Self {
        self.dir = agent
            .as_ref()
            .and_then(|agent| agent.dir.as_deref())
            .map(|dir| shorten(Path::new(dir)));
        self.agent = agent;
        if self.is_of_a_program() {
            // It is the program's own question, which takes nothing that lasts.
            self.answers = vec![PermissionDecision::Once, PermissionDecision::Deny];
        }
        self
    }

    /// Whether another program asks, about something that Servo does not run.
    pub(crate) fn is_of_a_program(&self) -> bool {
        let agent = self.agent.as_ref();
        agent.is_some_and(|agent| agent.program.is_some())
    }

    /// The same question, when `view` asks it.
    pub(super) fn of_view(mut self, view: Option<AskingView>) -> Self {
        self.view = view;
        self
    }

    /// The same question, about a line that runs in `shell`.
    pub(super) fn in_shell(mut self, shell: Option<AskingShell>) -> Self {
        if let Some(shell) = &shell {
            self.dir = Some(shorten(Path::new(&shell.dir)));
        }
        self.shell = shell;
        self
    }

    /// What would begin, when the question is about that and not about the line.
    /// Where anything else waits for the answer too, the line has to be read.
    pub(crate) fn starts(&self) -> Option<Starts<'_>> {
        let [item] = self.items.as_slice() else {
            return None;
        };
        match &item.cause {
            PermissionCause::Start {
                question,
                about,
                workflow,
                ..
            } => Some(Starts {
                question,
                about,
                workflow: workflow.as_deref(),
            }),
            _ => None,
        }
    }

    /// Whether a workflow would start, which is all that the question is about.
    pub(crate) fn begins(&self) -> bool {
        matches!(self.items.as_slice(), [item] if is_start(item))
    }

    pub(crate) fn read(&self) -> Read {
        self.read.get()
    }

    /// Take what a draw measured.
    pub(crate) fn record(&self, read: Read) {
        self.read.set(read);
    }

    /// Each part that raised the question, with what asked about it.
    pub(crate) fn said(&self) -> Vec<Said> {
        let alone = self.items.len() == 1;
        self.items
            .iter()
            .map(|item| {
                let marked = alone && item.kind == PermissionKind::Command && item.start.is_some();
                let mut cause = because(&item.cause);
                if marked && let Some(first) = cause.get_mut(..1) {
                    first.make_ascii_uppercase();
                }
                Said {
                    name: (!marked).then(|| self.named(item)),
                    cause,
                }
            })
            .collect()
    }

    /// `item` as the box names it: a command as the line writes it, or by its words
    /// when it is not in the line as written.
    fn named(&self, item: &PermissionItem) -> String {
        if item.kind == PermissionKind::File {
            return used(item.path.as_deref().unwrap_or("a file"), item.access);
        }
        let written = item
            .start
            .zip(item.end)
            .and_then(|(start, end)| self.line.get(start..end))
            .filter(|text| !text.contains('\n'));
        written.map_or_else(|| words(item), str::to_owned)
    }

    /// How many answers can be taken: until the whole line has been read, only the
    /// first, which refuses. A start can always be answered: the box is named after it, and
    /// each line it runs is held to the rules by itself.
    fn offered(&self) -> usize {
        if self.read().whole || self.begins() {
            self.answers.len()
        } else {
            1
        }
    }

    /// Move the pick, going round.
    fn step(&mut self, down: bool) {
        self.pick = super::wrapped(self.pick, self.offered(), down);
    }

    /// Mark the answer that was clicked, when it can be given yet. It gives none.
    pub(super) fn marks(&mut self, answer: usize) {
        let answers = matches!(self.stage, Stage::Answering | Stage::Reasoning);
        if answers && self.standing.seen() && answer < self.offered() {
            self.stage = Stage::Answering;
            self.pick = answer;
        }
    }

    fn scroll(&self, down: bool) {
        self.scroll_by(down, self.read().viewport.saturating_sub(1).max(1));
    }

    /// Move the text `rows` rows, stopping at the ends, and say whether it moved.
    fn scroll_by(&self, down: bool, rows: usize) -> bool {
        let mut read = self.read();
        let before = read.scroll;
        read.scroll = if down {
            (before + rows).min(read.max_scroll)
        } else {
            before.saturating_sub(rows)
        };
        self.record(read);
        read.scroll != before
    }

    /// Give the text a notch of the wheel, or `None` when all of it is on screen.
    pub(super) fn wheel(&self, down: bool, rows: usize) -> Option<bool> {
        (self.read().max_scroll > 0).then(|| self.scroll_by(down, rows))
    }

    /// Move the keyboard between the answers and what is typed: the reason for a
    /// refusal from the answers, and back to them from any field.
    fn turn(&mut self) {
        self.stage = match self.stage {
            Stage::Answering => {
                let mut answers = self.answers.iter();
                let refuses = answers.position(|answer| *answer == PermissionDecision::Deny);
                self.pick = refuses.unwrap_or_default();
                Stage::Reasoning
            }
            _ => Stage::Answering,
        };
    }

    /// The field that has the keyboard, when one does.
    fn typing(&mut self) -> Option<&mut Input> {
        match self.stage {
            Stage::Answering => None,
            Stage::Reasoning => Some(&mut self.reason),
            Stage::Remembering | Stage::Allowing => {
                self.fields.get_mut(self.at).map(|field| &mut field.input)
            }
        }
    }

    /// Move the keyboard to the next glob or the one before.
    fn step_field(&mut self, down: bool) {
        let last = self.fields.len().saturating_sub(1);
        self.at = if down {
            (self.at + 1).min(last)
        } else {
            self.at.saturating_sub(1)
        };
    }

    /// Hold the glob being typed against the line again.
    fn check(&mut self, workspace: &Path) {
        if let Some(field) = self.fields.get_mut(self.at) {
            field.check(workspace);
        }
    }

    fn refusal(&self) -> PermissionAnswer {
        let draft = self.reason.draft();
        let reason = draft.text.trim();
        if reason.is_empty() {
            return PermissionAnswer::deny(None);
        }
        let cut = draft.text.len() - draft.text.trim_start().len();
        let end = cut + reason.len();
        let keyed = draft
            .keyed
            .iter()
            .map(|range| range.start.max(cut).min(end) - cut..range.end.max(cut).min(end) - cut);
        let keyed = keyed.filter(|range| !range.is_empty()).collect();
        PermissionAnswer::deny_typed(reason.to_owned(), keyed)
    }

    /// Take the answer the reader is on. Nothing while the box has not stood long
    /// enough, and nothing while an answer that outlasts the line has globs to
    /// settle on.
    fn choose(&mut self, workspace: &Path) -> Option<PermissionAnswer> {
        if !self.standing.settled() {
            return None;
        }
        match self.stage {
            Stage::Reasoning => Some(self.refusal()),
            Stage::Remembering => self.globs().map(PermissionAnswer::Session),
            Stage::Allowing => self.globs().map(PermissionAnswer::Always),
            Stage::Answering => match self.answers[self.pick.min(self.offered() - 1)] {
                PermissionDecision::Once => Some(PermissionAnswer::Once),
                PermissionDecision::Session => self.settle_on(Stage::Remembering, workspace),
                PermissionDecision::Always if self.begins() => {
                    // Its name says all of it, so there is no glob to settle on.
                    let fields = self.all_fields(workspace);
                    let patterns = fields.iter().filter_map(Field::pattern).collect();
                    Some(PermissionAnswer::Always(patterns))
                }
                PermissionDecision::Always => self.settle_on(Stage::Allowing, workspace),
                // Its answer says that it takes a reason.
                _ if self.is_of_a_program() && self.reason.text().trim().is_empty() => {
                    self.stage = Stage::Reasoning;
                    self.standing = Standing::default();
                    None
                }
                _ => Some(self.refusal()),
            },
        }
    }

    fn all_fields(&self, workspace: &Path) -> Vec<Field> {
        let items = self.items.iter();
        let parts = items.map(|item| (self.named(item), item.clone()));
        Field::all(parts.collect(), workspace)
    }

    /// Ask for the globs. The box is a different one from here, so it has to stand
    /// again: the `Enter` that picked the answer must not accept a glob unread.
    fn settle_on(&mut self, stage: Stage, workspace: &Path) -> Option<PermissionAnswer> {
        if self.fields.is_empty() {
            self.fields = self.all_fields(workspace);
        }
        self.at = 0;
        self.stage = stage;
        self.standing = Standing::default();
        None
    }

    /// The globs settled on, once each has had the keyboard and all of them can be
    /// read. Until then the keyboard goes to the next one, or to one that cannot.
    fn globs(&mut self) -> Option<Vec<PermissionPattern>> {
        if self.at + 1 < self.fields.len() {
            self.at += 1;
            return None;
        }
        if let Some(bad) = self
            .fields
            .iter()
            .position(|field| field.pattern().is_none())
        {
            self.at = bad;
            return None;
        }
        let mut patterns = Vec::new();
        for pattern in self.fields.iter().filter_map(Field::pattern) {
            if !patterns.contains(&pattern) {
                patterns.push(pattern);
            }
        }
        Some(patterns)
    }
}

/// A command's words, with one that is only known when the line runs left open.
fn words(item: &PermissionItem) -> String {
    let words: Vec<String> = item
        .words
        .iter()
        .map(|word| match word {
            None => "\u{2026}".to_owned(),
            Some(word) if word.is_empty() || word.contains(' ') => format!("'{word}'"),
            Some(word) => word.clone(),
        })
        .collect();
    words.join(" ")
}

/// What asked, as a sentence without its subject.
fn because(cause: &PermissionCause) -> String {
    let from = |source: &Option<String>| match source.as_deref() {
        None => String::new(),
        Some("-c") => " from -c".to_owned(),
        Some(file) => format!(" in {}", shorten(Path::new(file))),
    };
    match cause {
        PermissionCause::Entry { entry, source, .. } => {
            format!("asked by the entry \"{entry}\"{}", from(source))
        }
        PermissionCause::Mode { mode, source, .. } => {
            format!("asked by permission mode {}{}", mode.as_str(), from(source))
        }
        PermissionCause::Guard { reason, .. } => reason.clone(),
        PermissionCause::Start { .. } => "it starts work of its own".to_owned(),
        PermissionCause::Reviewer {
            reason,
            failed: true,
            ..
        } => format!("the permission reviewer could not check it: {reason}"),
        PermissionCause::Reviewer {
            reason, flagged, ..
        } => {
            let before = match flagged.saturating_sub(1) {
                0 => String::new(),
                1 => ", after 1 other command".to_owned(),
                others => format!(", after {others} other commands"),
            };
            format!("flagged by the permission reviewer{before}: {reason}")
        }
        _ => "asked by a permission rule".to_owned(),
    }
}

/// Type `text` into a field of one line: a line break is a space, and nothing goes
/// in that the field could not show.
fn type_line(input: &mut Input, text: &str) {
    let line = text.replace("\r\n", " ");
    let line: String = line
        .chars()
        .map(|character| match character {
            space if space.is_whitespace() => ' ',
            other => other,
        })
        .filter(|character| !is_hidden(*character))
        .collect();
    input.insert(&line);
}

/// What a question was about, kept until its answer is known.
pub(crate) struct Asked {
    line: String,
    /// Whether the call has not started, so that a refusal is followed by the
    /// `tool.vetoed` that says it.
    vetoed: bool,
    rerun: bool,
    /// The agent that asked, as its owner calls it.
    agent: Option<String>,
}

impl Asked {
    /// The line the answer leaves in the transcript, unless something else says it.
    fn note(
        &self,
        answer: PermissionDecision,
        by: ApprovalBy,
        reason: Option<&str>,
    ) -> Option<String> {
        let who = match by {
            ApprovalBy::User => "You",
            ApprovalBy::Hook => "A hook",
            _ => "Servo",
        };
        let did = match answer {
            PermissionDecision::Once => "allowed this once",
            PermissionDecision::Always => "allowed this from now on",
            // Said by the glob the session remembers, which is recorded next.
            PermissionDecision::Session => return None,
            _ if self.vetoed => return None,
            _ if self.rerun => "refused to run this again",
            _ => "refused this",
        };
        let why = reason.map_or_else(String::new, |reason| format!(" ({reason})"));
        let whose = self
            .agent
            .as_ref()
            .map_or_else(String::new, |agent| format!(" for agent {agent}"));
        Some(format!("{who} {did}{whose}: {}{why}", self.line))
    }
}

/// `what` with how it is used, when it is a file.
pub(super) fn used(what: &str, access: Option<PermissionAccess>) -> String {
    match access {
        None => what.to_owned(),
        Some(PermissionAccess::Read) => format!("reading {what}"),
        Some(_) => format!("writing {what}"),
    }
}

/// One part of the line that raised the question, in words.
pub(crate) struct Said {
    /// What it is. Absent when the line is the one thing asked about and marks it.
    pub(crate) name: Option<String>,
    /// What asked about it.
    pub(crate) cause: String,
}

impl Conversation {
    /// Take what decides this session's commands from the session itself.
    pub(crate) fn permitted(&mut self, report: &PermissionReport) {
        self.mode = report.mode;
        self.is_mode_held = report.mode_source == PermissionModeSource::Sender;
        self.project_mode = report.project_mode.as_ref().map(|project| project.mode);
    }

    /// Take a mode the log records. The project's is known only while it is another
    /// one, so the session is asked again for what this cannot say.
    pub(super) fn mode_changed(&mut self, mode: PermissionMode) -> bool {
        self.mode = mode;
        self.project_mode.take_if(|project| *project == mode);
        true
    }

    /// Say in the transcript which mode is in force, in place of the last time when nothing
    /// came after it.
    pub(crate) fn say_mode(&mut self) {
        const SAID: &str = "Permission mode: ";
        let text = format!("{SAID}{}", self.mode.as_str());
        if let Some(last) = self.blocks.all().last_number()
            && let Some(Block::Note { text: said, .. }) = self.blocks.get_mut(last)
            && said.starts_with(SAID)
        {
            *said = text;
            self.touch(last);
        } else {
            self.feedback(text);
        }
    }

    /// Put a question behind the ones already waiting.
    pub(super) fn permission_requested(&mut self, mut ask: Ask) -> bool {
        let mut vetoed = false;
        if let Some(call_id) = &ask.call_id {
            // One that runs already asks about a Servo command inside it, or about
            // running the whole of it again.
            vetoed = self.tool(call_id).is_none();
            if vetoed {
                self.show_call(call_id);
            }
            // A command inside a running call has a folder of its own, which only the
            // line that is the whole call is sure to share.
            if ask.shell.is_none() && (vetoed || ask.rerun) {
                ask.dir = self.dir_of(call_id);
            }
        }
        let row = ask.line.split_whitespace().collect::<Vec<_>>().join(" ");
        self.asked.insert(
            ask.id.clone(),
            Asked {
                line: cut(row, PATH_CELLS),
                vetoed,
                rerun: ask.rerun,
                agent: ask.agent.as_ref().map(|agent| agent.id.clone()),
            },
        );
        // A log says what was asked, and nobody waits for the answer.
        if self.replaying {
            return vetoed;
        }
        if ask.agent.is_some() {
            self.agent_asks
                .push_back(AgentAsk::Permission(Box::new(ask)));
        } else {
            self.permissions.push_back(ask);
        }
        true
    }

    /// How many agents wait for an answer.
    pub(crate) fn agents_asking(&self) -> usize {
        let asked = self.permissions.iter().map(|ask| ask.agent.as_ref());
        let held = self.agent_asks.iter().map(AgentAsk::agent);
        let on_screen = self.question.iter().map(|asked| asked.agent.as_ref());
        let behind = self.questions.iter().map(|asked| asked.agent.as_ref());
        asked
            .chain(held)
            .chain(on_screen)
            .chain(behind)
            .flatten()
            .map(|agent| agent.id.as_str())
            .collect::<HashSet<_>>()
            .len()
    }

    /// Whether one of them asks something else than a permission.
    pub(crate) fn agents_ask_more(&self) -> bool {
        let held = |ask: &AgentAsk| matches!(ask, AgentAsk::Question(_));
        self.agent_asks.iter().any(held)
            || self.question.as_ref().is_some_and(|it| it.agent.is_some())
            || self.questions.iter().any(|it| it.agent.is_some())
    }

    /// How many permission questions wait.
    pub(crate) fn permissions_waiting(&self) -> usize {
        let held = |ask: &&AgentAsk| matches!(ask, AgentAsk::Permission(_));
        self.permissions.len() + self.agent_asks.iter().filter(held).count()
    }

    /// The folder a call names for itself, spelled out.
    fn dir_of(&self, call_id: &CallId) -> Option<String> {
        let calls = self.canonical.last_reply_calls();
        let call = calls.into_iter().find(|call| call.call_id == *call_id)?;
        let args: serde_json::Value = serde_json::from_str(&call.arguments_raw).ok()?;
        let mut dir = args.get("dir")?.as_str()?.trim().to_owned();
        spell::spell(&mut dir);
        (!dir.is_empty() && dir != ".").then_some(dir)
    }

    /// Give a call that waits a row, when the provider sent no fragment to write one
    /// from: `tool.started` is only recorded once it may run.
    fn show_call(&mut self, call_id: &CallId) {
        let written = self.composing.iter().any(|call| {
            call.block.is_some() && call.call_id.as_ref().is_none_or(|id| id == call_id)
        });
        if written {
            return;
        }
        let calls = self.canonical.last_reply_calls();
        if let Some(call) = calls.into_iter().find(|call| call.call_id == *call_id) {
            let index = self.composing.iter().map(|call| call.index + 1).max();
            self.compose(&ToolCallDelta::new(
                index.unwrap_or_default(),
                Some(call.call_id),
                Some(call.name),
                Some(call.arguments_raw),
            ));
        }
    }

    /// Take down a question somebody answered, wherever it was waiting, and leave
    /// the answer in the transcript.
    pub(super) fn permission_resolved(
        &mut self,
        id: &PermissionId,
        answer: PermissionDecision,
        by: ApprovalBy,
        reason: Option<&str>,
    ) -> bool {
        let asked = self.asked.remove(id);
        let note = asked.and_then(|asked| asked.note(answer, by, reason));
        let said = note.is_some();
        if let Some(note) = note {
            self.feedback(note);
        }
        self.drop_permissions(|ask| ask.id == *id) || said
    }

    /// Drop the questions about calls that are over. One with no call is a job's.
    pub(super) fn drop_call_permissions(&mut self) {
        self.drop_permissions(|ask| ask.call_id.is_some());
    }

    fn drop_permissions(&mut self, gone: impl Fn(&Ask) -> bool) -> bool {
        let front = self.permissions.front().is_some_and(&gone);
        let before = self.permissions_waiting();
        self.permissions.retain(|ask| !gone(ask));
        self.agent_asks
            .retain(|ask| !matches!(ask, AgentAsk::Permission(ask) if gone(ask)));
        self.taking_agents &= !self.agent_asks.is_empty();
        if front {
            self.stand_permission();
        }
        self.permissions_waiting() != before
    }

    /// Start the wait of the question that is on screen from now on.
    pub(super) fn stand_permission(&mut self) {
        if let Some(ask) = self.permissions.front_mut() {
            ask.standing = Standing::default();
        }
    }
}

impl App {
    /// Bring the oldest question of an agent forward, when the person is free for it:
    /// nothing is in front of the prompt field, and nothing is in the field unless they
    /// asked for the question.
    pub(crate) fn bring_agents_forward(&mut self) {
        let writes = !self.input.text().is_empty() || self.recalling().is_some();
        // What is on screen counts, whether or not it has the keyboard yet.
        if self.drawn() != Front::Prompt || (writes && !self.taking_agents) {
            return;
        }
        match self.agent_asks.pop_front() {
            Some(AgentAsk::Permission(ask)) => {
                self.permissions.push_back(*ask);
                self.stand_permission();
            }
            Some(AgentAsk::Question(asked)) => {
                self.questions.push_back(*asked);
                self.show_next_question();
            }
            None => {}
        }
        self.taking_agents &= !self.agent_asks.is_empty();
    }

    /// Take up what agents ask now, over whatever is in the prompt field.
    ///
    /// The box is there from this key on, so an `Enter` right behind it cannot send
    /// the line it was pressed over.
    pub(crate) fn take_agents(&mut self) {
        self.taking_agents = !self.agent_asks.is_empty();
        match self.taking_agents {
            true => self.bring_agents_forward(),
            false => self.open_later(),
        }
    }

    /// A key while a permission question is on screen.
    pub(super) fn permission_key(&mut self, keymap: &Keymap, key: &KeyEvent) -> Action {
        let Some(ask) = self.conversation.permissions.front_mut() else {
            return Action::None;
        };
        let boxed = keymap.approval(key);
        if boxed == Some(KeyAction::ApprovalDeny) {
            return self.answer_permission(PermissionAnswer::deny(None));
        }
        if !ask.standing.seen() {
            return self.beside_permission(keymap, key);
        }
        match boxed {
            Some(action @ (KeyAction::ApprovalPageUp | KeyAction::ApprovalPageDown))
                if ask.read().max_scroll > 0 =>
            {
                ask.scroll(action == KeyAction::ApprovalPageDown);
                return Action::None;
            }
            _ => {}
        }
        if matches!(key.code, KeyCode::Tab | KeyCode::BackTab)
            && !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            ask.turn();
            return Action::None;
        }
        if ask.stage != Stage::Answering {
            if self.scroll_behind(keymap, key, Context::Approval) {
                return Action::None;
            }
            return self.permission_typed(boxed.or_else(|| keymap.question(key)), key);
        }
        match boxed {
            Some(KeyAction::ApprovalPrevious) => ask.step(false),
            Some(KeyAction::ApprovalNext) => ask.step(true),
            Some(KeyAction::ApprovalChoose) => return self.choose_permission(),
            _ => return self.beside_permission(keymap, key),
        }
        Action::None
    }

    /// A key the box does not take: only one that interrupts or moves the view still
    /// does what it always does.
    fn beside_permission(&mut self, keymap: &Keymap, key: &KeyEvent) -> Action {
        match keymap.focus(key) {
            Some(KeyAction::Interrupt) => self.interrupt_permission(),
            _ => self.beside_box(keymap, key),
        }
    }

    /// A key while a field of the box has the keyboard: it is edited as the prompt
    /// is, on one line.
    fn permission_typed(&mut self, action: Option<KeyAction>, key: &KeyEvent) -> Action {
        let Some(ask) = self.conversation.permissions.front_mut() else {
            return Action::None;
        };
        match action {
            Some(
                KeyAction::ApprovalChoose | KeyAction::QuestionSubmit | KeyAction::SubmitAlternate,
            ) => return self.choose_permission(),
            Some(KeyAction::Interrupt) => return self.interrupt_permission(),
            Some(KeyAction::ApprovalPrevious | KeyAction::CursorUp) => ask.step_field(false),
            Some(KeyAction::ApprovalNext | KeyAction::CursorDown) => ask.step_field(true),
            Some(action) => {
                if let Some(input) = ask.typing() {
                    input.edit_by(action);
                }
            }
            None => {
                if let KeyCode::Char(character) = key.code
                    && !key.modifiers.contains(KeyModifiers::CONTROL)
                    && let Some(input) = ask.typing()
                {
                    type_line(input, &character.to_string());
                }
            }
        }
        ask.check(&self.workspace);
        Action::None
    }

    /// A paste goes to the field of the box that has the keyboard, and nowhere when
    /// none does.
    pub(super) fn permission_paste(&mut self, text: &str) {
        let Some(ask) = self.conversation.permissions.front_mut() else {
            return;
        };
        if ask.standing.seen()
            && let Some(input) = ask.typing()
        {
            type_line(input, text);
            ask.check(&self.workspace);
        }
    }

    fn choose_permission(&mut self) -> Action {
        let front = self.conversation.permissions.front_mut();
        match front.and_then(|ask| ask.choose(&self.workspace)) {
            Some(answer) => self.answer_permission(answer),
            None => Action::None,
        }
    }

    /// Stop the turn, which refuses the question with it. With nothing running, as
    /// when a job asks, there is only the question to stop: the prompt in the field
    /// is not on screen to be thrown away, and leaving is not what was meant. Nor is an
    /// agent's question a reason to stop the turn of the session above it.
    fn interrupt_permission(&mut self) -> Action {
        let agents = self
            .permissions
            .front()
            .is_some_and(|ask| ask.agent.is_some());
        if self.status.busy() && !agents {
            self.interrupt()
        } else {
            self.answer_permission(PermissionAnswer::deny(None))
        }
    }

    /// Close the box on `answer` and bring the next one forward.
    fn answer_permission(&mut self, answer: PermissionAnswer) -> Action {
        let Some(ask) = self.permissions.pop_front() else {
            return Action::None;
        };
        self.show_next_question();
        Action::ResolvePermission(ask.id, answer)
    }
}

pub(crate) mod glob;
pub(crate) mod spell;

#[cfg(test)]
pub(crate) mod tests;
