//! The page a slash command shows until the person closes it.
//!
//! A page is for what the conversation has no room for: a long prompt to read, or a
//! table of more rows than a choice can hold. It fills everything between the title
//! and the status row, in the picker's own language (the rounded dim frame, the
//! keys on the top edge, the rows on the bottom one, the chosen row marked the way
//! the completion list marks one), because a page is the same kind of object as a
//! picker, only bigger. The transcript, the dock and the field are underneath it,
//! and come back as they were.
//!
//! The text on a page is drawn exactly as given. It is wrapped to the width and
//! never cut, and a character a terminal would act on rather than draw (an escape), or
//! one that draws as nothing (a bidirectional override, a tag character), is spelled out
//! where it stands, so a record a person reads here cannot move the cursor, reorder what
//! they are reading, or hide text from them. What a table
//! cell says is cut to its column with the mark that says it was cut; the detail of
//! a row is where the whole of it is.
//!
//! Held by the app, not by the command: the loop draws on a tick whether or not a
//! command is waiting, and the page has to be in the frame either way.

use std::cell::{Cell, RefCell};
use std::fmt::Write as _;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use servo_agent_sdk::palette::{Palette, Role};
use servo_agent_sdk::{Page, PageContent, PageDetail};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::list;
use crate::palette_style::PaletteStyle;

/// The rows the surface keeps for itself: the title above the page and the status
/// row below it.
const CHROME: u16 = 2;

/// The narrowest and shortest a page is drawn. Below this there is no room for its
/// edges and a line between them, and a frame that cannot say so draws nothing at
/// all rather than a box with no inside.
const MIN_WIDTH: u16 = 12;
const MIN_HEIGHT: u16 = 5;

/// What a tab becomes. A terminal's own tab stop is its business and not the
/// page's, so the width a tab takes is the same everywhere and a wrapped line is
/// the width it was measured at.
const TAB: &str = "    ";

/// The fewest cells a column that is not the last is cut down to before the last
/// column is cut further: a column of two letters and an ellipsis says nothing.
const FLOOR: usize = 4;

/// The cells the last column keeps for as long as the others can still give any up.
/// It is the column the rest of the row is read from, so it is the first to be cut
/// and the last to be cut hard.
const LAST: usize = 12;

const LIST_KEYS: &str = "↑↓ move · Enter open · Esc close";
const READ_KEYS: &str = "↑↓ scroll · PgUp/PgDn page · Esc close";
const DETAIL_KEYS: &str = "↑↓ scroll · PgUp/PgDn page · Esc back";

/// What the page is showing, which is what the keys mean.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// The rows of a table, one of which `Enter` opens.
    List,
    /// A page of text.
    Read,
    /// The detail of a row, with the table under it to go back to.
    Detail,
}

impl Mode {
    /// The keys the page answers to in this mode, as the top edge teaches them.
    fn keys(self) -> &'static str {
        match self {
            Self::List => LIST_KEYS,
            Self::Read => READ_KEYS,
            Self::Detail => DETAIL_KEYS,
        }
    }
}

/// What a key asks of the loop that is waiting on the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Control {
    Stay,
    Close,
}

/// A way to move through a page.
#[derive(Clone, Copy)]
enum Motion {
    Up,
    Down,
    PageUp,
    PageDown,
    Top,
    Bottom,
}

/// What the last frame measured, which is what scrolling is measured in.
///
/// Wrapping depends on the width and the width is the frame's, so the page cannot
/// know how many lines it has until it has been drawn once. The loop draws before it
/// reads a key, so a key always moves through a page that has been measured.
#[derive(Clone, Copy, Default)]
struct Shape {
    /// The rows between the edges that the body has: the rows of a table, or the
    /// lines of text.
    rows: usize,
    /// The wrapped lines of the text being read.
    lines: usize,
}

struct Row {
    cells: Vec<String>,
    detail: Option<PageDetail>,
}

enum Content {
    Text(String),
    Table {
        columns: Vec<String>,
        rows: Vec<Row>,
        /// Each column's width when nothing is cut: the widest of its heading and
        /// its cells. Measured once, because the rows do not change.
        natural: Vec<usize>,
    },
}

/// The text as it was wrapped, and what it was wrapped for.
struct Wrapped {
    width: usize,
    /// The row whose detail this is, or `None` for the page's own text.
    source: Option<usize>,
    lines: Vec<String>,
}

/// A page that is open.
pub(crate) struct Pager {
    title: String,
    content: Content,
    /// The row the cursor is on, and the first row the table draws.
    cursor: list::Window,
    /// The row whose detail is open, while one is.
    opened: Option<usize>,
    /// The open row's detail, built and spelled once when it is opened rather than
    /// on every frame.
    opened_detail: Option<String>,
    /// The first line of text drawn.
    scroll: usize,
    shape: Cell<Shape>,
    wrapped: RefCell<Option<Wrapped>>,
}

impl Pager {
    /// A page for a terminal `height` rows tall.
    ///
    /// The height only seeds what is measured before the first frame; the frame's own
    /// area is what every later key is measured against.
    pub(crate) fn new(page: Page, height: u16) -> Self {
        let title = one_line(&page.title);
        let content = match page.content {
            PageContent::Text(text) => Content::Text(spell(&text)),
            PageContent::Table { columns, rows } => {
                let columns: Vec<String> = columns.iter().map(|text| one_line(text)).collect();
                let rows: Vec<Row> = rows
                    .into_iter()
                    .map(|row| Row {
                        cells: row.cells.iter().map(|text| one_line(text)).collect(),
                        detail: row.detail,
                    })
                    .collect();
                let natural = columns
                    .iter()
                    .enumerate()
                    .map(|(index, heading)| {
                        rows.iter()
                            .filter_map(|row| row.cells.get(index))
                            .map(|cell| list::cells(cell))
                            .fold(list::cells(heading), usize::max)
                    })
                    .collect();
                Content::Table {
                    columns,
                    rows,
                    natural,
                }
            }
            // A kind of page a later SDK adds is one this build does not know how to
            // draw, and saying so is better than drawing nothing.
            _ => Content::Text("This page holds something this surface cannot show.".to_owned()),
        };
        let inner = height.saturating_sub(CHROME + 2) as usize;
        let rows = match content {
            Content::Table { .. } => inner.saturating_sub(1),
            Content::Text(_) => inner,
        };
        Self {
            title,
            content,
            cursor: list::Window::default(),
            opened: None,
            opened_detail: None,
            scroll: 0,
            shape: Cell::new(Shape {
                rows: rows.max(1),
                lines: 0,
            }),
            wrapped: RefCell::new(None),
        }
    }

