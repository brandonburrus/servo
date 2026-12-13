//! One row of a boxed list, and the window a list longer than its box scrolls
//! through.
//!
//! Two boxes on this surface hold lists: the command list the field opens while a
//! line is still naming a command, and the picker a slash command asks for. What
//! they hold differs and how a row is drawn does not — an edge, what runs from the
//! left, what is held against the right, and a mark on the row the person is on.
//! Sharing the row is what keeps a choice looking like the same kind of object in
//! both places, and it is the reason a change to one is a change to the other.

use ratatui::style::Style;
use ratatui::text::{Line, Span};

use crate::palette::{Palette, Role};

/// The columns between what a row says and what it holds against the right edge,
/// at the least. A row narrower than this gives the gap up before the content.
pub(crate) const GAP: usize = 2;

/// One border row, from `left` to `right` with a rule between them.
pub(crate) fn edge(left: char, right: char, width: usize, style: Style) -> Line<'static> {
    Line::from(Span::styled(
        format!("{left}{}{right}", "─".repeat(width.saturating_sub(2))),
        style,
    ))
}

/// One row: `left` against the edge, `right` against the other one.
///
/// The selected row is marked by the fill and by a brighter left edge, and by
/// nothing else: its right edge stays like every other row's, so the mark reads as
/// pointing into the row rather than boxing it. Two signals for one state — a glyph
/// and a fill — would be one too many.
pub(crate) fn row(
    width: usize,
    left: Vec<Span<'static>>,
    right: Vec<Span<'static>>,
    selected: bool,
    palette: &Palette,
) -> Line<'static> {
    let prose = palette.style(Role::Prose);
    let dim = palette.style(Role::Dim);
    let inner = width.saturating_sub(2);
    let between = |left: &[Span<'_>], right: &[Span<'_>]| -> usize {
        let left: usize = left.iter().map(Span::width).sum();
        let right: usize = right.iter().map(Span::width).sum();
        inner.saturating_sub(2 + left + right)
    };
    let gap = between(&left, &right);
    let mut spans = vec![
        Span::styled(
            "│",
            if selected {
                prose.patch(palette.style(Role::Selected))
            } else {
                dim
            },
        ),
        Span::raw(" "),
    ];
    spans.extend(left);
    if !right.is_empty() {
        spans.push(Span::raw(" ".repeat(gap)));
        spans.extend(right);
    }
    spans.push(Span::raw(" "));
    spans.push(Span::styled("│", dim));
    if selected {
        // Everything inside the edges takes the fill; the right edge does not, so
        // the mark is the left bar and the fill together.
        let fill = palette.style(Role::Selected);
        let last = spans.len() - 1;
        for span in spans.get_mut(1..last).unwrap_or_default() {
            span.style = span.style.patch(fill);
        }
    }
    Line::from(spans)
}

/// A row's content cut to fit, with the mark that says it was cut.
pub(crate) fn fit(text: &str, room: usize) -> String {
    if room == 0 {
        return String::new();
    }
    if cells(text) <= room {
        return text.to_owned();
    }
    let kept: String = text.chars().take(room - 1).collect();
    format!("{kept}…")
}

/// The cells a string takes, which is what a row's arithmetic is in.
pub(crate) fn cells(text: &str) -> usize {
    Line::from(text).width()
}

/// Which row a list is on, and which row its box starts at.
///
/// Held by the list rather than by the box: a list is moved through before it is
/// drawn, and which rows are on the screen is the answer to where the cursor went.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Window {
    /// The row the cursor is on, counted in the list's own rows.
    pub(crate) picked: usize,
    /// The first row the box draws.
    pub(crate) first: usize,
}

impl Window {
    /// Move the cursor one row, wrapping so holding the key does not dead-end,
    /// and scroll the window so the row it landed on is in it.
    pub(crate) fn step(&mut self, len: usize, height: usize, down: bool) {
        if len == 0 {
            return;
        }
        self.picked = if down {
            (self.picked + 1) % len
        } else {
            (self.picked + len - 1) % len
        };
        if self.picked < self.first {
            self.first = self.picked;
        } else if self.picked >= self.first + height {
            self.first = self.picked + 1 - height;
        }
    }

    /// Scroll until the cursor's row is the last one the box has room for.
    ///
    /// `lines` is how many rows of the box `row` takes, since a row that carries a
    /// second line is two of them.
    pub(crate) fn follow(&mut self, visible: impl Fn(usize) -> usize, room: usize) {
        if self.picked < self.first {
            self.first = self.picked;
        }
        while self.first < self.picked {
            let taken: usize = (self.first..=self.picked).map(&visible).sum();
            if taken <= room {
                return;
            }
            self.first += 1;
        }
    }
}
