//! One row of a boxed list, and the window a list longer than its box scrolls
//! through.
//!
//! Two boxes on this surface hold lists: the command list the field opens while a
//! line is still naming a command, and the picker a slash command asks for. What
//! they hold differs and how a row is drawn does not — an edge, what runs from the
//! left, what is held against the right, and a mark on the row the person is on.
//! Sharing the row is what keeps a choice looking like the same kind of object in
//! both places, and it is the reason a change to one is a change to the other.

use std::ops::Range;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthChar;

use servo_agent_sdk::palette::{Palette, Role};

use crate::keymap::Scroll;
use crate::palette_style::PaletteStyle;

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

/// A border row that names what the box holds: `╭─ Files ────╮`.
///
/// A box too narrow for its name is the plain edge, because a name that does not
/// fit is worth less than an edge that is the box's own width.
pub(crate) fn titled_edge(
    left: char,
    right: char,
    width: usize,
    title: &str,
    style: Style,
) -> Line<'static> {
    // The corner, a rule cell, a space either side of the name, and at least one
    // rule cell before the other corner.
    let spent = cells(title) + 6;
    if width < spent {
        return edge(left, right, width, style);
    }
    Line::from(Span::styled(
        format!("{left}─ {title} {}{right}", "─".repeat(width - spent + 1)),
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
    // Neither side runs over the edge: the end of the row gives way first, as far as the start
    // needs it, and then the start.
    let wide = |spans: &[Span<'_>]| spans.iter().map(Span::width).sum::<usize>();
    let room = inner.saturating_sub(2);
    let apart = |right: &[Span<'_>]| usize::from(!right.is_empty()) * GAP;
    let right = match wide(&left) + wide(&right) > room {
        true => fit_spans(right, room.saturating_sub(wide(&left).min(room / 2) + GAP)),
        false => right,
    };
    let left = match wide(&left) + wide(&right) > room {
        true => fit_spans(left, room.saturating_sub(wide(&right) + apart(&right))),
        false => left,
    };
    let between = |left: &[Span<'_>], right: &[Span<'_>]| -> usize {
        let left: usize = left.iter().map(Span::width).sum();
        let right: usize = right.iter().map(Span::width).sum();
        inner.saturating_sub(2 + left + right)
    };
    let gap = between(&left, &right);
    let mut spans = vec![
        Span::styled("│", if selected { prose } else { dim }),
        Span::raw(" "),
    ];
    spans.extend(left);
    // The gap is filled whether or not a right column lands in it: a row with
    // nothing to hold against its end is still the width of the box, or the right
    // edge of the box moves in to meet the words.
    spans.push(Span::raw(" ".repeat(gap)));
    spans.extend(right);
    spans.push(Span::raw(" "));
    spans.push(Span::styled("│", dim));
    if selected {
        // Everything inside the edges takes the fill and the edges do not: a line is drawn in
        // the middle of its cell, so a filled edge would stand out of the box by half a cell.
        let fill = palette.style(Role::Selected);
        let last = spans.len() - 1;
        for span in spans.get_mut(1..last).unwrap_or_default() {
            span.style = span.style.patch(fill);
        }
    }
    Line::from(spans)
}

/// Mark `rows` of the box at `area`, counted from the one under its top edge, as the ones the
/// person is on: the same marks as in [`row`], for a box that is already drawn.
pub(crate) fn select(buffer: &mut Buffer, area: Rect, rows: Range<usize>, palette: &Palette) {
    let fill = palette.style(Role::Selected);
    let inside = area.height.saturating_sub(2);
    for row in rows.start as u16..(rows.end as u16).min(inside) {
        let line = Rect::new(area.x, area.y + 1 + row, area.width, 1).intersection(buffer.area);
        let edge = Rect::new(line.x, line.y, line.width.min(1), line.height);
        buffer.set_style(edge, palette.style(Role::Prose));
        let filled = Rect::new(
            line.x + edge.width,
            line.y,
            line.width.saturating_sub(2),
            line.height,
        );
        buffer.set_style(filled, fill);
    }
}

/// One edge of a box, exactly `width` cells wide.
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

/// A box's top edge: what the box is, the keys that answer it, and a rule filling
/// what is left.
///
/// The title is the box; the keys are the same on every box of its kind. The rule
/// gives way first, then the keys, and the title is what stays.
pub(crate) fn top(width: usize, title: &str, keys: &str, palette: &Palette) -> Line<'static> {
    top_with(width, title, None, keys, palette)
}

/// [`top`] of a list of what is on another `machine`, which it names.
pub(crate) fn top_on(
    width: usize,
    title: &str,
    machine: Option<&str>,
    palette: &Palette,
) -> Line<'static> {
    let Some(machine) = machine else {
        return top(width, title, "", palette);
    };
    let name = fit(
        &crate::app::plain(machine),
        width.saturating_sub(cells(title) + 9),
    );
    let ahead = vec![
        Span::styled(format!(" {title}"), palette.style(Role::Prose)),
        Span::styled(" on ", palette.style(Role::Dim)),
        Span::styled(name, palette.style(Role::Steer)),
        Span::raw(" "),
    ];
    seam('╭', '╮', ahead, Vec::new(), width, palette)
}

/// `title` with the `workflow` that it begins with in the color of workflows, and the rest in
/// `style`.
pub(crate) fn naming(
    title: &str,
    workflow: Option<&str>,
    style: Style,
    palette: &Palette,
) -> Vec<Span<'static>> {
    let rest = workflow.and_then(|name| title.strip_prefix(name));
    // A title that was cut inside the name is nothing but that name.
    let is_cut = workflow.is_some_and(|name| {
        let start = title.strip_suffix('…');
        start.is_some_and(|start| name.starts_with(start))
    });
    let (name, rest) = match rest {
        Some(rest) => title.split_at(title.len() - rest.len()),
        None if is_cut => (title, ""),
        None => ("", title),
    };
    let named = style.patch(palette.style(Role::Workflow));
    [(name, named), (rest, style)]
        .into_iter()
        .filter(|(text, _)| !text.is_empty())
        .map(|(text, style)| Span::styled(text.to_owned(), style))
        .collect()
}

