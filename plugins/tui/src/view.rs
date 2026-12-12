//! Drawing the transcript, the prompt, and the status line.
//!
//! Layout is three rows of interest: the transcript takes what is left after the
//! prompt and one status line, and the transcript is read from its newest line
//! upwards so a reply that outgrows the screen shows its end rather than its start.

use std::cell::RefCell;

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::app::{App, Block, Status, Tool, ToolState};
use servo_protocol::Usage;

use crate::markdown;

/// How many rows the prompt may grow to before it is scrolled.
const PROMPT_ROWS: usize = 4;

/// What the view draws, borrowed so a test can build one without a session.
pub(crate) struct View<'a> {
    pub(crate) blocks: &'a [Block],
    pub(crate) prompt: &'a str,
    /// Where the cursor sits in the prompt, in bytes.
    pub(crate) cursor: usize,
    pub(crate) model: &'a str,
    pub(crate) usage: Option<Usage>,
    pub(crate) session: String,
    pub(crate) status: &'a Status,
    /// The first row of the transcript to show, once it is scrolled up.
    pub(crate) scroll: usize,
    /// Whether the transcript follows its newest row.
    pub(crate) follow: bool,
    pub(crate) queue: Option<String>,
    /// What the transcript drew last, when the surface keeps one.
    pub(crate) cache: Option<&'a RefCell<Rendered>>,
    /// The first block whose lines are no longer the ones the cache holds.
    pub(crate) dirty: usize,
}

impl<'a> From<&'a App> for View<'a> {
    fn from(app: &'a App) -> Self {
        Self {
            blocks: &app.blocks,
            prompt: app.input.text(),
            cursor: app.input.cursor(),
            model: &app.model,
            session: app.session.id().to_string(),
            status: &app.status,
            usage: app.usage,
            scroll: app.scroll,
            follow: app.follow,
            queue: app.queue_text(),
            cache: Some(&app.rendered),
            dirty: app.dirty,
        }
    }
}

/// Where a draw left the transcript.
///
/// The draw is the only place that knows how tall the transcript is, so the row
/// it settled on is handed back: without it a page key would count from a row
/// that is not on the screen, and a reader at the bottom would never start
/// following again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Settled {
    /// The first row the view showed.
    pub(crate) top: usize,
    /// Whether the view was at the bottom, and so follows what arrives.
    pub(crate) follow: bool,
}

pub(crate) fn draw(frame: &mut Frame<'_>, view: &View<'_>) -> Settled {
    let area = frame.area();
    let prompt_rows = prompt_rows(view.prompt, area.width as usize);
    let layout = Layout::vertical([
        Constraint::Min(3),
        Constraint::Length(prompt_rows as u16),
        Constraint::Length(1),
    ])
    .split(area);

    let settled = draw_transcript(frame, layout[0], view);
    draw_prompt(frame, layout[1], view, prompt_rows);
    draw_status(frame, layout[2], view);
    settled
}

fn draw_transcript(frame: &mut Frame<'_>, area: Rect, view: &View<'_>) -> Settled {
    let width = area.width.saturating_sub(2).max(1) as usize;
    let height = area.height as usize;
    // Built again from the first block that changed: an idle screen redraws on
    // every tick, and parsing and highlighting every reply in the log to show
    // rows that are already known is what a long session cannot afford.
    let scratch;
    let cache = match view.cache {
        Some(cache) => cache,
        None => {
            scratch = RefCell::new(Rendered::default());
            &scratch
        }
    };
    let mut rendered = cache.borrow_mut();
    let blocks = rendered.lines(view.blocks, width, view.dirty);
    let total: usize = blocks.iter().map(Vec::len).sum();
    let bottom = total.saturating_sub(height);
    let (top, follow) = if view.follow {
        (bottom, true)
    } else {
        let top = view.scroll.min(bottom);
        // Paging down to the end is how the view starts following again.
        (top, top >= bottom)
    };
    let end = (top + height).min(total);
    let mut visible: Vec<Line<'static>> = Vec::with_capacity(end - top);
    let mut at = 0;
    for block in blocks {
        let block_end = at + block.len();
        if block_end <= top {
            at = block_end;
            continue;
        }
        if at >= end {
            break;
        }
        let from = top.saturating_sub(at);
        let to = block.len().min(end - at);
        visible.extend(block[from..to].iter().cloned());
        at = block_end;
    }
    drop(rendered);
    frame.render_widget(Paragraph::new(visible), area);
    Settled { top, follow }
}

