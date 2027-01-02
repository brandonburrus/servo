//! What the mouse selected, as it is drawn and as it is copied.
//!
//! In the conversation a selection is of its rows, which may be above or under the screen, and
//! its text is the line as it was written. Anywhere else it is of the cells of the screen,
//! inside the box where it began.

use std::ops::Range;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Line;
use servo_agent_plugin_sdk::palette::{Palette, Role};

use super::scroll::{Pos, Sheet};
use super::{Anchor, Hits, gutter, mixed};
use crate::cells;
use crate::palette_style::PaletteStyle;
use crate::rows::{Said, joined};
use crate::selecting::{Chosen, Selection};

/// How much of the accent is laid over what is selected.
const SHARE: f32 = 0.34;

/// A cell of a row of the transcript.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Place {
    anchor: Anchor,
    column: usize,
}

impl Place {
    fn at(self) -> (usize, usize, usize) {
        (self.anchor.block, self.anchor.row, self.column)
    }
}

/// What a draw says of the selection.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Selected {
    /// Where the mouse is now.
    pub(crate) to: Option<Place>,
    /// The words, once it was let go.
    pub(crate) text: Option<String>,
    /// The cells of the conversation to light up.
    pub(super) lit: Vec<Rect>,
}

/// The place at a cell of the screen, or the nearest one to it, where `anchors` are the rows
/// of `area`.
pub(super) fn place(anchors: &[Option<Anchor>], area: Rect, (x, y): (u16, u16)) -> Option<Place> {
    let row = usize::from(y.saturating_sub(area.y));
    let column = usize::from(x.saturating_sub(area.x));
    if y >= area.y
        && let Some(anchor) = anchors.get(row).copied().flatten()
    {
        return Some(Place { anchor, column });
    }
    let known = |from: usize| anchors.iter().skip(from).copied().flatten();
    if let Some(anchor) = known(row).next() {
        return Some(Place { anchor, column: 0 });
    }
    let anchor = known(0).last()?;
    Some(Place {
        anchor,
        column: usize::MAX - 1,
    })
}

/// The columns of the row at `anchor` that are between two places.
fn columns(anchor: Anchor, from: Place, to: Place) -> Option<Range<usize>> {
    let at = |place: Place| (place.anchor.block, place.anchor.row);
    let here = (anchor.block, anchor.row);
    if here < at(from) || here > at(to) {
        return None;
    }
    let start = if here == at(from) { from.column } else { 0 };
    let end = if here == at(to) {
        to.column + 1
    } else {
        usize::MAX
    };
    Some(start..end)
}

