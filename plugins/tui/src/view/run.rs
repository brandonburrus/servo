//! `servo run`'s output on a terminal: the transcript, written down the window it was
//! started in.
//!
//! What is over is written once and stays in the terminal's own history. What still goes on
//! is below it, and is taken back and written again as it moves. A line that has left the
//! window can be taken back no more, so what goes on never takes more rows than the window
//! has: a long reply shows its newest rows until it is whole.
//!
//! Nothing here can be opened later, so work is never folded, and a failed command shows
//! the end of its output rather than the first line of it.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::io::Write;
use std::time::Instant;

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use servo_agent_plugin_sdk::palette::Palette;
use servo_agent_plugin_sdk::{
    CallId, CommandLevel, Event, EventPayload, MsgId, StreamItem, ThinkingVerbosity,
    TransientPayload,
};

use super::{
    BLOCK_GAP, HINT, Ink, MARK, Showing, ThoughtStream, ansi, block_lines_stream, cells, clip,
    elapsed, finished, labeled_lines, lead, printed_rows, prompt_lines, ran_rows, runs, spinner,
    tool_title, turning, wrap_styled,
};
use crate::app::{Block, Conversation, ToolState};
use crate::cells;
use crate::links;
use crate::markdown::MarkdownCache;

/// The most of a failed command's output that is shown.
const FAILED_LINES: usize = 10;

/// The most rows of a command and of its output while it runs.
const RUNNING_ROWS: usize = 10;

/// The size of a terminal that does not say.
const UNKNOWN: (u16, u16) = (80, 24);

/// How a run is drawn.
#[derive(Clone, Debug)]
pub struct RunLook {
    /// The colors.
    pub palette: Palette,
    /// What a command shows.
    pub commands: CommandLevel,
    /// What a thought shows while the model has it.
    pub thinking: ThinkingVerbosity,
    /// Whether to leave out output, thoughts, notes, and how the turn went.
    pub quiet: bool,
    /// The most columns to use.
    pub max_width: Option<u16>,
}

/// Where the parts of a run go. A part without a terminal is not drawn here.
pub struct RunStreams {
    /// All but the answer.
    pub work: Option<Box<dyn Write + Send>>,
    /// The model's words.
    pub answer: Option<Box<dyn Write + Send>>,
    /// The columns and rows of the terminal, if it says.
    pub size: Box<dyn Fn() -> Option<(u16, u16)> + Send>,
}

impl RunStreams {
    /// Streams on the terminal of this process.
    #[must_use]
    pub fn new(work: Option<Box<dyn Write + Send>>, answer: Option<Box<dyn Write + Send>>) -> Self {
        Self {
            work,
            answer,
            size: Box::new(|| crossterm::terminal::size().ok()),
        }
    }
}

impl std::fmt::Debug for RunStreams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RunStreams")
            .field("work", &self.work.is_some())
            .field("answer", &self.answer.is_some())
            .finish_non_exhaustive()
    }
}

/// Which stream a row is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum To {
    Work,
    Answer,
}

/// What was written last, which decides whether a blank row comes next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Last {
    Nothing,
    Tool,
    /// Something the command line said, which the next thing it says goes on with.
    Said,
    Other,
}

/// Rows that belong together, and where they go.
struct Piece {
    to: To,
    tool: bool,
    rows: Vec<Line<'static>>,
}

/// A run being drawn.
pub struct RunOutput {
    look: RunLook,
    ink: Ink,
    streams: RunStreams,
    conversation: Conversation,
    /// The first block that is not written for good.
    next: usize,
    /// Whether the task was seen. It is on the line the person typed, so it is not drawn.
    asked: bool,
    /// Whether the cost of the turn that just ended is known, or will not be.
    told: bool,
    /// What each command printed, until its block is written.
    printed: HashMap<CallId, String>,
    last: Last,
    /// The widths of the rows on screen that will be taken back.
    live: Vec<usize>,
    ticks: u64,
    thought: ThoughtStream,
    markdown: MarkdownCache,
}

impl std::fmt::Debug for RunOutput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RunOutput")
            .field("look", &self.look)
            .field("next", &self.next)
            .finish_non_exhaustive()
    }
}