/// The transcript as it was last drawn, block by block.
///
/// Kept by the surface rather than by the view, so a frame that changes nothing
/// reuses every line of it, and a frame that changes one block — the reply being
/// streamed, which is the only block that changes while a turn runs — builds that
/// block again and keeps the rest.
#[derive(Default)]
pub(crate) struct Rendered {
    width: usize,
    blocks: Vec<Vec<Line<'static>>>,
}

impl Rendered {
    /// The lines for `blocks` at `width`, with everything from `dirty` on built.
    fn lines(&mut self, blocks: &[Block], width: usize, dirty: usize) -> &[Vec<Line<'static>>] {
        if self.width != width {
            self.blocks.clear();
            self.width = width;
        }
        // A transcript that lost a block cannot be kept: every row after the one
        // that went moved.
        let from = if self.blocks.len() > blocks.len() {
            0
        } else {
            dirty.min(self.blocks.len()).min(blocks.len())
        };
        self.blocks.truncate(from);
        for block in &blocks[from..] {
            let mut lines = Vec::new();
            block_lines(&mut lines, block, width);
            self.blocks.push(lines);
        }
        &self.blocks
    }
}

fn draw_prompt(frame: &mut Frame<'_>, area: Rect, view: &View<'_>, rows: usize) {
    let width = area.width.saturating_sub(2).max(1) as usize;
    let lines = prompt_lines(view.prompt, width);
    let (row, column) = prompt_cursor(view.prompt, view.cursor, width);
    let first = row.saturating_sub(rows.saturating_sub(1));
    let visible: Vec<Line<'static>> = lines
        .into_iter()
        .skip(first)
        .take(rows)
        .enumerate()
        .map(|(index, text)| {
            let marker = if first + index == 0 { "› " } else { "  " };
            Line::from(vec![
                Span::styled(marker, Style::new().fg(Color::Cyan)),
                Span::raw(text),
            ])
        })
        .collect();
    frame.render_widget(Paragraph::new(visible), area);
    // The prompt takes keys whatever the session is doing — a line typed over a
    // running turn joins the queue — so the cursor sits in it the whole time.
    let x = area.x + 2 + column as u16;
    let y = area.y + (row.saturating_sub(first)) as u16;
    frame.set_cursor_position((
        x.min(area.right().saturating_sub(1)),
        y.min(area.bottom().saturating_sub(1)),
    ));
}

/// What the last reply cost, in the two numbers that move.
fn tokens(usage: Usage) -> String {
    format!(
        "{} in · {} out",
        count(usage.input_tokens),
        count(usage.output_tokens)
    )
}

/// A token count as it reads at a glance: `820`, `1.2k`, `34.5k`.
fn count(tokens: u64) -> String {
    if tokens < 1_000 {
        return tokens.to_string();
    }
    let thousands = tokens as f64 / 1_000.0;
    if thousands < 100.0 {
        format!("{thousands:.1}k")
    } else {
        format!("{:.0}k", thousands)
    }
}

/// How long a command ran, in the unit a person would say it in.
fn elapsed(ms: u64) -> String {
    if ms < 1_000 {
        format!("{ms}ms")
    } else if ms < 60_000 {
        format!("{:.1}s", ms as f64 / 1_000.0)
    } else {
        format!("{}m {:02}s", ms / 60_000, ms % 60_000 / 1_000)
    }
}

/// How few cells the model may be cut down to before the counts go without.
const MODEL_FLOOR: usize = 8;

/// How much of the row the state keeps, whatever else is on it.
const STATE_FLOOR: usize = 24;

