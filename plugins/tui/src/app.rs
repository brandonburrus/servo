//! What the surface is showing, and what a keypress does to it.
//!
//! The state is the transcript as blocks, the line being typed, and one status.
//! Events from the session fold into it; keypresses ask it for an action. Drawing
//! is [`crate::view`]'s business and the terminal is [`crate::terminal`]'s, so
//! everything here can be tested without either.

use crossterm::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyModifiers, ModifierKeyCode, MouseEvent, MouseEventKind,
};
use servo_agent_sdk::without_escapes;
use servo_agent_sdk::{
    ApprovalDecision, ApprovalId, CallId, ContentPart, Escalation, Event, EventPayload,
    InvocationId, NetworkGrant, QuestionId, QuestionReply, ReapOutcome, StartupQuestion,
    ToolCallDelta, TurnId, TurnReason, Usage, WakeTrigger,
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
use servo_agent_sdk::palette::Palette;

/// How much of a running command's output is kept to draw.
///
/// A command can print megabytes and the terminal shows a screenful; what is kept
/// is the tail, and the file the rest went to is what expansion reads.
/// How many ticks of the surface one turn of the spinner takes.
///
/// Two: the surface redraws every 60ms, and a mark that turned faster than
/// 120ms would be motion without a shape.
const SPIN_EVERY: u64 = 2;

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
    Audio,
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
            ContentPart::Audio { name, .. } => Some(Self {
                kind: AttachmentKind::Audio,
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
        /// Whether the clock is still counting, which is whether the model is
        /// thinking right now.
        ///
        /// Kept beside the clock rather than read from it: a thought that has ended
        /// and one that has just begun can hold the same number, and only one of them
        /// is something to show as happening.
        thinking: bool,
        /// The tokens the model spent thinking, when the endpoint reported them.
        ///
        /// Part of the reply's output count, never added to it. Absent when the
        /// endpoint said nothing, which the line reads the same as zero.
        reasoning_tokens: Option<u64>,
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

/// The skills a user turn loads, when the turn is one or more skill turns sent
/// by slash commands.
///
/// Each turn is the whole of what the skills plugin sends and what a stored
/// session holds, so a resumed one reads the same way: a `<skill name="...">`
/// line, the skill, a closing `</skill>` line, and either the next skill turn or
/// the `ARGUMENTS:` the person typed. All of it has to be there. Words that only
/// begin the same way are the person's own, and are drawn as they wrote them.
///
/// This is the shape of the text and not a record that a command sent it, which
/// the log does not keep, so a person who types that whole shape hides their own
/// words from themselves and from no one else: the model is sent them as written.
pub(crate) fn skill_turns(text: &str) -> Vec<&str> {
    let mut names = Vec::new();
    let mut rest = text;
    loop {
        let Some(after) = rest.strip_prefix("<skill name=\"") else {
            return Vec::new();
        };
        let Some((name, body)) = after.split_once("\">\n") else {
            return Vec::new();
        };
        if !is_skill_name(name) {
            return Vec::new();
        }
        let Some((_, after_close)) = skill_block_end(body) else {
            return Vec::new();
        };
        names.push(name);
        if after_close.is_empty() || after_close.starts_with("\n\nARGUMENTS: ") {
            return names;
        }
        let Some(next) = after_close.strip_prefix("\n\n") else {
            return Vec::new();
        };
        rest = next;
    }
}

/// The close of one skill block inside `body`, with what follows it. A close
/// inside the skill text is only the block's when what follows is another skill
/// block, the arguments, or the end of the turn.
fn skill_block_end(body: &str) -> Option<(&str, &str)> {
    let mut from = 0;
    while let Some(found) = body[from..].find("\n</skill>") {
        let at = from + found;
        let after = &body[at + "\n</skill>".len()..];
        if after.is_empty()
            || after.starts_with("\n\nARGUMENTS: ")
            || after.starts_with("\n\n<skill name=\"")
        {
            return Some((&body[..at], after));
        }
        from = at + "\n</skill>".len();
    }
    None
}

/// Whether a skill turn sent for a prompt that named skills mid-line carries
/// `line` as its arguments, after the same redaction a typed line gets.
pub(crate) fn skill_accepted(typed: &str, line: &str) -> bool {
    typed
        .rsplit_once("\n\nARGUMENTS: ")
        .is_some_and(|(_, args)| accepted(line.trim(), args))
}

/// The turn sent when skills are named in the middle of a prompt: the loaded
/// skills in order, then the prompt as the person typed it for their arguments.
pub(crate) fn inline_skill_turn(turns: &[String], line: &str) -> String {
    let mut text = turns.join("\n\n");
    let args = line.trim();
    if !args.is_empty() {
        text.push_str("\n\nARGUMENTS: ");
        text.push_str(args);
    }
    text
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
        && let Some(extra) = blocks.get(end).and_then(carried_thought)
    {
        summary.thought = Some(summary.thought.unwrap_or_default() + extra);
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
                ..
            } if *wait >= crate::view::THOUGHT_FLOOR => thought += *wait,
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
    /// Load the skills named mid-prompt, then send `line` with them.
    InlineSkills {
        line: String,
        skills: Vec<String>,
        steer: bool,
    },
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

/// The most characters of the command the box shows.
const COMMAND_CELLS: usize = 100;

/// How old what was read of the workspace may be before a mention that opens reads
/// it again. A file made a moment ago is offered by the next mention after this.
const FILES_FRESH: Duration = Duration::from_secs(5);

/// How long a box stands before `Enter` answers it. It arrives when the command
/// says, not the reader, so a key already on its way must not approve anything.
pub(crate) const SETTLE: Duration = Duration::from_millis(500);

/// `text` on one line, with nothing in it a terminal would act on and no run of
/// spaces to push what follows onto a row of its own.
pub(crate) fn plain(text: &str) -> String {
    without_escapes(text)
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
}

impl Approval {
    /// Refusing comes first, so a stray `Enter` grants nothing.
    ///
    /// The paths are the refused command's own words: they are drawn as text,
    /// never as instructions to the terminal, and only the first few refusals
    /// are named so that the choices stay on screen.
    fn new(id: ApprovalId, detail: &Escalation, command: Option<&str>) -> Self {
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
            }
            choices.push(format!("Allow once: {}", allowed.join(" and ")));
            decisions.push(ApprovalDecision::AllowOnce);
        }
        choices.push("Run once without the sandbox".to_owned());
        decisions.push(ApprovalDecision::AllowUnsandboxed);
        Self {
            id,
            question: StartupQuestion::new(
                format!(
                    "{}The sandbox refused: {}",
                    command.map_or_else(String::new, |command| {
                        let first = command.lines().next().unwrap_or_default();
                        let more = command.lines().count().saturating_sub(1);
                        let rest = if more > 0 {
                            format!(" (and {more} more lines)")
                        } else {
                            String::new()
                        };
                        format!("Command: {}{rest}. ", elided(first, COMMAND_CELLS))
                    }),
                    denied.join(", ")
                ),
                "Run the whole command again? What it already did will happen twice.",
                choices,
            ),
            decisions,
            pick: 0,
            opened: Instant::now(),
            shown: std::cell::Cell::new(1),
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
    pub(crate) allow_blank: bool,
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
        allow_blank: bool,
    ) -> Self {
        let selected = vec![false; choices.len()];
        Self {
            id,
            text,
            title,
            choices,
            multiple,
            allow_blank,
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
    allow_blank: bool,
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
    /// The live status a plugin reports, ready to show above the prompt.
    ///
    /// Sampled from the installed statuses on every draw rather than held by the
    /// loop: a status can begin and end inside a command the loop is awaiting.
    pub(crate) plugin_status: Option<String>,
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
    /// The page a command is showing until the person closes it, while it waits.
    pub(crate) page: Option<crate::pager::Pager>,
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
        WakeTrigger::Unknown { .. } => "Servo activated".to_owned(),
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
            plugin_status: None,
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
            page: None,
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
    /// force-stop pop-up when there is nothing left to stop.
    pub(crate) fn set_background_jobs(&mut self, count: usize) {
        self.background_jobs = count;
        if count == 0 {
            self.force_stop = false;
            self.force_stop_shown = false;
        }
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
    pub(crate) fn asking(&mut self, question: StartupQuestion) {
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

    /// Move the clocks and the marks that turn inside the transcript.
    ///
    /// Every clock in a block is counted here rather than when a frame is built, so
    /// a draw stays a function of numbers the surface already has. The clocks move
    /// on every tick; a wedge turns every other one, because a 60ms tick and a mark
    /// that turns every 120ms is as fast as a person reads a spinner, and a block
    /// built twice as often as it changes is a block built for nothing.
    pub(crate) fn spin(&mut self) {
        self.collect_files();
        // The box turns on its own count: the one below only moves while a turn is
        // running, and an answer is pending just as often with the session idle.
        if let Some(open) = &mut self.aside {
            open.tick();
        }
        self.clock();
        self.adornment_ticks = self.adornment_ticks.wrapping_add(1);
        if !self.status.busy() {
            if self.plugin_status.is_some() {
                self.ticks = self.ticks.wrapping_add(1);
            }
            return;
        }
        self.ticks = self.ticks.wrapping_add(1);
        let now = Instant::now();
        // The thought the model is having, counted while it has it. This is the
        // number the row reads once the thinking stops, so the tick is the
        // measurement and the settle only takes the last one of them.
        if let Some(since) = self.thinking {
            self.tick_thought(now.duration_since(since));
        }
        self.tick_calls(now, self.ticks.is_multiple_of(SPIN_EVERY));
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

    /// Count the turn, in whole milliseconds.
    ///
    /// The row that shows it is drawn fresh on every frame, so counting it is all
    /// this does: nothing in the transcript depends on this clock, and a redraw
    /// that only moved its number rebuilds no block.
    fn clock(&mut self) {
        self.turn_ms = self
            .turn_since
            .map(|since| millis(Instant::now().duration_since(since)));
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
    /// count from the row the reader is on.
    pub(crate) fn wheel(&mut self, event: &MouseEvent) -> bool {
        match event.kind {
            MouseEventKind::ScrollUp => self.scroll_by(true, WHEEL),
            MouseEventKind::ScrollDown => self.scroll_by(false, WHEEL),
            _ => return false,
        }
        true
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
                    .find_map(|call| call.call.command())
                    .map(Cow::Owned)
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
        }
    }

    fn event(&mut self, event: Event) -> bool {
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
            EventPayload::ShellOutput { shell_id, data } => (
                EventPayload::ToolOutput {
                    call_id: shell_id,
                    data,
                },
                true,
            ),
            EventPayload::ShellFinished {
                shell_id,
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
            } => (
                EventPayload::ToolFinished {
                    call_id: shell_id,
                    exit_code,
                    signal,
                    timed_out,
                    interrupted,
                    shell_reset: false,
                    cwd: None,
                    duration_ms,
                    output_inline,
                    output_path,
                    output_bytes,
                    output_lines,
                    binary,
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
                let skills = skill_turns(&text);
                if !skills.is_empty() {
                    let notes = self
                        .mention_notes
                        .iter()
                        .position(|(line, _)| skill_accepted(&typed, line))
                        .map(|at| self.mention_notes.remove(at).1)
                        .unwrap_or_default();
                    for name in skills {
                        self.push_block(Block::Skill {
                            name: name.to_owned(),
                        });
                    }
                    for note in notes {
                        self.warning(note);
                    }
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
            EventPayload::ModelDelta {
                reasoning,
                text,
                tool_call_delta,
                ..
            } => {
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
                text,
                reasoning,
                thought_ms,
                usage,
                ..
            } => {
                self.usage = Some(usage);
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
                        *reasoning_tokens = usage.reasoning_tokens;
                        *thought = reasoning.unwrap_or_default();
                        // The measured wait travels with the response, because it is
                        // the only copy a resumed session ever sees: the deltas that
                        // measured it live are not in the log.
                        if let Some(thought_ms) = thought_ms {
                            *clock = Some(Duration::from_millis(thought_ms));
                        }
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
            EventPayload::ToolOutput { call_id, data } => {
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
                // A block expanded while its command ran reads the capture as soon
                // as there is one: the preview it started with is the collapsed
                // view, and it is not what the user asked to see.
                let expanded = if tool.expanded {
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
                let collapsed = || match (captured, is_omission(&output_inline)) {
                    (true, true) => tool
                        .output_path
                        .as_deref()
                        .and_then(|path| read_tail(path, TAIL as u64))
                        .unwrap_or_else(|| (tail(&output_inline), false)),
                    // A capture holds the output and the preview is of it, so this
                    // text is a preview however much of it a hook rewrote.
                    (true, false) => (tail(&output_inline), false),
                    (false, _) => (output_inline.clone(), true),
                };
                tool.output_head = if captured && is_omission(&output_inline) {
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
                    Some(session) => format!("session {}", without_escapes(session.as_str())),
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
            // A hook that faults is turned off and the point goes on, so the turn
            // it was watching can still succeed. A failure block here would draw a
            // fatal-looking red over a turn that finished, and take the turn's own
            // green with it: the fault is a thing to look twice at, no more.
            EventPayload::PluginError {
                plugin, message, ..
            } => {
                self.warning(format!(
                    "{plugin} was turned off for this session: {message}"
                ));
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
            EventPayload::SteerRefused { turn_id } => {
                self.refused_steer(&turn_id);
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
                allow_blank,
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
                        allow_blank,
                    ));
                } else {
                    self.questions.push_back(WaitingQuestion {
                        id: question_id,
                        text: question,
                        title,
                        choices,
                        multiple,
                        allow_blank,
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
                next.allow_blank,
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
                thinking,
                ..
            } => {
                *running = true;
                if fresh {
                    *thought = Some(Duration::ZERO);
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
        let said = call.said();
        let head = call.description();
        let placeholder = call.placeholder();
        let slot = call.block;
        // The model may say what it is about to do before it says how, and the
        // sentence is the row's label either way, so it opens the row on its own:
        // waiting for the command would keep the model's own words off the screen
        // for exactly as long as they are the only thing it has said. A named bash
        // call opens at once with the placeholder, before either has arrived.
        let opens = command.is_some() || said.is_some() || call.call.is_bash();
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
            thinking,
            reasoning_tokens,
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
        let mut skills: Vec<String> = Vec::new();
        for (_, name) in crate::menu::inline_skills(&draft, &self.candidates) {
            if !skills.contains(&name) {
                skills.push(name);
            }
        }
        let line = draft.text;
        if !named.warnings.is_empty() {
            self.mention_notes.push((line.clone(), named.warnings));
        }
        let mode = match alternate {
            true => self.submit_while_running.inverse(),
            false => self.submit_while_running,
        };
        let steer = self.status.busy() && mode == SubmitWhileRunning::Steer;
        // A skill named anywhere in the line is loaded and the whole line is sent
        // as its arguments: a slash only commands the surface when it opens the
        // line, so `/okf` in a sentence names the skill the model would otherwise
        // have to find for itself.
        if !skills.is_empty() {
            return Action::InlineSkills {
                line,
                skills,
                steer,
            };
        }
        match steer {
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
            Delivery::Queued(_) => self.sent(line),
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

    /// Take the line a `user_message` hook refused out of the dock.
    ///
    /// The turn consumed that line without committing it, so it is neither the
    /// transcript's nor queued for a turn of its own. Only the oldest line that
    /// turn took goes: the lines behind it were not judged yet and still are.
    fn refused_steer(&mut self, turn: &TurnId) {
        if let Some(at) = self.steering.iter().position(|line| &line.turn == turn) {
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
        self.slashed_with(line, Vec::new());
    }

    /// The line a prompt sent for a command, with the files it named shown beside it.
    pub(crate) fn slashed_with(&mut self, line: &str, files: Vec<crate::mention::Mentioned>) {
        self.recall(line);
        self.push_block(Block::User {
            text: line.to_owned(),
            ran: true,
            files,
            attachments: Vec::new(),
        });
    }

    /// Drop what was said about a line that will never become a user message.
    pub(crate) fn discard_mention_notes(&mut self, line: &str) {
        self.mention_notes.retain(|(noted, _)| noted != line);
    }

    /// Take what was said about `line` off this app, so it can follow the line
    /// to the app a placement move puts up.
    pub(crate) fn take_mention_notes(&mut self, line: &str) -> Vec<String> {
        let mut notes = Vec::new();
        self.mention_notes.retain(|(noted, warnings)| {
            if noted == line {
                notes.extend(warnings.iter().cloned());
                false
            } else {
                true
            }
        });
        notes
    }

    /// Put what was said about `line` back beside the line it belongs to.
    pub(crate) fn restore_mention_notes(&mut self, line: &str, notes: Vec<String>) {
        if !notes.is_empty() {
            self.mention_notes.push((line.to_owned(), notes));
        }
    }

    /// The turn the surface is showing, if one is running.
    ///
    /// Read either side of an event to see whether the surface moved on to
    /// another turn: a prompt typed while one runs queues rather than starting a
    /// turn, so this changes when the queued prompt's own turn does.
    pub(crate) fn turn(&self) -> Option<TurnId> {
        self.turn.clone()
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
        if self.approval.is_some() {
            if let Some(action) = keymap.approval(&key) {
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
            if !question.allow_blank && question.answer.text().trim().is_empty() {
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
        let decision = match action {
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
mod tests {
    use super::*;
    use servo_agent_sdk::{
        BlobRef, Capabilities, Denial, ErrorKind, Event, FinishReason, MsgId, ReqId, SessionId,
        Sha256Hex, StoppedBy, TurnId,
    };
    fn app() -> App {
        let mut app = App::new("a/model".to_owned(), History::at(None));
        app.transcript = TranscriptVerbosity::Full;
        app
    }

    /// The title row names the workspace the session runs in, not the directory
    /// `servo` was typed in: a session resumed from another project would
    /// otherwise be titled with the project it was resumed from.
    fn asked(grant: Option<Capabilities>) -> StreamItem {
        event(EventPayload::ApprovalRequested {
            approval_id: ApprovalId::from("apr_1"),
            call_id: "call_1".into(),
            kind: servo_agent_sdk::ESCALATION_KIND.to_owned(),
            detail: Escalation {
                exit_code: Some(1),
                denials: vec![Denial::new("file-write-create", "/opt/out/a")],
                grant,
            },
        })
    }

    fn narrow() -> Option<Capabilities> {
        Some(Capabilities {
            write: vec!["/opt/out".to_owned()],
            network: None,
        })
    }

    fn pressed(app: &mut App, code: KeyCode) -> Action {
        app.key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    /// Let the box stand long enough that `Enter` answers it.
    fn read(app: &mut App) {
        let approval = app.approval.as_mut().expect("a box");
        approval.opened -= SETTLE;
        // As a draw on a screen with room would have said.
        approval.shown.set(approval.decisions.len());
    }

    #[test]
    fn a_modified_key_scrolls_or_edits_and_never_answers() {
        let mut app = app();
        app.apply(asked(narrow()));
        read(&mut app);

        for modifiers in [
            KeyModifiers::SHIFT,
            KeyModifiers::CONTROL,
            KeyModifiers::ALT,
        ] {
            for code in [KeyCode::Up, KeyCode::Down, KeyCode::Enter] {
                assert_eq!(app.key(KeyEvent::new(code, modifiers)), Action::None);
            }
        }
        assert_eq!(app.approval.as_ref().expect("a box").pick, 0);
        assert_eq!(
            app.key(KeyEvent::new(KeyCode::Esc, KeyModifiers::SHIFT)),
            resolve(ApprovalDecision::Deny),
            "refusing needs no care"
        );
    }

    #[test]
    fn only_the_choices_that_were_drawn_can_be_taken() {
        let mut app = app();
        app.apply(asked(narrow()));
        read(&mut app);
        // A screen with room for the first two.
        app.approval.as_ref().expect("a box").shown.set(2);

        pressed(&mut app, KeyCode::Down);
        pressed(&mut app, KeyCode::Down);
        assert_eq!(
            app.approval.as_ref().expect("a box").pick,
            0,
            "wrapped at two"
        );
        pressed(&mut app, KeyCode::Up);
        assert_eq!(
            pressed(&mut app, KeyCode::Enter),
            resolve(ApprovalDecision::AllowOnce)
        );

        // Before anything was drawn, only refusing is on offer.
        let mut fresh = self::app();
        fresh.apply(asked(narrow()));
        fresh.approval.as_mut().expect("a box").opened -= SETTLE;
        pressed(&mut fresh, KeyCode::Down);
        assert_eq!(
            pressed(&mut fresh, KeyCode::Enter),
            resolve(ApprovalDecision::Deny)
        );
    }

    #[test]
    fn the_box_names_the_command_and_withholds_a_grant_too_long_to_read() {
        let mut app = app();
        app.apply(started("call_1"));
        let many = Capabilities {
            write: (0..GRANT_ITEMS + 1).map(|n| format!("/opt/{n}")).collect(),
            network: None,
        };
        app.apply(event(EventPayload::ApprovalRequested {
            approval_id: ApprovalId::from("apr_1"),
            call_id: call("call_1"),
            kind: servo_agent_sdk::ESCALATION_KIND.to_owned(),
            detail: Escalation {
                exit_code: Some(1),
                denials: vec![Denial::new("file-write-create", "/opt/a")],
                grant: Some(many),
            },
        }));

        let question = &app.approval.as_ref().expect("a box").question;
        assert!(
            question.detail.starts_with("Command: ls. "),
            "{}",
            question.detail
        );
        assert!(
            question.detail.contains("too long to show"),
            "{}",
            question.detail
        );
        assert_eq!(question.choices, ["Deny", "Run once without the sandbox"]);
    }

    #[test]
    fn a_request_whose_answer_never_arrived_is_dropped_with_its_turn() {
        for end in [App::unreported as fn(&mut App), |app| {
            app.finished(&TurnOutcome::new(
                TurnId::from("turn_1"),
                TurnReason::Interrupted,
                "",
            ));
        }] {
            let mut app = app();
            app.apply(asked(narrow()));

            end(&mut app);

            assert!(app.approval.is_none());
        }
    }

    #[test]
    fn typing_as_the_box_appears_approves_nothing() {
        let mut app = app();
        app.apply(asked(narrow()));

        // `Enter` meant for the line being written, before the box was read.
        assert_eq!(pressed(&mut app, KeyCode::Down), Action::None);
        assert_eq!(pressed(&mut app, KeyCode::Enter), Action::None);
        assert!(app.approval.is_some(), "still waiting");
        read(&mut app);
        for letter in ['j', 'k', ' '] {
            assert_eq!(pressed(&mut app, KeyCode::Char(letter)), Action::None);
        }
        pressed(&mut app, KeyCode::Down);
        assert_eq!(
            pressed(&mut app, KeyCode::Enter),
            resolve(ApprovalDecision::AllowOnce)
        );
    }

    #[test]
    fn a_long_path_is_cut_in_the_middle_wherever_the_box_names_it() {
        let long = format!("/opt/start/{}/end", "x".repeat(3000));
        let mut app = app();
        app.apply(event(EventPayload::ApprovalRequested {
            approval_id: ApprovalId::from("apr_1"),
            call_id: "call_1".into(),
            kind: servo_agent_sdk::ESCALATION_KIND.to_owned(),
            detail: Escalation {
                exit_code: Some(1),
                denials: vec![Denial::new("file-write-create", long.clone())],
                grant: Some(Capabilities {
                    write: vec![long],
                    network: None,
                }),
            },
        }));

        let question = &app.approval.as_ref().expect("a box").question;
        for text in [&question.detail, &question.choices[1]] {
            assert!(text.chars().count() < 140, "{text}");
            assert!(text.contains("/opt/start/"), "{text}");
            assert!(text.contains("\u{2026}"), "{text}");
            assert!(text.ends_with("/end"), "{text}");
        }
    }

    fn resolve(decision: ApprovalDecision) -> Action {
        Action::Resolve(ApprovalId::from("apr_1"), decision)
    }

    #[test]
    fn an_approval_request_opens_a_box_that_starts_on_deny() {
        let mut app = app();
        app.apply(asked(narrow()));

        read(&mut app);
        let question = &app.approval.as_ref().expect("a box").question;
        assert_eq!(
            question.choices,
            vec![
                "Deny".to_owned(),
                "Allow once: write /opt/out".to_owned(),
                "Run once without the sandbox".to_owned(),
            ]
        );
        assert!(question.detail.contains("file-write-create /opt/out/a"));
        assert!(question.question.contains("whole command"));
        assert_eq!(
            pressed(&mut app, KeyCode::Enter),
            resolve(ApprovalDecision::Deny)
        );
        assert!(app.approval.is_none());
    }

    #[test]
    fn moving_down_takes_the_narrow_grant_then_the_unsandboxed_run() {
        for (moves, decision) in [
            (1, ApprovalDecision::AllowOnce),
            (2, ApprovalDecision::AllowUnsandboxed),
        ] {
            let mut app = app();
            app.apply(asked(narrow()));
            read(&mut app);
            for _ in 0..moves {
                pressed(&mut app, KeyCode::Down);
            }

            assert_eq!(pressed(&mut app, KeyCode::Enter), resolve(decision));
        }
    }

    #[test]
    fn without_a_narrow_grant_only_deny_and_unsandboxed_are_offered() {
        let mut app = app();
        app.apply(asked(None));
        read(&mut app);
        pressed(&mut app, KeyCode::Down);

        assert_eq!(
            app.approval.as_ref().expect("a box").question.choices.len(),
            2
        );
        assert_eq!(
            pressed(&mut app, KeyCode::Enter),
            resolve(ApprovalDecision::AllowUnsandboxed)
        );
    }

    #[test]
    fn escape_denies_typing_is_ignored_and_ctrl_c_still_interrupts() {
        let mut app = app();
        // A request is only ever pending inside a turn.
        app.apply(event(EventPayload::TurnStarted {
            turn_id: TurnId::from("turn_1"),
        }));
        app.apply(asked(narrow()));

        assert_eq!(pressed(&mut app, KeyCode::Char('x')), Action::None);
        assert_eq!(app.input.text(), "");
        assert_eq!(
            app.key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
            Action::Interrupt
        );
        assert_eq!(
            pressed(&mut app, KeyCode::Esc),
            resolve(ApprovalDecision::Deny)
        );
    }

    #[test]
    fn a_crafted_or_long_list_of_refusals_cannot_redraw_or_crowd_out_the_choices() {
        let mut app = app();
        let mut denials = vec![Denial::new(
            "file-write-create",
            "/opt/\u{1b}[2J\u{1b}[31mout\r/a",
        )];
        denials.extend((0..20).map(|n| Denial::new("file-write-create", format!("/opt/{n}"))));
        app.apply(event(EventPayload::ApprovalRequested {
            approval_id: ApprovalId::from("apr_1"),
            call_id: "call_1".into(),
            kind: servo_agent_sdk::ESCALATION_KIND.to_owned(),
            detail: Escalation {
                exit_code: Some(1),
                denials,
                grant: Some(Capabilities {
                    write: vec!["/opt/\u{1b}]0;title\u{7}x\ty".to_owned()],
                    network: None,
                }),
            },
        }));

        let question = &app.approval.as_ref().expect("a box").question;
        assert!(
            question.detail.contains("/opt/out/a"),
            "{:?}",
            question.detail
        );
        assert!(
            question.detail.contains("and 18 more"),
            "{:?}",
            question.detail
        );
        assert!(!question.detail.contains(char::is_control));
        assert_eq!(question.choices[1], "Allow once: write /opt/x y");
    }

    #[test]
    fn an_answered_request_closes_its_box_as_a_replay_would() {
        let mut app = app();
        app.apply(asked(narrow()));
        app.apply(event(EventPayload::ApprovalResolved {
            approval_id: ApprovalId::from("apr_1"),
            decision: ApprovalDecision::Deny,
            by: servo_agent_sdk::ApprovalBy::Policy,
        }));

        assert!(app.approval.is_none());
    }

    #[test]
    fn the_startup_question_starts_on_the_first_choice() {
        let mut app = app();
        assert_eq!(app.startup_choice(), None);
        app.asking(StartupQuestion::new(
            "Project `/tmp/x` is not trusted.",
            "Trust this project?",
            vec!["Trust".to_owned(), "Decline".to_owned()],
        ));
        assert_eq!(app.startup_choice(), Some(true));
        app.startup_move(false);
        assert_eq!(
            app.startup_choice(),
            Some(false),
            "moving up from the first choice wraps to the last"
        );
        app.startup_move(true);
        assert_eq!(
            app.startup_choice(),
            Some(true),
            "moving down from the last choice wraps to the first"
        );
        app.startup_move(true);
        assert_eq!(app.startup_choice(), Some(false));
    }

    #[test]
    fn a_startup_question_without_choices_keeps_its_choice() {
        let mut app = app();
        app.asking(StartupQuestion::new("detail", "question", Vec::new()));
        app.startup_move(true);
        app.startup_move(false);
        assert_eq!(app.startup_choice(), Some(true));
    }

    #[test]
    fn the_title_follows_the_sessions_own_workspace() {
        let dir =
            std::env::temp_dir().join(format!("servo-agent-tui-title-{}", std::process::id()));
        let git = dir.join(".git");
        std::fs::create_dir_all(&git).expect("mkdir");
        std::fs::write(git.join("HEAD"), "ref: refs/heads/another/project\n").expect("write");

        let mut app = app();
        app.opened(&dir.display().to_string());
        assert_eq!(app.cwd, shorten(&dir));
        assert_eq!(app.branch.as_deref(), Some("another/project"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A checkout in a scratch directory whose `HEAD` says `head`.
    fn checkout(name: &str, head: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("servo-agent-tui-{name}-{}", std::process::id()));
        let git = dir.join(".git");
        std::fs::create_dir_all(&git).expect("mkdir");
        std::fs::write(git.join("HEAD"), head).expect("write");
        dir
    }

    /// A `git switch` made after the session opened shows when the branch is read
    /// again, rather than the branch the title was opened on.
    #[test]
    fn the_branch_is_read_again_from_the_workspace_it_opened_on() {
        let dir = checkout("reread", "ref: refs/heads/main\n");
        let mut app = app();
        app.opened(&dir.display().to_string());
        std::fs::write(dir.join(".git/HEAD"), "ref: refs/heads/feature\n").expect("write");

        app.read_branch(None);

        assert_eq!(app.branch.as_deref(), Some("feature"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The directory the session names is the one read, not the one the title
    /// was opened on: a session moved into a worktree is on the worktree's branch.
    #[test]
    fn the_branch_is_read_from_the_directory_the_session_names() {
        let opened = checkout("reread-opened", "ref: refs/heads/main\n");
        let worktree = checkout("reread-worktree", "ref: refs/heads/servo/fix\n");
        let mut app = app();
        app.opened(&opened.display().to_string());

        app.read_branch(Some(&worktree));

        assert_eq!(app.branch.as_deref(), Some("servo/fix"));
        let _ = std::fs::remove_dir_all(&opened);
        let _ = std::fs::remove_dir_all(&worktree);
    }

    /// A checkout that left its branch for a commit has no branch to show, and
    /// the one it was on is not kept as though it still were.
    #[test]
    fn a_detached_head_read_again_shows_no_branch() {
        let dir = checkout("reread-detached", "ref: refs/heads/main\n");
        let mut app = app();
        app.opened(&dir.display().to_string());
        std::fs::write(
            dir.join(".git/HEAD"),
            "0123456789abcdef0123456789abcdef01234567\n",
        )
        .expect("write");

        app.read_branch(None);

        assert_eq!(app.branch, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A directory whose git directory is gone is not a checkout any more, so
    /// the branch it was on goes with it rather than staying on the title.
    #[test]
    fn a_directory_that_stopped_being_a_checkout_shows_no_branch() {
        let dir = checkout("reread-gone", "ref: refs/heads/main\n");
        let mut app = app();
        app.opened(&dir.display().to_string());
        std::fs::remove_dir_all(dir.join(".git")).expect("rm");

        app.read_branch(None);

        assert_eq!(app.branch, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn event(payload: EventPayload) -> StreamItem {
        StreamItem::Event {
            event: Box::new(event_of(payload)),
            queued_at: None,
        }
    }

    fn tools(app: &App) -> Vec<&Tool> {
        app.blocks
            .iter()
            .filter_map(|block| match block {
                Block::Tool(tool) => Some(tool),
                _ => None,
            })
            .collect()
    }

    fn replies(app: &App) -> Vec<&str> {
        app.blocks
            .iter()
            .filter_map(|block| match block {
                Block::Reply { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    fn notes(app: &App) -> Vec<&str> {
        app.blocks
            .iter()
            .filter_map(|block| match block {
                Block::Note { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    fn call(id: &str) -> CallId {
        CallId::from(id.to_owned())
    }

    /// The clock the turn's thought reads on the row that reports it.
    fn thought_of(app: &App) -> Option<Duration> {
        app.blocks.iter().find_map(|block| match block {
            Block::Reply { thought, .. } => *thought,
            _ => None,
        })
    }

    fn thinking_of(app: &App) -> bool {
        app.blocks.iter().any(|block| match block {
            Block::Reply { thinking, .. } => *thinking,
            _ => false,
        })
    }

    fn event_of(payload: EventPayload) -> Event {
        Event::committed(1, "1970-01-01T00:00:00.000Z", payload)
    }

    fn started_payload(id: &str) -> EventPayload {
        EventPayload::ToolStarted {
            call_id: call(id),
            description: "listing".to_owned(),
            command: "ls".to_owned(),
            timeout_s: 60,
            shell: None,
        }
    }

    fn session_resumed(model: Option<&str>) -> EventPayload {
        EventPayload::SessionResumed {
            recovered_events: 3,
            dropped_bytes: 0,
            servo_version: "0.1.0".to_owned(),
            system_prompt_sha256: Sha256Hex::new("abc"),
            system_prompt_blob: BlobRef::new("sha256:abc"),
            model: model.map(ToOwned::to_owned),
            provider: None,
            reasoning_effort: None,
        }
    }

    fn finished_payload(id: &str, exit_code: Option<i32>, output: &str) -> EventPayload {
        EventPayload::ToolFinished {
            call_id: call(id),
            exit_code,
            signal: None,
            timed_out: false,
            interrupted: false,
            shell_reset: false,
            cwd: None,
            duration_ms: 1,
            output_inline: output.to_owned(),
            output_path: None,
            output_bytes: output.len() as u64,
            output_lines: 1,
            binary: false,
        }
    }

    fn started(id: &str) -> StreamItem {
        event(started_payload(id))
    }

    fn finished(id: &str, exit_code: Option<i32>, output: &str) -> StreamItem {
        event(finished_payload(id, exit_code, output))
    }

    fn thought(text: &str) -> StreamItem {
        event(EventPayload::ModelDelta {
            req_id: ReqId::from("r1".to_owned()),
            reasoning: Some(text.to_owned()),
            text: None,
            tool_call_delta: None,
        })
    }

    fn fragment(index: u32, id: Option<&str>, arguments: &str) -> StreamItem {
        event(EventPayload::ModelDelta {
            req_id: ReqId::from("r1".to_owned()),
            reasoning: None,
            text: None,
            tool_call_delta: Some(ToolCallDelta {
                index,
                id: id.map(call),
                name: id.map(|_| "bash".to_owned()),
                arguments: Some(arguments.to_owned()),
            }),
        })
    }

    fn delta(text: &str) -> StreamItem {
        event(EventPayload::ModelDelta {
            req_id: ReqId::from("r1".to_owned()),
            reasoning: None,
            text: Some(text.to_owned()),
            tool_call_delta: None,
        })
    }

    /// A resumed surface is the only place the leftover process is mentioned: the
    /// next turn reads the workspace it may still be changing, so what happened to
    /// it belongs in the transcript rather than in a log nobody is reading.
    #[test]
    fn a_leftover_command_is_reported_with_what_happened_to_it() {
        let mut app = app();
        app.apply(event(EventPayload::CommandReaped {
            pid: 4711,
            outcome: ReapOutcome::Stopped,
            reason: None,
            session_id: None,
        }));
        assert!(
            notes(&app).iter().any(|note| note.contains("4711")
                && note.contains("stopped the command the last session left running")),
            "a stopped leftover is said: {:?}",
            notes(&app)
        );
        app.apply(event(EventPayload::CommandReaped {
            pid: 4712,
            outcome: ReapOutcome::Unverified,
            reason: Some("the group leader is not this pid".to_owned()),
            session_id: None,
        }));
        let said = notes(&app).join("\n");
        assert!(
            said.contains("4712") && said.contains("may still be running"),
            "an unverified stop says the process may still be there: {said}"
        );
        assert!(
            said.contains("the group leader is not this pid"),
            "the reason the stop could not be confirmed is kept: {said}"
        );
    }

    fn reaped(outcome: ReapOutcome, reason: Option<&str>, session: Option<&str>) -> StreamItem {
        event(EventPayload::CommandReaped {
            pid: 4711,
            outcome,
            reason: reason.map(str::to_owned),
            session_id: session.map(|id| SessionId::from(id.to_owned())),
        })
    }

    /// A resume that settled a descendant's command says whose it was: "the last
    /// session" would name the resumed session's own predecessor, which did not
    /// leave it.
    #[test]
    fn a_descendants_leftover_command_names_the_session_that_left_it() {
        let mut app = app();
        app.apply(reaped(ReapOutcome::Stopped, None, Some("ses_child")));
        app.apply(reaped(
            ReapOutcome::Unverified,
            Some("the group leader is not this pid"),
            Some("ses_child"),
        ));
        assert_eq!(
            notes(&app),
            vec![
                "stopped the command session ses_child left running (process group 4711)",
                "could not confirm the command session ses_child left was stopped (the group leader is not this pid): process group 4711 may still be running",
            ]
        );
    }

    /// A session id comes out of a log file, so one a hand-edited log filled with
    /// a terminal sequence is shown without it: the note is for reading.
    #[test]
    fn a_descendants_session_id_cannot_carry_a_terminal_escape() {
        let mut app = app();
        app.apply(reaped(
            ReapOutcome::Stopped,
            None,
            Some("ses_\u{1b}]0;owned\u{7}child"),
        ));
        assert_eq!(
            notes(&app),
            vec!["stopped the command session ses_child left running (process group 4711)"]
        );
    }

    /// The session's own leftover reads exactly as it did before a record could
    /// name a session.
    #[test]
    fn a_sessions_own_leftover_command_reads_as_it_always_did() {
        let mut app = app();
        app.apply(reaped(ReapOutcome::Stopped, None, None));
        app.apply(reaped(ReapOutcome::Unverified, None, None));
        assert_eq!(
            notes(&app),
            vec![
                "stopped the command the last session left running (process group 4711)",
                "could not confirm the command the last session left was stopped (it could not be confirmed): process group 4711 may still be running",
            ]
        );
    }

    /// A log write that failed is latched, so the turn's finish events never
    /// arrive. The surface takes the session's word for it, and the
    /// transcript has to agree: a reply with a cursor still on it or a command
    /// still marked running would contradict it, and nothing may read as a
    /// success the surface was never told about.
    #[test]
    fn a_turn_that_ended_without_saying_so_settles_what_it_left_open() {
        let mut app = app();
        app.apply(started("c1"));
        app.apply(delta("half a reply"));
        app.sent("a queued line".to_owned());
        app.unreported();
        assert!(
            matches!(app.status, Status::Idle),
            "the surface leaves explaining a turn it could not report"
        );
        assert!(
            app.queued.is_empty(),
            "a turn nothing will start is not owed"
        );
        let tool = &tools(&app)[0];
        assert!(
            matches!(tool.state, ToolState::Stopped),
            "a command nothing called back is not left running"
        );
        assert!(
            !app.blocks
                .iter()
                .any(|block| matches!(block, Block::Reply { running: true, .. })),
            "no cursor is left on a reply nothing is going to finish"
        );
        assert!(
            app.reply.is_none(),
            "the next reply gets a block of its own"
        );
        assert_eq!(app.dirty, 0, "every block is drawn again");
    }

    /// The rows a reader scrolled back to are frozen as they were drawn, so a new
    /// theme drops them to be drawn again, without moving the reader or losing the
    /// count of what arrived behind them.
    #[test]
    fn a_new_theme_redraws_the_frozen_rows_without_moving_the_reader() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let mut app = App::new(String::new(), History::at(None));
        for at in 0..12 {
            app.blocks.push(Block::User {
                text: format!("line {at}"),
                ran: true,
                files: Vec::new(),
                attachments: Vec::new(),
            });
        }
        let mut terminal = Terminal::new(TestBackend::new(40, 12)).expect("terminal");
        let mut draw = |app: &mut App| {
            let mut settled = crate::view::Settled::default();
            terminal
                .draw(|frame| {
                    settled = crate::view::draw(frame, &crate::view::View::from(&*app));
                })
                .expect("draw");
            app.settle(settled);
        };
        draw(&mut app);
        app.follow = false;
        app.scroll = app.scroll.saturating_sub(3);
        draw(&mut app);
        assert!(app.frozen.is_some(), "scrolling back freezes the rows");
        let (scroll, unseen) = (app.scroll, app.unseen);

        app.set_theme(
            servo_agent_sdk::palette::Theme::builtin("light-high-contrast").expect("a built-in"),
        );
        assert!(app.frozen.is_none(), "the old styles are not drawn again");
        assert_eq!(app.frozen_high, 0);
        assert_eq!((app.scroll, app.unseen), (scroll, unseen));
    }

    /// Every block's lines were built in the old palette's styles, so a new theme
    /// builds all of them again, and the surface draws in the new one from then on.
    #[test]
    fn a_new_theme_redraws_every_block_in_it() {
        let mut app = App::new(String::new(), History::at(None));
        assert_eq!(app.palette.theme().name(), "dark");
        app.dirty = app.blocks.len();
        app.set_theme(
            servo_agent_sdk::palette::Theme::builtin("light-high-contrast").expect("a built-in"),
        );
        assert_eq!(app.palette.theme().name(), "light-high-contrast");
        assert_eq!(app.dirty, 0, "every block is drawn again");
    }

    /// A window that happens to begin right after a break begins on a whole line,
    /// and that line is the oldest one it has room for. Dropping it anyway lost the
    /// first line of every preview that landed on a boundary.
    #[test]
    fn a_tail_that_begins_after_a_break_keeps_the_line_it_begins_with() {
        let text = format!("{}\nsecond\nthird\n", "x".repeat(TAIL * 2));
        let kept = tail(&text);
        assert!(kept.starts_with("second\n"), "{kept:?}");
    }

    /// The same boundary one step earlier: the read starts mid-line, so the line it
    /// starts in is partial and the whole one after it is the first that is kept.
    #[test]
    fn a_read_that_starts_mid_line_drops_the_line_it_starts_in() {
        let path =
            std::env::temp_dir().join(format!("servo-agent-tui-break-{}", std::process::id()));
        let body = format!("first\n{}\nlast\n", "x".repeat(64));
        std::fs::write(&path, &body).expect("the output file is written");
        // A window that begins inside `first` keeps nothing of it.
        let (more, whole) =
            read_tail(path.to_str().unwrap(), (body.len() - 3) as u64).expect("read");
        std::fs::remove_file(&path).ok();
        assert!(!whole, "a read that starts mid-file is not the whole file");
        assert!(!more.starts_with("first"), "{more:?}");
        assert!(more.ends_with("last\n"), "{more:?}");
    }

    /// A window that begins exactly after `first`'s break keeps the whole line,
    /// which is what the missing check cost.
    #[test]
    fn a_read_that_starts_after_a_break_keeps_the_line_after_it() {
        let path =
            std::env::temp_dir().join(format!("servo-agent-tui-whole-{}", std::process::id()));
        let body = format!("first\n{}\nlast\n", "x".repeat(64));
        std::fs::write(&path, &body).expect("the output file is written");
        let max = (body.len() - "first\n".len()) as u64;
        let (more, whole) = read_tail(path.to_str().unwrap(), max).expect("read");
        std::fs::remove_file(&path).ok();
        assert!(!whole, "a read that starts mid-file is not the whole file");
        assert!(more.starts_with(&"x".repeat(64)), "{more:?}");
        assert!(more.ends_with("last\n"), "{more:?}");
    }

    #[test]
    fn a_long_tail_is_cut_at_a_line_break() {
        let text = format!("{}\nlast line\n", "x".repeat(TAIL * 2));
        let kept = tail(&text);
        assert!(kept.len() <= TAIL);
        assert!(kept.ends_with("last line\n"));
    }

    /// 1,500 of these are 4,500 bytes, so the tail cut lands inside one unless it
    /// is moved to a character boundary.
    #[test]
    fn a_tail_is_cut_between_characters_rather_than_inside_one() {
        let mut app = app();
        app.apply(started("c1"));
        app.apply(event(EventPayload::ToolOutput {
            call_id: call("c1"),
            data: "日".repeat(1_500),
        }));
        let output = tools(&app)[0].output.clone();
        let kept = tools(&app)[0].output_bytes;
        assert!(!output.is_empty(), "the tail is kept");
        assert!(
            "日".repeat(1_500).contains(&output),
            "the tail is a run of whole characters: {} bytes kept, {kept:?} said",
            output.len()
        );
    }

    fn user_said(text: &str) -> StreamItem {
        event(EventPayload::UserMessage {
            msg_id: MsgId::from("m1".to_owned()),
            content: vec![ContentPart::Text {
                text: text.to_owned(),
            }],
            steered: false,
        })
    }

    fn skill_load_run(id: &str, command: &str, exit_code: i32) -> [StreamItem; 2] {
        let mut start = started_payload(id);
        if let EventPayload::ToolStarted { command: said, .. } = &mut start {
            *said = command.to_owned();
        }
        [
            event(start),
            finished(id, Some(exit_code), "the skill's whole text\n"),
        ]
    }

    /// The turn a skill's slash command sends is the whole of the skill, and the
    /// transcript keeps one block saying which, in the live stream and in a replay.
    #[test]
    fn a_turn_that_loads_a_skill_is_one_skill_block() {
        let mut app = app();
        app.replay(
            [
                user_said("<skill name=\"fix\">\nDo the fix.\n</skill>\n\nARGUMENTS: 12"),
                user_said("<skill name=\"fix\">\nbody\n</skill>"),
            ],
            &[],
        );
        let skills: Vec<&str> = app
            .blocks
            .iter()
            .filter_map(|block| match block {
                Block::Skill { name } => Some(name.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(skills, ["fix", "fix"]);
        assert!(
            !app.blocks
                .iter()
                .any(|block| matches!(block, Block::User { .. })),
            "the skill's text is not drawn as the person's own words"
        );
    }

    /// Only a turn that opens with the tag is one: words that mention it, and a tag
    /// naming something no skill is called, are the person's own words.
    #[test]
    fn only_a_turn_that_opens_with_a_well_formed_skill_tag_is_a_skill() {
        assert_eq!(skill_turns("<skill name=\"fix\">\nbody\n</skill>"), ["fix"]);
        assert_eq!(
            skill_turns("<skill name=\"a-b-2\">\nbody\n</skill>\n\nARGUMENTS: 12 now"),
            ["a-b-2"]
        );
        for text in [
            "please run <skill name=\"fix\">\nbody\n</skill>",
            "<skill name=\"Fix\">\nbody\n</skill>",
            "<skill name=\"\">\nbody\n</skill>",
            "<skill name=\"fix\"> inline\n</skill>",
            "<skill name=\"fix\">",
            "<skill name=\"fix>\nbody\n</skill>",
            &format!("<skill name=\"{}\">\nbody\n</skill>", "a".repeat(65)),
            // Opens like one and never closes, or has more after it than a command
            // sends: the person's own words.
            "<skill name=\"fix\">\nbody",
            "<skill name=\"fix\">\nbody\n</skill>\nand then I want this too",
            "<skill name=\"fix\">\nbody\n</skill> trailing",
            "<skill name=\"fix\">\nbody\n</skill>\n\nARGUMENTS:",
        ] {
            assert!(skill_turns(text).is_empty(), "{text}");
        }
        let mut app = app();
        app.replay([user_said("<skill name=\"Fix\">\nbody\n</skill>")], &[]);
        assert!(matches!(app.blocks[0], Block::User { .. }));
        let mut typed = self::app();
        typed.replay(
            [user_said(
                "<skill name=\"fix\">\nwhat I typed, never closed",
            )],
            &[],
        );
        assert!(
            matches!(&typed.blocks[0], Block::User { text, .. } if text.contains("what I typed")),
            "a message that only opens the way a skill's does is drawn as written"
        );
    }

    /// A prompt naming more than one skill sends every loaded skill first and the
    /// prompt as the arguments after them: the transcript sees one skill row per
    /// name, even with files after the arguments, and a malformed later block
    /// keeps the whole turn as written.
    #[test]
    fn an_inline_prompt_loads_every_skill_then_its_arguments() {
        let turns = vec![
            "<skill name=\"fix\">\nDo the fix.\n</skill>".to_owned(),
            "<skill name=\"review\">\nReview it.\n</skill>".to_owned(),
        ];
        let combined = inline_skill_turn(&turns, "  fix and review this  ");
        assert_eq!(
            combined,
            "<skill name=\"fix\">\nDo the fix.\n</skill>\n\n<skill name=\"review\">\nReview it.\n</skill>\n\nARGUMENTS: fix and review this"
        );
        assert_eq!(skill_turns(&combined), ["fix", "review"]);
        assert_eq!(
            skill_turns(&format!(
                "{combined}\n\n<file path=\"notes.txt\">\none\n</file>"
            )),
            ["fix", "review"],
            "the mention suffix follows the arguments, not the skill tag"
        );
        assert!(
            skill_turns(&format!(
                "{turns0}\n\n<skill name=\"review\">\nunclosed",
                turns0 = turns[0]
            ))
            .is_empty(),
            "a malformed second block keeps the first from being read as a skill"
        );

        assert!(skill_accepted(&combined, "fix and review this"));
        let redacted =
            combined.replace("review this", "[redacted] this") + "\n[redacted 1 secret(s)]";
        assert!(
            skill_accepted(&redacted, "fix and review this"),
            "what the session redacts still names the line that became the turn"
        );
        assert!(!skill_accepted(&redacted, "fix and review that"));
        assert!(!skill_accepted(&turns[0], "fix and review this"));
    }

    /// The model loads a skill by running `skill load <name>`; only that whole
    /// command is read as one, and only once it has finished being written.
    #[test]
    fn only_the_whole_skill_load_command_is_a_skill_load() {
        let mut app = app();
        for item in skill_load_run("c1", "ls", 0) {
            app.apply(item);
        }
        let mut read = |command: &str, state| {
            let Some(Block::Tool(tool)) = app.blocks.last_mut() else {
                panic!("a command block");
            };
            tool.command = command.to_owned();
            tool.state = state;
            tool.skill_load().map(str::to_owned)
        };
        assert_eq!(
            read("skill load fix", ToolState::Ok).as_deref(),
            Some("fix")
        );
        assert_eq!(
            read("  skill   load   fix  ", ToolState::Running).as_deref(),
            Some("fix")
        );
        for command in [
            "skill load fix && ls",
            "skill load",
            "skill load Fix",
            "skill load fix extra",
            "skill ls",
            "echo skill load fix",
            "skill load fix; skill load other",
            "skill load $(whoami)",
        ] {
            assert_eq!(read(command, ToolState::Ok), None, "{command}");
        }
        assert_eq!(
            read("skill load fix", ToolState::Composing),
            None,
            "half a name is not a name"
        );
    }

    /// A group counts a skill the model loaded as a skill and not as a command, and
    /// a skill a person loaded the same, so `loaded 2 skills` is both.
    #[test]
    fn a_group_counts_the_skills_loaded_apart_from_the_commands_run() {
        let mut app = app();
        app.replay([user_said("<skill name=\"fix\">\nbody\n</skill>")], &[]);
        app.apply(started("c1"));
        app.apply(finished("c1", Some(0), "ok\n"));
        for item in skill_load_run("c2", "skill load other", 0) {
            app.apply(item);
        }
        for item in skill_load_run("c3", "skill load missing", 1) {
            app.apply(item);
        }
        let stats = summary_stats(&app.blocks[..3]).expect("something to say");
        assert_eq!((stats.commands, stats.skills), (1, 2), "{stats:?}");
        assert!(
            groupable(&app.blocks[0]) && groupable(&app.blocks[2]),
            "a skill block joins the working group"
        );
        assert!(
            !groupable(&app.blocks[3]),
            "a skill load that failed is news, like any failed command"
        );
        assert_eq!(
            summary_stats(&app.blocks[3..]).map(|s| (s.commands, s.skills)),
            None,
            "and counts as neither"
        );
    }

    fn warnings_in(app: &App) -> Vec<&str> {
        app.blocks
            .iter()
            .filter_map(|block| match block {
                Block::Note {
                    kind: NoteKind::Warning,
                    text,
                } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    /// What a session opened with is said above the first line the person sends and
    /// gone once they send it, leaving what the replay showed and what they did.
    #[test]
    fn the_warnings_a_session_opened_with_go_when_the_first_line_is_sent() {
        let mut app = app();
        app.replay(
            [started("c1"), finished("c1", Some(0), "ok")],
            &[
                "the session was started by a newer build".to_owned(),
                "a second".to_owned(),
            ],
        );
        assert_eq!(warnings_in(&app).len(), 2);
        let before = app.blocks.len();
        app.dirty = usize::MAX;
        app.clear_startup_warnings();
        assert!(warnings_in(&app).is_empty(), "both are gone");
        assert_eq!(app.blocks.len(), before - 2, "and nothing else with them");
        assert_eq!(tools(&app).len(), 1, "the replayed command stays");
        assert_eq!(
            app.dirty,
            before - 2,
            "the view rebuilds from where they were"
        );

        app.warning("raised mid-session");
        app.clear_startup_warnings();
        assert_eq!(
            warnings_in(&app),
            ["raised mid-session"],
            "only once, only theirs"
        );
    }

    /// A line printed before the first one is sent stays, and so does a warning the
    /// session raised after it opened: the surface took note of where the opening
    /// ones are, not of every warning there is.
    #[test]
    fn only_the_opening_warnings_are_cleared() {
        let mut app = app();
        app.replay([], &["opening".to_owned()]);
        app.said("`/help` output");
        app.warning("raised later");
        app.clear_startup_warnings();
        assert_eq!(warnings_in(&app), ["raised later"]);
        assert!(
            app.blocks
                .iter()
                .any(|block| matches!(block, Block::Output(_)))
        );
    }

    #[test]
    fn a_session_that_opened_clean_has_nothing_to_clear() {
        let mut app = app();
        app.replay([], &[]);
        app.warning("raised later");
        app.clear_startup_warnings();
        assert_eq!(warnings_in(&app), ["raised later"]);
    }

    /// A provider may use one id twice; the second result belongs to the second
    /// block, and the first keeps the one it was given.
    #[test]
    fn a_result_is_paired_once_so_a_reused_id_pairs_in_order() {
        let mut app = app();
        app.replay(
            [
                started("c1"),
                finished("c1", Some(0), "first"),
                started("c1"),
                finished("c1", Some(0), "second"),
            ],
            &[],
        );
        let output: Vec<&str> = tools(&app)
            .iter()
            .map(|tool| tool.output.as_str())
            .collect();
        assert_eq!(output, vec!["first", "second"]);
    }

    /// A hook that faults is turned off and the point goes on, so the turn it was
    /// watching can finish: drawing that as a failure would paint a red block and
    /// take the turn's own mark over a turn that succeeded.
    #[test]
    fn a_plugin_that_faulted_is_a_warning_and_the_turn_still_succeeds() {
        let mut app = app();
        app.apply(event(EventPayload::PluginError {
            plugin: "guard".to_owned(),
            point: servo_agent_sdk::HookPoint::TurnStart,
            message: "the hook panicked: it was not expecting that".to_owned(),
        }));
        assert!(
            !app.blocks
                .iter()
                .any(|block| matches!(block, Block::Failure { .. })),
            "a recoverable fault is drawn as a failure"
        );
        assert!(
            app.blocks.iter().any(|block| matches!(
                block,
                Block::Note {
                    kind: NoteKind::Warning,
                    text
                } if text.contains("guard") && text.contains("turned off")
            )),
            "the fault is not on screen as a warning: {:?}",
            notes(&app)
        );
    }

    #[test]
    fn a_command_finalizes_the_reply_that_named_it() {
        let mut app = app();
        app.apply(delta("running it"));
        app.apply(started("c1"));
        app.apply(delta("the next one"));
        let said = replies(&app);
        assert_eq!(said.len(), 2, "each response gets its own block: {said:?}");
        assert_eq!(said[0], "running it");
        assert_eq!(said[1], "the next one");
    }

    #[test]
    fn a_finish_that_never_started_says_what_the_executor_said() {
        let mut app = app();
        app.apply(finished("c1", None, "the arguments were not valid JSON"));
        assert!(tools(&app).is_empty(), "there is no block to update");
        assert!(
            app.blocks.iter().any(|block| matches!(
                block,
                Block::Failure { problem, .. } if problem.contains("not valid JSON")
            )),
            "the executor's complaint is on screen"
        );
    }

    /// A failure belongs to the line that caused it, and that line says so itself:
    /// the call that prints the failure also marks the turn it followed as one that
    /// did not run, so a band cannot promise success over a failure underneath it.
    /// Nothing is read from the neighbours, and an earlier turn keeps its outcome.
    /// The turn that lost its mark is drawn again. The band's lines are cached,
    /// so a mark taken away without telling the cache leaves the old diamond on
    /// screen — the failure printed under a band still promising it ran.
    #[test]
    fn a_failure_marks_the_turn_it_followed_as_stale() {
        let mut app = app();
        app.slashed("/model");
        app.slashed("/nonesuch");
        let band = app.blocks.len() - 1;
        // Everything drawn, as it is after a frame at rest.
        app.settle(crate::view::Settled {
            top: 0,
            bottom: 0,
            window: 0,
            follow: true,
            height: 0,
            command: None,
            frozen: None,
            unseen: 0,
            high: 0,
            force_stop_shown: false,
        });
        assert_eq!(app.dirty, app.blocks.len(), "nothing is left to build");

        app.failed("there is no `/nonesuch`", None);
        assert!(
            app.dirty <= band,
            "the band at {band} keeps stale lines: the cache starts at {}",
            app.dirty
        );
    }

    #[test]
    fn a_failure_marks_the_turn_it_followed_as_one_that_did_not_run() {
        let mut app = app();
        app.slashed("/model");
        app.slashed("/nonesuch");
        app.failed(
            "there is no `/nonesuch`",
            Some("/help lists what this build has".to_owned()),
        );
        let turns: Vec<bool> = app
            .blocks
            .iter()
            .filter_map(|block| match block {
                Block::User { ran, .. } => Some(*ran),
                _ => None,
            })
            .collect();
        assert_eq!(turns, [true, false], "only the line that failed is marked");
        assert!(
            matches!(
                app.blocks.last(),
                Some(Block::Failure { problem, hint: Some(hint) })
                    if problem == "there is no `/nonesuch`"
                        && hint == "/help lists what this build has"
            ),
            "the problem and the next step are one block"
        );
    }

    #[test]
    fn a_finish_for_an_id_an_earlier_call_used_leaves_that_call_alone() {
        let mut app = app();
        app.apply(started("c1"));
        app.apply(finished("c1", Some(0), "done"));
        // A second call took the same id and its arguments did not parse, so there
        // is a finish and no start: that is a call that never ran, not this one.
        app.apply(finished("c1", None, "the arguments were not valid JSON"));
        let tool = tools(&app)[0];
        assert_eq!(tool.output, "done", "the command that ran keeps its result");
        assert!(matches!(tool.state, ToolState::Ok), "and the way it ended");
        assert!(
            app.blocks.iter().any(|block| matches!(
                block,
                Block::Failure { problem, .. } if problem.contains("not valid JSON")
            )),
            "the executor's complaint is on screen"
        );
    }

    #[test]
    fn a_resume_shows_the_model_it_is_running_with_only_when_it_says_one() {
        let mut app = app();
        app.apply(event(session_resumed(Some("other/model"))));
        assert_eq!(
            app.model, "other/model",
            "the model `-m` gave the resume is the one the status line shows"
        );
        app.apply(event(session_resumed(None)));
        assert_eq!(
            app.model, "other/model",
            "a resume that names no model leaves the one already shown"
        );
    }

    #[test]
    fn a_reasoning_change_sets_or_clears_the_effort_the_app_shows() {
        let mut app = app();
        assert_eq!(app.effort, None, "a fresh app has no effort in force");
        let high = "high".parse().expect("a valid level");
        app.apply(event(EventPayload::ReasoningChanged {
            reasoning_effort: Some(high),
        }));
        assert_eq!(app.effort.as_deref(), Some("high"));
        app.apply(event(EventPayload::ReasoningChanged {
            reasoning_effort: None,
        }));
        assert_eq!(app.effort, None, "a cleared override leaves no level shown");
    }

    #[test]
    fn a_replayed_reasoning_change_sets_or_clears_the_effort_the_app_shows() {
        let mut app = app();
        let high = "high".parse().expect("a valid level");
        let change = |effort| {
            event(EventPayload::ReasoningChanged {
                reasoning_effort: effort,
            })
        };
        app.replay(vec![change(Some(high)), change(None)], &[]);
        assert_eq!(
            app.effort, None,
            "the last change before now is what counts"
        );
    }

    #[test]
    fn a_reload_that_cleared_the_override_leaves_no_level_shown() {
        let mut app = app();
        let high = "high".parse().expect("a valid level");
        let reloaded = |cleared| {
            event(EventPayload::SessionReloaded {
                system_prompt_sha256: servo_agent_sdk::Sha256Hex::new("abc"),
                system_prompt_blob: servo_agent_sdk::BlobRef::new("sha256:abc"),
                plugins: Vec::new(),
                api: None,
                executor: None,
                reasoning_effort_cleared: cleared,
            })
        };
        app.apply(event(EventPayload::ReasoningChanged {
            reasoning_effort: Some(high),
        }));

        app.apply(reloaded(false));
        assert_eq!(app.effort.as_deref(), Some("high"), "a kept level stays");

        app.apply(reloaded(true));
        assert_eq!(app.effort, None);
    }

    #[test]
    fn what_a_command_says_is_a_new_revision() {
        let mut app = app();
        // Everything built and the cache told nothing is owed, then one line.
        fn owed(app: &mut App, add: impl FnOnce(&mut App), what: &str) {
            app.settle(crate::view::Settled {
                top: 0,
                bottom: 0,
                window: 0,
                follow: true,
                height: 0,
                command: None,
                frozen: None,
                unseen: 0,
                high: 0,
                force_stop_shown: false,
            });
            let built = app.blocks.len();
            add(app);
            assert_eq!(app.blocks.len(), built + 1, "{what} joins the transcript");
            assert_eq!(app.dirty, built, "{what} is the one the cache is missing");
        }
        owed(
            &mut app,
            |app| app.said("/help listed what there is"),
            "a line a command printed",
        );
        owed(
            &mut app,
            |app| app.remark("no `/nope` here"),
            "a line the surface says on its own",
        );
        owed(
            &mut app,
            |app| app.slashed("/help"),
            "the command echoed where a typed line goes",
        );
    }

    #[test]
    fn a_command_with_no_exit_code_is_not_a_success() {
        let mut app = app();
        app.apply(started("c1"));
        app.apply(finished("c1", None, ""));
        assert!(tools(&app)[0].state == ToolState::Failed);
    }

    #[test]
    fn the_status_waits_for_the_model_again_once_a_command_ends() {
        let mut app = app();
        app.apply(started("c1"));
        app.apply(finished("c1", Some(0), ""));
        assert_eq!(app.status.activity().as_deref(), Some("Working"));
    }

    /// Reasoning arrives as its own delta, ahead of any word of the reply, and it
    /// has to land somewhere: the reply's own slot, which is not yet a block the
    /// transcript can see, because a turn that thinks before it speaks has nothing
    /// else on the screen to hold it.
    #[test]
    fn a_thought_arrives_before_the_reply_that_follows_it() {
        let mut app = app();
        app.apply(thought("The tests are slow. "));
        app.apply(thought("Run them with --quiet."));
        assert_eq!(app.blocks.len(), 1, "a thought opens the reply it precedes");
        let Block::Reply {
            text, reasoning, ..
        } = &app.blocks[0]
        else {
            panic!("a thought goes into the reply");
        };
        assert_eq!(text, "");
        assert_eq!(reasoning, "The tests are slow. Run them with --quiet.");
        app.apply(delta("Running them now."));
        let Block::Reply {
            text, reasoning, ..
        } = &app.blocks[0]
        else {
            panic!("the reply is the same block");
        };
        assert_eq!(text, "Running them now.");
        assert_eq!(reasoning, "The tests are slow. Run them with --quiet.");
    }

    /// The call is drawn from its fragments, before the executor has it: the model
    /// writes `bash`'s arguments in pieces, and the row that shows the command
    /// arriving is on screen for the whole of that wait.
    #[test]
    fn a_call_is_drawn_while_the_model_is_still_writing_it() {
        let mut app = app();
        app.apply(fragment(0, Some("c1"), r#"{"comm"#));
        let drawn = tools(&app);
        assert_eq!(drawn.len(), 1, "a named bash call is drawn at once");
        assert_eq!(drawn[0].command, "", "half a key is not a command");
        assert_eq!(drawn[0].description, "Writing bash command...");
        assert!(drawn[0].description_placeholder);
        app.apply(fragment(0, None, r#"and": "cargo te"#));
        let drawn = tools(&app);
        assert_eq!(drawn.len(), 1);
        assert!(drawn[0].state == ToolState::Composing, "not yet a command");
        assert_eq!(drawn[0].command, "cargo te");
        app.apply(fragment(0, None, r#"st"}"#));
        let drawn = tools(&app);
        assert_eq!(drawn.len(), 1, "the command grows on the row it opened");
        assert_eq!(drawn[0].command, "cargo test");
    }

    /// The row's own head is the model's sentence about the command, and that
    /// sentence is written after the command as often as before it: the head
    /// keeps up either way, and is never the tool's own name.
    #[test]
    fn the_call_says_what_it_does_as_soon_as_the_model_says_it() {
        let mut app = app();
        app.apply(fragment(0, Some("c1"), r#"{"command": "cargo test","#));
        let drawn = tools(&app);
        assert_eq!(drawn.len(), 1);
        assert_eq!(drawn[0].description, "Writing bash command...");
        assert!(drawn[0].description_placeholder);
        app.apply(fragment(0, None, r#""description": "Runs the suit"#));
        assert_eq!(
            tools(&app)[0].description,
            "Runs the suit",
            "the head grows with the sentence being written"
        );
        assert!(!tools(&app)[0].description_placeholder);
        app.apply(fragment(0, None, r#"e"}"#));
        let drawn = tools(&app);
        assert_eq!(drawn[0].description, "Runs the suite");
        assert_eq!(drawn[0].command, "cargo test", "the command is unchanged");
    }

    /// The sentence comes before the command as often as after it, and it is the
    /// only thing the model has said for as long as it is the only thing it has
    /// said: a row that waited for the command would keep the model's own words
    /// off the screen through exactly the wait they explain.
    #[test]
    fn a_description_alone_opens_the_row_the_command_arrives_on() {
        let mut app = app();
        app.apply(fragment(
            0,
            Some("c1"),
            r#"{"description": "Runs the suite"}"#,
        ));
        let drawn = tools(&app);
        assert_eq!(drawn.len(), 1, "the sentence is enough to draw the call");
        assert_eq!(drawn[0].description, "Runs the suite");
        assert_eq!(drawn[0].command, "", "the command has not been written yet");
        app.apply(fragment(
            0,
            None,
            r#"{"description": "Runs the suite","command": "cargo test"}"#,
        ));
        let drawn = tools(&app);
        assert_eq!(drawn.len(), 1, "the command lands on the row already open");
        assert_eq!(drawn[0].command, "cargo test");
        assert_eq!(drawn[0].description, "Runs the suite");
    }

    /// The reply is complete before the command starts, and the hooks between the
    /// two can take a moment: the row under the reader's eye through that gap is
    /// the one the call is about to run on, not a second one that says the same.
    #[test]
    fn a_composed_call_outlives_the_reply_and_is_taken_over_when_it_starts() {
        let mut app = app();
        app.apply(fragment(
            0,
            Some("c1"),
            r#"{"command": "ls","description": "Lists"}"#,
        ));
        app.apply(event(reply_payload("Listing it.")));
        let drawn = tools(&app);
        assert_eq!(drawn.len(), 1, "the finished reply keeps the call it wrote");
        assert!(
            drawn[0].state == ToolState::Composing,
            "the call has not started yet"
        );
        app.apply(started("c1"));
        let drawn = tools(&app);
        assert_eq!(drawn.len(), 1, "one call, one row");
        assert!(drawn[0].state == ToolState::Running);
        assert_eq!(drawn[0].command, "ls");
        assert!(
            app.composing.is_empty(),
            "the call is no longer being written"
        );
    }

    /// Two calls written and never started take two rows back, and the one below
    /// has moved up by the time the one above is gone: a row that stayed behind
    /// would say a command ran in a turn where none did.
    #[test]
    fn two_composed_calls_that_never_start_are_both_taken_back() {
        let mut app = app();
        app.apply(fragment(0, Some("c1"), r#"{"command": "ls"}"#));
        app.apply(fragment(1, Some("c2"), r#"{"command": "pwd"}"#));
        assert_eq!(tools(&app).len(), 2, "a row each, while they are written");
        app.apply(event(EventPayload::TurnFinished {
            turn_id: TurnId::from("t1".to_owned()),
            reason: TurnReason::Completed,
            stopped_by: None,
        }));
        assert_eq!(
            tools(&app).len(),
            0,
            "neither command ran, so neither row stands"
        );
    }

    /// The real call takes the row the fragments opened rather than a second one,
    /// so a turn that calls one command does not show the same command twice.
    #[test]
    fn the_started_call_takes_over_the_row_it_was_written_on() {
        let mut app = app();
        app.apply(fragment(0, Some("c1"), r#"{"command": "ls"}"#));
        app.apply(started("c1"));
        let drawn = tools(&app);
        assert_eq!(drawn.len(), 1, "one call, one row");
        assert!(drawn[0].state == ToolState::Running, "the call has started");
        assert_eq!(drawn[0].command, "ls");
        assert!(
            app.composing.is_empty(),
            "the call is no longer being written"
        );
    }

    /// A turn that spends its first seconds thinking is the case the surface used
    /// to draw as nothing at all, so the status says which of the two silences it
    /// is in and the clock keeps time on whichever one.
    #[test]
    fn the_status_says_whether_the_model_is_thinking_or_working() {
        let mut app = app();
        app.apply(event(EventPayload::TurnStarted {
            turn_id: servo_agent_sdk::TurnId::new("t1"),
        }));
        assert_eq!(app.status.activity().as_deref(), Some("Working"));
        assert!(app.turn_ms.is_some(), "the turn is being clocked");
        app.apply(thought("Let me look."));
        assert_eq!(app.status.activity().as_deref(), Some("Thinking"));
        app.apply(delta("Looking."));
        assert_eq!(app.status.activity().as_deref(), Some("Working"));
        app.apply(fragment(0, Some("c1"), r#"{"command": "ls"}"#));
        assert_eq!(app.status.activity().as_deref(), Some("Executing"));
    }

    /// The thought's window is the thinking and nothing after it. A clock left
    /// running through the answer reports the model's answering time as time spent
    /// thinking, and the number it settles on is the one the log never recorded.
    #[test]
    fn the_thoughts_clock_stops_when_the_answer_starts() {
        let mut app = app();
        app.apply(event(EventPayload::TurnStarted {
            turn_id: TurnId::from("t1".to_owned()),
        }));
        app.apply(thought("Let me look."));
        // Forty seconds in, which is what the tick would have counted.
        app.thinking = Some(Instant::now() - Duration::from_secs(40));
        app.spin();
        let counting = thought_of(&app).expect("the thought is being clocked");
        assert!(counting >= Duration::from_secs(40), "{counting:?}");

        app.apply(delta("Looking."));
        assert!(
            app.thinking.is_none(),
            "the answer closes the window it ended"
        );
        // The clock the row shows is the window it took, not the turn.
        app.spin();
        let thought = thought_of(&app).expect("the thought is still timed");
        assert!(
            thought.abs_diff(counting) < Duration::from_secs(1),
            "the answer does not add to the thought: {thought:?}"
        );
    }

    /// The thought's clock moves every tick, but the thought behind it does not.
    /// Marking the reply dirty for a four-character clock made every tick parse
    /// and lay out the whole accumulated reasoning again.
    #[test]
    fn a_thoughts_clock_tick_does_not_rebuild_the_reply() {
        let mut app = app();
        app.apply(event(EventPayload::TurnStarted {
            turn_id: TurnId::from("t1".to_owned()),
        }));
        app.apply(thought("Let me look."));
        app.settle(crate::view::Settled {
            top: 0,
            bottom: 0,
            window: 0,
            follow: true,
            height: 0,
            command: None,
            frozen: None,
            unseen: 0,
            high: 0,
            force_stop_shown: false,
        });
        let settled = app.dirty;
        app.spin();
        assert_eq!(
            app.dirty, settled,
            "the clock moved without the block's body changing"
        );
    }

    /// A turn thinks again after it has answered, and the second thought gets a
    /// window of its own. The row over the reasoning says what is happening: a
    /// thought left closed over the second one would report the first one's number
    /// while the second one streams, which is the row saying the thinking is over
    /// above thinking that is arriving.
    #[test]
    fn a_second_thought_after_the_answer_opens_its_own_window() {
        let mut app = app();
        app.apply(event(EventPayload::TurnStarted {
            turn_id: TurnId::from("t1".to_owned()),
        }));
        app.apply(thought("Let me look."));
        app.thinking = Some(Instant::now() - Duration::from_secs(7));
        app.apply(delta("Looking."));
        let first = thought_of(&app).expect("the thought was timed");

        app.apply(thought("Hm, the suite is slow."));

        assert!(
            app.thinking.is_some(),
            "the model is thinking again, so a window is open"
        );
        let reopened = thought_of(&app).expect("the second thought is timed");
        assert!(
            reopened < first,
            "the second window counts from the second thought: {reopened:?} \
             against the first, {first:?}"
        );
        assert!(thinking_of(&app), "the block says the model is thinking");
    }

    /// A call is the answer taking shape, so it ends the thought too: the row that
    /// said the model was thinking over the call it was writing was the surface
    /// disagreeing with the `◜` at the call's own mark.
    #[test]
    fn a_call_the_thought_led_to_ends_the_thought() {
        let mut app = app();
        app.apply(event(EventPayload::TurnStarted {
            turn_id: TurnId::from("t1".to_owned()),
        }));
        app.apply(thought("The suite is slow, so run it quiet."));
        app.thinking = Some(Instant::now() - Duration::from_secs(12));
        app.apply(fragment(0, Some("c1"), "{\"command\":"));

        assert!(app.thinking.is_none(), "the call closes the window");
        let thought = thought_of(&app).expect("the thought keeps its window");
        assert!(thought >= Duration::from_secs(12), "{thought:?}");
    }

    /// The row that previews the reply previews the call when the round has no
    /// words in it yet, because that is the round where the model looks stalled.
    #[test]
    fn the_status_previews_the_call_when_there_is_no_text_yet() {
        let mut app = app();
        app.apply(event(EventPayload::TurnStarted {
            turn_id: servo_agent_sdk::TurnId::new("t1"),
        }));
        assert_eq!(app.preview(), None);
        app.apply(fragment(0, Some("c1"), r#"{"command": "cargo test"}"#));
        assert_eq!(app.preview().as_deref(), Some("cargo test"));
        app.apply(delta("Running them."));
        assert_eq!(
            app.preview().as_deref(),
            Some("Running them."),
            "the words are what the row previews once there are any"
        );
    }

    #[test]
    fn finishing_a_turn_leaves_the_turns_still_queued() {
        let mut app = app();
        app.sent("second".to_owned());
        app.sent("third".to_owned());
        app.apply(event(EventPayload::TurnStarted {
            turn_id: TurnId::from("t1".to_owned()),
        }));
        assert_eq!(app.queued, ["third"]);
        app.apply(event(EventPayload::TurnFinished {
            turn_id: TurnId::from("t1".to_owned()),
            reason: TurnReason::Completed,
            stopped_by: None,
        }));
        assert_eq!(
            app.queued,
            ["third"],
            "the turn that has not started is still queued"
        );
    }

    #[test]
    fn output_belongs_to_the_newest_running_call_with_that_id() {
        let mut app = app();
        app.apply(started("c1"));
        app.apply(finished("c1", Some(0), "first"));
        app.apply(started("c1"));
        app.apply(event(EventPayload::ToolOutput {
            call_id: call("c1"),
            data: "second".to_owned(),
        }));
        let tools = tools(&app);
        assert_eq!(tools[0].output, "first", "the finished block is untouched");
        assert_eq!(tools[1].output, "second");
    }

    /// A turn a command sent for the person waits in the dock as the line that
    /// ran the command, and recall already has that line from `slashed`.
    #[test]
    fn a_turn_sent_by_a_command_is_docked_as_its_line_and_not_recalled_twice() {
        let mut app = app();
        app.slashed("/review the diff");
        app.sent_by_command("/review the diff".to_owned());
        assert_eq!(app.queued, ["/review the diff"]);
        assert!(
            matches!(app.status, Status::Thinking),
            "the session owes a turn from the moment it is sent"
        );
        assert_eq!(
            app.history.entries(),
            ["/review the diff"],
            "the line is in recall once, from the command, not again from the turn"
        );
    }

    #[test]
    fn a_turn_sent_by_a_command_while_one_runs_leaves_the_status_alone() {
        let mut app = app();
        app.apply(started("t1"));
        let before = app.status.busy();
        app.sent_by_command("/review".to_owned());
        assert!(before && app.status.busy());
        assert_eq!(app.queued, ["/review"]);
    }

    #[test]
    fn a_line_sent_mid_reply_does_not_split_it() {
        let mut app = app();
        app.apply(delta("half an answer"));
        app.sent("queued".to_owned());
        app.apply(delta(", and the rest"));
        assert_eq!(replies(&app), vec!["half an answer, and the rest"]);
    }

    #[test]
    fn shift_enter_inserts_a_newline_instead_of_sending() {
        let mut app = app();
        app.input.insert("first");
        let action = app.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT));
        assert!(action == Action::None, "the line is not sent");
        assert_eq!(app.input.text(), "first\n");
    }

    /// The newline is the shift-enter and nothing else: the ctrl-j that used to
    /// start one reaches no arm and so neither opens a line nor sends the one
    /// being written.
    #[test]
    fn ctrl_j_does_not_start_a_new_line() {
        let mut app = app();
        app.input.insert("first");
        assert!(
            app.key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::CONTROL)) == Action::None,
            "a removed newline key neither sends nor does anything else"
        );
        assert_eq!(app.input.text(), "first", "the line is left as it was");
    }

    /// The terminals that cannot tell Ctrl+Enter from Enter send Alt+Enter as an
    /// escape and an Enter, so that is the alternate submit they can reach: it does
    /// what Ctrl+Enter does under each setting, and is never a newline.
    #[test]
    fn alt_enter_is_the_alternate_submit_where_ctrl_enter_cannot_be_sent() {
        for (mode, steers) in [
            (SubmitWhileRunning::Steer, false),
            (SubmitWhileRunning::Queue, true),
        ] {
            let mut app = app();
            app.submit_while_running = mode;
            app.status = Status::Working;
            app.input.insert("and then the docs");
            let expected = match steers {
                true => Action::Steer("and then the docs".to_owned()),
                false => Action::Send("and then the docs".to_owned()),
            };
            assert_eq!(
                app.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT)),
                expected,
                "{mode}"
            );
            assert_eq!(app.input.text(), "", "the field is emptied either way");
        }
    }

    fn modifier(code: ModifierKeyCode, kind: KeyEventKind) -> KeyEvent {
        KeyEvent::new_with_kind(KeyCode::Modifier(code), KeyModifiers::NONE, kind)
    }

    /// A terminal that reports a modifier key on its own says when Ctrl or Option goes
    /// down and when it comes up, and the app follows it: that is what lets the send
    /// control show the other mode while the key is held.
    #[test]
    fn a_held_ctrl_or_alt_is_followed_until_it_is_let_go() {
        for code in [
            ModifierKeyCode::LeftControl,
            ModifierKeyCode::RightControl,
            ModifierKeyCode::LeftAlt,
            ModifierKeyCode::RightAlt,
        ] {
            let mut app = app();
            assert!(!app.alternate_held());
            app.key(modifier(code, KeyEventKind::Press));
            assert!(app.alternate_held(), "{code:?} is down");
            app.key(modifier(code, KeyEventKind::Release));
            assert!(!app.alternate_held(), "{code:?} is up");
        }
    }

    #[test]
    fn the_alternate_stays_held_until_every_key_that_holds_it_is_up() {
        let mut app = app();
        app.key(modifier(ModifierKeyCode::LeftAlt, KeyEventKind::Press));
        app.key(modifier(ModifierKeyCode::LeftControl, KeyEventKind::Press));
        app.key(modifier(ModifierKeyCode::LeftAlt, KeyEventKind::Release));
        assert!(app.alternate_held(), "Ctrl is still down");
        app.key(modifier(
            ModifierKeyCode::LeftControl,
            KeyEventKind::Release,
        ));
        assert!(!app.alternate_held());
    }

    /// Shift is the newline key, not the alternate submit, so holding it changes
    /// nothing about what `Enter` does.
    #[test]
    fn shift_is_not_the_alternate() {
        let mut app = app();
        app.key(modifier(ModifierKeyCode::LeftShift, KeyEventKind::Press));
        assert!(!app.alternate_held());
    }

    /// A key typed while Ctrl is down says so in its own modifiers, and that is not
    /// a release.
    #[test]
    fn a_key_typed_with_the_modifier_down_leaves_it_held() {
        let mut app = app();
        app.key(modifier(ModifierKeyCode::LeftControl, KeyEventKind::Press));
        app.key(KeyEvent::new_with_kind(
            KeyCode::Char('a'),
            KeyModifiers::CONTROL,
            KeyEventKind::Press,
        ));
        assert!(app.alternate_held());
    }

    /// A terminal can lose the release: the window lost focus with the key down. The
    /// next key typed says no modifier is down, so the control goes back instead of
    /// staying on the other mode.
    #[test]
    fn a_plain_key_corrects_a_release_the_terminal_never_sent() {
        let mut app = app();
        app.key(modifier(ModifierKeyCode::LeftAlt, KeyEventKind::Press));
        app.key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));
        assert!(!app.alternate_held());
    }

    /// The release of an ordinary key carries no news about the modifiers.
    #[test]
    fn the_release_of_an_ordinary_key_does_not_move_the_held_keys() {
        let mut app = app();
        app.key(modifier(ModifierKeyCode::LeftAlt, KeyEventKind::Press));
        app.key(KeyEvent::new_with_kind(
            KeyCode::Char('a'),
            KeyModifiers::NONE,
            KeyEventKind::Release,
        ));
        assert!(app.alternate_held());
    }

    #[test]
    fn alt_enter_with_nothing_running_starts_a_turn() {
        let mut app = app();
        app.input.insert("hello");
        assert_eq!(
            app.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT)),
            Action::Send("hello".to_owned())
        );
    }

    #[test]
    fn alt_enter_on_an_empty_field_asks_for_nothing_and_adds_no_line() {
        let mut app = app();
        app.status = Status::Working;
        assert!(app.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT)) == Action::None);
        assert_eq!(app.input.text(), "");
    }

    #[test]
    fn ctrl_enter_takes_the_alternate_submit_and_clears_the_field() {
        let mut app = app();
        app.input.insert("and then the budget");
        let action = app.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL));
        assert!(
            action == Action::Send("and then the budget".to_owned()),
            "with nothing running there is nothing to steer, so it starts a turn"
        );
        assert_eq!(app.input.text(), "");
    }

    /// What a key does to a line typed over a running turn, under each setting:
    /// `Enter` is the setting and `Ctrl+Enter` is the other one.
    #[test]
    fn enter_follows_the_setting_while_a_turn_runs_and_ctrl_enter_does_the_other_thing() {
        let cases = [
            (SubmitWhileRunning::Steer, KeyModifiers::NONE, true),
            (SubmitWhileRunning::Steer, KeyModifiers::CONTROL, false),
            (SubmitWhileRunning::Queue, KeyModifiers::NONE, false),
            (SubmitWhileRunning::Queue, KeyModifiers::CONTROL, true),
        ];
        for (mode, modifiers, steers) in cases {
            let mut app = app();
            app.submit_while_running = mode;
            app.status = Status::Working;
            app.input.insert("use the v2 api");
            let expected = match steers {
                true => Action::Steer("use the v2 api".to_owned()),
                false => Action::Send("use the v2 api".to_owned()),
            };
            assert_eq!(
                app.key(KeyEvent::new(KeyCode::Enter, modifiers)),
                expected,
                "{mode} with {modifiers:?}"
            );
            assert_eq!(app.input.text(), "", "the field is emptied either way");
        }
    }

    /// With no turn running there is no turn to steer: whichever key and whichever
    /// setting, the line starts one.
    #[test]
    fn an_idle_surface_sends_whatever_the_setting_and_the_key() {
        for mode in SubmitWhileRunning::ALL {
            for modifiers in [KeyModifiers::NONE, KeyModifiers::CONTROL] {
                let mut app = app();
                app.submit_while_running = mode;
                app.input.insert("hello");
                assert_eq!(
                    app.key(KeyEvent::new(KeyCode::Enter, modifiers)),
                    Action::Send("hello".to_owned()),
                    "{mode} with {modifiers:?}"
                );
            }
        }
    }

    /// A slash line is the surface's, whatever is running and whichever key sent
    /// it: it is never handed to the session to steer.
    #[test]
    fn a_slash_line_is_never_steered() {
        for modifiers in [KeyModifiers::NONE, KeyModifiers::CONTROL] {
            let mut app = app();
            app.status = Status::Working;
            app.input.insert("/help");
            assert_eq!(
                app.key(KeyEvent::new(KeyCode::Enter, modifiers)),
                Action::Slash("/help".to_owned()),
                "{modifiers:?}"
            );
        }
    }

    fn user_message(text: &str, steered: bool) -> StreamItem {
        event(EventPayload::UserMessage {
            msg_id: MsgId::from("m2".to_owned()),
            content: vec![ContentPart::Text {
                text: text.to_owned(),
            }],
            steered,
        })
    }

    /// A background-job wake tells the person what activated the harness and
    /// not the internal prompt the model was handed to resume itself.
    #[test]
    fn a_wake_is_shown_as_what_activated_the_harness() {
        for (count, caption) in [
            (1, "Servo activated from 1 background job completing"),
            (2, "Servo activated from 2 background jobs completing"),
        ] {
            let mut app = app();
            assert!(app.apply(event(EventPayload::DeveloperMessage {
                msg_id: MsgId::from("m_wake".to_owned()),
                content: "Background jobs you asked to wake on settled: - build".to_owned(),
                trigger: Some(WakeTrigger::BackgroundJobs { count }),
            })));
            assert_eq!(notes(&app), [caption]);
            assert!(matches!(
                app.blocks.as_slice(),
                [Block::Note {
                    kind: NoteKind::Wake,
                    ..
                }]
            ));
            assert!(user_blocks(&app).is_empty());
        }
    }

    /// A wake trigger this build does not know still shows that Servo was
    /// activated, rather than being refused or shown as nothing.
    #[test]
    fn an_unknown_wake_trigger_is_shown_generically() {
        let mut app = app();
        assert!(app.apply(event(EventPayload::DeveloperMessage {
            msg_id: MsgId::from("m_wake".to_owned()),
            content: "A future wake prompt".to_owned(),
            trigger: Some(WakeTrigger::Unknown {
                kind: "future_trigger".to_owned(),
                fields: std::collections::BTreeMap::new(),
            }),
        })));
        assert_eq!(notes(&app), ["Servo activated"]);
        assert!(matches!(
            app.blocks.as_slice(),
            [Block::Note {
                kind: NoteKind::Wake,
                ..
            }]
        ));
    }

    fn user_blocks(app: &App) -> Vec<&str> {
        app.blocks
            .iter()
            .filter_map(|block| match block {
                Block::User { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    fn turn_id(id: &str) -> TurnId {
        TurnId::from(id.to_owned())
    }

    /// The words of the lines waiting in the steering dock, oldest first.
    fn waiting(app: &App) -> Vec<&str> {
        app.steering.iter().map(|line| line.text.as_str()).collect()
    }

    fn started_turn(app: &mut App, id: &str) {
        app.apply(event(EventPayload::TurnStarted {
            turn_id: turn_id(id),
        }));
    }

    fn finished_turn(app: &mut App, id: &str, reason: TurnReason) {
        app.apply(event(EventPayload::TurnFinished {
            turn_id: turn_id(id),
            reason,
            stopped_by: None,
        }));
    }

    #[test]
    fn a_steered_line_waits_in_its_own_dock_and_starts_nothing() {
        let mut app = app();
        app.status = Status::Working;
        app.steered("use the v2 api".to_owned(), turn_id("t1"));
        assert_eq!(waiting(&app), ["use the v2 api"]);
        assert!(app.queued.is_empty(), "it is not a turn waiting to run");
        assert!(
            matches!(app.status, Status::Working),
            "the running turn's own state is untouched"
        );
    }

    /// The session answers where a line went: into the turn, or behind it because
    /// the turn could not take it. The dock a line waits in follows the answer, and
    /// a steered line remembers which turn took it.
    #[test]
    fn a_line_waits_in_the_dock_the_session_says_it_went_to() {
        let mut app = app();
        app.delivered("steered".to_owned(), &Delivery::Steered(turn_id("t1")));
        app.delivered("queued".to_owned(), &Delivery::Queued(turn_id("t2")));
        assert_eq!(waiting(&app), ["steered"]);
        assert_eq!(app.steering[0].turn, turn_id("t1"));
        assert_eq!(app.queued, ["queued"]);
    }

    /// A line leaves the dock when the turn that took it commits a steered message,
    /// and the message is drawn where the turn read it. The words match first,
    /// because they are what the dock holds, and the oldest line goes when they
    /// do not, because the log holds what redaction and hooks left of them.
    #[test]
    fn a_committed_steered_message_leaves_the_dock_and_joins_the_transcript() {
        let mut app = app();
        started_turn(&mut app, "t1");
        app.steered("first".to_owned(), turn_id("t1"));
        app.steered("second".to_owned(), turn_id("t1"));
        app.apply(user_message("second", true));
        assert_eq!(
            waiting(&app),
            ["first"],
            "the same words went, not the oldest"
        );
        app.apply(user_message("first, after redaction", true));
        assert!(
            waiting(&app).is_empty(),
            "no words matched, so the oldest went"
        );
        assert_eq!(user_blocks(&app), ["second", "first, after redaction"]);
    }

    /// A steered message belongs to the turn that is running, so a line another
    /// turn took is not the one it answers, whatever order they were typed in.
    #[test]
    fn a_steered_message_does_not_clear_a_line_another_turn_took() {
        let mut app = app();
        started_turn(&mut app, "t1");
        app.steered("for the next turn".to_owned(), turn_id("t2"));
        app.apply(user_message("something else", true));
        assert_eq!(waiting(&app), ["for the next turn"]);
        assert_eq!(user_blocks(&app), ["something else"]);
    }

    #[test]
    fn a_refused_steered_line_leaves_the_dock_and_keeps_the_one_behind_it() {
        let mut app = app();
        started_turn(&mut app, "t1");
        app.sent("queued before".to_owned());
        app.steered("refused".to_owned(), turn_id("t1"));
        app.steered("after".to_owned(), turn_id("t1"));
        app.apply(event(EventPayload::SteerRefused {
            turn_id: turn_id("t1"),
        }));
        assert_eq!(waiting(&app), ["after"]);
        finished_turn(&mut app, "t1", TurnReason::Stopped);
        assert_eq!(app.queued, ["after", "queued before"]);
        assert!(matches!(app.status, Status::Working));
    }

    #[test]
    fn a_message_that_opens_a_turn_leaves_the_steering_dock_alone() {
        let mut app = app();
        started_turn(&mut app, "t1");
        app.steered("waiting".to_owned(), turn_id("t1"));
        app.apply(user_message("a new turn", false));
        assert_eq!(waiting(&app), ["waiting"]);
        assert_eq!(user_blocks(&app), ["a new turn"]);
    }

    /// A `user.message` as the core writes one that carries files: the files
    /// first, in the order they were sent, then the words.
    fn user_message_of(content: Vec<ContentPart>, steered: bool) -> StreamItem {
        event(EventPayload::UserMessage {
            msg_id: MsgId::from("m3".to_owned()),
            content,
            steered,
        })
    }

    fn image(name: Option<&str>) -> ContentPart {
        ContentPart::Image {
            media_type: "image/png".to_owned(),
            blob: BlobRef::new("sha256:img"),
            name: name.map(str::to_owned),
        }
    }

    fn document(media_type: &str, name: &str) -> ContentPart {
        ContentPart::Document {
            media_type: media_type.to_owned(),
            blob: BlobRef::new("sha256:doc"),
            name: name.to_owned(),
        }
    }

    fn words(text: &str) -> ContentPart {
        ContentPart::Text {
            text: text.to_owned(),
        }
    }

    fn attachment(kind: AttachmentKind, name: Option<&str>) -> Attachment {
        Attachment {
            kind,
            name: name.map(str::to_owned),
        }
    }

    /// The words and files of every turn the transcript holds, in order.
    fn turns(app: &App) -> Vec<(&str, &[Attachment])> {
        app.blocks
            .iter()
            .filter_map(|block| match block {
                Block::User {
                    text, attachments, ..
                } => Some((text.as_str(), attachments.as_slice())),
                _ => None,
            })
            .collect()
    }

    /// A live or resumed session shows what was submitted: the turn carries each
    /// file in the order it was sent, and the words are only the words.
    #[test]
    fn a_message_with_files_becomes_a_turn_that_carries_them_in_order() {
        let message = || {
            user_message_of(
                vec![
                    image(Some("shot.png")),
                    document("application/pdf", "spec.pdf"),
                    image(None),
                    words("compare these"),
                ],
                false,
            )
        };
        let expected = [
            attachment(AttachmentKind::Image, Some("shot.png")),
            attachment(AttachmentKind::Pdf, Some("spec.pdf")),
            attachment(AttachmentKind::Image, None),
        ];

        let mut live = app();
        live.apply(message());
        assert_eq!(turns(&live), [("compare these", expected.as_slice())]);

        let mut resumed = self::app();
        resumed.replay([message()], &[]);
        assert_eq!(turns(&resumed), [("compare these", expected.as_slice())]);
    }

    /// Files with no words are still a turn, with or without the empty text part
    /// a writer may leave after them, so the reply that answers them is not
    /// drawn over nothing.
    #[test]
    fn a_message_of_files_alone_is_still_a_turn() {
        for content in [
            vec![image(Some("shot.png"))],
            vec![image(Some("shot.png")), words("")],
            vec![image(Some("shot.png")), words("  \n")],
        ] {
            let mut app = app();
            app.apply(user_message_of(content.clone(), false));
            let turns = turns(&app);
            assert_eq!(turns.len(), 1, "{content:?}");
            assert!(turns[0].0.trim().is_empty(), "{content:?}");
            assert_eq!(
                turns[0].1,
                [attachment(AttachmentKind::Image, Some("shot.png"))],
                "{content:?}"
            );
        }
    }

    /// A message with neither words nor files has nothing to draw, as before, and
    /// one with words alone is the turn it always was.
    #[test]
    fn a_text_only_message_is_unchanged_and_an_empty_one_still_draws_nothing() {
        let mut app = app();
        app.apply(user_message("just words", false));
        app.apply(user_message_of(vec![words("   ")], false));
        app.apply(user_message_of(Vec::new(), false));
        assert_eq!(turns(&app), [("just words", [].as_slice())]);
    }

    /// The log decides what a document is: only a PDF is called one.
    #[test]
    fn a_document_that_is_not_a_pdf_is_not_drawn_as_one() {
        let mut app = app();
        app.apply(user_message_of(
            vec![document("text/plain", "notes.txt"), words("read")],
            false,
        ));
        assert_eq!(
            turns(&app)[0].1,
            [attachment(AttachmentKind::Document, Some("notes.txt"))]
        );
    }

    /// A recording is a file a turn carried like an image or a PDF: it is drawn
    /// by its kind and name, not dropped from the turn.
    #[test]
    fn an_audio_file_is_a_file_the_turn_carried() {
        let mut app = app();
        app.apply(user_message_of(
            vec![
                ContentPart::Audio {
                    media_type: "audio/wav".to_owned(),
                    blob: BlobRef::new("sha256:aud"),
                    name: "memo.wav".to_owned(),
                },
                words("transcribe"),
            ],
            false,
        ));
        assert_eq!(
            turns(&app),
            [(
                "transcribe",
                [attachment(AttachmentKind::Audio, Some("memo.wav"))].as_slice()
            )]
        );
    }

    /// The steering dock matches on the words alone, so a steered message that
    /// carried files leaves it exactly as one without them does.
    #[test]
    fn a_steered_message_with_files_leaves_the_dock_by_its_words() {
        let mut app = app();
        started_turn(&mut app, "t1");
        app.steered("first".to_owned(), turn_id("t1"));
        app.steered("second".to_owned(), turn_id("t1"));
        app.apply(user_message_of(
            vec![image(Some("shot.png")), words("second")],
            true,
        ));
        assert_eq!(waiting(&app), ["first"], "the same words went");
        assert_eq!(
            turns(&app),
            [(
                "second",
                [attachment(AttachmentKind::Image, Some("shot.png"))].as_slice()
            )]
        );
    }

    /// Lines the turn ended without reading are queued by the session as turns of
    /// their own, ahead of what was already queued, and the dock says so.
    #[test]
    fn lines_a_turn_never_read_move_to_the_front_of_the_queue_when_it_ends() {
        let mut app = app();
        started_turn(&mut app, "t1");
        app.sent("queued before".to_owned());
        app.steered("never read".to_owned(), turn_id("t1"));
        app.steered("also never read".to_owned(), turn_id("t1"));
        finished_turn(&mut app, "t1", TurnReason::Interrupted);
        assert!(app.steering.is_empty());
        assert_eq!(
            app.queued,
            ["never read", "also never read", "queued before"],
            "the steered lines run first, in the order they were typed"
        );
        assert!(
            matches!(app.status, Status::Working),
            "turns are owed, so the surface stays busy until they start"
        );
    }

    /// The session may have started the next turn before this surface has read the
    /// last one's ending, and a line steered into that turn is its own to read.
    #[test]
    fn only_the_lines_of_the_turn_that_ended_are_queued() {
        let mut app = app();
        started_turn(&mut app, "t1");
        app.steered("for the turn ending".to_owned(), turn_id("t1"));
        app.steered("for the turn already running".to_owned(), turn_id("t2"));
        finished_turn(&mut app, "t1", TurnReason::Completed);
        assert_eq!(app.queued, ["for the turn ending"]);
        assert_eq!(waiting(&app), ["for the turn already running"]);
    }

    #[test]
    fn a_turn_that_read_every_steered_line_leaves_nothing_to_requeue() {
        let mut app = app();
        started_turn(&mut app, "t1");
        app.steered("read".to_owned(), turn_id("t1"));
        app.apply(user_message("read", true));
        finished_turn(&mut app, "t1", TurnReason::Completed);
        assert!(app.steering.is_empty());
        assert!(app.queued.is_empty());
        assert!(matches!(app.status, Status::Idle));
    }

    #[test]
    fn a_turn_nothing_will_start_is_not_owed_a_steered_line_either() {
        let mut app = app();
        app.steered("waiting".to_owned(), turn_id("t1"));
        app.unreported();
        assert!(app.steering.is_empty());
    }

    #[test]
    fn enter_on_an_empty_field_asks_for_nothing() {
        let mut app = app();
        let action = app.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(action == Action::None);
    }

    fn reply_payload(text: &str) -> EventPayload {
        EventPayload::ModelResponse {
            req_id: ReqId::from("r1".to_owned()),
            msg_id: MsgId::from("m1".to_owned()),
            reasoning: None,
            text: text.to_owned(),
            tool_calls: Vec::new(),
            finish_reason: FinishReason::new(FinishReason::STOP),
            usage: Usage::default(),
            latency_ms: 1,
            thought_ms: None,
            raw_blob: BlobRef::new(""),
            interrupted: false,
            reasoning_details: None,
            served: None,
            reasoning_field: None,
        }
    }

    #[test]
    fn a_retry_with_no_text_clears_what_the_attempt_before_it_streamed() {
        let mut app = app();
        app.apply(delta("partial answer"));
        app.apply(event(reply_payload("")));
        assert_eq!(
            replies(&app),
            [""],
            "the empty reply is what the model said, not what the failed attempt did"
        );
    }

    /// A delta arrives mid-read: the reader stays anchored to the row they paged
    /// to instead of being pulled back down to the newest line by every chunk.
    #[test]
    fn a_reader_paged_up_keeps_their_place_when_a_delta_arrives() {
        let mut app = app();
        app.sent("a question".to_owned());
        app.apply(delta("the reply begins"));
        app.settle(crate::view::Settled {
            top: 30,
            bottom: 0,
            window: 0,
            follow: false,
            height: 0,
            command: None,
            frozen: None,
            unseen: 0,
            high: 0,
            force_stop_shown: false,
        });
        app.apply(delta(" and goes on"));
        assert_eq!(app.scroll, 30, "the reader is left where they were reading");
        assert!(
            !app.follow,
            "the view does not follow a reader who paged up"
        );
        app.settle(crate::view::Settled {
            top: 0,
            bottom: 0,
            window: 0,
            follow: true,
            height: 0,
            command: None,
            frozen: None,
            unseen: 0,
            high: 0,
            force_stop_shown: false,
        });
        app.apply(delta(" and on"));
        assert!(app.follow, "a reader at the bottom follows the reply");
    }

    /// The vim keys are the arrow gestures under another name: a screen for the
    /// pair a hand pages with and half of one for the pair it nudges with, so a
    /// reader who came up on vim does not have to learn a second set here.
    #[test]
    fn the_vim_keys_page_the_transcript_by_the_steps_the_arrows_use() {
        let mut app = app();
        app.settle(crate::view::Settled {
            top: 100,
            bottom: 0,
            window: 0,
            follow: false,
            height: 20,
            command: None,
            frozen: None,
            unseen: 0,
            high: 0,
            force_stop_shown: false,
        });
        let key = |ch| KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL);
        app.key(key('u'));
        assert_eq!(app.scroll, 90, "ctrl-u is half a screen up");
        app.key(key('d'));
        assert_eq!(app.scroll, 100, "ctrl-d is half a screen down");
        app.key(key('f'));
        assert_eq!(app.scroll, 120, "ctrl-f is a screen down");
        app.key(key('b'));
        assert_eq!(app.scroll, 100, "ctrl-b is a screen up");
        assert!(!app.follow, "a reader who paged up is not following");
    }

    /// A draft is what the reader is writing while the turn they are reading
    /// runs, so the key that pages up must leave it in the field.
    #[test]
    fn paging_up_leaves_the_draft_in_the_field() {
        let mut app = app();
        app.input.insert("and then the budget");
        app.key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!(app.input.text(), "and then the budget");
    }

    #[test]
    fn a_wheel_notch_moves_two_rows() {
        let mut app = app();
        app.settle(crate::view::Settled {
            top: 10,
            bottom: 0,
            window: 0,
            follow: false,
            height: 20,
            command: None,
            frozen: None,
            unseen: 0,
            high: 0,
            force_stop_shown: false,
        });
        let notch = |kind| MouseEvent {
            kind,
            column: 0,
            row: 0,
            modifiers: KeyModifiers::NONE,
        };
        assert!(app.wheel(&notch(MouseEventKind::ScrollDown)));
        assert_eq!(app.scroll, 12, "a notch down is two rows");
        assert!(app.wheel(&notch(MouseEventKind::ScrollUp)));
        assert_eq!(app.scroll, 10, "a notch up is two rows");
    }

    /// The attempt that failed is not part of the reply: a retry starts empty
    /// instead of streaming onto what the attempt before it had written.
    #[test]
    fn a_retry_starts_the_reply_from_nothing() {
        let mut app = app();
        app.apply(delta("Hello"));
        app.apply(event(EventPayload::ModelRetry {
            req_id: ReqId::from("r1".to_owned()),
            attempt: 2,
            error_kind: ErrorKind::new(ErrorKind::CONNECT),
            status: None,
            retry_in_ms: 1,
        }));
        app.apply(delta("Hi"));
        assert_eq!(replies(&app), ["Hi"]);
    }

    /// A redraw during a stream builds the block that changed, not the session.
    #[test]
    fn a_delta_marks_only_the_reply_it_streams_into() {
        let mut app = app();
        app.apply(delta("an older reply"));
        app.settle(crate::view::Settled {
            top: 0,
            bottom: 0,
            window: 0,
            follow: true,
            height: 0,
            command: None,
            frozen: None,
            unseen: 0,
            high: 0,
            force_stop_shown: false,
        });
        app.apply(delta("the new reply"));
        assert_eq!(
            app.dirty,
            app.blocks.len() - 1,
            "only the reply being written is built again"
        );
    }

    /// What the block reports it wrote is the whole output, not the window that
    /// was left of it after the cut.
    #[test]
    fn the_size_reported_survives_the_cut() {
        let mut app = app();
        app.apply(started("c1"));
        let chunk = format!("{}\n", "x".repeat(TAIL / 2));
        for _ in 0..4 {
            app.apply(event(EventPayload::ToolOutput {
                call_id: call("c1"),
                data: chunk.clone(),
            }));
        }
        let tool = tools(&app)[0];
        assert!(tool.output.len() <= TAIL, "the window is cut");
        assert_eq!(
            tool.output_bytes,
            Some((chunk.len() * 4) as u64),
            "every byte that arrived is counted"
        );
    }

    #[test]
    fn a_running_command_keeps_its_last_line_when_the_output_is_cut() {
        let mut app = app();
        app.apply(started("c1"));
        app.apply(event(EventPayload::ToolOutput {
            call_id: call("c1"),
            data: format!("{}\n", "x".repeat(TAIL)),
        }));
        let output = tools(&app)[0].output.clone();
        assert!(
            output.len() > 1,
            "a line that fills the window is not cut back to its newline"
        );
        assert!(output.len() <= TAIL);
    }

    #[test]
    fn a_block_expanded_mid_command_reads_the_capture_it_started_before() {
        let path =
            std::env::temp_dir().join(format!("servo-agent-tui-capture-{}", std::process::id()));
        let body = format!("{}\n", "y".repeat(TAIL * 2));
        std::fs::write(&path, &body).expect("the capture is written");
        let mut app = app();
        app.apply(started("c1"));
        // The draw is what says which command the screen holds, and this test
        // calls the toggle without one.
        app.command = Some(0);
        app.toggle_output();
        app.apply(event(EventPayload::ToolFinished {
            call_id: call("c1"),
            exit_code: Some(0),
            signal: None,
            timed_out: false,
            interrupted: false,
            shell_reset: false,
            cwd: None,
            duration_ms: 1,
            output_inline: "preview".to_owned(),
            output_path: Some(path.to_str().unwrap().to_owned()),
            output_bytes: body.len() as u64,
            output_lines: 2,
            binary: false,
        }));
        let tool = &tools(&app)[0];
        std::fs::remove_file(&path).ok();
        assert!(tool.expanded);
        assert!(
            tool.output.len() > TAIL,
            "the expanded block shows the capture, not the collapsed preview"
        );
    }

    /// A preview can be longer than the output it previews — the note stands for
    /// a little output in many cells — so the capture is read because there is
    /// one, not because a count says it is bigger than the preview.
    #[test]
    fn a_capture_is_read_however_short_the_output_it_previews() {
        let path = std::env::temp_dir().join(format!(
            "servo-agent-tui-short-capture-{}",
            std::process::id()
        ));
        let body = "abc\n";
        std::fs::write(&path, body).expect("the capture is written");
        let mut app = app();
        app.apply(started("c1"));
        app.apply(event(EventPayload::ToolFinished {
            call_id: call("c1"),
            exit_code: Some(0),
            signal: None,
            timed_out: false,
            interrupted: false,
            shell_reset: false,
            cwd: None,
            duration_ms: 1,
            output_inline: "[… 0 lines / 0b omitted]".to_owned(),
            output_path: Some(path.to_str().unwrap().to_owned()),
            output_bytes: body.len() as u64,
            output_lines: 1,
            binary: false,
        }));
        app.command = Some(0);
        app.toggle_output();
        let tool = &tools(&app)[0];
        std::fs::remove_file(&path).ok();
        assert!(tool.expanded);
        assert_eq!(
            tool.output, body,
            "the capture is shown, not the longer note that previewed it"
        );
        assert!(tool.output_whole, "the read was the whole file");
    }

    /// A single line past the budget leaves core with nothing to keep inline but
    /// its omission note. Collapsing to that note would throw away the output the
    /// block was streaming, so the capture is what the block draws.
    #[test]
    fn a_collapsed_block_draws_the_capture_when_inline_holds_only_a_note() {
        let path = std::env::temp_dir().join(format!(
            "servo-agent-tui-collapsed-capture-{}",
            std::process::id()
        ));
        let body = format!(
            "{}
last line\n",
            "z".repeat(TAIL * 2)
        );
        std::fs::write(&path, &body).expect("the capture is written");
        let note = format!(
            "[… 1 lines / {} bytes omitted; full output: {}]",
            body.len(),
            path.display()
        );
        let mut app = app();
        app.apply(started("c1"));
        app.apply(event(EventPayload::ToolFinished {
            call_id: call("c1"),
            exit_code: Some(0),
            signal: None,
            timed_out: false,
            interrupted: false,
            shell_reset: false,
            cwd: None,
            duration_ms: 1,
            output_inline: note,
            output_path: Some(path.to_str().unwrap().to_owned()),
            output_bytes: body.len() as u64,
            output_lines: 1,
            binary: false,
        }));
        let tool = &tools(&app)[0];
        std::fs::remove_file(&path).ok();
        assert!(!tool.expanded);
        assert!(
            tool.output.ends_with("last line\n"),
            "the collapsed block shows the output, not the note: {:?}",
            tool.output
        );
        assert!(tool.output.len() <= TAIL);
    }

    /// A first line longer than the inline budget leaves the note followed by the
    /// tail core preserved. The note is then the first inline line, not the whole
    /// inline text, and it is not the output's first line: the preview row reads
    /// the capture's head instead of naming the capture it came from.
    #[test]
    fn a_note_before_the_preserved_tail_does_not_become_the_output_head() {
        let path = std::env::temp_dir().join(format!(
            "servo-agent-tui-capture-head-{}",
            std::process::id()
        ));
        let body = format!("the real first line\nlast line\n{}\n", "y".repeat(TAIL));
        std::fs::write(&path, &body).expect("the capture is written");
        let note = format!(
            "[… 1 lines / {} bytes omitted; full output: {}]",
            body.len(),
            path.display()
        );
        let mut app = app();
        app.apply(started("c1"));
        app.apply(event(EventPayload::ToolFinished {
            call_id: call("c1"),
            exit_code: Some(0),
            signal: None,
            timed_out: false,
            interrupted: false,
            shell_reset: false,
            cwd: None,
            duration_ms: 1,
            output_inline: format!("{note}\nlast line\n"),
            output_path: Some(path.to_str().unwrap().to_owned()),
            output_bytes: body.len() as u64,
            output_lines: 3,
            binary: false,
        }));
        let tool = &tools(&app)[0];
        std::fs::remove_file(&path).ok();
        assert_eq!(
            tool.output_head, "the real first line",
            "the preview is the output's first line, not the note"
        );
        assert!(
            !tool.output_head.contains("full output"),
            "the capture path is not the preview: {:?}",
            tool.output_head
        );
    }

    /// A hook rewrote the result, and a binary was summarised by size: neither is
    /// a note, so the inline text is the one to draw and the capture is not.
    #[test]
    fn a_rewritten_or_binary_result_is_not_replaced_by_its_capture() {
        let path = std::env::temp_dir().join(format!(
            "servo-agent-tui-rewritten-capture-{}",
            std::process::id()
        ));
        std::fs::write(&path, "the raw output\n").expect("the capture is written");
        let mut app = app();
        app.apply(started("c1"));
        app.apply(event(EventPayload::ToolFinished {
            call_id: call("c1"),
            exit_code: Some(0),
            signal: None,
            timed_out: false,
            interrupted: false,
            shell_reset: false,
            cwd: None,
            duration_ms: 1,
            output_inline: "the hook's rewrite".to_owned(),
            output_path: Some(path.to_str().unwrap().to_owned()),
            output_bytes: 16,
            output_lines: 1,
            binary: true,
        }));
        let tool = &tools(&app)[0];
        std::fs::remove_file(&path).ok();
        assert_eq!(tool.output, "the hook's rewrite");
    }

    /// The capture can be gone by the time the block draws, which is not a reason
    /// to lose the note: it is what the log has.
    #[test]
    fn a_capture_that_cannot_be_read_leaves_the_note() {
        let note = "[… 1 lines / 4097 bytes omitted]".to_owned();
        let mut app = app();
        app.apply(started("c1"));
        app.apply(event(EventPayload::ToolFinished {
            call_id: call("c1"),
            exit_code: Some(0),
            signal: None,
            timed_out: false,
            interrupted: false,
            shell_reset: false,
            cwd: None,
            duration_ms: 1,
            output_inline: note.clone(),
            output_path: Some("/nonexistent/servo-capture".to_owned()),
            output_bytes: 4097,
            output_lines: 1,
            binary: false,
        }));
        assert_eq!(tools(&app)[0].output, note);
    }

    #[test]
    fn an_accepted_turn_is_busy_before_it_starts() {
        let mut app = app();
        app.sent("go".to_owned());
        assert!(
            app.status.busy(),
            "a turn accepted but not started still stops ctrl-c from quitting"
        );
    }

    #[test]
    fn a_turn_the_session_could_not_report_on_does_not_exit_clean() {
        let mut app = app();
        app.sent("go".to_owned());
        app.unreported();
        assert!(
            !app.status.busy(),
            "the turn is over as far as the surface is"
        );
        assert_eq!(
            app.last,
            Some(TurnReason::Error),
            "a turn nobody could ask about is not reported as one that went well"
        );
    }

    #[test]
    fn a_turn_finishing_keeps_the_surface_busy_for_the_one_behind_it() {
        let mut app = app();
        app.sent("first".to_owned());
        app.sent("second".to_owned());
        let turn = TurnId::from("t1".to_owned());
        app.apply(event(EventPayload::TurnStarted {
            turn_id: turn.clone(),
        }));
        app.apply(event(EventPayload::TurnFinished {
            turn_id: turn,
            reason: TurnReason::Completed,
            stopped_by: None,
        }));
        assert!(
            app.status.busy(),
            "the turn that has not started is still owed"
        );
    }

    #[test]
    fn a_finish_for_a_turn_already_overtaken_leaves_the_new_one_alone() {
        let mut app = app();
        app.apply(event(EventPayload::TurnStarted {
            turn_id: TurnId::from("t1".to_owned()),
        }));
        app.apply(event(EventPayload::TurnStarted {
            turn_id: TurnId::from("t2".to_owned()),
        }));
        app.apply(delta("the newer reply"));
        app.apply(event(EventPayload::TurnFinished {
            turn_id: TurnId::from("t1".to_owned()),
            reason: TurnReason::Completed,
            stopped_by: None,
        }));
        assert_eq!(replies(&app), ["the newer reply"]);
        assert!(app.status.busy(), "the newer turn is still running");
    }

    /// A plugin stopping a turn is the turn not happening, so it takes the
    /// failure shape and says which plugin and why, rather than printing the
    /// stop's debug rendering at a reader.
    #[test]
    fn a_turn_a_plugin_stopped_is_a_failure_naming_it() {
        let mut app = app();
        let turn = TurnId::from("t1".to_owned());
        app.apply(event(EventPayload::TurnStarted {
            turn_id: turn.clone(),
        }));
        app.apply(event(EventPayload::TurnFinished {
            turn_id: turn,
            reason: TurnReason::Error,
            stopped_by: Some(StoppedBy {
                plugin: "guard".to_owned(),
                reason: "it asked for a secret".to_owned(),
            }),
        }));
        let failures: Vec<&str> = app
            .blocks
            .iter()
            .filter_map(|block| match block {
                Block::Failure { problem, .. } => Some(problem.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            failures,
            ["guard stopped the turn: it asked for a secret"],
            "the stop is said in prose, as a failure"
        );
    }

    /// The list is in front of the field, so it takes the keys that move through
    /// it and the keys that take a row; a key that changes the line is what shows
    /// it again after escape closed it.
    #[test]
    fn the_completion_list_takes_the_keys_that_move_in_it() {
        let mut app = app();
        app.candidates = ["help", "model", "new"]
            .iter()
            .map(|name| Candidate {
                name: (*name).to_owned(),
                summary: String::new(),
                aliases: Vec::new(),
                ..Candidate::default()
            })
            .collect();
        app.key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
        let menu = app.list().expect("a slash opens the list");
        assert_eq!(menu.rows.len(), 3, "every command answers a bare slash");

        // Down and up move the pick rather than walking the history, and `enter`
        // finishes the name the pick is on.
        app.key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(app.list().map(|menu| menu.picked), Some(1));
        app.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(
            app.input.text(),
            "/model ",
            "the row, and its arguments' space"
        );
        assert!(
            app.list().is_none(),
            "a finished name has nothing left to offer"
        );

        // Escape closes it without throwing the line away, and typing opens it
        // again on the narrower name.
        app.input.clear();
        for ch in ['/', 'm'] {
            app.key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        app.key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.list().is_none(), "escape closes the list");
        assert_eq!(app.input.text(), "/m", "the line is not thrown away");
        app.key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
        assert_eq!(
            app.list().map(|menu| menu.rows.len()),
            Some(3),
            "a key that changes the line opens the list again"
        );
    }

    /// A skill is completed after a `/` that begins a later word, just as a
    /// file is after `@`: the word before is kept, only the skill word is
    /// replaced, and a pasted slash is still somebody else's text.
    #[test]
    fn a_skill_completes_mid_prompt_and_a_pasted_slash_does_not() {
        let mut app = app();
        app.candidates = vec![
            Candidate {
                name: "help".to_owned(),
                summary: String::new(),
                aliases: Vec::new(),
                ..Candidate::default()
            },
            Candidate {
                name: "review".to_owned(),
                summary: String::new(),
                aliases: Vec::new(),
                kind: crate::menu::Kind::Skill,
            },
            Candidate {
                name: "revise".to_owned(),
                summary: String::new(),
                aliases: Vec::new(),
                kind: crate::menu::Kind::Skill,
            },
        ];
        app.input.replace("please /rev");
        let menu = app.list().expect("a later slash opens the skill list");
        assert_eq!(menu.source, crate::menu::Source::Skills);
        assert_eq!(
            named(&app),
            Some(vec!["review".to_owned(), "revise".to_owned()]),
            "ordinary commands do not answer inside a prompt"
        );
        app.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.input.text(), "please /review ");

        app.input.replace("before /rev after");
        for _ in 0..6 {
            app.key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        }
        assert_eq!(
            app.list().map(|menu| menu.source),
            Some(crate::menu::Source::Skills),
            "the cursor inside the word opens it"
        );
        app.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(
            app.input.text(),
            "before /review after",
            "the word after is kept and no space is doubled"
        );

        app.input.clear();
        app.paste(" /rev");
        assert!(
            app.list().is_none(),
            "a slash that came in a paste is not a trigger"
        );
    }

    /// A skill named after the lead of a prompt is loaded and sent as the
    /// arguments of that prompt, by canonical name and once, whichever alias was
    /// typed.
    #[test]
    fn a_skill_named_mid_prompt_is_loaded_rather_than_sent_as_typed() {
        let mut app = skills();
        app.input.replace("What is /okf ?");
        assert_eq!(
            pressed(&mut app, KeyCode::Enter),
            Action::InlineSkills {
                line: "What is /okf ?".to_owned(),
                skills: vec!["okf".to_owned()],
                steer: false,
            }
        );

        app.input
            .replace("please /REFERENCE and /review and /okf and /review now");
        assert_eq!(
            pressed(&mut app, KeyCode::Enter),
            Action::InlineSkills {
                line: "please /REFERENCE and /review and /okf and /review now".to_owned(),
                skills: vec!["okf".to_owned(), "review".to_owned()],
                steer: false,
            },
            "aliases resolve to the canonical name and a repeated name loads once"
        );

        for text in [
            "What is /missing ?",
            "What is /help ?",
            "read src/okf now",
            "see https://x/okf now",
        ] {
            app.input.replace(text);
            let action = pressed(&mut app, KeyCode::Enter);
            assert!(
                matches!(action, Action::Send(ref line) if line == text),
                "{text}: {action:?}"
            );
        }

        app.input.replace("What is ");
        app.paste("/okf ?");
        assert!(
            matches!(pressed(&mut app, KeyCode::Enter), Action::Send(ref line) if line == "What is /okf ?"),
            "a pasted slash names no skill"
        );

        app.input.replace("/okf now");
        assert_eq!(
            pressed(&mut app, KeyCode::Enter),
            Action::Slash("/okf now".to_owned()),
            "a leading slash is still the command itself"
        );
        app.input.replace("!cat /okf");
        assert_eq!(
            pressed(&mut app, KeyCode::Enter),
            Action::Shell("cat /okf".to_owned()),
            "a leading bang is still shell mode"
        );
    }

    /// Files named in a line that loads skills mid-prompt follow it as files,
    /// and what could not be read stays beside the line when the skill turn
    /// comes back, just as it does for a prompt with no skill.
    #[test]
    fn an_inline_skill_turn_keeps_its_file_and_its_mention_note() {
        let (_root, mut app) = workspace_with(&[("notes.txt", "one\ntwo")]);
        app.candidates = skills().candidates;
        chars(&mut app, "What is /okf about @notes.txt and @missing.txt");
        let Action::InlineSkills { line, skills, .. } = pressed(&mut app, KeyCode::Enter) else {
            panic!("a prompt naming a skill loads it");
        };
        let wire = app.wire(&line);
        let suffix = wire
            .strip_prefix(&line)
            .expect("the line leads the wire text")
            .to_owned();
        let files = crate::mention::split(&wire)
            .map(|(_, files)| files)
            .unwrap_or_default();
        app.slashed_with(&line, files);

        let turns = vec!["<skill name=\"okf\">\nUse OKF.\n</skill>".to_owned()];
        let sent = format!("{}{suffix}", inline_skill_turn(&turns, &line));
        app.apply(user_said(&sent));

        let loaded: Vec<&str> = app
            .blocks
            .iter()
            .filter_map(|block| match block {
                Block::Skill { name } => Some(name.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            loaded,
            skills.iter().map(String::as_str).collect::<Vec<_>>()
        );
        let Some(Block::User { files, .. }) = app.blocks.first() else {
            panic!("the typed line is shown first");
        };
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, "notes.txt");
        assert!(
            matches!(
                app.blocks.last(),
                Some(Block::Note { kind: NoteKind::Warning, text })
                    if text.contains("`@missing.txt` was sent as typed")
            ),
            "the note waited for the skill turn its line became"
        );
        assert!(app.mention_notes.is_empty());
    }

    /// A line naming a skill steers while a turn runs, under the same setting
    /// and alternate key as a line naming none.
    #[test]
    fn an_inline_skill_line_steers_while_a_turn_runs_when_its_submit_mode_steers() {
        let mut app = skills();
        app.status = Status::Working;
        for (mode, modifiers, steers) in [
            (SubmitWhileRunning::Steer, KeyModifiers::NONE, true),
            (SubmitWhileRunning::Steer, KeyModifiers::CONTROL, false),
            (SubmitWhileRunning::Queue, KeyModifiers::NONE, false),
            (SubmitWhileRunning::Queue, KeyModifiers::CONTROL, true),
        ] {
            app.submit_while_running = mode;
            app.input.replace("use /okf now");
            assert_eq!(
                app.key(KeyEvent::new(KeyCode::Enter, modifiers)),
                Action::InlineSkills {
                    line: "use /okf now".to_owned(),
                    skills: vec!["okf".to_owned()],
                    steer: steers,
                },
                "{mode} with {modifiers:?}"
            );
        }
    }

    /// A shifted arrow scrolls the transcript even while a list stands open.
    ///
    /// The list takes the plain arrows because the pick moves with them, but a
    /// shift is the reader asking for the view, and a list over the field is not a
    /// reason for the transcript to stop answering.
    #[test]
    fn a_list_standing_open_does_not_take_the_shifted_arrows() {
        let mut app = app();
        app.candidates = ["help", "model", "new"]
            .iter()
            .map(|name| Candidate {
                name: (*name).to_owned(),
                summary: String::new(),
                aliases: Vec::new(),
                ..Candidate::default()
            })
            .collect();
        app.settle(crate::view::Settled {
            top: 40,
            bottom: 0,
            window: 0,
            follow: false,
            height: 20,
            command: None,
            frozen: None,
            unseen: 0,
            high: 0,
            force_stop_shown: false,
        });
        app.key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
        assert_eq!(app.list().map(|menu| menu.picked), Some(0));

        app.key(KeyEvent::new(KeyCode::Up, KeyModifiers::SHIFT));
        assert_eq!(
            app.list().map(|menu| menu.picked),
            Some(0),
            "the pick stays where it was"
        );
        assert_eq!(app.scroll, 30, "the half page went to the transcript");

        app.key(KeyEvent::new(
            KeyCode::Up,
            KeyModifiers::SHIFT | KeyModifiers::CONTROL,
        ));
        assert_eq!(app.scroll, 29, "and a control with it is one row");
        assert_eq!(app.list().map(|menu| menu.picked), Some(0));
    }

    /// `Enter` on a command named by another spelling runs it.
    ///
    /// A line spelling any of a command's names is a whole command already, so
    /// there is nothing to offer and nothing to finish: finishing it would leave
    /// `/quit ` in the field for a second `Enter` that nobody was asked for.
    #[test]
    fn enter_on_an_alias_runs_the_command_it_names() {
        let mut app = app();
        app.candidates = vec![
            Candidate {
                name: "quit".to_owned(),
                summary: String::new(),
                aliases: vec!["exit".to_owned()],
                ..Candidate::default()
            },
            Candidate {
                name: "model".to_owned(),
                summary: String::new(),
                aliases: Vec::new(),
                ..Candidate::default()
            },
            // A longer name that the first row also matches: the row order must
            // not decide what `Enter` does with `/model`.
            Candidate {
                name: "model-set".to_owned(),
                summary: String::new(),
                aliases: Vec::new(),
                ..Candidate::default()
            },
        ];
        for ch in ['/', 'e', 'x', 'i', 't'] {
            app.key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        assert!(
            app.list().is_none(),
            "`/exit` names the command already, so there is nothing to offer"
        );
        assert_eq!(
            app.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            Action::Slash("/exit".to_owned())
        );
    }

    /// A list standing open does not take a modified `Enter`. `Shift+Enter` is a
    /// newline and `Ctrl+Enter` is a send whether or not the field happens to be
    /// offering a row, so the keyboard does not change under the person typing.
    #[test]
    fn a_modified_enter_is_not_the_lists_to_take() {
        let mut app = app();
        app.candidates = vec![Candidate {
            name: "help".to_owned(),
            summary: String::new(),
            aliases: Vec::new(),
            ..Candidate::default()
        }];
        for ch in ['/', 'h', 'e'] {
            app.key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        assert!(app.list().is_some(), "the line offers rows");

        let action = app.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT));
        assert_eq!(action, Action::None, "the line is not sent");
        assert_eq!(
            app.input.text(),
            "/he\n",
            "the row was not finished into the line either"
        );

        app.input.clear();
        for ch in ['/', 'h', 'e'] {
            app.key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        assert_eq!(
            app.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL)),
            Action::Slash("/he".to_owned()),
            "a modified enter still reaches the field's own meaning: this one sends"
        );
    }

    fn key(app: &mut App, code: KeyCode) {
        app.key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    fn chars(app: &mut App, text: &str) {
        for ch in text.chars() {
            key(app, KeyCode::Char(ch));
        }
    }

    /// The names the list is offering, or `None` when it is not open.
    fn named(app: &App) -> Option<Vec<String>> {
        app.list()
            .map(|menu| menu.rows.iter().map(|row| row.name.clone()).collect())
    }

    fn commands() -> App {
        let mut app = app();
        app.candidates = ["help", "model", "new", "quit"]
            .iter()
            .map(|name| Candidate {
                name: (*name).to_owned(),
                summary: String::new(),
                aliases: Vec::new(),
                ..Candidate::default()
            })
            .collect();
        app
    }

    fn skills() -> App {
        let mut app = app();
        app.candidates = vec![
            Candidate {
                name: "help".to_owned(),
                summary: String::new(),
                aliases: Vec::new(),
                ..Candidate::default()
            },
            Candidate {
                name: "okf".to_owned(),
                summary: String::new(),
                aliases: vec!["reference".to_owned()],
                kind: crate::menu::Kind::Skill,
            },
            Candidate {
                name: "review".to_owned(),
                summary: String::new(),
                aliases: Vec::new(),
                kind: crate::menu::Kind::Skill,
            },
        ];
        app
    }

    /// The list is the line's, not a copy of the line taken when a key last
    /// changed it.
    ///
    /// Nothing that writes the field goes through a key handler — a paste is
    /// written straight into it, a picker clears it before it is put up, an answer
    /// is taken back out of it — and each of those left the list standing over a
    /// line that was no longer there, or missing from a line that was.
    #[test]
    fn the_list_is_the_one_the_line_in_the_field_opens() {
        let mut app = commands();
        // A paste is written into the field without a key, and opens the list.
        app.input.clear();
        app.input.insert("/he");
        assert_eq!(named(&app).as_deref(), Some(&["help".to_owned()][..]));

        // A picker takes the field for itself and gives it back empty, and the
        // list is not left offering the rows of the line it was opened on.
        app.picker = Some(crate::picker::Picker::new("t", Vec::new(), 3));
        app.input.clear();
        assert_eq!(named(&app), None);
        app.picker = None;
        chars(&mut app, "/q");
        assert_eq!(named(&app).as_deref(), Some(&["quit".to_owned()][..]));
    }

    /// A slash that was pasted is the model's text, and a slash that was typed
    /// is the surface's: a path pasted into the field used to be refused as a
    /// command that does not exist.
    #[test]
    fn a_pasted_slash_is_text_for_the_model_and_a_typed_one_is_a_command() {
        let mut app = commands();
        app.paste("/Users/me/project/src/main.rs");
        assert_eq!(named(&app), None, "a pasted slash opens no list");
        assert_eq!(
            pressed(&mut app, KeyCode::Enter),
            Action::Send("/Users/me/project/src/main.rs".to_owned())
        );

        chars(&mut app, "/he");
        assert!(named(&app).is_some(), "a typed one still does");
        assert_eq!(
            pressed(&mut app, KeyCode::Enter),
            Action::None,
            "and Enter finishes the name first"
        );
        assert_eq!(
            pressed(&mut app, KeyCode::Enter),
            Action::Slash("/help ".to_owned())
        );

        // Pasting after typing a slash does not make the pasted words a command's
        // arguments by sneaking past the check, and the line is still typed.
        chars(&mut app, "/model ");
        app.paste("some/model");
        assert_eq!(
            pressed(&mut app, KeyCode::Enter),
            Action::Slash("/model some/model".to_owned())
        );
    }

    /// A paste lands in the field, and a large one is sent whole although the
    /// field shows a placeholder for it.
    #[test]
    fn a_large_paste_is_sent_whole_behind_its_placeholder() {
        let mut app = app();
        chars(&mut app, "review ");
        let pasted = (1..=30)
            .map(|n| format!("row {n}"))
            .collect::<Vec<_>>()
            .join("\n");
        app.paste(&pasted);
        assert_eq!(app.input.text(), "review [Pasted 30 lines]");
        assert_eq!(
            pressed(&mut app, KeyCode::Enter),
            Action::Send(format!("review {pasted}"))
        );
        assert!(app.input.is_empty());
    }

    /// Walking the history away from a draft and back must give the draft back
    /// whole, not the label that stood for part of it.
    #[test]
    fn a_draft_with_a_placeholder_survives_a_walk_through_the_history() {
        let mut app = app();
        app.history.push("earlier").ok();
        let pasted = (1..=12)
            .map(|n| format!("row {n}"))
            .collect::<Vec<_>>()
            .join("\n");
        app.paste(&pasted);
        // The history walks from the first line of the field.
        app.input.line_start();
        key(&mut app, KeyCode::Up);
        assert_eq!(app.input.text(), "earlier");
        key(&mut app, KeyCode::Down);
        assert_eq!(
            app.input.text(),
            pasted,
            "the text, not `[Pasted 12 lines]`"
        );
    }

    /// While the approval box stands in the field's place a paste has nowhere to
    /// go, and is dropped rather than landing in a field nobody can see.
    #[test]
    fn a_paste_while_the_approval_box_is_up_is_dropped() {
        let mut app = app();
        app.apply(asked(narrow()));
        app.paste("rm -rf /");
        assert!(app.input.is_empty());
        read(&mut app);
        pressed(&mut app, KeyCode::Down);
        pressed(&mut app, KeyCode::Down);
        pressed(&mut app, KeyCode::Enter);
        assert!(app.approval.is_none());
        app.paste("after");
        assert_eq!(app.input.text(), "after", "and the field takes it again");
    }

    fn mentions() -> App {
        let mut app = app();
        app.files = crate::files::Index::new(
            [
                ("README.md", false),
                ("src", true),
                ("src/main.rs", false),
                ("src/menu.rs", false),
            ]
            .map(|(path, dir)| (path.to_owned(), dir)),
        );
        app
    }

    /// An `@` anywhere in the line opens the files, a directory is walked into
    /// with the same key that finishes a file, and a finished file closes the list.
    #[test]
    fn a_mention_opens_the_files_and_tab_walks_into_a_directory() {
        let mut app = mentions();
        chars(&mut app, "read @sr");
        assert_eq!(
            app.list().map(|menu| menu.source),
            Some(crate::menu::Source::Files)
        );
        assert_eq!(
            named(&app).as_deref(),
            Some(
                &[
                    "src/".to_owned(),
                    "src/main.rs".to_owned(),
                    "src/menu.rs".to_owned()
                ][..]
            ),
            "the directory first: it is the shallowest path that begins with what was typed"
        );
        key(&mut app, KeyCode::Tab);
        assert_eq!(app.input.text(), "read @src/");
        assert_eq!(
            named(&app).as_deref(),
            Some(&["src/main.rs".to_owned(), "src/menu.rs".to_owned()][..]),
            "inside the directory it is the list that goes on"
        );
        key(&mut app, KeyCode::Down);
        key(&mut app, KeyCode::Enter);
        assert_eq!(app.input.text(), "read @src/menu.rs ");
        assert!(
            app.list().is_none(),
            "a finished file has nothing left to offer"
        );
        assert_eq!(
            pressed(&mut app, KeyCode::Enter),
            Action::Send("read @src/menu.rs ".to_owned()),
            "and Enter sends the line"
        );
    }

    /// The cursor decides which mention the list is for, with no edit to say so, and
    /// Escape closes the list for the one it was on.
    #[test]
    fn the_list_follows_the_cursor_between_mentions() {
        let mut app = mentions();
        chars(&mut app, "see @sr and @RE");
        assert_eq!(named(&app).as_deref(), Some(&["README.md".to_owned()][..]));
        key(&mut app, KeyCode::Esc);
        assert_eq!(named(&app), None, "closed on the mention it was on");
        for _ in 0..8 {
            key(&mut app, KeyCode::Left);
        }
        assert_eq!(
            named(&app).map(|rows| rows.len()),
            Some(3),
            "the other mention is not the one that was closed"
        );
        key(&mut app, KeyCode::Right);
        key(&mut app, KeyCode::Right);
        assert_eq!(
            named(&app),
            None,
            "between the two there is nothing to name"
        );
        key(&mut app, KeyCode::Home);
        assert_eq!(named(&app), None, "nor before the first");
        chars(&mut app, "x");
        assert_eq!(named(&app), None, "the first word is not a mention");
        app.input.clear();
        chars(&mut app, "@");
        assert_eq!(
            named(&app).as_deref(),
            Some(
                &[
                    "README.md".to_owned(),
                    "src/".to_owned(),
                    "src/main.rs".to_owned(),
                    "src/menu.rs".to_owned()
                ][..]
            ),
            "a bare `@` offers the top of the workspace first"
        );
    }

    /// Only a typed `@` is a mention, and a line that is a command or a shell line
    /// is not read for them.
    #[test]
    fn a_pasted_at_and_a_command_line_offer_no_files() {
        let mut app = mentions();
        app.paste("@sr");
        assert_eq!(named(&app), None, "a pasted mention is text");
        app.input.clear();
        chars(&mut app, "/model @sr");
        assert_eq!(named(&app), None, "a command's arguments are its own");
        app.input.clear();
        chars(&mut app, "!ls @sr");
        assert_eq!(named(&app), None, "a shell line is not read for mentions");
        app.input.clear();
        chars(&mut app, "@zzz");
        assert_eq!(
            named(&app).as_deref(),
            Some(&[][..0]),
            "a path nothing matches says so, and Enter still sends it"
        );
        assert_eq!(
            pressed(&mut app, KeyCode::Enter),
            Action::Send("@zzz".to_owned())
        );
    }

    /// The workspace is read when a mention opens and not before, on its own thread,
    /// and the list says it is reading until the answer lands.
    #[test]
    fn a_mention_reads_the_workspace_and_the_list_waits_for_it() {
        let root = tempfile::tempdir().expect("a workspace");
        std::fs::write(root.path().join("notes.txt"), "").expect("a file");
        let mut app = app();
        app.opened(&root.path().display().to_string());

        chars(&mut app, "no mention yet ");
        assert!(app.scan.is_none(), "words that name nothing read nothing");
        chars(&mut app, "@no");
        assert!(app.scan.is_some(), "a mention starts the read");
        let menu = app.list().expect("the mention's list is open");
        assert!(
            menu.rows.is_empty() && menu.scanning,
            "and says it is waiting"
        );

        let deadline = Instant::now() + Duration::from_secs(10);
        while !app.collect_files() {
            assert!(Instant::now() < deadline, "the scan never finished");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(named(&app).as_deref(), Some(&["notes.txt".to_owned()][..]));
        assert!(app.scan.is_none());

        // What was read a moment ago is offered again without reading it again, and
        // the next mention after it has gone stale reads again.
        chars(&mut app, " @n");
        assert!(app.scan.is_none(), "fresh enough");
        app.scanned = Some(Instant::now() - FILES_FRESH);
        chars(&mut app, "o");
        assert!(app.scan.is_some(), "stale, so it reads again");
    }

    /// A line that names no file reads none: a command, a shell line, a paste, and
    /// a session that has not said where it runs.
    #[test]
    fn only_a_typed_mention_in_a_workspace_reads_it() {
        let root = tempfile::tempdir().expect("a workspace");
        let mut app = app();
        chars(&mut app, "@no");
        assert!(app.scan.is_none(), "no workspace, nothing to read");

        app.opened(&root.path().display().to_string());
        app.input.clear();
        chars(&mut app, "/model @no");
        assert!(app.scan.is_none(), "a command's arguments");
        app.input.clear();
        chars(&mut app, "!ls @no");
        assert!(app.scan.is_none(), "a shell line");
        app.input.clear();
        app.paste("@no");
        key(&mut app, KeyCode::Right);
        assert!(app.scan.is_none(), "a pasted mention");
    }

    fn workspace_with(files: &[(&str, &str)]) -> (tempfile::TempDir, App) {
        let root = tempfile::tempdir().expect("a workspace");
        for (name, text) in files {
            std::fs::write(root.path().join(name), text).expect("a file");
        }
        let mut app = app();
        app.opened(&root.path().display().to_string());
        (root, app)
    }

    /// A line that names a file is handed over as typed, and the file follows it to
    /// the session exactly once: the history, the docks and the transcript are the
    /// typed words, and only the session is sent the file.
    #[test]
    fn a_named_file_follows_the_line_to_the_session_and_not_to_the_history() {
        let (_root, mut app) = workspace_with(&[("notes.txt", "one\ntwo")]);
        chars(&mut app, "explain @notes.txt");
        let Action::Send(line) = pressed(&mut app, KeyCode::Enter) else {
            panic!("a line is sent");
        };
        assert_eq!(
            line, "explain @notes.txt",
            "what is handed over is what was typed"
        );
        assert_eq!(
            app.wire(&line),
            "explain @notes.txt\n\n<file path=\"notes.txt\">\none\ntwo\n</file>"
        );
        assert_eq!(app.wire(&line), line, "the files went once");
        app.sent(line);
        assert_eq!(app.history.entries(), ["explain @notes.txt"]);
        assert_eq!(app.queued, ["explain @notes.txt"]);
    }

    /// What the session committed is what the transcript is built from: the typed
    /// line as the turn and one row per file, and a mention that could not be read
    /// is said under the line it was in.
    #[test]
    fn the_transcript_shows_the_typed_line_with_a_row_for_each_file() {
        let (_root, mut app) = workspace_with(&[("notes.txt", "one\ntwo")]);
        chars(&mut app, "see @notes.txt and @missing.txt");
        let Action::Send(line) = pressed(&mut app, KeyCode::Enter) else {
            panic!("a line is sent");
        };
        let wire = app.wire(&line);
        app.apply(user_said(&wire));
        let Some(Block::User { text, files, .. }) = app.blocks.first() else {
            panic!("the line is a turn: {}", app.blocks.len());
        };
        assert_eq!(text, "see @notes.txt and @missing.txt");
        assert_eq!(
            files,
            &[crate::mention::Mentioned {
                path: "notes.txt".to_owned(),
                lines: 2
            }]
        );
        assert!(
            matches!(
                app.blocks.get(1),
                Some(Block::Note { kind: NoteKind::Warning, text })
                    if text.contains("`@missing.txt` was sent as typed")
            ),
            "the warning is under the line it is about"
        );
        assert_eq!(app.blocks.len(), 2);
    }

    /// The session redacts a line before it commits it, so the message that comes
    /// back is not the words that were typed. What was said about the typed line is
    /// still said under the message it became.
    #[test]
    fn a_warning_follows_a_line_the_session_redacted() {
        let (_root, mut app) = workspace_with(&[]);
        chars(&mut app, "use hunter2 and then @missing.txt");
        let Action::Send(line) = pressed(&mut app, KeyCode::Enter) else {
            panic!("a line is sent");
        };
        let wire = app.wire(&line);
        app.sent(wire);
        app.apply(user_said(
            "use [redacted] and then @missing.txt\n[redacted 1 secret(s)]",
        ));
        assert_eq!(
            user_blocks(&app),
            ["use [redacted] and then @missing.txt\n[redacted 1 secret(s)]"]
        );
        assert!(
            matches!(
                app.blocks.last(),
                Some(Block::Note { kind: NoteKind::Warning, text })
                    if text.contains("`@missing.txt` was sent as typed")
            ),
            "the warning is under the line it is about: {:?}",
            app.blocks.len()
        );
        assert!(app.mention_notes.is_empty(), "and said once");
    }

    /// What decides that a message is a line is that the rest of it is the same
    /// words, wherever the host put its markers.
    #[test]
    fn a_line_is_known_by_its_words_around_what_was_redacted() {
        assert!(accepted("a b", "a b"));
        assert!(accepted("key=hunter2 ok", "key=[redacted] ok"));
        assert!(accepted(
            "key=hunter2 ok",
            "key=[redacted] ok\n[redacted 1 secret(s)]"
        ));
        assert!(accepted(
            "é=sécret and x=y2z",
            "é=[redacted] and x=[redacted]"
        ));
        assert!(!accepted("key=hunter2 ok", "key=[redacted] no"));
        assert!(
            !accepted("key= ok", "key=[redacted] ok"),
            "a secret is not nothing"
        );
        assert!(!accepted("other", "key=[redacted]"));
        assert!(!accepted("a", "a b"));
    }

    /// A line the session never took is back in the field, and what was said about
    /// it goes with it rather than being said again with the next Enter.
    #[test]
    fn the_warnings_of_a_line_put_back_are_not_kept() {
        let (_root, mut app) = workspace_with(&[]);
        chars(&mut app, "see @missing.txt");
        let Action::Send(line) = pressed(&mut app, KeyCode::Enter) else {
            panic!("a line is sent");
        };
        assert_eq!(app.mention_notes.len(), 1);
        app.unsent(line, "the worktree could not be made");
        assert!(app.mention_notes.is_empty());
        assert_eq!(app.input.text(), "see @missing.txt");
    }

    /// What was said about a line's mentions goes under that line, whenever its turn
    /// starts: a line that queued behind a turn shows after the one sent next to it.
    #[test]
    fn the_warnings_of_a_queued_line_wait_for_its_own_turn() {
        let (_root, mut app) = workspace_with(&[("notes.txt", "x")]);
        app.submit_while_running = SubmitWhileRunning::Queue;
        for line in ["see @first.txt", "see @second.txt"] {
            chars(&mut app, line);
            let Action::Send(sent) = pressed(&mut app, KeyCode::Enter) else {
                panic!("a line is sent");
            };
            let wire = app.wire(&sent);
            app.sent(sent);
            assert_eq!(wire, line, "nothing was read");
        }
        app.apply(user_said("see @second.txt"));
        let notes = |app: &App| -> Vec<String> {
            app.blocks
                .iter()
                .filter_map(|block| match block {
                    Block::Note { text, .. } => Some(text.clone()),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(notes(&app).len(), 1);
        assert!(notes(&app)[0].contains("@second.txt"), "{:?}", notes(&app));
        app.apply(user_said("see @first.txt"));
        assert_eq!(
            notes(&app).len(),
            2,
            "each line has the note that is its own"
        );
        assert!(notes(&app)[1].contains("@first.txt"), "{:?}", notes(&app));
        assert!(app.mention_notes.is_empty());
    }

    /// The status row says `Enter` runs a line only when the `!` was typed.
    #[test]
    fn the_view_says_a_line_runs_only_when_its_bang_was_typed() {
        let mut app = app();
        chars(&mut app, "!ls");
        assert!(crate::view::View::from(&app).shell);
        app.input.clear();
        app.paste("!ls");
        assert!(!crate::view::View::from(&app).shell);
        app.input.clear();
        chars(&mut app, "ls");
        assert!(!crate::view::View::from(&app).shell);
    }

    /// A line steered into a running turn waits in its dock as typed, and leaves it
    /// when the session commits it with its files after it.
    #[test]
    fn a_steered_line_with_a_file_leaves_the_dock_when_it_is_committed() {
        let (_root, mut app) = workspace_with(&[("notes.txt", "x")]);
        started_turn(&mut app, "t1");
        chars(&mut app, "use @notes.txt");
        let Action::Steer(line) = pressed(&mut app, KeyCode::Enter) else {
            panic!("a line is steered while a turn runs");
        };
        let wire = app.wire(&line);
        app.steered(line, turn_id("t1"));
        assert_eq!(waiting(&app), ["use @notes.txt"]);
        app.apply(user_message(&wire, true));
        assert!(waiting(&app).is_empty());
        assert_eq!(user_blocks(&app), ["use @notes.txt"]);
    }

    /// A pasted `@` is read by nothing, and a line without a workspace is sent as
    /// typed and says nothing.
    #[test]
    fn a_pasted_mention_and_an_unknown_workspace_attach_nothing() {
        let (_root, mut app) = workspace_with(&[("notes.txt", "x")]);
        app.paste("@notes.txt");
        let Action::Send(line) = pressed(&mut app, KeyCode::Enter) else {
            panic!("a line is sent");
        };
        assert_eq!(app.wire(&line), "@notes.txt");
        assert!(app.mention_notes.is_empty());

        let mut app = super::tests::app();
        chars(&mut app, "@notes.txt");
        let Action::Send(line) = pressed(&mut app, KeyCode::Enter) else {
            panic!("a line is sent");
        };
        assert_eq!(app.wire(&line), "@notes.txt");
        assert!(app.mention_notes.is_empty());
    }

    fn shell_started(id: &str, command: &str) -> StreamItem {
        event(EventPayload::ShellStarted {
            shell_id: call(id),
            command: command.to_owned(),
            timeout_s: 120,
        })
    }

    fn shell_finished(id: &str, command: &str, exit_code: i32, output: &str) -> StreamItem {
        event(EventPayload::ShellFinished {
            shell_id: call(id),
            msg_id: MsgId::from("m9".to_owned()),
            command: command.to_owned(),
            exit_code: Some(exit_code),
            signal: None,
            timed_out: false,
            interrupted: false,
            duration_ms: 4,
            output_inline: output.to_owned(),
            output_path: None,
            output_bytes: output.len() as u64,
            output_lines: output.lines().count() as u64,
            binary: false,
        })
    }

    /// Only a typed `!` at the start of the line runs it as a command: a space in
    /// front, or a paste, makes it the model's, and a `!` with nothing after it
    /// says what is missing.
    #[test]
    fn a_typed_bang_runs_the_line_as_a_command_and_nothing_else_does() {
        let mut app = app();
        chars(&mut app, "!ls -la");
        assert_eq!(
            pressed(&mut app, KeyCode::Enter),
            Action::Shell("ls -la".to_owned())
        );
        assert_eq!(app.history.entries(), ["!ls -la"], "recalled like any line");

        chars(&mut app, " !ls");
        assert_eq!(
            pressed(&mut app, KeyCode::Enter),
            Action::Send(" !ls".to_owned()),
            "a space in front sends it to the model"
        );
        app.paste("!ls");
        assert_eq!(
            pressed(&mut app, KeyCode::Enter),
            Action::Send("!ls".to_owned()),
            "a pasted one is somebody else's text"
        );

        chars(&mut app, "!  ");
        assert_eq!(pressed(&mut app, KeyCode::Enter), Action::None);
        assert!(
            matches!(
                app.blocks.last(),
                Some(Block::Failure { problem, hint: Some(_) }) if problem.contains("no command")
            ),
            "a bare bang says what it wants"
        );
    }

    /// A command with text behind a placeholder is shown in full before it runs: the
    /// first Enter brings the line back expanded and the second runs what was read.
    #[test]
    fn a_command_with_a_hidden_paste_is_shown_before_it_runs() {
        let mut app = app();
        chars(&mut app, "!");
        let pasted = (1..=12)
            .map(|n| format!("echo {n}"))
            .collect::<Vec<_>>()
            .join("\n");
        app.paste(&pasted);
        assert_eq!(app.input.text(), "![Pasted 12 lines]");
        assert_eq!(pressed(&mut app, KeyCode::Enter), Action::None);
        assert_eq!(app.input.text(), format!("!{pasted}"), "the whole of it");
        assert!(
            matches!(
                app.blocks.last(),
                Some(Block::Note { kind: NoteKind::Warning, text }) if text.contains("shown in full")
            ),
            "the note says why"
        );
        assert_eq!(
            pressed(&mut app, KeyCode::Enter),
            Action::Shell(pasted),
            "and the second Enter runs what was shown"
        );

        // A paste small enough to be read in the field is already in full.
        chars(&mut app, "!");
        app.paste("ls -la");
        assert_eq!(
            pressed(&mut app, KeyCode::Enter),
            Action::Shell("ls -la".to_owned())
        );
    }

    /// Walking away from a draft and back again brings the draft back as it was,
    /// pasted parts included: text that was not typed is still not a command, and
    /// still not a mention.
    #[test]
    fn a_walk_away_from_a_draft_and_back_keeps_what_was_pasted_marked() {
        let mut app = app();
        chars(&mut app, "earlier");
        assert!(matches!(pressed(&mut app, KeyCode::Enter), Action::Send(_)));
        app.history.push("earlier").ok();

        // A command that was pasted whole is somebody else's text however it is
        // walked away from and back to.
        app.paste("!rm -rf build");
        pressed(&mut app, KeyCode::Up);
        assert_eq!(app.input.text(), "earlier");
        pressed(&mut app, KeyCode::Down);
        assert_eq!(app.input.text(), "!rm -rf build");
        assert_eq!(
            pressed(&mut app, KeyCode::Enter),
            Action::Send("!rm -rf build".to_owned()),
            "a pasted command is the model's words, not a command that ran"
        );

        // One that was typed, with a large block pasted into it, comes back with the
        // block written out, which is what the first Enter would have shown.
        chars(&mut app, "!");
        let pasted = (1..=12)
            .map(|n| format!("echo {n}"))
            .collect::<Vec<_>>()
            .join("\n");
        app.paste(&pasted);
        pressed(&mut app, KeyCode::Up);
        pressed(&mut app, KeyCode::Down);
        assert_eq!(app.input.text(), format!("!{pasted}"), "the draft, in full");
        assert_eq!(pressed(&mut app, KeyCode::Enter), Action::Shell(pasted));

        // A prompt recalled from the history is plain text of the same kind it was.
        chars(&mut app, "x");
        pressed(&mut app, KeyCode::Up);
        pressed(&mut app, KeyCode::Down);
        assert_eq!(app.input.text(), "x");
    }

    /// The session runs one thing at a time, so a line that cannot run yet is kept
    /// where it was typed and the surface says why.
    #[test]
    fn a_command_waits_for_the_turn_to_end() {
        let mut app = app();
        started_turn(&mut app, "t1");
        chars(&mut app, "!make test");
        assert_eq!(pressed(&mut app, KeyCode::Enter), Action::None);
        assert_eq!(app.input.text(), "!make test", "still there to send again");
        assert!(
            matches!(
                app.blocks.last(),
                Some(Block::Note { kind: NoteKind::Warning, text }) if text.contains("A turn is running")
            ),
            "the note says why"
        );
        finished_turn(&mut app, "t1", TurnReason::Completed);
        assert_eq!(
            pressed(&mut app, KeyCode::Enter),
            Action::Shell("make test".to_owned())
        );
    }

    /// A command the person ran is the same block a model's is, told apart: it
    /// shows its output, is headed by itself, stays out of the summaries of the
    /// model's work, and hands the surface back when it ends.
    #[test]
    fn a_command_the_person_ran_is_a_block_that_shows_what_it_printed() {
        let mut app = app();
        app.transcript = TranscriptVerbosity::Condensed;
        app.apply(shell_started("shell_1", "echo hi"));
        assert_eq!(
            app.status,
            Status::Executing,
            "Ctrl+C has something to stop"
        );
        app.apply(event(EventPayload::ShellOutput {
            shell_id: call("shell_1"),
            data: "hi\n".to_owned(),
        }));
        let [Block::Tool(tool)] = &app.blocks[..] else {
            panic!("one command block: {}", app.blocks.len());
        };
        assert!(tool.person && tool.expanded);
        assert_eq!(
            (tool.description.as_str(), tool.command.as_str()),
            ("echo hi", "echo hi")
        );
        assert_eq!(tool.output, "hi\n");

        app.apply(shell_finished("shell_1", "echo hi", 0, "hi\n"));
        let Some(Block::Tool(tool)) = app.blocks.first() else {
            panic!("the block stays");
        };
        assert!(tool.state == ToolState::Ok);
        assert_eq!(tool.output, "hi\n");
        assert_eq!(app.status, Status::Idle, "there is no turn to wait for");
        assert!(
            !groupable(&app.blocks[0]),
            "it is not part of the model's working"
        );
    }

    /// What the command printed was redacted on its way to the surface, and the
    /// capture on disk is what it printed: the block it finishes in draws the first
    /// and never reads the second, so a secret held out of the live output does not
    /// come back when the command ends.
    #[test]
    fn a_finished_command_of_the_person_does_not_read_its_raw_capture_back() {
        let dir = tempfile::tempdir().expect("a directory");
        let capture = dir.path().join("out.log");
        std::fs::write(&capture, "token=hunter2\n".repeat(400)).expect("a capture");
        let mut app = app();
        app.apply(shell_started("shell_1", "env"));
        app.apply(event(EventPayload::ShellFinished {
            shell_id: call("shell_1"),
            msg_id: MsgId::from("m9".to_owned()),
            command: "env".to_owned(),
            exit_code: Some(0),
            signal: None,
            timed_out: false,
            interrupted: false,
            duration_ms: 4,
            output_inline: "[output omitted: 5600 bytes, kept in the capture]\ntoken=[redacted]\n"
                .to_owned(),
            output_path: Some(capture.display().to_string()),
            output_bytes: 5600,
            output_lines: 400,
            binary: false,
        }));
        let Some(Block::Tool(tool)) = app.blocks.first() else {
            panic!("the block stays");
        };
        assert!(tool.output_path.is_none(), "there is nothing to read back");
        assert!(!tool.output.contains("hunter2"), "{}", tool.output);
        assert!(tool.output.contains("token=[redacted]"), "{}", tool.output);
        assert!(
            !tool.output_head.contains("hunter2"),
            "{}",
            tool.output_head
        );
    }

    /// A line typed while the command ran waits for the turn it becomes, so the
    /// surface does not say it is idle with a turn owed.
    #[test]
    fn a_line_typed_over_a_running_command_keeps_the_surface_busy_when_it_ends() {
        let mut app = app();
        app.apply(shell_started("shell_1", "sleep 1"));
        app.queued.push("then fix it".to_owned());
        app.apply(shell_finished("shell_1", "sleep 1", 0, ""));
        assert_eq!(app.status, Status::Thinking);

        let mut failed = super::tests::app();
        failed.apply(shell_started("shell_2", "false"));
        failed.apply(shell_finished("shell_2", "false", 1, ""));
        let Some(Block::Tool(tool)) = failed.blocks.first() else {
            panic!("a block");
        };
        assert!(
            tool.state == ToolState::Failed,
            "a nonzero exit is a failure"
        );
        assert_eq!(failed.status, Status::Idle);
    }

    /// `Ctrl+E` is the editor, between turns: the line is the editor's to change and
    /// is not touched here, and `End` is the key that reaches the end of a line.
    #[test]
    fn ctrl_e_asks_for_the_editor_and_only_between_turns() {
        let mut app = app();
        chars(&mut app, "a draft");
        key(&mut app, KeyCode::Home);
        assert_eq!(ctrl(&mut app, 'e'), Action::Edit);
        assert_eq!(app.input.text(), "a draft", "asking changes nothing");
        assert_eq!(app.input.cursor(), 0, "and does not move the cursor");

        started_turn(&mut app, "t1");
        assert_eq!(ctrl(&mut app, 'e'), Action::None);
        assert!(
            matches!(
                app.blocks.last(),
                Some(Block::Note { kind: NoteKind::Warning, text }) if text.contains("between turns")
            ),
            "a turn is running, and the note says what to do"
        );
        assert_eq!(app.input.text(), "a draft");
    }

    /// What the editor left is the draft, from where it was, and the history walk
    /// that was under way is over.
    #[test]
    fn the_editor_leaves_a_draft_to_send() {
        let mut app = app();
        app.history.push("earlier").ok();
        key(&mut app, KeyCode::Up);
        assert_eq!(app.input.text(), "earlier");
        app.edited("rewritten\nover two lines".to_owned());
        assert_eq!(app.input.text(), "rewritten\nover two lines");
        assert_eq!(app.input.cursor(), app.input.text().len());
        assert_eq!(
            pressed(&mut app, KeyCode::Enter),
            Action::Send("rewritten\nover two lines".to_owned())
        );
        // A failure the editor had does not mark the turn above it as failed.
        app.apply(user_said("an earlier turn"));
        app.report("neither `$VISUAL` nor `$EDITOR` names an editor", None);
        assert!(
            app.blocks
                .iter()
                .any(|block| matches!(block, Block::User { ran: true, .. })),
            "the turn above kept its mark"
        );
    }

    /// Taking a row beside a placeholder replaces the word and not the paste: the
    /// placeholder's label has spaces in it, and a word read from the text ends in
    /// the middle of it.
    #[test]
    fn completing_a_mention_never_cuts_a_paste() {
        let mut app = mentions();
        chars(&mut app, "@sr");
        let pasted = (1..=12)
            .map(|n| format!("row {n}"))
            .collect::<Vec<_>>()
            .join("\n");
        app.paste(&pasted);
        key(&mut app, KeyCode::Left);
        assert!(app.list().is_some(), "the mention is still being typed");
        key(&mut app, KeyCode::Tab);
        assert_eq!(app.input.text(), "@src/[Pasted 12 lines]");
        assert_eq!(app.input.draft().text, format!("@src/{pasted}"));
    }

    /// A line that names nothing keeps its hint, and does not take the keys a
    /// list of rows takes.
    ///
    /// `Up` is the history's while there is nothing to move through, and `Enter`
    /// is the field's: a box sitting with "no command matches" in it used to hold
    /// both, which reads as the list having stopped working.
    #[test]
    fn a_line_that_names_nothing_offers_no_rows_to_move_through() {
        let mut app = commands();
        app.history.push("/help").ok();
        chars(&mut app, "/zzz");
        assert_eq!(
            named(&app).as_deref(),
            Some(&[][..0]),
            "the hint row is drawn, and it is not a row to choose"
        );
        key(&mut app, KeyCode::Up);
        assert_eq!(app.input.text(), "/help", "the history takes the key");
    }

    /// A line that already names a command has nothing left to choose.
    ///
    /// The list is for finishing a name, so a whole one closes it: `Up` is the
    /// history's again, and `Enter` runs what the line says. Two names sharing a
    /// prefix are the case that made "settle on the picked row" wrong — the first
    /// row to match a prefix is not necessarily the one the line spells.
    #[test]
    fn a_whole_command_closes_the_list() {
        let mut app = commands();
        app.history.push("/new").ok();
        chars(&mut app, "/model");
        assert_eq!(app.list(), None, "a whole name still offers rows");
        key(&mut app, KeyCode::Up);
        assert_eq!(app.input.text(), "/new", "the history takes the key");
        app.input.clear();
        chars(&mut app, "/model");
        assert_eq!(
            app.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            Action::Slash("/model".to_owned()),
            "`Enter` finished the name instead of running it"
        );
    }

    /// Where the pick was belongs to the line it was moved on.
    ///
    /// A pick left standing would open the next line on the fourth row, or on a
    /// row that line does not have.
    #[test]
    fn a_narrower_line_opens_the_list_at_its_top_again() {
        let mut app = commands();
        chars(&mut app, "/");
        key(&mut app, KeyCode::Down);
        key(&mut app, KeyCode::Down);
        assert_eq!(app.list().map(|menu| menu.picked), Some(2));
        key(&mut app, KeyCode::Char('n'));
        assert_eq!(
            (named(&app), app.list().map(|menu| menu.picked)),
            (Some(vec!["new".to_owned()]), Some(0)),
            "the pick is the top of the list the new line opens"
        );
    }

    /// A closed list is closed for the spelling it was closed on.
    ///
    /// The reader who escapes to read the transcript has not answered the line for
    /// good: one more key and the list is back, even when the spelling returns to
    /// what it was.
    #[test]
    fn a_closed_list_opens_again_on_the_next_edit() {
        let mut app = commands();
        chars(&mut app, "/h");
        key(&mut app, KeyCode::Esc);
        assert_eq!(named(&app), None, "escape closes the list");
        key(&mut app, KeyCode::Backspace);
        assert_eq!(
            named(&app),
            Some(vec![
                "help".to_owned(),
                "model".to_owned(),
                "new".to_owned(),
                "quit".to_owned()
            ])
        );
        assert_eq!(app.input.text(), "/");
        key(&mut app, KeyCode::Esc);
        key(&mut app, KeyCode::Char('h'));
        assert_eq!(
            named(&app).as_deref(),
            Some(&["help".to_owned()][..]),
            "the same spelling typed again is a new line"
        );
    }

    fn ctrl(app: &mut App, ch: char) -> Action {
        app.key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL))
    }

    /// The control keys edit the line and are the meanings a shell already gave
    /// them, so a person's hands work here without being taught anything new.
    #[test]
    fn the_control_keys_edit_the_line_under_the_cursor() {
        let mut app = app();
        chars(&mut app, "one two");
        assert_eq!(app.input.cursor(), 7);

        ctrl(&mut app, 'a');
        assert_eq!(app.input.cursor(), 0, "ctrl-a is the start of the line");
        key(&mut app, KeyCode::End);
        assert_eq!(app.input.cursor(), 7, "end is the end of it");

        ctrl(&mut app, 'w');
        assert_eq!(
            app.input.text(),
            "one ",
            "ctrl-w takes the word behind the cursor"
        );
        assert_eq!(app.input.cursor(), 4);
    }

    /// Delete takes the character after the cursor, the arrows move it, and home
    /// and end reach the ends of the line rather than of the whole prompt.
    #[test]
    fn delete_and_the_arrows_move_the_cursor_over_the_line() {
        let mut app = app();
        chars(&mut app, "one\ntwo");

        key(&mut app, KeyCode::Home);
        assert_eq!(
            app.input.cursor(),
            4,
            "home is the start of the line under the cursor"
        );
        key(&mut app, KeyCode::End);
        assert_eq!(app.input.cursor(), 7);
        key(&mut app, KeyCode::Right);
        assert_eq!(app.input.cursor(), 7, "the right arrow stops at the end");
        key(&mut app, KeyCode::Delete);
        assert_eq!(app.input.text(), "one\ntwo", "there is nothing after it");

        key(&mut app, KeyCode::Left);
        assert_eq!(app.input.cursor(), 6);
        key(&mut app, KeyCode::Delete);
        assert_eq!(
            app.input.text(),
            "one\ntw",
            "delete takes the character after the cursor"
        );
    }

    /// `Up` and `Down` are the history's at the edges of the prompt and the
    /// line's inside it, so a prompt written across lines can still be walked.
    #[test]
    fn the_arrows_walk_the_prompts_that_were_sent() {
        let mut app = app();
        app.history.push("cargo test").ok();
        app.history.push("cargo fmt").ok();

        key(&mut app, KeyCode::Up);
        assert_eq!(app.input.text(), "cargo fmt", "the newest first");
        key(&mut app, KeyCode::Up);
        assert_eq!(app.input.text(), "cargo test");
        key(&mut app, KeyCode::Down);
        assert_eq!(app.input.text(), "cargo fmt");
        key(&mut app, KeyCode::Down);
        assert_eq!(
            app.input.text(),
            "",
            "past the newest is what was being typed"
        );

        app.input.replace("one\ntwo");
        key(&mut app, KeyCode::Up);
        assert_eq!(
            app.input.cursor(),
            3,
            "a prompt with lines in it moves between them"
        );
        key(&mut app, KeyCode::Down);
        assert_eq!(app.input.cursor(), 7, "and back down to the last one");
    }

    /// The transcript is paged rather than scrolled a row at a time, and its
    /// ends are keys of their own: a reader who paged up keeps their place until
    /// they ask to follow the newest row again.
    #[test]
    fn the_page_keys_move_the_transcript_and_ctrl_home_gives_it_back() {
        let mut app = app();
        key(&mut app, KeyCode::PageUp);
        assert!(!app.follow, "paging up stops following the newest row");
        assert_eq!(app.scroll, 0, "there is nothing above the first row");

        app.settle(crate::view::Settled {
            top: 25,
            bottom: 0,
            window: 0,
            follow: false,
            height: 10,
            command: None,
            frozen: None,
            unseen: 0,
            high: 0,
            force_stop_shown: false,
        });
        key(&mut app, KeyCode::PageUp);
        assert_eq!(app.scroll, 15, "a page is the rows the draw showed");
        key(&mut app, KeyCode::PageDown);
        assert_eq!(app.scroll, 25);
        key(&mut app, KeyCode::PageDown);
        assert_eq!(app.scroll, 35);
        assert!(!app.follow, "paging down is still not following");

        app.sent("cargo test".to_owned());
        assert!(
            !app.follow,
            "a sent prompt leaves a reader where they were reading"
        );

        app.scroll = 12;
        app.follow = false;
        app.key(KeyEvent::new(KeyCode::Home, KeyModifiers::CONTROL));
        assert_eq!(app.scroll, 0, "ctrl-home is the start of the transcript");
        assert!(!app.follow, "the top is not a row to follow");
        app.key(KeyEvent::new(KeyCode::End, KeyModifiers::CONTROL));
        assert!(app.follow, "ctrl-end follows it again");
        assert_eq!(
            app.scroll, 0,
            "following starts from the live end rather than the old anchor"
        );
        key(&mut app, KeyCode::PageDown);
        assert_eq!(
            app.scroll, 0,
            "paging down while following does not scroll past the newest row"
        );
    }

    /// A fold can leave the follow anchor far below the live bottom; the first
    /// upward gesture starts one row above that bottom instead of clamping back
    /// to it and resuming follow.
    #[test]
    fn an_upward_scroll_after_a_fold_leaves_follow_from_the_live_bottom() {
        let mut app = app();
        app.follow = true;
        app.scroll = 40;
        app.bottom = 12;
        app.window = 20;

        app.scroll_by(true, 1);
        assert!(!app.follow, "the gesture leaves follow mode");
        assert_eq!(
            app.scroll, 11,
            "it moves up from the live bottom rather than the stale anchor"
        );
    }

    /// An interrupt means three things, and which one depends on what is
    /// happening: a turn is stopped, a line is thrown away, and an empty idle
    /// surface leaves.
    #[test]
    fn an_interrupt_stops_the_turn_throws_the_line_or_leaves() {
        let mut app = app();
        assert_eq!(
            app.interrupt(),
            Action::Quit,
            "an empty idle surface leaves"
        );

        app.status = Status::Thinking;
        assert_eq!(app.interrupt(), Action::Interrupt);
        assert_eq!(
            app.status.activity().as_deref(),
            Some("Stopping"),
            "the turn is on its way out"
        );

        app.status = Status::Idle;
        app.history.push("cargo test").ok();
        key(&mut app, KeyCode::Up);
        assert_eq!(app.input.text(), "cargo test", "the walk recalled a prompt");
        assert_eq!(app.interrupt(), Action::None);
        assert_eq!(app.input.text(), "", "the line is thrown away");
        assert_eq!(app.input.cursor(), 0);

        key(&mut app, KeyCode::Up);
        assert_eq!(
            app.input.text(),
            "cargo test",
            "the walk was thrown away with it, so it starts from the newest again"
        );
    }

    /// `ctrl-o` opens the command the eye is on, reading the rest of its output
    /// from the file the log kept, and escape closes it again. One block, not
    /// every block: opening the whole session's output at once scrolled away the
    /// turn the reader was looking at.
    #[test]
    fn a_command_is_opened_in_full_and_closed_again() {
        let path =
            std::env::temp_dir().join(format!("servo-agent-tui-expand-{}", std::process::id()));
        std::fs::write(&path, "line one\nline two\nline three\n").expect("write");

        let tool = |id: &str, output_whole: bool, output_path: Option<String>| Tool {
            call_id: call(id),
            description: "listing".to_owned(),
            description_placeholder: false,
            command: "ls".to_owned(),
            output: "line one…".to_owned(),
            state: ToolState::Running,
            exit: None,
            duration_ms: None,
            output_bytes: None,
            output_newlines: 0,
            output_lines: None,
            output_head: String::new(),
            output_path,
            output_whole,
            binary: false,
            expanded: false,
            phase: 0,
            started: None,
            person: false,
            questions: 0,
            background_jobs: 0,
        };
        let mut app = app();
        app.blocks = vec![
            Block::Tool(tool("read", false, Some(path.display().to_string()))),
            Block::Tool(tool("whole", true, None)),
        ];
        assert!(
            tools(&app).iter().all(|tool| !tool.expanded),
            "every command starts closed"
        );
        assert_eq!(app.blocks.len(), 2, "closing a command drops no block");

        // The draw says the newest command is the one on screen.
        app.command = Some(1);
        ctrl(&mut app, 'o');
        let opened = tools(&app);
        assert!(
            opened[1].expanded,
            "the newest command is the one the eye is on"
        );
        assert!(!opened[0].expanded, "the one before it is left as it was");
        assert_eq!(
            opened[1].output, "line one…",
            "one with no file keeps what it has"
        );

        app.collapse();
        app.blocks = vec![Block::Tool(tool(
            "read",
            false,
            Some(path.display().to_string()),
        ))];
        app.command = Some(0);
        ctrl(&mut app, 'o');
        let opened = tools(&app);
        assert_eq!(
            opened[0].output, "line one\nline two\nline three\n",
            "the rest of the output is read back from the log"
        );
        assert!(opened[0].output_whole, "a whole output says so");

        key(&mut app, KeyCode::Esc);
        assert!(
            tools(&app).iter().all(|tool| !tool.expanded),
            "escape closes them"
        );

        let _ = std::fs::remove_file(&path);
    }

    /// A session that committed nothing is one the store takes away as it closes,
    /// so the parting line is the one thing it must not print: a `resume` naming a
    /// directory that is already gone is a dead end, not a pointer.
    #[test]
    fn a_surface_that_sent_nothing_has_nothing_to_resume() {
        let mut app = app();
        assert!(
            !app.committed,
            "a session that has not been written is not one"
        );

        app.apply(event(EventPayload::SessionCreated {
            schema_version: 1,
            session_id: SessionId::from("s1".to_owned()),
            parent_id: None,
            depth: 0,
            cwd: "/tmp".to_owned(),
            model: "gpt-5".to_owned(),
            provider: "openai".to_owned(),
            api: "chat_completions".to_owned(),
            executor: "host".to_owned(),
            servo_version: "0.1.0".to_owned(),
            plugins: Vec::new(),
            system_prompt_sha256: Sha256Hex::new("abc"),
            system_prompt_blob: BlobRef::new("sha256:abc"),
            reasoning_effort: None,
            forked_from: None,
        }));
        assert!(
            app.committed,
            "the first thing a session commits is what a resume finds"
        );
    }

    #[test]
    fn ctrl_o_opens_the_command_the_transcript_is_showing() {
        let tool = |id: &str| Tool {
            call_id: call(id),
            description: "listing".to_owned(),
            description_placeholder: false,
            command: "ls".to_owned(),
            output: "line one…".to_owned(),
            state: ToolState::Running,
            exit: None,
            duration_ms: None,
            output_bytes: None,
            output_newlines: 0,
            output_lines: None,
            output_head: String::new(),
            output_path: None,
            output_whole: false,
            binary: false,
            expanded: false,
            phase: 0,
            started: None,
            person: false,
            questions: 0,
            background_jobs: 0,
        };
        let mut app = app();
        app.blocks = vec![Block::Tool(tool("old")), Block::Tool(tool("new"))];

        // The reader scrolled back to the older command, which is what the
        // draw last said the transcript holds.
        app.command = Some(0);
        ctrl(&mut app, 'o');
        let opened = tools(&app);
        assert!(opened[0].expanded, "the one on screen opens");
        assert!(
            !opened[1].expanded,
            "the newest is left alone while it is off screen"
        );
    }

    /// A call that never started takes its row back, which moves every row
    /// below it. The draw's remembered target moves with them: `Ctrl+O` must
    /// open the command that was on screen, not whichever block now has its
    /// index, and nothing at all when the target itself went away.
    #[test]
    fn ctrl_o_follows_the_block_a_dropped_call_moved() {
        let tool = |id: &str| Tool {
            call_id: call(id),
            description: "listing".to_owned(),
            description_placeholder: false,
            command: "ls".to_owned(),
            output: "line one…".to_owned(),
            state: ToolState::Running,
            exit: None,
            duration_ms: None,
            output_bytes: None,
            output_newlines: 0,
            output_lines: None,
            output_head: String::new(),
            output_path: None,
            output_whole: false,
            binary: false,
            expanded: false,
            phase: 0,
            started: None,
            person: false,
            questions: 0,
            background_jobs: 0,
        };
        let finish = || {
            event(EventPayload::TurnFinished {
                turn_id: TurnId::from("t1".to_owned()),
                reason: TurnReason::Completed,
                stopped_by: None,
            })
        };

        let mut moved = app();
        moved.blocks = vec![Block::Tool(tool("old"))];
        moved.apply(fragment(0, Some("c1"), r#"{"command": "ls"}"#));
        moved.blocks.push(Block::Tool(tool("below")));
        moved.command = Some(2);
        moved.apply(finish());
        assert_eq!(moved.command, Some(1), "the block below moved up with it");
        ctrl(&mut moved, 'o');
        let opened = tools(&moved);
        assert!(!opened[0].expanded, "the block above is not the target");
        assert!(opened[1].expanded, "the block that was on screen opens");

        let mut restarted = app();
        restarted.blocks = vec![Block::Tool(tool("old"))];
        restarted.apply(fragment(0, Some("c1"), r#"{"command": "ls"}"#));
        restarted.command = Some(1);
        restarted.apply(finish());
        assert_eq!(restarted.command, None, "the target went with its block");
        ctrl(&mut restarted, 'o');
        assert!(
            tools(&restarted).iter().all(|tool| !tool.expanded),
            "a stale target opens nothing"
        );
    }

    /// A retry that takes an empty reply back also drops the targets that named
    /// it, rather than leaving them for a later block to inherit.
    #[test]
    fn a_retry_drops_the_targets_that_named_the_reply() {
        let mut app = app();
        app.apply(delta("Hello"));
        app.expanded_reply = Some(0);
        app.command = Some(0);
        app.apply(event(EventPayload::ModelRetry {
            req_id: ReqId::from("r1".to_owned()),
            attempt: 2,
            error_kind: ErrorKind::new(ErrorKind::CONNECT),
            status: None,
            retry_in_ms: 1,
        }));
        assert_eq!(app.expanded_reply, None);
        assert_eq!(app.command, None);
    }

    #[test]
    fn opening_a_reply_or_command_closes_the_other_one() {
        let tool = |id: &str| Tool {
            call_id: call(id),
            description: "listing".to_owned(),
            description_placeholder: false,
            command: "ls".to_owned(),
            output: "line one…".to_owned(),
            state: ToolState::Running,
            exit: None,
            duration_ms: None,
            output_bytes: None,
            output_newlines: 0,
            output_lines: None,
            output_head: String::new(),
            output_path: None,
            output_whole: false,
            binary: false,
            expanded: false,
            phase: 0,
            started: None,
            person: false,
            questions: 0,
            background_jobs: 0,
        };
        let mut app = app();
        app.blocks = vec![
            Block::Reply {
                text: "done".to_owned(),
                reasoning: "weighing it".to_owned(),
                running: false,
                thought: Some(Duration::from_secs(1)),
                thinking: false,
                reasoning_tokens: None,
            },
            Block::Tool(tool("ls")),
        ];

        app.command = Some(0);
        ctrl(&mut app, 'o');
        assert_eq!(app.expanded_reply, Some(0));
        assert!(!tools(&app)[0].expanded);

        app.command = Some(1);
        ctrl(&mut app, 'o');
        assert_eq!(app.expanded_reply, None, "the reply closes for the command");
        assert!(tools(&app)[0].expanded, "the command opens");

        app.command = Some(0);
        ctrl(&mut app, 'o');
        assert_eq!(app.expanded_reply, Some(0));
        assert!(!tools(&app)[0].expanded, "the command closes for the reply");

        ctrl(&mut app, 'o');
        assert_eq!(app.expanded_reply, None, "ctrl-o toggles the open reply");
        assert!(!tools(&app)[0].expanded);

        ctrl(&mut app, 'o');
        key(&mut app, KeyCode::Esc);
        assert_eq!(app.expanded_reply, None, "escape closes it");
    }

    #[test]
    fn expanding_while_frozen_keeps_the_scroll_and_the_unseen_count() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let mut app = app();
        app.blocks = (0..6)
            .map(|at| Block::User {
                text: format!("line {at}"),
                ran: true,
                files: Vec::new(),
                attachments: Vec::new(),
            })
            .chain(std::iter::once(Block::Reply {
                text: "done".to_owned(),
                reasoning: "weighing it".to_owned(),
                running: false,
                thought: Some(Duration::from_secs(1)),
                thinking: false,
                reasoning_tokens: None,
            }))
            .collect();
        let mut terminal = Terminal::new(TestBackend::new(40, 16)).expect("terminal");
        let mut draw = |app: &mut App| {
            let mut settled = crate::view::Settled {
                top: app.scroll,
                bottom: 0,
                window: 0,
                follow: app.follow,
                height: app.viewport,
                command: app.command,
                frozen: app.frozen.clone(),
                unseen: app.unseen,
                high: app.frozen_high,
                force_stop_shown: false,
            };
            terminal
                .draw(|frame| {
                    settled = crate::view::draw(frame, &crate::view::View::from(&*app));
                })
                .expect("draw");
            app.settle(settled);
        };

        draw(&mut app);
        assert!(app.follow, "a fresh draw follows the end");
        app.follow = false;
        app.scroll = app.scroll.saturating_sub(2);
        draw(&mut app);
        assert!(app.frozen.is_some(), "scrolling back freezes the rows");
        assert_eq!(app.command, Some(6), "the reply on screen is the target");

        app.blocks.push(Block::User {
            text: "arrived later".to_owned(),
            ran: true,
            files: Vec::new(),
            attachments: Vec::new(),
        });
        draw(&mut app);
        let unseen = app.unseen;
        assert!(unseen > 0, "rows added behind the reader are counted");
        let scroll = app.scroll;

        ctrl(&mut app, 'o');
        assert_eq!(app.expanded_reply, Some(6));
        assert!(
            app.frozen.is_none(),
            "the frozen copy is stale once expanded"
        );
        assert_eq!(app.frozen_high, 0);
        assert_eq!(app.scroll, scroll);
        assert_eq!(app.unseen, unseen);

        draw(&mut app);
        assert!(app.frozen.is_some(), "the expanded rows are frozen again");
        assert_eq!(app.unseen, unseen, "the counter does not double-count");
        assert_eq!(app.scroll, scroll);

        key(&mut app, KeyCode::Esc);
        assert_eq!(app.expanded_reply, None);
        assert!(app.frozen.is_none(), "closing also drops the frozen rows");
        assert_eq!(app.scroll, scroll);
        assert_eq!(app.unseen, unseen);
    }

    #[test]
    fn the_collapsed_head_of_one_long_line_stays_bounded() {
        let long = format!("a{}", "😀".repeat(TAIL / 4));
        let bounded = head(&long);
        assert!(bounded.len() <= TAIL);
        assert!(long.starts_with(&bounded));
        assert_eq!(bounded.lines().count(), 1);
        assert_eq!(head("first\nsecond"), "first");
    }

    fn condensed() -> App {
        let mut app = app();
        app.transcript = TranscriptVerbosity::Condensed;
        app
    }

    fn reply_event(reasoning: Option<&str>, text: &str, thought_ms: Option<u64>) -> StreamItem {
        event(EventPayload::ModelResponse {
            req_id: ReqId::from("r1".to_owned()),
            msg_id: MsgId::from("m1".to_owned()),
            reasoning: reasoning.map(ToOwned::to_owned),
            text: text.to_owned(),
            tool_calls: Vec::new(),
            finish_reason: FinishReason::new(FinishReason::STOP),
            usage: Usage::default(),
            latency_ms: 1,
            thought_ms,
            raw_blob: BlobRef::new(""),
            interrupted: false,
            reasoning_details: None,
            served: None,
            reasoning_field: None,
        })
    }

    fn turn_started(id: &str) -> StreamItem {
        event(EventPayload::TurnStarted {
            turn_id: TurnId::from(id.to_owned()),
        })
    }

    fn turn_finished(id: &str) -> StreamItem {
        event(EventPayload::TurnFinished {
            turn_id: TurnId::from(id.to_owned()),
            reason: TurnReason::Completed,
            stopped_by: None,
        })
    }

    /// Condensed groups are contiguous pure thoughts and clean commands only:
    /// prose, a failure, and anything else the reader asked to see split them.
    #[test]
    fn condensed_units_group_only_working_blocks() {
        let mut app = condensed();
        app.apply(reply_event(Some("think"), "", Some(1_200)));
        app.apply(started("c1"));
        app.apply(finished("c1", Some(0), "ok\n"));
        app.apply(reply_event(None, "the answer", None));
        app.apply(started("c2"));
        app.apply(finished("c2", Some(1), "bad\n"));
        assert_eq!(
            units(&app.blocks, app.transcript),
            vec![
                Unit::Group { start: 0, end: 2 },
                Unit::Block(2),
                Unit::Block(3),
            ]
        );
    }

    /// The newest live action of the turn in flight stays normal; settled
    /// thoughts and its predecessors fold into the summary. Once the turn ends
    /// the group folds whole, and a turn started after it does not steal the old
    /// action back as current.
    #[test]
    fn only_the_turn_in_flight_has_a_current_action() {
        let mut app = condensed();
        app.apply(turn_started("t1"));
        app.apply(reply_event(Some("think"), "", Some(1_200)));
        let unit = *units(&app.blocks, app.transcript).last().expect("a unit");
        assert_eq!(
            group_normal_start(&app.blocks, app.status.busy(), app.turn_start, unit),
            1,
            "a settled thought folds at once rather than staying current"
        );
        app.apply(started("c1"));
        let unit = *units(&app.blocks, app.transcript).last().expect("a unit");
        assert_eq!(
            group_normal_start(&app.blocks, app.status.busy(), app.turn_start, unit),
            1,
            "the thought folded when the command arrived"
        );
        app.apply(finished("c1", Some(0), "ok\n"));
        let unit = *units(&app.blocks, app.transcript).last().expect("a unit");
        assert_eq!(
            group_normal_start(&app.blocks, app.status.busy(), app.turn_start, unit),
            1,
            "the settled command is still the current action of the turn"
        );
        app.apply(turn_finished("t1"));
        let unit = *units(&app.blocks, app.transcript).last().expect("a unit");
        assert_eq!(
            group_normal_start(&app.blocks, app.status.busy(), app.turn_start, unit),
            2,
            "a closed turn folds its whole group"
        );

        app.apply(turn_started("t2"));
        let unit = *units(&app.blocks, app.transcript).last().expect("a unit");
        assert_eq!(
            group_normal_start(&app.blocks, app.status.busy(), app.turn_start, unit),
            2,
            "the prior turn is history before the next action arrives"
        );
        app.apply(started("c2"));
        let unit = *units(&app.blocks, app.transcript).last().expect("a unit");
        assert_eq!(
            group_normal_start(&app.blocks, app.status.busy(), app.turn_start, unit),
            2,
            "the new action is current; the prior group is its summary"
        );
    }

    /// `Ctrl+O` opens one group and closes it on the same key; a running lone
    /// command is not something to open.
    #[test]
    fn ctrl_o_toggles_an_expandable_group_but_not_a_running_command() {
        let mut app = condensed();
        app.apply(reply_event(Some("think"), "", Some(1_200)));
        app.apply(started("c1"));
        app.apply(finished("c1", Some(0), "ok\n"));
        app.apply(turn_finished("t1"));
        app.command = Some(0);
        app.toggle_output();
        assert_eq!(app.expanded_group, Some(0));
        app.toggle_output();
        assert_eq!(app.expanded_group, None);

        let mut running = condensed();
        running.apply(started("c1"));
        running.command = Some(0);
        running.toggle_output();
        assert_eq!(running.expanded_group, None);
        assert!(!tools(&running)[0].expanded);
    }

    /// Removing any block of a group dirties the group from its head, and
    /// removing the opened head drops the expansion with it.
    #[test]
    fn removing_a_group_member_invalidates_the_whole_group() {
        let mut app = condensed();
        app.apply(reply_event(Some("think"), "", Some(1_200)));
        app.apply(started("c1"));
        app.apply(finished("c1", Some(0), "ok\n"));
        app.expanded_group = Some(0);
        app.dirty = app.blocks.len();
        app.remove_block(1);
        assert_eq!(app.dirty, 0, "the group head is rebuilt");
        assert_eq!(app.expanded_group, Some(0));

        app.dirty = app.blocks.len();
        app.remove_block(0);
        assert_eq!(app.dirty, 0);
        assert_eq!(app.expanded_group, None);
    }

    #[test]
    fn a_settled_tail_thought_folds_into_the_work_summary() {
        let mut app = condensed();
        app.apply(turn_started("t1"));
        app.apply(thought("weigh the change"));
        app.apply(reply_event(Some("weigh the change"), "", Some(6_000)));
        assert!(
            matches!(
                app.blocks[0],
                Block::Reply {
                    thought: Some(thought),
                    ..
                } if thought == Duration::from_secs(6)
            ),
            "the response's clock survives settling the live thought"
        );
        for index in 0..5 {
            let id = format!("c{index}");
            app.apply(started(&id));
            app.apply(finished(&id, Some(0), "ok\n"));
        }
        app.apply(thought("check the result"));
        let unit = *units(&app.blocks, app.transcript).last().expect("a unit");
        assert_eq!(
            group_normal_start(&app.blocks, app.status.busy(), app.turn_start, unit),
            app.blocks.len() - 1,
            "a streaming thought is the current action"
        );

        app.apply(reply_event(Some("check the result"), "", Some(576)));
        let unit = *units(&app.blocks, app.transcript).last().expect("a unit");
        assert_eq!(
            group_normal_start(&app.blocks, app.status.busy(), app.turn_start, unit),
            app.blocks.len(),
            "a settled tail thought folds into the summary"
        );
        assert_eq!(
            group_summary_stats(&app.blocks, app.status.busy(), app.turn_start, unit),
            Some(Summary {
                thought: Some(Duration::from_millis(6_576)),
                commands: 5,
                questions: 0,
                background_jobs: 0,
                skills: 0,
            })
        );
        assert!(matches!(
            app.blocks.last(),
            Some(Block::Reply {
                thought: Some(thought),
                thinking: false,
                ..
            }) if *thought == Duration::from_millis(576)
        ));
    }

    #[test]
    fn questions_are_counted_apart_from_the_commands_that_asked_them() {
        let mut app = condensed();
        app.apply(turn_started("t1"));
        app.apply(reply_event(Some("weigh it"), "", Some(6_600)));
        for index in 0..6 {
            let id = format!("c{index}");
            app.apply(started(&id));
            app.apply(finished(&id, Some(0), "ok\n"));
        }
        app.apply(started("call_q"));
        app.apply(owner_question("q1", "First?"));
        app.apply(question_resolved(
            "q1",
            servo_agent_sdk::QuestionOutcome::Answered,
        ));
        app.apply(owner_question("q2", "Second?"));
        app.apply(question_resolved(
            "q2",
            servo_agent_sdk::QuestionOutcome::Answered,
        ));
        app.apply(finished("call_q", Some(0), "both answers\n"));
        app.apply(turn_finished("t1"));
        let unit = *units(&app.blocks, app.transcript).last().expect("a unit");
        assert_eq!(
            group_summary_stats(&app.blocks, app.status.busy(), app.turn_start, unit),
            Some(Summary {
                thought: Some(Duration::from_millis(6_600)),
                commands: 6,
                questions: 2,
                background_jobs: 0,
                skills: 0,
            }),
            "questions have their own count and the asking call is not a command"
        );
    }

    fn command_started(host: Option<&str>, invocation: &str, argv: &[&str]) -> StreamItem {
        event(EventPayload::CommandInvoked {
            call_id: host.map(call),
            invocation_id: InvocationId::from(invocation),
            name: "job".to_owned(),
            argv: argv.iter().map(|arg| (*arg).to_owned()).collect(),
        })
    }

    fn command_finished(invocation: &str, exit_code: i32) -> StreamItem {
        event(EventPayload::CommandFinished {
            invocation_id: InvocationId::from(invocation),
            exit_code,
            duration_ms: 1,
        })
    }

    #[test]
    fn a_group_counts_only_successful_background_job_starts() {
        let mut app = app();
        app.apply(turn_started("t1"));
        app.apply(started("c1"));
        app.apply(command_started(Some("c1"), "j1", &["start", "tests"]));
        app.apply(command_finished("j1", 0));
        app.apply(finished("c1", Some(0), "job-1\n"));

        app.apply(started("c2"));
        app.apply(command_started(Some("c2"), "j2", &["start", "missing"]));
        app.apply(command_finished("j2", 1));
        app.apply(finished("c2", Some(1), "no such command\n"));

        app.apply(started("c3"));
        app.apply(command_started(Some("c3"), "j3", &["list"]));
        app.apply(command_finished("j3", 0));
        app.apply(finished("c3", Some(0), "job-1 running\n"));

        app.apply(started("c4"));
        app.apply(command_started(Some("c4"), "j4", &["start", "lost"]));
        app.apply(finished("c4", Some(0), "job-4\n"));

        app.apply(started("c5"));
        app.apply(command_started(Some("c5"), "j5", &["start", "one"]));
        app.apply(command_started(Some("c5"), "j6", &["start", "two"]));
        app.apply(command_finished("j5", 0));
        app.apply(command_finished("j6", 0));
        app.apply(finished("c5", Some(0), "job-5\njob-6\n"));

        app.apply(command_started(None, "j7", &["start", "standalone"]));
        app.apply(command_finished("j7", 0));
        app.apply(started("c6"));
        app.apply(finished("c6", Some(0), "ok\n"));
        app.apply(turn_finished("t1"));

        let summary = summary_stats(&app.blocks).expect("something to say");
        assert_eq!(summary.background_jobs, 3);
        assert_eq!(
            summary.commands, 3,
            "list, the unclosed start, and the unaffected call stay commands"
        );
        assert_eq!(summary.questions, 0);
        assert_eq!(summary.skills, 0);
    }

    #[test]
    fn a_job_start_counts_when_its_invocation_closes_after_the_call() {
        let mut app = app();
        app.apply(started("c1"));
        app.apply(command_started(Some("c1"), "j1", &["start", "late"]));
        app.apply(finished("c1", Some(0), "job-1\n"));
        app.apply(command_finished("j1", 0));

        let summary = summary_stats(&app.blocks).expect("something to say");
        assert_eq!(summary.background_jobs, 1);
        assert_eq!(summary.commands, 0);
    }

    #[test]
    fn a_call_that_starts_a_job_and_asks_a_question_counts_both() {
        let mut app = app();
        app.apply(started("call_q"));
        app.apply(command_started(Some("call_q"), "j1", &["start", "tests"]));
        app.apply(command_finished("j1", 0));
        app.apply(owner_question("q1", "Run the rest too?"));
        app.apply(question_resolved(
            "q1",
            servo_agent_sdk::QuestionOutcome::Answered,
        ));
        app.apply(finished("call_q", Some(0), "job-1\n"));

        let summary = summary_stats(&app.blocks).expect("something to say");
        assert_eq!(summary.background_jobs, 1);
        assert_eq!(summary.questions, 1);
        assert_eq!(
            summary.commands, 0,
            "a call that both started a job and asked a question is neither kind of command"
        );
    }

    #[test]
    fn a_successful_invocation_inside_a_failed_call_is_not_a_job_start() {
        let mut app = app();
        app.apply(started("c1"));
        app.apply(command_started(Some("c1"), "j1", &["start", "tests"]));
        app.apply(command_finished("j1", 0));
        app.apply(finished("c1", Some(1), "trailing failure\n"));
        assert_eq!(summary_stats(&app.blocks), None);
    }

    #[test]
    fn replay_keeps_the_questions_a_settled_call_asked() {
        let mut app = app();
        app.replay(
            [
                started("call_q"),
                owner_question("q1", "Which target?"),
                question_resolved("q1", servo_agent_sdk::QuestionOutcome::Answered),
                finished("call_q", Some(0), "Staging\n"),
            ],
            &[],
        );
        assert!(app.question.is_none());
        assert_eq!(
            summary_stats(&app.blocks),
            Some(Summary {
                thought: None,
                commands: 0,
                questions: 1,
                background_jobs: 0,
                skills: 0,
            })
        );
    }

    #[test]
    fn a_tool_call_only_response_without_a_thought_opens_no_reply_block() {
        let mut app = condensed();
        app.apply(turn_started("t1"));
        app.apply(reply_event(None, "", None));
        assert!(app.blocks.is_empty());
        assert_eq!(app.reply, None);

        app.apply(started("c1"));
        assert!(matches!(app.blocks.as_slice(), [Block::Tool(_)]));
    }

    #[test]
    fn a_model_error_closes_the_stream_and_keeps_a_partial_reply_above_the_failure() {
        let mut app = condensed();
        app.apply(turn_started("t1"));
        app.apply(thought("working it out"));
        assert!(thinking_of(&app));
        app.apply(delta("partial answer"));
        app.apply(fragment(0, Some("c1"), r#"{"command": "ls"}"#));
        assert!(matches!(
            app.blocks.last(),
            Some(Block::Tool(tool)) if tool.state == ToolState::Composing
        ));

        app.apply(event(EventPayload::ModelError {
            req_id: ReqId::from("r1".to_owned()),
            error_kind: ErrorKind::new(ErrorKind::STREAM),
            status: None,
            message: "connection lost".to_owned(),
        }));
        assert_eq!(app.blocks.len(), 2, "the unstarted call was withdrawn");
        assert!(matches!(
            app.blocks[0],
            Block::Reply {
                running: false,
                thinking: false,
                ..
            }
        ));
        assert!(matches!(app.blocks[1], Block::Failure { .. }));

        app.apply(reply_event(
            Some("working it out"),
            "partial answer",
            Some(1_200),
        ));
        assert_eq!(app.blocks.len(), 2);
        assert!(matches!(
            &app.blocks[0],
            Block::Reply {
                text,
                thought: Some(thought),
                running: false,
                thinking: false,
                ..
            } if text == "partial answer" && *thought == Duration::from_millis(1_200)
        ));
        assert!(matches!(app.blocks[1], Block::Failure { .. }));
        assert_eq!(app.reply, None);
    }

    /// An app whose title row has room for the counts at its right end.
    fn titled_app() -> App {
        let mut app = app();
        app.cwd = "~/src".to_owned();
        app
    }

    /// A response whose usage carries `reasoning_tokens`, the way the provider
    /// records one: part of the output count, never added to it.
    fn thought_event(reasoning_tokens: Option<u64>) -> StreamItem {
        let mut item = reply_event(Some("weighing it"), "the answer", Some(1_500));
        if let StreamItem::Event { event, .. } = &mut item
            && let EventPayload::ModelResponse { usage, .. } = &mut event.payload
        {
            *usage = Usage {
                input_tokens: 820,
                output_tokens: 1_200,
                reasoning_tokens,
                ..Usage::default()
            };
        }
        item
    }

    /// The whole frame the surface draws for an app, as text.
    fn frame_of(app: &App) -> String {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let mut terminal = Terminal::new(TestBackend::new(80, 20)).expect("terminal");
        terminal
            .draw(|frame| {
                crate::view::draw(frame, &crate::view::View::from(app));
            })
            .expect("draw");
        let buffer = terminal.backend().buffer();
        (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The thought line names what the thought cost when the endpoint said, and
    /// the title row carries the same count beside the output it is part of.
    #[test]
    fn a_thought_that_reports_its_tokens_says_how_many() {
        let mut app = titled_app();
        app.apply(thought_event(Some(420)));
        let frame = frame_of(&app);
        assert!(frame.contains("Thought for 1.5s, 420 tokens"), "{frame}");
        assert!(
            frame.contains("820 in · 1.2k out · 420 reasoning"),
            "{frame}"
        );
    }

    /// A count of one is a token, and a long count abbreviates the way the
    /// readout's own counts do.
    #[test]
    fn the_token_count_agrees_with_its_number() {
        let mut one = titled_app();
        one.apply(thought_event(Some(1)));
        let frame = frame_of(&one);
        assert!(frame.contains("Thought for 1.5s, 1 token\n"), "{frame}");
        assert!(frame.contains("out · 1 reasoning"), "{frame}");

        let mut many = titled_app();
        many.apply(thought_event(Some(1_234)));
        let frame = frame_of(&many);
        assert!(frame.contains("Thought for 1.5s, 1.2k tokens"), "{frame}");
        assert!(frame.contains("out · 1.2k reasoning"), "{frame}");
    }

    /// An endpoint that reports nothing, and one that reports zero, leave both
    /// lines as they were: a zero is not a thought that cost something.
    #[test]
    fn a_thought_with_no_token_count_leaves_both_lines_as_they_were() {
        for reported in [None, Some(0)] {
            let mut app = titled_app();
            app.apply(thought_event(reported));
            let frame = frame_of(&app);
            assert!(
                frame.contains("Thought for 1.5s\n"),
                "{reported:?}: {frame}"
            );
            assert!(!frame.contains("token"), "{reported:?}: {frame}");
            assert!(!frame.contains("reasoning"), "{reported:?}: {frame}");
            assert!(frame.contains("820 in · 1.2k out"), "{reported:?}: {frame}");
        }
    }

    /// A resumed session is drawn from the log, and the log carries the same
    /// response the live surface saw, so the two cannot read differently.
    #[test]
    fn a_resumed_session_draws_the_same_thought_line_as_the_live_one() {
        let mut live = titled_app();
        live.apply(thought_event(Some(420)));

        let mut resumed = titled_app();
        resumed.replay([thought_event(Some(420))], &[]);

        let drawn = frame_of(&resumed);
        assert!(drawn.contains("Thought for 1.5s, 420 tokens"), "{drawn}");
        assert_eq!(drawn, frame_of(&live));
    }

    /// The condensed summary is a list of parts, and a count of tokens is not a
    /// part: `Thought for 1.5s, 420 tokens and ran 1 command` would read as three.
    #[test]
    fn a_folded_group_summary_does_not_carry_the_tokens() {
        let mut app = condensed();
        app.cwd = "~/src".to_owned();
        let mut thought = reply_event(Some("think"), "", Some(1_500));
        if let StreamItem::Event { event, .. } = &mut thought
            && let EventPayload::ModelResponse { usage, .. } = &mut event.payload
        {
            usage.reasoning_tokens = Some(420);
        }
        app.apply(thought);
        app.apply(started("c1"));
        app.apply(finished("c1", Some(0), "ok\n"));
        app.apply(turn_finished("t1"));
        let frame = frame_of(&app);
        assert!(
            frame.contains("Thought for 1.5s and ran 1 command"),
            "{frame}"
        );
        assert!(!frame.contains("420 tokens"), "{frame}");
        assert!(
            frame.contains("420 reasoning"),
            "the readout still carries them: {frame}"
        );
    }

    /// While a question hides the timers, a settled thought loses its duration and
    /// keeps its token count, which is not a clock.
    #[test]
    fn a_hidden_timer_keeps_the_token_count_on_the_thought_line() {
        let mut app = titled_app();
        app.apply(thought_event(Some(420)));
        app.apply(owner_question("q1", "Name?"));
        let frame = frame_of(&app);
        assert!(frame.contains("Thought, 420 tokens"), "{frame}");
        assert!(!frame.contains("Thought for"), "{frame}");
    }

    /// A retry redoes the thought, so the count the attempt before it reported
    /// goes with the clock that measured it.
    #[test]
    fn a_retry_takes_back_the_tokens_the_thought_spent() {
        let mut app = app();
        app.blocks = vec![
            Block::Reply {
                text: "partial".to_owned(),
                reasoning: "weighing it".to_owned(),
                running: true,
                thought: Some(Duration::from_millis(1_500)),
                thinking: false,
                reasoning_tokens: Some(420),
            },
            Block::Note {
                kind: NoteKind::Warning,
                text: "a block after the reply keeps it from being removed".to_owned(),
            },
        ];
        app.reply = Some(0);
        app.apply(event(EventPayload::ModelRetry {
            req_id: ReqId::from("r1".to_owned()),
            attempt: 2,
            error_kind: ErrorKind::new(ErrorKind::CONNECT),
            status: None,
            retry_in_ms: 1,
        }));
        assert!(matches!(
            &app.blocks[0],
            Block::Reply {
                thought: None,
                reasoning_tokens: None,
                ..
            }
        ));
    }

    /// An app whose keys are the defaults with `file` laid over them.
    fn keyed(file: &str) -> App {
        let (keymap, warnings) = crate::keymap_file::from_text(file);
        assert!(warnings.is_empty(), "{warnings:?}");
        let mut app = app();
        app.keymap = Arc::new(keymap);
        app
    }

    fn keyed_press(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    /// A key a person gave an action does what the action does, and the key the
    /// action had before is not a newline or a send: giving it up means giving it
    /// up.
    #[test]
    fn a_moved_key_does_what_its_action_does_and_the_old_key_does_nothing() {
        let mut app = keyed(r#"{ "prompt": { "newline": "alt+j" } }"#);
        app.input.insert("first");
        let moved = keyed_press(KeyCode::Char('j'), KeyModifiers::ALT);
        assert_eq!(app.key(moved), Action::None);
        assert_eq!(app.input.text(), "first\n");
        let old = keyed_press(KeyCode::Enter, KeyModifiers::SHIFT);
        assert_eq!(
            app.key(old),
            Action::None,
            "it neither sends nor starts a line"
        );
        assert_eq!(app.input.text(), "first\n");
    }

    #[test]
    fn an_action_with_no_key_cannot_be_run() {
        let mut app = keyed(r#"{ "prompt": { "delete_word": [] } }"#);
        app.input.insert("one two");
        app.key(keyed_press(KeyCode::Char('w'), KeyModifiers::CONTROL));
        assert_eq!(app.input.text(), "one two");
    }

    #[test]
    fn a_moved_scroll_key_moves_the_view_and_the_old_key_does_not() {
        let mut app = keyed(r#"{ "transcript": { "page_up": "ctrl+k" } }"#);
        app.viewport = 10;
        app.bottom = 40;
        app.scroll = 40;
        app.key(keyed_press(KeyCode::PageUp, KeyModifiers::NONE));
        assert!(app.follow, "PageUp was given up");
        app.key(keyed_press(KeyCode::Char('k'), KeyModifiers::CONTROL));
        assert!(!app.follow, "the moved key pages");
        assert_eq!(app.scroll, 30);
    }

    /// A reader deciding on an approval has to read what was refused, so the keys
    /// that move the view work while the box is up, and none of them answers it.
    #[test]
    fn the_view_scrolls_while_a_request_waits_and_the_choice_stays_put() {
        let mut app = app();
        app.apply(asked(narrow()));
        read(&mut app);
        app.viewport = 10;
        app.bottom = 40;
        app.scroll = 40;
        for press in [
            keyed_press(KeyCode::Up, KeyModifiers::SHIFT),
            keyed_press(KeyCode::Char('b'), KeyModifiers::CONTROL),
            keyed_press(KeyCode::PageUp, KeyModifiers::NONE),
        ] {
            let before = app.scroll;
            assert_eq!(app.key(press), Action::None);
            assert!(app.scroll < before, "{press:?} moved the view");
        }
        assert_eq!(app.approval.as_ref().expect("a box").pick, 0);
    }

    #[test]
    fn the_approval_box_moves_on_the_keys_the_map_gives_it() {
        let mut app = keyed(r#"{ "approval": { "next": "ctrl+n", "previous": "ctrl+p" } }"#);
        app.apply(asked(narrow()));
        read(&mut app);
        app.key(keyed_press(KeyCode::Char('n'), KeyModifiers::CONTROL));
        assert_eq!(app.approval.as_ref().expect("a box").pick, 1);
        pressed(&mut app, KeyCode::Down);
        assert_eq!(
            app.approval.as_ref().expect("a box").pick,
            1,
            "the arrow was given up"
        );
        app.key(keyed_press(KeyCode::Char('p'), KeyModifiers::CONTROL));
        assert_eq!(app.approval.as_ref().expect("a box").pick, 0);
    }

    #[test]
    fn the_list_moves_on_the_keys_the_map_gives_it() {
        let mut app = keyed(r#"{ "completion": { "next": "ctrl+n" } }"#);
        app.candidates = ["help", "model", "new"]
            .iter()
            .map(|name| Candidate {
                name: (*name).to_owned(),
                summary: String::new(),
                aliases: Vec::new(),
                ..Candidate::default()
            })
            .collect();
        app.key(keyed_press(KeyCode::Char('/'), KeyModifiers::NONE));
        app.key(keyed_press(KeyCode::Char('n'), KeyModifiers::CONTROL));
        assert_eq!(app.list().map(|menu| menu.picked), Some(1));
        pressed(&mut app, KeyCode::Down);
        assert_eq!(
            app.list().map(|menu| menu.picked),
            Some(1),
            "the arrow was given up, so it no longer moves the pick"
        );
    }

    /// Only the modifiers the alternate submit is on are worth following: a person
    /// who moved it to Alt+Enter has no use for Ctrl changing the send control.
    #[test]
    fn only_the_modifiers_of_the_alternate_submit_are_followed() {
        let mut app = keyed(r#"{ "prompt": { "submit_alternate": ["alt+enter"] } }"#);
        app.key(modifier(ModifierKeyCode::LeftControl, KeyEventKind::Press));
        assert!(!app.alternate_held(), "Ctrl is not a key of the alternate");
        app.key(modifier(ModifierKeyCode::LeftAlt, KeyEventKind::Press));
        assert!(app.alternate_held());

        let mut sent = keyed(r#"{ "prompt": { "submit_alternate": ["alt+enter"] } }"#);
        sent.input.insert("x");
        assert_eq!(
            sent.key(keyed_press(KeyCode::Enter, KeyModifiers::CONTROL)),
            Action::None,
            "Ctrl+Enter was given up"
        );
        assert_eq!(sent.input.text(), "x");
    }

    /// The send control shows what `Enter` would do with what is held, so it asks
    /// the keymap about the whole chord: a modifier that belongs to a key the
    /// alternate submit no longer has changes nothing.
    #[test]
    fn the_send_control_follows_the_whole_chord_held_with_enter() {
        let down = |app: &mut App, codes: &[ModifierKeyCode]| {
            for code in codes {
                app.key(modifier(*code, KeyEventKind::Press));
            }
        };

        // Moved to Alt+S: holding Alt makes Enter nothing at all, not the alternate.
        let mut moved = keyed(r#"{ "prompt": { "submit_alternate": ["alt+s"] } }"#);
        down(&mut moved, &[ModifierKeyCode::LeftAlt]);
        assert!(!moved.alternate_held(), "Alt+Enter was given up");

        // Moved to Ctrl+Shift+Enter: Ctrl alone is a plain Ctrl+Enter, which is not
        // bound, and the control turns only when both are down.
        let mut chord = keyed(r#"{ "prompt": { "submit_alternate": ["ctrl+shift+enter"] } }"#);
        down(&mut chord, &[ModifierKeyCode::LeftControl]);
        assert!(!chord.alternate_held(), "Ctrl alone is not the chord");
        down(&mut chord, &[ModifierKeyCode::LeftShift]);
        assert!(chord.alternate_held(), "Ctrl and Shift are");
        chord.key(modifier(ModifierKeyCode::LeftShift, KeyEventKind::Release));
        assert!(!chord.alternate_held(), "and Shift going up ends it");

        // The defaults still turn on either key, and a key of the other kind is
        // still only that key.
        for code in [ModifierKeyCode::LeftControl, ModifierKeyCode::RightAlt] {
            let mut plain = app();
            down(&mut plain, &[code]);
            assert!(plain.alternate_held(), "{code:?}");
        }
    }

    /// `Super+Enter` is not `Enter`: a key nothing names must not send a line or
    /// answer a request.
    #[test]
    fn a_key_held_with_super_neither_sends_nor_answers() {
        let mut sending = app();
        sending.input.insert("hi");
        assert_eq!(
            sending.key(keyed_press(KeyCode::Enter, KeyModifiers::SUPER)),
            Action::None
        );
        assert_eq!(sending.input.text(), "hi");

        let mut asked = app();
        asked.apply(self::asked(narrow()));
        read(&mut asked);
        for code in [KeyCode::Enter, KeyCode::Down] {
            assert_eq!(
                asked.key(keyed_press(code, KeyModifiers::SUPER)),
                Action::None
            );
        }
        assert_eq!(asked.approval.as_ref().expect("a box").pick, 0);
    }

    /// A reader's Ctrl+Alt+C still stops the turn, and Alt+Shift+Up still scrolls:
    /// what is held beyond what a binding names does not take the key away.
    #[test]
    fn a_key_held_with_more_than_a_binding_names_still_does_what_it_holds() {
        let mut busy = app();
        busy.status = Status::Working;
        assert_eq!(
            busy.key(keyed_press(
                KeyCode::Char('c'),
                KeyModifiers::CONTROL | KeyModifiers::ALT
            )),
            Action::Interrupt
        );

        let mut reading = app();
        reading.viewport = 10;
        reading.bottom = 40;
        reading.scroll = 40;
        reading.key(keyed_press(
            KeyCode::Up,
            KeyModifiers::ALT | KeyModifiers::SHIFT,
        ));
        assert!(!reading.follow);
        assert_eq!(reading.scroll, 35, "half a page up");
    }

    /// Ctrl+Up is not Up, so with the list open it does not move the pick: it walks
    /// the line's history like the arrow does when nothing is open.
    #[test]
    fn a_modified_arrow_leaves_the_list_and_walks_the_history() {
        let mut app = app();
        app.history.push("older prompt").unwrap();
        app.candidates = ["help", "model"]
            .iter()
            .map(|name| Candidate {
                name: (*name).to_owned(),
                summary: String::new(),
                aliases: Vec::new(),
                ..Candidate::default()
            })
            .collect();
        app.key(keyed_press(KeyCode::Char('/'), KeyModifiers::NONE));
        assert!(app.list().is_some());
        app.key(keyed_press(KeyCode::Up, KeyModifiers::CONTROL));
        assert_eq!(app.input.text(), "older prompt");
    }

    /// What an aside leaves of the conversation: nothing is added to it, and the
    /// box is a pending one until its reply lands.
    #[test]
    fn floating_an_aside_adds_no_block_to_the_transcript() {
        let mut app = app();
        app.sent("what is a mutex".to_owned());
        let before = app.blocks.len();

        app.float("btw");

        assert_eq!(app.blocks.len(), before, "the box is not a block");
        let open = app.aside.as_ref().expect("a box is open");
        assert_eq!(open.title, "btw");
        assert_eq!(open.state, crate::aside::State::Pending);
    }

    /// One aside at a time: asking another while one is open puts the new one up
    /// in its place, pending, with nothing left of the old answer.
    #[test]
    fn a_second_aside_replaces_the_first() {
        let mut app = app();
        app.float("one");
        app.landed(Ok("first answer".to_owned()));

        app.float("two");

        let open = app.aside.as_ref().expect("a box is open");
        assert_eq!(open.title, "two");
        assert_eq!(open.state, crate::aside::State::Pending);
    }

    /// The reply that lands is shown in the box, and a failure is shown there
    /// too, as the problem it ended in.
    #[test]
    fn a_reply_that_lands_is_shown_in_the_box() {
        let mut app = app();
        app.float("btw");
        app.landed(Ok("because".to_owned()));
        assert_eq!(
            app.aside.as_ref().map(|open| open.state.clone()),
            Some(crate::aside::State::Answered("because".to_owned()))
        );

        app.float("btw");
        app.landed(Err(servo_agent_sdk::Error::Other("no route".to_owned())));
        assert!(matches!(
            app.aside.as_ref().map(|open| &open.state),
            Some(crate::aside::State::Failed { problem, .. }) if problem == "no route"
        ));
    }

    /// A reply with no box left to land in is dropped on the floor, not turned into
    /// a block: the box was closed, and a closed box is what nobody wanted.
    #[test]
    fn a_reply_with_no_box_open_shows_nowhere() {
        let mut app = app();
        app.landed(Ok("late".to_owned()));
        assert!(app.aside.is_none());
        assert!(app.blocks.is_empty(), "nothing is said in the transcript");
    }

    /// The box is modal: what is typed while it is up does not reach the field.
    #[test]
    fn typing_while_the_box_is_up_does_not_reach_the_field() {
        let mut app = app();
        app.float("btw");

        chars(&mut app, "abc");
        app.paste("pasted");

        assert_eq!(app.input.text(), "");
        assert!(app.aside.is_some(), "no letter closes it");
    }

    /// Closing leaves the view as it was: no block, the field empty, and the keys
    /// are the field's again.
    #[test]
    fn closing_the_box_leaves_the_view_as_it_was() {
        let mut app = app();
        app.sent("what is a mutex".to_owned());
        let before = app.blocks.len();
        app.float("btw");
        app.landed(Ok("because".to_owned()));

        assert_eq!(pressed(&mut app, KeyCode::Esc), Action::None);

        assert!(app.aside.is_none());
        assert_eq!(app.blocks.len(), before);
        chars(&mut app, "ok");
        assert_eq!(app.input.text(), "ok", "the field has the keys back");
    }

    /// Enter closes the box rather than sending whatever the field holds.
    #[test]
    fn enter_closes_the_box_and_sends_nothing() {
        let mut app = app();
        app.input.insert("a draft");
        app.float("btw");

        assert_eq!(pressed(&mut app, KeyCode::Enter), Action::None);

        assert!(app.aside.is_none());
        assert_eq!(
            app.input.text(),
            "a draft",
            "the draft is still in the field"
        );
    }

    /// Ctrl+C closes the box and nothing more: it does not interrupt the turn
    /// running behind it, and once the box is gone it is Ctrl+C again.
    #[test]
    fn ctrl_c_closes_the_box_and_does_not_interrupt_the_turn() {
        let mut app = app();
        app.apply(event(EventPayload::TurnStarted {
            turn_id: TurnId::from("turn_1"),
        }));
        app.float("btw");
        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);

        assert_eq!(app.key(ctrl_c), Action::None);
        assert!(app.aside.is_none(), "the box is closed");

        assert_eq!(
            app.key(ctrl_c),
            Action::Interrupt,
            "the next one is the turn's"
        );
    }

    /// The box has its own frame counter, advanced on the tick while the reply is
    /// pending, because the readout's only turns while a turn is running.
    #[test]
    fn the_tick_turns_the_spinner_only_while_the_reply_is_pending() {
        let mut app = app();
        app.float("btw");
        app.spin();
        app.spin();
        let pending = app.aside.as_ref().expect("a box").frame();
        assert_eq!(pending, 2, "idle surface, pending box: it still turns");

        app.landed(Ok("because".to_owned()));
        app.spin();
        assert_eq!(app.aside.as_ref().expect("a box").frame(), pending);
    }

    /// An idle session with background jobs still running opens a force-stop
    /// pop-up on Esc: Enter asks for the stop and every other key leaves the jobs
    /// running. A busy session still stops its turn instead, and an idle one with
    /// no jobs has nothing to ask about.
    #[test]
    fn escape_with_running_jobs_asks_before_force_stopping_them() {
        let mut app = app();
        assert_eq!(pressed(&mut app, KeyCode::Esc), Action::None);
        assert!(!app.force_stop, "no jobs, no question");

        app.set_background_jobs(2);
        app.input.insert("draft");
        assert_eq!(pressed(&mut app, KeyCode::Esc), Action::None);
        assert!(app.force_stop, "Esc asks while the session is idle");
        assert_eq!(app.input.text(), "draft", "the draft is not thrown away");

        app.paste("more");
        assert_eq!(app.input.text(), "draft", "a paste waits for the answer");
        for code in [
            KeyCode::Char('x'),
            KeyCode::Backspace,
            KeyCode::Tab,
            KeyCode::Esc,
            KeyCode::Char('c'),
        ] {
            app.force_stop = true;
            let event = if code == KeyCode::Char('c') {
                KeyEvent::new(code, KeyModifiers::CONTROL)
            } else {
                KeyEvent::new(code, KeyModifiers::NONE)
            };
            assert_eq!(app.key(event), Action::None, "{code:?}");
            assert!(!app.force_stop, "{code:?} closes the question");
            assert_eq!(app.input.text(), "draft", "{code:?} is not typed");
        }

        app.force_stop = true;
        app.force_stop_shown = true;
        assert_eq!(
            pressed(&mut app, KeyCode::Enter),
            Action::ForceStop,
            "Enter is the way to stop them"
        );
        assert!(!app.force_stop, "the question closes on its answer");
        assert!(!app.force_stop_shown, "the shown state closes with it");

        app.force_stop = true;
        app.status = Status::Thinking;
        assert_eq!(pressed(&mut app, KeyCode::Esc), Action::None);
        assert!(!app.force_stop);
        assert_eq!(pressed(&mut app, KeyCode::Esc), Action::Interrupt);
    }

    /// Enter confirms the force-stop question only after a frame drew it, so a
    /// terminal too small to show the pop-up cannot stop jobs unseen.
    #[test]
    fn force_stop_confirm_waits_until_the_question_has_been_drawn() {
        let mut app = app();
        app.set_background_jobs(1);
        assert_eq!(pressed(&mut app, KeyCode::Esc), Action::None);
        assert!(app.force_stop, "an idle Esc asks to stop the running job");

        app.settle(crate::view::Settled {
            top: 0,
            bottom: 0,
            window: 0,
            follow: true,
            height: 0,
            command: None,
            frozen: None,
            unseen: 0,
            high: 0,
            force_stop_shown: false,
        });
        assert_eq!(
            pressed(&mut app, KeyCode::Enter),
            Action::None,
            "a question no frame showed cannot be confirmed"
        );
        assert!(app.force_stop, "the unseen question stays open");
        assert_eq!(app.input.text(), "", "Enter is not typed while it waits");

        app.settle(crate::view::Settled {
            top: 0,
            bottom: 0,
            window: 0,
            follow: true,
            height: 0,
            command: None,
            frozen: None,
            unseen: 0,
            high: 0,
            force_stop_shown: true,
        });
        assert_eq!(
            pressed(&mut app, KeyCode::Enter),
            Action::ForceStop,
            "once drawn, Enter stops the jobs"
        );
        assert!(!app.force_stop);
        assert!(!app.force_stop_shown);
    }

    /// Prompt adornments advance on every tick, including while the session is
    /// idle with background jobs, while the transcript's spinner and clocks only
    /// turn during a turn.
    #[test]
    fn prompt_adornments_turn_while_idle_and_the_transcript_waits_for_a_turn() {
        let mut app = app();
        let resting = app.ticks;
        let resting_adornments = app.adornment_ticks;
        app.spin();
        assert_eq!(app.ticks, resting, "an idle transcript rests");
        assert_eq!(
            app.adornment_ticks,
            resting_adornments + 1,
            "an idle surface still advances prompt adornments"
        );

        app.set_background_jobs(1);
        app.spin();
        assert_eq!(
            app.ticks, resting,
            "a running job does not turn the idle transcript"
        );
        assert_eq!(
            app.adornment_ticks,
            resting_adornments + 2,
            "the job's adornment spinner keeps moving while idle"
        );

        app.set_background_jobs(0);
        app.spin();
        assert_eq!(app.ticks, resting);
        assert_eq!(app.adornment_ticks, resting_adornments + 3);

        app.apply(turn_started("t1"));
        app.spin();
        assert_eq!(app.ticks, resting + 1, "a busy transcript turns");
        assert_eq!(app.adornment_ticks, resting_adornments + 4);
        app.set_background_jobs(1);
        app.spin();
        assert_eq!(app.ticks, resting + 2, "both turn while busy with jobs");
        assert_eq!(app.adornment_ticks, resting_adornments + 5);
    }

    /// When the last job settles while the question is up there is nothing left
    /// to stop, so the pop-up closes with the count.
    #[test]
    fn the_force_stop_popup_closes_when_the_last_job_settles() {
        let mut app = app();
        app.set_background_jobs(1);
        app.force_stop = true;
        app.set_background_jobs(0);
        assert!(!app.force_stop);
    }

    #[test]
    fn an_idle_spinner_turns_while_the_keychain_waits_only() {
        let mut app = app();
        let before = app.ticks;
        app.spin();
        assert_eq!(app.ticks, before, "an idle surface is still");

        app.plugin_status = Some("Waiting for OS Keychain...".to_owned());
        app.spin();
        assert_eq!(
            app.ticks,
            before.wrapping_add(1),
            "a plugin status turns the mark without a busy turn"
        );

        app.plugin_status = None;
        app.spin();
        assert_eq!(app.ticks, before.wrapping_add(1), "it settles when done");
    }

    /// What a frame drew of the answer reaches the box, so the keys scroll through
    /// the rows that were really there.
    #[test]
    fn a_frame_tells_the_box_how_much_it_drew() {
        let mut app = app();
        app.float("btw");
        app.landed(Ok("a long answer".to_owned()));
        // As a frame with room for ten of its thirty rows would have said.
        app.aside
            .as_ref()
            .expect("a box")
            .drew(crate::aside::Shown { rows: 30, page: 10 });

        key(&mut app, KeyCode::End);

        assert_eq!(app.aside.as_ref().expect("a box").top(), 20);
    }

    /// The box answers to the keymap, not to keys of its own: the key a person gave
    /// the close action closes it, and the one it replaced no longer does.
    #[test]
    fn a_key_a_person_gave_the_close_action_closes_the_floated_answer() {
        let mut app = keyed(r#"{ "aside": { "close": "q" } }"#);
        app.float("btw");

        assert_eq!(
            app.key(keyed_press(KeyCode::Enter, KeyModifiers::NONE)),
            Action::None
        );
        assert!(app.aside.is_some(), "Enter was moved off closing it");
        assert_eq!(
            app.key(keyed_press(KeyCode::Char('q'), KeyModifiers::NONE)),
            Action::None
        );
        assert!(app.aside.is_none(), "the moved key closes it");
        assert_eq!(app.input.text(), "", "and neither went to the field");

        app.float("btw");
        app.key(keyed_press(KeyCode::Esc, KeyModifiers::NONE));
        assert!(
            app.aside.is_none(),
            "the keys that cannot be moved still close it"
        );
    }

    /// A key given to the field, the transcript, or a picker is that place's: with
    /// the box up it is dropped, so the field is not typed into and the transcript
    /// is not scrolled through the box.
    #[test]
    fn a_key_the_field_or_the_transcript_has_does_not_reach_the_floated_answer() {
        let mut app = keyed(
            r#"{ "prompt": { "newline": "alt+n" },
                 "transcript": { "toggle_output": "ctrl+t" },
                 "picker": { "next": "n" } }"#,
        );
        app.input.insert("draft");
        app.float("btw");
        for event in [
            keyed_press(KeyCode::Char('n'), KeyModifiers::ALT),
            keyed_press(KeyCode::Char('t'), KeyModifiers::CONTROL),
            keyed_press(KeyCode::Char('n'), KeyModifiers::NONE),
            keyed_press(KeyCode::Char('o'), KeyModifiers::CONTROL),
            keyed_press(KeyCode::Backspace, KeyModifiers::NONE),
            keyed_press(KeyCode::Tab, KeyModifiers::NONE),
        ] {
            assert_eq!(app.key(event), Action::None, "{event:?}");
            assert!(app.aside.is_some(), "{event:?} does not close it");
            assert_eq!(
                app.input.text(),
                "draft",
                "{event:?} does not reach the field"
            );
        }
    }

    fn owner_question(id: &str, text: &str) -> StreamItem {
        owner_question_with(id, text, None, &[], false)
    }

    fn owner_question_with(
        id: &str,
        text: &str,
        title: Option<&str>,
        choices: &[&str],
        multiple: bool,
    ) -> StreamItem {
        owner_question_full(id, text, title, choices, multiple, false)
    }

    fn owner_question_full(
        id: &str,
        text: &str,
        title: Option<&str>,
        choices: &[&str],
        multiple: bool,
        allow_blank: bool,
    ) -> StreamItem {
        event(EventPayload::QuestionRequested {
            question_id: QuestionId::from(id.to_owned()),
            call_id: "call_q".into(),
            question: text.to_owned(),
            title: title.map(str::to_owned),
            choices: choices.iter().map(|choice| (*choice).to_owned()).collect(),
            multiple,
            allow_blank,
        })
    }

    fn question_resolved(id: &str, outcome: servo_agent_sdk::QuestionOutcome) -> StreamItem {
        event(EventPayload::QuestionResolved {
            question_id: QuestionId::from(id.to_owned()),
            outcome,
        })
    }

    fn question_answer(app: &App) -> &str {
        app.question.as_ref().expect("a question").answer.text()
    }

    /// Enter submits, Shift+Enter writes a new line, a remapped prompt newline
    /// does the same, and the explicit alternate submit still answers.
    #[test]
    fn a_question_submits_on_enter_and_takes_newlines_from_shift_enter() {
        let mut app = keyed(r#"{ "prompt": { "newline": "alt+j" } }"#);
        app.apply(owner_question_with(
            "q1",
            "What should the title be?",
            Some("Title"),
            &[],
            false,
        ));
        let open = app.question.as_ref().expect("open");
        assert_eq!(open.text, "What should the title be?");
        assert_eq!(open.title.as_deref(), Some("Title"));

        assert_eq!(
            app.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            Action::None
        );
        assert!(app.question.as_ref().expect("open").blank);

        app.key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));
        assert!(!app.question.as_ref().expect("open").blank);
        assert_eq!(
            app.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT)),
            Action::None
        );
        assert_eq!(question_answer(&app), "a\n");
        assert_eq!(
            app.key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::ALT)),
            Action::None
        );
        assert_eq!(question_answer(&app), "a\n\n");
        app.key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE));
        let action = app.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(matches!(
            action,
            Action::ResolveQuestion(id, QuestionReply::Answered(answer))
                if id == QuestionId::from("q1".to_owned()) && answer == "a\n\nb"
        ));
        assert!(app.question.is_none());

        app.apply(owner_question("q2", "Second?"));
        app.key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
        let action = app.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL));
        assert!(matches!(
            action,
            Action::ResolveQuestion(id, QuestionReply::Answered(answer))
                if id == QuestionId::from("q2".to_owned()) && answer == "x"
        ));
        assert!(app.question.is_none());
    }

    /// A single-select question moves its pointer, ignores editing keys and
    /// submits exactly the offered choice.
    #[test]
    fn a_single_choice_question_submits_the_picked_offered_choice() {
        let mut app = app();
        app.apply(owner_question_with(
            "q1",
            "Which checks?",
            None,
            &["Lint", "Tests"],
            false,
        ));
        app.paste("ignored");
        app.key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
        app.key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
        app.key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
        app.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT));
        assert_eq!(question_answer(&app), "");
        assert_eq!(app.question.as_ref().expect("open").pick, 0);

        app.key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(app.question.as_ref().expect("open").pick, 1);
        app.key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(app.question.as_ref().expect("open").pick, 0);
        app.key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(app.question.as_ref().expect("open").pick, 1);
        let action = app.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(matches!(
            action,
            Action::ResolveQuestion(id, QuestionReply::AnsweredChoices { choices, context })
                if id == QuestionId::from("q1".to_owned())
                    && choices == ["Tests".to_owned()]
                    && context.is_none()
        ));
        assert!(app.question.is_none());
    }

    /// A multi-select question needs at least one checked choice and answers
    /// in choice order regardless of the order they were checked.
    #[test]
    fn a_multi_select_question_requires_and_orders_its_selected_choices() {
        let mut app = app();
        app.apply(owner_question_with(
            "q1",
            "Which checks?",
            None,
            &["Lint", "Tests", "Docs"],
            true,
        ));
        assert_eq!(
            app.question.as_ref().expect("open").selected,
            [false, false, false]
        );
        assert_eq!(
            app.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            Action::None
        );
        assert!(app.question.as_ref().expect("open").blank);

        app.key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        app.key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        app.key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
        assert!(!app.question.as_ref().expect("open").blank);
        assert_eq!(
            app.question.as_ref().expect("open").selected,
            [false, false, true]
        );
        app.key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        app.key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        app.key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
        app.key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        app.key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
        assert_eq!(
            app.question.as_ref().expect("open").selected,
            [true, true, true]
        );
        app.key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
        assert_eq!(
            app.question.as_ref().expect("open").selected,
            [true, false, true]
        );
        let action = app.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(matches!(
            action,
            Action::ResolveQuestion(id, QuestionReply::AnsweredChoices { choices, context })
                if id == QuestionId::from("q1".to_owned())
                    && choices == ["Lint".to_owned(), "Docs".to_owned()]
                    && context.is_none()
        ));
        assert!(app.question.is_none());
    }

    /// Choice questions move with j and k, and Tab moves focus to an optional
    /// context field where typing, pasting, and Shift+Enter edit a note that
    /// travels with the selected choice.
    #[test]
    fn a_choice_question_moves_with_j_k_and_submits_optional_context() {
        let mut app = app();
        app.apply(owner_question_with(
            "q1",
            "Which checks?",
            None,
            &["Lint", "Tests"],
            false,
        ));
        app.key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
        assert_eq!(app.question.as_ref().expect("open").pick, 1);
        app.key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE));
        assert_eq!(app.question.as_ref().expect("open").pick, 0);
        app.key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
        app.key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert!(app.question.as_ref().expect("open").context_focused);
        app.key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
        app.key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE));
        assert_eq!(app.question.as_ref().expect("open").pick, 1);
        assert_eq!(app.question.as_ref().expect("open").context.text(), "jk");
        app.paste("\r\nnote");
        app.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT));
        app.key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
        let action = app.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(matches!(
            action,
            Action::ResolveQuestion(id, QuestionReply::AnsweredChoices { choices, context })
                if id == QuestionId::from("q1".to_owned())
                    && choices == ["Tests".to_owned()]
                    && context.as_deref() == Some("jk\nnote\nx")
        ));
        assert!(app.question.is_none());
    }

    /// Moving focus to the context field and typing there never clears the
    /// missing-selection alert, whitespace-only context is omitted, and BackTab
    /// returns to the choices.
    #[test]
    fn a_multi_select_question_keeps_its_alert_while_editing_context() {
        let mut app = app();
        app.apply(owner_question_with(
            "q1",
            "Which checks?",
            None,
            &["Lint", "Tests"],
            true,
        ));
        assert_eq!(
            app.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            Action::None
        );
        assert!(app.question.as_ref().expect("open").blank);
        app.key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        app.paste("   ");
        assert!(app.question.as_ref().expect("open").blank);
        assert_eq!(
            app.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            Action::None
        );
        assert!(app.question.as_ref().expect("open").blank);
        app.key(KeyEvent::new(KeyCode::BackTab, KeyModifiers::NONE));
        assert!(!app.question.as_ref().expect("open").context_focused);
        app.key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
        assert!(!app.question.as_ref().expect("open").blank);
        let action = app.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(matches!(
            action,
            Action::ResolveQuestion(id, QuestionReply::AnsweredChoices { choices, context })
                if id == QuestionId::from("q1".to_owned())
                    && choices == ["Lint".to_owned()]
                    && context.is_none()
        ));
    }

    /// A queued question keeps its title, choices, and multiplicity when it
    /// comes forward.
    #[test]
    fn a_queued_choice_question_restores_its_metadata() {
        let mut app = app();
        app.apply(owner_question_with(
            "q1",
            "First?",
            Some("First"),
            &["Yes", "No"],
            false,
        ));
        app.apply(owner_question_with(
            "q2",
            "Second?",
            Some("Second"),
            &["Lint", "Tests"],
            true,
        ));
        assert!(matches!(
            app.key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            Action::ResolveQuestion(id, QuestionReply::Declined)
                if id == QuestionId::from("q1".to_owned())
        ));
        let second = app.question.as_ref().expect("second");
        assert_eq!(second.id, QuestionId::from("q2".to_owned()));
        assert_eq!(second.title.as_deref(), Some("Second"));
        assert_eq!(second.choices, ["Lint".to_owned(), "Tests".to_owned()]);
        assert!(second.multiple);
        assert_eq!(second.pick, 0);
        assert_eq!(second.selected, [false, false]);
    }

    /// Whitespace alone is not an answer: the modal stays up and says so until
    /// editing clears the hint, and the prompt draft is never touched.
    #[test]
    fn a_blank_question_submit_is_refused_and_keeps_the_prompt_draft() {
        let mut app = app();
        app.input.insert("prompt draft");
        app.apply(owner_question("q1", "Name?"));
        for ch in [' ', '\t'] {
            app.key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        assert_eq!(
            app.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT)),
            Action::None
        );
        assert!(app.question.as_ref().expect("open").blank);
        assert_eq!(app.input.text(), "prompt draft");
        app.key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
        assert!(!app.question.as_ref().expect("open").blank);
        assert_eq!(question_answer(&app), " \tx");
    }

    #[test]
    fn a_question_that_allows_blank_submits_an_empty_answer() {
        let mut app = app();
        app.apply(owner_question_full(
            "q1",
            "Optional note?",
            None,
            &[],
            false,
            true,
        ));
        let action = app.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(matches!(
            action,
            Action::ResolveQuestion(id, QuestionReply::Answered(answer))
                if id == QuestionId::from("q1".to_owned()) && answer.is_empty()
        ));
        assert!(app.question.is_none());
    }

    /// Esc declines the front question and the next queued one takes its place
    /// with a fresh draft, in arrival order.
    #[test]
    fn declining_a_question_advances_the_queue_in_order() {
        let mut app = app();
        app.apply(owner_question("q1", "First?"));
        app.apply(owner_question("q2", "Second?"));
        app.key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));
        assert!(matches!(
            app.key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
            Action::ResolveQuestion(id, QuestionReply::Declined)
                if id == QuestionId::from("q1".to_owned())
        ));
        let second = app.question.as_ref().expect("second");
        assert_eq!(second.id, QuestionId::from("q2".to_owned()));
        assert_eq!(second.answer.text(), "");
    }

    /// A resolution from outside closes the modal it names and promotes what is
    /// waiting; an unknown id changes nothing.
    #[test]
    fn an_external_question_resolution_advances_the_queue() {
        let mut app = app();
        app.apply(owner_question("q1", "First?"));
        app.apply(owner_question("q2", "Second?"));
        assert!(!app.apply(question_resolved(
            "other",
            servo_agent_sdk::QuestionOutcome::Cancelled
        )));
        assert_eq!(
            app.question.as_ref().expect("open").id,
            QuestionId::from("q1".to_owned())
        );
        assert!(app.apply(question_resolved(
            "q1",
            servo_agent_sdk::QuestionOutcome::Cancelled
        )));
        assert_eq!(
            app.question.as_ref().expect("next").id,
            QuestionId::from("q2".to_owned())
        );
    }

    /// An approval is more urgent than a pending question: it hides the question
    /// without losing its draft, takes its own keys, and gives the draft back
    /// once resolved.
    #[test]
    fn an_approval_stands_in_front_of_a_question_and_restores_its_draft() {
        let mut app = app();
        app.apply(owner_question("q1", "Name?"));
        for ch in "draft".chars() {
            app.key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
        app.apply(asked(narrow()));
        read(&mut app);
        assert!(app.approval.is_some());
        let shown = crate::view::View::from(&app);
        assert!(shown.question.is_none(), "approval hides the question");
        assert!(!shown.hide_timers, "approval shows the timers again");
        app.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT));
        assert_eq!(question_answer(&app), "draft");
        let answer = app.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(matches!(answer, Action::Resolve(_, _)));
        assert!(app.approval.is_none());
        assert_eq!(question_answer(&app), "draft");
        let shown = crate::view::View::from(&app);
        assert!(shown.question.is_some());
        assert!(shown.hide_timers);
    }

    /// A startup question also stands in front of an owner question, so neither
    /// the question nor its timer suppression is shown until startup resolves.
    #[test]
    fn a_startup_question_stands_in_front_of_a_question_and_its_timers() {
        let mut app = app();
        app.apply(owner_question("q1", "Name?"));
        app.asking(StartupQuestion::new(
            "Project `/tmp/x` is not trusted.",
            "Trust this project?",
            vec!["Trust".to_owned(), "Decline".to_owned()],
        ));
        let shown = crate::view::View::from(&app);
        assert!(shown.startup.is_some());
        assert!(shown.question.is_none());
        assert!(!shown.hide_timers);
    }

    /// Replaying a log never pops up an old question, while its resolution also
    /// stays inert rather than changing live state.
    #[test]
    fn replaying_never_opens_a_question_modal() {
        let mut app = app();
        app.replay(
            [
                owner_question("q1", "Old?"),
                question_resolved("q1", servo_agent_sdk::QuestionOutcome::Cancelled),
            ],
            &[],
        );
        assert!(app.question.is_none());
        assert!(app.questions.is_empty());
    }

    /// Pasting into the question fills its answer and pasted controls are
    /// sanitized; the cursor and backspace edit the multiline draft.
    #[test]
    fn a_question_accepts_sanitized_multiline_paste_and_editing() {
        let mut app = app();
        app.apply(owner_question("q1", "Details?"));
        app.input.insert("prompt");
        app.paste("line one\r\nline two");
        let pasted = question_answer(&app).to_owned();
        assert_eq!(pasted, "line one\nline two");
        assert!(!pasted.contains('\r'));
        assert_eq!(app.input.text(), "prompt");
        app.key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
        assert_eq!(question_answer(&app).len(), pasted.len() - 1);
    }

    /// Ctrl+C interrupts a running turn without answering or closing the
    /// question; an idle surface ignores it rather than declining.
    #[test]
    fn ctrl_c_interrupts_a_busy_turn_without_answering_the_question() {
        let mut app = app();
        app.apply(owner_question("q1", "Still there?"));
        assert_eq!(
            app.key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
            Action::None
        );
        assert!(app.question.is_some());
        app.status = Status::Working;
        assert_eq!(
            app.key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
            Action::Interrupt
        );
        assert!(app.question.is_some());
    }
}
