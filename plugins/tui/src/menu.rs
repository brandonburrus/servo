//! The command list the field opens while a line is still naming a command.
//!
//! It is not a floating panel: its rows sit on the field's own border language,
//! under a top edge of their own, and the field's top edge becomes the seam the
//! two of them meet on. A reader sees one box that grew, not a box with another
//! box on top of it.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::palette::{Palette, Role};

/// The most rows the list shows before it stops growing. A box that filled the
/// window would be a list to scroll through, and choosing a command is not that.
pub(crate) const SHOWN: usize = 5;

/// How far in the field's text starts, which is how far in a row's name starts.
const INSET: usize = 2;

/// The columns between a name and its summary, at the least.
const GAP: usize = 2;

/// One command the list can offer: what it is called and what it does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Candidate {
    /// The name, without the slash.
    pub(crate) name: String,
    /// The one line `/help` gives it.
    pub(crate) summary: String,
}

/// The rows the field is offering, and which of them `Enter` would take.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Menu {
    pub(crate) rows: Vec<Candidate>,
    /// What the line has typed after the slash, lower-cased: the part of a name
    /// drawn bold, because it is the part the row answered.
    pub(crate) typed: String,
    /// The row `Enter` takes, counted in `rows`.
    pub(crate) picked: usize,
    /// The first row drawn, once the list is longer than the box.
    pub(crate) first: usize,
}

impl Menu {
    /// The list a line opens, or `None` when the line is not a command being
    /// named: not a command at all, or one that has moved on to its arguments.
    pub(crate) fn of(candidates: &[Candidate], text: &str) -> Option<Self> {
        // A command is one word on one line: a line past the name is not naming
        // one any more, and a second line is an argument or a draft.
        let typed = text.strip_prefix('/')?;
        if typed.contains(char::is_whitespace) {
            return None;
        }
        let needle = typed.to_ascii_lowercase();
        let rows: Vec<Candidate> = candidates
            .iter()
            .filter(|candidate| candidate.name.to_ascii_lowercase().starts_with(&needle))
            .cloned()
            .collect();
        Some(Self {
            rows,
            typed: needle,
            picked: 0,
            first: 0,
        })
    }

    /// The row `Enter` would take, when there is one.
    pub(crate) fn picked(&self) -> Option<&Candidate> {
        self.rows.get(self.picked)
    }

    /// Whether `Enter` would run the line rather than take a row: a row that is
    /// already the whole name has nothing left to complete.
    pub(crate) fn is_exact(&self) -> bool {
        self.picked()
            .is_some_and(|row| row.name.to_ascii_lowercase() == self.typed)
    }

    /// The line the picked row makes: its name, and the space its arguments
    /// start after.
    pub(crate) fn completed(&self) -> Option<String> {
        self.picked().map(|row| format!("/{} ", row.name))
    }

    /// Move the pick one row, wrapping so holding the key does not dead-end.
    pub(crate) fn step(&mut self, down: bool) {
        if self.rows.is_empty() {
            return;
        }
        let len = self.rows.len();
        self.picked = if down {
            (self.picked + 1) % len
        } else {
            (self.picked + len - 1) % len
        };
        let height = self.height();
        if self.picked < self.first {
            self.first = self.picked;
        } else if self.picked >= self.first + height {
            self.first = self.picked + 1 - height;
        }
    }

    /// How many rows the box draws: at least one, because a list with nothing to
    /// offer still says so.
    pub(crate) fn height(&self) -> usize {
        self.rows.len().clamp(1, SHOWN)
    }

    /// The rows the box draws, in order.
    fn visible(&self) -> &[Candidate] {
        let end = (self.first + self.height()).min(self.rows.len());
        self.rows.get(self.first..end).unwrap_or_default()
    }
}