fn draw_status(frame: &mut Frame<'_>, area: Rect, view: &View<'_>) {
    let dim = Style::new().add_modifier(Modifier::DIM);
    // The whole id, never a prefix: the first characters of a ULID are the
    // milliseconds it was made in, so two sessions started in the same second
    // share them and the prefix none of them owns resolves to both. A label that
    // could not be typed to resume anything is worth less than the state and the
    // counts it would crowd out, so it is drawn whole or not at all — the row it
    // does not fit on still ends with the id in the resume line, in full.
    let width = area.width as usize;
    let label = format!("session {}", view.session.as_str());
    let named = 3 + cells(&label) + STATE_FLOOR <= width;
    let session = if named { label } else { String::new() };

    // What the row is for, in the order it is served: the id a person types to
    // resume this conversation, then the state that says why the surface is
    // waiting. The model and the counts share what those two leave, because a row
    // that lost the state or the id would say nothing at all.
    let mut room = width.saturating_sub(if named { 3 + cells(&session) } else { 0 });
    let status = clip(view.status.text().as_str(), room);
    room = room.saturating_sub(cells(&status) + 3);

    // The counts are detail: half a number reads as the wrong number, so each is
    // kept whole or dropped, and the model keeps a few cells regardless.
    let mut detail: Vec<String> = Vec::new();
    if let Some(usage) = view.usage {
        detail.push(tokens(usage));
    }
    if let Some(queue) = &view.queue {
        detail.push(queue.clone());
    }
    let detail_room: usize = detail.iter().map(|line| 3 + cells(line)).sum();
    let keep_detail = detail_room <= room.saturating_sub(MODEL_FLOOR);
    let model = clip(
        view.model,
        if keep_detail {
            room - detail_room
        } else {
            room
        },
    );

    // Joined rather than separated as each is written, because what the row can
    // hold is decided before any of it is drawn: a separator with nothing after
    // it would be the row saying a part it had to drop is there.
    let mut parts: Vec<Span<'static>> = Vec::new();
    if !model.is_empty() {
        parts.push(Span::styled(model, Style::new().fg(Color::Cyan)));
    }
    if !status.is_empty() {
        parts.push(Span::styled(status, Style::new()));
    }
    if keep_detail {
        for line in detail {
            parts.push(Span::styled(line, dim));
        }
    }
    if !session.is_empty() {
        parts.push(Span::styled(session, dim));
    }

    let mut line: Vec<Span<'static>> = Vec::new();
    for (drawn, part) in parts.into_iter().enumerate() {
        if drawn > 0 {
            line.push(Span::styled(" · ", dim));
        }
        line.push(part);
    }
    frame.render_widget(
        Paragraph::new(Line::from(line)).style(Style::new().add_modifier(Modifier::DIM)),
        area,
    );
}

/// `text` in at most `room` cells, ended with an ellipsis when it does not fit.
///
/// Counted the way the terminal counts, one character at a time, so the result is
/// never wider than the room it was given and never splits a character in half.
fn clip(text: &str, room: usize) -> String {
    if Span::raw(text).width() <= room {
        return text.to_owned();
    }
    if room == 0 {
        return String::new();
    }
    // The ellipsis is a cell of its own, so the text keeps `room - 1`.
    let mut out = String::new();
    let mut used = 0;
    for character in text.chars() {
        let mut buffer = [0u8; 4];
        let width = Span::raw(character.encode_utf8(&mut buffer).to_owned()).width();
        if used + width > room - 1 {
            break;
        }
        used += width;
        out.push(character);
    }
    out.push('…');
    out
}

/// One block's lines, appended to `out`.
fn block_lines(out: &mut Vec<Line<'static>>, block: &Block, width: usize) {
    match block {
        Block::User(text) => {
            out.push(Line::from(Span::styled(
                "›".to_owned(),
                Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD),
            )));
            // A prompt is drawn as it was written, one display line per newline
            // and one more for every row the terminal width takes from it. The
            // transcript has no wrapping of its own, so a long prompt would
            // otherwise be clipped with no way to scroll to its end.
            for line in prompt_lines(text, width.saturating_sub(2).max(1)) {
                out.push(Line::from(vec![
                    Span::raw("  "),
                    Span::styled(line, Style::new().add_modifier(Modifier::BOLD)),
                ]));
            }
            out.push(Line::default());
        }
        Block::Reply { text, running } => {
            out.extend(markdown::render(text, width));
            if *running {
                out.push(Line::from(Span::styled(
                    "▌".to_owned(),
                    Style::new().fg(Color::Cyan),
                )));
            }
            out.push(Line::default());
        }
        Block::Output(text) => {
            out.extend(markdown::render(text, width));
            out.push(Line::default());
        }
        Block::Note(text) => {
            // A note cannot be expanded and the transcript does not scroll
            // sideways, so each of its lines is wrapped to what the row has left
            // after the marker. A provider's complaint is usually longer than the
            // terminal is wide, and its end is the part that says what to do.
            for line in prompt_lines(text, width.saturating_sub(2).max(1)) {
                out.push(Line::from(Span::styled(
                    format!("· {line}"),
                    Style::new().fg(Color::Yellow),
                )));
            }
            out.push(Line::default());
        }
        Block::Tool(tool) => tool_lines(out, tool, width),
    }
}

