//! The list a slash command asks the person to choose from.
//!
//! It is drawn over the transcript rather than into it: a choice is not part of
//! the conversation, and the transcript is still the thing behind it. The box takes
//! its rows from the shared list, so the row a person is on is marked the way the
//! command list marks one — the fill and a brighter left edge, and nothing else.
//!
//! The box sits in the transcript's own band: under the title, above the field.
//! The rows the surface's chrome needs are not the box's, so a long list scrolls
//! through a window instead of covering the field it was asked from. A box that
//! covers the field it was asked from is the bug this layout exists to prevent.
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

/// The most rows the box shows at once. A list to scroll through is a list to
/// read, and choosing which session to resume is not a reading task.
const SHOWN: usize = 10;

/// The narrowest a row's label is allowed to be before the trailing column gives
/// up its width instead: a column of ids is worth less than the names they belong
/// to, so the names are the last thing cut.
const LABEL: usize = 12;

/// The least room a row's detail is worth drawing in: a date, its separator and a
/// few cells of model. Below this the detail is a dangling `·` and an ellipsis,
/// which is a row saying it has no room rather than a row saying what it is.
const DETAIL: usize = 14;

/// The rows the surface needs for itself, from the top of the frame: the title, the
/// blank row above the field, the field's three, the blank below it, and the status
/// row's one.
const CHROME: u16 = 1 + 1 + 3 + 1 + 1;

/// The keys the box answers to, on its top edge so that no row of the box is spent
/// saying what to do with it.
const KEYS: &str = "↑↓ choose · Enter select · Esc cancel";

/// A list of rows, one of which `Enter` takes.
pub(crate) struct Picker {
    /// What is being chosen, drawn on the box's top edge.
    pub(crate) title: String,
    pub(crate) rows: Vec<PickItem>,
    /// The row the cursor is on, and the first row the box draws.
    pub(crate) window: list::Window,
    /// The rows the box has room for, which is what scrolling is measured in. Set
    /// from the terminal when the box opens and again when it changes size.
    pub(crate) room: usize,
}

impl Picker {
    pub(crate) fn new(title: &str, rows: Vec<PickItem>, room: usize) -> Self {
        Self {
            title: title.to_owned(),
            rows,
            window: list::Window::default(),
            room: room.clamp(1, SHOWN),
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
        let room = self.room.max(1);
        // A row of this box is one line, which is the whole of what the shared
        // window needs to know to bring the cursor's row into view.
        self.window.follow(|_| 1, room);
        // A list that lost rows keeps the window inside it, and a list shorter
        // than the box starts at its first row.
        self.window.first = self.window.first.min(self.rows.len().saturating_sub(room));
    }

    /// Take a new terminal height: the box may now hold a different number of rows.
    pub(crate) fn resize(&mut self, height: u16) {
        self.room = room(height);
        self.follow();
    }

    /// The rows the box draws, with the index each one has in the list.
    fn visible(&self) -> Vec<(usize, &PickItem)> {
        self.shown(self.room)
    }

    /// The rows the box draws when it has `capacity` rows of content to spend.
    ///
    /// The window the cursor scrolled to is what is drawn, unless the frame is
    /// shorter than the room the terminal last reported — a resize that has not
    /// reached the box yet. Then the window is pulled up rather than cut, so the row
    /// the cursor is on is the one thing that is never the row that falls off.
    fn shown(&self, capacity: usize) -> Vec<(usize, &PickItem)> {
        let len = self.rows.len();
        let room = capacity.min(self.room).max(1);
        let mut first = self.window.first.min(len);
        if first + room <= self.window.picked {
            first = (self.window.picked + 1).saturating_sub(room);
        }
        first = first.min(len.saturating_sub(room));
        let end = (first + room).min(len);
        self.rows
            .iter()
            .enumerate()
            .skip(first)
            .take(end.saturating_sub(first))
            .collect()
    }

    /// Which rows are on screen, when the list is longer than the box. It sits on
    /// the box's bottom edge, so the box says where it is without spending a row.
    fn range(&self) -> Option<String> {
        if self.rows.len() <= self.room {
            return None;
        }
        let first = self.window.first + 1;
        let last = (self.window.first + self.room).min(self.rows.len());
        Some(format!("{first}–{last} of {}", self.rows.len()))
    }
}

/// The rows the box has room for on a terminal `height` rows tall.
///
/// The box keeps clear of the title, the field and the status row, which belong to
/// the surface rather than to a command, and of its own two edges. It is worked
/// from the terminal rather than from the frame because a box is moved through
/// between frames, and a row that scrolls is scrolling through a band the next
/// frame has not been given yet.
pub(crate) fn room(height: u16) -> usize {
    let spare = height.saturating_sub(CHROME + 2);
    (spare as usize).clamp(1, SHOWN)
}

/// The cells one row needs at its narrowest: two edges, a space each side, what
/// runs from the left, and what is held against the right.
fn needed(row: &PickItem) -> usize {
    let detail = row
        .detail
        .as_deref()
        .map_or(0, |detail| list::GAP + list::cells(detail));
    let trailing = row
        .trailing
        .as_deref()
        .map_or(0, |trailing| list::GAP + list::cells(trailing));
    4 + list::cells(&row.label) + detail + trailing
}

/// The box's own rect inside `area`, which is the transcript's band: what the box
/// may cover, and all it may cover.
///
/// It hangs from the top of the band rather than floating in the middle of it: a
/// list is read downwards, so its rows start where the transcript starts.
pub(crate) fn boxed(area: Rect, picker: &Picker) -> Rect {
    let room = picker.visible().len() + 2;
    let widest = picker
        .rows
        .iter()
        .map(needed)
        .chain(std::iter::once(4 + list::cells(&picker.title)))
        .max()
        .unwrap_or(0);
    let width = (widest as u16).min(area.width).max(area.width.min(8));
    let height = (room as u16).min(area.height).max(area.height.min(3));
    Rect {
        x: area.x + area.width.saturating_sub(width) / 2,
        y: area.y,
        width,
        height,
    }
}

/// Draw the box over whatever is behind it, and the rows it is showing.
pub(crate) fn draw(frame: &mut Frame<'_>, area: Rect, picker: &Picker, palette: &Palette) {
    let area = boxed(area, picker);
    if area.width < 8 || area.height < 3 {
        return;
    }
    frame.render_widget(Clear, area);
    let width = area.width as usize;
    // The box draws exactly the rows it was given room for, between its edges, so
    // the bottom edge is on the last row of the box rather than below it.
    let capacity = area.height.saturating_sub(2) as usize;
    let mut drawn: Vec<Line<'static>> = Vec::with_capacity(area.height as usize);
    // The question belongs on the edge, so no row of the box is spent saying what
    // is being asked or which keys answer it.
    drawn.push(top(width, picker, palette));
    for (index, row) in picker.shown(capacity) {
        drawn.push(line(width, row, index == picker.window.picked, palette));
    }
    drawn.push(bottom(width, picker, palette));
    frame.render_widget(Paragraph::new(drawn), area);
}

/// The box's top edge: what is being chosen, the keys that choose it, and a rule
/// filling what is left.
fn top(width: usize, picker: &Picker, palette: &Palette) -> Line<'static> {
    let dim = palette.style(Role::Dim);
    // The question is the box; the keys are the same on every box. The rule gives
    // way first, then the keys, and the question is what stays.
    let with_keys = width > 8 + list::cells(&picker.title) + list::cells(KEYS);
    let question = match with_keys {
        true => picker.title.clone(),
        false => list::fit(&picker.title, width.saturating_sub(5)),
    };
    let keys = with_keys.then_some(KEYS);
    let used = 3 + list::cells(&question) + keys.map_or(1, |keys| 3 + list::cells(keys));
    let rule = width.saturating_sub(used + 1);
    let mut spans = vec![
        Span::styled("╭ ".to_owned(), dim),
        Span::styled(question, palette.style(Role::Prose)),
    ];
    match keys {
        Some(keys) => {
            spans.push(Span::raw("  "));
            spans.push(Span::styled(keys.to_owned(), dim));
            spans.push(Span::raw(" "));
        }
        None => spans.push(Span::raw(" ")),
    }
    spans.push(Span::styled("─".repeat(rule), dim));
    spans.push(Span::styled("╮", dim));
    Line::from(spans)
}

