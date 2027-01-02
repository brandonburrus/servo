//! What the surface is showing, and what a keypress does to it.
//!
//! The state is the transcript as blocks, the line being typed, and one status.
//! Events from the session fold into it; keypresses ask it for an action. Drawing
//! is [`crate::view`]'s business and the terminal is [`crate::terminal`]'s, so
//! everything here can be tested without either.

use crossterm::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyModifiers, ModifierKeyCode, MouseEvent, MouseEventKind,
};
use servo_agent_plugin_sdk::AgentState;
use servo_agent_plugin_sdk::ModelNames;
use servo_agent_plugin_sdk::ProgramVersion;
use servo_agent_plugin_sdk::display_safe;
use servo_agent_plugin_sdk::protocol::{
    MsgId, PlanNote, QuestionPage, Routed, ShownWidget, WorkflowNews,
};
use servo_agent_plugin_sdk::{
    ApprovalDecision, ApprovalId, AskingAgent, AssistantBlock, BrowserCell, CallId, ContentPart,
    Escalation, Event, EventPayload, GoalNote, GrantDecision, GrantId, InvocationId, Machine,
    NetworkGrant, NoticeKind, PermissionAnswer, PermissionId, QuestionId, QuestionLook,
    QuestionReply, QuestionStep, ReapOutcome, SecretAnswer, StartupQuestion, ToolCallDelta,
    TransientPayload, TurnId, TurnReason, Usage, WakeTrigger, Warning,
};
use servo_agent_plugin_sdk::{
    CHATS_DIR, CommandLevel, Delivery, MentionedFile, Notifications, SessionId, StreamItem,
    SubmitWhileRunning, TranscriptVerbosity, TurnOutcome,
};
use servo_agent_plugin_sdk::{MemoryCounts, MemoryTouch};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::aside::Outcome as AsideOutcome;
use crate::browser::reading::ReadFirst;
use crate::clicks::{Clicks, Press};
use crate::compose::ComposingCall;
use crate::dictation::Dictating;
use crate::figures::Lines;
use crate::files::Files;
use crate::held::{Back, Ending, Held, Line, Position, Work};
use crate::history::History;
use crate::input::LINE_EDITS;
use crate::input::vim::Hands;
use crate::input::{Draft, Input};
use crate::keymap::{Context, Key, KeyAction, Keymap};
use crate::leaving::{Answer, Leaving, Parting};
use crate::mention::{self, Mention};
use crate::menu::{Candidate, Kind, Menu, Offered, Source};
use crate::naming::OtherSessions;
use crate::numbers::Numbers;
use crate::queue::{End, Queue, Ticket};
use crate::reviewing::{Came, Review};
use crate::view::{Docked, PULSE};
use servo_agent_plugin_sdk::palette::{Palette, Role};
use tokio::sync::oneshot;

use attaching::Reads;
pub(crate) use blocks::{Blocks, BlocksRef};
use conversation::Own;
pub(crate) use conversation::{Compactor, Conversation};
use editing::{Ask, Editing};
pub(crate) use modal::Modal;

/// How much of a running command's output is kept to draw.
///
/// A command can print megabytes and the terminal shows a screenful; what is kept
/// is the tail, and the file the rest went to is what expansion reads.
const TAIL: usize = 4096;

/// How much of the saved output expanding a block reads back.
///
/// The file can be megabytes; a block that is open shows the end of it, which is
/// the part a failure is in, and the read stops where a terminal stops being able
/// to make use of it. The path the summary carries is the rest.
const EXPAND: u64 = 64 * 1024;

/// How many rows one notch of the wheel moves the transcript.
///
/// Two, not the scrollback's three: a transcript row is a wrapped line of a
/// conversation rather than a line of output, so a notch is worth less of it and
/// a reader who over-scrolls has further to walk back.
pub(crate) const WHEEL: usize = 2;

/// What kind of thing a note is, which is what its mark says.
///
/// The mark names the kind and the tone says how much it matters, so neither has
/// to be inferred from the words: `~` is the machine talking about itself, `?` is
/// the surface waiting on the person, `▰` is a compaction outcome, `↵` is a
/// harness wake, and `◎` is the session's goal.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum NoteKind {
    /// The harness talking: what a command did or why it did nothing, a session
    /// started, a leftover command stopped. True, and not news.
    Feedback,
    /// The surface is asking, and will not go on without an answer.
    Question,
    /// Context was compacted, or the request had nothing to do.
    Compaction,
    /// The harness activated itself, such as when a background job settled.
    Wake,
    /// What became of the session's goal.
    Goal(GoalNote),
    /// What became of a plan or one of its tasks.
    Plan(PlanNote),
    /// Another session of the user's asked this one something.
    Asked { answered: bool, duration_ms: u64 },
}

/// The kind of file a turn carried, which is the word the transcript draws for it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum AttachmentKind {
    Image,
    Pdf,
    Audio,
    /// A document of a kind the surface has no word for. The log can hold one
    /// that a later build wrote, and it is drawn as what it is rather than
    /// passed off as a PDF.
    Document,
}

/// A picture that the model showed the person.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct ShownPicture {
    pub(crate) name: String,
    pub(crate) caption: Option<String>,
    /// The file that the session keeps of it.
    pub(crate) kept: Option<PathBuf>,
}

/// A file a person's message carried, as the transcript names it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Attachment {
    pub(crate) kind: AttachmentKind,
    /// What the log called it, usually the file name. An image may have none.
    pub(crate) name: Option<String>,
    /// Where an image is, for a terminal that shows it.
    pub(crate) kept: Option<PathBuf>,
}

impl Attachment {
    /// The attachment a part of a message is, when it is one. `folder` is that of the
    /// session it is in.
    fn of(part: &ContentPart, folder: Option<&Path>) -> Option<Self> {
        match part {
            ContentPart::Image { name, blob, .. } => Some(Self {
                kind: AttachmentKind::Image,
                name: name.clone(),
                kept: folder.and_then(|folder| crate::pictures::kept(folder, blob)),
            }),
            ContentPart::Document {
                media_type, name, ..
            } => Some(Self {
                kind: match media_type.as_str() {
                    "application/pdf" => AttachmentKind::Pdf,
                    _ => AttachmentKind::Document,
                },
                name: Some(name.clone()),
                kept: None,
            }),
            ContentPart::Audio { name, .. } => Some(Self {
                kind: AttachmentKind::Audio,
                name: Some(name.clone()),
                kept: None,
            }),
            _ => None,
        }
    }
}

/// How a turn ended, and what it took.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TurnEnd {
    pub(crate) id: TurnId,
    pub(crate) reason: TurnReason,
    /// Absent when the log does not say when it began.
    pub(crate) took: Option<Duration>,
    /// When it ended, in the time of the log.
    pub(crate) at: Option<i64>,
    /// What it cost with everything its agents did, in the units of
    /// [`COST_UNITS_PER_USD`](servo_agent_plugin_sdk::COST_UNITS_PER_USD). Known only with a model
    /// that has a price.
    pub(crate) cost: Option<u64>,
    /// The messages it answered, whose costs are its own.
    pub(crate) messages: Vec<MsgId>,
    /// Absent when it changed nothing, and of a turn that ran before the session was opened
    /// here.
    pub(crate) lines: Option<Lines>,
    /// Which models a router chose for it, when one was asked.
    pub(crate) routed: Option<TurnRouted>,
}

/// A remark that names models by what a person calls them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ModelsNote {
    /// As it came, with ids.
    message: String,
    /// Those ids, as `provider/model`.
    models: Vec<String>,
    pub(crate) said: String,
}

impl ModelsNote {
    pub(super) fn new(message: String, provider: &str, models: &[String]) -> Self {
        let models = models.iter().map(|model| format!("{provider}/{model}"));
        Self {
            models: models.collect(),
            said: message.clone(),
            message,
        }
    }

    /// Say it with the names that `names` has. Says whether that is new.
    pub(super) fn say(&mut self, names: &ModelNames) -> bool {
        let words = self.message.split(' ').map(|word| {
            let id = word.trim_end_matches([',', '.', ':']);
            let known = self
                .models
                .iter()
                .find(|model| !id.is_empty() && bare(model) == id);
            match known {
                Some(model) => format!("{}{}", called(model, names), &word[id.len()..]),
                None => word.to_owned(),
            }
        });
        let said = words.collect::<Vec<_>>().join(" ");
        std::mem::replace(&mut self.said, said.clone()) != said
    }
}

/// The id in `provider/model`.
fn bare(model: &str) -> &str {
    model.split_once('/').map_or(model, |(_, id)| id)
}

/// What a person calls `model`, written `provider/model`, where the provider goes without
/// saying.
fn called(model: &str, names: &ModelNames) -> String {
    let (_, name) = names.model(model);
    let name = if name == model { bare(model) } else { name };
    display_safe(name).into_owned()
}

/// What a router did in a turn.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct TurnRouted {
    router: String,
    /// Each once, as `provider/model`, in the order they were first used.
    models: Vec<String>,
    /// The same as a person reads it, such as `Fusion used Opus 5.6`.
    pub(crate) said: String,
}

impl TurnRouted {
    /// How many models are named before the others are counted.
    const NAMED: usize = 3;

    /// Add what a reply says its router did. `provider` is the one that was asked.
    pub(crate) fn add(&mut self, provider: &str, routed: Routed) {
        let models = routed.models.iter();
        self.merge(Self {
            router: routed.router,
            models: models.map(|model| format!("{provider}/{model}")).collect(),
            said: String::new(),
        });
    }

    /// Add what came later in the turn.
    pub(super) fn merge(&mut self, later: Self) {
        self.router = later.router;
        for model in later.models {
            if !self.models.contains(&model) {
                self.models.push(model);
            }
        }
    }

    /// Say it with the names that `names` has. Says whether that is new.
    pub(crate) fn say(&mut self, names: &ModelNames) -> bool {
        let mut models: Vec<String> = self.models.iter().map(|id| called(id, names)).collect();
        // Two ids can have one name.
        let mut seen = BTreeSet::new();
        models.retain(|name| seen.insert(name.clone()));
        if models.len() > Self::NAMED {
            let more = models.len() - (Self::NAMED - 1);
            models.truncate(Self::NAMED - 1);
            models.push(format!("{more} more"));
        }
        let last = models.pop().unwrap_or_default();
        let models = match models.is_empty() {
            true => last,
            false => format!("{} and {last}", models.join(", ")),
        };
        let said = format!("{} used {models}", display_safe(&self.router));
        std::mem::replace(&mut self.said, said.clone()) != said
    }
}

impl TurnEnd {
    /// Add up what its messages cost. Says whether that is new.
    pub(super) fn costs(&mut self, costs: &BTreeMap<MsgId, u64>) -> bool {
        let each = self.messages.iter().map(|message| costs.get(message));
        let cost = each
            .sum::<Option<u64>>()
            .filter(|_| !self.messages.is_empty());
        std::mem::replace(&mut self.cost, cost) != cost
    }

    /// Say how long it took, now that it is known when it began.
    pub(super) fn began(&mut self, began: Option<i64>) {
        let took = self
            .at
            .zip(began)
            .map(|(at, began)| at.saturating_sub(began));
        self.took = took
            .and_then(|took| u64::try_from(took).ok())
            .map(Duration::from_millis);
    }
}

/// The rows of the terminal that a completion list leaves to the lines around it: the title
/// line, one row of the conversation, the line over the prompt field, the field with its
/// edges, the two lines under it, and the top edge of the list.
const AROUND_LIST: u16 = 9;

/// One piece of the transcript.
pub(crate) enum Block {
    /// What the person asked for, and what became of it.
    User {
        text: String,
        /// Whether the line actually ran. A line the surface could not run takes
        /// the alert tone on its `◆`, so the mark cannot promise success over the
        /// failure printed under it.
        ran: bool,
        /// The files the line named with `@`, which went to the model beside it and
        /// which the reader gets one row each of instead of their text.
        files: Vec<MentionedFile>,
        /// The files the message carried, in the order it was sent. A line the
        /// surface typed itself carries none.
        attachments: Vec<Attachment>,
        /// The stretches of `text` that name a real command or skill, or an input of a
        /// workflow, in the tone the field gave them. Only a line the surface echoed
        /// knows which of its bytes were typed, so a line read back from a log has none,
        /// but for one that asked for a workflow.
        marks: Vec<(Range<usize>, Role)>,
        /// The stretches that name an agent, as the log says.
        agents: Vec<Range<usize>>,
    },
    /// What the model thought, what it said, whether it is still saying it, and
    /// how long it spent thinking.
    ///
    /// The clock is the window the model spent reasoning, measured from its first
    /// thought to the first thing it did that was not one — a word, a call, or the
    /// end of the reply. A turn thinks more than once, so the window is the last
    /// one the model opened: a clock still counting from the first thought would
    /// report a number neither the log nor the reader has.
    Reply {
        text: String,
        /// The reasoning the model streamed, which is drawn under the thought row
        /// while the turn is still in flight and folded away once it is not.
        reasoning: String,
        running: bool,
        thought: Option<Duration>,
        /// Whether the clock is still counting, which is whether the model is
        /// thinking right now.
        ///
        /// Kept beside the clock rather than read from it: a thought that has ended
        /// and one that has just begun can hold the same number, and only one of them
        /// is something to show as happening.
        thinking: bool,
    },
    /// How a turn ended.
    Turn(TurnEnd),
    /// A command, its tail, and how it ended.
    Tool(Tool),
    /// A skill the person loaded with its slash command.
    ///
    /// The turn that command sent is the whole of the skill's text, which the
    /// model needs and the reader does not: this is the one line they get instead,
    /// the way a finished thought is one line and not the reasoning. A skill the
    /// model loads itself is a [`Block::Tool`] that [`Tool::skill_load`] reads.
    Skill { name: String },
    /// What an agent answered the session that started it, or text that came from somewhere
    /// else, such as an issue.
    ///
    /// It is drawn as the command that did the work would be: the title says which agent
    /// ended and how, and the words fold as a command's output does. They are the
    /// agent's and nobody else's, so they have none of the marks of a turn or a reply.
    Report {
        title: String,
        words: String,
        /// How it ended, when its end was seen.
        state: Option<AgentState>,
        took_ms: Option<u64>,
        /// The other program that answered, whose name comes first in `title`.
        program: Option<ProgramVersion>,
        /// Whether another session of the user's wrote it, whose title `title` then is.
        is_session: bool,
        expanded: bool,
    },
    /// Pictures that the model showed the person.
    Pictures(Vec<ShownPicture>),
    /// Markdown a slash command printed.
    ///
    /// It is drawn the way a reply is and is not part of the conversation: a
    /// command talks to the person, so nothing it says is logged or sent.
    Output(String),
    /// What the person answered to a question that waited, which came to the model as a
    /// message.
    Answer { name: String, answer: String },
    /// Something the session could not do, or wants read.
    Note { kind: NoteKind, text: String },
    /// What happened to a run of a workflow.
    Workflow(WorkflowNews),
    /// A remark that names models, drawn as a [`Feedback`](NoteKind::Feedback) note.
    Models(ModelsNote),
    /// Something to look twice at, and the specific way to resolve it.
    Warning { message: String, hint: String },
    /// A line that did not run, and the specific way to resolve it.
    ///
    /// Drawn with the command line's own two words, `Error:` and `Hint:`, so a
    /// reader learns one vocabulary in both surfaces rather than two.
    Failure { problem: String, hint: String },
}

pub(crate) struct Tool {
    pub(crate) call_id: CallId,
    pub(crate) description: String,
    /// Whether `description` is the composing stand-in rather than the model's
    /// own sentence, drawn dim and italic until the description arrives.
    pub(crate) description_placeholder: bool,
    pub(crate) command: String,
    /// The named shell it runs in.
    pub(crate) shell: Option<String>,
    pub(crate) output: String,
    pub(crate) state: ToolState,
    /// The background job it goes on as, when it is one.
    pub(crate) job: Option<String>,
    pub(crate) exit: Option<i32>,
    pub(crate) duration_ms: Option<u64>,
    pub(crate) output_bytes: Option<u64>,
    /// How many line breaks the output has streamed so far.
    ///
    /// The tail keeps only the newest bytes, so its own newline count stops
    /// growing once the window fills even though the output has not.
    pub(crate) output_newlines: u64,
    /// How many logical lines the finished output had, as the executor counted
    /// them. `None` while the command is still running or was built by a test.
    pub(crate) output_lines: Option<u64>,
    /// The first logical line of the output, kept beside the tail so a collapsed
    /// finished block can show it without reading a capture again.
    pub(crate) output_head: String,
    pub(crate) output_path: Option<String>,
    /// Whether `output` is the whole output rather than a preview of it.
    ///
    /// Counted rather than compared: a preview can be longer than the output it
    /// previews (a rewritten result, or a line that carried an omission notice),
    /// so its length says nothing about what is missing from it.
    pub(crate) output_whole: bool,
    pub(crate) binary: bool,
    pub(crate) expanded: bool,
    /// When the call began running, which is what the clock on its row counts from.
    ///
    /// The surface's own, so the row can count up while it runs: the log times a
    /// call once it is over, and a reader watching one wants the number moving now
    /// rather than the word `running` in the place the time goes.
    pub(crate) started: Option<Instant>,
    /// Whether the person ran it with `!`, rather than the model asking for it.
    ///
    /// Such a command is headed by itself and shows its output, because both are
    /// what the person asked for, and it is never folded into a summary of the
    /// model's work.
    pub(crate) person: bool,
    /// How many owner questions this call asked.
    ///
    /// Counted from the `question.requested` events that name the call, so a
    /// call that asks more than once counts each one and the summary can keep
    /// questions apart from ordinary commands.
    pub(crate) questions: usize,
    /// How many background jobs this call started cleanly.
    ///
    /// Counted when the nested `job start` invocation records a zero exit, so a
    /// failed or unclosed start is not rolled up as a job. A call that became a job is
    /// one more.
    pub(crate) background_jobs: usize,
    /// How many MCP tools this call ran cleanly, counted as
    /// [`Tool::background_jobs`] is.
    pub(crate) mcp_calls: usize,
    /// How many web pages this call read, counted as [`Tool::background_jobs`] is.
    pub(crate) web_pages: usize,
    /// How many agents this call started, counted as [`Tool::background_jobs`] is.
    pub(crate) agents_started: usize,
    /// What this call did to memories.
    pub(crate) memories: Vec<MemoryTouch>,
}

/// How a command ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ToolState {
    /// The model is still writing the call, so there is nothing to run yet. A
    /// call in this state is a candidate for being started, not a command, and a
    /// round that ends without starting it leaves nothing behind.
    Composing,
    Running,
    Ok,
    /// It reached the default time limit and goes on as a background job.
    Job,
    Failed,
    Stopped,
}

impl Tool {
    /// A command that has begun and printed nothing yet.
    fn running(call_id: CallId, description: String, command: String, person: bool) -> Self {
        Self {
            call_id,
            description,
            description_placeholder: false,
            command,
            shell: None,
            output: String::new(),
            state: ToolState::Running,
            job: None,
            exit: None,
            duration_ms: None,
            output_bytes: None,
            output_newlines: 0,
            output_lines: None,
            output_head: String::new(),
            output_path: None,
            output_whole: true,
            binary: false,
            // What a person ran is what they asked to see, so it opens
            // with its output showing rather than behind a key.
            expanded: person,
            started: None,
            person,
            questions: 0,
            background_jobs: 0,
            mcp_calls: 0,
            web_pages: 0,
            agents_started: 0,
            memories: Vec::new(),
        }
    }

    /// Whether the block draws the command under its description. A command the
    /// person ran is its own description, so a second row would say it twice.
    pub(crate) fn shows_command(&self, commands: CommandLevel) -> bool {
        !self.person && (self.expanded || commands != CommandLevel::Description)
    }

    /// Whether the block draws what the command printed. Output is what a reader
    /// opts into, except when there is something to answer for — a failure's
    /// output is the failure — and what a person ran is what they came to see.
    pub(crate) fn shows_output(&self, commands: CommandLevel) -> bool {
        self.expanded
            || self.person
            || matches!(self.state, ToolState::Failed)
            || commands == CommandLevel::Output
    }

    /// The skill this command loaded, when loading one is all it did.
    ///
    /// The model loads a skill by running `skill <name>`, and what that prints is
    /// the skill's text. Only the whole command is read that way: a line that does
    /// anything else besides, or names something that is not a skill's name, is an
    /// ordinary command, so what it printed is never hidden by a guess. A call still
    /// being written is never read, because half a name is a name.
    pub(crate) fn skill_load(&self) -> Option<&str> {
        if self.state == ToolState::Composing {
            return None;
        }
        let mut words = self.command.split_whitespace();
        let (Some("skill"), Some(name), None) = (words.next(), words.next(), words.next()) else {
            return None;
        };
        servo_agent_plugin_sdk::is_skill_name(name).then_some(name)
    }
}

impl Tool {
    /// What this call did to memories, when that is all it did.
    pub(crate) fn memory_sentence(&self) -> Option<String> {
        match self.state {
            ToolState::Ok => servo_agent_plugin_sdk::memory_sentence(&self.command, &self.memories),
            _ => None,
        }
    }
}

/// Whether `sent`, the words of a message as the session committed it, is `line`, the
/// words that were typed.
///
/// The session redacts what it is sent before it commits it, so a line with a
/// secret in it comes back with each one written `[redacted]` and the count the host
/// appends after the words. The line is what the person wrote and the message is
/// what the session kept, and the files of the second belong under the first.
pub(crate) fn accepted(line: &str, sent: &str) -> bool {
    if line == sent {
        return true;
    }
    let sent = match sent.rsplit_once("\n[redacted ") {
        Some((words, count))
            if count
                .strip_suffix(" secret(s)]")
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) =>
        {
            words
        }
        _ => sent,
    };
    let mut pieces = sent.split("[redacted]");
    let first = pieces.next().unwrap_or_default();
    let Some(mut rest) = line.strip_prefix(first) else {
        return false;
    };
    let pieces: Vec<&str> = pieces.collect();
    let Some((last, middle)) = pieces.split_last() else {
        return rest.is_empty();
    };
    // Each secret was at least a character, and the words between two of them are
    // found where the first one ends.
    for piece in middle {
        let Some(skip) = rest.chars().next().map(char::len_utf8) else {
            return false;
        };
        let Some(at) = rest[skip..].find(piece) else {
            return false;
        };
        rest = &rest[skip + at + piece.len()..];
    }
    rest.strip_suffix(last)
        .is_some_and(|secret| !secret.is_empty())
}

/// Whether a skill turn sent for a prompt that named skills mid-line carries
/// `line` as its arguments, after the same redaction a typed line gets.
pub(crate) fn skill_accepted(typed: &str, line: &str) -> bool {
    typed
        .rsplit_once("\n\nARGUMENTS: ")
        .is_some_and(|(_, args)| accepted(line.trim(), args))
}

/// Those of the names at `expand` in `line` that are of skills.
fn skill_names(line: &str, expand: &[Range<usize>]) -> Vec<Range<usize>> {
    let names = expand.iter().filter(|name| {
        let written = line.get((*name).clone());
        written.is_some_and(|written| written.starts_with('/'))
    });
    names.cloned().collect()
}

/// A run of transcript blocks the condensed view treats as one thing.
///
/// In full verbosity every block stands alone. In condensed verbosity, adjacent
/// pure thoughts and commands are grouped so a long working stretch can fold into
/// one summary row.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Unit {
    Block(usize),
    Group { start: usize, end: usize },
}

impl Unit {
    pub(crate) fn start(self) -> usize {
        match self {
            Self::Block(at) => at,
            Self::Group { start, .. } => start,
        }
    }