fn tool_lines(out: &mut Vec<Line<'static>>, tool: &Tool, width: usize) {
    let (mark, style) = match tool.state {
        ToolState::Running => ("›", Style::new().fg(Color::Cyan)),
        ToolState::Ok => ("✓", Style::new().fg(Color::Green)),
        ToolState::Failed => ("✗", Style::new().fg(Color::Red)),
        ToolState::Stopped => ("■", Style::new().fg(Color::Yellow)),
    };
    // The description and the summary beside it are both text a reader has to
    // be able to finish, and the transcript does not scroll sideways. A summary
    // clipped off the end of a long description would take the command's exit
    // code and the path to its saved output with it, so each takes the rows it
    // needs instead of sharing one.
    let rows = wrap(&tool.description, width.saturating_sub(7).max(1));
    let summary = tool.summary();
    let deepest = rows.len().saturating_sub(1);
    // What the description's last row is drawn behind: the mark and the command's
    // name on the first row, their width in spaces on any other. A summary fits
    // beside a row only if the row plus that prefix does, or the terminal cuts the
    // end off — the exit code, or the path to the saved output.
    let header = format!("{mark} bash ");
    let lead = if deepest == 0 { header.as_str() } else { "  " };
    // A summary that still fits beside the description's last row stays there,
    // where it reads as one line; the rest take rows of their own.
    let beside = rows
        .last()
        .is_some_and(|row| cells(lead) + cells(row) + 2 + cells(&summary) <= width);
    for (at, row) in rows.into_iter().enumerate() {
        let mut line = vec![
            if at == 0 {
                Span::styled(format!("{mark} bash "), style)
            } else {
                Span::raw("  ")
            },
            Span::styled(row, Style::new().add_modifier(Modifier::BOLD)),
        ];
        if beside && at == deepest {
            line.push(Span::raw("  "));
            line.push(Span::styled(
                summary.clone(),
                Style::new().add_modifier(Modifier::DIM),
            ));
        }
        out.push(Line::from(line));
    }
    if !beside {
        for row in wrap(&summary, width.saturating_sub(2).max(1)) {
            out.push(Line::from(vec![
                Span::raw("  "),
                Span::styled(row, Style::new().add_modifier(Modifier::DIM)),
            ]));
        }
    }
    if tool.expanded {
        // A command that was read in full is wrapped rather than clipped: the
        // rows a terminal cuts off the end of are not reachable by scrolling.
        for line in tool.command.lines() {
            for (at, row) in wrap(line, width.saturating_sub(4)).into_iter().enumerate() {
                let prefix = if at == 0 { "  $ " } else { "    " };
                out.push(Line::from(Span::styled(
                    format!("{prefix}{row}"),
                    Style::new().add_modifier(Modifier::DIM),
                )));
            }
        }
    }
    let output: Vec<&str> = tool.output.lines().collect();
    // An expanded command is meant to be read in full: the transcript's own
    // viewport is what keeps it on screen, so nothing is dropped here.
    let skipped = if tool.expanded {
        0
    } else {
        output.len().saturating_sub(4)
    };
    for line in output.iter().skip(skipped) {
        let rows = if tool.expanded {
            wrap(line, width.saturating_sub(2))
        } else {
            vec![clamp(line, width.saturating_sub(2))]
        };
        for row in rows {
            out.push(Line::from(vec![Span::raw("  "), Span::raw(row)]));
        }
    }
    if skipped > 0 {
        let rest = format!("  … {skipped} lines not shown, ctrl-o");
        out.push(Line::from(Span::styled(
            clamp(&rest, width),
            Style::new().add_modifier(Modifier::DIM),
        )));
    }
    out.push(Line::default());
}

/// The prompt as it is drawn, one entry per screen row.
fn prompt_lines(prompt: &str, width: usize) -> Vec<String> {
    prompt
        .split('\n')
        .flat_map(|line| wrap(line, width))
        .collect()
}

/// `line` as the display rows it takes at `width`, cut only where a character
/// would not fit.
fn wrap(line: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut rows = Vec::new();
    let mut current = String::new();
    let mut used = 0usize;
    for ch in line.chars() {
        let wide = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + wide > width && used > 0 {
            rows.push(std::mem::take(&mut current));
            used = 0;
        }
        current.push(ch);
        used += wide;
    }
    rows.push(current);
    rows
}

