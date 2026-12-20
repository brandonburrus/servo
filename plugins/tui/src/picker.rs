//! The list a slash command asks the person to choose from.
//!
//! It is drawn over the transcript rather than into it: a choice is not part of
//! the conversation, and the transcript is still the thing behind it. The box takes
//! its rows from the shared list, so the row a person is on is marked the way the
//! command list marks one — the fill and a brighter left edge, and nothing else.
//!
//! The box sits in the middle of the transcript's own band: under the title, above
//! the field. The rows the surface's chrome needs are not the box's, so a long list
//! scrolls through a window instead of covering the field it was asked from. A box
//! that covers the field it was asked from is the bug this layout exists to prevent.
//!
//! Centred rather than hung from the top of the band, because a box is the surface
//! stopping to ask something and not the first line of the conversation: drawn on
//! the top row it reads as a block of the transcript that happened to arrive, and a
//! reader who has scrolled up would find the question somewhere they were not
//! looking.
//!
//! Held by the app, not by the command: the loop draws on a tick whether or not a
//! command is waiting, and the box has to be in the frame either way.

use crossterm::event::KeyCode;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use servo_agent_sdk::PickItem;

use crate::keymap::{KeyAction, Keymap};
use crate::list;
use crate::palette_style::PaletteStyle;
use servo_agent_sdk::palette::{Palette, Role};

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

    /// The same list with the cursor on `row`, or on its last row when there is
    /// no such row.
    pub(crate) fn at(mut self, row: usize) -> Self {
        self.window.picked = row.min(self.rows.len().saturating_sub(1));
        self.follow();
        self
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

    /// Which rows are on screen, when the list is longer than the box.
    fn range(&self, first: usize, last: usize) -> Option<String> {
        range(first, last, self.rows.len())
    }
}

/// Which of `total` rows are on screen, when there are more than the box holds. It
/// sits on the box's bottom edge, so the box says where it is without spending a
/// row, and every box that scrolls says it the same way.
pub(crate) fn range(first: usize, last: usize, total: usize) -> Option<String> {
    if first == 0 && last + 1 >= total {
        return None;
    }
    // Escaped so the range reads with the same dash (U+2013) the box has always
    // drawn it with, whatever a text editor does to the character.
    Some(format!("{}\u{2013}{} of {}", first + 1, last + 1, total))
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
/// It floats in the middle of the band in both directions: a list is something the
/// surface stopped to ask, so it is centred in the room it was given rather than
/// pinned to an edge of it, wherever in the transcript the reader had scrolled to.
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
        y: area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    }
}

/// Draw the box over whatever is behind it, and the rows it is showing.
pub(crate) fn draw(
    frame: &mut Frame<'_>,
    area: Rect,
    picker: &Picker,
    palette: &Palette,
    keymap: &Keymap,
) {
    let area = boxed(area, picker);
    if area.width < 8 || area.height < 3 {
        return;
    }
    frame.render_widget(Clear, area);
    // Clearing puts back the terminal's own background, which would leave a hole
    // in a page the theme paints: the box sits on the page like everything else.
    frame
        .buffer_mut()
        .set_style(area, palette.style(Role::Page));
    let width = area.width as usize;
    // The box draws exactly the rows it was given room for, between its edges, so
    // the bottom edge is on the last row of the box rather than below it.
    let capacity = area.height.saturating_sub(2) as usize;
    // One window, read once: the rows, the footer that counts them and the edges
    // that bound them all come from this answer, so the box cannot disagree with
    // itself about which rows it is showing.
    let shown = picker.shown(capacity);
    let first = shown.first().map_or(0, |(index, _)| *index);
    let last = shown.last().map_or(0, |(index, _)| *index);
    let mut drawn: Vec<Line<'static>> = Vec::with_capacity(area.height as usize);
    // The question belongs on the edge, so no row of the box is spent saying what
    // is being asked or which keys answer it.
    drawn.push(top(width, picker, &keys_line(keymap), palette));
    for (index, row) in shown {
        drawn.push(line(width, row, index == picker.window.picked, palette));
    }
    drawn.push(bottom(width, picker.range(first, last), palette));
    frame.render_widget(Paragraph::new(drawn), area);
}

/// One edge of the box, exactly `width` cells wide.
///
/// Every edge is built here and nowhere else, and the rule is what is left after the
/// corners and whatever the edge carries: a corner cannot land inside the rows' own
/// edge because nothing but this function decides where the edge ends. `ahead` sits
/// against the left corner, `behind` against the right one, and the rule fills
/// between them.
pub(crate) fn seam(
    corner: char,
    close: char,
    ahead: Vec<Span<'static>>,
    behind: Vec<Span<'static>>,
    width: usize,
    palette: &Palette,
) -> Line<'static> {
    let dim = palette.style(Role::Dim);
    let carried: usize = ahead
        .iter()
        .chain(behind.iter())
        .map(Span::width)
        .sum::<usize>()
        + 2;
    let rule = width.saturating_sub(carried);
    let mut spans = vec![Span::styled(corner.to_string(), dim)];
    spans.extend(ahead);
    spans.push(Span::styled("─".repeat(rule), dim));
    spans.extend(behind);
    spans.push(Span::styled(close.to_string(), dim));
    Line::from(spans)
}