    pub(crate) fn end(self) -> usize {
        match self {
            Self::Block(at) => at + 1,
            Self::Group { end, .. } => end,
        }
    }
}

/// The units the transcript draws at the chosen verbosity.
pub(crate) fn units(blocks: BlocksRef<'_>, transcript: TranscriptVerbosity) -> Vec<Unit> {
    if transcript == TranscriptVerbosity::Full {
        return blocks
            .numbers(blocks.start()..blocks.end())
            .map(Unit::Block)
            .collect();
    }
    let mut units = Vec::new();
    let mut numbers = blocks.numbers(blocks.start()..blocks.end()).peekable();
    let folds = |at: &usize| blocks.get(*at).is_some_and(groupable);
    while let Some(at) = numbers.next() {
        if !folds(&at) {
            units.push(Unit::Block(at));
            continue;
        }
        while numbers.next_if(folds).is_some() {}
        // Up to the block after it, so that the two meet whatever was between them.
        let end = numbers.peek().copied().unwrap_or(blocks.end());
        units.push(Unit::Group { start: at, end });
    }
    units
}

/// The first block of the group `at` belongs to, or `at` when it is alone.
pub(crate) fn group_start_at(
    blocks: BlocksRef<'_>,
    transcript: TranscriptVerbosity,
    at: usize,
) -> usize {
    if transcript == TranscriptVerbosity::Full || !blocks.get(at).is_some_and(groupable) {
        return at;
    }
    let mut start = at;
    while let Some(before) = blocks.number_before(start)
        && blocks.get(before).is_some_and(groupable)
    {
        start = before;
    }
    start
}

/// Whether a block belongs in a condensed working group.
///
/// Only pure thinking, commands, and agents that are working or succeeded may be hidden:
/// prose is the answer the reader came for, and a note or an error is news. A command that
/// failed is a step of the work, which the model reads and goes on from. One that was
/// stopped was cut short, so it stays.
pub(crate) fn groupable(block: &Block) -> bool {
    match block {
        Block::Reply {
            text, reasoning, ..
        } => text.trim().is_empty() && !reasoning.trim().is_empty(),
        Block::Tool(tool) => !tool.person && tool.state != ToolState::Stopped,
        Block::Skill { .. } => true,
        // Any other end is news, and so is what somebody's plan paid for.
        Block::Report { state, program, .. } => {
            *state == Some(AgentState::Finished) && program.is_none()
        }
        _ => false,
    }
}

fn active_member(block: &Block) -> bool {
    match block {
        Block::Reply {
            running: true,
            thinking: true,
            ..
        } => true,
        Block::Tool(tool) => matches!(tool.state, ToolState::Composing | ToolState::Running),
        _ => false,
    }
}

/// Where the normal, unrolled rendering of `unit` begins.
///
/// A closed group, or one in an idle transcript, folds entirely. A group at the
/// tail of the turn in flight keeps its newest active member rendered normally:
/// streaming thought and running commands stay visible until the next action
/// arrives. A settled command, or an agent's answer, stays as the current result until
/// something takes its place; a settled thought has no result of its own and folds into the
/// summary as soon as its clock closes.
pub(crate) fn group_normal_start(
    blocks: BlocksRef<'_>,
    busy: bool,
    turn_start: usize,
    unit: Unit,
) -> usize {
    match unit {
        Unit::Block(at) => at,
        Unit::Group { start, end } => {
            let current = start.max(turn_start);
            if busy && end == blocks.end() && current < end {
                let is_result = |at: &usize| {
                    matches!(blocks.get(*at), Some(Block::Tool(_) | Block::Report { .. }))
                };
                (current..end)
                    .find(|&at| blocks.get(at).is_some_and(active_member))
                    .or_else(|| blocks.number_before(end).filter(is_result))
                    .unwrap_or(end)
            } else {
                end
            }
        }
    }
}

/// Thinking time carried by a prose reply into the work group before it.
///
/// The answer stays visible in condensed mode, but its closed thought belongs to
/// the work that produced it. When the reply is collapsed, its own `Thought for`
/// row is folded into the preceding group summary rather than repeating it.
pub(crate) fn carried_thought(block: &Block) -> Option<Duration> {
    match block {
        Block::Reply {
            text,
            thought: Some(wait),
            thinking: false,
            ..
        } if !text.trim().is_empty() && *wait >= crate::view::THOUGHT_FLOOR => Some(*wait),
        _ => None,
    }
}

/// What a folded stretch of work adds up to.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) struct Summary {
    /// How long the model thought.
    pub(crate) thought: Option<Duration>,
    /// How many commands finished, not counting the ones that did well and loaded a
    /// skill, asked the owner a question, or started background jobs or agents.
    pub(crate) commands: usize,
    /// How many questions the model asked the owner through finished calls.
    pub(crate) questions: usize,
    /// How many background jobs were started cleanly.
    pub(crate) background_jobs: usize,
    /// How many skills were loaded, by the person or by the model.
    pub(crate) skills: usize,
    /// How many MCP tools were called cleanly.
    pub(crate) mcp_calls: usize,
    /// How many web pages were read.
    pub(crate) web_pages: usize,
    /// How many agents were started cleanly and left to work.
    pub(crate) agents_started: usize,
    /// How many agents finished and gave their answer.
    pub(crate) agents_completed: usize,
    /// What became of memories.
    pub(crate) memories: MemoryCounts,
}

impl Summary {
    /// Whether there is anything to say.
    fn says_something(&self) -> bool {
        self.thought.is_some()
            || self.commands > 0
            || self.questions > 0
            || self.background_jobs > 0
            || self.skills > 0
            || self.mcp_calls > 0
            || self.web_pages > 0
            || self.agents_started > 0
            || self.agents_completed > 0
            || !self.memories.is_empty()
    }
}

/// What a folded work group adds up to, including a trailing prose reply's
/// closed thought when the answer follows the group.
pub(crate) fn group_summary_stats(
    blocks: BlocksRef<'_>,
    busy: bool,
    turn_start: usize,
    unit: Unit,
) -> Option<Summary> {
    let Unit::Group { start, end } = unit else {
        return None;
    };
    let normal = group_normal_start(blocks, busy, turn_start, unit);
    let mut summary = summary_stats(blocks.slice(start..normal)?).unwrap_or_default();
    if normal == end
        && let Some(extra) = blocks.get(end).and_then(carried_thought)
    {
        summary.thought = Some(summary.thought.unwrap_or_default() + extra);
    }
    summary.says_something().then_some(summary)
}

/// What a folded stretch of blocks adds up to: how long was thought, how many
/// commands finished, how many background jobs were started, how many
/// questions were asked, how many skills were loaded, and how many agents were started
/// and completed.
pub(crate) fn summary_stats(blocks: &[Block]) -> Option<Summary> {
    let mut thought = Duration::ZERO;
    let mut summary = Summary::default();
    for block in blocks {
        if let Block::Tool(tool) = block {
            // Whatever became of the rest of the call.
            tool.memories
                .iter()
                .for_each(|touch| summary.memories.add(touch));
        }
        match block {
            Block::Reply {
                thought: Some(wait),
                ..
            } if *wait >= crate::view::THOUGHT_FLOOR => thought += *wait,
            Block::Tool(tool) if matches!(tool.state, ToolState::Ok | ToolState::Job) => {
                let mut ordinary = tool.memories.is_empty()
                    || !servo_agent_plugin_sdk::is_memory_alone(&tool.command);
                if tool.skill_load().is_some() {
                    summary.skills += 1;
                    ordinary = false;
                }
                if tool.questions > 0 {
                    summary.questions += tool.questions;
                    ordinary = false;
                }
                if tool.background_jobs > 0 {
                    summary.background_jobs += tool.background_jobs;
                    ordinary = false;
                }
                if tool.mcp_calls > 0 {
                    summary.mcp_calls += tool.mcp_calls;
                    ordinary = false;
                }
                if tool.web_pages > 0 {
                    summary.web_pages += tool.web_pages;
                    ordinary = false;
                }
                if tool.agents_started > 0 {
                    summary.agents_started += tool.agents_started;
                    ordinary = false;
                }
                if ordinary {
                    summary.commands += 1;
                }
            }
            // Nothing it tried is said to be done.
            Block::Tool(tool) if tool.state == ToolState::Failed => summary.commands += 1,
            Block::Skill { .. } => summary.skills += 1,
            Block::Report {
                state: Some(AgentState::Finished),
                ..
            } => summary.agents_completed += 1,
            _ => {}
        }
    }
    summary.thought = (!thought.is_zero()).then_some(thought);
    summary.says_something().then_some(summary)
}

/// Whether a block is one `Ctrl+O` can open.
pub(crate) fn expandable(block: &Block) -> bool {
    matches!(block, Block::Tool(_) | Block::Report { .. })
        || matches!(
            block,
            Block::Reply { reasoning, .. } if !reasoning.trim().is_empty()
        )
}

/// Whether a unit offers anything for `Ctrl+O` to open or close.
pub(crate) fn unit_expandable(
    blocks: BlocksRef<'_>,
    busy: bool,
    turn_start: usize,
    transcript: TranscriptVerbosity,
    open: &Opened,
    unit: Unit,
) -> bool {
    match unit {
        Unit::Block(at) => blocks.get(at).is_some_and(expandable),
        Unit::Group { start, .. } => {
            if transcript == TranscriptVerbosity::Full {
                return false;
            }
            if open.has(Spot::Group(start)) {
                return true;
            }
            let normal = group_normal_start(blocks, busy, turn_start, unit);
            normal > start && group_summary_stats(blocks, busy, turn_start, unit).is_some()
        }
    }
}

/// What the session is doing, in one phrase.
///
/// Each word is said only while it is true, and no two things share one. A turn that has
/// streamed nothing is `Working`: something was asked for and nothing has come back, and a
/// word for that is all the surface can honestly claim. `Thinking` is reasoning and nothing
/// else, `Writing` is the reply, `Preparing` is a call being written, and `Executing` is a
/// command that runs.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum Status {
    Idle,
    Working,
    Thinking,
    Writing,
    Preparing,
    /// A command is running. Which one is the transcript's business: the block is on the
    /// screen, and a row that named it too would spend the cells the keys need on the same
    /// words twice.
    Executing,
    Retrying(Retry),
    Stopping,
}

/// A request that failed and is about to be tried again.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Retry {
    /// The attempt that comes next, counting from 1.
    pub(crate) attempt: u32,
    /// How many attempts there are, when the log says.
    pub(crate) of: Option<u32>,
    /// When it is sent. `None` when that is not known, as in a log being replayed.
    pub(crate) at: Option<Instant>,
    /// Why the last attempt failed, when the log says.
    pub(crate) reason: Option<String>,
}

impl Retry {
    /// What the surface is doing about it, at `now`.
    ///
    /// The seconds are rounded up, so the count ends at `1s` and the words change
    /// when the attempt is sent rather than a second before.
    fn doing(&self, now: Instant) -> String {
        let left = self
            .at
            .map(|at| at.saturating_duration_since(now))
            .filter(|left| !left.is_zero())
            .map(|left| format!(" in {}s", left.as_millis().div_ceil(1_000)))
            .unwrap_or_default();
        let of = self.of.map(|of| format!(" of {of}")).unwrap_or_default();
        format!("Retrying{left}, attempt {}{of}", self.attempt)
    }
}

impl Status {
    /// What the surface says it is doing, over the transcript.
    ///
    /// One word wherever one will do: the line carries a spinner beside it, and the
    /// spinner is what makes it read as a surface at work rather than a label that
    /// happens to be there. It is capitalized like every other word the surface
    /// uses as a label rather than as a sentence: a readout that opened in lower
    /// case was the one place the surface lowered its voice for no reason. Idle has
    /// no word at all — a surface with nothing in flight has nothing to report, and
    /// a name for that state would be a label that is on the screen whether or not
    /// it is true.
    pub(crate) fn activity(&self) -> Option<String> {
        match self {
            Status::Idle => None,
            Status::Working => Some("Working".to_owned()),
            Status::Thinking => Some("Thinking".to_owned()),
            Status::Writing => Some("Writing".to_owned()),
            Status::Preparing => Some("Preparing".to_owned()),
            Status::Executing => Some("Executing".to_owned()),
            Status::Retrying(retry) => Some(retry.doing(Instant::now())),
            Status::Stopping => Some("Stopping".to_owned()),
        }
    }

    /// Why it is doing that, which the row says after the word when it has room.
    pub(crate) fn reason(&self) -> Option<&str> {
        match self {
            Status::Retrying(retry) => retry.reason.as_deref(),
            _ => None,
        }
    }

    pub(crate) fn busy(&self) -> bool {
        !matches!(self, Status::Idle)
    }
}

/// Text to put on the clipboard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Copying {
    pub(crate) text: String,
    /// What it is, for the line that says how it went: `the reply`.
    pub(crate) what: &'static str,
}

/// What a keypress asked the surface to do next.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Action {
    /// Nothing beyond a redraw.
    None,
    /// Send this line: as the turn that runs next, or as a turn to start now.
    Send(String),
    /// Deliver this line to the turn that is running.
    Steer(String),
    /// Run this `/name` line here rather than sending it.
    Slash(String),
    /// Send `line`, which names skills after its start.
    InlineSkills { line: String, steer: bool },
    /// Run this command for the person, without a turn: what follows a typed `!`.
    Shell(String),
    /// Write the line in the person's own editor.
    Edit,
    /// Open a changed file in the person's own editor.
    Open(crate::diff::At),
    /// Open what a plugin says that waits for the person.
    OpenWaiting,
    /// Open the picture in this file in the program for pictures.
    OpenPicture(PathBuf),
    /// Show the command with this call id in `/inspect`.
    Inspect(String),
    /// Start a recording into the field, or stop the one that is on.
    Dictate,
    /// Stop the process until the shell has it go on.
    Suspend,
    /// Stop the turn that is running.
    Interrupt,
    /// Stop the command that is running.
    Cancel,
    /// Leave, or ask first when that would end something.
    Quit,
    /// Leave the session, which goes on.
    Detach,
    /// Answer the approval request on screen.
    Resolve(ApprovalId, ApprovalDecision),
    /// Answer or decline the owner question on screen.
    ResolveQuestion(QuestionId, QuestionReply),
    /// Answer the permission question on screen.
    ResolvePermission(PermissionId, PermissionAnswer),
    /// Answer the grant request on screen.
    ResolveGrant(GrantId, GrantDecision),
    /// Move this session to the next permission mode.
    CyclePermissions,
    /// Stop every background job the session has running.
    ForceStop,
    /// Do what the `/agents` screen asks of an agent.
    Agents(crate::agents::Ask),
    /// Open the `/sessions` screen.
    ShowSessions,
    /// Do what the `/sessions` screen asks of a session.
    Sessions(crate::sessions::Ask),
    /// Do what was decided about messages that wait.
    Queue(editing::Ask),
    /// Copy something from the conversation, or an answer that is not in it.
    Copy(Copying),
    /// Tell a widget that its button was pressed.
    PressWidget { widget: String, id: String },
}

/// The refusals an approval box names, at most.
const NAMED_DENIALS: usize = 3;

/// The most characters of one path the box draws.
const PATH_CELLS: usize = 72;

/// The most paths and hosts one choice names, so a choice stays a few rows tall.
const GRANT_ITEMS: usize = 3;

/// How long a box stands before `Enter` answers it. It arrives when the command
/// says, not the reader, so a key already on its way must not approve anything.
pub(crate) const SETTLE: Duration = Duration::from_millis(500);

/// What has the keyboard: the first of these that is up. One that another is in front of
/// is off the screen, so what a command waits at hides everything that grants something.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Front {
    Startup,
    Modal,
    Diff,
    Cost,
    Usage,
    Approval,
    Leaving,
    Grant,
    Permission,
    Question,
    Agents,
    Sessions,
    ForceStop,
    Aside,
    Prompt,
}

/// Since when a box has been one that a key can mark or answer: the one rule for
/// everything that comes up and takes a key.
///
/// Keys are read in the order they were typed, but not always as they are typed: none is
/// until the terminal has answered what it was asked. So when a key is read says nothing of
/// when it was typed. It was typed at a box only if it is read after the reader found
/// nothing left to read with that box on screen, and [`SETTLE`] is counted from then.
#[derive(Debug, Default)]
pub(crate) struct Standing {
    drawn: bool,
    since: Option<Instant>,
    /// Whether the surface was told that the box takes keys.
    told: bool,
}

impl Standing {
    /// A frame showed the box.
    pub(crate) fn drawn(&mut self) {
        self.drawn = true;
    }

    /// A box that the person opened with a key, so that what they type next is for it.
    pub(crate) fn opened() -> Self {
        Self {
            drawn: true,
            since: Some(Instant::now()),
            told: false,
        }
    }

    /// The reader has nothing left to read.
    pub(crate) fn caught_up(&mut self) {
        if self.drawn {
            self.since.get_or_insert_with(Instant::now);
        }
    }

    /// Whether a key read now was typed with the box on screen.
    pub(crate) fn seen(&self) -> bool {
        self.since.is_some()
    }

    /// Start the time again that the box has to stand before it is answered.
    pub(crate) fn wait_again(&mut self) {
        if let Some(since) = &mut self.since {
            *since = Instant::now();
        }
    }

    /// Whether the box has also stood long enough to have been read.
    pub(crate) fn settled(&self) -> bool {
        self.since.is_some_and(|at| at.elapsed() >= SETTLE)
    }

    /// Whether the box has come to take keys since this was last asked: true once, for the
    /// frame that shows it.
    fn comes_to_settle(&mut self) -> bool {
        self.settled() && !std::mem::replace(&mut self.told, true)
    }

    /// As if the box had been on screen for long enough to have been read.
    #[cfg(test)]
    pub(crate) fn stand(&mut self) {
        self.drawn = true;
        self.since = Some(Instant::now() - SETTLE);
    }
}

/// What a typed `!` line gives the shell to run.
fn shell_command(line: &str) -> &str {
    line.strip_prefix('!').unwrap_or(line).trim()
}

/// The command a typed `/` or `!` line runs, short enough for a remark about it.
fn named(line: &str) -> String {
    match line.starts_with('/') {
        true => plain(line.split_whitespace().next().unwrap_or_default()),
        false => crate::view::clip(&plain(line), 24),
    }
}

/// Why a line stays in the field that would run a command and has a file on it.
const NO_FILE: &str = "A command line cannot carry a file";

/// What to do about it.
const REMOVE_FILE: &str = "remove the file, or send the line as a message";

/// Why lines were not sent when what went wrong is printed right above the notice.
pub(crate) const ERROR_ABOVE: &str = "of the error above";

/// Where lines that were not sent went back to.
enum Place {
    Prompt,
    /// The input history, and the key whose next press brings the newest of them back.
    History(Option<String>),
}

/// What is said of `count` lines, commands or messages, that will not be sent: that they
/// were not, `why`, and the `place` they went back to.
fn unsent_notice(count: usize, command: bool, why: Option<&str>, place: Place) -> String {
    let what = match (command, count) {
        (true, 1) => "command was not run",
        (true, _) => "commands were not run",
        (false, 1) => "message was not sent",
        (false, _) => "messages were not sent",
    };
    let because = why.map(|why| format!(" because {why}")).unwrap_or_default();
    format!("{count} {what}{because}; {}", whereabouts(count, place))
}

/// Where `count` lines went to.
fn whereabouts(count: usize, place: Place) -> String {
    let (they_are, them) = match count {
        1 => ("it is", "it"),
        _ => ("they are", "them"),
    };
    match place {
        Place::Prompt => format!("{they_are} back in the prompt"),
        Place::History(None) => format!("{they_are} in input history"),
        Place::History(Some(key)) => format!("{key} brings {them} back from input history"),
    }
}