/// [`top`] with a title that begins with the name of `workflow`.
pub(crate) fn top_with(
    width: usize,
    title: &str,
    workflow: Option<&str>,
    keys: &str,
    palette: &Palette,
) -> Line<'static> {
    let dim = palette.style(Role::Dim);
    let with_keys = !keys.is_empty() && width > 8 + cells(title) + cells(keys);
    let question = match with_keys {
        true => title.to_owned(),
        false => fit(title, width.saturating_sub(5)),
    };
    let mut ahead = vec![Span::raw(" ")];
    let prose = palette.style(Role::Prose);
    ahead.extend(naming(&question, workflow, prose, palette));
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

/// A box's bottom edge, with the rows on screen against its end when the list is
/// longer than the box.
pub(crate) fn bottom(width: usize, range: Option<String>, palette: &Palette) -> Line<'static> {
    let behind = match range.map(|range| fit(&range, width.saturating_sub(6))) {
        Some(marker) => vec![
            Span::raw(" "),
            Span::styled(marker, palette.style(Role::Faint)),
            Span::raw(" "),
        ],
        None => Vec::new(),
    };
    seam('╰', '╯', Vec::new(), behind, width, palette)
}

/// A row's content cut to fit, with the mark that says it was cut.
///
/// `room` is in display cells, so the cut is too: a label with a wide character
/// in it reaches the room the box has rather than a character count that happens
/// to look like it.
pub(crate) fn fit(text: &str, room: usize) -> String {
    if room == 0 {
        return String::new();
    }
    if cells(text) <= room {
        return text.to_owned();
    }
    let kept = head(text, room - 1);
    format!("{kept}…")
}