    /// What the keys mean right now.
    pub(crate) fn mode(&self) -> Mode {
        match (&self.content, self.opened) {
            (Content::Text(_), _) => Mode::Read,
            (Content::Table { .. }, Some(_)) => Mode::Detail,
            (Content::Table { .. }, None) => Mode::List,
        }
    }

    /// Take one key, and say whether the page is still open.
    pub(crate) fn key(&mut self, key: KeyEvent) -> Control {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let plain = !ctrl && !key.modifiers.contains(KeyModifiers::ALT);
        let motion = match key.code {
            KeyCode::Char('c') if ctrl => return Control::Close,
            KeyCode::Esc => {
                return match self.back() {
                    true => Control::Stay,
                    false => Control::Close,
                };
            }
            KeyCode::Enter | KeyCode::Char(' ') if plain => {
                self.open();
                return Control::Stay;
            }
            KeyCode::Down => Motion::Down,
            KeyCode::Char('j') if plain => Motion::Down,
            KeyCode::Up => Motion::Up,
            KeyCode::Char('k') if plain => Motion::Up,
            KeyCode::PageDown => Motion::PageDown,
            KeyCode::Char('f') if ctrl => Motion::PageDown,
            KeyCode::PageUp => Motion::PageUp,
            KeyCode::Char('b') if ctrl => Motion::PageUp,
            KeyCode::Home => Motion::Top,
            KeyCode::End => Motion::Bottom,
            _ => return Control::Stay,
        };
        self.go(motion);
        Control::Stay
    }

    /// Leave an open detail for the table under it. `false` when there was none to
    /// leave, which is when `Esc` closes the page instead.
    fn back(&mut self) -> bool {
        self.scroll = 0;
        if self.opened.take().is_some() {
            self.opened_detail = None;
            self.wrapped.borrow_mut().take();
            true
        } else {
            false
        }
    }

    /// Open the row the cursor is on, if it has something to open.
    fn open(&mut self) {
        if self.mode() != Mode::List {
            return;
        }
        let picked = self.cursor.picked;
        let detail = self
            .rows()
            .get(picked)
            .and_then(|row| row.detail.as_ref())
            .map(|detail| spell(&detail.text()));
        if let Some(detail) = detail {
            self.opened = Some(picked);
            self.opened_detail = Some(detail);
            self.scroll = 0;
            self.wrapped.borrow_mut().take();
        }
    }

    fn go(&mut self, motion: Motion) {
        let shape = self.shape.get();
        let page = shape.rows.saturating_sub(1).max(1);
        match self.mode() {
            Mode::List => {
                let len = self.rows().len();
                if len == 0 {
                    return;
                }
                let picked = self.cursor.picked.min(len - 1);
                // One row at a time wraps, so holding the key does not dead-end at
                // either end of a long table; a page and the ends stop where they are.
                self.cursor.picked = match motion {
                    Motion::Down => (picked + 1) % len,
                    Motion::Up => (picked + len - 1) % len,
                    Motion::PageDown => (picked + page).min(len - 1),
                    Motion::PageUp => picked.saturating_sub(page),
                    Motion::Top => 0,
                    Motion::Bottom => len - 1,
                };
                self.cursor.first = self.first(shape.rows);
            }
            Mode::Read | Mode::Detail => {
                let max = shape.lines.saturating_sub(shape.rows);
                let scroll = self.scroll.min(max);
                self.scroll = match motion {
                    Motion::Down => scroll + 1,
                    Motion::Up => scroll.saturating_sub(1),
                    Motion::PageDown => scroll + page,
                    Motion::PageUp => scroll.saturating_sub(page),
                    Motion::Top => 0,
                    Motion::Bottom => max,
                }
                .min(max);
            }
        }
    }

    /// The rows of the table, or none for a page of text.
    fn rows(&self) -> &[Row] {
        match &self.content {
            Content::Table { rows, .. } => rows,
            Content::Text(_) => &[],
        }
    }

    /// The text being read: the page's own, or the open row's detail. A table that
    /// is showing its rows has none.
    fn body(&self) -> Option<&str> {
        match (&self.content, self.opened) {
            (Content::Text(text), _) => Some(text),
            (Content::Table { .. }, Some(_)) => self.opened_detail.as_deref(),
            (Content::Table { .. }, None) => None,
        }
    }

    /// What the top edge says the page is: its title, and the row that is open.
    fn heading(&self) -> String {
        let Some(row) = self.opened.and_then(|row| self.rows().get(row)) else {
            return self.title.clone();
        };
        match row.cells.first().filter(|cell| !cell.is_empty()) {
            Some(cell) => format!("{} · {cell}", self.title),
            None => self.title.clone(),
        }
    }