/// `text` on one line, with nothing in it a terminal would act on and no run of
/// spaces to push what follows onto a row of its own.
pub(crate) fn plain(text: &str) -> String {
    display_safe(text)
        .replace('`', "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// [`plain`], cut in the middle when it is longer than `most`.
fn elided(text: &str, most: usize) -> String {
    cut(plain(text), most)
}

/// `text`, cut in the middle when it is longer than `most`: both ends of a path say
/// more than either one.
fn cut(text: String, most: usize) -> String {
    let count = text.chars().count();
    if count <= most {
        return text;
    }
    let head: String = text.chars().take(most / 2).collect();
    let tail: String = text.chars().skip(count - most / 2 + 1).collect();
    format!("{head}\u{2026}{tail}")
}

/// A path or a host that a question is about, with what a reader could not see spelled out.
fn path(text: &str) -> String {
    let mut text = text.to_owned();
    permission::spell::spell(&mut text);
    elided(&text, PATH_CELLS)
}

/// An approval request waiting in the prompt slot.
pub(crate) struct Approval {
    id: ApprovalId,
    /// The words and choices, drawn as the startup question is.
    pub(crate) question: StartupQuestion,
    /// What each choice answers, in the order they are drawn.
    decisions: Vec<ApprovalDecision>,
    pub(crate) pick: usize,
    standing: Standing,
    /// How many choices the last draw showed. Until one has, only the first,
    /// which refuses: a choice nobody could read is not one to take.
    pub(crate) shown: std::cell::Cell<usize>,
    /// The whole command, with what a reader could not see spelled out.
    command: Option<String>,
    scroll: std::cell::Cell<usize>,
    viewport: std::cell::Cell<usize>,
    max_scroll: std::cell::Cell<usize>,
    /// Whether the reader has reached the end of the command. With no command
    /// there is nothing to read, and every choice is available at once.
    viewed: std::cell::Cell<bool>,
}

impl Approval {
    /// Refusing comes first, so a stray `Enter` grants nothing.
    ///
    /// The paths are the refused command's own words: they are drawn as text,
    /// never as instructions to the terminal, and only the first few refusals
    /// are named so that the choices stay on screen.
    fn new(id: ApprovalId, detail: &Escalation, command: Option<&str>) -> Self {
        let command = command.map(|command| {
            let mut command = command.replace('\t', "    ");
            command.truncate(command.trim_end_matches('\n').len());
            permission::spell::spell_lines(&mut command);
            command
        });
        let mut denied: Vec<String> = detail
            .denials
            .iter()
            .take(NAMED_DENIALS)
            .map(|denial| format!("{} {}", plain(&denial.operation), path(&denial.target)))
            .collect();
        if detail.denials.len() > NAMED_DENIALS {
            denied.push(format!("and {} more", detail.denials.len() - NAMED_DENIALS));
        }
        let mut choices = vec!["Deny".to_owned()];
        let mut decisions = vec![ApprovalDecision::Deny];
        let items = detail.grant.as_ref().map_or(0, |grant| {
            let hosts = match &grant.network {
                Some(NetworkGrant::Hosts(hosts)) => hosts.len(),
                _ => 0,
            };
            grant.write.len() + hosts
        });
        // A grant that cannot be named in a few rows is not one to take unread.
        let unreadable = items > GRANT_ITEMS;
        if unreadable {
            denied.push(format!(
                "a narrow grant of {items} paths exists but is too long to show"
            ));
        }
        if let Some(grant) = detail.grant.as_ref().filter(|_| !unreadable) {
            let mut allowed = Vec::new();
            if !grant.write.is_empty() {
                let paths: Vec<String> = grant.write.iter().map(|each| path(each)).collect();
                allowed.push(format!("write {}", paths.join(", ")));
            }
            match &grant.network {
                Some(NetworkGrant::Open) => allowed.push("network access".to_owned()),
                Some(NetworkGrant::Hosts(hosts)) => {
                    let hosts: Vec<String> = hosts.iter().map(|host| path(host)).collect();
                    allowed.push(format!("connect to {}", hosts.join(", ")));
                }
                None => {}
                _ => {}
            }
            choices.push(format!("Allow once: {}", allowed.join(" and ")));
            decisions.push(ApprovalDecision::AllowOnce);
        }
        // A run with no sandbox would get around the rule that denied the file.
        let held = if detail.guarded {
            ". A deny rule covers part of it, so it stays in the sandbox"
        } else {
            choices.push("Run once without the sandbox".to_owned());
            decisions.push(ApprovalDecision::AllowUnsandboxed);
            ""
        };
        // Nothing refused and no status is a command asked about before it has run.
        let (title, question) = if detail.denials.is_empty() && detail.exit_code.is_none() {
            (
                "This line reads a secret, which the sandbox blocks".to_owned(),
                "Run it without the sandbox?",
            )
        } else {
            (
                format!("The sandbox refused: {}{held}", denied.join(", ")),
                "Run the whole command again? What it already did will happen twice.",
            )
        };
        Self {
            id,
            question: StartupQuestion::new(title, question, choices),
            decisions,
            pick: 0,
            standing: Standing::default(),
            shown: std::cell::Cell::new(1),
            viewed: std::cell::Cell::new(command.is_none()),
            command,
            scroll: std::cell::Cell::new(0),
            viewport: std::cell::Cell::new(0),
            max_scroll: std::cell::Cell::new(0),
        }
    }

    pub(crate) fn command(&self) -> Option<&str> {
        self.command.as_deref()
    }

    pub(crate) fn scroll(&self) -> usize {
        self.scroll.get()
    }

    pub(crate) fn max_scroll(&self) -> usize {
        self.max_scroll.get()
    }

    pub(crate) fn viewport(&self) -> usize {
        self.viewport.get()
    }

    pub(crate) fn viewed(&self) -> bool {
        self.viewed.get()
    }

    /// Whether the last choice leaves the sandbox, which is the one held back
    /// until the command has been read.
    pub(crate) fn offers_unsandboxed(&self) -> bool {
        self.decisions.last() == Some(&ApprovalDecision::AllowUnsandboxed)
    }

    pub(crate) fn scroll_by(&self, delta: isize) {
        let next = (self.scroll.get() as isize)
            .saturating_add(delta)
            .clamp(0, self.max_scroll.get() as isize);
        self.scroll.set(next as usize);
    }

    /// Take the geometry and progress the last draw measured.
    pub(crate) fn record(&self, scroll: usize, viewport: usize, max_scroll: usize, viewed: bool) {
        self.scroll.set(scroll);
        self.viewport.set(viewport);
        self.max_scroll.set(max_scroll);
        if viewed {
            self.viewed.set(true);
        }
    }
}

/// One owner question waiting for an answer.
pub(crate) struct Question {
    pub(crate) id: QuestionId,
    /// The agent that asks, when it is not the session.
    pub(crate) agent: Option<AskingAgent>,
    /// The call of that agent.
    call_id: Option<CallId>,
    pub(crate) text: String,
    pub(crate) title: Option<String>,
    pub(crate) choices: Vec<String>,
    pub(crate) multiple: bool,
    pub(crate) allow_blank: bool,
    /// What stands beside its words.
    pub(crate) look: QuestionLook,
    pub(crate) answer: Input,
    pub(crate) context: Input,
    /// Whether a choice question's optional context field has the keyboard.
    pub(crate) context_focused: bool,
    pub(crate) pick: usize,
    pub(crate) selected: Vec<bool>,
    /// Whether the person just tried to submit without an answer.
    pub(crate) blank: bool,
    /// What has to be read first. It has the whole screen.
    pub(crate) reading: Option<ReadFirst>,
    /// What they read and write notes on. It has the whole screen too.
    pub(crate) review: Option<Box<Review>>,
    /// What was answered, when it is one of [`several`](Self::several).
    taken: Option<QuestionReply>,
    /// The questions that are asked together with it.
    pub(crate) several: Option<Box<steps::Several>>,
    /// Whether no call waits for the answer, so that it can be closed and stays.
    pub(crate) later: bool,
    pub(crate) preview: steps::PreviewScroll,
    /// How far the question itself is scrolled, when it does not fit.
    pub(crate) scrolled: steps::Scrolled,
    pub(crate) laid: steps::Laid,
    pub(crate) standing: Standing,
}

impl Question {
    pub(crate) fn new(
        id: QuestionId,
        text: String,
        title: Option<String>,
        choices: Vec<String>,
        multiple: bool,
        allow_blank: bool,
    ) -> Self {
        let selected = vec![false; choices.len()];
        Self {
            id,
            agent: None,
            call_id: None,
            text,
            title,
            choices,
            multiple,
            allow_blank,
            look: QuestionLook::default(),
            answer: Input::default(),
            context: Input::default(),
            context_focused: false,
            pick: 0,
            selected,
            blank: false,
            reading: None,
            review: None,
            taken: None,
            several: None,
            later: false,
            preview: steps::PreviewScroll::default(),
            scrolled: steps::Scrolled::default(),
            laid: steps::Laid::default(),
            standing: Standing::default(),
        }
    }

    /// The same question, asked by `agent` in its call `call_id`.
    fn asked_by(mut self, agent: Option<AskingAgent>, call_id: CallId) -> Self {
        self.call_id = agent.is_some().then_some(call_id);
        self.agent = agent;
        self
    }

    /// Show `look` beside its words.
    pub(crate) fn with_look(mut self, look: QuestionLook) -> Self {
        self.pick = look.first.min(self.choices.len().saturating_sub(1));
        for (at, selected) in self.selected.iter_mut().enumerate() {
            *selected = look.picked.contains(&at);
        }
        self.look = look;
        self
    }

    /// Whether an answer can let something through: Servo asks it before it goes on, where
    /// the model asks for something it wants to know.
    pub(crate) fn consents(&self) -> bool {
        self.look.only_choices || self.is_covering()
    }

    /// Whether it has the whole screen.
    pub(crate) fn is_covering(&self) -> bool {
        self.reading.is_some() || self.review.is_some()
    }

    /// Ask with `page` over the conversation. What is selected first changes nothing.
    fn on_page(mut self, page: Option<Box<QuestionPage>>) -> Self {
        if let Some(mut page) = page {
            if let Some(review) = page.review.take() {
                self.review = Some(Box::new(Review::new(page.path, *review)));
                return self;
            }
            self.reading = Some(ReadFirst::of(*page, self.choices.clone()));
        }
        self
    }

    pub(crate) fn is_choice(&self) -> bool {
        !self.choices.is_empty()
    }

    /// Move to the next choice, or the next line of a written answer, stopping at
    /// the ends. `None` when there is nothing here for the wheel to move.
    fn wheel(&mut self, down: bool) -> Option<bool> {
        if let Some(reading) = &self.reading {
            return Some(reading.scroll_by(down, WHEEL));
        }
        if let Some(review) = &self.review {
            return Some(review.scroll_by(down, WHEEL));
        }
        if self.in_summary() {
            return None;
        }
        if self.is_choice() {
            let last = self.choices.len() - 1;
            let next = match down {
                true => (self.pick + 1).min(last),
                false => self.pick.saturating_sub(1),
            };
            let moved = next != self.pick;
            self.pick = next;
            return (last > 0).then_some(moved);
        }
        if !self.answer.text().contains('\n') {
            return None;
        }
        Some(match down {
            true => self.answer.down_line(),
            false => self.answer.up_line(),
        })
    }
}

/// A live question that is waiting for the one on screen to close.
pub(crate) struct WaitingQuestion {
    pub(crate) id: QuestionId,
    /// The call that asks, as the log names it.
    call_id: CallId,
    pub(crate) agent: Option<AskingAgent>,
    text: String,
    title: Option<String>,
    choices: Vec<String>,
    multiple: bool,
    allow_blank: bool,
    look: QuestionLook,
    page: Option<Box<QuestionPage>>,
    steps: Vec<QuestionStep>,
    later: bool,
}

impl From<WaitingQuestion> for Question {
    fn from(asked: WaitingQuestion) -> Self {
        let mut question = Self::new(
            asked.id,
            asked.text,
            asked.title,
            asked.choices,
            asked.multiple,
            asked.allow_blank,
        )
        .with_look(asked.look)
        .on_page(asked.page)
        .asked_by(asked.agent, asked.call_id);
        question.later = asked.later;
        question.in_steps(asked.steps)
    }
}

/// What an agent asks.
pub(crate) enum AgentAsk {
    Permission(Box<permission::Ask>),
    Question(Box<WaitingQuestion>),
}

impl AgentAsk {
    pub(crate) fn agent(&self) -> Option<&AskingAgent> {
        match self {
            Self::Permission(ask) => ask.agent.as_ref(),
            Self::Question(asked) => asked.agent.as_ref(),
        }
    }
}

/// How long a second press of the key that leaves is taken for one: as long as the line that
/// asks for it stands.
const AGAIN: Duration = Duration::from_secs(3);

/// Which way a notch of the wheel turns, `true` for down, or `None` for any other
/// mouse report.
pub(crate) fn notch(event: &MouseEvent) -> Option<bool> {
    match event.kind {
        MouseEventKind::ScrollUp => Some(false),
        MouseEventKind::ScrollDown => Some(true),
        _ => None,
    }
}

/// A surface's state for one session.
pub(crate) struct App {
    conversation: Conversation,
    pub(crate) input: Input,
    /// What vim editing carries from field to field, when it is on.
    pub(crate) hands: Option<Hands>,
    /// The slash command that the answer to a question has run, once that is given.
    pub(crate) after_answer: Option<String>,
    pub(crate) history: History,
    /// The workspace of the session being shown, as the title row shows it.
    ///
    /// It is the session's own directory rather than the one `servo` was typed
    /// in: a resumed session runs where it was started, and a title naming the
    /// directory it was resumed from would name someone else's project.
    pub(crate) cwd: String,
    /// The branch the working tree at [`App::cwd`] is on, when it is a checkout.
    pub(crate) branch: Option<String>,
    /// [`App::cwd`] as a path rather than as the title shows it, so the branch
    /// can be read from it again.
    checkout: Option<PathBuf>,
    /// The tones every mark is drawn from.
    pub(crate) palette: Palette,
    /// How the surface looks, as config sets it.
    pub(crate) look: crate::look::Look,
    /// What the session says of itself, for the title line and the status line.
    pub(crate) about: crate::readout::About,
    /// How full its context is.
    pub(crate) context: Option<servo_agent_plugin_sdk::protocol::ContextUse>,
    /// What was spent and what changed, for the title row.
    pub(crate) figures: crate::figures::Figures,
    /// What the programs of the two lines printed.
    pub(crate) printed: crate::readout::script::Printed,
    /// The cells that a line had on the last draw.
    pub(crate) line_width: u16,
    /// The rows of the terminal on the last draw.
    pub(crate) screen_height: u16,
    /// Whether the view was moved past the end of the transcript, which it still follows.
    pub(crate) past_end: bool,
    /// The step of the work that stays on screen for a moment.
    pub(crate) steps: crate::steps::Steps,
    /// What the attention line says that goes away by itself.
    pub(crate) passing: crate::passing::Passing,
    /// What lights up, and since when.
    pub(crate) flash: Option<(crate::flash::Lit, Instant)>,
    /// The cell the mouse is on, once it moved.
    pub(crate) pointer: Option<(u16, u16)>,
    /// What it is over that takes a click.
    pub(crate) hover: Option<hovering::Hover>,
    /// Where the button of the mouse went down.
    pub(crate) pressed: Option<crate::selecting::Pressed>,
    pub(crate) selection: Option<crate::selecting::Selection>,
    /// When the key that leaves was pressed, which a second press confirms.
    leaves_since: Option<Instant>,
    /// Where the person was when they last went to another window.
    pub(crate) since: Option<crate::since::Since>,
    /// The lights around the prompt.
    pub(crate) lights: crate::lights::Lights,
    /// How fast the keys come in that write.
    pace: crate::pace::Pace,
    /// The number of the last row there is, on the last draw.
    pub(crate) furthest: usize,
    /// What an empty prompt asks.
    pub(crate) nudges: crate::tips::Nudges,
    pub(crate) tips: crate::tips::Tips,
    /// Whether an empty conversation has the mark behind it. A surface on a terminal
    /// turns it on.
    pub(crate) logo: bool,
    /// How many sessions that no terminal shows wait for the person.
    pub(crate) sessions_waiting: usize,
    /// For which sessions this one waits, and which wait for it.
    pub(crate) waits: servo_agent_plugin_sdk::SessionWaits,
    /// The live status a plugin reports, ready to show above the prompt.
    ///
    /// Sampled from the installed statuses on every draw rather than held by the
    /// loop: a status can begin and end inside a command the loop is awaiting.
    pub(crate) plugin_status: Option<String>,
    /// The recording that fills the field, until its last word is settled.
    pub(crate) dictation: Option<Dictating>,
    /// The key that asked for a recording last, which is the one that is held for it.
    pub(crate) dictation_pressed: Option<KeyCode>,
    /// What the last recording came to, while the status row says it.
    pub(crate) dictation_note: Option<(&'static str, Instant)>,
    /// What the surface itself is waiting on, such as a command or a session
    /// being opened. Apart from [`Status`], which is the session's and decides
    /// what a key does.
    pub(crate) activity: Option<String>,
    /// Whether a command, or the skills of a line, are at work beside the loop.
    pub(crate) running: bool,
    /// Whether that is a command that `Esc` cancels, and has not been asked to stop yet.
    pub(crate) cancellable: bool,
    /// The line that is sent once the session is where it belongs, which `Esc` takes back.
    pub(crate) placing: Option<String>,
    /// Whether the line read last was let go from the ones that waited, so that the person
    /// may be writing another when what it asks for comes up.
    pub(crate) released: bool,
    /// What to print once the terminal is the person's again.
    pub(crate) last_words: Option<String>,
    /// The first row of the transcript the view shows, once it is scrolled up.
    pub(crate) scroll: usize,
    /// The bottom row the last draw reported, used to leave follow mode from a
    /// stale anchor that folded past the live end.
    pub(crate) bottom: usize,
    /// The transcript area's height on the last draw, so a viewport change can
    /// rebase a follow anchor that belonged to the old height.
    pub(crate) window: usize,
    /// Whether the transcript follows the newest line.
    ///
    /// A reader who paged up keeps the rows they are reading while a turn streams
    /// past them; only a view at the bottom follows what arrives.
    pub(crate) follow: bool,
    /// How far the view is from what is not loaded of the session.
    pub(crate) reading: Reading,
    /// What the view goes to on its own, and marks.
    aim: Option<aim::Aim>,
    /// The list of earlier prompts, while one is looked for.
    recall: Option<recall::Recall>,
    /// How many rows of transcript the last draw showed.
    ///
    /// A page key moves by a page, and the draw is the only thing that knows how
    /// tall one is. Zero until the first frame lands.
    pub(crate) viewport: usize,
    /// Whether the manager has said where the session belongs, which it is asked
    /// before the first prompt the session is sent and not again.
    ///
    /// It is the app's because a switch replaces the app: the session shown next
    /// is asked about its own first prompt.
    pub(crate) placed: bool,
    /// What `Enter` does with a line sent while a turn runs.
    pub(crate) submit_while_running: SubmitWhileRunning,
    /// What the person is told while they are in another window, and how.
    pub(crate) notifications: Notifications,
    /// The lines sent that could not go yet.
    pub(crate) waiting: Held,
    /// The Ctrl and Alt keys the terminal says are down right now, which only a
    /// terminal that reports a modifier key on its own ever fills in.
    pub(crate) held: Vec<ModifierKeyCode>,
    /// The keys the surface answers, which a person's `keybinds.json` laid over the
    /// defaults. The surface that owns this app hands it the one it loaded.
    pub(crate) keymap: Arc<Keymap>,
    /// How much of each command the transcript shows before it is expanded.
    pub(crate) commands: CommandLevel,
    /// What the owner's widgets show.
    pub(crate) widgets: Vec<ShownWidget>,
    /// The commands a line can name, as the completion list offers them.
    pub(crate) candidates: Vec<Candidate>,
    /// What the command on the line offers for its arguments.
    pub(crate) offered: Offered,
    /// The files a mention can name, as the completion list offers them.
    pub(crate) files: Files,
    /// The issues and pull requests a `#` can name.
    pub(crate) numbers: Numbers,
    /// The other sessions that an `&` can name.
    pub(crate) others: OtherSessions,
    /// Where the words of the line just handed to the frontend name files and skills, to
    /// follow them to the session: set by [`App::submit`] and taken by [`App::wire`] in the
    /// same pass.
    expand: Vec<Range<usize>>,
    /// What stays on screen about this start of the surface, whichever session is shown.
    pub(crate) notice: Option<String>,
    /// What happened since the last start, until a line is sent.
    pub(crate) news: Vec<BrowserCell>,
    /// The draft a walk through the history was begun from, with what was pasted
    /// into it, for the walk back to it.
    unsent: Option<Draft>,
    /// The line read last, as it was typed: what goes back when it cannot be sent.
    sending: Option<Line>,
    /// Whether the turn that the line read last asks for goes ahead of what is queued, as
    /// the message did that it was typed over.
    pub(crate) front: bool,
    /// The message that waits and is open in the prompt, while one is.
    editing: Option<Editing>,
    /// What is being read for the prompt.
    reads: Reads,
    /// Whether the person has sent a line with this on screen. One that was sent while the
    /// session was opening goes to it all the same, and says nothing of what they have read.
    seen: bool,
    /// The directory the session runs in. Empty until the session says.
    pub(crate) workspace: PathBuf,
    /// The row the completion list is on, the first row it shows, and the edit of
    /// the line the two were made on and where in it the list is for.
    ///
    /// The rows themselves are read from the line every time the list is asked
    /// for, so what the field says and what the list offers cannot disagree. Where
    /// the pick is does belong to the field, because keys moved it; an edit is a
    /// different line, and a different line opens at its own top. So does another
    /// mention in the same line, which the cursor can move to without an edit.
    walk: Option<(u64, usize, usize, usize)>,
    /// The edit of the line that escape closed the list on, and where in the line
    /// it was, while that line is still the one in the field.
    ///
    /// Closing the list is how a reader keeps the rows for the transcript while
    /// the command they want is spelled out, and it is closed for that spelling
    /// only: the next edit is another line, and the list opens on it again. Being
    /// an edit rather than a flag is what makes that true of a paste, a history
    /// walk and a deletion alike, without any of them knowing about the list. It is
    /// closed for the one mention it was closed on, so the next one still offers.
    closed: Option<(u64, usize)>,
    /// What a command waits for the person at. Nothing else is drawn that takes a key
    /// while it is up, so an `Enter` meant for a list never grants anything.
    modal: Option<Modal>,
    /// Whether the person has left, so that nobody answers a command any more.
    unattended: bool,
    /// The answer floated over the transcript, while one is open.
    pub(crate) aside: Option<crate::aside::Aside>,
    /// The last side question once it is closed, which `/btw` opens again. Its answer can
    /// still be out.
    put_away: Option<crate::aside::Aside>,
    /// Whether what came of `put_away` has not been looked at.
    aside_news: bool,
    /// What was done with an answer, until the next key.
    pub(crate) aside_note: Option<String>,
    /// The line of the command that runs, or ran last, which an answer that it floats keeps.
    pub(crate) asking: Option<String>,
    /// The question blocking the session from opening, while the surface waits.
    pub(crate) startup: Option<StartupQuestion>,
    /// Which startup choice is marked. None is until an arrow marks one: the question
    /// can come up under a line being typed, and an `Enter` meant for that line must
    /// find nothing to take.
    pub(crate) startup_pick: Option<usize>,
    /// Who waits for the answer to that question, when it came up over a session. At a
    /// start the loop there waits for it.
    startup_reply: Option<oneshot::Sender<bool>>,
    /// Since when a key can mark or take a startup choice.
    pub(crate) startup_standing: Standing,
    /// Whether the surface is done.
    pub(crate) quit: bool,
    /// What becomes of the session when the person leaves. The loop leaves at any but the
    /// first, once what they sent has reached the session.
    pub(crate) parting: Parting,
    /// How many surfaces show the session, if it has a process of its own and can go on
    /// without them.
    pub(crate) surfaces: Option<usize>,
    /// Whether the person asked to leave, which the loop answers: only the session
    /// knows what leaving would end.
    pub(crate) leave: bool,
    /// The question whether to end what is still going, while it waits.
    pub(crate) leaving: Option<Leaving>,
    /// The `/agents` screen, while it is over the surface.
    pub(crate) agents: Option<crate::agents::Screen>,
    /// The `/cost` screen, while it is over the surface.
    pub(crate) cost: Option<crate::cost::Screen>,
    /// The `/usage` screen, while it is over the surface.
    pub(crate) used: Option<crate::usage::Screen>,
    /// The `/diff` screen, while it is over the surface.
    pub(crate) diff: Option<crate::diff::Screen>,
    /// The comments on changed files that were not sent. The screen has them while it is up.
    pub(crate) comments: crate::diff::Comments,
    /// Whether `/diff` fills changed lines with a color.
    pub(crate) diff_tint: bool,
    /// The `/sessions` screen, while it is over the surface.
    pub(crate) sessions: Option<crate::sessions::Screen>,
    /// Whether the keys of the page in front are listed over it.
    pub(crate) keys_shown: bool,
    /// Whether what is typed has no list to choose from.
    pub(crate) unlisted: bool,
    /// The transcript as the view last drew it.
    pub(crate) rendered: std::cell::RefCell<crate::view::Rendered>,
    /// How the Markdown of the prompt looks, for the text it was last read in.
    pub(crate) written: std::cell::RefCell<crate::written::Written>,
    pub(crate) proof: crate::proof::Proof,
    /// The list for a misspelled word, while it is up.
    pub(crate) spelling: Option<proofing::Spelling>,
    /// How many ticks the surface has seen, for prompt adornments; unlike the
    /// transcript's spinners, these advance while the session is idle.
    pub(crate) adornment_ticks: u64,
    /// Whether the last frame showed a spinner, which has a new frame every tick.
    pub(crate) turning_marks: bool,
    /// Whether the pop-up asking to force-stop them is open.
    /// It is modal: it takes every key, so Ctrl+C closes it and interrupts nothing.
    pub(crate) force_stop: bool,
    /// Since when `Enter` can confirm it. A terminal too small to show it never starts
    /// this.
    force_stop_standing: Standing,
    /// Where the box that took the field's place started on the last draw.
    answer_top: Option<u16>,
    /// Whether what the session asks stays behind the message that is being written, as it
    /// does in the preview of a session.
    pub(crate) held_back: bool,
    /// The cursor is in the transcript, and the keyboard with it.
    pub(crate) browse: Option<Browse>,
    /// What the next draw brings into the window.
    pub(crate) reveal: Option<(Spot, Reveal)>,
    /// What the rows of the last draw hold, for a click.
    pub(crate) hits: crate::view::Hits,
    /// Where the last draw put what else takes a click.
    pub(crate) clicks: Clicks<Press>,
}

impl std::ops::Deref for App {
    type Target = Conversation;

    fn deref(&self) -> &Self::Target {
        &self.conversation
    }
}

impl std::ops::DerefMut for App {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.conversation
    }
}

impl App {
    /// A surface for a session on `model`, with whatever the session already said.
    pub(crate) fn new(model: String, history: History) -> Self {
        Self {
            conversation: Conversation::new(model),
            input: Input::default(),
            hands: None,
            after_answer: None,
            history,
            cwd: cwd(),
            branch: branch(),
            checkout: std::env::current_dir().ok(),
            palette: Palette::default(),
            look: Default::default(),
            about: Default::default(),
            context: None,
            figures: Default::default(),
            printed: Default::default(),
            line_width: 0,
            screen_height: 0,
            past_end: false,
            steps: Default::default(),
            passing: Default::default(),
            flash: None,
            pointer: None,
            hover: None,
            pressed: None,
            selection: None,
            leaves_since: None,
            since: None,
            lights: Default::default(),
            pace: Default::default(),
            furthest: 0,
            nudges: crate::tips::Nudges::now(),
            tips: Default::default(),
            logo: false,
            sessions_waiting: 0,
            waits: servo_agent_plugin_sdk::SessionWaits::default(),
            plugin_status: None,
            dictation: None,
            dictation_note: None,
            dictation_pressed: None,
            activity: None,
            running: false,
            cancellable: false,
            placing: None,
            released: false,
            last_words: None,
            scroll: 0,
            bottom: 0,
            window: 0,
            follow: true,
            viewport: 0,
            placed: false,
            submit_while_running: SubmitWhileRunning::default(),
            notifications: Notifications::default(),
            waiting: Held::default(),
            held: Vec::new(),
            keymap: Arc::new(Keymap::default()),
            commands: CommandLevel::default(),
            widgets: Vec::new(),
            candidates: Vec::new(),
            offered: Offered::default(),
            files: Files::default(),
            numbers: Numbers::default(),
            others: OtherSessions::default(),
            expand: Vec::new(),
            notice: None,
            news: Vec::new(),
            unsent: None,
            sending: None,
            reads: Reads::default(),
            front: false,
            editing: None,
            seen: false,
            workspace: PathBuf::new(),
            walk: None,
            closed: None,
            modal: None,
            unattended: false,
            aside: None,
            put_away: None,
            aside_news: false,
            aside_note: None,
            asking: None,
            startup: None,
            startup_pick: None,
            startup_reply: None,
            startup_standing: Standing::default(),
            quit: false,
            parting: Parting::default(),
            surfaces: None,
            leave: false,
            leaving: None,
            agents: None,
            cost: None,
            used: None,
            diff: None,
            comments: crate::diff::Comments::default(),
            diff_tint: true,
            sessions: None,
            keys_shown: false,
            unlisted: false,
            rendered: std::cell::RefCell::new(crate::view::Rendered::default()),
            written: std::cell::RefCell::default(),
            proof: crate::proof::Proof::default(),
            spelling: None,
            reading: Reading::default(),
            aim: None,
            recall: None,
            adornment_ticks: 0,
            turning_marks: false,
            force_stop: false,
            force_stop_standing: Standing::default(),
            answer_top: None,
            held_back: false,
            browse: None,
            reveal: None,
            hits: Default::default(),
            clicks: Clicks::default(),
        }
    }

    /// Record how many background jobs the session has running, closing the
    /// force-stop pop-up when there is nothing left to stop. Says whether
    /// anything drawn changed.
    pub(crate) fn set_background_jobs(&mut self, count: usize) -> bool {
        let mut changed = self.background_jobs != count;
        self.background_jobs = count;
        if count == 0 {
            changed |= std::mem::take(&mut self.force_stop);
        }
        changed
    }

    /// Record how many agents below the session are queued or working. Says
    /// whether the count changed.
    pub(crate) fn set_live_agents(&mut self, count: usize) -> bool {
        std::mem::replace(&mut self.live_agents, count) != count
    }

    /// Float a box for an answer that has not landed, in place of the last one, open or not.
    pub(crate) fn float(&mut self, title: &str) {
        self.aside = Some(crate::aside::Aside::pending(title, self.asking.clone()));
        self.put_away = None;
        self.aside_news = false;
    }

    /// Open the last side question again. Says whether there was one.
    pub(crate) fn reopen(&mut self) -> bool {
        if let Some(kept) = self.put_away.take() {
            self.aside = Some(kept);
            self.aside_news = false;
        }
        self.aside.is_some()
    }

    /// Whether what was sent after the answer that is up waits for it.
    pub(crate) fn aside_holds(&self) -> bool {
        self.aside.as_ref().is_some_and(|open| open.holds)
    }

    /// Close the answer that is up. A side question is kept, and one that is still out
    /// goes on.
    fn put_aside_away(&mut self) {
        let Some(mut open) = self.aside.take().filter(crate::aside::Aside::reopens) else {
            return;
        };
        if std::mem::take(&mut open.holds) && open.state == crate::aside::State::Pending {
            // The question is asked, so what was sent behind it need not wait for the answer.
            self.ended(Work::Command, Ending::Done);
        }
        self.put_away = Some(open);
    }

    /// What the status row says of an answer: what was just done with it, or what became of
    /// the one that is put away.
    pub(crate) fn aside_word(&self) -> Option<(String, Role)> {
        use crate::aside::State;
        if let Some(note) = &self.aside_note {
            return Some((note.clone(), Role::Dim));
        }
        let kept = self.put_away.as_ref()?;
        match (&kept.state, self.aside_news) {
            (State::Pending, _) => Some(("/btw is still thinking".to_owned(), Role::Dim)),
            (State::Answered(_), true) => Some(("/btw has your answer".to_owned(), Role::Steer)),
            (State::Failed { .. }, true) => Some(("/btw could not answer".to_owned(), Role::Warn)),
            _ => None,
        }
    }

    /// Show what the reply the box was waiting on came to.
    ///
    /// One that was closed keeps it for when it is opened again. With neither there is nothing to
    /// show it in: the loop drops the reply then, so only one that raced that gets here.
    pub(crate) fn landed(&mut self, reply: servo_agent_plugin_sdk::Result<String>) {
        if let Some(kept) = &mut self.put_away {
            kept.answer(reply);
            self.aside_news = true;
            return;
        }
        // The command that floated the box has done its work once it is answered. What waited
        // behind one that was closed in between has gone, and this is not how that ended.
        if self.aside.as_ref().is_none_or(|open| open.holds) {
            let ending = match reply {
                Ok(_) => Ending::Done,
                Err(_) => Ending::Failed,
            };
            self.ended(Work::Command, ending);
        }
        if let Some(open) = &mut self.aside {
            open.answer(reply);
        }
    }

    /// Whether there is a box to show an answer in, open or put away, which is what the
    /// loop keeps the reply it is waiting on for.
    pub(crate) fn wants_answer(&self) -> bool {
        self.aside.is_some() || self.put_away.is_some()
    }

    /// Take over what is the person's rather than the session's from the app this one goes
    /// up in place of.
    pub(crate) fn take_over(&mut self, from: &mut Self) {
        // Before the history goes, which keeps its words.
        let lost = from.keep_edit();
        // Including any key they moved in this surface.
        self.keymap = Arc::clone(&from.keymap);
        self.history = std::mem::replace(&mut from.history, History::at(None));
        self.input = std::mem::take(&mut from.input);
        // The recording ends with the session it was made in.
        self.input.accept_dictation();
        // Whether vim editing is on is the session's to say, and what it holds the person's.
        let hands = self
            .hands
            .take()
            .map(|own| from.hands.take().unwrap_or(own));
        self.edit_with(hands);
        self.unsent = from.unsent.take();
        self.sending = from.sending.take();
        self.reads = std::mem::take(&mut from.reads);
        self.notice = from.notice.take();
        self.news = std::mem::take(&mut from.news);
        self.passing = std::mem::take(&mut from.passing);
        self.lights = from.lights;
        self.closed = from.closed;
        self.keep_lines(from);
        self.carry_tips(from);
        self.logo = from.logo;
        self.sessions_waiting = from.sessions_waiting;
        // Whoever is asked whether to leave is asked still.
        self.leave = from.leave;
        self.leaving = from.leaving.take();
        self.parting = from.parting;
        self.waiting = std::mem::take(&mut from.waiting);
        self.held = std::mem::take(&mut from.held);
        self.adornment_ticks = from.adornment_ticks;
        if !from.seen {
            self.conversation
                .take_startup_warnings(&mut from.conversation);
        }
        if lost {
            let why = Some("another session is open");
            self.feedback(unsent_notice(1, false, why, Place::History(None)));
        }
    }

    /// Put `question` in the prompt slot until it is answered.
    pub(crate) fn asking(&mut self, mut question: StartupQuestion) {
        Conversation::safe(&mut question.detail);
        Conversation::safe(&mut question.question);
        for choice in &mut question.choices {
            Conversation::safe(choice);
        }
        self.startup = Some(question);
        self.startup_pick = None;
        self.startup_standing = Standing::default();
    }

    /// Put `question` in the prompt slot over the session on screen, and give `reply` what
    /// is answered. With nobody there to answer, `reply` is dropped.
    pub(crate) fn asking_here(&mut self, question: StartupQuestion, reply: oneshot::Sender<bool>) {
        if !self.unattended {
            self.asking(question);
            self.startup_reply = Some(reply);
        }
    }

    /// Take that question down with no answer.
    pub(crate) fn drop_question(&mut self) {
        if self.startup_reply.take().is_some() {
            self.startup = None;
            self.startup_pick = None;
        }
    }

    /// Answer the question that came up over a session.
    fn answer_here(&mut self, key: &KeyEvent) {
        if let Some(answer) = self.startup_key(key)
            && let Some(reply) = self.startup_reply.take()
        {
            self.startup = None;
            self.startup_pick = None;
            // Whoever asked may have gone.
            let _ = reply.send(answer);
        }
    }

    /// Mark the startup choice below, or the one above, wrapping at either end: with none
    /// marked, the first going down and the last going up.
    fn mark_startup(&mut self, down: bool) {
        let choices = self.startup.as_ref().map(|question| &question.choices);
        let Some(count) = choices.map(Vec::len).filter(|&count| count > 0) else {
            return;
        };
        self.startup_pick = Some(match (self.startup_pick, down) {
            (Some(pick), _) => wrapped(pick, count, down),
            (None, true) => 0,
            (None, false) => count - 1,
        });
    }

    /// What the terminal said while the startup question is up, and the answer it gave:
    /// `true` takes the first choice and `false` declines. An answer takes it down.
    ///
    /// Only a key marks a choice. The wheel does not, as it does not over an approval:
    /// a scroll nobody meant must not change what `Enter` grants.
    ///
    /// What is typed is the next prompt's, since the question can come up in the middle
    /// of one: it goes on into the draft, which is there again after the answer.
    pub(crate) fn answer_startup(&mut self, event: &crossterm::event::Event) -> Option<bool> {
        let answer = match event {
            crossterm::event::Event::Key(key) => self.startup_key(key),
            crossterm::event::Event::Paste(text) => {
                self.paste_into_prompt(text);
                None
            }
            crossterm::event::Event::Mouse(mouse) => self.startup_mouse(mouse),
            _ => None,
        }?;
        self.startup = None;
        self.startup_pick = None;
        Some(answer)
    }

    fn startup_key(&mut self, key: &KeyEvent) -> Option<bool> {
        self.track_modifiers(key);
        if key.kind == KeyEventKind::Release {
            return None;
        }
        let Some(action) = self.keymap.startup(key) else {
            self.write_beneath(key);
            return None;
        };
        match action {
            // Declining grants nothing, so it need not wait to be meant.
            KeyAction::PickerCancel => return Some(false),
            // Until it has stood long enough to be read, an arrow and an `Enter` are the
            // ones meant for what was on screen before it.
            _ if !self.startup_standing.settled() => {}
            KeyAction::ApprovalChoose => return self.startup_pick.map(|pick| pick == 0),
            KeyAction::ApprovalNext => self.mark_startup(true),
            KeyAction::ApprovalPrevious => self.mark_startup(false),
            _ => {}
        }
        None
    }

    /// Edit the line under a box, and only that: a key that would send the line, or act on
    /// what the box covers, does nothing.
    fn write_beneath(&mut self, key: &KeyEvent) {
        let keymap = Arc::clone(&self.keymap);
        let Some(key) = self.vim_key(&keymap, key, Field::Beneath) else {
            return;
        };
        match keymap.focus(&key) {
            None => self.type_key(&key),
            Some(edit) if edit == KeyAction::Newline || LINE_EDITS.contains(&edit) => {
                self.perform(edit);
            }
            Some(_) => {}
        }
    }

    /// Point the title row at the workspace the session actually runs in.
    ///
    /// A frontend reads this from the session once it is open, so the title is
    /// the session's directory even when that is not the one `servo` was run
    /// from — which is every resume of another project's session.
    pub(crate) fn opened(&mut self, cwd: &str) {
        let path = Path::new(cwd);
        self.cwd = shorten_on(path, self.machine.as_deref());
        match &self.machine {
            // Its branch is asked for there, and nothing here opens what is in it.
            Some(_) => {
                self.branch = None;
                self.checkout = None;
            }
            None => {
                self.branch = branch_at(path);
                self.checkout = Some(path.to_path_buf());
            }
        }
        // Another workspace has other files: what the last one had is not offered in it.
        if self.workspace != path {
            self.workspace = path.to_path_buf();
            self.files = Files::default();
            self.numbers = Numbers::default();
            self.others = OtherSessions::default();
        }
    }

    /// Take the directory the surface was started in for the workspace, for a
    /// session that has not committed anything to say where it runs: it runs
    /// where the surface was started, which is also what the title row shows.
    pub(crate) fn rooted(&mut self) {
        if self.workspace.as_os_str().is_empty() && self.machine.is_none() {
            self.workspace = std::env::current_dir().unwrap_or_default();
        }
    }

    /// What the mention that is being typed has of its path, for the surface to ask the
    /// session what finishes it. A command, a shell line, and what was pasted have none.
    pub(crate) fn naming(&self) -> Option<String> {
        if self.look.max_completions == 0 {
            return None;
        }
        let text = self.input.text();
        if text.starts_with(['/', '!']) {
            return None;
        }
        let mention = crate::menu::mention_at(text, self.input.cursor())?;
        let typed = self.input.typed_at(mention.range.start);
        typed.then_some(mention.query)
    }

    /// What to ask the session to finish: the name that is being typed, or nothing at all
    /// when there is a name on the line and it is not known yet which are agents.
    pub(crate) fn wants_names(&self) -> Option<String> {
        self.naming().or_else(|| {
            let unsure =
                !self.files.has_every_agent() && !self.input.text().starts_with(['/', '!']);
            let names = || !crate::mention::ranges(&self.input.draft()).is_empty();
            (unsure && names()).then(String::new)
        })
    }

    /// What to ask the session of its project's issues: the digits that are being typed after
    /// a `#`, a number that the line names and nobody was asked about yet, or nothing at all
    /// when the line that was sent last names one and it is not known whether there are any.
    pub(crate) fn wants_numbers(&self) -> Option<String> {
        if self.look.max_completions == 0 || self.input.text().starts_with(['/', '!']) {
            return None;
        }
        let named = crate::menu::number_at(self.input.text(), self.input.cursor());
        let typed = named.filter(|named| self.input.typed_at(named.range.start));
        typed.map(|named| named.query).or_else(|| {
            let draft = self.input.draft();
            let mut named = mention::numbers(&draft).into_iter();
            let unknown = named.find_map(|at| {
                let number = draft.text[at].trim_start_matches('#');
                (!self.numbers.asked_about(number)).then(|| number.to_owned())
            });
            if unknown.is_some() && self.numbers.may_be_named() {
                return unknown;
            }
            // A line can be sent before there was an answer.
            let sent = self.queue.next_line();
            let names = || sent.is_some_and(|line| !mention::numbers(&line.draft).is_empty());
            (self.numbers.unasked() && names()).then(String::new)
        })
    }

    /// What to ask the session of the others: what is being typed after an `&`.
    pub(crate) fn wants_sessions(&mut self) -> Option<String> {
        let naming = crate::menu::session_at(self.input.text(), self.input.cursor());
        let naming = naming.filter(|naming| {
            self.look.max_completions > 0 && self.input.typed_at(naming.range.start)
        });
        self.others.question(naming.as_ref())
    }

    /// Where `draft` names what the session is to read. Where it has no issues, a `#` is only
    /// a character.
    pub(crate) fn names(&self, draft: &Draft) -> Vec<Range<usize>> {
        let mut names = mention::names(draft, &self.candidates);
        if !self.numbers.may_be_named() {
            let words = draft.words();
            names.retain(|name| !words[name.clone()].starts_with('#'));
        }
        names
    }

    /// What the session is looking up for the turn that is about to begin, as the activity
    /// line says it, when that is for a line from here.
    pub(crate) fn resolving(&self) -> Option<String> {
        if self.turn.is_some() || !self.status.busy() || !self.numbers.are_named() {
            return None;
        }
        let draft = &self.queue.next_line()?.draft;
        let mut named: Vec<&str> = Vec::new();
        for number in mention::numbers(draft) {
            let number = &draft.text[number];
            if !named.contains(&number) {
                named.push(number);
            }
        }
        (!named.is_empty()).then(|| format!("Resolving {}", named.join(", ")))
    }

    /// The folder the session works in.
    pub(crate) fn folder(&self) -> Option<PathBuf> {
        self.checkout.clone()
    }

    /// Read the title row's branch again, from `dir` when the session can name
    /// the directory it works in and from the one the title was opened on when
    /// it cannot.
    ///
    /// A slash command or a turn can move the branch under the title: `/branch`
    /// switches it, and so does a `git switch` the agent ran.
    pub(crate) fn read_branch(&mut self, dir: Option<&Path>) {
        self.branch = dir.or(self.checkout.as_deref()).and_then(branch_at);
    }

    /// Move the clocks and the marks that turn inside the transcript, and say
    /// whether anything the screen draws changed.
    ///
    /// Every clock in a block is counted here rather than when a frame is built, so
    /// a draw stays a function of numbers the surface already has. The clocks move
    /// on every tick. A spinner does too, but its dots are put in a frame that is built
    /// already, so no block is built again for one.
    ///
    /// An idle surface with nothing moving changes nothing, so the loop can skip
    /// its frame: the ticks still run, and the first tick that has something to
    /// turn draws again.
    pub(crate) fn spin(&mut self) -> bool {
        let mut changed = self.startup.is_some() && self.startup_standing.comes_to_settle();
        // The box turns on its own count: the one below only moves while a turn is
        // running, and an answer is pending just as often with the session idle.
        if let Some(open) = &mut self.aside {
            changed |= open.tick();
        }
        changed |= self.clock();
        changed |= self.expire_dictation_note();
        changed |= self.turning_marks;
        changed |= self.rendered.get_mut().fades();
        changed |= self.paces();
        changed |= self.news_passes();
        changed |= self.lights_go();
        changed |= self.flash_goes();
        changed |= self.hovers();
        changed |= self.scrolls_selecting();
        changed |= self.proof.came();
        self.adornment_ticks = self.adornment_ticks.wrapping_add(1);
        let runs = self.background_jobs + self.live_agents > 0 || self.workflow.is_some();
        if runs && self.adornment_ticks.is_multiple_of(PULSE) {
            changed = true;
        }
        // The list has a spinner of its own while GitHub is asked.
        if self.numbers.are_named() && self.adornment_ticks.is_multiple_of(PULSE) {
            changed |= self.numbers_fetch();
        }
        if self.adornment_ticks.is_multiple_of(PULSE) {
            changed |= self.spin_page();
        }
        changed |= self.spins_widgets();
        changed |= self.moves_logo() && self.adornment_ticks.is_multiple_of(crate::logo::EVERY);
        if let Some(screen) = &mut self.agents {
            changed |= screen.spin(crate::agents::now_ms());
        }
        if let Some(screen) = &mut self.diff {
            changed |= screen.spin(crate::agents::now_ms());
        }
        if let Some(screen) = &mut self.sessions {
            changed |= screen.spin(crate::agents::now_ms());
        }
        if !self.status.busy() {
            // A plugin's live status, or the surface's own wait, spins on an idle
            // surface too, and so does the wait for permission a job asks for.
            if self.plugin_status.is_some()
                || self.activity.is_some()
                || !self.permissions.is_empty()
                || !self.grants.is_empty()
            {
                changed = true;
            }
            return changed;
        }
        changed = true;

        let now = Instant::now();
        // The thought the model is having, counted while it has it. This is the
        // number the row reads once the thinking stops, so the tick is the
        // measurement and the settle only takes the last one of them.
        if let Some(since) = self.thinking {
            self.tick_thought(now.duration_since(since));
            // The line that its row shows can have stood long enough, with nothing new.
            if self.look.motion
                && let Some(at) = self.reply
            {
                self.touch(at);
            }
        }
        self.tick_calls(now);
        changed
    }

    /// Draw in `theme` from now on.
    ///
    /// Every block's lines were built with the old palette's styles, so all of
    /// them are built again, and the frozen rows a reader scrolled back to are
    /// dropped with them, since they are lines in the old styles too.
    pub(crate) fn set_theme(&mut self, theme: servo_agent_plugin_sdk::palette::Theme) {
        crate::daylight::follow(theme.follows_page());
        self.set_palette(Palette::for_terminal(theme.on(crate::daylight::ground())));
    }

    /// Draw for the page that the terminal turned out to have, if the theme follows it.
    pub(crate) fn follow_page(&mut self) {
        if self.palette.theme().follows_page() {
            self.set_theme(self.palette.theme().clone());
        }
    }

    /// Draw with `palette` from now on, as [`App::set_theme`] does with a theme.
    pub(crate) fn set_palette(&mut self, palette: Palette) {
        self.palette = palette;
        self.mark(0);
        self.refresh_frozen();
    }

    /// Where the draw left the transcript, and that the lines it shows are current.
    pub(crate) fn settle(&mut self, settled: crate::view::Settled) {
        // What arrived has filled the room. A field that grew over it gives it back.
        let filled = settled.top <= settled.bottom && settled.window == self.window;
        self.past_end &= settled.follow && !filled;
        self.scroll = settled.top;
        self.bottom = settled.bottom;
        self.window = settled.window;
        self.follow = settled.follow;
        self.viewport = settled.height;
        self.line_width = settled.line;
        self.screen_height = settled.screen;
        self.furthest = settled.furthest;
        self.newest = settled.newest;
        self.hits = settled.hits;
        self.stands_on(settled.stood);
        self.near_first(settled.near_first);
        if settled.reached {
            self.reaches_aim();
        }
        if settled.follow {
            self.frozen = None;
            self.frozen_high = 0;
            self.unseen = 0;
        } else {
            if settled.frozen.is_some() {
                self.frozen = settled.frozen;
            }
            self.frozen_high = settled.high;
            self.unseen = settled.unseen;
        }
        if let Some(screen) = &mut self.agents {
            screen.settle();
        }
        if let Some(screen) = &mut self.sessions {
            screen.settle();
        }
        // A box that this frame did not show stands anew once one does.
        let front = self.front();
        let shown = front != Front::ForceStop || settled.force_stop_shown;
        for (each, standing) in self.standings() {
            match each == front && shown {
                true => standing.drawn(),
                false => *standing = Standing::default(),
            }
        }
        self.answer_top = settled.answer_top;
        self.dirty = self.blocks.end();
        self.touched.clear();
        self.settles_selection(settled.selected);
    }

    /// What has the keyboard.
    pub(crate) fn front(&self) -> Front {
        match self.drawn() {
            // What the session asks waits until the person is done reading.
            Front::Approval
            | Front::Leaving
            | Front::Grant
            | Front::Permission
            | Front::Question
            | Front::ForceStop
                if self.browses() =>
            {
                Front::Prompt
            }
            front => front,
        }
    }

    /// What the view draws in front, which has the keyboard unless that is in the transcript.
    pub(crate) fn drawn(&self) -> Front {
        if self.held_back {
            return Front::Prompt;
        }
        self.stacked().next().unwrap_or(Front::Prompt)
    }

    /// All that is up over the prompt, the one in front first. This is the one place that says
    /// what covers what.
    fn stacked(&self) -> impl Iterator<Item = Front> + use<> {
        let leaves = self.leaving.is_some();
        [
            (Front::Startup, self.startup.is_some()),
            (Front::Modal, self.modal.is_some()),
            // It holds every key, so nothing typed at it answers a question that comes up.
            (Front::Diff, self.diff.is_some() && !leaves),
            (Front::Cost, self.cost.is_some() && !leaves),
            (Front::Usage, self.used.is_some() && !leaves),
            (Front::Approval, self.approval.is_some()),
            // A person who asked to leave answers that before a question that came after.
            (Front::Leaving, leaves),
            (Front::Grant, !self.grants.is_empty()),
            (Front::Permission, !self.permissions.is_empty()),
            (Front::Question, self.question.is_some()),
            (Front::Agents, self.agents.is_some()),
            (Front::Sessions, self.sessions.is_some()),
            (Front::ForceStop, self.force_stop),
            (Front::Aside, self.aside.is_some()),
        ]
        .into_iter()
        .filter_map(|(front, is_up)| is_up.then_some(front))
    }

    /// The [`Standing`] of every box that is up and waits to be read.
    fn standings(&mut self) -> impl Iterator<Item = (Front, &mut Standing)> {
        let Conversation {
            approval,
            grants,
            permissions,
            question,
            ..
        } = &mut self.conversation;
        let startup = self.startup.is_some().then_some(&mut self.startup_standing);
        let modal = self.modal.as_mut().map(Modal::standing_mut);
        let agents = self.agents.as_mut();
        let agents = agents.and_then(crate::agents::Screen::standing_mut);
        let force_stop = self.force_stop.then_some(&mut self.force_stop_standing);
        [
            (Front::Startup, startup),
            (Front::Modal, modal),
            (
                Front::Approval,
                approval.as_mut().map(|open| &mut open.standing),
            ),
            (
                Front::Leaving,
                self.leaving.as_mut().map(|open| &mut open.standing),
            ),
            (
                Front::Grant,
                grants.front_mut().map(|open| &mut open.standing),
            ),
            (
                Front::Permission,
                permissions.front_mut().map(|open| &mut open.standing),
            ),
            (
                Front::Question,
                question.as_mut().map(|open| &mut open.standing),
            ),
            (Front::Agents, agents),
            (Front::ForceStop, force_stop),
        ]
        .into_iter()
        .filter_map(|(front, standing)| standing.map(|standing| (front, standing)))
    }

    /// The [`Standing`] of what is in front, when that is something that waits to be read.
    fn standing(&mut self) -> Option<&mut Standing> {
        let front = self.front();
        self.standings()
            .find_map(|(each, standing)| (each == front).then_some(standing))
    }

    /// Whether an owner question took the keyboard from the prompt, so that what was typed
    /// before it was there is the line's.
    fn covers_the_prompt(&self) -> bool {
        self.stacked().all(|front| front == Front::Question)
    }

    /// A key that writes is about to be read. Whether it came at once with the ones before it
    /// is known here, where every key passes, and the fields that keep what was typed by hand
    /// are told.
    pub(crate) fn keyed_now(&mut self, breaks: bool) {
        let (bursts, before) = self.pace.key(breaks);
        self.input.paced(bursts, before);
        if let Some(asked) = self.permissions.front_mut() {
            asked.reason.paced(bursts, before);
        }
    }

    /// Nothing waits to be read, so what is read from now on was typed at what is on
    /// screen.
    pub(crate) fn caught_up(&mut self) {
        self.pace.caught_up();
        if let Some(standing) = self.standing() {
            standing.caught_up();
        } else if self.front() == Front::Sessions
            && let Some(screen) = &mut self.sessions
        {
            screen.caught_up();
        }
    }

    /// Whether the session asks something, its agents included.
    pub(crate) fn asks(&self) -> bool {
        self.approval.is_some()
            || !self.grants.is_empty()
            || !self.permissions.is_empty()
            || !self.agent_asks.is_empty()
            || self.question.is_some()
    }

    /// As if what is in front had been read.
    #[cfg(test)]
    pub(crate) fn stands(&mut self) {
        self.standing().expect("something waits to be read").stand();
    }

    /// Whether what is in front has stood long enough to be answered.
    pub(crate) fn takes_an_answer(&mut self) -> bool {
        self.standing().is_some_and(|standing| standing.settled())
    }

    /// Follow the newest row again, dropping the frozen transcript and the count
    /// of what arrived behind it.
    pub(crate) fn resume(&mut self) {
        self.scrolls(false);
        self.follow = true;
        self.frozen = None;
        self.frozen_high = 0;
        self.unseen = 0;
        self.past_end = false;
        // Ctrl+End is a fresh follow, not the anchor left by the last draw.
        self.scroll = 0;
    }

    /// Move the transcript by `rows`, up when `up` is set.
    ///
    /// Down is clamped by the draw, which is the only thing that knows the
    /// transcript's height: asking for a row past the end lands on the end, and
    /// landing there is what starts the view following again. Says whether there is
    /// something to draw.
    pub(crate) fn scroll_by(&mut self, up: bool, rows: usize) -> bool {
        if rows == 0 {
            return false;
        }
        let before = (self.scroll, self.follow);
        let again = self.scrolls(up);
        if self.follow {
            // Past the end the view still follows, from the row it was moved to: what
            // arrives fills the rows under it.
            let from = match self.past_end {
                true => self.scroll.max(self.bottom),
                // A block that folded can have left the view lower than that.
                false => self.scroll.min(self.bottom),
            };
            self.scroll = match up {
                true => from.saturating_sub(rows),
                false => from.saturating_add(rows).min(self.furthest).max(from),
            };
            // Coming back to the end from past it, or going no further, still follows.
            self.follow = !up || (self.past_end && self.scroll >= self.bottom);
            self.past_end = self.scroll > self.bottom;
        } else if up {
            self.scroll = self.scroll.saturating_sub(rows);
        } else {
            self.scroll = self.scroll.saturating_add(rows);
        }
        again || (self.scroll, self.follow) != before
    }

    /// Half the rows the transcript last showed, and never none.
    fn half(&self) -> usize {
        (self.viewport / 2).max(1)
    }

    /// Show the agent whose session is `agent` over what a command has up. What is given back
    /// ends when the person leaves it.
    pub(crate) fn open_agent(&mut self, agent: SessionId) -> oneshot::Receiver<()> {
        let modal = self.modal.take();
        let (screen, gone) = crate::agents::Screen::over(self, modal, agent);
        self.agents = Some(screen);
        gone
    }

    /// Close what [`open_agent`](Self::open_agent) opened, unless the person has.
    pub(crate) fn leave_agent(&mut self) {
        let screen = self.agents.as_ref();
        if screen.is_some_and(crate::agents::Screen::is_over) {
            self.leave_agents();
        }
    }

    /// Close the `/agents` screen, and give its place back to what a command had up.
    pub(crate) fn leave_agents(&mut self) {
        let beneath = self.agents.take().and_then(crate::agents::Screen::beneath);
        if beneath.is_some() && self.modal.is_none() {
            self.modal = beneath;
        }
    }

    /// Do what a key or a click came to on the `/agents` screen.
    fn agents_said(&mut self, outcome: crate::agents::Outcome) -> Action {
        match outcome {
            crate::agents::Outcome::Stay => Action::None,
            crate::agents::Outcome::Close => {
                self.leave_agents();
                Action::None
            }
            crate::agents::Outcome::Ask(ask) => Action::Agents(ask),
            crate::agents::Outcome::ShowRun => {
                self.leave_agents();
                Action::Slash(format!("/{}", crate::commands::WORKFLOWS))
            }
            crate::agents::Outcome::Copy(copying) => Action::Copy(copying),
        }
    }

    /// What the wheel does. A box that has something to move takes it; otherwise
    /// it moves the transcript two rows a notch, counted from the row the reader is
    /// on. Says whether anything moved, so a notch that changed nothing draws no
    /// frame.
    pub(crate) fn wheel(&mut self, event: &MouseEvent) -> bool {
        if matches!(
            event.kind,
            MouseEventKind::ScrollLeft | MouseEventKind::ScrollRight
        ) {
            return self.modal_wheel(event).unwrap_or(false);
        }
        let Some(down) = notch(event) else {
            return false;
        };
        // What is on screen takes it, whether or not that has the keyboard.
        let moved = match self.drawn() {
            Front::Modal if self.modal_seen() == Some(false) => {
                Some(self.beneath_modal(|app| app.wheel(event)))
            }
            Front::Modal => self.modal_wheel(event),
            Front::Diff => self.diff.as_mut().map(|screen| screen.wheel(event)),
            Front::Cost => self.cost.as_mut().map(|screen| screen.wheel(event)),
            Front::Usage => self.used.as_mut().map(|screen| screen.wheel(event)),
            Front::Agents => self.agents.as_mut().map(|screen| screen.wheel(event)),
            Front::Sessions => self.sessions.as_mut().map(|screen| screen.wheel(event)),
            Front::Aside => self
                .aside
                .as_mut()
                .and_then(|aside| aside.wheel(down, WHEEL)),
            front @ (Front::Approval
            | Front::Leaving
            | Front::Grant
            | Front::Permission
            | Front::Question) => self.wheel_box(front, (event.column, event.row), down),
            Front::Startup | Front::ForceStop | Front::Prompt => None,
        };
        moved.unwrap_or_else(|| self.scroll_by(!down, WHEEL))
    }

    /// Give a notch to the box in `front`, or `None` when it is the transcript's.
    ///
    /// A box in the field's place takes it only over its own rows, since the
    /// transcript above is what a person reads to answer it. The wheel never moves
    /// the choice of an approval, a grant request or a permission question: a scroll nobody meant
    /// must not change what `Enter` grants. Nor does it move a box nobody has seen.
    fn wheel_box(&mut self, front: Front, (column, row): (u16, u16), down: bool) -> Option<bool> {
        let over_answer = self.answer_top.is_some_and(|top| row >= top);
        match front {
            Front::Approval => {
                let approval = self.approval.as_ref()?;
                let scrolls = over_answer && approval.max_scroll() > 0 && approval.standing.seen();
                scrolls.then(|| {
                    let before = approval.scroll();
                    approval.scroll_by(if down { 1 } else { -1 } * WHEEL as isize);
                    approval.scroll() != before
                })
            }
            Front::Leaving => {
                let leaving = self.leaving.as_mut()?;
                over_answer.then(|| leaving.wheel(down))
            }
            Front::Grant => over_answer.then_some(false),
            Front::Permission => {
                let ask = self.permissions.front()?;
                let read = over_answer && ask.standing.seen();
                read.then(|| ask.wheel(down, WHEEL)).flatten()
            }
            Front::Question => {
                let browses = self.browses();
                let question = self.question.as_mut()?;
                let paged = question.is_covering() && !browses;
                let read = (over_answer || paged) && question.standing.seen();
                if read && !paged && question.is_preview_at(column, row) {
                    return Some(question.scroll_preview(down, WHEEL));
                }
                if read && !paged && question.scrolled.is_at(column, row) {
                    return Some(question.scrolled.by(down, WHEEL));
                }
                read.then(|| question.wheel(down)).flatten()
            }
            _ => None,
        }
    }

    /// Fold one stream item in.
    pub(crate) fn apply(&mut self, item: StreamItem) -> bool {
        let covered = self.approval.is_some();
        // It leaves the dock for the transcript, so the dock's rows are not given back.
        if matches!(&item, StreamItem::Event { event, .. }
            if matches!(event.payload, EventPayload::UserMessage { .. }))
        {
            self.rendered.get_mut().stays_up();
        }
        let changed = self.conversation.apply(item);
        if covered && self.approval.is_none() {
            self.restand();
        }
        // A job can ask while the pop-up that stops jobs is up. Left behind the box,
        // it would take the next `Enter` as its own.
        if !self.permissions.is_empty() || !self.grants.is_empty() {
            self.force_stop = false;
        }
        if let Some((work, ending)) = self.conversation.ended.take() {
            self.ended(work, ending);
        }
        changed
    }

    /// What was in front has just closed, so what it covered is on screen from now: start its
    /// wait again. Whatever takes something down that covers a box calls this.
    fn restand(&mut self) {
        if let Some(leaving) = &mut self.leaving {
            leaving.uncovered();
        }
        self.conversation.restand();
    }

    /// What a line that opens with `!` asks for: its words, run as a command.
    ///
    /// Only a `!` that was typed counts, and a space before it makes the line the
    /// model's, which is how a line that really begins with one is sent. A command
    /// runs between turns: the session is working for the model, or waiting for
    /// it, and one command at a time is what it can run, so a line that cannot go
    /// yet stays where it was typed.
    fn shell(&mut self, line: String) -> Action {
        let command = shell_command(&line);
        if command.is_empty() {
            self.report(
                "there is no command after the !",
                "type the command after it, as in !ls",
            );
            self.give_back_because(None, ERROR_ABOVE);
            return Action::None;
        }
        if self.status.busy() {
            self.warning(
                "A turn is running",
                "wait for the turn to end, then run ! between turns",
            );
            self.input.replace(line);
            return Action::None;
        }
        let command = command.to_owned();
        self.history.push(&line).ok();
        Action::Shell(command)
    }

    /// Open the line in an editor, between turns.
    ///
    /// The editor shares the surface's process group, so a turn that is running
    /// would be sent the Ctrl+C the person types into it.
    fn edit(&mut self) -> Action {
        if let Some((why, hint)) = self.keeps_the_editor() {
            self.warning(why, hint);
            return Action::None;
        }
        Action::Edit
    }

    /// What an editor has to wait for, and what the person can do about it.
    fn keeps_the_editor(&self) -> Option<(&'static str, &'static str)> {
        if self.placing.is_some() {
            return Some((
                "The session is being prepared",
                "wait until the message is sent and its turn ends, then open the editor",
            ));
        }
        if self.running {
            return Some((
                "A command is running",
                "wait for the command to end, then open the editor",
            ));
        }
        self.status.busy().then_some((
            "A turn is running",
            "wait for the turn to end, then open the editor between turns",
        ))
    }

    /// Say on the `/diff` screen why it does not do what a key asked for.
    fn refuse_diff(&mut self, why: &str) -> Action {
        if let Some(screen) = &mut self.diff {
            screen.told(why, false);
        }
        Action::None
    }

    /// What the editor left in the line: the draft, from where it was.
    pub(crate) fn edited(&mut self, text: String) {
        self.input.edited(text);
        self.history.reset();
    }

    /// Paste into the field.
    ///
    /// While the approval box is up it takes the field's place and its keys, and a
    /// paste is not an answer to it: it is dropped as the typing it stands for is,
    /// rather than landing in a field nobody can see. An owner question takes the
    /// paste as its answer's draft, once it was on screen to be pasted at; a floated
    /// answer alone is modal in the same way as approval, and a paste is no more a key it
    /// answers to than a letter is.
    pub(crate) fn paste(&mut self, text: &str) {
        match self.front() {
            Front::Startup => self.paste_into_prompt(text),
            Front::Modal => match self.modal_seen() {
                Some(false) if !self.modal_follows() => self.beneath_modal(|app| app.paste(text)),
                Some(false) => {}
                _ => self.modal_paste(text),
            },
            Front::Diff => {
                if let Some(screen) = &mut self.diff {
                    screen.paste(text);
                }
            }
            Front::Permission => self.permission_paste(text),
            Front::Question => self.question_paste(text),
            Front::Agents => {
                if let Some(screen) = &mut self.agents {
                    screen.paste(text);
                }
            }
            Front::Sessions => {
                if let Some(screen) = &mut self.sessions {
                    screen.paste(text);
                }
            }
            Front::Cost
            | Front::Usage
            | Front::Approval
            | Front::Leaving
            | Front::Grant
            | Front::ForceStop
            | Front::Aside => {}
            Front::Prompt if self.browses() => {
                if !self.find_paste(text) {
                    // It is meant for the message.
                    self.ends_browsing();
                    if self.front() == Front::Prompt {
                        self.paste_into_prompt(text);
                    }
                }
            }
            Front::Prompt => {
                if !self.recall_paste(text) {
                    self.stop_dictation();
                    self.paste_into_prompt(text);
                }
            }
        }
    }

    fn question_paste(&mut self, text: &str) {
        let Some(question) = &mut self.question else {
            return;
        };
        if !question.standing.seen() {
            if self.covers_the_prompt() {
                self.paste_into_prompt(text);
            }
        } else if let Some(review) = &mut question.review {
            review.paste(text);
        } else if question.in_summary() {
        } else if question.is_choice() {
            if question.context_focused {
                question.context.paste(text);
            }
        } else {
            match question.look.one_line {
                true => question.answer.insert(&text.replace(['\n', '\r'], " ")),
                false => question.answer.paste(text),
            }
            question.blank = false;
        }
    }

    /// Turn what is in the field into the next action, leaving the field empty.
    ///
    /// `alternate` is the key that does the other thing than the setting says. It
    /// only matters while a turn runs: with nothing running there is no turn to
    /// steer, so both keys start one.
    ///
    /// A line that cannot go yet waits. The commands that leave do not: they ask nothing of
    /// the session.
    fn submit(&mut self, alternate: bool) -> Action {
        if self.input.is_empty() {
            return Action::None;
        }
        let mut line = Line {
            draft: self.input.draft(),
            alternate,
        };
        if self.keeps_its_files(&line) || self.shows_in_full(&line) {
            return Action::None;
        }
        let files = std::mem::take(&mut self.input.files);
        self.input.clear();
        // A command takes none, so they stay for the words that are sent after it.
        match self.takes_no_files(&line) {
            true => self.input.files = files,
            false => line.draft.files = files,
        }
        let typed = line.draft.typed_at(0);
        // Where the session cannot go on, the line waits its turn to be told so.
        if typed && self.surfaces.is_some() && crate::commands::detaches(&line.draft.text) {
            self.history.reset();
            return Action::Detach;
        }
        if !self.waiting.takes() {
            // Nothing waits, so whatever is sent from here on they sent themselves.
            self.seen = true;
            self.released = false;
            let action = self.read_line(line);
            // A line handed back to the field was not sent, and its walk goes on.
            if self.input.text().is_empty() {
                self.history.reset();
            }
            return action;
        }
        self.history.reset();
        if typed && crate::commands::leaves(&line.draft.text) {
            return Action::Quit;
        }
        // A command is no sign that they have read what is above it.
        self.seen |= !line.is_command();
        self.waiting.push(line);
        Action::None
    }

    /// Whether `line` is a command, or loads a skill as one does. Only a message carries files.
    fn takes_no_files(&self, line: &Line) -> bool {
        let names = || self.names(&line.draft);
        line.is_command() || !skill_names(&line.draft.words(), &names()).is_empty()
    }

    /// Say that `line` has a file on it that it cannot carry. It stays in the field.
    fn keeps_its_files(&mut self, line: &Line) -> bool {
        let keeps = !line.draft.placed.is_empty() && self.takes_no_files(line);
        if keeps {
            self.warning(NO_FILE, REMOVE_FILE);
        }
        keeps
    }

    /// Put `line` in the field with every pasted block written out, when it is a command that
    /// has one behind a placeholder, and say so.
    ///
    /// It is not run on the Enter that would have sent it, so what runs is what was read. Text
    /// pasted from a page is not always the text the page showed, and a command is the one
    /// place that matters.
    fn shows_in_full(&mut self, line: &Line) -> bool {
        let hides = !self.input.held().is_empty() && line.runs_a_command();
        if hides {
            self.warning(
                "A pasted block is part of this command, so it is shown in full",
                "read the command, then press Enter to run it",
            );
            self.input.replace(line.draft.text.clone());
        }
        hides
    }

    /// What the next line that was held asks for, once it can go. `idle` is whether the
    /// session is at rest. Nothing goes while the person is leaving, a grant request or
    /// a permission question is up, which a job can raise on an idle session, and nothing
    /// at all once the line ahead has ended without saying it went well: they all come
    /// back.
    pub(crate) fn release(&mut self, idle: bool) -> Option<Action> {
        if self.leave
            || self.leaving.is_some()
            || !self.permissions.is_empty()
            || !self.grants.is_empty()
        {
            return None;
        }
        if self.waiting.stalled(idle) {
            self.give_back();
            return Some(Action::None);
        }
        let line = self.waiting.next(idle)?;
        self.released = true;
        Some(self.read_line(line))
    }

    /// Turn a line into what it asks for, as the session it goes to now reads it.
    fn read_line(&mut self, line: Line) -> Action {
        let Line { draft, alternate } = line.clone();
        self.front = false;
        // A line that opens with a slash is the surface's, not the model's:
        // it runs here, and the session never hears about it. A slash that was
        // pasted is not a command the person typed: a path pasted into the field is
        // text for the model, not a command that does not exist.
        let typed = draft.typed_at(0);
        if typed && draft.text.starts_with('!') {
            let action = self.shell(draft.text);
            // One that is refused beside the command that runs did not take its place.
            if action != Action::None {
                self.sending = Some(line);
            }
            return action;
        }
        self.sending = Some(line);
        if typed && draft.text.starts_with('/') {
            return Action::Slash(draft.text);
        }
        // The session reads what the line names once its turn comes, and is only told
        // where that is. The line itself stays as typed: it is what the history keeps
        // and what the docks show.
        self.expand = self.names(&draft);
        let names_skills = !skill_names(&draft.words(), &self.expand).is_empty();
        // Sent before it was known which words are skills.
        if names_skills && !draft.attached().is_empty() {
            self.warning(NO_FILE, REMOVE_FILE);
            self.sending = None;
            self.expand.clear();
            self.input.restore_ahead(draft);
            return Action::None;
        }
        let line = draft.text;
        let mode = match alternate {
            true => self.submit_while_running.inverse(),
            false => self.submit_while_running,
        };
        let steer = self.status.busy() && mode == SubmitWhileRunning::Steer;
        // A slash only commands the surface when it opens the line, so `/okf` in a
        // sentence names the skill the model would otherwise have to find for itself:
        // the session loads it, and gives it the whole line as its arguments.
        if names_skills {
            return Action::InlineSkills { line, steer };
        }
        // The rows that the field pushed up as this was written stay up: the message fills
        // the room under them.
        self.rendered.get_mut().stays_up();
        match steer {
            true => Action::Steer(line),
            false => Action::Send(line),
        }
    }

    /// Hold `line` as one typed and sent before there was a session, to be read when
    /// there is one: a command of it runs then, as it would have typed.
    pub(crate) fn hold(&mut self, line: &str) {
        self.input
            .insert(&line.replace("\r\n", "\n").replace('\r', "\n"));
        let draft = self.input.take_draft();
        self.waiting.push(Line {
            draft: draft.not_typed_here(),
            alternate: false,
        });
    }

    /// What goes to the session for `line`, the line the surface just handed to
    /// the frontend: the line, where it names files and skills, and the files it came with.
    /// With it are the files among those names, which may be ones to attach.
    ///
    /// Every way of sending a line goes through here, or what it names is lost.
    pub(crate) fn wire(&mut self, line: &str) -> (servo_agent_plugin_sdk::Input, Vec<Mention>) {
        let draft = self.typed(line).draft;
        let expand = std::mem::take(&mut self.expand);
        let mentions = mention::mentions(&draft, &expand);
        let input = servo_agent_plugin_sdk::Input::new(draft.words())
            .with_expand(expand)
            .with_keyed(draft.keyed_words())
            .with_attachments(draft.attachments());
        (input, mentions)
    }

    /// What the session that a handoff opens is sent first, for the message as the person left
    /// it. A skill that it names stays a word: nothing has loaded it there.
    pub(crate) fn wire_handoff(
        &self,
        draft: &Draft,
    ) -> (servo_agent_plugin_sdk::Input, Vec<Mention>) {
        let words = draft.words();
        let mut expand = self.names(draft);
        expand.retain(|name| !words[name.clone()].starts_with('/'));
        let mentions = mention::mentions(draft, &expand);
        let input = servo_agent_plugin_sdk::Input::new(words)
            .with_expand(expand)
            .with_attachments(draft.attachments());
        (input, mentions)
    }

    /// What of `line`, the one read last, keys or a recording wrote.
    pub(crate) fn keyed(&self, line: &str) -> Vec<Range<usize>> {
        self.typed(line).draft.keyed_words()
    }

    /// The line read last goes to the session as `input`. The ticket is for its answer.
    ///
    /// A line typed while a reply is still arriving joins the queue: the reply it
    /// was typed over stays where it is, and the next turn's events establish the
    /// state of the next one.
    pub(crate) fn sent(&mut self, input: &servo_agent_plugin_sdk::Input) -> Ticket {
        self.history.push(&input.text).ok();
        self.enqueue(self.typed(&input.text), input)
    }

    /// A turn a command sent for the person, shown in the dock as the line they
    /// typed to run it.
    ///
    /// The line is already in recall from [`App::slashed`], and what the session
    /// receives can be far longer than anything typed (a whole skill), so the dock
    /// names the command. The turn is what the command leaves in the transcript, so its line
    /// goes there.
    pub(crate) fn sent_by_command(
        &mut self,
        line: &str,
        input: &servo_agent_plugin_sdk::Input,
    ) -> Ticket {
        self.put_startup_warnings_away();
        match conversation::is_command_with(line, &input.text) {
            // The message is shown as this line once it is read.
            true => self.own.held = None,
            false => drop(self.show_command()),
        }
        self.enqueue(self.typed(line), input)
    }

    fn enqueue(&mut self, line: Line, input: &servo_agent_plugin_sdk::Input) -> Ticket {
        self.put_startup_warnings_away();
        let ticket = self.queue.sent(line, &input.text, input.front);
        self.awaits_a_turn();
        ticket
    }

    /// The session owes a turn from the moment it is accepted. Nothing else says so until its
    /// `TurnStarted` arrives, and until then ctrl-c would quit the surface instead of stopping
    /// the turn.
    fn awaits_a_turn(&mut self) {
        if !self.status.busy() {
            self.status = Status::Working;
        }
    }

    /// The line that is sent once the session is where it belongs, for the dock.
    pub(crate) fn line_placed(&self) -> Option<Docked<'_>> {
        let placing = self.placing.as_deref()?;
        let read = self.sending.as_ref().map(|line| &line.draft);
        let typed = read.filter(|draft| draft.words() == placing);
        Some(typed.map_or_else(|| Docked::from(placing), Docked::from))
    }

    /// The line read last, if it is `line` or those are the words of it, as it was typed.
    fn typed(&self, line: &str) -> Line {
        let read = self.sending.as_ref();
        let read = read.filter(|read| read.draft.text == line || read.draft.words() == line);
        read.cloned()
            .unwrap_or_else(|| Line::plain(line.to_owned()))
    }

    /// The line read last, which says `line`, goes to the running turn. The ticket is for its
    /// answer.
    pub(crate) fn handing(&mut self, line: &str) -> Ticket {
        let line = self.typed(line);
        self.history.push(&line.draft.words()).ok();
        self.sending = None;
        self.queue.steered(line)
    }

    /// The session took the line of `ticket` for the turn that `delivery` names.
    pub(crate) fn answered(&mut self, ticket: Ticket, delivery: &Delivery) {
        let (Delivery::Steered(turn) | Delivery::Queued(turn)) = delivery else {
            return self.queue.answered(ticket, delivery, false);
        };
        let begun = self
            .canonical
            .turns()
            .iter()
            .any(|begun| begun.turn_id == *turn);
        self.queue.answered(ticket, delivery, begun);
    }

    /// Book a line `steer` was handed where the session says it went.
    ///
    /// The turn that runs reads it, which can be a whole model round away, and it starts
    /// nothing. A turn that had already decided its last reply, or none running at all,
    /// cannot take a line, and the session queues it instead.
    pub(crate) fn delivered(&mut self, ticket: Ticket, delivery: &Delivery) {
        self.put_startup_warnings_away();
        self.answered(ticket, delivery);
        if !matches!(delivery, Delivery::Steered(_)) {
            self.awaits_a_turn();
        }
    }

    /// A command begins, whose `line` is shown once it says something. One that only opens
    /// a view leaves nothing in the transcript.
    pub(crate) fn begin_command(&mut self, line: Option<String>) {
        self.own = Own {
            held: line,
            ..Own::default()
        };
    }

    /// Show the line of the running command, if that is still to be done, and answer it.
    fn show_command(&mut self) -> Option<String> {
        let line = self.own.held.take()?;
        // Only the name is one: what follows are its arguments, which load no skill of
        // their own.
        let marks = self.command_name(&line);
        self.own.line = Some(self.blocks.end());
        self.push_line(&line, marks);
        Some(line)
    }

    /// The session is about to be placed, and has said nothing of that yet.
    pub(crate) fn begin_placing(&mut self) {
        self.own.said.clear();
    }

    /// Do `say` for the running command, whose own the blocks that it adds are.
    pub(crate) fn by_command<T>(&mut self, say: impl FnOnce(&mut Self) -> T) -> T {
        let held = self.show_command();
        let from = self.blocks.end();
        let out = say(self);
        let to = self.blocks.end();
        let said: Vec<_> = self.blocks.all().numbers(from..to).collect();
        let quiet = said.is_empty();
        self.own.said.extend(said);
        if quiet
            && let Some(line) = held
            && let Some(at) = self.own.line.take()
        {
            self.remove_block(at);
            self.own.held = Some(line);
        }
        out
    }

    /// Take what the session opened with off the screen as a line goes to it, once the
    /// person has had it in front of them, and the marks of what they searched for.
    fn put_startup_warnings_away(&mut self) {
        self.news.clear();
        self.aim = None;
        if self.seen {
            self.clear_startup_warnings();
        }
    }

    /// A block a command printed.
    pub(crate) fn said(&mut self, markdown: &str) {
        self.by_command(|app| app.push_block(Block::Output(markdown.to_owned())));
    }

    /// The running command failed: its line says so too, when it is shown.
    pub(crate) fn command_failed(&mut self, problem: impl Into<String>, hint: impl Into<String>) {
        self.show_command();
        let line = self.own.line.or_else(|| self.last_line());
        self.unmark(line);
        let problem = problem.into();
        if let Some(screen) = &mut self.diff {
            screen.told(&problem, true);
        }
        if let Some(screen) = &mut self.cost {
            screen.told(&problem, true);
        }
        self.by_command(|app| app.report(problem, hint));
    }

    /// Whether the running command has put anything in the transcript.
    pub(crate) fn said_something(&self) -> bool {
        !self.own.said.is_empty()
    }

    /// Take what the command said off the transcript, for the session it moves to.
    pub(crate) fn take_own(&mut self) -> Vec<Block> {
        let said = std::mem::take(&mut self.own.said);
        said.into_iter()
            .filter_map(|at| self.remove_block(at))
            .collect()
    }

    /// A line the surface could not send, given back to be tried again, with the reason
    /// printed above it.
    ///
    /// The failure is printed as [`App::failed`] prints one, but no line on screen
    /// is marked with it: the prompt never became a turn, and the last line that
    /// did run is not the one that failed.
    pub(crate) fn unsent(
        &mut self,
        line: String,
        problem: impl Into<String>,
        hint: impl Into<String>,
    ) {
        // As it was typed, with what was pasted into it still marked, where `line` is
        // only the words made of it.
        let typed = self.sending.take().unwrap_or_else(|| Line::plain(line));
        self.push_block(Block::Failure {
            problem: problem.into(),
            hint: hint.into(),
        });
        self.give_back_because(Some(typed), ERROR_ABOVE);
    }

    /// Give back `line`, which the person took back before it was sent, with what waits
    /// behind it.
    pub(crate) fn taken_back(&mut self, line: String, why: &str) {
        let typed = self.sending.take().unwrap_or_else(|| Line::plain(line));
        self.give_back_because(Some(typed), why);
    }

    /// Give back every line that waits, which would otherwise be sent ahead of the one they
    /// were sent behind or without it, and say why from what that one came to.
    pub(crate) fn give_back(&mut self) {
        let why = self.why_unsent();
        self.take_back(None, why.as_deref());
    }

    /// [`App::give_back`], for `work` that came to `ending` before the queue was told so.
    pub(crate) fn give_back_after(&mut self, work: Work, ending: Ending) {
        let why = self.came_to(work, ending);
        self.take_back(None, Some(&why));
    }

    /// [`App::give_back`], for a reason that is not how the work ahead ended.
    pub(crate) fn give_back_because(&mut self, failed: impl IntoIterator<Item = Line>, why: &str) {
        self.take_back(failed, Some(why));
    }

    /// Give back the lines sent since `position`, for `why`, and leave the ones that waited
    /// then.
    pub(crate) fn give_back_since(&mut self, position: Position, why: &str) {
        self.at_the_draft(|app| {
            let field_is_empty = app.input.is_empty();
            let back = app.waiting.take_back_since(position, field_is_empty);
            app.come_back(back, Some(why));
        });
    }

    /// Give back what will not be sent: what `failed` to go, and every line waiting behind it.
    fn take_back(&mut self, failed: impl IntoIterator<Item = Line>, why: Option<&str>) {
        self.at_the_draft(|app| {
            let back = app.waiting.take_back(failed, app.input.is_empty());
            app.come_back(back, why);
        });
    }

    /// Put `back` where the person finds it. What goes to the field goes ahead of what has
    /// been typed since ([`Back::of`]).
    ///
    /// A line that left the dock looks sent, so each notice says that these were not, `why`,
    /// and where they are.
    fn come_back(&mut self, back: Back, why: Option<&str>) {
        if let Some(draft) = back.field {
            // A walk through the history left armed would put its next entry over this.
            self.come_back_to_draft(true);
            // Only a line alone comes back as a command: see [`Back::of`].
            let command = draft.typed_at(0) && draft.text.starts_with(['/', '!']);
            self.input.restore_ahead(draft);
            self.feedback(unsent_notice(back.lines, command, why, Place::Prompt));
        }
        self.keep_to_recall(&back.history, why);
    }

    /// Why what waits will not be sent, as far as the line ahead of it says.
    fn why_unsent(&self) -> Option<String> {
        let (work, ending) = self.waiting.came_to()?;
        Some(self.came_to(work, ending))
    }

    /// What `work` came to, in the person's words. It is said to have failed only when it
    /// did: a command that says nothing of how it went may have done all it was for.
    fn came_to(&self, work: Work, ending: Ending) -> String {
        // The last line read is the one that was let go: the rest wait behind it.
        let command = self.sending.as_ref().filter(|line| line.work() == work);
        let what = match (work, command) {
            (Work::Turn, _) => "the turn above".to_owned(),
            (_, Some(line)) => named(&line.draft.text),
            (_, None) => "the command above".to_owned(),
        };
        match ending {
            Ending::Cancelled => format!("{what} was cancelled"),
            // The session can refuse a prompt, and then there was no turn to fail.
            Ending::Failed if work == Work::Turn && self.last != Some(TurnReason::Error) => {
                ERROR_ABOVE.to_owned()
            }
            Ending::Failed | Ending::Exited => format!("{what} failed"),
            Ending::Unsaid | Ending::Done => format!("{what} did not report success"),
        }
    }

    /// Say how `work` ended, for the lines that wait behind the one that started it.
    pub(crate) fn ended(&mut self, work: Work, ending: Ending) {
        let commands = self.waiting.ended(work, ending);
        let why = self.why_unsent();
        self.keep_to_recall(&commands, why.as_deref());
    }

    /// End a walk through the history where the draft is, for what is about to come back:
    /// words go ahead of the draft in the field, and Up reaches the commands from there.
    fn come_back_to_draft(&mut self, words_follow: bool) {
        let Some(recalled) = self.history.recalled() else {
            return;
        };
        let shown = self.input.draft();
        // What was typed into a recalled line is the person's too, and stays under the draft.
        // With no words to lead them the two are not joined, since the field is read by its
        // first character: the walk is left as it is, and Down still reaches the draft.
        let edited = shown.text != recalled;
        if edited && !words_follow {
            return;
        }
        self.history.reset();
        let kept = [self.unsent.take(), edited.then_some(shown)];
        let kept = kept.into_iter().flatten();
        let kept = kept
            .filter(|draft| !draft.text.is_empty())
            .reduce(Draft::then);
        self.input.restore(kept.unwrap_or_default());
        self.input.start_over();
    }

    /// Begin a line with `text` for the person to go on with, unless they began one.
    pub(crate) fn fill(&mut self, text: &str) {
        self.beneath_modal(|app| {
            if app.input.is_empty() {
                app.input.replace(text);
                app.input.start_over();
            }
        });
    }

    /// Put commands that will not be run in the input history, and say so.
    fn keep_to_recall(&mut self, commands: &[String], why: Option<&str>) {
        if commands.is_empty() {
            return;
        }
        self.at_the_draft(|app| {
            app.come_back_to_draft(false);
            for command in commands {
                app.history.push(command).ok();
            }
            let place = Place::History(app.recall_key());
            app.feedback(unsent_notice(commands.len(), true, why, place));
        });
    }

    /// The key whose next press recalls the newest line kept, when there is one: it does
    /// something else under a box or a list, below the first line of the prompt, and part of
    /// the way through a walk.
    fn recall_key(&self) -> Option<String> {
        let covered = self.drawn() != Front::Prompt || self.browses() || self.recall.is_some();
        let listed = self.list().is_some_and(|menu| !menu.rows.is_empty());
        if covered || listed || !self.input.on_first_line() || self.history.walking() {
            return None;
        }
        self.up_key()
    }

    /// The key that recalls a line from the first row of the prompt, as the person has it.
    fn up_key(&self) -> Option<String> {
        let key = self.keymap.first(KeyAction::CursorUp)?;
        Some(key.caps().join("+"))
    }

    /// The answer an ask was given, and the walk that recalled it.
    ///
    /// An ask leaves the prompt as a prompt. A walk still armed on the answer
    /// would hand it back at the next Down, which Enter then sends as a turn.
    pub(crate) fn take_answer(&mut self) -> String {
        let answer = self.input.take();
        self.history.reset();
        answer
    }

    /// Leave an ask with no answer, and take back the half-typed one: the prompt
    /// is the next turn's, so an abandoned answer left in it would go off on
    /// Enter. The walk goes with it, for the same reason ctrl-c drops one.
    pub(crate) fn drop_answer(&mut self) {
        self.input.clear();
        self.history.reset();
    }

    /// [`App::keep_queued`], with the draft: the surface goes down under the person.
    pub(crate) fn keep_all(&mut self) -> Option<String> {
        let draft = self.input.draft();
        if !draft.text.trim().is_empty() {
            self.waiting.push(Line {
                draft,
                alternate: false,
            });
        }
        self.keep_queued()
    }

    /// Keep `line`, which was about to be sent, ahead of what waits behind it.
    pub(crate) fn stays_unsent(&mut self, line: String) {
        let typed = self.sending.take().unwrap_or_else(|| Line::plain(line));
        self.waiting.push_first(typed);
    }

    /// Store what waits in the input history, for there will be no session to send it to and
    /// no prompt to give it back to. Answers what to say of it, when there was anything.
    pub(crate) fn keep_queued(&mut self) -> Option<String> {
        let lines: Vec<String> = self
            .waiting
            .drain()
            // Refused when its turn comes, and not kept then either.
            .filter(|line| !line.runs_a_command() || !shell_command(&line.draft.text).is_empty())
            .map(|line| line.draft.words())
            .filter(|words| !words.trim().is_empty())
            .collect();
        if lines.is_empty() {
            return None;
        }
        let counted = |count: usize| match count {
            1 => "1 unsent line".to_owned(),
            count => format!("{count} unsent lines"),
        };
        let kept = self.history.keep(&lines);
        if kept == 0 {
            let lost = counted(lines.len());
            return Some(format!("servo could not save {lost} to input history"));
        }
        let them = if kept == 1 { "it" } else { "them" };
        let recalled = self
            .up_key()
            .map(|key| format!("; {key} brings {them} back the next time it opens"));
        Some(format!(
            "servo kept {} in input history{}",
            counted(kept),
            recalled.unwrap_or_default()
        ))
    }

    /// Keep a line to be recalled, showing nothing of it: what a command that
    /// keeps its line off the screen is owed.
    pub(crate) fn recall(&mut self, line: &str) {
        self.history.push(line).ok();
        // What came before this is not new any more.
        self.since = None;
    }

    /// The line of a command that says something at once.
    #[cfg(test)]
    pub(crate) fn slashed(&mut self, line: &str) {
        self.recall(line);
        self.begin_command(Some(line.to_owned()));
        self.show_command();
    }

    /// A line that names skills, shown as it is sent. The files it names come under it once
    /// the session has read them.
    pub(crate) fn echoed(&mut self, input: &servo_agent_plugin_sdk::Input) {
        let names = skill_names(&input.text, &input.expand).into_iter();
        let marks = names.map(|name| (name, Role::Accent)).collect();
        self.shows(&input.text, marks);
    }

    /// Keep `line` for recall and show it, marked where `marks` are.
    fn shows(&mut self, line: &str, marks: Vec<(Range<usize>, Role)>) {
        self.recall(line);
        self.push_line(line, marks);
    }

    fn push_line(&mut self, line: &str, marks: Vec<(Range<usize>, Role)>) {
        self.push_block(Block::User {
            text: line.to_owned(),
            ran: true,
            files: Vec::new(),
            attachments: Vec::new(),
            marks,
            agents: Vec::new(),
        });
    }

    /// The stretches of `line` that name a command or a skill this build has and the inputs
    /// of a workflow, or nothing for a name it does not have.
    fn command_name(&self, line: &str) -> Vec<(Range<usize>, Role)> {
        let end = line.find(char::is_whitespace).unwrap_or(line.len());
        let name = &line[1..end];
        let named = self.candidates.iter().any(|candidate| {
            candidate.name.eq_ignore_ascii_case(name)
                || candidate
                    .aliases
                    .iter()
                    .any(|alias| alias.eq_ignore_ascii_case(name))
        });
        match named && !name.is_empty() {
            true => crate::view::command_marks(line, &self.candidates),
            false => Vec::new(),
        }
    }

    /// The turn that is over, once it is.
    ///
    /// One whose own last event was read already has nothing left to settle, and by then the
    /// next turn can be at work, which this says nothing of.
    pub(crate) fn finished(&mut self, outcome: &TurnOutcome) {
        if self.turn.is_some() && self.said_over.as_ref() == Some(&outcome.turn_id) {
            return;
        }
        self.over(Ending::of_turn(outcome.reason), outcome.reason);
    }

    /// The turn is over, and the session could not say how it went.
    ///
    /// Only the session reports an outcome, so a surface leaving while a turn is
    /// still running has one answer when it cannot be asked: the turn is not known
    /// to have gone well, and the exit code and the close reason say so.
    pub(crate) fn unreported(&mut self) {
        self.over(Ending::Unsaid, TurnReason::Error);
    }

    fn over(&mut self, ending: Ending, reason: TurnReason) {
        self.ended(Work::Turn, ending);
        self.last = Some(reason);
        self.abandoned();
        self.turn_start = self.blocks.end();
        self.status = Status::Idle;
    }

    /// Settle what a turn that ended without saying so left in flight.
    ///
    /// An outcome from the session is not the same as the events of the turn: a
    /// log write that failed is latched, and the finish events of the turn it
    /// failed in never arrive. What they would have closed is still drawn as open
    /// — a reply with a cursor still on it, a command still counted as running —
    /// so the surface would have no word to say over a transcript that does.
    /// Nothing here claims a command succeeded: a block whose end was never
    /// reported shows as stopped, which is the one thing that is known.
    ///
    /// A turn whose end did arrive took what was its own with it then, and what is heard since
    /// is the next one's.
    fn abandoned(&mut self) {
        let open = self.turn.is_some();
        self.finish_reply();
        let mut from = self.blocks.end();
        for (at, block) in self.blocks.numbered_mut() {
            if let Block::Tool(tool) = block
                && tool.state == ToolState::Running
            {
                tool.state = ToolState::Stopped;
                from = from.min(at);
            }
        }
        self.mark(from);
        // A request nobody will answer, its resolution never having reached us.
        if self.approval.take().is_some() {
            self.restand();
        }
        self.drop_call_permissions();
        if open {
            self.lets_go_of_the_turn();
            self.drop_turn_questions();
        }
        // A turn nothing is going to start is not owed any more, and keeping it
        // would leave the dock above the field promising turns the session has
        // given up on.
        self.queue.give_up();
    }

    /// What a keypress does.
    pub(crate) fn key(&mut self, key: KeyEvent) -> Action {
        self.track_modifiers(&key);
        if key.kind != KeyEventKind::Release {
            self.aside_note = None;
            self.lights.typed();
            let stays = matches!(key.code, KeyCode::Modifier(_))
                || self.keymap.focus(&key) == Some(KeyAction::Interrupt);
            self.leaves_since.take_if(|_| !stays);
        }
        // Typing, moving the cursor, and paging change no block, so the transcript
        // the view keeps stays good: only the handlers that change one say so.
        self.handle(key)
    }

    /// Whether `Enter` would be the alternate submit with what is held now: the
    /// whole chord is asked of the keymap, so the send control shows what a press
    /// would do. `Alt` alone is not the alternate when it was moved to `Alt+S`, and
    /// `Ctrl` alone is not when it was moved to `Ctrl+Shift+Enter`.
    pub(crate) fn alternate_held(&self) -> bool {
        let chord = self
            .held
            .iter()
            .fold(KeyModifiers::NONE, |chord, code| chord | modifier_of(*code));
        !chord.is_empty()
            && self.keymap.focus(&KeyEvent::new(KeyCode::Enter, chord))
                == Some(KeyAction::SubmitAlternate)
    }

    /// Follow the modifier keys of the alternate submit going down and up.
    fn track_modifiers(&mut self, key: &KeyEvent) {
        // Only the modifiers its keys carry are worth following: Ctrl and Alt on
        // the defaults, and whatever a person moved it to otherwise.
        let watched = self.keymap.alternate_modifiers();
        match key.code {
            KeyCode::Modifier(code) if watches(code, watched) => {
                // The event says which key moved and the kind says which way: the
                // modifiers it carries are no help on a release, because they name
                // the key that was just let go.
                self.held.retain(|held| *held != code);
                if key.kind != KeyEventKind::Release {
                    self.held.push(code);
                }
            }
            KeyCode::Modifier(_) => {}
            // Any other key says what is down as it is pressed, which corrects a
            // release the terminal never sent: the window lost focus with a key
            // held, say, and the control would otherwise stay on the other mode.
            _ if key.kind != KeyEventKind::Release && !key.modifiers.intersects(watched) => {
                self.held.clear();
            }
            _ => {}
        }
    }

    fn handle(&mut self, key: KeyEvent) -> Action {
        if key.kind == KeyEventKind::Release {
            self.dictation_key_up(&key);
            return Action::None;
        }
        let Some(key) = self.page_key(key) else {
            return Action::None;
        };
        // A handle of its own, so the map can be read while the app is changed.
        let keymap = Arc::clone(&self.keymap);
        // The shell is as far away from a page as from the prompt.
        if keymap.focus(&key) == Some(KeyAction::Suspend) && !self.has_its_own(&key) {
            return Action::Suspend;
        }
        // Whatever is in front is the one that answers, and what it does not take is dropped
        // rather than passed to the view behind it.
        match self.front() {
            Front::Startup => {
                self.answer_here(&key);
                Action::None
            }
            Front::Modal => match self.modal_seen() {
                // It was typed at what was there before.
                Some(false) if !self.modal_follows() => self.beneath_modal(|app| app.handle(key)),
                Some(false) => Action::None,
                _ => {
                    self.modal_key(&keymap, &key);
                    Action::None
                }
            },
            Front::Diff => self.diff_key(&keymap, &key),
            Front::Cost => self.cost_key(&keymap, &key),
            Front::Usage => self.usage_key(&keymap, &key),
            Front::Approval => self.approval_key(&keymap, &key),
            Front::Leaving => self.leaving_key(&keymap, &key),
            Front::Grant => self.grant_key(&keymap, &key),
            Front::Permission => self.permission_key(&keymap, &key),
            Front::Question => self.question_key(&keymap, &key),
            Front::Agents => {
                let outcome = self.agents.as_mut().map(|screen| screen.key(&keymap, &key));
                outcome.map_or(Action::None, |outcome| self.agents_said(outcome))
            }
            Front::Sessions => self.sessions_key(&keymap, &key),
            Front::ForceStop => self.force_stop_key(&keymap, &key),
            Front::Aside => self.aside_key(&keymap, &key),
            Front::Prompt if self.browses() => self.browse_key(&keymap, &key),
            Front::Prompt => match self.dictation_key(&keymap, &key) {
                Some(action) => action,
                None => self.route(&keymap, &key),
            },
        }
    }

    fn diff_key(&mut self, keymap: &Keymap, key: &KeyEvent) -> Action {
        let Some(screen) = &mut self.diff else {
            return Action::None;
        };
        use crate::diff::Outcome;
        match screen.key(keymap, key) {
            Outcome::Stay => Action::None,
            Outcome::Close => {
                self.close_diff();
                Action::None
            }
            Outcome::Edit(at) => match self.keeps_the_editor() {
                Some((why, _)) => self.refuse_diff(&format!("{why}, so the editor waits")),
                None => Action::Open(at),
            },
            Outcome::Inspect(_) if self.running || self.placing.is_some() => {
                self.refuse_diff("A command is running, so wait for it to end first")
            }
            Outcome::Inspect(call) => Action::Inspect(call),
        }
    }

    fn cost_key(&mut self, keymap: &Keymap, key: &KeyEvent) -> Action {
        let Some(screen) = &mut self.cost else {
            return Action::None;
        };
        use crate::cost::Outcome;
        match screen.key(keymap, key) {
            Outcome::Stay => Action::None,
            Outcome::Close => {
                self.cost = None;
                Action::None
            }
            Outcome::Inspect(_) if self.running || self.placing.is_some() => {
                screen.told("A command is running, so wait for it to end first", true);
                Action::None
            }
            Outcome::Inspect(what) => Action::Inspect(what),
        }
    }

    fn usage_key(&mut self, keymap: &Keymap, key: &KeyEvent) -> Action {
        let Some(screen) = &mut self.used else {
            return Action::None;
        };
        use crate::usage::Outcome;
        match screen.key(keymap, key) {
            Outcome::Stay => {}
            Outcome::Close => self.used = None,
            Outcome::Split(model) => {
                self.used = None;
                self.cost = Some(crate::cost::Screen::on(self.names.clone(), model));
            }
        }
        Action::None
    }

    /// A key while the box that asks to run a command again is on screen.
    fn approval_key(&mut self, keymap: &Keymap, key: &KeyEvent) -> Action {
        let Some(approval) = &self.approval else {
            return Action::None;
        };
        // The end of the command counts as read once the box is paged there, so only by
        // a key that was typed at the box.
        let scrolls_box = match keymap.approval(key) {
            Some(KeyAction::ApprovalPageUp | KeyAction::ApprovalPageDown) => {
                approval.max_scroll() > 0 && approval.standing.seen()
            }
            _ => true,
        };
        if scrolls_box && let Some(action) = keymap.approval(key) {
            return self.answer(action);
        }
        self.beside_box(keymap, key)
    }

    /// A key that the box in front does not take: what is not an answer is the field's or the
    /// transcript's, and only the keys that interrupt or move the view still do what they
    /// always do. Anything else is a line being written, which is not an answer.
    pub(super) fn beside_box(&mut self, keymap: &Keymap, key: &KeyEvent) -> Action {
        match keymap.focus(key) {
            Some(action) if holds_through_approval(action) => self.perform(action),
            _ => Action::None,
        }
    }

    fn leaving_key(&mut self, keymap: &Keymap, key: &KeyEvent) -> Action {
        if self.scroll_behind(keymap, key, Context::Picker) {
            return Action::None;
        }
        if let Some(leaving) = &mut self.leaving {
            match leaving.key(keymap, key) {
                Answer::Stay => {}
                Answer::Detach => self.parts(Parting::Detached),
                Answer::Stop => self.quit = true,
                Answer::Cancel => {
                    self.leaving = None;
                    self.restand();
                }
            }
        }
        Action::None
    }

    fn sessions_key(&mut self, keymap: &Keymap, key: &KeyEvent) -> Action {
        let Some(screen) = &mut self.sessions else {
            return Action::None;
        };
        match screen.key(keymap, key) {
            crate::sessions::Outcome::Stay => Action::None,
            crate::sessions::Outcome::Close => {
                self.sessions = None;
                Action::None
            }
            crate::sessions::Outcome::Ask(ask) => Action::Sessions(ask),
            crate::sessions::Outcome::Copy(copying) => Action::Copy(copying),
        }
    }

    fn force_stop_key(&mut self, keymap: &Keymap, key: &KeyEvent) -> Action {
        match keymap.force_stop(key) {
            Some(KeyAction::ForceStopConfirm) if self.force_stop_standing.settled() => {
                self.force_stop = false;
                Action::ForceStop
            }
            // Ending the jobs has to be meant.
            Some(KeyAction::ForceStopConfirm) => Action::None,
            _ => {
                self.force_stop = false;
                Action::None
            }
        }
    }

    /// A key while the answer to a side question is open.
    fn aside_key(&mut self, keymap: &Keymap, key: &KeyEvent) -> Action {
        let Some(open) = &mut self.aside else {
            return Action::None;
        };
        let pending = open.state == crate::aside::State::Pending;
        match open.key(keymap, key) {
            AsideOutcome::Stay => {}
            AsideOutcome::Stop if pending => {
                self.aside = None;
                self.say("Stopped the side question".to_owned());
            }
            AsideOutcome::Close | AsideOutcome::Stop => self.put_aside_away(),
            AsideOutcome::Copy(text) => {
                return Action::Copy(Copying {
                    text,
                    what: "the answer",
                });
            }
            AsideOutcome::Insert(text) => {
                self.put_aside_away();
                self.input.accept_dictation();
                self.input.append_answer(&crate::clipboard::plain(&text).0);
                self.say("The answer is in your prompt. Nothing was sent".to_owned());
            }
            AsideOutcome::Retry(line) => {
                // As if it were typed again, so it waits for what a line would wait for.
                self.aside = None;
                let line = Line::plain(line);
                if !self.waiting.takes() {
                    return self.read_line(line);
                }
                self.waiting.push(line);
            }
        }
        Action::None
    }

    /// A key while an owner question is on screen. The answer is its own field,
    /// so none of the prompt's commands, mentions, or history are reached from it.
    ///
    /// A key typed before the question was there goes on in the line it was typed at, but
    /// for one that refuses or interrupts, which need not wait to be meant.
    fn question_key(&mut self, keymap: &Keymap, key: &KeyEvent) -> Action {
        let standing = self.question.as_ref().map(|question| &question.standing);
        let settled = standing.is_some_and(Standing::settled);
        let refuses = steps::refuses(keymap.question(key));
        if !refuses && !standing.is_some_and(Standing::seen) {
            if self.covers_the_prompt() {
                self.write_beneath(key);
            }
            return Action::None;
        }
        if self.question.as_ref().is_some_and(|it| it.review.is_some()) {
            return self.review_key(keymap, key, settled);
        }
        if self
            .question
            .as_ref()
            .is_some_and(|question| question.reading.is_some())
        {
            return self.reading_key(keymap, key, settled);
        }
        if let Some(action) = self.step_key(keymap, key) {
            return action;
        }
        if let Some(scroll) = keymap.scroll(key, Context::Question)
            && let Some(question) = &mut self.question
            && question.scroll_words(scroll)
        {
            return Action::None;
        }
        if self.scroll_behind(keymap, key, Context::Question) {
            return Action::None;
        }
        let choice = self.question.as_ref().is_some_and(Question::is_choice);
        let context = self
            .question
            .as_ref()
            .is_some_and(|question| question.is_choice() && question.context_focused);
        if choice
            && matches!(key.code, KeyCode::Tab | KeyCode::BackTab)
            && !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            if let Some(question) = &mut self.question
                && !question.look.only_choices
            {
                question.context_focused = !question.context_focused;
            }
            return Action::None;
        }
        if choice
            && !context
            && key.modifiers.is_empty()
            && let KeyCode::Char(pick @ ('j' | 'k')) = key.code
        {
            self.move_question_pick(pick == 'j');
            return Action::None;
        }
        let editing = !choice || context;
        match keymap.question(key) {
            Some(KeyAction::QuestionNewline | KeyAction::Newline) => {
                let one_line = self.question.as_ref().is_some_and(|it| it.look.one_line);
                if editing && !one_line {
                    self.edit_question(|answer| answer.insert("\n"));
                }
                Action::None
            }
            Some(KeyAction::QuestionSubmit) if editing && self.continues_answer() => Action::None,
            Some(KeyAction::QuestionSubmit | KeyAction::SubmitAlternate) => match settled {
                true => self.submit_question(),
                false => Action::None,
            },
            Some(KeyAction::QuestionDecline | KeyAction::Cancel) => self.leave_question(key, false),
            Some(KeyAction::QuestionRefuse) => self.leave_question(key, true),
            Some(KeyAction::Interrupt) => self.interrupt_question(),
            Some(KeyAction::CursorUp) => {
                if choice && !context {
                    self.move_question_pick(false);
                } else if editing {
                    self.edit_question(|answer| {
                        answer.up_line();
                    });
                }
                Action::None
            }
            Some(KeyAction::CursorDown) => {
                if choice && !context {
                    self.move_question_pick(true);
                } else if editing {
                    self.edit_question(|answer| {
                        answer.down_line();
                    });
                }
                Action::None
            }
            Some(action) => {
                if editing {
                    self.edit_question(|answer| {
                        answer.edit_by(action);
                    });
                }
                Action::None
            }
            None => match key.code {
                KeyCode::Char(' ') if choice && !context => {
                    self.toggle_question_choice();
                    Action::None
                }
                _ => {
                    if let Some(ch) = Key::typed(key).filter(|_| editing) {
                        self.edit_question(|answer| answer.insert(ch.encode_utf8(&mut [0; 4])));
                    }
                    Action::None
                }
            },
        }
    }

    /// A key while the question on screen is something to read and to write notes on.
    fn review_key(&mut self, keymap: &Keymap, key: &KeyEvent, settled: bool) -> Action {
        if keymap.question(key) == Some(KeyAction::Interrupt) {
            return self.interrupt_question();
        }
        let question = self.question.as_mut();
        let Some(review) = question.and_then(|question| question.review.as_mut()) else {
            return Action::None;
        };
        match review.key(keymap, key, settled) {
            Came::Stay | Came::Sent(_) => Action::None,
            Came::Open(path) => Action::OpenPicture(path),
            Came::Later(reply) => self.resolve_question(QuestionReply::Reviewed(reply)),
            Came::Answered(reply) => {
                self.after_answer = reply.answer.as_deref().and_then(|id| review.then(id));
                self.resolve_question(QuestionReply::Reviewed(reply))
            }
        }
    }

    /// A key while the question on screen has a page.
    fn reading_key(&mut self, keymap: &Keymap, key: &KeyEvent, settled: bool) -> Action {
        match keymap.question(key) {
            Some(KeyAction::QuestionSubmit | KeyAction::SubmitAlternate) => {
                return match settled {
                    true => self.submit_reading(),
                    false => Action::None,
                };
            }
            Some(KeyAction::QuestionDecline | KeyAction::Cancel) => {
                return self.leave_question(key, false);
            }
            Some(KeyAction::Interrupt) => return self.interrupt_question(),
            _ => {
                let question = self.question.as_ref();
                if let Some(reading) = question.and_then(|question| question.reading.as_ref()) {
                    reading.key(keymap, key);
                }
            }
        }
        Action::None
    }

    fn submit_reading(&mut self) -> Action {
        if let Some(question) = &mut self.question
            && let Some(reading) = &question.reading
        {
            question.pick = reading.pick();
        }
        self.submit_question()
    }

    fn move_question_pick(&mut self, down: bool) {
        let Some(question) = &mut self.question else {
            return;
        };
        question.pick = wrapped(question.pick, question.choices.len(), down);
    }

    fn toggle_question_choice(&mut self) {
        let Some(question) = &mut self.question else {
            return;
        };
        if !question.multiple {
            return;
        }
        if let Some(selected) = question.selected.get_mut(question.pick) {
            *selected = !*selected;
            question.blank = false;
        }
    }

    fn edit_question(&mut self, edit: impl FnOnce(&mut Input)) {
        let Some(question) = &mut self.question else {
            return;
        };
        if question.is_choice() {
            if question.context_focused {
                edit(&mut question.context);
            }
        } else {
            edit(&mut question.answer);
            question.blank = false;
        }
    }

    /// Break the line of the answer behind a `\`, in an answer that can have several.
    fn continues_answer(&mut self) -> bool {
        let mut broke = false;
        if self.question.as_ref().is_some_and(|it| !it.look.one_line) {
            self.edit_question(|answer| broke = answer.continues());
        }
        broke
    }

    fn submit_question(&mut self) -> Action {
        let Some(question) = &mut self.question else {
            return Action::None;
        };
        if question.in_summary() {
            return match question.replies() {
                Some(replies) => self.resolve_question(replies),
                None => Action::None,
            };
        }
        let Some(reply) = question.reply() else {
            return Action::None;
        };
        if question.several.is_none() {
            return self.resolve_question(reply);
        }
        question.taken = Some(reply);
        let next = question.step() + 1;
        self.go_to_step(next);
        Action::None
    }

    /// End the question without an answer. One that waits is only closed, unless the person
    /// `refuses` it.
    fn leave_question(&mut self, key: &KeyEvent, refuses: bool) -> Action {
        let waits = self.question.as_ref().is_some_and(|it| it.later);
        match (waits, refuses) {
            (true, false) => self.close_later(),
            (false, true) => {}
            _ if self.asks_twice(key) => {}
            _ => return self.resolve_question(QuestionReply::Declined),
        }
        Action::None
    }

    /// Stop the turn, which takes its question with it. What an agent asks is no reason to stop
    /// the turn of the session above it, so only the agent's command is stopped.
    fn interrupt_question(&mut self) -> Action {
        if self.question.as_ref().is_some_and(|it| it.agent.is_some()) {
            return self.resolve_question(QuestionReply::Cancelled);
        }
        if self.status.busy() {
            self.status = Status::Stopping;
            return Action::Interrupt;
        }
        if self.question.as_ref().is_some_and(|it| it.later) {
            self.close_later();
        }
        Action::None
    }

    /// Resolve the question on screen locally and bring the next one forward.
    fn resolve_question(&mut self, reply: QuestionReply) -> Action {
        let Some(question) = self.question.take() else {
            return Action::None;
        };
        if question.agent.is_some() {
            self.following = question.call_id;
        }
        self.show_next_question();
        Action::ResolveQuestion(question.id, reply)
    }

    /// The keys of the approval box, which takes the place of the field.
    fn answer(&mut self, action: KeyAction) -> Action {
        let Some(approval) = &mut self.approval else {
            return Action::None;
        };
        // Only the choices that were drawn can be moved to or taken.
        let count = approval.decisions.len().min(approval.shown.get()).max(1);
        let step = approval.viewport().saturating_sub(1).max(1) as isize;
        let decision = match action {
            KeyAction::ApprovalPageUp => {
                approval.scroll_by(-step);
                return Action::None;
            }
            KeyAction::ApprovalPageDown => {
                approval.scroll_by(step);
                return Action::None;
            }
            // Letters and space are what a line is typed with, so no binding can
            // give one to the box (`keybinds.json` refuses it).
            KeyAction::ApprovalNext if approval.standing.seen() => {
                approval.pick = wrapped(approval.pick, count, true);
                return Action::None;
            }
            KeyAction::ApprovalPrevious if approval.standing.seen() => {
                approval.pick = wrapped(approval.pick, count, false);
                return Action::None;
            }
            KeyAction::ApprovalChoose if approval.standing.settled() => {
                approval.decisions[approval.pick.min(count - 1)]
            }
            KeyAction::ApprovalDeny => ApprovalDecision::Deny,
            _ => return Action::None,
        };
        let id = approval.id.clone();
        self.approval = None;
        self.restand();
        self.show_next_question();
        Action::Resolve(id, decision)
    }

    /// The list the field's line opens, read from the line rather than kept beside
    /// it.
    ///
    /// Nothing to rebuild and nothing to rebuild it from: the field can be written
    /// by a key, a paste, a picker, a history walk or an answer taken back, and a
    /// list held in a field would have to be told about every one of them. Reading
    /// it here means the rows on the screen are the rows for the text on the
    /// screen, whichever path put the text there.
    pub(crate) fn list(&self) -> Option<Menu> {
        if let Some(menu) = self.spells() {
            return Some(menu);
        }
        // Nothing is typed in NORMAL, whose keys the list would compete with.
        if self.unlisted || self.input.normal() == Some(true) || self.recalling().is_some() {
            return None;
        }
        let most = usize::from(self.look.max_completions);
        let most = match self.screen_height {
            0 => most,
            height => most.min(usize::from(height.saturating_sub(AROUND_LIST)).max(1)),
        };
        if self.look.max_completions == 0 {
            return None;
        }
        let (text, cursor) = (self.input.text(), self.input.cursor());
        // Ahead of the others, because a title can have a word that looks like another name.
        let menu = Menu::sessions(&self.others, text, cursor)
            .or_else(|| Menu::of(&self.candidates, &self.files, &self.numbers, text, cursor))
            .or_else(|| Menu::arguments(&self.offered, self.input.text()))?;
        // A word read from the text can run into a placeholder, which is one
        // character: what a row replaces stops at its edge.
        let mut menu = menu.of_at_most(most);
        menu.range = self.input.outside(menu.range.clone());
        if menu.source == Source::Commands && self.surfaces.is_none() {
            menu.rows.retain(|row| row.name != crate::commands::DETACH);
        }
        menu.say_who_works(&self.working);
        menu.turn();
        let anchor = menu.range.start;
        // A pasted slash or `@` names nothing: it is text, and offers nothing.
        if !self.input.typed_at(anchor) || self.closed == Some((self.input.edits(), anchor)) {
            return None;
        }
        let (picked, first) = match self.walk {
            Some((at, from, picked, first)) if at == self.input.edits() && from == anchor => {
                menu.marked = true;
                (picked, first)
            }
            _ => (0, 0),
        };
        Some(menu.at(picked, first))
    }

    /// Whether the list on the screen says that GitHub is being asked.
    fn numbers_fetch(&self) -> bool {
        let named = crate::menu::number_at(self.input.text(), self.input.cursor());
        named.is_some_and(|named| self.numbers.reading(&named.query))
            && self.list().is_some_and(|menu| menu.fetches())
    }

    /// The command and its arguments as typed, for the surface to ask the
    /// command about. A pasted line names no command.
    pub(crate) fn completing(&self) -> Option<(&str, &str)> {
        crate::menu::arguments_of(self.input.text())
            .filter(|_| self.look.max_completions > 0 && self.input.typed_at(0))
    }

    /// Whether a row of the list has been moved to since the line last changed.
    fn walked(&self) -> bool {
        self.walk.is_some_and(|(at, ..)| at == self.input.edits())
    }

    /// Move the list's pick one row, keeping the window around it.
    fn step(&mut self, down: bool) {
        let Some(menu) = self.list() else {
            return;
        };
        let mut window = crate::list::Window {
            picked: menu.picked,
            first: menu.first,
        };
        // With no row marked yet, the first one down is the first there is.
        if menu.marked || !down {
            window.step(menu.rows.len(), menu.height(), down);
        }
        self.walk = Some((
            self.input.edits(),
            menu.range.start,
            window.picked,
            window.first,
        ));
    }

    /// Take the row the list has picked: a command's name and the space its
    /// arguments start after, or a name put where the mention was. The list is done with it,
    /// except for a directory, which is a place to go on from.
    fn complete(&mut self) {
        let Some(menu) = self.list() else {
            return;
        };
        if menu.word().is_some() {
            return self.spell(&menu);
        }
        if menu
            .picked()
            .is_some_and(|row| row.kind == Kind::Everywhere)
        {
            self.others.look_everywhere(menu.range.start);
            self.walk = None;
            return;
        }
        let Some(done) = menu.completed(self.input.text()) else {
            return;
        };
        self.input.replace_range(done.range, &done.text);
        if menu.picked().is_some_and(|row| row.kind == Kind::Dir) {
            return;
        }
        // The space that follows a name is there already in the middle of a line.
        if self.input.text()[self.input.cursor()..].starts_with(' ') {
            self.input.right();
        }
        if let Some(open) = self.list() {
            self.closed = Some((self.input.edits(), open.range.start));
        }
    }

    /// Take the row the list has picked and leave the line as it is to be sent: a command
    /// that is named in full already, by whichever of its names, stays as it is typed.
    fn finish(&mut self, menu: &Menu) {
        let typed = menu.source == Source::Commands && menu.picked == 0 && menu.is_whole();
        if typed {
            return;
        }
        self.complete();
        // No arguments follow the name of a command that runs now.
        let named = self.input.text().trim_end().len();
        if named < self.input.text().len() {
            self.input.replace_range(named..self.input.text().len(), "");
        }
    }

    /// What a key of the field or the transcript does, once nothing in front of
    /// them has taken it.
    pub(crate) fn route(&mut self, keymap: &Keymap, key: &KeyEvent) -> Action {
        if self.browses() {
            return self.browse_key(keymap, key);
        }
        if self.recalling().is_some() {
            self.recall_prompts_key(keymap, key);
            return Action::None;
        }
        let Some(key) = &self.vim_key(keymap, key, Field::Prompt) else {
            return Action::None;
        };
        // The list is in front of the field, so it takes the keys that move through
        // it and the keys that take a row first. Closing it comes before the
        // interrupt `Esc` would otherwise be: closing a list is not how a turn is
        // stopped. A list with nothing to move through takes nothing but that, and
        // the arrows walk the line's history instead.
        if let Some(menu) = self.list() {
            let rows = !menu.rows.is_empty();
            match keymap.completion(key) {
                Some(KeyAction::CompletionClose) => {
                    self.closed = Some((self.input.edits(), menu.range.start));
                    return Action::None;
                }
                Some(KeyAction::CompletionPrevious) if rows => {
                    self.step(false);
                    return Action::None;
                }
                // With one row there is nowhere to go, and `Tab` is how a name is finished.
                Some(KeyAction::CompletionNext)
                    if menu.rows.len() == 1 && key.code == KeyCode::Tab =>
                {
                    self.complete();
                    return Action::None;
                }
                Some(KeyAction::CompletionNext) if rows => {
                    self.step(true);
                    return Action::None;
                }
                // A command's arguments may be what was meant as typed, so the
                // key that sends a line sends it until a row has been moved to.
                Some(KeyAction::Complete) if rows => {
                    let sends = keymap.focus(key) == Some(KeyAction::Submit);
                    let as_typed = menu.source == Source::Arguments && !self.walked() && sends;
                    match sends && menu.finishes() {
                        _ if as_typed => {}
                        true => self.finish(&menu),
                        false => {
                            self.complete();
                            return Action::None;
                        }
                    }
                }
                _ => {}
            }
        }
        match keymap.focus(key) {
            // What the line is to carry is not known yet, so the key waits.
            Some(action) if self.waits_for_a_file(action) => Action::None,
            Some(action) => self.press(action),
            None => {
                self.type_key(key);
                Action::None
            }
        }
    }

    /// Do what a key of the prompt is bound to, for the message that is open in it when one
    /// is.
    fn press(&mut self, action: KeyAction) -> Action {
        // The answer to an ask is written in the same field, and is no message.
        let editing = self.editing.is_some() && self.modal.is_none();
        match action {
            KeyAction::Submit if self.input.continues() => {
                self.input.settle();
                Action::None
            }
            KeyAction::Submit if editing => self.submit_edit(false),
            KeyAction::SubmitAlternate if editing => self.submit_edit(true),
            KeyAction::Interrupt | KeyAction::Cancel if editing => self.leave_edit(),
            action => self.perform(action),
        }
    }

    /// Type a key no binding claims, if it types anything: a control character is never
    /// text, and `Ctrl+J` reaching no action is how a mistyped key cannot hand a
    /// half-written line to the model.
    fn type_key(&mut self, key: &KeyEvent) {
        self.input.type_key(key);
    }

    /// Do what a key of the field or the transcript is bound to.
    fn perform(&mut self, action: KeyAction) -> Action {
        if self.running && matches!(action, KeyAction::Interrupt | KeyAction::Cancel) {
            return self.stop_command(action);
        }
        let asked = self.do_key(action);
        self.input.settle();
        asked
    }

    /// Scroll the transcript with a key that does, under a box that has nothing of its own to
    /// scroll and answers the keys of `own`. Says whether it was one.
    pub(super) fn scroll_behind(&mut self, keymap: &Keymap, key: &KeyEvent, own: Context) -> bool {
        let scrolls = keymap.scroll(key, own).is_some();
        if scrolls && let Some(action) = keymap.focus(key) {
            self.perform(action);
        }
        scrolls
    }

    /// `Esc` or `Ctrl+C` while a command runs: it is what is stopped when that is possible.
    /// Otherwise the key does what it always does, and none of what waits behind the
    /// command goes.
    fn stop_command(&mut self, key: KeyAction) -> Action {
        if std::mem::take(&mut self.cancellable) || self.placing.take().is_some() {
            return Action::Cancel;
        }
        let asked = self.do_key(key);
        // After the key, which clears the draft that the lines come back to.
        let why = match asked {
            Action::Quit => "you asked to quit",
            _ => "you asked to stop",
        };
        match self.running {
            // It can put another session up, where this is said again.
            true => self.by_command(|app| app.give_back_because(None, why)),
            false => self.give_back_because(None, why),
        }
        asked
    }

    fn do_key(&mut self, action: KeyAction) -> Action {
        self.tips.pressed(action);
        match action {
            KeyAction::Newline => self.input.break_line(),
            // The alternate submit: with a turn running, the other of steering and
            // queueing than the setting chose. `Ctrl` is only distinguishable on a
            // terminal that reports the modifier, which is why `Alt` does it too: it
            // reaches the surface as an escape and an Enter on terminals that cannot
            // tell Ctrl+Enter from Enter, and a terminal that can still sends it.
            KeyAction::SubmitAlternate => return self.submit(true),
            KeyAction::Submit => return self.submit(false),
            KeyAction::CursorUp if self.input.on_first_line() => {
                // The draft is kept whole, so coming back to it brings back what a
                // placeholder stood for rather than the placeholder's label.
                let starting = !self.history.walking();
                let draft = self.input.draft();
                if let Some(previous) = self.history.previous(&draft.text) {
                    if starting {
                        self.unsent = Some(draft);
                    }
                    self.input.replace(previous);
                }
            }
            KeyAction::CursorDown if self.input.on_last_line() => {
                if let Some(next) = self.history.next() {
                    // Back at the draft the walk began from: it returns with what was
                    // pasted into it still marked as pasted, because text that was
                    // not typed is not a command or a mention for walking away from
                    // it. A prompt recalled from the history is plain text.
                    // Kept until the walk gets there: one that turns round goes on needing it.
                    let arrived = !self.history.walking();
                    match self.unsent.take_if(|draft| arrived && draft.text == next) {
                        Some(draft) => self.input.restore(draft),
                        None => self.input.replace(next),
                    }
                }
            }
            KeyAction::CursorUp => {
                self.input.up_line();
            }
            KeyAction::CursorDown => {
                self.input.down_line();
            }
            KeyAction::CursorLeft => {
                self.input.left();
            }
            KeyAction::CursorRight => {
                self.input.right();
            }
            KeyAction::WordLeft => {
                self.input.word_left();
            }
            KeyAction::WordRight => {
                self.input.word_right();
            }
            KeyAction::LineStart => {
                self.input.line_start();
            }
            KeyAction::LineEnd => {
                self.input.line_end();
            }
            KeyAction::DeleteBackward => {
                self.input.backspace();
            }
            KeyAction::DeleteForward => {
                self.input.delete();
            }
            KeyAction::DeleteWord => {
                self.input.delete_word();
            }
            KeyAction::DeleteToEnd => {
                self.input.delete_to_end();
            }
            KeyAction::Undo => {
                self.input.undo_edit();
            }
            KeyAction::Suspend => return Action::Suspend,
            // The editor is the key `End` is not: the end of a line has `End`, and
            // writing a long prompt somewhere with room is what this key is for.
            KeyAction::Edit => return self.edit(),
            KeyAction::AttachClipboard => self.attach_clipboard(),
            KeyAction::CyclePermissions => return Action::CyclePermissions,
            KeyAction::Dictate => return Action::Dictate,
            KeyAction::Sessions => return Action::ShowSessions,
            KeyAction::SearchPrompts => self.recall_prompts(),
            KeyAction::Spelling => self.show_spelling(),
            KeyAction::AnswerAgent => {
                if self.agents_asking() == 0 && self.later.is_empty() {
                    return Action::OpenWaiting;
                }
                self.take_agents();
            }
            KeyAction::EditFirstQueued => return self.ask_queue(Ask::Edit(End::First)),
            KeyAction::EditLastQueued => return self.ask_queue(Ask::Edit(End::Last)),
            KeyAction::ClearQueue => return self.ask_queue(Ask::Clear),
            KeyAction::Interrupt => return self.interrupt(),
            KeyAction::Cancel if self.status.busy() => return self.interrupt(),
            KeyAction::Cancel if self.background_jobs > 0 => {
                self.force_stop = true;
                self.force_stop_standing = Standing::default();
            }
            KeyAction::Cancel => self.collapse(),
            KeyAction::Browse => self.begins_browsing(),
            // Scrolling, in the three steps a reader reaches for: a page for the
            // whole screen, half of one for the arrow with a shift, and a single
            // row for the same gesture with a control. A hand on the vim keys pages
            // the same way the hand on the arrows does, so a reader watching a turn
            // run can read while writing.
            KeyAction::ScrollHalfPageUp => {
                self.scroll_by(true, self.half());
            }
            KeyAction::ScrollHalfPageDown => {
                self.scroll_by(false, self.half());
            }
            KeyAction::ScrollLineUp => {
                self.scroll_by(true, 1);
            }
            KeyAction::ScrollLineDown => {
                self.scroll_by(false, 1);
            }
            // The draw leaves the row it settled on in `scroll`, so paging up counts
            // from the row the reader is on: rows appended below do not move what
            // they were reading.
            KeyAction::PageUp => {
                self.scroll_by(true, self.viewport.max(1));
            }
            KeyAction::PageDown => {
                self.scroll_by(false, self.viewport.max(1));
            }
            KeyAction::Top => self.go_to_first(),
            KeyAction::Follow => self.resume(),
            // The keys of the list, a box, an approval request, and a floated answer
            // are read where they have the keyboard. Named one by one so that an
            // action added to the field or the transcript without a handler does
            // not compile.
            KeyAction::CompletionPrevious
            | KeyAction::CompletionNext
            | KeyAction::Complete
            | KeyAction::CompletionClose
            | KeyAction::PickerPrevious
            | KeyAction::PickerNext
            | KeyAction::PickerChoose
            | KeyAction::PickerCancel
            | KeyAction::ApprovalPrevious
            | KeyAction::ApprovalNext
            | KeyAction::ApprovalPageUp
            | KeyAction::ApprovalPageDown
            | KeyAction::ApprovalChoose
            | KeyAction::ApprovalDeny
            | KeyAction::AsideCancel
            | KeyAction::AsideStop
            | KeyAction::AsideClose
            | KeyAction::AsideCopy
            | KeyAction::AsideInsert
            | KeyAction::AsideRetry
            | KeyAction::AsideScrollUp
            | KeyAction::AsideScrollDown
            | KeyAction::AsidePageUp
            | KeyAction::AsidePageDown
            | KeyAction::AsideTop
            | KeyAction::AsideBottom
            | KeyAction::BrowsePrevious
            | KeyAction::BrowseNext
            | KeyAction::BrowsePreviousMessage
            | KeyAction::BrowseNextMessage
            | KeyAction::BrowseToggle
            | KeyAction::BrowseOpen
            | KeyAction::BrowseClose
            | KeyAction::BrowseCopy
            | KeyAction::BrowseFind
            | KeyAction::BrowseNextMatch
            | KeyAction::BrowsePreviousMatch
            | KeyAction::BrowseBack
            | KeyAction::QuestionSubmit
            | KeyAction::QuestionNewline
            | KeyAction::QuestionDecline
            | KeyAction::QuestionRefuse
            | KeyAction::ForceStopConfirm
            | KeyAction::ForceStopCancel
            | KeyAction::AgentsPrevious
            | KeyAction::AgentsNext
            | KeyAction::AgentsOpen
            | KeyAction::AgentsStop
            | KeyAction::AgentsClose
            | KeyAction::DiffPrevious
            | KeyAction::DiffNext
            | KeyAction::DiffOpen
            | KeyAction::DiffNextView
            | KeyAction::DiffPreviousView
            | KeyAction::DiffPreviousFile
            | KeyAction::DiffNextFile
            | KeyAction::DiffPreviousChange
            | KeyAction::DiffNextChange
            | KeyAction::DiffFind
            | KeyAction::DiffSelect
            | KeyAction::DiffComment
            | KeyAction::DiffSend
            | KeyAction::DiffEdit
            | KeyAction::DiffInspect
            | KeyAction::DiffRefresh
            | KeyAction::DiffClose
            | KeyAction::CostPrevious
            | KeyAction::CostNext
            | KeyAction::CostOpen
            | KeyAction::CostNextView
            | KeyAction::CostPreviousView
            | KeyAction::CostClose
            | KeyAction::UsagePrevious
            | KeyAction::UsageNext
            | KeyAction::UsageOpen
            | KeyAction::UsageNextScope
            | KeyAction::UsagePreviousScope
            | KeyAction::UsageShorter
            | KeyAction::UsageLonger
            | KeyAction::UsageClose
            | KeyAction::SessionsPrevious
            | KeyAction::SessionsNext
            | KeyAction::SessionsOpen
            | KeyAction::SessionsSearch
            | KeyAction::SessionsPreview
            | KeyAction::SessionsNew
            | KeyAction::SessionsScope
            | KeyAction::SessionsStop
            | KeyAction::SessionsKeep
            | KeyAction::SessionsExport
            | KeyAction::SessionsArchive
            | KeyAction::SessionsDelete
            | KeyAction::SessionsMore
            | KeyAction::SessionsClose => {}
        }
        Action::None
    }

    /// Leave the session, which goes on for the reason `parting`.
    pub(crate) fn parts(&mut self, parting: Parting) {
        self.leaving = None;
        self.parting = parting;
    }

    /// Whether `event` is the key that interrupts, whatever that would do now.
    pub(crate) fn interrupts(&self, event: &crossterm::event::Event) -> bool {
        matches!(event, crossterm::event::Event::Key(key)
            if self.keymap.focus(key) == Some(KeyAction::Interrupt))
    }

    /// What ctrl-c does, which depends on what is happening.
    ///
    /// A busy session is interrupted, a line with text in it goes to the history, and
    /// otherwise a second press soon after leaves, since the first may have been one too
    /// many for a line. `/quit` is the other way to say it: what is still going behind an
    /// idle prompt is asked about there.
    pub(crate) fn interrupt(&mut self) -> Action {
        if self.status.busy() {
            self.status = Status::Stopping;
            return Action::Interrupt;
        }
        if self.input.is_empty() {
            if self.is_about_to_leave() {
                return Action::Quit;
            }
            self.leaves_since = Some(Instant::now());
            self.say("Press Ctrl+C again to quit".to_owned());
            return Action::None;
        }
        // The walk that put a prompt in the line goes with it: a draft left behind would
        // come back on the next Down, and Up would recall from a place in the history this
        // prompt no longer marks. What was written is the first thing that Up brings back.
        let dropped = self.input.take_draft().words();
        self.history.reset();
        self.recall(&dropped);
        Action::None
    }

    /// Whether the key that leaves was pressed a moment ago.
    pub(crate) fn is_about_to_leave(&self) -> bool {
        self.leaves_since
            .is_some_and(|since| since.elapsed() < AGAIN)
    }

    /// Close every block that is open, which is what escape does.
    fn collapse(&mut self) {
        self.closes_all();
        let mut closed = Arc::make_mut(&mut self.open).clear();
        for (at, block) in self.blocks.numbered_mut() {
            if let Block::Tool(Tool { expanded, .. }) | Block::Report { expanded, .. } = block
                && std::mem::take(expanded)
            {
                closed.push(at);
            }
        }
        if !closed.is_empty() {
            for at in closed {
                self.touch(at);
            }
            self.refresh_frozen();
        }
    }
}