impl RunOutput {
    /// Nothing drawn yet.
    #[must_use]
    pub fn new(look: RunLook, streams: RunStreams) -> Self {
        let mut ink = Ink::new(&look.palette);
        // No page is painted under a stream, so its words are the terminal's own ink.
        ink.prose = Style::new();
        ink.chrome.prose = Style::new();
        ink.band = Style::new();
        ink.page = None;
        Self {
            look,
            ink,
            streams,
            conversation: Conversation::new(String::new()),
            next: 0,
            asked: false,
            told: false,
            printed: HashMap::new(),
            last: Last::Nothing,
            live: Vec::new(),
            ticks: 0,
            thought: ThoughtStream::default(),
            markdown: MarkdownCache::default(),
        }
    }

    /// Whether the work of the run is drawn here, rather than its answer alone.
    #[must_use]
    pub fn draws_work(&self) -> bool {
        self.streams.work.is_some()
    }

    /// Whether the answer is drawn here.
    #[must_use]
    pub fn draws_answer(&self) -> bool {
        self.streams.answer.is_some()
    }

    /// Whether something on screen moves by itself.
    #[must_use]
    pub fn moves(&self) -> bool {
        self.conversation.status.busy()
    }

    /// Take in what happened. Says whether it is drawn here, now or later. What is not is
    /// the caller's to put in words, with [`RunOutput::say`].
    pub fn event(&mut self, event: &Event) -> bool {
        let mut event = event.clone();
        match &mut event.payload {
            // The words come from the command line. What the model was saying is over.
            EventPayload::ModelError { .. } => {
                self.conversation.drop_composing();
                self.conversation.finish_reply();
                return false;
            }
            EventPayload::UserMessage { .. } | EventPayload::OutsideMessage { .. }
                if !self.asked =>
            {
                self.asked = true;
                self.write_finished(false);
                self.fold(event);
                self.next = self.conversation.blocks.end();
                return true;
            }
            EventPayload::ToolFinished {
                call_id, outcome, ..
            } => {
                // Some endpoints begin at the same id again with every request.
                if self.printed.contains_key(call_id) {
                    self.write_finished(false);
                }
                self.printed
                    .insert(call_id.clone(), outcome.output_inline.clone());
            }
            // Why a turn was stopped is the caller's to say.
            EventPayload::TurnFinished { stopped_by, .. } => {
                *stopped_by = None;
                self.told = false;
            }
            EventPayload::ToolVetoed { .. } => {
                // The refusal takes the place of the call that was being written.
                self.conversation.drop_composing();
                self.conversation.finish_reply();
                let from = self.conversation.blocks.end();
                self.fold(event);
                self.refused(from);
                return true;
            }
            EventPayload::TurnStarted { .. }
            | EventPayload::UserMessage { .. }
            | EventPayload::OutsideMessage { .. }
            | EventPayload::DeveloperMessage { .. }
            | EventPayload::HookContext { .. }
            | EventPayload::QuestionAnswered { .. }
            | EventPayload::Notice { .. }
            | EventPayload::ModelResponse { .. }
            | EventPayload::ModelRetry { .. }
            | EventPayload::ToolStarted { .. }
            | EventPayload::CommandInvoked { .. }
            | EventPayload::CommandFinished { .. }
            | EventPayload::AgentQueued { .. }
            | EventPayload::AgentEnded { .. }
            | EventPayload::AgentReport { .. }
            | EventPayload::Transient(
                TransientPayload::ModelDelta { .. }
                | TransientPayload::ToolOutput { .. }
                | TransientPayload::Progress { .. },
            ) => {}
            _ => return false,
        }
        self.fold(event);
        true
    }

    fn fold(&mut self, event: Event) {
        self.conversation.apply(StreamItem::Event {
            event: Box::new(event),
            queued_at_unix_us: None,
        });
    }

    /// Say a refusal without the advice that only holds in the terminal surface.
    fn refused(&mut self, from: usize) {
        let last = self.conversation.blocks.all().last_number();
        let Some(last) = last.filter(|&last| last >= from) else {
            return;
        };
        if !matches!(
            self.conversation.blocks.get(last),
            Some(Block::Failure { .. })
        ) {
            return;
        }
        if let Some(Block::Failure { problem, .. }) = self.conversation.remove_block(last)
            && !self.look.quiet
        {
            self.say(&format!("Error: {problem}"));
        }
    }

    /// What each message of the session cost, once the turn is over.
    pub fn cost(&mut self, messages: BTreeMap<MsgId, u64>) {
        self.conversation.turns_cost(messages);
        self.told = true;
    }

