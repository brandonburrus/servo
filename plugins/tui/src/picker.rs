//! The list a slash command asks the person to choose from.
//!
//! It is drawn over the transcript rather than into it: a choice is not part of
//! the conversation, and the transcript is still the thing behind it. The box takes
//! its rows from the shared list, so the row a person is on is marked the way the
//! command list marks one — the fill and a brighter left edge, and nothing else.
//!
//! Held by the app, not by the command: the loop draws on a tick whether or not a
//! command is waiting, and the box has to be in the frame either way.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use servo_plugin_api::PickItem;

use crate::list;
use crate::palette::{Palette, Role};

/// The narrowest a row's label is allowed to be before the trailing column gives
/// up its width instead: a column of ids is worth less than the name they belong
/// to, so the names are the last thing cut.
const LABEL: usize = 12;

/// How many blank rows sit outside the box when the terminal has room for them.
const MARGIN: usize = 1;

/// A list of rows, one of which `Enter` takes.
pub(crate) struct Picker {
    /// What is being chosen, drawn on the box's top edge.
    pub(crate) title: String,
    pub(crate) rows: Vec<PickItem>,
    /// The row the cursor is on, and the first row the box draws.
    pub(crate) window: list::Window,
    /// The row lines the box has room for, which is what scrolling is measured in.
    /// Set from the terminal when the box opens and again when it changes size.
    pub(crate) room: usize,
}

impl Picker {
    pub(crate) fn new(title: &str, rows: Vec<PickItem>, room: usize) -> Self {
        Self {
            title: title.to_owned(),
            rows,
            window: list::Window::default(),
            room: room.max(1),
        }
    }

    /// The row `Enter` takes.
    pub(crate) fn picked(&self) -> Option<usize> {
        (self.window.picked < self.rows.len()).then_some(self.window.picked)
    }

    /// Move the cursor one row, and keep it inside the box.
    pub(crate) fn step(&mut self, down: bool) {
        self.window.step(self.rows.len(), self.room, down);
        self.follow();
    }

    /// Scroll the box until the row the cursor is on is inside it.
    pub(crate) fn follow(&mut self) {
        let rows = &self.rows;
        let room = self.room;
        self.window.follow(|at| rows.get(at).map_or(1, lines), room);
    }

    /// Take a new terminal height: the box may now hold a different number of rows.
    pub(crate) fn resize(&mut self, height: u16) {
        self.room = room(height);
        self.follow();
    }

    /// The rows the box draws, and how many screen rows they take.
    fn visible(&self) -> (Vec<(usize, &PickItem)>, usize) {
        let mut used = 0;
        let mut rows = Vec::new();
        for (index, row) in self.rows.iter().enumerate().skip(self.window.first) {
            let height = lines(row);
            // The first row is drawn even when it is taller than the box, so a
            // terminal too short for one two-line row still shows something.
            if used + height > self.room && !rows.is_empty() {
                break;
            }
            used += height;
            rows.push((index, row));
        }
        (rows, used)
    }
}

/// A row is one screen row, or two when it carries a second line.
fn lines(item: &PickItem) -> usize {
    if item.detail.is_some() { 2 } else { 1 }
}

/// The rows the box has room for on a terminal `height` rows tall.
///
/// The box keeps clear of the title and status rows, which belong to the surface
/// rather than to a command, and of its own two edges.
pub(crate) fn room(height: u16) -> usize {
    let margin = (MARGIN as u16).min(height / 2);
    (height.saturating_sub(margin * 2) as usize)
        .saturating_sub(2)
        .max(1)
}

/// The box's own rect inside `area`: centred, wide enough for what it holds, and
/// never taller than the terminal it is drawn in.
pub(crate) fn boxed(area: Rect, picker: &Picker) -> Rect {
    let outer = outer(area);
    let widest = picker
        .rows
        .iter()
        .map(|row| {
            let trailing = row
                .trailing
                .as_deref()
                .map_or(0, |trailing| list::cells(trailing) + list::GAP);
            2 + 1 + list::cells(&row.label) + trailing + 1 + 2
        })
        .chain(std::iter::once(5 + list::cells(&picker.title)))
        .max()
        .unwrap_or(0);
    let (_, used) = picker.visible();
    let width = (widest as u16).clamp(8.min(outer.width.max(1)), outer.width.max(1));
    let height = ((used + 2) as u16).clamp(3.min(outer.height.max(1)), outer.height.max(1));
    Rect {
        x: outer.x + outer.width.saturating_sub(width) / 2,
        y: outer.y + outer.height.saturating_sub(height) / 2,
        width,
        height,
    }
}