/// Where the surface was started, with the home directory folded to `~`.
///
/// The title row is the only place the surface says which checkout it is looking
/// at, and a home path spends a third of a narrow terminal saying nothing.
fn cwd() -> String {
    match std::env::current_dir() {
        Ok(path) => shorten(&path),
        Err(_) => ".".to_owned(),
    }
}

/// Whether `folder` is the one that a chat has for itself.
fn is_chat(folder: &Path) -> bool {
    folder
        .parent()
        .is_some_and(|chats| chats.ends_with(CHATS_DIR))
}

/// A path as the title row shows it, with the home directory as `~`. A name in it may
/// come from a repository, so nothing in it can reorder the row or drive the terminal.
///
/// The folder of a chat is named after its session, which says nothing.
pub(crate) fn shorten(path: &Path) -> String {
    shorten_in(path, servo_agent_plugin_sdk::home_dir().as_deref())
}

/// [`shorten`] for a path of `machine`, when it is one of another machine.
pub(crate) fn shorten_on(path: &Path, machine: Option<&Machine>) -> String {
    match machine {
        Some(machine) => shorten_in(path, machine.home.as_deref()),
        None => shorten(path),
    }
}

/// [`shorten`] for a path of whoever has the folder `home`.
fn shorten_in(path: &Path, home: Option<&Path>) -> String {
    if is_chat(path) {
        return "Chat".to_owned();
    }
    display_safe(&servo_agent_plugin_sdk::shown_path(path, home)).into_owned()
}

