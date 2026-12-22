//! What the surface is showing, and what a keypress does to it.
//!
//! The state is the transcript as blocks, the line being typed, and one status.
//! Events from the session fold into it; keypresses ask it for an action. Drawing
//! is [`crate::view`]'s business and the terminal is [`crate::terminal`]'s, so
//! everything here can be tested without either.

use crossterm::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyModifiers, ModifierKeyCode, MouseEvent, MouseEventKind,
};
use servo_agent_sdk::display_safe;
use servo_agent_sdk::{
    ApprovalDecision, ApprovalId, AssistantBlock, CallId, ContentPart, Escalation, Event,
    EventPayload, InvocationId, NetworkGrant, QuestionId, QuestionReply, ReapOutcome,
    StartupQuestion, ToolCallDelta, TransientPayload, TurnId, TurnReason, Usage, WakeTrigger,
};
use servo_agent_sdk::{
    CommandLevel, Delivery, StreamItem, SubmitWhileRunning, TranscriptVerbosity, TurnOutcome,
};
use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::compose::ComposingCall;
use crate::files::Index;
use crate::history::History;
use crate::input::{Draft, Input};
use crate::keymap::{Context, KeyAction, Keymap};
use crate::mention::{self, Mentioned};
use crate::menu::{Candidate, Menu};
use crate::view::WEDGE;
use servo_agent_sdk::palette::Palette;

/// How much of a running command's output is kept to draw.
///
/// A command can print megabytes and the terminal shows a screenful; what is kept
/// is the tail, and the file the rest went to is what expansion reads.
/// How many ticks of the surface one turn of the spinner takes.
///
/// Four: the surface ticks every 33ms, and a mark that turned faster than about
/// 130ms would be motion without a shape.
const SPIN_EVERY: u64 = 4;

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
const WHEEL: usize = 2;

/// What kind of thing a note is, which is what its mark says.
///
/// The mark names the kind and the tone says how much it matters, so neither has
/// to be inferred from the words: `~` is the machine talking about itself, `?` is
/// the surface waiting on the person, and `!` is a problem — amber while the
/// surface carried on, red when it did not.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum NoteKind {
    /// The machine saying what it did to itself: a session started, a leftover
    /// command stopped. True, and not news.
    Remark,
    /// The surface is asking, and will not go on without an answer.
    Question,
    /// Something to look twice at, where the surface carried on regardless.
    Warning,
    /// The harness activated itself, such as when a background job settled.
    Wake,
}

/// The kind of file a turn carried, which is the word the transcript draws for it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum AttachmentKind {
    Image,
    Pdf,
    /// A document of a kind the surface has no word for. The log can hold one
    /// that a later build wrote, and it is drawn as what it is rather than
    /// passed off as a PDF.
    Document,
}

/// A file a person's message carried, as the transcript names it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Attachment {
    pub(crate) kind: AttachmentKind,
    /// What the log called it, usually the file name. An image may have none.
    pub(crate) name: Option<String>,
}

impl Attachment {
    /// The attachment a part of a message is, when it is one.
    fn of(part: &ContentPart) -> Option<Self> {
        match part {
            ContentPart::Image { name, .. } => Some(Self {
                kind: AttachmentKind::Image,
                name: name.clone(),
            }),
            ContentPart::Document {
                media_type, name, ..
            } => Some(Self {
                kind: match media_type.as_str() {
                    "application/pdf" => AttachmentKind::Pdf,
                    _ => AttachmentKind::Document,
                },
                name: Some(name.clone()),
            }),
            _ => None,
        }
    }
}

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
        files: Vec<Mentioned>,
        /// The files the message carried, in the order it was sent. A line the
        /// surface typed itself carries none.
        attachments: Vec<Attachment>,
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
        /// Output tokens the provider reported spending on reasoning, when it
        /// reports the split. Absent stays absent rather than becoming zero.
        reasoning_tokens: Option<u64>,
        /// Whether the clock is still counting, which is whether the model is
        /// thinking right now.
        ///
        /// Kept beside the clock rather than read from it: a thought that has ended
        /// and one that has just begun can hold the same number, and only one of them
        /// is something to show as happening.
        thinking: bool,
    },
    /// A command, its tail, and how it ended.
    Tool(Tool),
    /// A skill the person loaded with its slash command.
    ///
    /// The turn that command sent is the whole of the skill's text, which the
    /// model needs and the reader does not: this is the one line they get instead,
    /// the way a finished thought is one line and not the reasoning. A skill the
    /// model loads itself is a [`Block::Tool`] that [`Tool::skill_load`] reads.
    Skill { name: String },
    /// Markdown a slash command printed.
    ///
    /// It is drawn the way a reply is and is not part of the conversation: a
    /// command talks to the person, so nothing it says is logged or sent.
    Output(String),
    /// Something the session could not do, or wants read.
    Note { kind: NoteKind, text: String },
    /// A line that did not run, and what to do about it when there is a next step.
    ///
    /// Drawn with the command line's own two words, `error:` and `hint:`, so a
    /// reader learns one vocabulary in both surfaces rather than two.
    Failure {
        problem: String,
        hint: Option<String>,
    },
}

pub(crate) struct Tool {
    pub(crate) call_id: CallId,
    pub(crate) description: String,
    /// Whether `description` is the composing stand-in rather than the model's
    /// own sentence, drawn dim and italic until the description arrives.
    pub(crate) description_placeholder: bool,
    pub(crate) command: String,
    pub(crate) output: String,
    pub(crate) state: ToolState,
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
    /// Which frame of the spinner a running command shows.
    ///
    /// The surface's, not the session's: nothing about the turn depends on it, so
    /// it lives beside `expanded` as the only other thing the view reads that the
    /// log does not have.
    pub(crate) phase: u8,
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
    /// failed or unclosed start is not rolled up as a job.
    pub(crate) background_jobs: usize,
}

/// How a command ended.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ToolState {
    /// The model is still writing the call, so there is nothing to run yet. A
    /// call in this state is a candidate for being started, not a command, and a
    /// round that ends without starting it leaves nothing behind.
    Composing,
    Running,
    Ok,
    Failed,
    Stopped,
}

impl Tool {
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
    /// The model loads a skill by running `skill load <name>`, and what that
    /// prints is the skill's text. Only the whole command is read that way: a line
    /// that does anything else besides, or names something that is not a skill's
    /// name, is an ordinary command, so what it printed is never hidden by a guess.
    /// A call still being written is never read, because half a name is a name.
    pub(crate) fn skill_load(&self) -> Option<&str> {
        if self.state == ToolState::Composing {
            return None;
        }
        let mut words = self.command.split_whitespace();
        let (Some("skill"), Some("load"), Some(name), None) =
            (words.next(), words.next(), words.next(), words.next())
        else {
            return None;
        };
        is_skill_name(name).then_some(name)
    }
}