    /// Write something the command line says, above what still goes on. `Error:`, `warning:`
    /// and `Hint:` take the marks they have in the transcript.
    pub fn say(&mut self, text: &str) {
        if self.streams.work.is_none() {
            return;
        }
        self.write_finished(false);
        let safe = servo_agent_plugin_sdk::display_safe(text).into_owned();
        for line in safe.lines() {
            let width = self.width();
            let mut rows = Vec::new();
            let ink = self.ink;
            let mut goes_on = self.last == Last::Said;
            if let Some(problem) = line.strip_prefix("Error: ") {
                goes_on = false;
                labeled_lines(&mut rows, super::FAULT, "Error", problem, ink.alert, width);
            } else if let Some(warning) = line.strip_prefix("warning: ") {
                goes_on = false;
                labeled_lines(&mut rows, super::FAULT, "Warning", warning, ink.warn, width);
            } else if let Some(hint) = line.strip_prefix("Hint: ") {
                labeled_lines(&mut rows, HINT, "Hint", hint, ink.dim, width);
            } else {
                let note = line.strip_prefix("servo: ");
                goes_on &= note.is_none();
                let room = width.saturating_sub(MARK).max(1);
                let wrapped = prompt_lines(note.unwrap_or(line).trim_start(), room);
                for (at, row) in wrapped.into_iter().enumerate() {
                    let mut spans = match at == 0 && !goes_on {
                        true => lead(HINT, ink.dim),
                        false => vec![Span::raw(" ".repeat(MARK))],
                    };
                    let style = if goes_on { ink.prose } else { ink.dim };
                    spans.push(Span::styled(row, style));
                    rows.push(Line::from(spans));
                }
            }
            if !goes_on {
                self.gap();
            }
            self.write(To::Work, &rows);
            self.last = Last::Said;
        }
    }

    /// Move the clocks and marks of what goes on.
    pub fn tick(&mut self) {
        self.ticks = self.ticks.wrapping_add(1);
        self.conversation.clock();
        let now = Instant::now();
        if let Some(since) = self.conversation.thinking {
            self.conversation.tick_thought(now.duration_since(since));
        }
        self.conversation.tick_calls(now, true);
    }

    /// Write what is over since the last time, and what goes on below it.
    pub fn draw(&mut self) {
        // A terminal that knows these shows the change at once, and any other ignores them.
        self.put(None, "\x1b[?2026h");
        self.write_finished(false);
        self.write_live();
        self.put(None, "\x1b[?2026l");
        self.flush();
    }

    /// Write all there is and leave nothing on screen to take back.
    pub fn end(&mut self) {
        self.write_finished(true);
        self.flush();
    }

    /// The same between two turns. A turn that runs is only drawn as far as it is.
    pub fn settle(&mut self) {
        match self.moves() {
            true => self.draw(),
            false => self.end(),
        }
    }

    /// Whether the block at `at` will not change any more.
    fn is_over(&self, at: usize) -> bool {
        match self.conversation.blocks.get(at) {
            Some(Block::Tool(tool)) => finished(tool),
            Some(Block::Reply { running, .. }) => !*running && self.conversation.reply != Some(at),
            Some(Block::Turn(_)) => self.told,
            _ => true,
        }
    }

    /// Write the blocks that are over, up to the first that is not, or every one with `all`.
    fn write_finished(&mut self, all: bool) {
        self.take_back();
        while self.next < self.conversation.blocks.end() && (all || self.is_over(self.next)) {
            // The live region had its own look at this block, with a cache of what grew.
            for piece in self.pieces(self.next, true) {
                self.write_piece(&piece);
            }
            if let Some(Block::Tool(tool)) = self.conversation.blocks.get(self.next) {
                self.printed.remove(&tool.call_id);
            }
            self.next += 1;
        }
    }

    fn write_piece(&mut self, piece: &Piece) {
        if piece.rows.is_empty() {
            return;
        }
        if !self.adjoins(self.last, piece) {
            self.gap();
        }
        self.write(piece.to, &piece.rows);
        self.last = after(piece);
    }

    /// Whether `piece` stands right under what was written `last`, as commands do in a list
    /// of descriptions.
    fn adjoins(&self, last: Last, piece: &Piece) -> bool {
        self.look.commands == CommandLevel::Description && piece.tool && last == Last::Tool
    }

    /// The blank row between two things. An answer that has the terminal to itself starts
    /// without one.
    fn gap(&mut self) {
        let to = match self.streams.work {
            Some(_) => To::Work,
            None if self.last == Last::Nothing => return,
            None => To::Answer,
        };
        self.write(to, &vec![Line::default(); BLOCK_GAP]);
    }