/// The part of the terminal a box may cover.
fn outer(area: Rect) -> Rect {
    let margin = (MARGIN as u16).min(area.height / 2);
    Rect {
        x: area.x,
        y: area.y.saturating_add(margin),
        width: area.width,
        height: area.height.saturating_sub(margin * 2),
    }
}

/// Draw the box over whatever is behind it, and the rows it is showing.
pub(crate) fn draw(frame: &mut Frame<'_>, area: Rect, picker: &Picker, palette: &Palette) {
    let area = boxed(area, picker);
    if area.width < 6 || area.height < 3 {
        return;
    }
    frame.render_widget(Clear, area);
    let width = area.width as usize;
    let dim = palette.style(Role::Dim);
    let (rows, _) = picker.visible();
    let mut drawn: Vec<Line<'static>> = Vec::with_capacity(area.height as usize);
    // The question belongs on the edge, so no row of the box is spent saying what
    // is being asked.
    let title = list::fit(&picker.title, width.saturating_sub(5));
    let rule = width.saturating_sub(5 + list::cells(&title));
    drawn.push(Line::from(vec![
        Span::styled("╭ ".to_owned(), dim),
        Span::styled(title, palette.style(Role::Prose)),
        Span::styled(format!(" {}", "─".repeat(rule)), dim),
        Span::styled("╮", dim),
    ]));
    for (index, row) in rows {
        let selected = index == picker.window.picked;
        drawn.push(line(width, row, selected, palette));
        if let Some(detail) = &row.detail {
            drawn.push(detail_line(width, detail, selected, palette));
        }
    }
    drawn.push(list::edge('╰', '╯', width, dim));
    frame.render_widget(Paragraph::new(drawn), area);
}

/// One row of the list: the label, and what the row is known by against the right
/// edge.
fn line(width: usize, row: &PickItem, selected: bool, palette: &Palette) -> Line<'static> {
    let inner = width.saturating_sub(2);
    // The trailing column gives up its cells before the label does: it is there to
    // say which row this is, and the label is the row.
    let trailing = row
        .trailing
        .as_deref()
        .map(|trailing| {
            let room = inner.saturating_sub(LABEL + 4);
            list::fit(trailing, room)
        })
        .unwrap_or_default();
    let label_room = inner.saturating_sub(2 + list::cells(&trailing) + list::GAP);
    let left = vec![Span::styled(
        list::fit(&row.label, label_room),
        palette.style(Role::Prose),
    )];
    let right = if trailing.is_empty() {
        Vec::new()
    } else {
        vec![Span::styled(trailing, palette.style(Role::Dim))]
    };
    list::row(width, left, right, selected, palette)
}

/// A row's second line: fainter than the label, and never carrying the mark, so
/// the marked row is one row of the box rather than two.
fn detail_line(width: usize, detail: &str, selected: bool, palette: &Palette) -> Line<'static> {
    let inner = width.saturating_sub(2);
    let text = list::fit(detail, inner.saturating_sub(2));
    let pad = inner.saturating_sub(1 + list::cells(&text));
    let mut spans = vec![
        Span::styled("│", palette.style(Role::Dim)),
        Span::raw(" "),
        Span::styled(text, palette.style(Role::Faint)),
        Span::raw(" ".repeat(pad)),
        Span::styled("│", palette.style(Role::Dim)),
    ];
    if selected {
        let fill = palette.style(Role::Selected);
        let last = spans.len() - 1;
        for span in spans.get_mut(1..last).unwrap_or_default() {
            span.style = span.style.patch(fill);
        }
    }
    Line::from(spans)
}