/// The keys the box answers to, on its top edge so that no row of the box is spent
/// saying what to do with it: `↑↓ choose · Enter select · Esc cancel` until a person
/// moves one.
fn keys_line(keymap: &Keymap) -> String {
    let first = |action: KeyAction| keymap.first(action).map(|key| key.caps().join("+"));
    [
        moving(keymap, KeyAction::PickerPrevious, KeyAction::PickerNext)
            .map(|keys| format!("{keys} choose")),
        first(KeyAction::PickerChoose).map(|keys| format!("{keys} select")),
        first(KeyAction::PickerCancel).map(|keys| format!("{keys} cancel")),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" \u{b7} ")
}

/// How a box names the keys that move through it on its top edge: `\u{2191}\u{2193}` while
/// the arrows are the keys, otherwise the first key of each end, and the one end's
/// when only one has a key. Nothing when neither does, so the part is left out.
pub(crate) fn moving(keymap: &Keymap, previous: KeyAction, next: KeyAction) -> Option<String> {
    let first = |action: KeyAction| keymap.first(action).map(|key| key.caps().join("+"));
    let arrows = keymap
        .keys(previous)
        .iter()
        .any(|key| key.is_plain(KeyCode::Up))
        && keymap
            .keys(next)
            .iter()
            .any(|key| key.is_plain(KeyCode::Down));
    match arrows {
        true => Some("\u{2191}\u{2193}".to_owned()),
        false => match (first(previous), first(next)) {
            (Some(previous), Some(next)) => Some(format!("{previous}/{next}")),
            (Some(key), None) | (None, Some(key)) => Some(key),
            (None, None) => None,
        },
    }
}

/// The box's top edge: what is being chosen, the keys that choose it, and a rule
/// filling what is left.
fn top(width: usize, picker: &Picker, keys: &str, palette: &Palette) -> Line<'static> {
    let dim = palette.style(Role::Dim);
    // The question is the box; the keys are the same on every box. The rule gives
    // way first, then the keys, and the question is what stays.
    let with_keys = width > 8 + list::cells(&picker.title) + list::cells(keys);
    let question = match with_keys {
        true => picker.title.clone(),
        false => list::fit(&picker.title, width.saturating_sub(5)),
    };
    let mut ahead = vec![
        Span::raw(" "),
        Span::styled(question, palette.style(Role::Prose)),
    ];
    match with_keys {
        true => {
            ahead.push(Span::raw("  "));
            ahead.push(Span::styled(keys.to_owned(), dim));
            ahead.push(Span::raw(" "));
        }
        false => ahead.push(Span::raw(" ")),
    }
    seam('╭', '╮', ahead, Vec::new(), width, palette)
}

/// The box's bottom edge, with the rows on screen against its end when the list is
/// longer than the box.
pub(crate) fn bottom(width: usize, range: Option<String>, palette: &Palette) -> Line<'static> {
    let behind = match range.map(|range| list::fit(&range, width.saturating_sub(6))) {
        Some(marker) => vec![
            Span::raw(" "),
            Span::styled(marker, palette.style(Role::Faint)),
            Span::raw(" "),
        ],
        None => Vec::new(),
    };
    seam('╰', '╯', Vec::new(), behind, width, palette)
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
        .max(8)
        // The floor is a floor on a usable box, not a licence to draw past the edge
        // of one: a trailing column never takes the cells a row needs to have edges.
        .min(inner.saturating_sub(2 + list::GAP));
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

#[cfg(test)]
mod tests {
    use super::*;