/// Whether `sent`, the words of a message as the session committed it, is `line`, the
/// words that were typed.
///
/// The session redacts what it is sent before it commits it, so a line with a
/// secret in it comes back with each one written `[redacted]` and the count the host
/// appends after the words. The line is what the person wrote and the message is
/// what the session kept, and a warning about the first belongs under the second.
fn accepted(line: &str, sent: &str) -> bool {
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

/// The skill a user turn loads, when the turn is one a slash command sent.
///
/// The turn is the whole of what the skills plugin sends and what a stored session
/// holds, so a resumed one reads the same way: a `<skill name="...">` line, the
/// skill, a closing `</skill>` line, and then nothing or the `ARGUMENTS:` the person
/// typed. All of it has to be there. Words that only begin the same way are the
/// person's own, and are drawn as they wrote them.
///
/// The closing line is the first `</skill>` after the skill's name; another one
/// after it leaves the frame ambiguous, as an unescaped body could, and the text
/// is not treated as a skill turn.
///
/// This is the shape of the text and not a record that a command sent it, which the
/// log does not keep, so a person who types that whole shape hides their own words
/// from themselves and from no one else: the model is sent them as written.
pub(crate) fn skill_turn(text: &str) -> Option<&str> {
    let (name, rest) = text.strip_prefix("<skill name=\"")?.split_once("\">\n")?;
    if !is_skill_name(name) {
        return None;
    }
    let (_, after) = rest.split_once("\n</skill>")?;
    (after.is_empty() || (after.starts_with("\n\nARGUMENTS: ") && !after.contains("\n</skill>")))
        .then_some(name)
}

/// Whether `name` is spelled the way a skill's name is: lowercase letters, digits,
/// and single hyphens between them, at most 64 characters.
fn is_skill_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

/// A run of transcript blocks the condensed view treats as one thing.
///
/// In full verbosity every block stands alone. In condensed verbosity, adjacent
/// pure thoughts and commands that did not fail are grouped so a long working
/// stretch can fold into one summary row.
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
pub(crate) fn units(blocks: &[Block], transcript: TranscriptVerbosity) -> Vec<Unit> {
    if transcript == TranscriptVerbosity::Full {
        return (0..blocks.len()).map(Unit::Block).collect();
    }
    let mut units = Vec::new();
    let mut at = 0;
    while at < blocks.len() {
        if groupable(&blocks[at]) {
            let start = at;
            at += 1;
            while at < blocks.len() && groupable(&blocks[at]) {
                at += 1;
            }
            units.push(Unit::Group { start, end: at });
        } else {
            units.push(Unit::Block(at));
            at += 1;
        }
    }
    units
}

/// The first block of the group `at` belongs to, or `at` when it is alone.
pub(crate) fn group_start_at(
    blocks: &[Block],
    transcript: TranscriptVerbosity,
    at: usize,
) -> usize {
    if transcript == TranscriptVerbosity::Full || !blocks.get(at).is_some_and(groupable) {
        return at;
    }
    let mut start = at;
    while start > 0 && blocks.get(start - 1).is_some_and(groupable) {
        start -= 1;
    }
    start
}

/// Whether a block belongs in a condensed working group.
///
/// Only pure thinking and commands that are working or succeeded may be hidden:
/// prose is the answer the reader came for, a note or failure is news, and a
/// stopped or failed command is what went wrong.
pub(crate) fn groupable(block: &Block) -> bool {
    match block {
        Block::Reply {
            text, reasoning, ..
        } => text.trim().is_empty() && !reasoning.trim().is_empty(),
        Block::Tool(tool) => {
            !tool.person
                && matches!(
                    tool.state,
                    ToolState::Composing | ToolState::Running | ToolState::Ok
                )
        }
        Block::Skill { .. } => true,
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
/// arrives. A settled command stays as the current result until something takes
/// its place; a settled thought has no result of its own and folds into the
/// summary as soon as its clock closes.
pub(crate) fn group_normal_start(
    blocks: &[Block],
    busy: bool,
    turn_start: usize,
    unit: Unit,
) -> usize {
    match unit {
        Unit::Block(at) => at,
        Unit::Group { start, end } => {
            let current = start.max(turn_start);
            if busy && end == blocks.len() && current < end {
                (current..end)
                    .find(|&at| active_member(&blocks[at]))
                    .or_else(|| {
                        matches!(blocks.get(end - 1), Some(Block::Tool(_))).then_some(end - 1)
                    })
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
pub(crate) fn carried_thought(block: &Block) -> Option<(Duration, Option<u64>)> {
    match block {
        Block::Reply {
            text,
            thought: Some(wait),
            reasoning_tokens,
            thinking: false,
            ..
        } if !text.trim().is_empty() && *wait >= crate::view::THOUGHT_FLOOR => {
            Some((*wait, *reasoning_tokens))
        }
        _ => None,
    }
}

/// What a folded stretch of work adds up to.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) struct Summary {
    /// How long the model thought.
    pub(crate) thought: Option<Duration>,
    /// Output tokens spent reasoning across the folded replies, when reported.
    pub(crate) reasoning_tokens: Option<u64>,
    /// How many commands finished cleanly, not counting the ones that loaded a
    /// skill, asked the owner a question, or started background jobs.
    pub(crate) commands: usize,
    /// How many questions the model asked the owner through finished calls.
    pub(crate) questions: usize,
    /// How many background jobs were started cleanly.
    pub(crate) background_jobs: usize,
    /// How many skills were loaded, by the person or by the model.
    pub(crate) skills: usize,
}

impl Summary {
    /// Whether there is anything to say.
    fn says_something(&self) -> bool {
        self.thought.is_some()
            || self.commands > 0
            || self.questions > 0
            || self.background_jobs > 0
            || self.skills > 0
    }
}

/// What a folded work group adds up to, including a trailing prose reply's
/// closed thought when the answer follows the group.
pub(crate) fn group_summary_stats(
    blocks: &[Block],
    busy: bool,
    turn_start: usize,
    unit: Unit,
) -> Option<Summary> {
    let Unit::Group { start, end } = unit else {
        return None;
    };
    let normal = group_normal_start(blocks, busy, turn_start, unit);
    let mut summary = summary_stats(blocks.get(start..normal)?).unwrap_or_default();
    if normal == end
        && let Some((extra, tokens)) = blocks.get(end).and_then(carried_thought)
    {
        summary.thought = Some(summary.thought.unwrap_or_default() + extra);
        add_reasoning_tokens(&mut summary.reasoning_tokens, tokens);
    }
    summary.says_something().then_some(summary)
}

/// What a folded stretch of blocks adds up to: how long was thought, how many
/// commands finished cleanly, how many background jobs were started, how many
/// questions were asked, and how many skills were loaded.
pub(crate) fn summary_stats(blocks: &[Block]) -> Option<Summary> {
    let mut thought = Duration::ZERO;
    let mut summary = Summary::default();
    for block in blocks {
        match block {
            Block::Reply {
                thought: Some(wait),
                reasoning_tokens,
                ..
            } if *wait >= crate::view::THOUGHT_FLOOR => {
                thought += *wait;
                add_reasoning_tokens(&mut summary.reasoning_tokens, *reasoning_tokens);
            }
            Block::Tool(tool) if tool.state == ToolState::Ok => {
                let mut ordinary = true;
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
                if ordinary {
                    summary.commands += 1;
                }
            }
            Block::Skill { .. } => summary.skills += 1,
            _ => {}
        }
    }
    summary.thought = (!thought.is_zero()).then_some(thought);
    summary.says_something().then_some(summary)
}

fn add_reasoning_tokens(total: &mut Option<u64>, tokens: Option<u64>) {
    if let Some(tokens) = tokens {
        *total = Some(total.unwrap_or_default() + tokens);
    }
}

/// Whether a block is one `Ctrl+O` can open.
pub(crate) fn expandable(block: &Block) -> bool {
    matches!(block, Block::Tool(_))
        || matches!(
            block,
            Block::Reply { reasoning, .. } if !reasoning.trim().is_empty()
        )
}

/// Whether a unit offers anything for `Ctrl+O` to open or close.
pub(crate) fn unit_expandable(
    blocks: &[Block],
    busy: bool,
    turn_start: usize,
    transcript: TranscriptVerbosity,
    expanded_group: Option<usize>,
    unit: Unit,
) -> bool {
    match unit {
        Unit::Block(at) => blocks.get(at).is_some_and(expandable),
        Unit::Group { start, .. } => {
            if transcript == TranscriptVerbosity::Full {
                return false;
            }
            if expanded_group == Some(start) {
                return true;
            }
            let normal = group_normal_start(blocks, busy, turn_start, unit);
            normal > start && group_summary_stats(blocks, busy, turn_start, unit).is_some()
        }
    }
}

/// What the session is doing, in one phrase.
///
/// The words are the three things that actually take time, and each is said only
/// while it is true. A turn that has streamed nothing is `Working`: something was
/// asked for and nothing has come back, and a word for that is all the surface
/// can honestly claim. `Thinking` is reasoning and nothing else, and `Executing`
/// is a call being written or a command being run — the label used to cover all
/// of it with `Thinking`, so a round that was waiting on a command said the one
/// thing that was not happening.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Status {
    Idle,
    Working,
    Thinking,
    /// A call is being composed or a command it asked for is running. Which one
    /// is the transcript's business: the block is on the screen, and a row that
    /// named it too would spend the cells the keys need on the same word twice.
    Executing,
    Retrying(u32),
    Stopping,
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
            Status::Executing => Some("Executing".to_owned()),
            Status::Retrying(attempt) => Some(format!("Retrying, attempt {attempt}")),
            Status::Stopping => Some("Stopping".to_owned()),
        }
    }

    pub(crate) fn busy(&self) -> bool {
        !matches!(self, Status::Idle)
    }
}

/// A line steered into a turn, waiting for the turn to commit it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SteeredLine {
    /// The turn the session said took it. A turn that is already finishing while
    /// the next one starts is told apart from it by this, not by arrival order.
    pub(crate) turn: TurnId,
    /// What was typed, which the committed message may differ from once redaction
    /// and hooks have been through it.
    pub(crate) text: String,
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
    /// Run this command for the person, without a turn: what follows a typed `!`.
    Shell(String),
    /// Write the line in the person's own editor.
    Edit,
    /// Stop the turn that is running.
    Interrupt,
    /// Leave.
    Quit,
    /// Answer the approval request on screen.
    Resolve(ApprovalId, ApprovalDecision),
    /// Answer or decline the owner question on screen.
    ResolveQuestion(QuestionId, QuestionReply),
    /// Stop every background job the session has running.
    ForceStop,
}

/// The refusals an approval box names, at most.
const NAMED_DENIALS: usize = 3;

/// The most characters of one path the box draws.
const PATH_CELLS: usize = 72;

/// The most paths and hosts one choice names, so a choice stays a few rows tall.
const GRANT_ITEMS: usize = 3;

/// How old what was read of the workspace may be before a mention that opens reads
/// it again. A file made a moment ago is offered by the next mention after this.
const FILES_FRESH: Duration = Duration::from_secs(5);

/// How long a box stands before `Enter` answers it. It arrives when the command
/// says, not the reader, so a key already on its way must not approve anything.
pub(crate) const SETTLE: Duration = Duration::from_millis(500);

/// `text` on one line, with nothing in it a terminal would act on and no run of
/// spaces to push what follows onto a row of its own.
pub(crate) fn plain(text: &str) -> String {
    display_safe(text)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// [`plain`], cut in the middle when it is longer than `most`: both ends of a
/// path say more than either one.
fn elided(text: &str, most: usize) -> String {
    let text = plain(text);
    let count = text.chars().count();
    if count <= most {
        return text;
    }
    let head: String = text.chars().take(most / 2).collect();
    let tail: String = text.chars().skip(count - most / 2 + 1).collect();
    format!("{head}\u{2026}{tail}")
}

fn path(text: &str) -> String {
    elided(text, PATH_CELLS)
}

/// An approval request waiting in the prompt slot.
pub(crate) struct Approval {
    id: ApprovalId,
    /// The words and choices, drawn as the startup question is.
    pub(crate) question: StartupQuestion,
    /// What each choice answers, in the order they are drawn.
    decisions: Vec<ApprovalDecision>,
    pub(crate) pick: usize,
    opened: Instant,
    /// How many choices the last draw showed. Until one has, only the first,
    /// which refuses: a choice nobody could read is not one to take.
    pub(crate) shown: std::cell::Cell<usize>,
    /// The whole command, with nothing in it a terminal would act on.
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
            display_safe(command)
                .replace('\t', "    ")
                .trim_end_matches('\n')
                .to_owned()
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
        choices.push("Run once without the sandbox".to_owned());
        decisions.push(ApprovalDecision::AllowUnsandboxed);
        Self {
            id,
            question: StartupQuestion::new(
                format!("The sandbox refused: {}", denied.join(", ")),
                "Run the whole command again? What it already did will happen twice.",
                choices,
            ),
            decisions,
            pick: 0,
            opened: Instant::now(),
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
    pub(crate) text: String,
    pub(crate) title: Option<String>,
    pub(crate) choices: Vec<String>,
    pub(crate) multiple: bool,
    pub(crate) answer: Input,
    pub(crate) context: Input,
    /// Whether a choice question's optional context field has the keyboard.
    pub(crate) context_focused: bool,
    pub(crate) pick: usize,
    pub(crate) selected: Vec<bool>,
    /// Whether the person just tried to submit without an answer.
    pub(crate) blank: bool,
}

impl Question {
    pub(crate) fn new(
        id: QuestionId,
        text: String,
        title: Option<String>,
        choices: Vec<String>,
        multiple: bool,
    ) -> Self {
        let selected = vec![false; choices.len()];
        Self {
            id,
            text,
            title,
            choices,
            multiple,
            answer: Input::default(),
            context: Input::default(),
            context_focused: false,
            pick: 0,
            selected,
            blank: false,
        }
    }

    pub(crate) fn is_choice(&self) -> bool {
        !self.choices.is_empty()
    }
}

/// A live question that is waiting for the one on screen to close.
struct WaitingQuestion {
    id: QuestionId,
    text: String,
    title: Option<String>,
    choices: Vec<String>,
    multiple: bool,
}

/// A surface's state for one session.
pub(crate) struct App {
    pub(crate) blocks: Vec<Block>,
    pub(crate) input: Input,
    pub(crate) history: History,
    pub(crate) model: String,
    /// The reasoning effort the next turn asks for, when one is in effect.
    ///
    /// Refreshed from the session rather than derived from the last event: a
    /// cleared override falls back to the model's own default, which no event
    /// carries.
    pub(crate) effort: Option<String>,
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
    /// What the last reply said it cost, which the title row shows.
    pub(crate) usage: Option<Usage>,
    pub(crate) status: Status,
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
    /// The transcript as it stood when the reader last scrolled away from the
    /// bottom, kept frozen while new rows arrive below it.
    pub(crate) frozen: Option<crate::view::Snapshot>,
    /// The live transcript's height when the frozen view last counted what had
    /// arrived, so each new row is counted once.
    pub(crate) frozen_high: usize,
    /// Rows that have arrived since the frozen view stopped following.
    pub(crate) unseen: usize,
    /// The reply whose reasoning is expanded, at most one block overall.
    pub(crate) expanded_reply: Option<usize>,
    /// How many rows of transcript the last draw showed.
    ///
    /// A page key moves by a page, and the draw is the only thing that knows how
    /// tall one is. Zero until the first frame lands.
    pub(crate) viewport: usize,
    /// The command the last draw showed, which is the block `Ctrl+O` opens.
    ///
    /// The draw is the only thing that knows where a block sits on the screen, so
    /// the target comes from it: a reader scrolled back to an earlier command is
    /// looking at that one, and the newest block may be off the screen entirely.
    pub(crate) command: Option<usize>,
    /// Whether the log has committed anything, which is what a resume needs.
    ///
    /// The surface reads the log from its first event, so `session.created` is
    /// the first thing it can see one of: a session that has none is one the
    /// store discards when it closes, and a `resume` naming it would name a
    /// directory that is already gone.
    pub(crate) committed: bool,
    /// Whether the manager has said where the session belongs, which it is asked
    /// before the first prompt the session is sent and not again.
    ///
    /// It is the app's because a switch replaces the app: the session shown next
    /// is asked about its own first prompt.
    pub(crate) placed: bool,
    /// Turns sent that have not started yet, newest last.
    pub(crate) queued: Vec<String>,
    /// Lines steered into a turn that it has not committed yet, oldest first, each
    /// with the turn the session said took it. A line leaves this list when its
    /// `user.message` arrives, and what its turn ends without reading is queued by
    /// the session as turns of its own.
    pub(crate) steering: Vec<SteeredLine>,
    /// What `Enter` does with a line sent while a turn runs.
    pub(crate) submit_while_running: SubmitWhileRunning,
    /// The Ctrl and Alt keys the terminal says are down right now, which only a
    /// terminal that reports a modifier key on its own ever fills in.
    pub(crate) held: Vec<ModifierKeyCode>,
    /// The keys the surface answers, which a person's `keybinds.json` laid over the
    /// defaults. The surface that owns this app hands it the one it loaded.
    pub(crate) keymap: Arc<Keymap>,
    /// The `/keybinds` screen, while it has the keyboard.
    pub(crate) keybinds: Option<crate::keybinds::Editor>,
    /// How much of each command the transcript shows before it is expanded.
    pub(crate) commands: CommandLevel,
    /// How much of the session's working the transcript folds into a summary.
    pub(crate) transcript: TranscriptVerbosity,
    /// The folded group `Ctrl+O` opened, when one is.
    pub(crate) expanded_group: Option<usize>,
    /// The commands a line can name, as the completion list offers them.
    pub(crate) candidates: Vec<Candidate>,
    /// The files a mention can name, as the completion list offers them.
    pub(crate) files: Index,
    /// What the sandbox keeps from commands, which a mention is kept from too.
    pub(crate) protected: Vec<PathBuf>,
    /// The files the line just handed to the frontend named, to follow it to the
    /// session: set by [`App::submit`] and taken by [`App::wire`] in the same pass.
    attached: Option<String>,
    /// What to say about the mentions of a line that were sent as typed, by the line
    /// they were typed in, once that line shows in the transcript: a line that
    /// queues behind a turn shows later, and another may be sent before it does.
    mention_notes: Vec<(String, Vec<String>)>,
    /// The draft a walk through the history was begun from, with what was pasted
    /// into it, for the walk back to it.
    unsent: Option<Draft>,
    /// The command the person ran with `!` that has not finished, if one has not.
    person: Option<CallId>,
    /// The directory the session runs in, which is where mentions are read from.
    /// Empty until the session says, and while it is nothing is scanned.
    pub(crate) workspace: PathBuf,
    /// A scan of the workspace that has not finished, and when the last one did.
    scan: Option<crate::files::Slot>,
    scanned: Option<Instant>,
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
    /// The list a command is asking the person to choose from, while it waits.
    pub(crate) picker: Option<crate::picker::Picker>,
    /// The answer floated over the transcript, while one is open.
    pub(crate) aside: Option<crate::aside::Aside>,
    /// The question blocking the session from opening, while the surface waits.
    pub(crate) startup: Option<StartupQuestion>,
    /// The approval request on screen, if one is waiting.
    pub(crate) approval: Option<Approval>,
    /// The owner question on screen, if one is waiting for an answer.
    pub(crate) question: Option<Question>,
    /// Owner questions that arrived behind the one on screen, oldest first.
    questions: VecDeque<WaitingQuestion>,
    /// Whether a resumed log is being replayed, which must not reopen a question
    /// the live session already resolved or cancelled.
    replaying: bool,
    /// Which startup choice the reader is on.
    pub(crate) startup_pick: usize,
    /// Where the warnings the session opened with sit in the transcript.
    ///
    /// They are news until the person starts working and clutter after, so the
    /// first line they send takes them off the screen.
    startup_warnings: std::ops::Range<usize>,
    /// The turn whose events are the ones arriving.
    turn: Option<TurnId>,
    /// The first block that belongs to the turn in flight.
    ///
    /// A finished turn's last command or thought is history; only a group that
    /// has a member at or after this index is the action the surface is showing
    /// now, and so keeps its newest member unrolled until another action arrives.
    pub(crate) turn_start: usize,
    pub(crate) quit: bool,
    /// How the last turn ended, which is what the process exits with.
    pub(crate) last: Option<TurnReason>,
    /// The first block whose lines the view has to build again.
    ///
    /// The view keeps the lines it built for every block and builds again only
    /// from here on: a turn streams into the last block, so a redraw during one
    /// costs that block rather than a Markdown parse and a highlight for every
    /// reply the session has ever shown.
    pub(crate) dirty: usize,
    /// The transcript as the view last drew it.
    pub(crate) rendered: std::cell::RefCell<crate::view::Rendered>,
    /// How many ticks the transcript has seen while busy, for its spinners.
    pub(crate) ticks: u64,
    /// How many ticks the surface has seen, for prompt adornments; unlike the
    /// transcript's spinners, these advance while the session is idle.
    pub(crate) adornment_ticks: u64,
    reply: Option<usize>,
    /// The calls of the round in flight, as the model writes them.
    ///
    /// Kept beside the transcript because the fragments are not events the log
    /// keeps: a call that is never started is a call that never happened, so the
    /// only record of it is the row it is being drawn on.
    composing: Vec<ComposingCall>,
    /// When the turn in flight started, which is what its total counts from.
    turn_since: Option<Instant>,
    /// When the thought the model is having now began, if it is having one.
    ///
    /// The window the reply's own clock counts: it opens with the first fragment of
    /// reasoning and closes at the first thing the model sends that is not a thought
    /// — the answer's first word, or the first fragment of a call — which is the
    /// number the log records for a reply it replays.
    thinking: Option<Instant>,
    /// How long the turn in flight has run, as of the last tick.
    ///
    /// Counted on the tick rather than when the frame is built, so a draw is a
    /// function of numbers the surface already has: a snapshot of the screen is
    /// reproducible, and a test sets this to a value instead of waiting for one.
    pub(crate) turn_ms: Option<u64>,
    /// How many background jobs the session has running, as last read from it.
    pub(crate) background_jobs: usize,
    /// Whether the pop-up asking to force-stop them is open.
    pub(crate) force_stop: bool,
    /// Whether the last draw actually showed the force-stop question, so Enter
    /// cannot confirm a prompt the reader has not seen.
    pub(crate) force_stop_shown: bool,
    /// Nested `job start` invocations waiting for their completion, by call.
    job_starts: HashMap<InvocationId, CallId>,
}

/// The transcript's words for what activated the harness.
fn wake_caption(trigger: &WakeTrigger) -> String {
    match trigger {
        WakeTrigger::BackgroundJobs { count } => {
            let jobs = if *count == 1 {
                "background job"
            } else {
                "background jobs"
            };
            format!("Servo activated from {count} {jobs} completing")
        }
        _ => "Servo activated".to_owned(),
    }
}

impl App {
    /// A surface for a session on `model`, with whatever the session already said.
    pub(crate) fn new(model: String, history: History) -> Self {
        Self {
            blocks: Vec::new(),
            input: Input::default(),
            history,
            model,
            effort: None,
            cwd: cwd(),
            branch: branch(),
            checkout: std::env::current_dir().ok(),
            palette: Palette::default(),
            usage: None,
            status: Status::Idle,
            scroll: 0,
            bottom: 0,
            window: 0,
            follow: true,
            frozen: None,
            frozen_high: 0,
            unseen: 0,
            expanded_reply: None,
            viewport: 0,
            command: None,
            committed: false,
            placed: false,
            queued: Vec::new(),
            steering: Vec::new(),
            submit_while_running: SubmitWhileRunning::default(),
            held: Vec::new(),
            keymap: Arc::new(Keymap::default()),
            keybinds: None,
            commands: CommandLevel::default(),
            transcript: TranscriptVerbosity::default(),
            expanded_group: None,
            candidates: Vec::new(),
            files: Index::default(),
            protected: Vec::new(),
            person: None,
            attached: None,
            mention_notes: Vec::new(),
            unsent: None,
            workspace: PathBuf::new(),
            scan: None,
            scanned: None,
            walk: None,
            closed: None,
            picker: None,
            aside: None,
            startup: None,
            approval: None,
            question: None,
            questions: VecDeque::new(),
            replaying: false,
            startup_pick: 0,
            startup_warnings: 0..0,
            turn: None,
            turn_start: 0,
            quit: false,
            last: None,
            dirty: 0,
            rendered: std::cell::RefCell::new(crate::view::Rendered::default()),
            ticks: 0,
            adornment_ticks: 0,
            reply: None,
            composing: Vec::new(),
            turn_since: None,
            thinking: None,
            turn_ms: None,
            background_jobs: 0,
            force_stop: false,
            force_stop_shown: false,
            job_starts: HashMap::new(),
        }
    }

    /// Record how many background jobs the session has running, closing the
    /// force-stop pop-up when there is nothing left to stop. Says whether
    /// anything drawn changed.
    pub(crate) fn set_background_jobs(&mut self, count: usize) -> bool {
        let mut changed = self.background_jobs != count;
        self.background_jobs = count;
        if count == 0 {
            changed |= self.force_stop || self.force_stop_shown;
            self.force_stop = false;
            self.force_stop_shown = false;
        }
        changed
    }

    /// Float a box for an answer that has not landed, in place of one that was open.
    pub(crate) fn float(&mut self, title: &str) {
        self.aside = Some(crate::aside::Aside::pending(title));
    }

    /// Show what the reply the box was waiting on came to.
    ///
    /// A box that was closed first has nothing to show it in: the loop drops the
    /// reply with the box, so this is only reached by one that raced the close.
    pub(crate) fn landed(&mut self, reply: servo_agent_sdk::Result<String>) {
        if let Some(open) = &mut self.aside {
            open.answer(reply);
        }
    }

    /// Whether a box is floated over the transcript, which is what the loop keeps
    /// the reply it is waiting on for.
    pub(crate) fn aside_open(&self) -> bool {
        self.aside.is_some()
    }

    /// Put `question` in the prompt slot until it is answered.
    pub(crate) fn asking(&mut self, mut question: StartupQuestion) {
        Self::safe(&mut question.detail);
        Self::safe(&mut question.question);
        for choice in &mut question.choices {
            Self::safe(choice);
        }
        self.startup = Some(question);
        self.startup_pick = 0;
    }

    /// Move the startup choice, wrapping at either end.
    pub(crate) fn startup_move(&mut self, down: bool) {
        let Some(question) = &self.startup else {
            return;
        };
        let count = question.choices.len();
        if count == 0 {
            return;
        }
        self.startup_pick = if down {
            (self.startup_pick + 1) % count
        } else {
            (self.startup_pick + count - 1) % count
        };
    }

    /// The choice the reader picked, the first being acceptance.
    pub(crate) fn startup_choice(&self) -> Option<bool> {
        self.startup.as_ref().map(|_| self.startup_pick == 0)
    }

    /// Point the title row at the workspace the session actually runs in.
    ///
    /// A frontend reads this from the session once it is open, so the title is
    /// the session's directory even when that is not the one `servo` was run
    /// from — which is every resume of another project's session.
    pub(crate) fn opened(&mut self, cwd: &str) {
        let path = Path::new(cwd);
        self.cwd = shorten(path);
        self.branch = branch_at(path);
        self.checkout = Some(path.to_path_buf());
        // Another workspace has other files: what was read of the last one is not
        // offered in this one while the scan of it runs.
        if self.workspace != path {
            self.workspace = path.to_path_buf();
            self.files = Index::default();
            self.scan = None;
            self.scanned = None;
        }
    }

    /// Take the directory the surface was started in for the workspace, for a
    /// session that has not committed anything to say where it runs: it runs
    /// where the surface was started, which is also what the title row shows.
    pub(crate) fn rooted(&mut self) {
        if self.workspace.as_os_str().is_empty() {
            self.workspace = std::env::current_dir().unwrap_or_default();
        }
    }

    /// Take the scan of the workspace if it has finished.
    ///
    /// Whether anything changed is whether the surface has a list on screen that
    /// should be drawn again, which is only ever a list that was waiting.
    fn collect_files(&mut self) -> bool {
        let Some(slot) = &self.scan else {
            return false;
        };
        let Some(index) = slot.lock().ok().and_then(|mut held| held.take()) else {
            return false;
        };
        self.files = index;
        self.scan = None;
        self.scanned = Some(Instant::now());
        true
    }

    /// Start reading the workspace when a mention is open and what was read is
    /// missing or old.
    ///
    /// Reading is on its own thread and the old answer is offered until the new one
    /// lands. It starts on a mention rather than on a session, so a session that
    /// never names a file never walks one.
    fn refresh_files(&mut self) {
        if self.scan.is_some() || self.workspace.as_os_str().is_empty() {
            return;
        }
        let text = self.input.text();
        let open = !text.starts_with(['/', '!'])
            && crate::menu::mention_at(text, self.input.cursor())
                .is_some_and(|mention| self.input.typed_at(mention.range.start));
        if !open || self.scanned.is_some_and(|at| at.elapsed() < FILES_FRESH) {
            return;
        }
        if self.files.is_empty() {
            self.files = Index::scanning();
        }
        self.scan = Some(crate::files::scan_in_background(self.workspace.clone()));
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
    /// on every tick; a wedge turns every fourth one, because a 33ms tick and a mark
    /// that turns about every 130ms is as fast as a person reads a spinner, and a
    /// block built four times as often as it changes is a block built for nothing.
    ///
    /// An idle surface with nothing moving changes nothing, so the loop can skip
    /// its frame: the ticks still run, and the first tick that has something to
    /// turn draws again.
    pub(crate) fn spin(&mut self) -> bool {
        let mut changed = self.collect_files();
        // The box turns on its own count: the one below only moves while a turn is
        // running, and an answer is pending just as often with the session idle.
        if let Some(open) = &mut self.aside {
            changed |= open.tick();
        }
        changed |= self.clock();
        self.adornment_ticks = self.adornment_ticks.wrapping_add(1);
        if self.background_jobs > 0 && self.adornment_ticks.is_multiple_of(WEDGE) {
            changed = true;
        }
        if !self.status.busy() {
            return changed;
        }
        changed = true;
        self.ticks = self.ticks.wrapping_add(1);
        let now = Instant::now();
        // The thought the model is having, counted while it has it. This is the
        // number the row reads once the thinking stops, so the tick is the
        // measurement and the settle only takes the last one of them.
        if let Some(since) = self.thinking {
            self.tick_thought(now.duration_since(since));
        }
        self.tick_calls(now, self.ticks.is_multiple_of(SPIN_EVERY));
        changed
    }

    /// Move the clock on the thought being streamed, if one is.
    ///
    /// The row that carries it is patched by the view, the same way the running
    /// turn's mark is: the clock moves on every tick, but nothing in the block's
    /// body does, and rebuilding a long thought to change four characters on its
    /// heading is work the transcript cannot afford.
    fn tick_thought(&mut self, thought: Duration) {
        let Some(at) = self.reply else {
            return;
        };
        let Some(Block::Reply { thought: clock, .. }) = self.blocks.get_mut(at) else {
            return;
        };
        *clock = Some(thought);
    }

    /// Close the thought's window, keeping the time it measured.
    ///
    /// The window runs from the first thing the model thought to the first thing it
    /// sent that was not a thought, so it is closed by the reply body, by a call the
    /// model started writing, and by the end of the reply — whichever happens first.
    /// Settling writes the exact number rather than leaving the last tick, and the
    /// tick after it has nothing to count.
    ///
    /// The block is told the window closed in the same breath. A draw cannot read the
    /// state off the number: a reply that thought for two seconds and one that is two
    /// seconds into thinking hold the same clock, and the row would say `Thinking…`
    /// over the first of them forever.
    fn settle_thought(&mut self) {
        let Some(since) = self.thinking.take() else {
            return;
        };
        let Some(at) = self.reply else {
            return;
        };
        if let Some(Block::Reply {
            thought, thinking, ..
        }) = self.blocks.get_mut(at)
        {
            *thought = Some(since.elapsed());
            *thinking = false;
        }
        self.mark(at);
    }

    /// Count the calls that are running, and turn the marks of those that have one.
    ///
    /// A call being written turns too: it is the model at work, and the row that
    /// says so is on the screen for as long as the model takes to write the call,
    /// which is the longest silence in a turn. A settled call has neither a clock
    /// nor a mark to turn, and is left to the cache.
    fn tick_calls(&mut self, now: Instant, turn: bool) {
        let mut from: Option<usize> = None;
        for (at, block) in self.blocks.iter_mut().enumerate() {
            let Block::Tool(tool) = block else {
                continue;
            };
            if !matches!(tool.state, ToolState::Running | ToolState::Composing) {
                continue;
            }
            let mut moved = turn;
            if let Some(since) = tool.started {
                let run = millis(now.duration_since(since));
                if tool.duration_ms != Some(run) {
                    tool.duration_ms = Some(run);
                    moved = true;
                }
            }
            if moved {
                from.get_or_insert(at);
                if turn {
                    tool.phase = tool.phase.wrapping_add(1);
                }
            }
        }
        if let Some(at) = from {
            self.mark(at);
        }
    }

    /// Count the turn, in whole milliseconds, and say whether the number moved.
    ///
    /// The row that shows it is drawn fresh on every frame, so counting it is all
    /// this does: nothing in the transcript depends on this clock, and a redraw
    /// that only moved its number rebuilds no block.
    fn clock(&mut self) -> bool {
        let next = self
            .turn_since
            .map(|since| millis(Instant::now().duration_since(since)));
        let changed = next != self.turn_ms;
        self.turn_ms = next;
        changed
    }

    /// Say what the surface is doing.
    ///
    /// Every status change comes through here, so what the readout says and what
    /// the turn is doing cannot drift apart.
    fn set_status(&mut self, status: Status) {
        self.status = status;
    }

    /// Whether a command the person ran with `!` is running, which is busy without
    /// a turn behind it.
    pub(crate) fn person_running(&self) -> bool {
        self.person.is_some()
    }

    /// What the surface is doing once a command is over.
    ///
    /// A command the model asked for leaves the turn waiting on the model. One the
    /// person ran has no turn behind it: the surface is idle again, unless a line
    /// typed while it ran is waiting to become the turn that starts next.
    fn after_command(&mut self, person: bool) {
        if person {
            self.person = None;
        }
        self.status = match (person, self.queued.is_empty()) {
            (false, _) => Status::Working,
            (true, true) => Status::Idle,
            (true, false) => Status::Thinking,
        };
    }

    /// Draw in `theme` from now on.
    ///
    /// Every block's lines were built with the old palette's styles, so all of
    /// them are built again, and the frozen rows a reader scrolled back to are
    /// dropped with them, since they are lines in the old styles too.
    pub(crate) fn set_theme(&mut self, theme: servo_agent_sdk::palette::Theme) {
        self.palette = Palette::for_terminal(theme);
        self.mark(0);
        self.refresh_frozen();
    }

    /// Say that the transcript changed from `from` on.
    fn mark(&mut self, from: usize) {
        self.dirty = self.dirty.min(from);
    }

    /// Keep `block` at the end of the transcript.
    fn push_block(&mut self, block: Block) {
        let at = self.blocks.len();
        let from = if self.transcript == TranscriptVerbosity::Condensed
            && self.blocks.last().is_some_and(groupable)
        {
            let mut start = at - 1;
            while start > 0 && groupable(&self.blocks[start - 1]) {
                start -= 1;
            }
            start
        } else {
            at
        };
        self.mark(from.min(at));
        self.blocks.push(block);
    }

    /// Where the draw left the transcript, and that the lines it shows are current.
    pub(crate) fn settle(&mut self, settled: crate::view::Settled) {
        self.scroll = settled.top;
        self.bottom = settled.bottom;
        self.window = settled.window;
        self.follow = settled.follow;
        self.viewport = settled.height;
        self.command = settled.command;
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
        self.force_stop_shown = self.force_stop && settled.force_stop_shown;
        self.dirty = self.blocks.len();
    }

    /// Follow the newest row again, dropping the frozen transcript and the count
    /// of what arrived behind it.
    fn resume(&mut self) {
        self.follow = true;
        self.frozen = None;
        self.frozen_high = 0;
        self.unseen = 0;
        // Ctrl+End is a fresh follow, not the anchor left by the last draw.
        self.scroll = 0;
    }

    /// Move the transcript by `rows`, up when `up` is set.
    ///
    /// Down is clamped by the draw, which is the only thing that knows the
    /// transcript's height: asking for a row past the end lands on the end, and
    /// landing there is what starts the view following again.
    fn scroll_by(&mut self, up: bool, rows: usize) {
        if rows == 0 || (!up && self.follow) {
            return;
        }
        if up {
            let from = if self.follow {
                self.scroll.min(self.bottom)
            } else {
                self.scroll
            };
            self.follow = false;
            self.scroll = from.saturating_sub(rows);
        } else {
            self.scroll = self.scroll.saturating_add(rows);
        }
    }

    /// Half the rows the transcript last showed, and never none.
    fn half(&self) -> usize {
        (self.viewport / 2).max(1)
    }

    /// What the wheel does: two rows a notch, the same way the arrows' page keys
    /// count from the row the reader is on. Says whether the scroll moved, so a
    /// notch that changed nothing draws no frame.
    pub(crate) fn wheel(&mut self, event: &MouseEvent) -> bool {
        let up = match event.kind {
            MouseEventKind::ScrollUp => true,
            MouseEventKind::ScrollDown => false,
            _ => return false,
        };
        let before = (self.scroll, self.follow);
        self.scroll_by(up, WHEEL);
        (self.scroll, self.follow) != before
    }

    /// The end of the reply being written, for the status row.
    ///
    /// A transcript scrolled away from the reply looks like a surface doing
    /// nothing at all, so the row keeps the newest line the model sent whatever
    /// row the reader is on. A round with no words in it yet keeps the newest line
    /// of the command it is calling, because that is the round that looks stalled.
    pub(crate) fn preview(&self) -> Option<Cow<'_, str>> {
        self.blocks
            .iter()
            .rposition(|block| matches!(block, Block::Reply { running: true, .. }))
            .and_then(|at| match &self.blocks[at] {
                Block::Reply { text, .. } => {
                    text.lines().rev().find(|line| !line.trim().is_empty())
                }
                _ => None,
            })
            .map(Cow::Borrowed)
            // The command the model is writing, when this round has no words in it
            // yet. A model answering with nothing but a call would otherwise leave
            // the row that previews it bare for as long as the call takes to write,
            // which is the stretch a call is easiest to mistake for a stall.
            .or_else(|| {
                self.composing
                    .iter()
                    .rev()
                    .find_map(|call| call.call.command_text())
                    .map(Cow::Borrowed)
            })
    }

    /// The warnings a resumed session brings with it, and the settled state the
    /// replay of its log leaves behind.
    ///
    /// The view is rebuilt from the committed events rather than from the
    /// transcript: a message pair says what was said, but only the events say how
    /// each command ended and where its output went.
    pub(crate) fn replay(
        &mut self,
        items: impl IntoIterator<Item = StreamItem>,
        warnings: &[String],
    ) {
        let replaying = self.replaying;
        self.replaying = true;
        for item in items {
            self.apply(item);
        }
        self.replaying = replaying;
        let first = self.blocks.len();
        for warning in warnings {
            self.push_block(Block::Note {
                kind: NoteKind::Warning,
                text: warning.clone(),
            });
        }
        self.startup_warnings = first..self.blocks.len();
        // A log that ends with nothing in flight is a session at rest, whatever
        // the last event left the status saying.
        if !self.status.busy() || matches!(self.status, Status::Working) {
            self.status = Status::Idle;
        }
        self.mark(0);
    }

    /// Take the warnings the session opened with off the screen, because the person
    /// has started working and what was said before they did is no longer news.
    ///
    /// Only the blocks the replay put there go, and only while they are still
    /// warnings: the range is a note of where they were, not a claim about what is
    /// there now.
    pub(crate) fn clear_startup_warnings(&mut self) {
        let range = std::mem::take(&mut self.startup_warnings);
        for at in range.rev() {
            if matches!(
                self.blocks.get(at),
                Some(Block::Note {
                    kind: NoteKind::Warning,
                    ..
                })
            ) {
                self.remove_block(at);
            }
        }
    }

    /// Fold one stream item in.
    pub(crate) fn apply(&mut self, item: StreamItem) -> bool {
        self.fold(item)
    }

    fn fold(&mut self, item: StreamItem) -> bool {
        match item {
            StreamItem::Lagged { dropped } => {
                // The transcript a reader is looking at is missing events, and
                // nothing else on the surface says so: the surface carried on, but
                // not with everything it was given.
                self.push_block(Block::Note {
                    kind: NoteKind::Warning,
                    text: format!("{dropped} events were dropped: this surface could not keep up"),
                });
                true
            }
            StreamItem::Event { event, .. } => self.event(*event),
            _ => false,
        }
    }

    /// Replace `text` with the characters a surface may safely draw.
    fn safe(text: &mut String) {
        if let std::borrow::Cow::Owned(clean) = display_safe(text) {
            *text = clean;
        }
    }

    fn safe_option(text: &mut Option<String>) {
        if let Some(text) = text {
            Self::safe(text);
        }
    }

    fn safe_content(part: &mut ContentPart) {
        match part {
            ContentPart::Text { text } => Self::safe(text),
            ContentPart::Image {
                media_type, name, ..
            } => {
                Self::safe(media_type);
                if let Some(name) = name {
                    Self::safe(name);
                }
            }
            ContentPart::Document {
                media_type, name, ..
            } => {
                Self::safe(media_type);
                Self::safe(name);
            }
            _ => {}
        }
    }

    fn safe_escalation(detail: &mut Escalation) {
        for denial in &mut detail.denials {
            Self::safe(&mut denial.operation);
            Self::safe(&mut denial.target);
        }
        if let Some(grant) = &mut detail.grant {
            for path in &mut grant.write {
                Self::safe(path);
            }
            if let Some(NetworkGrant::Hosts(hosts)) = &mut grant.network {
                for host in hosts {
                    Self::safe(host);
                }
            }
        }
    }

    /// Remove terminal-acting characters from every string a surface will draw,
    /// while leaving raw tool output to the painter that renders its colours.
    fn sanitize(payload: &mut EventPayload) {
        match payload {
            EventPayload::SessionCreated {
                cwd,
                model,
                provider,
                api,
                executor,
                servo_version,
                ..
            } => {
                for text in [cwd, model, provider, api, executor, servo_version] {
                    Self::safe(text);
                }
            }
            EventPayload::SessionResumed {
                model,
                provider,
                servo_version,
                ..
            } => {
                Self::safe(servo_version);
                Self::safe_option(model);
                Self::safe_option(provider);
            }
            EventPayload::SessionReloaded { api, executor, .. } => {
                Self::safe_option(api);
                Self::safe_option(executor);
            }
            EventPayload::ModelChanged {
                provider,
                model,
                api,
            } => {
                Self::safe(provider);
                Self::safe(model);
                Self::safe(api);
            }
            EventPayload::SessionRenamed { title, .. } => Self::safe(title),
            EventPayload::UserMessage { content, .. } => {
                for part in content {
                    Self::safe_content(part);
                }
            }
            EventPayload::Transient(TransientPayload::ModelDelta {
                reasoning,
                text,
                tool_call_delta,
                ..
            }) => {
                Self::safe_option(reasoning);
                Self::safe_option(text);
                if let Some(delta) = tool_call_delta {
                    Self::safe_option(&mut delta.name);
                    Self::safe_option(&mut delta.arguments);
                }
            }
            EventPayload::ModelResponse { blocks, .. } => {
                for block in blocks {
                    match block {
                        AssistantBlock::Text { text } | AssistantBlock::Reasoning { text, .. } => {
                            Self::safe(text)
                        }
                        AssistantBlock::ToolCall(call) => {
                            Self::safe(&mut call.name);
                            Self::safe(&mut call.arguments_raw);
                        }
                        _ => {}
                    }
                }
            }
            EventPayload::ModelError { message, .. } => Self::safe(message),
            EventPayload::ToolStarted {
                description,
                command,
                shell,
                ..
            } => {
                Self::safe(description);
                Self::safe(command);
                Self::safe_option(shell);
            }
            EventPayload::ToolFinished {
                cwd,
                outcome:
                    servo_agent_sdk::protocol::ExecOutcome {
                        output_inline,
                        output_path,
                        ..
                    },
                ..
            } => {
                Self::safe_option(cwd);
                Self::safe(output_inline);
                Self::safe_option(output_path);
            }
            EventPayload::ToolVetoed { plugin, reason, .. } => {
                Self::safe(plugin);
                Self::safe(reason);
            }
            EventPayload::ShellStarted { command, .. } => Self::safe(command),
            EventPayload::CommandReaped {
                reason, session_id, ..
            } => {
                Self::safe_option(reason);
                if let Some(id) = session_id {
                    *id = display_safe(id.as_str()).into_owned().into();
                }
            }
            EventPayload::PluginError {
                plugin, message, ..
            } => {
                Self::safe(plugin);
                Self::safe(message);
            }
            EventPayload::TurnFinished {
                stopped_by: Some(stopped),
                ..
            } => {
                Self::safe(&mut stopped.plugin);
                Self::safe(&mut stopped.reason);
            }
            EventPayload::Warning { code, message } => {
                Self::safe(code);
                Self::safe(message);
            }
            EventPayload::ApprovalRequested { detail, .. } => {
                Self::safe_escalation(detail);
            }
            EventPayload::ContextEdit { edit, .. } => {
                if let Some(text) = edit.text.as_mut() {
                    Self::safe(text);
                }
            }
            // Tool output stays raw here: the painter parses its colour sequences
            // and strips direction overrides as it draws.
            _ => {}
        }
    }

    fn event(&mut self, mut event: Event) -> bool {
        Self::sanitize(&mut event.payload);
        // A command the person ran with `!` is the same block as one the model ran,
        // told by `person`: it starts, prints and finishes the same way, so it is
        // folded as the one it is a copy of rather than by a second set of arms.
        let (payload, person) = match event.payload {
            EventPayload::ShellStarted {
                shell_id,
                command,
                timeout_s,
            } => (
                EventPayload::ToolStarted {
                    call_id: shell_id,
                    description: command.clone(),
                    command,
                    timeout_s,
                    shell: None,
                },
                true,
            ),
            EventPayload::Transient(TransientPayload::ShellOutput { shell_id, data }) => (
                EventPayload::Transient(TransientPayload::ToolOutput {
                    call_id: shell_id,
                    data,
                }),
                true,
            ),
            EventPayload::ShellFinished {
                shell_id,
                outcome:
                    servo_agent_sdk::protocol::ExecOutcome {
                        exit_code,
                        signal,
                        timed_out,
                        interrupted,
                        duration_ms,
                        output_inline,
                        output_path,
                        output_bytes,
                        output_lines,
                        binary,
                        ..
                    },
                ..
            } => (
                EventPayload::ToolFinished {
                    call_id: shell_id,
                    shell_reset: false,
                    cwd: None,
                    outcome: servo_agent_sdk::protocol::ExecOutcome::new(
                        duration_ms,
                        output_inline,
                    )
                    .with_exit_code(exit_code)
                    .with_signal(signal)
                    .with_timed_out(timed_out)
                    .with_interrupted(interrupted)
                    .with_output_path(output_path)
                    .with_output_bytes(output_bytes)
                    .with_output_lines(output_lines)
                    .with_binary(binary),
                },
                true,
            ),
            other => (other, false),
        };
        match payload {
            // A resume restates the model it is running with, and only when this
            // run's differs from the one the log recorded — that is what `-m` on a
            // resume does. Absent, the one already shown is right.
            EventPayload::SessionResumed {
                model: Some(model),
                provider,
                ..
            } => {
                // The form the status row and `/model` both use: what config and
                // `-m` call a model, so the two readouts never disagree.
                self.model = provider
                    .map_or_else(|| model.clone(), |provider| format!("{provider}/{model}"));
                true
            }
            EventPayload::SessionResumed { model: None, .. } => false,
            EventPayload::ModelChanged {
                provider, model, ..
            } => {
                self.model = format!("{provider}/{model}");
                true
            }
            EventPayload::SessionCreated {
                provider, model, ..
            } => {
                self.model = format!("{provider}/{model}");
                self.committed = true;
                false
            }
            EventPayload::ReasoningChanged { reasoning_effort } => {
                self.effort = reasoning_effort.map(|effort| effort.to_string());
                true
            }
            EventPayload::SessionReloaded {
                reasoning_effort_cleared: true,
                ..
            } => {
                self.effort = None;
                true
            }
            EventPayload::DeveloperMessage {
                content, trigger, ..
            } => {
                // A harness wake is not a line the person typed: it has no user
                // mark, carries no attachments or slash commands, and is drawn
                // as what activated the harness rather than as the full prompt
                // the model received.
                let (kind, text) = match trigger {
                    Some(trigger) => (NoteKind::Wake, wake_caption(&trigger)),
                    None => (NoteKind::Remark, content),
                };
                self.push_block(Block::Note { kind, text });
                self.reply = None;
                true
            }
            EventPayload::UserMessage {
                content, steered, ..
            } => {
                let text = content
                    .iter()
                    .filter_map(|part| match part {
                        ContentPart::Text { text } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
                let attachments: Vec<Attachment> =
                    content.iter().filter_map(Attachment::of).collect();
                let (typed, files) = match mention::split(&text) {
                    Some((typed, files)) => (typed.into_owned(), files),
                    None => (text.clone(), Vec::new()),
                };
                if steered {
                    self.committed_steer(&typed);
                }
                if let Some(name) = skill_turn(&text) {
                    self.push_block(Block::Skill {
                        name: name.to_owned(),
                    });
                } else if !typed.trim().is_empty() || !attachments.is_empty() {
                    // A message of files alone is still a turn: dropping it
                    // would leave the reply that answers it with nothing above.
                    // What was said about the line goes under the line it is about.
                    let notes = self
                        .mention_notes
                        .iter()
                        .position(|(line, _)| accepted(line, &typed))
                        .map(|at| self.mention_notes.remove(at).1)
                        .unwrap_or_default();
                    self.push_block(Block::User {
                        text: typed,
                        ran: true,
                        files,
                        attachments,
                    });
                    for note in notes {
                        self.warning(note);
                    }
                }
                self.reply = None;
                true
            }
            EventPayload::TurnStarted { turn_id } => {
                // Nothing has arrived yet, so the most the surface can say is that
                // it is working on it. The turn's own clock starts here, before
                // the first byte of anything, because that wait is the one a
                // person is sitting through.
                self.set_status(Status::Working);
                self.turn = Some(turn_id);
                self.turn_start = self.blocks.len();
                self.turn_since = Some(Instant::now());
                self.turn_ms = Some(0);
                self.thinking = None;
                // The turn that just started is the oldest one waiting, and the
                // dock above the field drops it rather than keeping a copy of
                // what the transcript now shows as a turn.
                if !self.queued.is_empty() {
                    self.queued.remove(0);
                }
                true
            }
            EventPayload::ModelRetry { attempt, .. } => {
                // Each attempt starts from nothing, the way the core resets its
                // own partial reply: what the attempt before this one streamed is
                // not part of the answer, so it goes with the block that held it.
                self.restart_reply();
                self.set_status(Status::Retrying(attempt));
                true
            }
            EventPayload::Transient(TransientPayload::ModelDelta {
                reasoning,
                text,
                tool_call_delta,
                ..
            }) => {
                // A delta carries a thought, a word, or a fragment of the call the
                // model is writing, and each is a different thing happening, so each
                // says a different word. The scroll is left alone by all three: a
                // reader who paged up is anchored to the row they are on, and a
                // delta does not pull them back to a reply they are not reading.
                let mut changed = false;
                if let Some(reasoning) = reasoning.filter(|text| !text.is_empty()) {
                    self.thought_text().push_str(&reasoning);
                    self.set_status(Status::Thinking);
                    changed = true;
                }
                if let Some(text) = text.filter(|text| !text.is_empty()) {
                    self.reply_text().push_str(&text);
                    self.set_status(Status::Working);
                    changed = true;
                }
                if let Some(delta) = tool_call_delta {
                    changed |= self.compose(&delta);
                    self.set_status(Status::Executing);
                }
                changed
            }
            EventPayload::ModelResponse {
                blocks,
                thought_ms,
                usage,
                ..
            } => {
                self.usage = Some(usage);
                let message = servo_agent_sdk::Message::assistant_blocks(blocks.clone());
                let text = message.text();
                let reasoning = message.reasoning();
                // The reply is authoritative: a delta lost to a lag is made good by
                // what the response says the message was, and a retry that ends
                // with no text at all replaces what the attempt before it streamed.
                // A tool-call-only response has no reply at all: opening an empty
                // one would split the working group around a row nothing draws.
                let has_reply = !text.trim().is_empty()
                    || reasoning
                        .as_deref()
                        .is_some_and(|reasoning| !reasoning.trim().is_empty());
                let existing = self
                    .reply
                    .filter(|&at| matches!(self.blocks.get(at), Some(Block::Reply { .. })));
                let at = existing.or_else(|| has_reply.then(|| self.reply_slot()));
                if let Some(at) = at {
                    self.mark(at);
                    if let Some(Block::Reply {
                        text: said,
                        reasoning: thought,
                        thought: clock,
                        reasoning_tokens,
                        ..
                    }) = self.blocks.get_mut(at)
                    {
                        *said = text;
                        *thought = reasoning.unwrap_or_default();
                        // The measured wait travels with the response, because it is
                        // the only copy a resumed session ever sees: the deltas that
                        // measured it live are not in the log.
                        if let Some(thought_ms) = thought_ms {
                            *clock = Some(Duration::from_millis(thought_ms));
                        }
                        *reasoning_tokens = usage.reasoning_tokens;
                    }
                }
                // The response's measurement is the exact window; settling the
                // local clock after it would replace that number with arrival
                // time. Close the window without overwriting what the response
                // just supplied.
                if thought_ms.is_some() {
                    self.thinking = None;
                }
                self.finish_reply();
                true
            }
            EventPayload::ModelError { message, .. } => {
                // The attempt stopped streaming without a response. Close the
                // open reply and its clock before recording the failure, and
                // withdraw calls that never started: no later event finishes them.
                // The slot stays open because a partial reply can follow the
                // error, and it belongs above the failure it came from.
                self.drop_composing();
                self.close_reply();
                self.push_block(Block::Failure {
                    problem: format!("the model failed: {message}"),
                    hint: None,
                });
                true
            }
            EventPayload::ToolStarted {
                call_id,
                description,
                command,
                ..
            } => {
                self.set_status(Status::Executing);
                // A call the model was writing has the row it was written on, and
                // starting it is that call beginning to run rather than a second
                // block saying the same thing: the row turns from its being
                // composed into it running, in the place the reader watched it fill
                // in. A call that arrives with nothing composed — a replay, or a
                // provider that sent no fragments — opens its own row.
                if person {
                    self.person = Some(call_id.clone());
                }
                let tool = Tool {
                    call_id,
                    description,
                    description_placeholder: false,
                    command,
                    output: String::new(),
                    state: ToolState::Running,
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
                    phase: 0,
                    started: Some(Instant::now()),
                    person,
                    questions: 0,
                    background_jobs: 0,
                };
                match self.started_call(&tool.call_id) {
                    Some(at) => {
                        self.mark(at);
                        self.blocks[at] = Block::Tool(tool);
                    }
                    None => self.push_block(Block::Tool(tool)),
                }
                if !person {
                    self.finish_reply();
                }
                true
            }
            EventPayload::Transient(TransientPayload::ToolOutput { call_id, data }) => {
                let Some(at) = self.tool(&call_id) else {
                    return false;
                };
                let Some(Block::Tool(tool)) = self.blocks.get_mut(at) else {
                    return false;
                };
                tool.output.push_str(&data);
                // Counted as it arrives, not read back off the window: what the
                // window holds is what is left after the cut, and the size of the
                // output is the size it all came to.
                let seen = tool.output_bytes.unwrap_or(0) + data.len() as u64;
                tool.output_bytes = Some(seen);
                tool.output_newlines += data.bytes().filter(|byte| *byte == b'\n').count() as u64;
                // Cut the way a finished result is cut, so a line that ends on
                // the window's edge is not what is left of the output.
                if tool.output.len() > TAIL {
                    tool.output = tail(&tool.output);
                }
                tool.output_whole = tool.output.len() as u64 == seen;
                let from = group_start_at(&self.blocks, self.transcript, at);
                self.mark(from);
                true
            }
            EventPayload::ToolFinished {
                call_id,
                outcome:
                    servo_agent_sdk::protocol::ExecOutcome {
                        exit_code,
                        timed_out,
                        interrupted,
                        duration_ms,
                        output_inline,
                        output_path,
                        output_bytes,
                        output_lines,
                        binary,
                        ..
                    },
                ..
            } => {
                // A call that never started can still finish: malformed arguments
                // take that path, and what the executor said about them is the only
                // record of why the command did not run.
                if self.tool(&call_id).is_none() {
                    let said = output_inline.trim();
                    if !said.is_empty() {
                        self.push_block(Block::Failure {
                            problem: said.to_owned(),
                            hint: None,
                        });
                    }
                    self.after_command(person);
                    return true;
                }
                let Some(at) = self.tool(&call_id) else {
                    return false;
                };
                let replaying = self.replaying;
                let Some(Block::Tool(tool)) = self.blocks.get_mut(at) else {
                    return false;
                };
                tool.exit = exit_code;
                tool.duration_ms = Some(duration_ms);
                // The person's own command is drawn open from the first row, and what it
                // printed was redacted on the way here: the capture on disk is the
                // output as it was, so a block that read it back would show what the
                // redaction had held out. Its inline text is the whole of what is
                // drawn, and the capture stays for whoever opens it by name.
                tool.output_path = if person { None } else { output_path };
                tool.output_bytes = Some(output_bytes);
                tool.output_lines = Some(output_lines);
                tool.binary = binary;
                // Core keeps a result inline whole when it fits its own budget and
                // writes a capture when it does not: with nothing to point at, what
                // arrived here is the only copy there is, so it is kept entire and
                // the collapsed preview is what limits the drawing.
                let captured = tool.output_path.is_some();
                // A resume replays every tool block before the first frame, and
                // reading each capture there would make the first frame wait on the
                // disk for history nobody has opened. The log's inline text is the
                // collapsed preview; the capture is read when the block is expanded.
                let deferred = replaying && captured;
                // A block expanded while its command ran reads the capture as soon
                // as there is one: the preview it started with is the collapsed
                // view, and it is not what the user asked to see.
                let expanded = if tool.expanded && !deferred {
                    tool.output_path
                        .as_deref()
                        .and_then(|path| read_tail(path, EXPAND))
                } else {
                    None
                };
                // A result core could not keep inline whole is a capture with an
                // omission note leading its inline text: a first line past the
                // budget leaves the note followed by the preserved tail. The capture
                // is the output, so a bounded tail of it is what a collapsed block
                // draws -- read only when the note leads, so a hook's rewrite and a
                // binary's summary stay the text they were written as.
                let collapsed = || {
                    if deferred {
                        return (tail(&output_inline), false);
                    }
                    match (captured, is_omission(&output_inline)) {
                        (true, true) => tool
                            .output_path
                            .as_deref()
                            .and_then(|path| read_tail(path, TAIL as u64))
                            .unwrap_or_else(|| (tail(&output_inline), false)),
                        // A capture holds the output and the preview is of it, so
                        // this text is a preview however much of it a hook rewrote.
                        (true, false) => (tail(&output_inline), false),
                        (false, _) => (output_inline.clone(), true),
                    }
                };
                tool.output_head = if !deferred && captured && is_omission(&output_inline) {
                    tool.output_path
                        .as_deref()
                        .and_then(|path| read_head(path, TAIL))
                        .unwrap_or_else(|| head(&output_inline))
                } else {
                    head(&output_inline)
                };
                (tool.output, tool.output_whole) = expanded.unwrap_or_else(collapsed);
                // An exit code has to say zero to be a success: a command killed by
                // a signal and one the executor could not launch have none.
                tool.state = if interrupted {
                    ToolState::Stopped
                } else if timed_out || exit_code != Some(0) {
                    ToolState::Failed
                } else {
                    ToolState::Ok
                };
                // The command is done, so the session is waiting on the model again
                // even if the next response is slow to arrive. The turn's clock is
                // the one that counts that wait; a reply's is the thought it spent,
                // and is opened by the thought itself.
                self.after_command(person);
                let from = group_start_at(&self.blocks, self.transcript, at);
                self.mark(from);
                true
            }
            // A session that was closed mid-turn leaves a process group behind,
            // and the next surface to open it either stopped it or could not say
            // it did. Both are worth a line: the second one may still be changing
            // the workspace, and nothing else in this transcript says so.
            EventPayload::CommandInvoked {
                call_id: Some(call_id),
                invocation_id,
                name,
                argv,
            } if name == "job" && argv.first().is_some_and(|arg| arg == "start") => {
                self.job_starts.insert(invocation_id, call_id);
                false
            }
            EventPayload::CommandFinished {
                invocation_id,
                exit_code,
                ..
            } => {
                let Some(call_id) = self.job_starts.remove(&invocation_id) else {
                    return false;
                };
                exit_code == 0 && self.count_background_job(&call_id)
            }
            EventPayload::CommandReaped {
                pid,
                outcome,
                reason,
                session_id,
            } => {
                // A descendant's leftover is named for it: "the last session" is
                // the resumed session's own predecessor, which did not leave it.
                // The id comes out of a log file, so a terminal sequence in it is
                // dropped rather than drawn.
                let owner = match session_id {
                    Some(session) => {
                        format!("session {}", display_safe(session.as_str()))
                    }
                    None => "the last session".to_owned(),
                };
                // Stopping the leftover is the machine tidying up after itself,
                // and it worked; failing to confirm it is a thing to look twice
                // at, because nothing else on the surface says the workspace may
                // still be changing under it.
                match outcome {
                    ReapOutcome::Stopped => self.remark(format!(
                        "stopped the command {owner} left running (process group {pid})"
                    )),
                    ReapOutcome::Unverified => {
                        let reason = reason.as_deref().unwrap_or("it could not be confirmed");
                        self.warning(format!(
                            "could not confirm the command {owner} left was stopped ({reason}): process group {pid} may still be running"
                        ));
                    }
                    _ => {}
                }
                true
            }
            EventPayload::ToolVetoed {
                call_id,
                plugin,
                reason,
            } => {
                self.push_block(Block::Failure {
                    problem: format!("{plugin} refused a command: {reason}"),
                    hint: None,
                });
                let _ = call_id;
                self.drop_composing();
                self.finish_reply();
                true
            }
            // A fault is reported as a warning rather than a failure block: a
            // fail-open hook is turned off while the turn goes on, and a
            // fail-closed one stops or denies an action without failing the turn's
            // log entry. A failure block would draw a fatal-looking red over what
            // the loop handled.
            EventPayload::PluginError {
                plugin,
                point,
                message,
            } => {
                self.warning(format!("{plugin} failed at {}: {message}", point.as_str()));
                true
            }
            EventPayload::ChildSpawned { child_id, .. } => {
                self.remark(format!("started session {child_id}"));
                true
            }
            EventPayload::TurnFinished {
                turn_id,
                reason,
                stopped_by,
            } => {
                self.approval = None;
                self.clear_questions();
                // What the turn did not read, the session runs next as turns of
                // their own, ahead of what was queued behind it. The dock says the
                // same: those lines are queued now, in the order they were typed.
                // Only this turn's: a line the next turn has already taken is that
                // turn's to read, and this `turn.finished` may be still on its way
                // to a surface the session has moved past.
                let (unread, others): (Vec<_>, Vec<_>) = std::mem::take(&mut self.steering)
                    .into_iter()
                    .partition(|line| line.turn == turn_id);
                self.steering = others;
                self.queued
                    .splice(0..0, unread.into_iter().map(|line| line.text));
                // Queued turns are counted by their own `TurnStarted`, so finishing
                // one must not decrement another turn's place in the queue. A turn
                // that started before this one finished is already streaming, and
                // closing its reply would split it in two.
                self.last = Some(reason);
                if self.turn.as_ref().is_none_or(|current| current == &turn_id) {
                    self.turn = None;
                    self.turn_start = self.blocks.len();
                    self.drop_composing();
                    self.finish_reply();
                    self.turn_since = None;
                    self.turn_ms = None;
                    // A turn accepted behind this one is still owed, so the
                    // surface stays busy until that one starts, and its own clock
                    // starts with it.
                    self.set_status(if !self.queued.is_empty() {
                        Status::Working
                    } else {
                        Status::Idle
                    });
                }
                if let Some(stopped) = stopped_by {
                    // Asked for and not done: the turn ends here, whatever was
                    // being written is finished, so the turn's own failure shape
                    // is what it takes.
                    self.push_block(Block::Failure {
                        problem: format!("{} stopped the turn: {}", stopped.plugin, stopped.reason),
                        hint: None,
                    });
                }
                true
            }
            EventPayload::Warning { message, .. } => {
                self.warning(message);
                true
            }
            EventPayload::ApprovalRequested {
                approval_id,
                call_id,
                detail,
                ..
            } => {
                let command = self.blocks.iter().rev().find_map(|block| match block {
                    Block::Tool(tool) if tool.call_id == call_id => Some(tool.command.clone()),
                    _ => None,
                });
                self.approval = Some(Approval::new(approval_id, &detail, command.as_deref()));
                true
            }
            EventPayload::ApprovalResolved { approval_id, .. } => {
                let resolved = self
                    .approval
                    .take_if(|approval| approval.id == approval_id)
                    .is_some();
                if resolved {
                    self.show_next_question();
                }
                resolved
            }
            EventPayload::QuestionRequested {
                question_id,
                call_id,
                question,
                title,
                choices,
                multiple,
            } => {
                let counted = self.count_question(&call_id);
                if self.replaying {
                    return counted;
                }
                if self.question.is_none() && self.approval.is_none() {
                    self.question = Some(Question::new(
                        question_id,
                        question,
                        title,
                        choices,
                        multiple,
                    ));
                } else {
                    self.questions.push_back(WaitingQuestion {
                        id: question_id,
                        text: question,
                        title,
                        choices,
                        multiple,
                    });
                }
                true
            }
            EventPayload::QuestionResolved { question_id, .. } => {
                if self.replaying {
                    return false;
                }
                let mut changed = false;
                if self
                    .question
                    .as_ref()
                    .is_some_and(|question| question.id == question_id)
                {
                    self.question = None;
                    changed = true;
                }
                let queued = self.questions.len();
                self.questions.retain(|question| question.id != question_id);
                changed |= self.questions.len() != queued;
                if changed {
                    self.show_next_question();
                }
                changed
            }
            _ => false,
        }
    }

    /// Count one question against the call running it, when that call has a row.
    fn count_question(&mut self, call_id: &CallId) -> bool {
        let Some(at) = self.tool(call_id) else {
            return false;
        };
        let Some(Block::Tool(tool)) = self.blocks.get_mut(at) else {
            return false;
        };
        tool.questions += 1;
        let from = group_start_at(&self.blocks, self.transcript, at);
        self.mark(from);
        true
    }

    /// Put the next queued owner question on screen once nothing more urgent is
    /// there, keeping its draft (if one was already started) untouched.
    fn show_next_question(&mut self) {
        if self.question.is_some() || self.approval.is_some() {
            return;
        }
        if let Some(next) = self.questions.pop_front() {
            self.question = Some(Question::new(
                next.id,
                next.text,
                next.title,
                next.choices,
                next.multiple,
            ));
        }
    }

    /// Drop every open and queued question, including the draft being typed.
    fn clear_questions(&mut self) {
        self.question = None;
        self.questions.clear();
    }

    /// Count a nested `job start` invocation against the call that hosted it.
    ///
    /// The invocation can close just after its bash call has finished, so both a
    /// running and a succeeded call are still eligible.
    fn count_background_job(&mut self, call_id: &CallId) -> bool {
        let Some(at) = self.blocks.iter().rposition(|block| {
            matches!(block, Block::Tool(tool)
                if &tool.call_id == call_id
                    && matches!(tool.state, ToolState::Running | ToolState::Ok))
        }) else {
            return false;
        };
        let Some(Block::Tool(tool)) = self.blocks.get_mut(at) else {
            return false;
        };
        tool.background_jobs += 1;
        let from = group_start_at(&self.blocks, self.transcript, at);
        self.mark(from);
        true
    }

    /// The thought being written, started if the model has begun a reply.
    ///
    /// A thought and a reply body are one block, because they are one turn: the
    /// reasoning is what the model did before it said anything, so it belongs above
    /// the words rather than in a block of its own that the words then follow.
    fn thought_text(&mut self) -> &mut String {
        let at = self.reply_slot();
        self.mark(group_start_at(&self.blocks, self.transcript, at));
        // Each stretch of reasoning is its own window. A turn thinks, acts, and
        // thinks again, and a thought that opens while the last one is still open
        // is the same thought still being written; one that opens after the model
        // has said something or written a call is a second thought, and a clock
        // left closed over it would report the first one's number while the second
        // one streams — which is the row above the words claiming the thinking is
        // over as the thinking arrives under it.
        let fresh = self.thinking.is_none();
        if fresh {
            self.thinking = Some(Instant::now());
        }
        match &mut self.blocks[at] {
            Block::Reply {
                reasoning,
                running,
                thought,
                reasoning_tokens,
                thinking,
                ..
            } => {
                *running = true;
                if fresh {
                    *thought = Some(Duration::ZERO);
                    *reasoning_tokens = None;
                }
                *thinking = true;
                reasoning
            }
            _ => unreachable!("the slot is a reply"),
        }
    }

    /// The reply being written, started if the model has begun one.
    fn reply_text(&mut self) -> &mut String {
        let at = self.reply_slot();
        self.mark(at);
        // The words end the thought's window: from here the model is answering, and
        // a clock still counting would say it is still thinking over an answer it had
        // already begun.
        self.settle_thought();
        match &mut self.blocks[at] {
            Block::Reply { text, running, .. } => {
                *running = true;
                text
            }
            _ => unreachable!("the slot is a reply"),
        }
    }

    /// Fold one fragment of the call the model is writing in.
    ///
    /// The fragment opens a row on the first one that says what the command is, or
    /// as soon as a bash call is named, and grows that row from then on: the point
    /// of drawing it is that the wait for a call to finish being written is the
    /// longest unexplained silence in a turn.
    fn compose(&mut self, delta: &ToolCallDelta) -> bool {
        // A call is the answer taking shape, not more thinking: whatever window the
        // thought opened closes here, or the clock would count the call as thought.
        self.settle_thought();
        let at = match self
            .composing
            .iter()
            .position(|call| call.index == delta.index)
        {
            Some(at) => at,
            None => {
                self.composing.push(ComposingCall::new(delta.index));
                self.composing.len() - 1
            }
        };
        let call = &mut self.composing[at];
        call.merge(delta);
        if let Some(id) = &delta.id {
            call.call_id = Some(id.clone());
        }
        let command = call.call.command();
        // The description is written after the command it describes as often as
        // before it, so the head is read on every fragment and not only when the
        // row first opens: a row that kept the stand-in after the model said what
        // it meant would be showing the wrong label for the rest of the call.
        let said = call.said_text();
        let placeholder = said.is_none();
        let has_said = said.is_some();
        let head = match said {
            Some(said) => said.to_owned(),
            None if call.call.is_bash() => "Writing bash command...".to_owned(),
            None => "Writing a command".to_owned(),
        };
        let slot = call.block;
        // The model may say what it is about to do before it says how, and the
        // sentence is the row's label either way, so it opens the row on its own:
        // waiting for the command would keep the model's own words off the screen
        // for exactly as long as they are the only thing it has said. A named bash
        // call opens at once with the placeholder, before either has arrived.
        let opens = command.is_some() || has_said || call.call.is_bash();
        match slot {
            Some(slot) => {
                // Whatever arrived, the row already on screen says the same thing
                // and no more: a call that described itself first gets its command
                // here, and one that ran its command first gets its description.
                self.mark(slot);
                if let Some(Block::Tool(tool)) = self.blocks.get_mut(slot) {
                    if let Some(command) = command {
                        tool.command = command;
                    }
                    tool.description = head;
                    tool.description_placeholder = placeholder;
                }
                true
            }
            None if opens => {
                // The call has no id of its own until the fragment that carries
                // one lands, and an empty id is one no real call can have.
                let call_id = call.call_id.clone().unwrap_or_else(|| CallId::new(""));
                if let Some(writing) = self.composing.get_mut(at) {
                    writing.block = Some(self.blocks.len());
                }
                self.push_block(Block::Tool(Tool {
                    call_id,
                    description: head,
                    description_placeholder: placeholder,
                    command: command.unwrap_or_default(),
                    output: String::new(),
                    state: ToolState::Composing,
                    exit: None,
                    duration_ms: None,
                    output_bytes: None,
                    output_newlines: 0,
                    output_lines: None,
                    output_head: String::new(),
                    output_path: None,
                    output_whole: true,
                    binary: false,
                    expanded: false,
                    phase: 0,
                    started: None,
                    person: false,
                    questions: 0,
                    background_jobs: 0,
                }));
                self.mark(self.blocks.len());
                true
            }
            // A call whose arguments say nothing yet has nothing to draw, and a row
            // with neither a command nor a sentence on it is noise in a transcript.
            None => false,
        }
    }

    /// The row the running call `call_id` was composed on, if it was composed.
    ///
    /// Matched by id where the fragment carried one, and otherwise by being the
    /// only call still waiting to start: a provider that streams no id until the
    /// call is complete leaves nothing but the order to go on, and the calls are
    /// written in the order they are started.
    fn started_call(&mut self, call_id: &CallId) -> Option<usize> {
        let named = self
            .composing
            .iter()
            .position(|call| call.call_id.as_ref() == Some(call_id));
        let at = named.or_else(|| self.composing.iter().position(|call| call.block.is_some()))?;
        let call = self.composing.remove(at);
        call.block
    }

    /// Withdraw the calls that were being written and never started.
    ///
    /// A round that ends, fails, or is retried leaves any call it had not started
    /// behind, and the session will never run one: a row saying `· cargo test` in a
    /// transcript where no such command ran is a claim about the workspace that is
    /// not true.
    fn drop_composing(&mut self) {
        let mut going: Vec<usize> = std::mem::take(&mut self.composing)
            .into_iter()
            .filter_map(|call| call.block)
            .filter(|at| {
                matches!(self.blocks.get(*at), Some(Block::Tool(tool)) if tool.state == ToolState::Composing)
            })
            .collect();
        // Highest first: taking one row out moves every row below it up, so a
        // saved index only still names its own block while nothing beneath has
        // gone yet.
        going.sort_unstable_by(|a, b| b.cmp(a));
        for at in going {
            self.remove_block(at);
        }
    }

    /// Take one block out, keeping every saved block index naming its own block.
    fn remove_block(&mut self, at: usize) {
        let group = group_start_at(&self.blocks, self.transcript, at);
        self.blocks.remove(at);
        self.reply = shifted(self.reply, at);
        self.expanded_reply = shifted(self.expanded_reply, at);
        if self.expanded_group == Some(at) {
            self.expanded_group = None;
        } else {
            self.expanded_group = shifted(self.expanded_group, at);
        }
        self.command = shifted(self.command, at);
        if self.turn_start > at {
            self.turn_start -= 1;
        }
        self.mark(group.min(at));
        self.refresh_frozen();
    }

    /// Stop the reply that is streaming without closing its slot.
    fn close_reply(&mut self) {
        self.settle_thought();
        if let Some(at) = self.reply {
            self.mark(group_start_at(&self.blocks, self.transcript, at));
            if let Some(Block::Reply {
                running, thinking, ..
            }) = self.blocks.get_mut(at)
            {
                *running = false;
                *thinking = false;
            }
        }
    }

    /// The reply is over: it keeps its text, and the next one gets its own block.
    ///
    /// A call it composed is not withdrawn here: the reply being complete is what
    /// makes the call runnable, and the pre-tool hooks between the two can take a
    /// moment. Only what the turn leaves behind is taken back.
    fn finish_reply(&mut self) {
        self.close_reply();
        self.reply = None;
    }

    /// Withdraw what an attempt streamed, so the next one starts from nothing.
    fn restart_reply(&mut self) {
        self.thinking = None;
        self.drop_composing();
        let Some(at) = self.reply.take() else {
            return;
        };
        if !matches!(self.blocks.get(at), Some(Block::Reply { .. })) {
            return;
        }
        self.mark(at);
        let in_group = self.expanded_group.is_some_and(|start| {
            units(&self.blocks, self.transcript).iter().any(|unit| {
                matches!(unit, Unit::Group { start: group, end } if *group == start && *group <= at && at < *end)
            })
        });
        if at + 1 == self.blocks.len() {
            self.remove_block(at);
        } else if let Some(Block::Reply {
            text,
            reasoning,
            running,
            thought,
            reasoning_tokens,
            thinking,
            ..
        }) = self.blocks.get_mut(at)
        {
            // A command block was appended after the reply started, so the block
            // keeps its place and loses its text — and the thought that led to it,
            // which is what the retry is redoing. The clock it took goes with it: the
            // next attempt thinks again, and it is that thought the row reports.
            text.clear();
            reasoning.clear();
            *thought = None;
            *reasoning_tokens = None;
            *thinking = false;
            *running = false;
            // A reply with no reasoning is not open to `Ctrl+O` any more.
            if self.expanded_reply == Some(at) {
                self.expanded_reply = None;
            }
            if self.command == Some(at) {
                self.command = None;
            }
        }
        if in_group {
            self.expanded_group = None;
        }
    }

    /// Where the reply being written goes, appending one when it is not open.
    fn reply_slot(&mut self) -> usize {
        if let Some(at) = self.reply
            && matches!(self.blocks.get(at), Some(Block::Reply { .. }))
        {
            return at;
        }
        let at = self.blocks.len();
        self.push_block(Block::Reply {
            text: String::new(),
            reasoning: String::new(),
            running: true,
            thought: None,
            thinking: false,
            reasoning_tokens: None,
        });
        self.reply = Some(at);
        at
    }

    /// The block `call_id` names, if the call it names is still running.
    ///
    /// An id can be used more than once in a session, so a finish that arrives
    /// after a second call took the same id belongs to the second block. A call
    /// that is not running is not a match: a finish for an id with nothing in
    /// flight is one that never started, and the block an earlier call with that id
    /// left behind is a finished command, not where its result belongs.
    fn tool(&mut self, call_id: &CallId) -> Option<usize> {
        let at = self.blocks.iter().rposition(|block| {
            matches!(block, Block::Tool(tool)
                if &tool.call_id == call_id && tool.state == ToolState::Running)
        })?;
        self.mark(at);
        Some(at)
    }

    /// What a line that opens with `!` asks for: its words, run as a command.
    ///
    /// Only a `!` that was typed counts, and a space before it makes the line the
    /// model's, which is how a line that really begins with one is sent. A command
    /// runs between turns: the session is working for the model, or waiting for
    /// it, and one command at a time is what it can run, so a line that cannot go
    /// yet stays where it was typed.
    ///
    /// A command that has text behind a placeholder in it is not run on the Enter
    /// that would have sent it: the line comes back with the text in full, so what
    /// runs is what was read. Text pasted from a page is not always the text the page
    /// showed, and a command is the one place that matters.
    fn shell(&mut self, line: String, hides: bool) -> Action {
        if hides {
            self.warning(
                "A pasted block is part of this command, so it is shown in full: read it, then press Enter to run it",
            );
            self.input.replace(line);
            return Action::None;
        }
        let command = line.strip_prefix('!').unwrap_or(&line).trim();
        if command.is_empty() {
            self.report(
                "there is no command after the `!`",
                Some("type the command after it, as in `!ls`".to_owned()),
            );
            return Action::None;
        }
        if self.status.busy() {
            self.warning("A turn is running: `!` runs a command between turns, once it has ended");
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
        if self.status.busy() {
            self.warning("A turn is running: the editor opens between turns, once it has ended");
            return Action::None;
        }
        Action::Edit
    }

    /// What the editor left in the line: the draft, from where it was.
    pub(crate) fn edited(&mut self, text: String) {
        self.input.replace(text);
        self.history.reset();
    }

    /// Paste into the field.
    ///
    /// While the approval box is up it takes the field's place and its keys, and a
    /// paste is not an answer to it: it is dropped as the typing it stands for is,
    /// rather than landing in a field nobody can see. An owner question takes the
    /// paste as its answer's draft; a floated answer alone is modal in the same way
    /// as approval, and a paste is no more a key it answers to than a letter is.
    pub(crate) fn paste(&mut self, text: &str) {
        if self.approval.is_some() {
            return;
        }
        if let Some(question) = &mut self.question {
            if question.is_choice() {
                if question.context_focused {
                    question.context.paste(text);
                }
            } else {
                question.answer.paste(text);
                question.blank = false;
            }
        } else if self.aside.is_none() && !self.force_stop {
            self.input.paste(text);
        }
    }

    /// Turn what is in the field into the next action, leaving the field empty.
    ///
    /// `alternate` is the key that does the other thing than the setting says. It
    /// only matters while a turn runs: with nothing running there is no turn to
    /// steer, so both keys start one.
    fn submit(&mut self, alternate: bool) -> Action {
        if self.input.is_empty() {
            return Action::None;
        }
        let hides = !self.input.held().is_empty();
        let draft = self.input.take_draft();
        // A line that opens with a slash is the surface's, not the model's:
        // it runs here, and the session never hears about it. A slash that was
        // pasted is not a command the person typed: a path pasted into the field is
        // text for the model, not a command that does not exist.
        let typed = draft.typed_at(0);
        if typed && draft.text.starts_with('/') {
            return Action::Slash(draft.text);
        }
        if typed && draft.text.starts_with('!') {
            return self.shell(draft.text, hides);
        }
        // The files the line names are read now, while the person is looking, and
        // follow the line to the session. The line itself stays as typed: it is
        // what the history keeps and what the docks show.
        let named = mention::attach(&draft, &self.workspace, &self.protected);
        self.attached = (!named.suffix.is_empty()).then_some(named.suffix);
        let line = draft.text;
        if !named.warnings.is_empty() {
            self.mention_notes.push((line.clone(), named.warnings));
        }
        let mode = match alternate {
            true => self.submit_while_running.inverse(),
            false => self.submit_while_running,
        };
        match self.status.busy() && mode == SubmitWhileRunning::Steer {
            true => Action::Steer(line),
            false => Action::Send(line),
        }
    }

    /// What goes to the session for `line`, the line the surface just handed to
    /// the frontend: the line, and after it the files it named.
    pub(crate) fn wire(&mut self, line: &str) -> String {
        match self.attached.take() {
            Some(files) => format!("{line}{files}"),
            None => line.to_owned(),
        }
    }

    /// Send what is in the line, if anything is.
    ///
    /// A line typed while a reply is still arriving joins the queue: the reply it
    /// was typed over stays where it is, and the next turn's events establish the
    /// state of the next one.
    pub(crate) fn sent(&mut self, line: String) {
        self.history.push(&line).ok();
        self.queue(line);
    }

    /// A turn a command sent for the person, shown in the dock as the line they
    /// typed to run it.
    ///
    /// The line is already in recall from [`App::slashed`], and what the session
    /// receives can be far longer than anything typed (a whole skill), so the dock
    /// names the command and the transcript shows the turn once it starts.
    pub(crate) fn sent_by_command(&mut self, line: String) {
        self.queue(line);
    }

    fn queue(&mut self, line: String) {
        self.queued.push(line);
        // The session owes a turn from the moment it is accepted. Nothing else
        // says so until its `TurnStarted` arrives, and until then ctrl-c would
        // quit the surface instead of stopping the turn.
        if !self.status.busy() {
            self.status = Status::Thinking;
        }
    }

    /// Book a line `steer` was handed where the session says it went.
    ///
    /// A turn that had already decided its last reply, or none running at all,
    /// cannot take a line, and the session queues it instead: it waits in the dock
    /// a sent line does.
    pub(crate) fn delivered(&mut self, line: String, delivery: &Delivery) {
        match delivery {
            Delivery::Steered(turn) => self.steered(line, turn.clone()),
            Delivery::Queued(_) | _ => self.sent(line),
        }
    }

    /// A line the running turn took: it waits in the steering dock until the turn
    /// commits it, which can be a whole model round away.
    ///
    /// Unlike [`App::sent`] it starts nothing, so the status is the running
    /// turn's own and stays that way.
    pub(crate) fn steered(&mut self, line: String, turn: TurnId) {
        self.history.push(&line).ok();
        self.steering.push(SteeredLine { turn, text: line });
    }

    /// Take the line a committed steered message answers out of the dock.
    ///
    /// The message belongs to the turn that is running, so only that turn's lines
    /// are candidates: a line another turn took is not this message's to clear.
    /// Among them the one with the same words goes first, and the oldest otherwise,
    /// because the committed words have been through redaction and hooks and the
    /// line in the dock is what was typed.
    fn committed_steer(&mut self, text: &str) {
        let Some(turn) = self.turn.clone() else {
            return;
        };
        let mine = |line: &SteeredLine| line.turn == turn;
        let at = self
            .steering
            .iter()
            .position(|line| mine(line) && line.text == text)
            .or_else(|| self.steering.iter().position(mine));
        if let Some(at) = at {
            self.steering.remove(at);
        }
    }

    /// A block a command printed.
    pub(crate) fn said(&mut self, markdown: &str) {
        self.push_block(Block::Output(markdown.to_owned()));
    }

    /// The machine saying what it did to itself — a session started, a leftover
    /// command stopped — rather than anything the person has to act on.
    pub(crate) fn remark(&mut self, text: impl Into<String>) {
        self.note(NoteKind::Remark, text);
    }

    /// The surface is waiting on the person, and says so in its own mark.
    pub(crate) fn question(&mut self, text: impl Into<String>) {
        self.note(NoteKind::Question, text);
    }

    /// Something to look twice at that did not stop what was asked. A problem
    /// that did is [`App::failed`].
    pub(crate) fn warning(&mut self, text: impl Into<String>) {
        self.note(NoteKind::Warning, text);
    }

    fn note(&mut self, kind: NoteKind, text: impl Into<String>) {
        self.push_block(Block::Note {
            kind,
            text: text.into(),
        });
    }

    /// A line the surface could not run.
    ///
    /// Both halves are decided in one place: the failure is printed, and the turn
    /// that asked for it loses its green mark in the same call, so a failure and
    /// the turn it belongs to cannot contradict each other. The step under the
    /// problem is optional, because not every failure has one that is the surface's
    /// to give.
    pub(crate) fn failed(&mut self, problem: impl Into<String>, hint: Option<String>) {
        if let Some(at) = self
            .blocks
            .iter()
            .rposition(|block| matches!(block, Block::User { .. }))
        {
            if let Some(Block::User { ran, .. }) = self.blocks.get_mut(at) {
                *ran = false;
            }
            // The band is drawn, so the mark it was drawn with is stale: the
            // cache has to be told which block changed, or the row keeps the
            // green diamond the failure just took away.
            self.mark(at);
        }
        self.report(problem, hint);
    }

    /// A failure no turn of the person's is to blame for: a key that could do
    /// nothing, a command that could not be started. It is drawn as every failure
    /// is, and the turn above it keeps the mark it earned.
    pub(crate) fn report(&mut self, problem: impl Into<String>, hint: Option<String>) {
        self.push_block(Block::Failure {
            problem: problem.into(),
            hint,
        });
    }

    /// A prompt the surface did not send, put back in the field with the reason
    /// printed above it, so Enter tries it again.
    ///
    /// The failure is printed as [`App::failed`] prints one, but no line on screen
    /// is marked with it: the prompt never became a turn, and the last line that
    /// did run is not the one that failed.
    pub(crate) fn unsent(&mut self, line: String, problem: impl Into<String>) {
        // What was said about the line goes back with it: the next Enter reads it
        // again and says it again, and a note left behind would be said twice.
        self.mention_notes.retain(|(noted, _)| *noted != line);
        self.push_block(Block::Failure {
            problem: problem.into(),
            hint: None,
        });
        self.input.replace(line);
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

    /// Keep a line to be recalled, showing nothing of it: what a command that
    /// keeps its line off the screen is owed.
    pub(crate) fn recall(&mut self, line: &str) {
        self.history.push(line).ok();
    }

    /// The line that ran a command, echoed where a typed line goes.
    ///
    /// It is remembered for recall and counted as nothing else: a command is not a
    /// turn, so the queue the status line counts never sees it.
    pub(crate) fn slashed(&mut self, line: &str) {
        self.recall(line);
        self.push_block(Block::User {
            text: line.to_owned(),
            ran: true,
            files: Vec::new(),
            attachments: Vec::new(),
        });
    }

    /// The turn that is over, once it is.
    pub(crate) fn finished(&mut self, outcome: &TurnOutcome) {
        self.last = Some(outcome.reason);
        self.turn = None;
        self.turn_start = self.blocks.len();
        self.status = Status::Idle;
        self.abandoned();
    }

    /// The turn is over, and the session could not say how it went.
    ///
    /// Only the session reports an outcome, so a surface leaving while a turn is
    /// still running has one answer when it cannot be asked: the turn is not known
    /// to have gone well, and the exit code and the close reason say so.
    pub(crate) fn unreported(&mut self) {
        self.last = Some(TurnReason::Error);
        self.turn = None;
        self.turn_start = self.blocks.len();
        self.status = Status::Idle;
        self.abandoned();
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
    fn abandoned(&mut self) {
        if let Some(at) = self.reply.take() {
            self.mark(at);
            if let Some(Block::Reply { running, .. }) = self.blocks.get_mut(at) {
                *running = false;
            }
        }
        let mut from = self.blocks.len();
        for (at, block) in self.blocks.iter_mut().enumerate() {
            if let Block::Tool(tool) = block
                && tool.state == ToolState::Running
            {
                tool.state = ToolState::Stopped;
                from = from.min(at);
            }
        }
        self.mark(from);
        // A request nobody will answer, its resolution never having reached us.
        self.approval = None;
        self.clear_questions();
        // A turn nothing is going to start is not owed any more, and keeping it
        // would leave the dock above the field promising turns the session has
        // given up on.
        self.queued.clear();
        self.steering.clear();
    }

    /// What a keypress does.
    pub(crate) fn key(&mut self, key: KeyEvent) -> Action {
        self.track_modifiers(&key);
        // Typing, moving the cursor, and paging change no block, so the transcript
        // the view keeps stays good: only the handlers that change one say so.
        let action = self.handle(key);
        self.refresh_files();
        action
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
            return Action::None;
        }
        // A handle of its own, so the map can be read while the app is changed.
        let keymap = Arc::clone(&self.keymap);
        // Approval takes precedence over a question, and a question over a floated
        // answer: whichever modal is on top is the one that answers, and what it
        // does not take is dropped rather than passed to the view behind it.
        if let Some(approval) = &self.approval {
            let scrolls_box = match keymap.approval(&key) {
                Some(KeyAction::ApprovalPageUp | KeyAction::ApprovalPageDown) => {
                    approval.max_scroll() > 0
                }
                _ => true,
            };
            if scrolls_box && let Some(action) = keymap.approval(&key) {
                return self.answer(action);
            }
            // What is not an answer is the field's or the transcript's, and only
            // the keys that interrupt or move the view still do what they always
            // do: anything else is a line being written, which is not an answer.
            return match keymap.focus(&key) {
                Some(action) if holds_through_approval(action) => self.perform(action),
                _ => Action::None,
            };
        }
        if self.question.is_some() {
            return self.question_key(&keymap, &key);
        }
        if self.force_stop {
            let action = keymap.force_stop(&key);
            return match action {
                Some(KeyAction::ForceStopConfirm) if self.force_stop_shown => {
                    self.force_stop = false;
                    self.force_stop_shown = false;
                    Action::ForceStop
                }
                // A question that has not been drawn cannot be confirmed.
                Some(KeyAction::ForceStopConfirm) => Action::None,
                _ => {
                    self.force_stop = false;
                    self.force_stop_shown = false;
                    Action::None
                }
            };
        }
        if let Some(open) = &mut self.aside {
            if open.key(&keymap, &key) {
                self.aside = None;
            }
            return Action::None;
        }
        self.route(&keymap, &key)
    }

    /// A key while an owner question is on screen. The answer is its own field,
    /// so none of the prompt's commands, mentions, or history are reached from it.
    fn question_key(&mut self, keymap: &Keymap, key: &KeyEvent) -> Action {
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
            if let Some(question) = &mut self.question {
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
                if editing {
                    self.edit_question(|answer| answer.insert("\n"));
                }
                Action::None
            }
            Some(KeyAction::QuestionSubmit | KeyAction::SubmitAlternate) => self.submit_question(),
            Some(KeyAction::QuestionDecline | KeyAction::Cancel) => self.decline_question(),
            Some(KeyAction::Interrupt) => {
                if self.status.busy() {
                    self.status = Status::Stopping;
                    Action::Interrupt
                } else {
                    Action::None
                }
            }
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
            Some(KeyAction::CursorLeft) if editing => {
                self.edit_question(|answer| {
                    answer.left();
                });
                Action::None
            }
            Some(KeyAction::CursorRight) if editing => {
                self.edit_question(|answer| {
                    answer.right();
                });
                Action::None
            }
            Some(KeyAction::LineStart) if editing => {
                self.edit_question(|answer| {
                    answer.line_start();
                });
                Action::None
            }
            Some(KeyAction::LineEnd) if editing => {
                self.edit_question(|answer| {
                    answer.line_end();
                });
                Action::None
            }
            Some(KeyAction::DeleteBackward) if editing => {
                self.edit_question(|answer| {
                    answer.backspace();
                });
                Action::None
            }
            Some(KeyAction::DeleteForward) if editing => {
                self.edit_question(|answer| {
                    answer.delete();
                });
                Action::None
            }
            Some(KeyAction::DeleteWord) if editing => {
                self.edit_question(|answer| {
                    answer.delete_word();
                });
                Action::None
            }
            Some(_) => Action::None,
            None => match key.code {
                KeyCode::Char(' ') if choice && !context => {
                    self.toggle_question_choice();
                    Action::None
                }
                KeyCode::Char(ch) if editing && !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    let text = ch.to_string();
                    self.edit_question(|answer| answer.insert(&text));
                    Action::None
                }
                _ => Action::None,
            },
        }
    }

    fn move_question_pick(&mut self, down: bool) {
        let Some(question) = &mut self.question else {
            return;
        };
        let count = question.choices.len();
        if count == 0 {
            return;
        }
        question.pick = if down {
            (question.pick + 1) % count
        } else {
            (question.pick + count - 1) % count
        };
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

    fn submit_question(&mut self) -> Action {
        let Some(question) = &self.question else {
            return Action::None;
        };
        if !question.is_choice() {
            if question.answer.text().trim().is_empty() {
                if let Some(question) = &mut self.question {
                    question.blank = true;
                }
                return Action::None;
            }
            let answer = question.answer.draft().text;
            return self.resolve_question(QuestionReply::Answered(answer));
        }
        let choices: Vec<String> = if question.multiple {
            let selected: Vec<String> = question
                .choices
                .iter()
                .zip(&question.selected)
                .filter(|(_, picked)| **picked)
                .map(|(choice, _)| choice.clone())
                .collect();
            if selected.is_empty() {
                if let Some(question) = &mut self.question {
                    question.blank = true;
                }
                return Action::None;
            }
            selected
        } else {
            let Some(choice) = question.choices.get(question.pick) else {
                return Action::None;
            };
            vec![choice.clone()]
        };
        let draft = question.context.draft().text;
        let context = (!draft.trim().is_empty()).then_some(draft);
        self.resolve_question(QuestionReply::AnsweredChoices { choices, context })
    }

    fn decline_question(&mut self) -> Action {
        self.resolve_question(QuestionReply::Declined)
    }

    /// Resolve the question on screen locally and bring the next one forward.
    fn resolve_question(&mut self, reply: QuestionReply) -> Action {
        let Some(question) = self.question.take() else {
            return Action::None;
        };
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
            KeyAction::ApprovalNext => {
                approval.pick = (approval.pick + 1) % count;
                return Action::None;
            }
            KeyAction::ApprovalPrevious => {
                approval.pick = (approval.pick + count - 1) % count;
                return Action::None;
            }
            KeyAction::ApprovalChoose if approval.opened.elapsed() >= SETTLE => {
                approval.decisions[approval.pick.min(count - 1)]
            }
            KeyAction::ApprovalDeny => ApprovalDecision::Deny,
            _ => return Action::None,
        };
        let id = approval.id.clone();
        self.approval = None;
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
        let menu = Menu::of(
            &self.candidates,
            &self.files,
            self.input.text(),
            self.input.cursor(),
        )?;
        // A word read from the text can run into a placeholder, which is one
        // character: what a row replaces stops at its edge.
        let mut menu = menu;
        menu.range = self.input.outside(menu.range.clone());
        let anchor = menu.range.start;
        // A pasted slash or `@` names nothing: it is text, and offers nothing.
        if !self.input.typed_at(anchor) || self.closed == Some((self.input.edits(), anchor)) {
            return None;
        }
        let (picked, first) = match self.walk {
            Some((at, from, picked, first)) if at == self.input.edits() && from == anchor => {
                (picked, first)
            }
            _ => (0, 0),
        };
        Some(menu.at(picked, first))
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
        window.step(menu.rows.len(), menu.height(), down);
        self.walk = Some((
            self.input.edits(),
            menu.range.start,
            window.picked,
            window.first,
        ));
    }

    /// Take the row the list has picked: a command's name and the space its
    /// arguments start after, or a path put where the mention was.
    fn complete(&mut self) {
        let done = self
            .list()
            .and_then(|menu| menu.completed(self.input.text()));
        if let Some(done) = done {
            self.input.replace_range(done.range, &done.text);
        }
    }

    fn route(&mut self, keymap: &Keymap, key: &KeyEvent) -> Action {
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
                Some(KeyAction::CompletionNext) if rows => {
                    self.step(true);
                    return Action::None;
                }
                // An open list only ever stands over a name that is not whole — a
                // whole one closes it — so taking a row finishes the picked one. A
                // line that already names its command has no list to take the key,
                // and runs.
                Some(KeyAction::Complete) if rows => {
                    self.complete();
                    return Action::None;
                }
                _ => {}
            }
        }
        match keymap.focus(key) {
            Some(action) => self.perform(action),
            // What no key claims is typed, unless Ctrl is held: a control
            // character is never text, and `Ctrl+J` reaching no action is how a
            // mistyped key cannot hand a half-written line to the model.
            None => match key.code {
                KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.input.insert(&ch.to_string());
                    Action::None
                }
                _ => Action::None,
            },
        }
    }

    /// Do what a key of the field or the transcript is bound to.
    fn perform(&mut self, action: KeyAction) -> Action {
        match action {
            KeyAction::Newline => self.input.insert("\n"),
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
                    match self.unsent.take() {
                        Some(draft) if !self.history.walking() && draft.text == next => {
                            self.input.restore(draft);
                        }
                        _ => self.input.replace(next),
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
            // The editor is the key `End` is not: the end of a line has `End`, and
            // writing a long prompt somewhere with room is what this key is for.
            KeyAction::Edit => return self.edit(),
            KeyAction::Interrupt => return self.interrupt(),
            KeyAction::Cancel if self.status.busy() => return self.interrupt(),
            KeyAction::Cancel if self.background_jobs > 0 => {
                self.force_stop = true;
                self.force_stop_shown = false;
            }
            KeyAction::Cancel => self.collapse(),
            KeyAction::ToggleOutput => self.toggle_output(),
            // Scrolling, in the three steps a reader reaches for: a page for the
            // whole screen, half of one for the arrow with a shift, and a single
            // row for the same gesture with a control. A hand on the vim keys pages
            // the same way the hand on the arrows does, so a reader watching a turn
            // run can read while writing.
            KeyAction::ScrollHalfPageUp => self.scroll_by(true, self.half()),
            KeyAction::ScrollHalfPageDown => self.scroll_by(false, self.half()),
            KeyAction::ScrollLineUp => self.scroll_by(true, 1),
            KeyAction::ScrollLineDown => self.scroll_by(false, 1),
            // The draw leaves the row it settled on in `scroll`, so paging up counts
            // from the row the reader is on: rows appended below do not move what
            // they were reading.
            KeyAction::PageUp => self.scroll_by(true, self.viewport.max(1)),
            KeyAction::PageDown => self.scroll_by(false, self.viewport.max(1)),
            KeyAction::Top => {
                self.follow = false;
                self.scroll = 0;
            }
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
            | KeyAction::AsideClose
            | KeyAction::AsideScrollUp
            | KeyAction::AsideScrollDown
            | KeyAction::AsidePageUp
            | KeyAction::AsidePageDown
            | KeyAction::AsideTop
            | KeyAction::AsideBottom
            | KeyAction::QuestionSubmit
            | KeyAction::QuestionNewline
            | KeyAction::QuestionDecline
            | KeyAction::ForceStopConfirm
            | KeyAction::ForceStopCancel => {}
        }
        Action::None
    }

    /// What ctrl-c does, which depends on what is happening.
    ///
    /// A busy session is interrupted, a line with text in it is thrown away, and
    /// otherwise the surface leaves. Leaving is safe because the session is closed
    /// the way a turn that completed is, and the id to resume it by is printed.
    pub(crate) fn interrupt(&mut self) -> Action {
        if self.status.busy() {
            self.status = Status::Stopping;
            return Action::Interrupt;
        }
        if self.input.is_empty() {
            return Action::Quit;
        }
        // The line is thrown away, and so is the walk that put a prompt in it: a
        // draft left behind would come back on the next Down, and Up would recall
        // from a place in the history this prompt no longer marks.
        self.input.clear();
        self.history.reset();
        Action::None
    }

    /// Open or close the block the transcript is showing.
    ///
    /// One block, not every block: opening the whole session's output at once
    /// scrolled away the turn the reader was looking at. The draw names the
    /// newest expandable block on the screen, so a reader scrolled back to an
    /// earlier reply or command opens that one, and opening it closes whatever
    /// was open before. The block that opens reads the end of its capture, which
    /// is the part a failure is in.
    fn toggle_output(&mut self) {
        let Some(at) = self.command else {
            return;
        };
        let Some(unit) = units(&self.blocks, self.transcript)
            .into_iter()
            .find(|unit| unit.start() == at)
        else {
            return;
        };
        if let Unit::Group { start, .. } = unit {
            if self.expanded_group == Some(start) {
                self.expanded_group = None;
                self.mark(start);
                self.refresh_frozen();
                return;
            }
            if !unit_expandable(
                &self.blocks,
                self.status.busy(),
                self.turn_start,
                self.transcript,
                self.expanded_group,
                unit,
            ) {
                return;
            }
            self.collapse_expanded();
            self.mark(start);
            self.expanded_group = Some(start);
            self.refresh_frozen();
            return;
        }
        let Some(at) = self
            .command
            .filter(|&at| self.blocks.get(at).is_some_and(expandable))
        else {
            return;
        };
        let open = match self.blocks.get(at) {
            Some(Block::Tool(tool)) => tool.expanded,
            Some(Block::Reply { .. }) => self.expanded_reply == Some(at),
            _ => false,
        };
        if open {
            match self.blocks.get_mut(at) {
                Some(Block::Tool(tool)) => tool.expanded = false,
                Some(Block::Reply { .. }) => self.expanded_reply = None,
                _ => {}
            }
            self.mark(at);
            self.refresh_frozen();
            return;
        }
        self.collapse_expanded();
        self.mark(at);
        match self.blocks.get_mut(at) {
            Some(Block::Tool(tool)) => {
                tool.expanded = true;
                if !tool.output_whole
                    && let Some(path) = &tool.output_path
                    && let Some((more, read_whole)) = read_tail(path, EXPAND)
                {
                    tool.output = more;
                    tool.output_whole = read_whole;
                }
            }
            Some(Block::Reply { .. }) => self.expanded_reply = Some(at),
            _ => {}
        }
        self.refresh_frozen();
    }

    /// Close every expanded block, which is what escape does before a new one
    /// opens.
    fn collapse_expanded(&mut self) {
        let mut from = None;
        for (at, block) in self.blocks.iter_mut().enumerate() {
            if let Block::Tool(tool) = block
                && tool.expanded
            {
                tool.expanded = false;
                from.get_or_insert(at);
            }
        }
        if let Some(at) = self.expanded_reply.take() {
            from.get_or_insert(at);
        }
        if let Some(at) = self.expanded_group.take() {
            from.get_or_insert(at);
        }
        if let Some(at) = from {
            self.mark(at);
            self.refresh_frozen();
        }
    }

    /// Drop the frozen transcript so the next frame rebuilds it from the blocks
    /// as they are now, keeping the reader's scroll position and unseen count.
    fn refresh_frozen(&mut self) {
        if self.frozen.is_some() {
            self.frozen = None;
            self.frozen_high = 0;
        }
    }

    /// Close every expanded block, which is what escape does.
    fn collapse(&mut self) {
        self.collapse_expanded();
    }
}

/// The index a saved block target has after the block at `removed` went.
///
/// Targets are the live vector's indices, so a block below the one that went is
/// one row higher now, and a target on the block that went has nothing left to
/// name. Leaving it unchanged is how `Ctrl+O` used to open the block that moved
/// into its place.
fn shifted(target: Option<usize>, removed: usize) -> Option<usize> {
    match target {
        Some(target) if target > removed => Some(target - 1),
        Some(target) if target == removed => None,
        target => target,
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

/// A path as the title row shows it, with the home directory as `~`.
fn shorten(path: &Path) -> String {
    let Some(home) = std::env::var_os("HOME") else {
        return path.display().to_string();
    };
    match path.strip_prefix(Path::new(&home)) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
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

/// The branch the working tree at `dir` is on, when it is a checkout.
fn branch_at(dir: &Path) -> Option<String> {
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
            .map(str::to_owned);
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

#[cfg(test)]
mod tests;