/// Which row and column the cursor is drawn at, in screen cells.
fn prompt_cursor(prompt: &str, cursor: usize, width: usize) -> (usize, usize) {
    let at = cursor.min(prompt.len());
    let before = &prompt[..at];
    let mut row = 0usize;
    let mut column = 0usize;
    for ch in before.chars() {
        if ch == '\n' {
            row += 1;
            column = 0;
            continue;
        }
        let wide = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if column + wide > width && column > 0 {
            row += 1;
            column = 0;
        }
        column += wide;
    }
    // The caret sits where the next character is drawn, so a character that does
    // not fit on this row moves the caret to the row it starts. Leaving it at the
    // row's end would point at the character after it, and drawing it there would
    // put it past the row's last cell.
    if let Some(ch) = prompt[at..].chars().next()
        && ch != '\n'
    {
        let wide = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if column + wide > width && column > 0 {
            row += 1;
            column = 0;
        }
    }
    (row, column)
}

/// How many cells a line occupies, which is what the terminal measures: a
/// character wider than one cell takes more of the row than it is long.
fn cells(line: &str) -> usize {
    line.chars()
        .map(|ch| unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0))
        .sum()
}

/// How many rows the prompt needs, capped at what the layout gives it.
fn prompt_rows(prompt: &str, width: usize) -> usize {
    let width = width.saturating_sub(2).max(1);
    prompt_lines(prompt, width).len().clamp(1, PROMPT_ROWS)
}

fn clamp(line: &str, width: usize) -> String {
    let mut out = String::new();
    let mut used = 0usize;
    for ch in line.chars() {
        let wide = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + wide > width {
            out.push('…');
            break;
        }
        out.push(ch);
        used += wide;
    }
    out
}

/// The summary a block shows beside its mark.
impl Tool {
    pub(crate) fn summary(&self) -> String {
        let mut parts = Vec::new();
        if let Some(exit) = self.exit {
            parts.push(if exit == 0 {
                "exit 0".to_owned()
            } else {
                format!("exit {exit}")
            });
        }
        if let Some(duration) = self.duration_ms {
            parts.push(elapsed(duration));
        }
        if let Some(bytes) = self.output_bytes {
            parts.push(format!("{bytes}b"));
        }
        // The path says where the rest of the output is, so it is shown when
        // there is a rest: what the block holds is a preview, not the number of
        // bytes it happens to be long.
        if let Some(path) = &self.output_path
            && !self.output_whole
        {
            parts.push(path.clone());
        }
        parts.join(" · ")
    }
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use servo_protocol::{CallId, Usage};

    use super::*;

    /// What the surface draws, as lines, without a terminal.
    fn drawn(view: &View<'_>, height: u16) -> String {
        drawn_at(view, 64, height)
    }

    fn drawn_at(view: &View<'_>, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("a buffer");
        terminal
            .draw(|frame| {
                draw(frame, view);
            })
            .expect("the frame renders");
        let buffer = terminal.backend().buffer();
        let mut lines = Vec::new();
        for y in 0..buffer.area.height {
            let mut line = String::new();
            for x in 0..buffer.area.width {
                line.push_str(buffer[(x, y)].symbol());
            }
            lines.push(line.trim_end().to_owned());
        }
        while lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        lines.join("\n")
    }

    fn view<'a>(blocks: &'a [Block], status: &'a Status) -> View<'a> {
        View {
            blocks,
            prompt: "run the tests",
            cursor: "run the tests".len(),
            model: "claude-sonnet-5",
            usage: Some(Usage {
                input_tokens: 1_240,
                output_tokens: 340,
                cached_tokens: None,
            }),
            session: "0197c3a4-9f2b-7d3e-8a11-4c5e6f7a8b9c".to_owned(),
            status,
            scroll: 0,
            follow: true,
            queue: None,
            cache: None,
            dirty: 0,
        }
    }

    fn finished(output: &str) -> Tool {
        Tool {
            call_id: CallId::new("call_1"),
            description: "run the tests".to_owned(),
            command: "cargo test".to_owned(),
            output: output.to_owned(),
            state: ToolState::Ok,
            exit: Some(0),
            duration_ms: Some(1_400),
            output_bytes: Some(output.len() as u64),
            output_path: Some("/tmp/servo/call_1.log".to_owned()),
            output_whole: true,
            binary: false,
            expanded: false,
        }
    }