    fn palette() -> &'static Palette {
        static ONCE: std::sync::OnceLock<Palette> = std::sync::OnceLock::new();
        ONCE.get_or_init(|| Palette::new(servo_agent_sdk::palette::Theme::dark(), true, false))
    }

    /// A list opens with the cursor where it is told to, scrolled into view, and a
    /// row past the end is the last row rather than nothing.
    #[test]
    fn a_list_opens_on_the_row_it_is_told_to() {
        let at = |row| Picker::new("Pick", sessions(12), 5).at(row);
        assert_eq!(at(0).picked(), Some(0));
        let late = at(9);
        assert_eq!(late.picked(), Some(9));
        assert!(
            (late.window.first..late.window.first + 5).contains(&9),
            "row 9 is inside the five rows shown: first is {}",
            late.window.first
        );
        assert_eq!(at(99).picked(), Some(11), "past the end is the last row");
        assert_eq!(
            Picker::new("Pick", Vec::new(), 5).at(3).picked(),
            None,
            "an empty list has no row to be on"
        );
    }

    /// A list the shape `/resume` hands the box: a label, what the row is known by,
    /// and a session id in the trailing column.
    fn sessions(count: usize) -> Vec<PickItem> {
        (0..count)
            .map(|at| {
                PickItem::new(format!("session {at} with a label long enough to be cut"))
                    .with_detail("Mar 2 · claude-sonnet-5".to_owned())
                    .with_trailing(format!("01JQ7ZK4X2M9V1T3B6C8D{at:04}"))
            })
            .collect()
    }

    const DEFAULT_KEYS: &str = "\u{2191}\u{2193} choose \u{b7} Enter select \u{b7} Esc cancel";

    /// The edge teaches the keys the box answers to, so it reads the keymap: the
    /// defaults are the line it has always carried, and a moved key is named.
    #[test]
    fn the_edge_names_the_keys_the_box_answers_to() {
        assert_eq!(keys_line(&Keymap::default()), DEFAULT_KEYS);

        let mut keys = Keymap::default_keys();
        keys[KeyAction::PickerNext as usize] = vec![crate::keymap::Key::parse("ctrl+n").unwrap()];
        keys[KeyAction::PickerPrevious as usize] =
            vec![crate::keymap::Key::parse("ctrl+p").unwrap()];
        assert_eq!(
            keys_line(&Keymap::from_keys(keys)),
            "Ctrl+P/Ctrl+N choose \u{b7} Enter select \u{b7} Esc cancel",
            "no arrow is bound, so the keys are named"
        );
    }

    /// The box is one width. Every edge and every row is exactly the box's, so a
    /// corner cannot land inside the rows' own edge and read as a second border.
    #[test]
    fn every_edge_and_every_row_is_the_boxes_own_width() {
        let open = Picker::new("Resume which session?", sessions(41), 10);
        for width in 8..=200 {
            assert_eq!(
                top(width, &open, DEFAULT_KEYS, palette()).width(),
                width,
                "top at {width}"
            );
            assert_eq!(
                bottom(width, open.range(0, 9), palette()).width(),
                width,
                "bottom at {width}"
            );
            assert_eq!(
                bottom(width, None, palette()).width(),
                width,
                "short bottom at {width}"
            );
            for (at, row) in open.rows.iter().enumerate() {
                assert_eq!(
                    line(width, row, at == 0, palette()).width(),
                    width,
                    "row at {width}"
                );
            }
        }
    }

    /// The box is centred in the band it covers rather than hung from its top: the
    /// same list in a tall band sits halfway down it, and a band too short for the
    /// box is filled by it and centred as far as there is room to centre.
    #[test]
    fn the_box_is_centred_in_the_band_it_covers() {
        let open = Picker::new("Resume which session?", sessions(3), 10);
        let drawn = boxed(Rect::new(10, 4, 80, 30), &open);
        assert_eq!(drawn.width, 80, "a list this wide takes the band's width");
        assert_eq!(drawn.height, 5, "three rows between two edges");
        assert_eq!(drawn.y, 4 + (30 - 5) / 2, "halfway down the band");
        assert_eq!(drawn.x, 10);
        let short = boxed(Rect::new(0, 2, 40, 3), &open);
        assert_eq!(short.y, 2, "a band with no room to spare starts at its own");
        assert_eq!(short.height, 3);
    }

    /// A frame shorter than the room the terminal last reported draws a pulled-up
    /// window rather than a cut one, so the row the cursor is on is never the row
    /// that falls off — the case a resize leaves behind for one frame.
    #[test]
    fn a_short_frame_pulls_the_window_up_rather_than_cutting_the_cursor() {
        let mut open = Picker::new("Resume which session?", sessions(41), 10);
        // The list wraps, so the last row is one short of a full lap.
        for _ in 0..40 {
            open.step(true);
        }
        let shown = open.shown(3);
        let rows: Vec<usize> = shown.iter().map(|(index, _)| *index).collect();
        assert_eq!(rows, vec![38, 39, 40]);
        assert_eq!(open.range(38, 40).as_deref(), Some("39–41 of 41"));
    }

    /// A row's trailing column gives up its cells before the label does, and both
    /// ends of an id survive the cut.
    #[test]
    fn the_trailing_column_gives_way_before_the_label() {
        let row = PickItem::new("fix the flaky retry budget".to_owned())
            .with_trailing("01JQ7ZK4X2M9V1T3B6C8D0F4GH".to_owned());
        let drawn: String = line(40, &row, false, palette())
            .spans
            .iter()
            .map(|span| span.content.clone())
            .collect();
        // The label is cut from its end and the id from its middle: what an id is
        // known by is both of its ends.
        assert!(drawn.contains("fix the flaky retry b…"), "{drawn}");
        assert!(drawn.contains("01JQ7Z…0F4GH"), "{drawn}");
    }
}