    /// The columns there are to draw in. The last one stays free, since a terminal wraps a
    /// row that fills it.
    fn width(&self) -> usize {
        let (columns, _) = self.size();
        let room = columns.saturating_sub(1).max(1);
        usize::from(self.look.max_width.map_or(room, |most| room.min(most)))
    }

    fn size(&self) -> (u16, u16) {
        (self.streams.size)()
            .filter(|(columns, rows)| *columns > 0 && *rows > 0)
            .unwrap_or(UNKNOWN)
    }

    /// The rows of the block at `at`. One that is `over` is drawn for good.
    fn pieces(&mut self, at: usize, over: bool) -> Vec<Piece> {
        let width = self.width();
        let work = self.streams.work.is_some();
        let answer = self.streams.answer.is_some();
        let (quiet, commands, ink) = (self.look.quiet, self.look.commands, self.ink);
        let Some(block) = self.conversation.blocks.get(at) else {
            return Vec::new();
        };
        let mut pieces = Vec::new();
        match block {
            Block::Tool(_) if !work => {}
            Block::Tool(tool) if matches!(tool.state, ToolState::Composing) && (over || quiet) => {}
            Block::Tool(tool) => {
                let mut rows = Vec::new();
                // What a skill or a memory command did is one row in words.
                let failed = matches!(tool.state, ToolState::Failed | ToolState::Stopped);
                let worded =
                    !failed && (tool.skill_load().is_some() || tool.memory_sentence().is_some());
                if worded {
                    self.thought_free_lines(&mut rows, at, width);
                } else {
                    tool_title(&mut rows, tool, width, ink, false);
                    ran_rows(&mut rows, tool, width, ink, commands, RUNNING_ROWS);
                    let shown = match commands {
                        _ if quiet => None,
                        CommandLevel::Output => Some(usize::MAX),
                        _ => failed.then_some(FAILED_LINES),
                    };
                    match (finished(tool), shown) {
                        (true, Some(most)) => {
                            let printed = self.printed.get(&tool.call_id);
                            let printed = printed.map_or(tool.output.as_str(), String::as_str);
                            let style = match tool.state {
                                ToolState::Failed if !ink.plain => {
                                    ink.alert.add_modifier(Modifier::DIM)
                                }
                                _ => ink.dim,
                            };
                            let indent = match tool.shows_command(commands) {
                                true => MARK + 2,
                                false => MARK,
                            };
                            let total = tool.output_lines.unwrap_or(0) as usize;
                            rows.append(&mut printed_end(
                                printed,
                                total,
                                most,
                                (width, indent),
                                style,
                                ink,
                            ));
                        }
                        (false, _) if !quiet => {
                            printed_rows(&mut rows, tool, width, ink, commands, RUNNING_ROWS);
                        }
                        _ => {}
                    }
                }
                pieces.push(Piece {
                    to: To::Work,
                    tool: true,
                    rows,
                });
            }
            Block::Reply {
                text,
                reasoning,
                running,
                thought,
                thinking,
            } => {
                let part = |text: &str, reasoning: &str, thought, thinking| Block::Reply {
                    text: text.to_owned(),
                    reasoning: reasoning.to_owned(),
                    running: *running && !over,
                    thought,
                    thinking,
                };
                let aside = part("", reasoning, *thought, *thinking && !over);
                let words = part(text, "", None, false);
                if work && !quiet {
                    pieces.push(Piece {
                        to: To::Work,
                        tool: false,
                        rows: self.lines(&aside, width),
                    });
                }
                if answer {
                    pieces.push(Piece {
                        to: To::Answer,
                        tool: false,
                        rows: self.lines(&words, width),
                    });
                }
            }
            _ if quiet || !work => {}
            _ => {
                let mut rows = Vec::new();
                self.thought_free_lines(&mut rows, at, width);
                pieces.push(Piece {
                    to: To::Work,
                    tool: false,
                    rows,
                });
            }
        }
        pieces
    }

    /// How a block is drawn here, where nothing is opened or withheld.
    fn showing(&self, width: usize) -> Showing {
        Showing {
            width,
            ink: self.ink,
            commands: self.look.commands,
            live: RUNNING_ROWS,
            expanded: false,
            suppress_thought: false,
            hide_timers: false,
            thinking: self.look.thinking,
        }
    }

    /// The rows of a block that has no thought and no reply in it.
    fn thought_free_lines(&self, rows: &mut Vec<Line<'static>>, at: usize, width: usize) {
        if let Some(block) = self.conversation.blocks.get(at) {
            block_lines_stream(
                rows,
                block,
                self.showing(width),
                &mut ThoughtStream::default(),
                &mut MarkdownCache::default(),
            );
        }
    }