    /// A command that was read in full wraps: the rows a terminal clips off the
    /// end of a long line are not reachable by scrolling.
    #[test]
    fn an_expanded_output_wraps_instead_of_being_clipped() {
        let output = format!("{}\n", "z".repeat(60));
        let mut tool = finished(&output);
        tool.expanded = true;
        let blocks = vec![Block::Tool(tool)];
        let drawn = drawn_at(&view(&blocks, &Status::Idle), 30, 16);
        assert_eq!(
            drawn.matches('z').count(),
            60,
            "every character of the line is on the screen"
        );
    }

    /// A note cannot be expanded and the transcript does not scroll sideways, so
    /// a note longer than the terminal is wrapped rather than clipped: the end of
    /// a provider's complaint is the part that says what to do about it.
    #[test]
    fn a_note_longer_than_the_terminal_wraps() {
        let note = format!("{}end", "z".repeat(50));
        let blocks = vec![Block::Note(note.clone())];
        let drawn = drawn_at(&view(&blocks, &Status::Idle), 30, 16);
        let shown: String = drawn.chars().filter(|c| c.is_alphanumeric()).collect();
        assert!(
            shown.contains(&note),
            "every character of the note is on the screen: {drawn:?}"
        );
    }

    /// A frame that changes nothing reuses the lines the one before it built,
    /// and a frame with a new block builds that block rather than every block.
    #[test]
    fn the_transcript_is_built_again_from_the_block_that_changed() {
        let mut rendered = Rendered::default();
        let two = vec![
            Block::User("first".to_owned()),
            Block::User("second".to_owned()),
        ];
        assert_eq!(rendered.lines(&two, 40, 0).len(), 2);
        let kept = rendered.blocks[0].clone();
        let longer = vec![
            Block::User("first".to_owned()),
            Block::User("second".to_owned()),
            Block::User("third".to_owned()),
        ];
        assert_eq!(rendered.lines(&longer, 40, 2).len(), 3);
        assert_eq!(
            rendered.blocks[0], kept,
            "the blocks before the one that changed are kept rather than built again"
        );
        // A transcript that lost a block cannot be kept: every row after the one
        // that went moved.
        let shorter = vec![Block::User("first".to_owned())];
        assert_eq!(rendered.lines(&shorter, 40, 0).len(), 1);
        // A new width is every row over again.
        assert_eq!(rendered.lines(&two, 30, 0).len(), 2);
    }

    /// The draw is the only thing that knows how tall the transcript is, so it
    /// answers which row it settled on: a page key that counted from a row past
    /// the end of the transcript would never leave the bottom.
    #[test]
    fn the_draw_reports_where_the_transcript_settled() {
        let output: String = (1..=60).map(|line| format!("line {line}\n")).collect();
        let mut tool = finished(&output);
        tool.expanded = true;
        let blocks = vec![Block::Tool(tool)];
        let mut view = view(&blocks, &Status::Idle);
        view.scroll = usize::MAX;
        view.follow = false;
        let mut terminal = Terminal::new(TestBackend::new(40, 12)).expect("a buffer");
        let mut settled = Settled {
            top: usize::MAX,
            follow: false,
        };
        terminal
            .draw(|frame| settled = draw(frame, &view))
            .expect("the frame renders");
        assert!(
            settled.top > 0 && settled.top < usize::MAX,
            "the scroll comes back as a row on the transcript, not as a sentinel"
        );
        assert!(
            settled.follow,
            "a scroll past the end of the transcript is at the bottom, and follows"
        );
        view.scroll = settled.top;
        view.follow = settled.follow;
        let mut again = settled;
        terminal
            .draw(|frame| again = draw(frame, &view))
            .expect("the frame renders");
        assert_eq!(again, settled, "a settled row is already where it belongs");
    }

    /// Appending rows below a reader who paged up does not move what they read:
    /// the viewport is a row of the transcript, not a distance from its end.
    #[test]
    fn rows_appended_below_do_not_move_a_reader_who_paged_up() {
        let output: String = (1..=30).map(|line| format!("line {line}\n")).collect();
        let mut tool = finished(&output);
        tool.expanded = true;
        let mut blocks = vec![Block::Tool(tool)];
        let mut terminal = Terminal::new(TestBackend::new(40, 12)).expect("a buffer");
        let mut settled = Settled {
            top: 0,
            follow: true,
        };
        terminal
            .draw(|frame| settled = draw(frame, &view(&blocks, &Status::Idle)))
            .expect("the frame renders");
        let mut scrolled = view(&blocks, &Status::Idle);
        scrolled.scroll = settled.top.saturating_sub(10);
        scrolled.follow = false;
        terminal
            .draw(|frame| settled = draw(frame, &scrolled))
            .expect("the frame renders");
        let anchor = drawn_at(&scrolled, 40, 12);
        blocks.push(Block::Note("a note that arrived later".to_owned()));
        let longer = View {
            scroll: settled.top,
            follow: false,
            ..view(&blocks, &Status::Idle)
        };
        assert_eq!(
            drawn_at(&longer, 40, 12),
            anchor,
            "the rows the reader was on did not move"
        );
    }