/// What is selected of the transcript, and the cells to light up. `visible` are the rows that
/// are drawn.
pub(super) fn rows(
    sheet: &mut Sheet<'_>,
    selection: &Selection,
    hits: &Hits,
    visible: &[Line<'_>],
) -> Option<Selected> {
    let Chosen::Rows { from, to } = selection.chosen else {
        return None;
    };
    let pointer = selection.pointer();
    let to = pointer.and_then(|(x, y)| hits.place(x, y)).unwrap_or(to);
    let (first, last) = if from.at() <= to.at() {
        (from, to)
    } else {
        (to, from)
    };
    let text = selection.is_let_go().then(|| read(sheet, first, last));
    let area = hits.area;
    let lit = visible.iter().zip(&hits.anchors).zip(area.y..);
    let lit = lit.filter_map(|((line, anchor), y)| {
        let chosen = columns((*anchor)?, first, last)?;
        let columns = Said::of(line, gutter()).columns(&chosen)?;
        let lit = Rect {
            x: area.x.saturating_add(columns.start as u16),
            y,
            width: (columns.end - columns.start) as u16,
            height: 1,
        };
        Some(lit.intersection(area))
    });
    Some(Selected {
        to: Some(to),
        text,
        lit: lit.collect(),
    })
}

/// The words between two places.
fn read(sheet: &mut Sheet<'_>, from: Place, to: Place) -> String {
    let unit = |sheet: &mut Sheet<'_>, place: Place| sheet.resolve(place.anchor).map(|at| at.unit);
    let (Some(first), Some(last)) = (unit(sheet, from), unit(sheet, to)) else {
        return String::new();
    };
    let mut rows = Vec::new();
    for unit in first..=last {
        let laid = sheet.shown(unit);
        for (row, line) in laid.iter().enumerate() {
            let anchor = sheet.anchor(Pos { unit, row });
            if let Some(chosen) = anchor.and_then(|anchor| columns(anchor, from, to)) {
                rows.push((Said::of(line, gutter()), chosen));
            }
        }
    }
    joined(rows)
}

/// Light the selection up when it is of the cells of the screen, and read them.
pub(super) fn cells(
    buffer: &mut Buffer,
    selection: &Selection,
    palette: &Palette,
) -> Option<Selected> {
    let Chosen::Cells { from, to } = selection.chosen else {
        return None;
    };
    let inside = inside(buffer, from);
    let held = |(x, y): (u16, u16)| {
        (
            y.clamp(inside.y, inside.bottom() - 1),
            x.clamp(inside.x, inside.right() - 1),
        )
    };
    let (from, to) = (held(from), held(to));
    let (from, to) = (from.min(to), from.max(to));
    let rows: Vec<_> = (from.0..=to.0)
        .map(|y| {
            let start = if y == from.0 { from.1 } else { inside.x };
            let end = if y == to.0 { to.1 + 1 } else { inside.right() };
            (y, Said::drawn(symbols(buffer, y, inside.x..end)), start)
        })
        .collect();
    // The margin of the page is none of its words.
    let margin = rows
        .iter()
        .filter_map(|(_, said, start)| said.first().filter(|first| usize::from(*start) <= *first))
        .min()
        .unwrap_or(0);
    let rows = rows
        .into_iter()
        .map(|(y, said, start)| (y, said, margin.max(start.into())..usize::MAX));
    let rows: Vec<_> = rows.collect();
    let lit = rows.iter().filter_map(|(y, said, chosen)| {
        let columns = said.columns(chosen)?;
        Some(Rect {
            x: columns.start as u16,
            y: *y,
            width: (columns.end - columns.start) as u16,
            height: 1,
        })
    });
    let lit: Vec<_> = lit.collect();
    paint(buffer, &lit, palette);
    let text = selection
        .is_let_go()
        .then(|| joined(rows.into_iter().map(|(_, said, chosen)| (said, chosen))));
    Some(Selected {
        text,
        ..Selected::default()
    })
}

/// What is drawn in `columns` of a row, without the second cell of what is wide.
fn symbols(
    buffer: &Buffer,
    y: u16,
    columns: Range<u16>,
) -> impl Iterator<Item = (usize, &str)> + '_ {
    let mut x = columns.start;
    std::iter::from_fn(move || {
        let at = x;
        let symbol = (at < columns.end).then(|| buffer[(at, y)].symbol())?;
        x += cells::width(symbol).max(1) as u16;
        Some((at.into(), symbol))
    })
}

/// The inside of the box that `from` is in, or the whole screen.
fn inside(buffer: &Buffer, (x, y): (u16, u16)) -> Rect {
    let whole = buffer.area;
    let (x, y) = (x.min(whole.right() - 1), y.min(whole.bottom() - 1));
    let is_side = |at: &u16| matches!(buffer[(*at, y)].symbol(), "│" | "┃" | "║");
    let left = (whole.x..x).rev().find(is_side);
    let right = (x + 1..whole.right()).find(is_side);
    let (Some(left), Some(right)) = (left, right) else {
        // One line parts two halves of the screen.
        let left = left.map_or(whole.x, |at| at + 1);
        let right = right.unwrap_or(whole.right());
        return Rect {
            x: left,
            width: right - left,
            ..whole
        };
    };
    let goes_on = |at: &u16| {
        let side = |x| matches!(buffer[(x, *at)].symbol(), "│" | "┃" | "║");
        side(left) && side(right)
    };
    let top = (whole.y..y).rev().take_while(goes_on).last().unwrap_or(y);
    let bottom = (y + 1..whole.bottom()).take_while(goes_on).last();
    Rect {
        x: left + 1,
        y: top,
        width: (right - left - 1).max(1),
        height: bottom.unwrap_or(y) - top + 1,
    }
}

/// Lay the accent over `lit`, or turn the colors around where the terminal has no others.
pub(super) fn paint(buffer: &mut Buffer, lit: &[Rect], palette: &Palette) {
    let fill = match (palette.ground(), palette.style(Role::Accent).fg) {
        (Some(page), Some(Color::Rgb(r, g, b))) => Style::new().bg(mixed((r, g, b), page, SHARE)),
        _ => Style::new().add_modifier(Modifier::REVERSED),
    };
    for area in lit {
        buffer.set_style(area.intersection(buffer.area), fill);
    }
}