    /// The first row the table draws when it has room for `room` of them.
    ///
    /// The window the cursor scrolled to is what is drawn, unless the room changed
    /// since: a resize that has not reached the page yet. Then the window is pulled
    /// to the cursor rather than the cursor cut, so the row it is on is the one thing
    /// that is never the row that falls off.
    fn first(&self, room: usize) -> usize {
        let len = self.rows().len();
        let room = room.max(1);
        let picked = self.cursor.picked.min(len.saturating_sub(1));
        let mut first = self.cursor.first.min(len).min(picked);
        if first + room <= picked {
            first = picked + 1 - room;
        }
        first.min(len.saturating_sub(room))
    }

    /// Measure the page for the frame it is about to be drawn in, and keep what was
    /// measured for the keys that follow.
    fn measure(&self, area: Rect) -> Shape {
        let inner = (area.height as usize).saturating_sub(2);
        let rows = match self.body() {
            Some(_) => inner,
            // The table's headings are a row of the box that does not scroll.
            None => inner.saturating_sub(1),
        }
        .max(1);
        let lines = self.with_lines((area.width as usize).saturating_sub(4), |lines| lines.len());
        let shape = Shape { rows, lines };
        self.shape.set(shape);
        shape
    }

    /// Hand `read` the wrapped lines of the text being read, wrapping them again
    /// only when the width or the text changed. A prompt is a few thousand cells and
    /// a record can be a great many more, and the page is redrawn on a tick.
    fn with_lines<R>(&self, width: usize, read: impl FnOnce(&[String]) -> R) -> R {
        let Some(text) = self.body() else {
            return read(&[]);
        };
        let mut cache = self.wrapped.borrow_mut();
        let current = cache
            .as_ref()
            .is_some_and(|held| held.width == width && held.source == self.opened);
        if !current {
            *cache = Some(Wrapped {
                width,
                source: self.opened,
                lines: wrap(text, width),
            });
        }
        read(cache.as_ref().map_or(&[][..], |held| &held.lines))
    }
}

/// Draw the page over `area`, which is everything between the title and the status
/// row.
pub(crate) fn draw(frame: &mut Frame<'_>, area: Rect, pager: &Pager, palette: &Palette) {
    if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
        return;
    }
    frame.render_widget(Clear, area);
    let width = area.width as usize;
    let shape = pager.measure(area);
    let mut drawn: Vec<Line<'static>> = Vec::with_capacity(area.height as usize);
    drawn.push(list::top(
        width,
        &pager.heading(),
        pager.mode().keys(),
        palette,
    ));
    let range = match pager.mode() {
        Mode::List => table(&mut drawn, pager, width, shape, palette),
        Mode::Read | Mode::Detail => text(&mut drawn, pager, width, shape, palette),
    };
    // The page is the whole band, so the rows a short body leaves are rows of the
    // box, not rows of what is behind it.
    let edges = area.height as usize - 1;
    while drawn.len() < edges {
        drawn.push(list::row(width, Vec::new(), Vec::new(), false, palette));
    }
    drawn.push(list::bottom(width, range, palette));
    frame.render_widget(Paragraph::new(drawn), area);
}

/// The headings and the rows in view, and which rows those are when they are not all
/// of them.
fn table(
    drawn: &mut Vec<Line<'static>>,
    pager: &Pager,
    width: usize,
    shape: Shape,
    palette: &Palette,
) -> Option<String> {
    let Content::Table {
        columns,
        rows,
        natural,
    } = &pager.content
    else {
        return None;
    };
    let inner = width.saturating_sub(4);
    let widths = columns_for(natural, inner);
    let first = pager.first(shape.rows);
    let picked = pager.cursor.picked.min(rows.len().saturating_sub(1));
    drawn.push(list::row(
        width,
        vec![Span::styled(
            joined(columns, &widths, inner),
            palette.style(Role::Faint),
        )],
        Vec::new(),
        false,
        palette,
    ));
    let shown = rows.iter().enumerate().skip(first).take(shape.rows);
    let mut last = first;
    for (index, row) in shown {
        last = index;
        drawn.push(list::row(
            width,
            vec![Span::styled(
                joined(&row.cells, &widths, inner),
                palette.style(Role::Prose),
            )],
            Vec::new(),
            index == picked,
            palette,
        ));
    }
    (rows.len() > shape.rows).then(|| format!("{}–{} of {}", first + 1, last + 1, rows.len()))
}

/// The lines of text in view, and which lines those are when they are not all of
/// them.
fn text(
    drawn: &mut Vec<Line<'static>>,
    pager: &Pager,
    width: usize,
    shape: Shape,
    palette: &Palette,
) -> Option<String> {
    let prose = palette.style(Role::Prose);
    pager.with_lines(width.saturating_sub(4), |lines| {
        // A resize that made the text shorter leaves the scroll past its end until
        // the next key; the frame pulls it back rather than drawing nothing.
        let first = pager.scroll.min(lines.len().saturating_sub(shape.rows));
        let end = (first + shape.rows).min(lines.len());
        for line in &lines[first..end] {
            drawn.push(list::row(
                width,
                vec![Span::styled(line.clone(), prose)],
                Vec::new(),
                false,
                palette,
            ));
        }
        (lines.len() > shape.rows).then(|| format!("{}–{} of {}", first + 1, end, lines.len()))
    })
}

/// One row of a table as one string: each cell cut to its column and padded to it,
/// the last one left as long as it is, and the whole of it cut to `room`.
fn joined(cells: &[String], widths: &[usize], room: usize) -> String {
    let mut text = String::new();
    for (index, width) in widths.iter().enumerate() {
        if index > 0 {
            text.push_str(&" ".repeat(list::GAP));
        }
        let cut = list::fit(cells.get(index).map_or("", String::as_str), *width);
        text.push_str(&cut);
        if index + 1 < widths.len() {
            text.push_str(&" ".repeat(width.saturating_sub(list::cells(&cut))));
        }
    }
    list::fit(&text, room)
}