/// The branch the working tree the surface was started in is on.
///
/// Read out of the git directory rather than by running git: the first frame is
/// drawn before anything else can be waited on, and `HEAD` already says it. A
/// worktree's `.git` is a file naming the directory the branch is recorded in,
/// and a checkout without a branch — a detached head — has none to show.
fn branch() -> Option<String> {
    branch_at(&std::env::current_dir().ok()?)
}

/// The branch the working tree at `dir` is on, when it is a checkout. The repository
/// names it, so it is cleaned as the directory beside it is.
fn branch_at(dir: &Path) -> Option<String> {
    if is_chat(dir) {
        return None;
    }
    for at in dir.ancestors() {
        let dot = at.join(".git");
        let head = if dot.is_dir() {
            dot.join("HEAD")
        } else if dot.is_file() {
            let pointer = std::fs::read_to_string(&dot).ok()?;
            let named = pointer.strip_prefix("gitdir:")?.trim();
            at.join(named).join("HEAD")
        } else {
            continue;
        };
        let Ok(head) = std::fs::read_to_string(head) else {
            continue;
        };
        return head
            .trim()
            .strip_prefix("ref: refs/heads/")
            .map(|branch| display_safe(branch).into_owned());
    }
    None
}

/// Whether `text` begins with core's omission note.
///
/// When a result does not fit inline, `core` keeps a note in the log's place of
/// it -- `[… N lines / M bytes omitted; full output: ...]`. The note is a row of
/// its own, so a first line that is one means the inline text starts with what
/// `core` left out rather than with the output: a single line past the budget
/// leaves the note and the preserved tail, not a first line to preview.
fn is_omission(text: &str) -> bool {
    let Some(line) = text.lines().next() else {
        return false;
    };
    let line = line.trim();
    line.starts_with("[… ") && line.ends_with(']') && line.contains(" omitted")
}