/// Pieces of a row cut to fit in `room` cells together, as [`fit`] cuts one.
pub(crate) fn fit_spans(spans: Vec<Span<'static>>, room: usize) -> Vec<Span<'static>> {
    if spans.iter().map(Span::width).sum::<usize>() <= room {
        return spans;
    }
    let mut kept = Vec::new();
    let mut left = room;
    for span in spans {
        // The piece that ends the row says that it was cut, also where only it still fits.
        if span.width() < left {
            left -= span.width();
            kept.push(span);
            continue;
        }
        kept.push(Span::styled(
            fit(&format!("{} ", span.content), left),
            span.style,
        ));
        break;
    }
    kept
}

/// A row's content cut to at most `max` characters at the last word that fits,
/// with `…` for what is left out. A word longer than half of what fits is cut
/// where it is: a list that keeps one word and drops the rest has said nothing.
pub(crate) fn fit_at_word(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let kept: String = text.chars().take(max - 1).collect();
    let on_a_boundary = text.chars().nth(max - 1).is_some_and(char::is_whitespace);
    let kept = match kept.rfind(' ') {
        Some(space) if !on_a_boundary && space >= max / 2 => &kept[..space],
        _ => &kept,
    };
    let kept = kept.trim_end_matches(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | ':'));
    format!("{kept}…")
}

/// A row's content cut to fit from its middle, with the head and the tail and the
/// mark between them.
///
/// Cutting from the end is right for a label and wrong for an id: what an id is
/// known by is its beginning and its end. Keeping both ends is what leaves the
/// column still reading as one.
pub(crate) fn mid(text: &str, room: usize) -> String {
    if room == 0 {
        return String::new();
    }
    if cells(text) <= room {
        return text.to_owned();
    }
    if room < 3 {
        return fit(text, room);
    }
    let kept = room - 1;
    let front = kept - kept / 2;
    let back = kept / 2;
    let start = head(text, front);
    // Counted from the front so a combining mark stays with the character it
    // decorates, and measured in cells for the same reason `fit` is.
    let taken = start.chars().count();
    let end = tail(text, back, taken);
    format!("{start}…{end}")
}

/// The cells a string takes, which is what a row's arithmetic is in.
pub(crate) fn cells(text: &str) -> usize {
    Line::from(text).width()
}

/// The cells one character takes.
fn cell(ch: char) -> usize {
    UnicodeWidthChar::width(ch).unwrap_or(0)
}

/// The longest front of `text` that fits in `room` cells.
fn head(text: &str, room: usize) -> String {
    let mut kept = String::new();
    let mut used = 0;
    for ch in text.chars() {
        let wide = cell(ch);
        if used + wide > room {
            break;
        }
        used += wide;
        kept.push(ch);
    }
    kept
}

/// The longest tail of `text` that fits in `room` cells, taken from after the
/// first `skip` characters so the two ends of a `mid` never meet.
fn tail(text: &str, room: usize, skip: usize) -> String {
    let mut kept: Vec<char> = Vec::new();
    let mut used = 0;
    let chars: Vec<char> = text.chars().collect();
    for ch in chars.into_iter().skip(skip).rev() {
        let wide = cell(ch);
        if used + wide > room {
            break;
        }
        used += wide;
        kept.push(ch);
    }
    kept.reverse();
    kept.into_iter().collect()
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

    /// Move the cursor as far as `scroll` says in a box of `height` rows, stopping at the
    /// ends. The box is brought to it by [`Window::follow`].
    pub(crate) fn scroll(&mut self, len: usize, height: usize, scroll: Scroll) {
        let rows = scroll.rows(height);
        self.picked = match scroll.up {
            true => self.picked.saturating_sub(rows),
            false => self.picked.saturating_add(rows),
        }
        .min(len.saturating_sub(1));
    }

    /// Scroll up until everything from the first row to the cursor fits.
    ///
    /// `lines` is how many rows of the box one row of the list takes. A box whose
    /// rows are one line each passes `|_| 1`; a box that drew a second line under
    /// a row passes what that row takes, which is what keeps a two-line row from
    /// being the one that is half off the bottom.
    pub(crate) fn follow(&mut self, lines: impl Fn(usize) -> usize, room: usize) {
        if self.picked < self.first {
            self.first = self.picked;
        }
        while self.first < self.picked {
            let taken: usize = (self.first..=self.picked).map(&lines).sum();
            if taken <= room {
                return;
            }
            self.first += 1;
        }
    }
}

#[cfg(test)]
mod tests;