/// Draw the box above the field: its top edge, then its rows.
///
/// `area` is the box's own height laid out for it, which is [`Menu::height`] plus
/// the edge. The field's top edge is not drawn here: the composer draws it as the
/// seam, so the two boxes meet rather than touch.
pub(crate) fn draw(frame: &mut Frame<'_>, area: Rect, menu: &Menu, palette: &Palette) {
    let width = area.width as usize;
    let mut drawn: Vec<Line<'static>> = Vec::with_capacity(menu.height() + 1);
    drawn.push(edge('╭', '╮', width, palette.style(Role::Dim)));
    if menu.rows.is_empty() {
        drawn.push(nothing(width, palette));
    } else {
        drawn.extend(menu.visible().iter().enumerate().map(|(index, row)| {
            let selected = menu.first + index == menu.picked;
            line(width, row, &menu.typed, selected, palette)
        }));
    }
    frame.render_widget(Paragraph::new(drawn), area);
}

/// The seam the box and the field meet on, which is the field's top edge while
/// the box is open.
pub(crate) fn seam(width: usize, palette: &Palette) -> Line<'static> {
    edge('├', '┤', width, palette.style(Role::Dim))
}

/// One border row, from `left` to `right` with a rule between them.
fn edge(left: char, right: char, width: usize, style: Style) -> Line<'static> {
    Line::from(Span::styled(
        format!("{left}{}{right}", "─".repeat(width.saturating_sub(2))),
        style,
    ))
}

/// The row a list with nothing to offer shows: what happened, and what `Enter`
/// still does with the line.
fn nothing(width: usize, palette: &Palette) -> Line<'static> {
    let left = "no command matches";
    let right = "enter sends it as text";
    let pad = width.saturating_sub(INSET + cells(left) + cells(right) + 1);
    Line::from(vec![
        Span::styled("│", palette.style(Role::Dim)),
        Span::raw(" "),
        Span::styled(left.to_owned(), palette.style(Role::Prose)),
        Span::raw(" ".repeat(pad)),
        Span::styled(right.to_owned(), palette.style(Role::Dim)),
        Span::raw(" "),
        Span::styled("│", palette.style(Role::Dim)),
    ])
}

/// One row: the name with the typed part of it bold, and what it does against the
/// right edge.
///
/// The picked row is marked by the fill and by a brighter left edge, and by
/// nothing else: its right edge stays like every other row's, so the mark reads as
/// pointing into the row rather than boxing it.
fn line(
    width: usize,
    row: &Candidate,
    typed: &str,
    selected: bool,
    palette: &Palette,
) -> Line<'static> {
    let name = format!("/{}", row.name);
    let inner = width.saturating_sub(2);
    // The summary gets what the name, its leading space, one gap, and the space
    // before the right edge leave it; a name too long for the row takes the row.
    let room = inner.saturating_sub(1 + cells(&name) + GAP + 1);
    let summary = fit(&row.summary, room);
    let prose = palette.style(Role::Prose);
    let dim = palette.style(Role::Dim);
    // The slash came with the line, not from the list: only what was typed after
    // it is the part the row answered.
    let matched = (cells(typed) + 1).min(cells(&name));
    let split = name
        .char_indices()
        .nth(matched)
        .map_or(name.len(), |(at, _)| at);
    let (head, tail) = name.split_at(split);
    let pad = inner.saturating_sub(1 + cells(&name) + GAP + cells(&summary) + 1);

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
        Span::styled(head.to_owned(), prose.add_modifier(Modifier::BOLD)),
        Span::styled(tail.to_owned(), prose),
        Span::raw(" ".repeat(GAP + pad)),
        Span::styled(summary, dim),
        Span::raw(" "),
        Span::styled("│", dim),
    ];
    if selected {
        // Everything inside the edges takes the fill; the right edge does not, so
        // the mark is the left bar and the fill together.
        let fill = palette.style(Role::Selected);
        let last = spans.len() - 1;
        for span in spans.iter_mut().take(last).skip(1) {
            span.style = span.style.patch(fill);
        }
    }
    Line::from(spans)
}

/// A summary cut to fit, with the mark that says it was cut.
fn fit(text: &str, room: usize) -> String {
    if room == 0 {
        return String::new();
    }
    if cells(text) <= room {
        return text.to_owned();
    }
    let kept: String = text.chars().take(room - 1).collect();
    format!("{kept}…")
}

/// The cells a string takes, which is what the row's arithmetic is in.
fn cells(text: &str) -> usize {
    Line::from(text).width()
}