    fn lines(&mut self, block: &Block, width: usize) -> Vec<Line<'static>> {
        let mut rows = Vec::new();
        block_lines_stream(
            &mut rows,
            block,
            self.showing(width),
            &mut self.thought,
            &mut self.markdown,
        );
        rows
    }

    /// Write what goes on, as far as the window has room for it.
    fn write_live(&mut self) {
        let mut rows: Vec<Line<'static>> = Vec::new();
        let mut last = self.last;
        for at in self.next..self.conversation.blocks.end() {
            for mut piece in self.pieces(at, false) {
                if piece.rows.is_empty() {
                    continue;
                }
                let lone = self.streams.work.is_none() && last == Last::Nothing;
                if !lone && !self.adjoins(last, &piece) {
                    rows.push(Line::default());
                }
                if let Some(row) = piece.rows.iter_mut().find(|row| turning(row))
                    && piece.to == To::Answer
                    && let Some(mark) = row.spans.get_mut(1)
                    && matches!(
                        self.conversation.blocks.get(at),
                        Some(Block::Reply { running: true, .. })
                    )
                {
                    mark.content = spinner(self.ticks as u8).to_string().into();
                }
                last = after(&piece);
                rows.append(&mut piece.rows);
            }
        }
        if let Some(row) = self.activity() {
            rows.push(Line::default());
            rows.push(row);
        }
        let (_, height) = self.size();
        // The cursor waits on the row under them.
        let most = usize::from(height).saturating_sub(1).max(1);
        let rows = &rows[rows.len().saturating_sub(most)..];
        if rows.is_empty() {
            return;
        }
        let to = match self.streams.work {
            Some(_) => To::Work,
            None => To::Answer,
        };
        self.write(to, rows);
        self.live = rows.iter().map(Line::width).collect();
    }

    /// The row at the bottom: what the turn is doing and for how long.
    fn activity(&self) -> Option<Line<'static>> {
        if self.look.quiet || self.streams.work.is_none() {
            return None;
        }
        let status = &self.conversation.status;
        let doing = status.activity()?;
        let width = self.width();
        let clock = self.conversation.turn_ms.map(elapsed).unwrap_or_default();
        let mut spans = lead(spinner(self.ticks as u8), self.ink.accent);
        let room = width.saturating_sub(MARK + cells(&clock) + 2);
        let doing = clip(&doing, room).to_owned();
        let left = room.saturating_sub(cells(&doing));
        spans.push(Span::styled(doing, self.ink.dim));
        if let Some(reason) = status.reason() {
            let reason = clip(&format!(": {reason}"), left).to_owned();
            spans.push(Span::styled(reason, self.ink.warn));
        }
        let used: usize = spans.iter().map(Span::width).sum();
        let between = width.saturating_sub(used + cells(&clock));
        spans.push(Span::raw(" ".repeat(between)));
        spans.push(Span::styled(clock, self.ink.dim));
        Some(Line::from(spans))
    }

    /// Take what went on off the screen. A window that got narrower since has wrapped it.
    fn take_back(&mut self) {
        if self.live.is_empty() {
            return;
        }
        let columns = usize::from(self.size().0);
        let rows: usize = std::mem::take(&mut self.live)
            .into_iter()
            .map(|width| width.div_ceil(columns).max(1))
            .sum();
        self.put(None, &format!("\r\x1b[{rows}A\x1b[J"));
    }

    fn write(&mut self, to: To, rows: &[Line<'static>]) {
        let mut text = String::new();
        for row in rows {
            escaped(&mut text, row);
            text.push('\n');
        }
        self.put(Some(to), &text);
    }

    /// Write `text` to a stream, or to the one that has what is taken back. A stream that is
    /// gone is nobody's to hear of: the log has it all.
    fn put(&mut self, to: Option<To>, text: &str) {
        // Both are one screen, so the other's rows have to be on it first.
        let RunStreams { work, answer, .. } = &mut self.streams;
        let (stream, other) = match (to, work, answer) {
            (Some(To::Answer), work, answer) => (answer, work),
            (None, None, answer) => (answer, &mut None),
            (_, work, answer) => (work, answer),
        };
        if let Some(other) = other {
            let _ = other.flush();
        }
        if let Some(stream) = stream {
            let _ = stream.write_all(text.as_bytes());
            let _ = stream.flush();
        }
    }

    fn flush(&mut self) {
        let streams = [&mut self.streams.work, &mut self.streams.answer];
        for stream in streams.into_iter().flatten() {
            let _ = stream.flush();
        }
    }
}