/// The end of a file, at most `max` bytes, cut at a line break, and whether that
/// end is the whole file rather than the part after a read that started mid-file.
///
/// Reading it is best effort: the file belongs to the executor, and a block that
/// cannot read one keeps the tail it already had.
fn read_tail(path: &str, max: u64) -> Option<(String, bool)> {
    use std::io::{Read, Seek, SeekFrom};

    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let from = len.saturating_sub(max);
    // A read that starts mid-file usually starts mid-line, but a window that
    // happens to begin right after a break starts on a whole one, and that line is
    // the oldest one there is room for.
    let whole = from == 0 || starts_a_line(&mut file, from);
    file.seek(SeekFrom::Start(from)).ok()?;
    let mut bytes = Vec::new();
    file.take(max).read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    // The rest of the buffer is what expansion is for and must not be cut back to
    // a preview.
    Some(if from == 0 {
        (text, true)
    } else {
        (whole_lines(&text, max as usize, whole), false)
    })
}

/// The first logical line of `text`, at most `TAIL` bytes.
///
/// The line a collapsed block draws has to stay bounded even when a result held
/// one very long line inline.
fn head(text: &str) -> String {
    let line = text.lines().next().unwrap_or("");
    let mut cut = TAIL.min(line.len());
    while cut > 0 && !line.is_char_boundary(cut) {
        cut -= 1;
    }
    line[..cut].to_owned()
}