/// The width each column is drawn at when the row has `room` cells.
///
/// Nothing is cut that fits. When the row does not, the last column gives up cells
/// first, down to what it needs to still say something; then the widest of the
/// others, one cell at a time so they give up evenly; and only then the last column
/// again, because a column cut to nothing is a column the table has lost.
fn columns_for(natural: &[usize], room: usize) -> Vec<usize> {
    let mut widths = natural.to_vec();
    let Some(last) = widths.len().checked_sub(1) else {
        return widths;
    };
    let gaps = list::GAP * last;
    let mut over = (widths.iter().sum::<usize>() + gaps).saturating_sub(room);
    let spare = widths[last].saturating_sub(LAST.min(widths[last]));
    let taken = spare.min(over);
    widths[last] -= taken;
    over -= taken;
    while over > 0 {
        let widest = (0..last)
            .filter(|index| widths[*index] > FLOOR)
            .max_by_key(|index| widths[*index]);
        let Some(widest) = widest else {
            break;
        };
        widths[widest] -= 1;
        over -= 1;
    }
    let rest = over.min(widths[last].saturating_sub(1));
    widths[last] -= rest;
    widths
}

/// Wrap `text` to `width` cells, a line at a time.
///
/// A line breaks after the last space that fits and, where there is none, at the
/// width itself: a record is one long token as often as it is prose, and a page that
/// only broke at spaces would let it run off the edge. Nothing is dropped, so what
/// is on the page is what was given, blank lines included.
///
/// A line is measured the way the renderer measures it, as a string, and not as a
/// sum of its characters: a variation selector widens the symbol before it (`⚠` is
/// one cell and `⚠️` is two), so it is carried to the next line with that symbol or
/// not at all. A character that no longer fits after a break is broken before, not
/// squeezed in.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines = Vec::new();
    for raw in text.split('\n') {
        let raw = raw.replace('\t', TAB);
        let mut line = String::new();
        let mut used = 0;
        // Where the last space left the line, in bytes and in cells.
        let mut space: Option<(usize, usize)> = None;
        for cluster in clusters(&raw) {
            let taken = UnicodeWidthStr::width(cluster);
            // A break can leave the cluster still too wide for what is left of the
            // line it breaks to, so it is asked again until it fits or the line is
            // empty.
            while used + taken > width && !line.is_empty() {
                match space.take() {
                    Some((at, cells)) => {
                        let rest = line.split_off(at);
                        lines.push(std::mem::replace(&mut line, rest));
                        used -= cells;
                    }
                    None => {
                        lines.push(std::mem::take(&mut line));
                        used = 0;
                    }
                }
            }
            line.push_str(cluster);
            used += taken;
            if cluster == " " {
                space = Some((line.len(), used));
            }
        }
        lines.push(line);
    }
    lines
}

/// The most characters that follow a base in one cluster: a run of combining marks
/// longer than this is not one symbol, and measuring it as one would be quadratic in
/// the length of a line of nothing else.
const CLUSTER: usize = 32;

/// `line` as the pieces it can be broken between: each character that takes a cell
/// with the characters that take none after it, a variation selector or a combining
/// mark, which belong to it.
fn clusters(line: &str) -> impl Iterator<Item = &str> {
    let mut start = 0;
    let mut chars = line.char_indices().peekable();
    std::iter::from_fn(move || {
        let (_, first) = chars.next()?;
        let mut end = start + first.len_utf8();
        let mut followers = 0;
        while let Some(&(at, next)) = chars.peek() {
            if UnicodeWidthChar::width(next).unwrap_or(0) > 0 || followers == CLUSTER {
                break;
            }
            chars.next();
            end = at + next.len_utf8();
            followers += 1;
        }
        let cluster = &line[start..end];
        start = end;
        Some(cluster)
    })
}

/// `text` with every character a terminal would act on spelled out in place of
/// drawn, and the lines and tabs left alone.
///
/// An escape would move the cursor, a bidirectional override would reorder the text
/// a person is reading into something it is not, and a page is where a record that
/// came from a model or a command is read as it is. Spelled as `\u{1b}`, the way a
/// listing spells a title that holds one.
fn spell(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch != '\n' && ch != '\t' && (ch.is_control() || invisible(ch)) {
            let _ = write!(out, "\\u{{{:x}}}", ch as u32);
        } else {
            out.push(ch);
        }
    }
    out
}

/// Whether a character has no glyph of its own, so that drawing it hides it: the format
/// characters of Unicode (`Cf`: bidirectional marks and overrides, zero-width and joiner
/// characters, word joiners, soft hyphens, tag characters) and the line and paragraph
/// separators.
///
/// A page that says it shows text exactly as given cannot let a reader audit a prompt
/// or a record while a tag character spells out an instruction in nothing at all, or
/// a bidirectional override reorders what is read. The one exception is the zero-width
/// joiner, which an emoji sequence is made of and which is drawn, as part of the emoji,
/// by the terminal that has one.
fn invisible(ch: char) -> bool {
    matches!(
        ch,
        '\u{ad}'
            | '\u{600}'..='\u{605}'
            | '\u{61c}'
            | '\u{6dd}'
            | '\u{70f}'
            | '\u{890}'..='\u{891}'
            | '\u{8e2}'
            | '\u{180e}'
            | '\u{200b}'..='\u{200c}'
            | '\u{200e}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206f}'
            | '\u{feff}'
            | '\u{fff9}'..='\u{fffb}'
            | '\u{110bd}'
            | '\u{110cd}'
            | '\u{13430}'..='\u{1343f}'
            | '\u{1bca0}'..='\u{1bca3}'
            | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0001}'
            | '\u{e0020}'..='\u{e007f}'
    )
}

/// One line of text for a cell or a title: spelled, and with its line breaks and tabs
/// turned into the space a line has room for.
fn one_line(text: &str) -> String {
    spell(text).replace(['\n', '\t'], " ")
}

#[cfg(test)]
mod tests {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use servo_agent_sdk::PageRow;