    #[test]
    fn a_reply_streams_as_markdown_beside_the_command_it_ran() {
        let blocks = vec![
            Block::User("run the tests".to_owned()),
            Block::Reply {
                text: "Running them now.\n\n```sh\ncargo test --quiet\n```\n".to_owned(),
                running: false,
            },
            Block::Tool(finished("all tests passed\n")),
        ];
        insta::assert_snapshot!(drawn(&view(&blocks, &Status::Idle), 20));
    }

    /// A preview longer than the output it previews still cost the collapsed
    /// summary its path: the two lengths were compared, and a notice such as
    /// `[… 3 lines omitted]` is longer than the little output it stands for.
    #[test]
    fn a_captured_output_keeps_its_path_however_long_the_preview_is() {
        let mut tool = finished("[… 3 lines / 40b omitted]\n");
        tool.output_whole = false;
        tool.output_bytes = Some(12);
        let summary = tool.summary();
        assert!(summary.contains("/tmp/servo/call_1.log"), "{summary:?}");

        // The whole output is inline, so there is nothing at the path to point at.
        let inline = finished("17b\n");
        assert!(!inline.summary().contains("/tmp/servo"), "no path");
    }

    /// A long model name and its counts can fill the row before the state and the
    /// session id are written, and the terminal then cut off exactly those two.
    #[test]
    fn a_full_row_keeps_the_state_and_the_session_id() {
        let blocks: Vec<Block> = Vec::new();
        let status = Status::Running("cargo".to_owned());
        let mut view = view(&blocks, &status);
        view.model = "claude-sonnet-5";
        view.usage = Some(Usage {
            input_tokens: 1_240,
            output_tokens: 340,
            cached_tokens: None,
        });
        view.queue = Some("1 queued".to_owned());
        let drawn = drawn_at(&view, 40, 8);
        let row = drawn.lines().last().unwrap_or_default();
        assert!(row.chars().count() <= 40, "{row:?} is past the row");
        assert!(row.contains("cargo"), "the state is drawn: {row:?}");
        assert!(
            !row.contains("session"),
            "the id is dropped whole rather than clipped: {row:?}"
        );
    }

    /// The status is the part that gives way: what follows it names the session,
    /// and a command description long enough to reach the edge used to clip it.
    #[test]
    fn a_status_too_long_for_the_row_is_cut_rather_than_pushing_the_rest_off() {
        assert_eq!(clip("running cargo", 40), "running cargo");
        assert_eq!(clip("running cargo", 8), "running…");
        assert_eq!(clip("running cargo", 1), "…");
        assert_eq!(clip("running cargo", 0), "");
    }

    #[test]
    fn a_command_that_is_running_grows_output_and_has_no_exit_yet() {
        let mut tool = finished("compiling servo-core\n");
        tool.state = ToolState::Running;
        tool.exit = None;
        tool.duration_ms = None;
        let blocks = vec![Block::Tool(tool)];
        insta::assert_snapshot!(drawn(
            &view(&blocks, &Status::Running("cargo".to_owned())),
            12
        ));
    }

    #[test]
    fn an_expanded_command_shows_the_lines_the_preview_left_out() {
        let output: String = (1..=12).map(|line| format!("line {line}\n")).collect();
        let mut tool = finished(&output);
        tool.expanded = true;
        let blocks = vec![Block::Tool(tool)];
        insta::assert_snapshot!(drawn(&view(&blocks, &Status::Idle), 24));
    }

    /// A description longer than the row used to clip the summary off its end,
    /// which is where the exit code and the path to the saved output live.
    #[test]
    fn a_description_too_long_for_its_row_keeps_the_summary_it_would_have_clipped() {
        for width in [32, 20] {
            let mut tool = finished("17b\n");
            tool.description = "cargo test --workspace --all-features -- --nocapture".to_owned();
            let mut lines = Vec::new();
            block_lines(&mut lines, &Block::Tool(tool), width);
            let drawn: Vec<String> = lines.iter().map(ToString::to_string).collect();
            assert!(
                drawn.iter().all(|line| line.chars().count() <= width),
                "nothing is drawn past the row at width {width}"
            );
            let joined: String = drawn.concat().replace(' ', "");
            assert!(
                joined.contains("exit0\u{b7}1.4s\u{b7}4b"),
                "the summary is drawn in full at width {width}"
            );
            assert!(
                joined.contains("all-features----nocapture"),
                "the description is drawn in full at width {width}"
            );
        }
    }