/// The first logical line of a file, at most `max` bytes.
///
/// Best effort like [`read_tail`]: a collapsed block that cannot read the
/// capture keeps the head it already has.
fn read_head(path: &str, max: usize) -> Option<String> {
    use std::io::Read;

    let file = std::fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(max as u64).read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    Some(head(&text))
}

/// Whether the byte before `at` ends a line, so a read that starts at `at` starts
/// on a whole one.
///
/// Best effort like the read itself: a byte that cannot be looked at is treated as
/// a partial line, which is what the read would have assumed anyway.
fn starts_a_line(file: &mut std::fs::File, at: u64) -> bool {
    use std::io::{Read, Seek, SeekFrom};

    let mut byte = [0u8; 1];
    if file.seek(SeekFrom::Start(at - 1)).is_err() || file.read_exact(&mut byte).is_err() {
        return false;
    }
    byte[0] == b'\n'
}

/// A duration in whole milliseconds, which is the unit both clocks are drawn in.
fn millis(duration: Duration) -> u64 {
    duration.as_millis() as u64
}

/// `text` from its first whole line, keeping at most `max` bytes.
///
/// The read this finishes started mid-file, so its first line is a partial one and
/// is dropped — unless the read happened to start on a line break, or dropping it
/// would leave nothing, which is what a read of one long line looks like.
fn whole_lines(text: &str, max: usize, starts_whole: bool) -> String {
    let body = match text.split_once('\n') {
        Some((_, rest)) if !rest.is_empty() && !starts_whole => rest,
        _ => text,
    };
    let cut = boundary(body, body.len().saturating_sub(max));
    body[cut..].to_owned()
}