    use super::*;

    fn palette() -> &'static Palette {
        static ONCE: std::sync::OnceLock<Palette> = std::sync::OnceLock::new();
        ONCE.get_or_init(|| Palette::new(servo_agent_sdk::palette::Theme::dark(), true, false))
    }

    fn press(pager: &mut Pager, code: KeyCode) -> Control {
        pager.key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn ctrl(pager: &mut Pager, ch: char) -> Control {
        pager.key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL))
    }

    /// What a frame of `width` by `height` draws the page as, one string a row.
    fn frame(pager: &Pager, width: u16, height: u16) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("a buffer");
        terminal
            .draw(|frame| draw(frame, frame.area(), pager, palette()))
            .expect("the frame renders");
        let buffer = terminal.backend().buffer();
        (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect()
    }

    fn numbered(count: usize) -> String {
        (1..=count)
            .map(|at| format!("line {at}"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn reading(count: usize) -> Pager {
        Pager::new(Page::text("System prompt", numbered(count)), 24)
    }

    fn rows(count: usize) -> Vec<PageRow> {
        (1..=count)
            .map(|at| {
                PageRow::new([
                    format!("msg_{at}"),
                    "user".to_owned(),
                    "a command".to_owned(),
                ])
                .with_detail(format!("record {at}"))
            })
            .collect()
    }

    fn listing(count: usize) -> Pager {
        Pager::new(
            Page::table("Messages", ["Message", "Role", "Commands"], rows(count)),
            24,
        )
    }

    /// A character a terminal acts on is spelled and not sent, and the text around
    /// it, its lines and its tabs are left as they were.
    #[test]
    fn a_character_a_terminal_would_act_on_is_spelled_out() {
        let spelled = spell("a\u{1b}[2Jb\u{9b}c\u{202e}d\re\nf\tg");
        assert_eq!(spelled, "a\\u{1b}[2Jb\\u{9b}c\\u{202e}d\\u{d}e\nf\tg");
    }

    /// A character that draws as nothing is spelled too, so text cannot hide on a page
    /// that claims to show it as given: tag characters that spell an instruction, zero
    /// width marks, the byte-order mark, a line separator and the Arabic letter mark.
    #[test]
    fn a_character_that_draws_as_nothing_is_spelled_out() {
        let hidden = "a\u{e0049}\u{e0067}b\u{200b}c\u{2060}d\u{feff}e\u{2028}f\u{61c}g\u{ad}h";
        assert_eq!(
            spell(hidden),
            "a\\u{e0049}\\u{e0067}b\\u{200b}c\\u{2060}d\\u{feff}e\\u{2028}f\\u{61c}g\\u{ad}h"
        );
        // Nothing but the spelled text is left to draw as nothing.
        assert!(spell(hidden).chars().all(|ch| !invisible(ch)));
    }

    #[test]
    fn plain_text_and_wide_characters_are_spelled_as_themselves() {
        // An emoji sequence is made with the zero-width joiner and a variation selector,
        // which are drawn as part of it.
        let text = "日本語 and é, a ⏎ and a 🙂 and a 👨\u{200d}👩\u{200d}👧 and ❤\u{fe0f}";
        assert_eq!(spell(text), text);
        assert_eq!(spell(""), "");
    }

    /// A cell is one line: its breaks and tabs are the space a line has room for.
    #[test]
    fn a_cell_is_one_line() {
        assert_eq!(one_line("a\nb\tc\u{7}"), "a b c\\u{7}");
    }

    /// A line breaks after the last space that fits, and a token longer than the
    /// width breaks at the width. Nothing is dropped, blank lines included.
    #[test]
    fn text_wraps_at_a_space_and_at_the_width_and_keeps_every_line() {
        assert_eq!(wrap("one two three", 8), ["one two ", "three"]);
        assert_eq!(wrap("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(wrap("a\n\nb", 8), ["a", "", "b"]);
        assert_eq!(wrap("", 8), [""]);
        assert_eq!(wrap("a\tb", 8), ["a    b"]);
    }

    /// A variation selector widens the symbol before it, and a line is measured as the
    /// renderer measures it: a line of `⚠️` is two cells each, and breaks like it.
    #[test]
    fn a_wrapped_line_is_measured_as_a_string_so_a_variation_selector_counts() {
        let text = "⚠\u{fe0f}".repeat(5);
        assert_eq!(list::cells("⚠\u{fe0f}"), 2);
        for width in 2..=12 {
            let lines = wrap(&text, width);
            assert_eq!(lines.concat(), text, "width {width}");
            for line in &lines {
                assert!(list::cells(line) <= width, "{line:?} at {width}");
                // The selector never starts a line: it goes with its symbol.
                assert!(!line.starts_with('\u{fe0f}'), "{line:?} at {width}");
            }
        }
    }

    /// A wide character after a break that kept little of the line is broken before, not
    /// squeezed in a cell past the edge.
    #[test]
    fn a_wide_character_after_a_space_break_is_not_squeezed_past_the_edge() {
        for width in 2..=8 {
            let text = format!(" {}日 {}日日", "a".repeat(width - 1), "b".repeat(width - 1));
            let lines = wrap(&text, width);
            assert_eq!(lines.concat(), text, "width {width}");
            for line in &lines {
                assert!(list::cells(line) <= width, "{line:?} at {width}");
            }
        }
    }

    /// A very long line wraps whole, and a base with a great many combining marks after
    /// it does not make the measure of it quadratic or lose one.
    #[test]
    fn a_very_long_text_wraps_without_losing_a_character() {
        let long = "word ".repeat(40_000);
        let lines = wrap(&long, 76);
        assert_eq!(lines.concat(), long);
        let marks = format!("e{}", "\u{301}".repeat(100_000));
        assert_eq!(wrap(&marks, 76).concat(), marks);
    }

    /// The text is whole after it is wrapped, and no line is wider than the room.
    #[test]
    fn a_wrapped_line_never_outgrows_the_width_or_loses_a_character() {
        let text = "日本語のテキスト and some plain words, with a veryveryverylongtoken inside";
        for width in 1..=40 {
            let lines = wrap(text, width);
            assert_eq!(lines.concat(), text, "width {width}");
            for line in &lines {
                // A wide character is the one thing that may overrun a width of one.
                if width > 1 {
                    assert!(list::cells(line) <= width, "{line:?} at {width}");
                }
            }
        }
    }

    /// Nothing is cut that fits; past that the last column gives up first, then the
    /// widest of the others, and the last again only when nothing else can.
    #[test]
    fn columns_give_up_their_width_last_column_first() {
        assert_eq!(columns_for(&[7, 4, 30], 100), [7, 4, 30], "fits whole");
        // 7 + 4 + 30 + 4 of gaps = 45; five over comes off the last column.
        assert_eq!(columns_for(&[7, 4, 30], 40), [7, 4, 25]);
        // The last column keeps its LAST cells while another can still give some up.
        assert_eq!(columns_for(&[20, 20, 30], 56), [20, 20, 12]);
        // Past that the widest of the others gives one cell at a time, evenly.
        assert_eq!(columns_for(&[20, 10, 30], 40), [14, 10, 12]);
        // A column stops at its floor, and the last one is cut again.
        let tight = columns_for(&[20, 20, 30], 20);
        assert_eq!(tight[0] + tight[1] + tight[2] + 4, 20);
        assert!(tight.iter().all(|width| *width >= 1), "{tight:?}");
    }

    #[test]
    fn a_table_with_one_column_or_none_has_widths_too() {
        assert_eq!(columns_for(&[30], 10), [10]);
        assert_eq!(columns_for(&[], 10), Vec::<usize>::new());
        assert_eq!(columns_for(&[3], 10), [3], "short stays short");
    }

    /// A row is cut to its columns with the mark, and a short row leaves its cells
    /// blank rather than shifting the ones it has.
    #[test]
    fn a_row_is_padded_to_its_columns_and_cut_with_the_mark() {
        let cells = [
            "msg_12".to_owned(),
            "assistant".to_owned(),
            "ls -la".to_owned(),
        ];
        assert_eq!(joined(&cells, &[6, 9, 6], 40), "msg_12  assistant  ls -la");
        assert_eq!(joined(&cells, &[6, 9, 4], 40), "msg_12  assistant  ls …");
        assert_eq!(
            joined(&cells[..1], &[6, 9, 6], 40).trim_end(),
            "msg_12",
            "a short row leaves the rest of its cells blank"
        );
        assert_eq!(joined(&cells, &[6, 9, 6], 10), "msg_12  a…");
    }

    /// Down and up move one row and wrap, so a long table is not a dead end; a page
    /// and the ends stop where the table does.
    #[test]
    fn the_cursor_moves_a_row_at_a_time_and_wraps() {
        let mut pager = listing(30);
        frame(&pager, 80, 24);
        press(&mut pager, KeyCode::Down);
        press(&mut pager, KeyCode::Char('j'));
        assert_eq!(pager.cursor.picked, 2);
        press(&mut pager, KeyCode::Up);
        press(&mut pager, KeyCode::Char('k'));
        press(&mut pager, KeyCode::Up);
        assert_eq!(pager.cursor.picked, 29, "up from the first row wraps");
        press(&mut pager, KeyCode::Down);
        assert_eq!(pager.cursor.picked, 0, "down from the last row wraps");
    }

    #[test]
    fn a_page_key_and_the_ends_stop_where_the_table_does() {
        let mut pager = listing(30);
        let shape = pager.measure(Rect::new(0, 0, 80, 22));
        assert_eq!(shape.rows, 19, "22 rows less two edges and the headings");
        press(&mut pager, KeyCode::PageDown);
        assert_eq!(pager.cursor.picked, 18, "a page less the row of overlap");
        ctrl(&mut pager, 'f');
        assert_eq!(pager.cursor.picked, 29, "stops at the last row");
        press(&mut pager, KeyCode::PageDown);
        assert_eq!(pager.cursor.picked, 29);
        ctrl(&mut pager, 'b');
        assert_eq!(pager.cursor.picked, 11);
        press(&mut pager, KeyCode::Home);
        assert_eq!(pager.cursor.picked, 0);
        press(&mut pager, KeyCode::PageUp);
        assert_eq!(pager.cursor.picked, 0, "stops at the first row");
        press(&mut pager, KeyCode::End);
        assert_eq!(pager.cursor.picked, 29);
    }

    /// The window follows the cursor, so the row it is on is always one of the rows
    /// drawn, and the bottom edge says which rows those are.
    #[test]
    fn the_window_follows_the_cursor_and_the_edge_says_where_it_is() {
        let mut pager = listing(30);
        let drawn = frame(&pager, 80, 12);
        assert!(drawn[0].contains("Messages"), "{drawn:?}");
        assert!(drawn[2].contains("msg_1 "), "{drawn:?}");
        assert!(drawn[11].contains("1–9 of 30"), "{drawn:?}");
        press(&mut pager, KeyCode::End);
        let drawn = frame(&pager, 80, 12);
        assert!(drawn.iter().any(|row| row.contains("msg_30")), "{drawn:?}");
        assert!(drawn[11].contains("22–30 of 30"), "{drawn:?}");
    }

    /// A resize between a key and the frame that follows pulls the window to the
    /// cursor rather than cutting the cursor's row off the bottom.
    #[test]
    fn a_resize_never_leaves_the_cursor_off_the_page() {
        let mut pager = listing(30);
        frame(&pager, 80, 24);
        press(&mut pager, KeyCode::End);
        let drawn = frame(&pager, 80, 8);
        assert!(drawn.iter().any(|row| row.contains("msg_30")), "{drawn:?}");
        assert!(drawn[7].contains("26–30 of 30"), "{drawn:?}");
    }

    /// `Enter` and space open a row that has a detail, `Esc` goes back to the table
    /// with the cursor where it was, and `Esc` again closes.
    #[test]
    fn a_row_opens_to_its_detail_and_esc_goes_back_before_it_closes() {
        let mut pager = listing(5);
        frame(&pager, 80, 24);
        press(&mut pager, KeyCode::Down);
        press(&mut pager, KeyCode::Enter);
        assert_eq!(pager.mode(), Mode::Detail);
        assert_eq!(pager.heading(), "Messages · msg_2");
        let drawn = frame(&pager, 80, 24);
        assert!(drawn[1].contains("record 2"), "{drawn:?}");
        assert_eq!(press(&mut pager, KeyCode::Esc), Control::Stay);
        assert_eq!(pager.mode(), Mode::List);
        assert_eq!(pager.cursor.picked, 1, "the cursor is where it was");
        press(&mut pager, KeyCode::Char(' '));
        assert_eq!(pager.mode(), Mode::Detail, "space opens too");
        press(&mut pager, KeyCode::Esc);
        assert_eq!(press(&mut pager, KeyCode::Esc), Control::Close);
    }

    /// A row with nothing to open does nothing when it is opened, and the table
    /// stays as it was.
    #[test]
    fn a_row_with_no_detail_does_not_open() {
        let mut pager = Pager::new(
            Page::table("Messages", ["Message"], vec![PageRow::new(["msg_1"])]),
            24,
        );
        frame(&pager, 80, 24);
        press(&mut pager, KeyCode::Enter);
        assert_eq!(pager.mode(), Mode::List);
        let mut empty = Pager::new(Page::table("Messages", ["Message"], Vec::new()), 24);
        frame(&empty, 80, 24);
        press(&mut empty, KeyCode::Enter);
        press(&mut empty, KeyCode::Down);
        assert_eq!(
            empty.mode(),
            Mode::List,
            "a table with no rows opens nothing"
        );
    }

    /// Ctrl-C closes from anywhere, with a detail open or not, and a key the page
    /// does not know is not an answer.
    #[test]
    fn ctrl_c_closes_and_other_keys_are_ignored() {
        let mut pager = listing(3);
        frame(&pager, 80, 24);
        press(&mut pager, KeyCode::Enter);
        assert_eq!(ctrl(&mut pager, 'c'), Control::Close, "from a detail too");
        assert_eq!(press(&mut pager, KeyCode::Char('x')), Control::Stay);
        assert_eq!(press(&mut pager, KeyCode::Tab), Control::Stay);
        let alt = KeyEvent::new(KeyCode::Char('j'), KeyModifiers::ALT);
        assert_eq!(pager.key(alt), Control::Stay);
    }

    /// A chord is not the plain key: Alt+j and Ctrl+j do not scroll where `j` does.
    #[test]
    fn a_chord_is_not_the_plain_key() {
        let mut pager = reading(100);
        pager.measure(Rect::new(0, 0, 80, 22));
        press(&mut pager, KeyCode::Char('j'));
        assert_eq!(pager.scroll, 1, "the plain key scrolls");
        for modifier in [KeyModifiers::ALT, KeyModifiers::CONTROL] {
            pager.key(KeyEvent::new(KeyCode::Char('j'), modifier));
            pager.key(KeyEvent::new(KeyCode::Char('k'), modifier));
            assert_eq!(pager.scroll, 1, "{modifier:?} did not scroll");
        }
    }

    /// Text scrolls a line at a time and a page at a time, and stops at both ends.
    #[test]
    fn text_scrolls_by_line_and_by_page_and_stops_at_the_ends() {
        let mut pager = reading(100);
        let shape = pager.measure(Rect::new(0, 0, 80, 22));
        assert_eq!((shape.rows, shape.lines), (20, 100));
        press(&mut pager, KeyCode::Up);
        assert_eq!(pager.scroll, 0, "no scrolling above the first line");
        press(&mut pager, KeyCode::Down);
        press(&mut pager, KeyCode::Char('j'));
        assert_eq!(pager.scroll, 2);
        press(&mut pager, KeyCode::Char('k'));
        assert_eq!(pager.scroll, 1);
        press(&mut pager, KeyCode::PageDown);
        assert_eq!(pager.scroll, 20, "a page less the line of overlap");
        press(&mut pager, KeyCode::End);
        assert_eq!(pager.scroll, 80, "the last line is the last row");
        press(&mut pager, KeyCode::Down);
        press(&mut pager, KeyCode::PageDown);
        assert_eq!(pager.scroll, 80, "no scrolling past the end");
        press(&mut pager, KeyCode::PageUp);
        assert_eq!(pager.scroll, 61);
        press(&mut pager, KeyCode::Home);
        assert_eq!(pager.scroll, 0);
    }

    /// Text that fits has nowhere to scroll to, and `Esc` closes the page of text
    /// without a detail to go back from.
    #[test]
    fn text_that_fits_does_not_scroll_and_esc_closes_it() {
        let mut pager = reading(3);
        pager.measure(Rect::new(0, 0, 80, 22));
        press(&mut pager, KeyCode::Down);
        press(&mut pager, KeyCode::End);
        assert_eq!(pager.scroll, 0);
        assert_eq!(pager.mode(), Mode::Read);
        assert_eq!(press(&mut pager, KeyCode::Esc), Control::Close);
        let drawn = frame(&pager, 80, 12);
        assert!(
            !drawn[11].contains("of 3"),
            "all of it is on show: {drawn:?}"
        );
    }

    /// A page of text says which lines are on screen once it is longer than the
    /// screen, and draws them from where it was scrolled to.
    #[test]
    fn a_long_text_names_the_lines_in_view() {
        let mut pager = reading(100);
        let drawn = frame(&pager, 80, 12);
        assert!(drawn[1].contains("line 1"), "{drawn:?}");
        assert!(drawn[11].contains("1–10 of 100"), "{drawn:?}");
        press(&mut pager, KeyCode::End);
        let drawn = frame(&pager, 80, 12);
        assert!(drawn[10].contains("line 100"), "{drawn:?}");
        assert!(drawn[11].contains("91–100 of 100"), "{drawn:?}");
    }

    /// A narrower frame wraps the text into more lines, and a scroll that was valid
    /// at the old width is pulled back to the new end rather than drawing nothing.
    #[test]
    fn a_resize_rewraps_the_text_and_keeps_the_scroll_inside_it() {
        let mut pager = Pager::new(Page::text("Record", "word ".repeat(200)), 24);
        let wide = frame(&pager, 100, 12);
        press(&mut pager, KeyCode::End);
        let narrow = frame(&pager, 30, 12);
        assert!(narrow[1].contains("word"), "{narrow:?}");
        assert!(wide[1].contains("word"), "{wide:?}");
        pager.scroll = 10_000;
        let clamped = frame(&pager, 100, 12);
        assert!(clamped[1].contains("word"), "{clamped:?}");
        assert!(clamped[10].contains("word"), "{clamped:?}");
        assert!(clamped[11].contains(" of "), "{clamped:?}");
    }

    /// A lazy detail is not built while the table is drawn, is built once when the
    /// row opens, and is built again only after it is closed and reopened.
    #[test]
    fn a_lazy_detail_is_built_only_when_opened_and_kept_while_open() {
        let reads = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = std::sync::Arc::clone(&reads);
        let row = PageRow::new(["msg_1"]).with_detail_lazy(move || {
            count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            "record 1".to_owned()
        });
        let mut pager = Pager::new(Page::table("Messages", ["Message"], vec![row]), 24);
        let drawn = frame(&pager, 80, 24).join("\n");
        assert!(!drawn.contains("record 1"), "{drawn}");
        assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), 0);
        press(&mut pager, KeyCode::Enter);
        assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), 1);
        for _ in 0..2 {
            let drawn = frame(&pager, 80, 24).join("\n");
            assert!(drawn.contains("record 1"), "{drawn}");
        }
        assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), 1);
        press(&mut pager, KeyCode::Esc);
        press(&mut pager, KeyCode::Enter);
        assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    /// The text of a detail is drawn as given, with a character a terminal acts on
    /// spelled where it stands.
    #[test]
    fn a_detail_is_drawn_with_its_control_characters_spelled() {
        let row = PageRow::new(["msg_1"]).with_detail("{\"output\":\"\u{1b}[31mred\u{1b}[0m\"}");
        let mut pager = Pager::new(Page::table("Messages", ["Message"], vec![row]), 24);
        frame(&pager, 80, 24);
        press(&mut pager, KeyCode::Enter);
        let drawn = frame(&pager, 80, 24).join("\n");
        assert!(drawn.contains("\\u{1b}[31mred\\u{1b}[0m"), "{drawn}");
        assert!(!drawn.contains('\u{1b}'), "an escape reached the frame");
    }

    /// The frame is the area's own width and height at every size, and the rows a
    /// short body leaves are rows of the box, so there is never an edge with
    /// nothing under it.
    #[test]
    fn every_row_of_the_frame_is_the_areas_own_width() {
        let pagers = [reading(3), reading(100), listing(2), listing(60)];
        for (at, pager) in pagers.iter().enumerate() {
            for width in 12..=100u16 {
                for height in [5u16, 9, 24] {
                    let drawn = frame(pager, width, height);
                    assert_eq!(drawn.len(), height as usize);
                    for row in &drawn {
                        assert_eq!(
                            list::cells(row),
                            width as usize,
                            "pager {at}: {row:?} at {width}x{height}"
                        );
                    }
                    assert!(drawn[0].starts_with('╭') && drawn[0].ends_with('╮'));
                    let last = &drawn[height as usize - 1];
                    assert!(last.starts_with('╰') && last.ends_with('╯'), "{last:?}");
                }
            }
        }
    }

    /// An area with no room for a box draws nothing, and does not panic.
    #[test]
    fn an_area_too_small_for_a_box_draws_nothing() {
        let pager = reading(3);
        for (width, height) in [(11, 24), (80, 4), (0, 0), (1, 1)] {
            let drawn = frame(&pager, width, height);
            assert!(drawn.iter().all(|row| row.trim().is_empty()), "{drawn:?}");
        }
    }

    /// A title with a line break in it is one line on the edge.
    #[test]
    fn a_title_is_one_line_on_the_edge() {
        let pager = Pager::new(Page::text("Two\nlines\u{1b}", "x"), 24);
        assert_eq!(pager.heading(), "Two lines\\u{1b}");
    }

    /// A short row, an extra cell and a table with no headings are all shapes a
    /// command can hand over, and the page draws what it has.
    #[test]
    fn a_ragged_table_draws_what_it_has() {
        let page = Page::table(
            "Ragged",
            ["A", "B"],
            vec![
                PageRow::new(["only one"]),
                PageRow::new(["a", "b", "an extra cell"]),
            ],
        );
        let drawn = frame(&Pager::new(page, 24), 40, 10).join("\n");
        assert!(drawn.contains("only one"), "{drawn}");
        assert!(!drawn.contains("an extra cell"), "{drawn}");
        let bare = Page::table("Bare", Vec::<String>::new(), vec![PageRow::new(["x"])]);
        let drawn = frame(&Pager::new(bare, 24), 40, 10);
        assert_eq!(drawn.len(), 10, "{drawn:?}");
    }
}