fn after(piece: &Piece) -> Last {
    match piece.tool {
        true => Last::Tool,
        false => Last::Other,
    }
}

/// The last `most` lines of what a command printed, and how many came before them. `total`
/// is how many it printed in all, of which `printed` may have only some.
fn printed_end(
    printed: &str,
    total: usize,
    most: usize,
    (width, indent): (usize, usize),
    style: Style,
    ink: Ink,
) -> Vec<Line<'static>> {
    let mut rows = Vec::new();
    let lines: Vec<&str> = printed.trim_end().lines().collect();
    let skipped = lines.len().saturating_sub(most);
    let pad = || Span::raw(" ".repeat(indent));
    let mut painter = ansi::Painter::new(style, ink.plain);
    if skipped > 0 {
        let hidden = total.max(lines.len()) - most;
        let s = if hidden == 1 { "" } else { "s" };
        let text = format!("… {hidden} more line{s} above");
        rows.push(Line::from(vec![pad(), Span::styled(text, ink.dim)]));
    }
    for (at, line) in lines.into_iter().enumerate() {
        // Read even when it is not shown, since a color can start there.
        let cells = painter.paint(line);
        if at < skipped {
            continue;
        }
        for row in wrap_styled(&cells, width.saturating_sub(indent).max(1)) {
            let mut spans = vec![pad()];
            spans.extend(runs(&row));
            rows.push(Line::from(spans));
        }
    }
    rows
}

/// Add `row` to `out` as a terminal reads it, with nothing after its last word.
fn escaped(out: &mut String, row: &Line<'static>) {
    let words = row
        .spans
        .iter()
        .rposition(|span| !span.content.trim_end().is_empty() || span.style.bg.is_some());
    let Some(last) = words else {
        return;
    };
    for (at, span) in row.spans[..=last].iter().enumerate() {
        let style = row.style.patch(span.style);
        let text = match at == last && style.bg.is_none() {
            true => span.content.trim_end(),
            false => &span.content,
        };
        // The last step before the bytes reach the terminal, so nothing it would act
        // on gets there, whatever laid the row out.
        let text = &*cells::drawn(text);
        if text.is_empty() {
            continue;
        }
        let link = links::target_of(style.underline_color);
        if let Some((id, target)) = &link {
            let _ = write!(out, "\x1b]8;id={id};{target}\x1b\\");
        }
        let codes = codes(style);
        match codes.is_empty() {
            true => out.push_str(text),
            false => {
                let _ = write!(out, "\x1b[{codes}m{text}\x1b[0m");
            }
        }
        if link.is_some() {
            out.push_str("\x1b]8;;\x1b\\");
        }
    }
}

/// The numbers that turn `style` on.
fn codes(style: Style) -> String {
    let mut codes: Vec<String> = [
        (Modifier::BOLD, "1"),
        (Modifier::DIM, "2"),
        (Modifier::ITALIC, "3"),
        (Modifier::UNDERLINED, "4"),
        (Modifier::REVERSED, "7"),
        (Modifier::CROSSED_OUT, "9"),
    ]
    .into_iter()
    .filter(|(modifier, _)| style.add_modifier.contains(*modifier))
    .map(|(_, code)| code.to_owned())
    .collect();
    codes.extend(style.fg.and_then(|color| code(color, 0)));
    codes.extend(style.bg.and_then(|color| code(color, 10)));
    codes.join(";")
}

/// The number of a color, `more` than the one of the same color for text.
fn code(color: Color, more: u8) -> Option<String> {
    let slot = match color {
        Color::Rgb(r, g, b) => return Some(format!("{};2;{r};{g};{b}", 38 + more)),
        Color::Indexed(index) => return Some(format!("{};5;{index}", 38 + more)),
        Color::Reset => return None,
        Color::Black => 30,
        Color::Red => 31,
        Color::Green => 32,
        Color::Yellow => 33,
        Color::Blue => 34,
        Color::Magenta => 35,
        Color::Cyan => 36,
        Color::Gray => 37,
        Color::DarkGray => 90,
        Color::LightRed => 91,
        Color::LightGreen => 92,
        Color::LightYellow => 93,
        Color::LightBlue => 94,
        Color::LightMagenta => 95,
        Color::LightCyan => 96,
        Color::White => 97,
    };
    Some((slot + more).to_string())
}

#[cfg(test)]
mod tests;