/// The last `TAIL` bytes of `text`, cut at a line break where there is one.
fn tail(text: &str) -> String {
    if text.len() <= TAIL {
        return text.to_owned();
    }
    let cut = boundary(text, text.len() - TAIL);
    // A window that begins right after a line break already begins on a whole
    // line: skipping to the next one would drop a line it had room for.
    if text[..cut].ends_with('\n') {
        return text[cut..].to_owned();
    }
    let ahead = text[cut..].find('\n').map_or(cut, |at| cut + at + 1);
    // Only once past the break when something follows it: a window that ends on
    // its own last line break would otherwise show nothing at all.
    if ahead < text.len() {
        text[ahead..].to_owned()
    } else {
        text[cut..].to_owned()
    }
}

/// `at`, moved forward to a character boundary.
///
/// A cut counted in bytes can land inside a character: 1,500 of them are 4,500
/// bytes, and there is no such thing as the 404th byte of one.
fn boundary(text: &str, at: usize) -> usize {
    let mut at = at.min(text.len());
    while at < text.len() && !text.is_char_boundary(at) {
        at += 1;
    }
    at
}

/// The modifier a modifier key holds down, none for the ones a binding cannot name.
fn modifier_of(code: ModifierKeyCode) -> KeyModifiers {
    match code {
        ModifierKeyCode::LeftControl | ModifierKeyCode::RightControl => KeyModifiers::CONTROL,
        ModifierKeyCode::LeftAlt | ModifierKeyCode::RightAlt => KeyModifiers::ALT,
        ModifierKeyCode::LeftShift | ModifierKeyCode::RightShift => KeyModifiers::SHIFT,
        _ => KeyModifiers::NONE,
    }
}

/// Whether `code` is a key of one of the `watched` modifiers.
fn watches(code: ModifierKeyCode, watched: KeyModifiers) -> bool {
    let held = modifier_of(code);
    !held.is_empty() && watched.contains(held)
}

/// The choice after `pick` of `count`, or the one before it, going round at either end.
pub(crate) fn wrapped(pick: usize, count: usize, down: bool) -> usize {
    match (count, down) {
        (0, _) => 0,
        (_, true) => (pick + 1) % count,
        (_, false) => (pick + count - 1) % count,
    }
}

/// The actions of the field and the transcript that still work while an approval
/// request is up: the interrupt, every way of moving the view, and the ends of the
/// line, which move nothing on screen.
fn holds_through_approval(action: KeyAction) -> bool {
    action.context() == Context::Transcript
        || matches!(
            action,
            KeyAction::Interrupt | KeyAction::LineStart | KeyAction::LineEnd
        )
}

mod agent_steps;
mod aim;
pub(crate) mod attaching;
mod blocks;
mod browse;
pub(crate) mod clicking;
mod conversation;
pub(crate) mod editing;
pub(crate) mod grant;
pub(crate) mod hovering;
pub(crate) mod modal;
mod older;
mod open;
pub(crate) use aim::Aimed;
pub(crate) use browse::{Browse, Reveal, Stood};
#[cfg(test)]
pub(crate) use older::log;
pub(crate) use older::{Above, LONG_PAGE, PAGE, Reading};
pub(crate) use open::{Opened, Spot};
mod later;
pub(crate) mod permission;
pub(crate) mod proofing;
mod queue;
pub(crate) mod recall;
mod reviewing;
pub(crate) mod steps;
pub(crate) mod vim;
mod widgets;

use vim::Field;

#[cfg(test)]
mod tests;