    /// The row a summary shares with the description has the mark and the
    /// command's name in front of it, and those take cells: a fit check that
    /// counts the description alone puts the summary past the last column, where
    /// the terminal cuts off its end — the exit code, or the path to the output.
    #[test]
    fn a_summary_beside_a_short_description_leaves_room_for_the_mark() {
        let mut tool = finished("");
        tool.output_bytes = Some(17);
        tool.output_path = None;
        let mut lines = Vec::new();
        block_lines(&mut lines, &Block::Tool(tool), 36);
        let drawn: Vec<String> = lines.iter().map(ToString::to_string).collect();
        assert!(
            drawn.iter().all(|line| line.chars().count() <= 36),
            "nothing is drawn past the row: {drawn:?}"
        );
        assert!(
            drawn.concat().replace(' ', "").contains("exit0·1.4s·17b"),
            "the summary is drawn in full: {drawn:?}"
        );
    }

    /// The transcript does not wrap, so the prompt has to be wrapped for it.
    #[test]
    fn a_prompt_longer_than_the_width_is_wrapped_rather_than_clipped() {
        let prompt = "word ".repeat(40);
        let mut lines = Vec::new();
        block_lines(&mut lines, &Block::User(prompt.clone()), 20);
        let drawn: Vec<String> = lines.iter().map(ToString::to_string).collect();
        // The mark is its own line and the paragraph after it is spacing.
        let body: Vec<&String> = drawn[1..drawn.len() - 1].iter().collect();
        let joined: String = body
            .iter()
            .map(|line| &line[2..])
            .collect::<Vec<_>>()
            .concat();
        assert_eq!(joined, prompt);
        assert_eq!(body.len(), 12);
        assert!(body.iter().all(|line| line.chars().count() <= 20));
    }

    #[test]
    fn a_caret_at_the_end_of_a_full_row_points_at_the_row_below() {
        // The ninth character does not fit eight cells, so it is drawn on the
        // second row and the caret sits in front of it there.
        assert_eq!(prompt_cursor("12345678X", 8, 8), (1, 0));
        // At the end of the line there is nothing to move in front of.
        assert_eq!(prompt_cursor("12345678", 8, 8), (0, 8));
        // A newline after the caret is already the next row.
        assert_eq!(prompt_cursor("12345678\n", 8, 8), (0, 8));
    }

    #[test]
    fn an_expanded_command_keeps_every_line_it_loaded() {
        let output: String = (1..=30).map(|line| format!("line {line}\n")).collect();
        let mut tool = finished(&output);
        tool.expanded = true;
        let blocks = [Block::Tool(tool)];
        let text = drawn(&view(&blocks, &Status::Idle), 40);
        assert!(text.contains("line 1\n"), "{text}");
        assert!(text.contains("line 30"), "{text}");
        assert!(!text.contains("lines not shown"), "{text}");
    }

    #[test]
    fn a_long_transcript_keeps_the_newest_lines_and_the_prompt() {
        let blocks: Vec<Block> = (1..=40)
            .map(|n| Block::User(format!("question {n}")))
            .collect();
        let mut view = view(&blocks, &Status::Idle);
        view.prompt = "";
        view.cursor = 0;
        insta::assert_snapshot!(drawn(&view, 12));
    }

    #[test]
    fn the_status_line_names_the_model_the_session_and_the_last_reply() {
        let view = view(&[], &Status::Idle);
        let line = drawn_at(&view, 120, 8);
        assert!(
            line.contains(
                "claude-sonnet-5 · ready · 1.2k in · 340 out \
                 · session 0197c3a4-9f2b-7d3e-8a11-4c5e6f7a8b9c"
            ),
            "{line}"
        );
    }

    #[test]
    fn a_token_count_reads_at_a_glance() {
        assert_eq!(count(999), "999");
        assert_eq!(count(1_000), "1.0k");
        assert_eq!(count(34_567), "34.6k");
        assert_eq!(count(345_678), "346k");
    }
}