/// The box's bottom edge, with the rows on screen against its end when the list is
/// longer than the box.
fn bottom(width: usize, picker: &Picker, palette: &Palette) -> Line<'static> {
    let dim = palette.style(Role::Dim);
    let marker = picker
        .range()
        .map(|range| list::fit(&range, width.saturating_sub(6)));
    let used = marker.as_ref().map_or(0, |marker| 3 + list::cells(marker));
    let rule = width.saturating_sub(2 + used);
    let mut spans = vec![
        Span::styled("╰".to_owned(), dim),
        Span::styled("─".repeat(rule), dim),
    ];
    if let Some(marker) = marker {
        spans.push(Span::raw(" "));
        spans.push(Span::styled(marker, palette.style(Role::Faint)));
        spans.push(Span::raw(" "));
    }
    spans.push(Span::styled("╯", dim));
    Line::from(spans)
}

/// One row of the list: the label, what the row is known by beside it, and the
/// column it is known by against the right edge.
fn line(width: usize, row: &PickItem, selected: bool, palette: &Palette) -> Line<'static> {
    let inner = width.saturating_sub(2);
    // The trailing column gives up its cells before the label does, and keeps both
    // its ends when it does: an id cut in the middle still reads as an id. It never
    // takes more than a third of the row however long it is, because a column of
    // ids wider than that is a column of ids with no names beside them.
    let room = inner
        .saturating_sub(LABEL + list::GAP + 2)
        .min(inner / 3)
        .max(8);
    let trailing = row
        .trailing
        .as_deref()
        .map(|trailing| list::mid(trailing, room))
        .unwrap_or_default();
    let held = match trailing.is_empty() {
        true => 0,
        false => list::GAP + list::cells(&trailing),
    };
    let left_room = inner.saturating_sub(2 + held);
    let label = list::fit(&row.label, left_room);
    // What the row is known by is a second word, not a second column: a detail with
    // no room for more than its own ellipsis says nothing and takes the label's
    // cells to say it.
    let detail = row
        .detail
        .as_deref()
        .map(|_| left_room.saturating_sub(list::cells(&label) + list::GAP))
        .filter(|room| *room >= DETAIL)
        .map(|room| list::fit(row.detail.as_deref().unwrap_or_default(), room))
        .unwrap_or_default();
    let mut left = vec![Span::styled(label, palette.style(Role::Prose))];
    if !detail.is_empty() {
        left.push(Span::raw(" ".repeat(list::GAP)));
        left.push(Span::styled(detail, palette.style(Role::Faint)));
    }
    let right = match trailing.is_empty() {
        true => Vec::new(),
        false => vec![Span::styled(trailing, palette.style(Role::Dim))],
    };
    list::row(width, left, right, selected, palette)
}
