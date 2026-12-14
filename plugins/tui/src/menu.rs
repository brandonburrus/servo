//! The command list the field opens while a line is still naming a command.
//!
//! It is not a floating panel: its rows sit on the field's own border language,
//! under a top edge of their own, and the field's top edge becomes the seam the
//! two of them meet on. A reader sees one box that grew, not a box with another
//! box on top of it.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::list;
use crate::palette_style::PaletteStyle;
use servo_agent_sdk::palette::{Palette, Role};

/// The most rows the list shows before it stops growing. A box that filled the
/// window would be a list to scroll through, and choosing a command is not that.
pub(crate) const SHOWN: usize = 5;

/// One command the list can offer: what it is called and what it does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Candidate {
    /// The name, without the slash.
    pub(crate) name: String,
    /// The one line `/help` gives it.
    pub(crate) summary: String,
    /// The other names it answers to, without the slash.
    ///
    /// A row is offered when the line names the command by any of them: `/exit`
    /// runs `quit`, so a list that only knew `quit` would answer a line that works
    /// with "no command matches".
    pub(crate) aliases: Vec<String>,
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
        // A line that already names a command has nothing left to choose: the
        // list is for finishing a name, and every row it would offer is that same
        // command. Left open, it would keep the arrow keys off the history and
        // let `Enter` settle on a row instead of running what was typed — and with
        // two commands sharing a prefix, on a different command than the one the
        // line spells.
        let whole = candidates.iter().any(|candidate| {
            std::iter::once(&candidate.name)
                .chain(candidate.aliases.iter())
                .any(|name| name.to_ascii_lowercase() == needle)
        });
        if whole {
            return None;
        }
        let rows: Vec<Candidate> = candidates
            .iter()
            .filter(|candidate| {
                candidate.name.to_ascii_lowercase().starts_with(&needle)
                    || candidate
                        .aliases
                        .iter()
                        .any(|alias| alias.to_ascii_lowercase().starts_with(&needle))
            })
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

    /// The line the picked row makes: its name, and the space its arguments
    /// start after.
    pub(crate) fn completed(&self) -> Option<String> {
        self.picked().map(|row| format!("/{} ", row.name))
    }

    /// The same rows, with the pick the field remembers put on them.
    ///
    /// The rows are read from the line every time the list is asked for; the two
    /// numbers that move through them are the field's, because they are what the
    /// keys changed. Clamped here rather than trusted: the line can have narrowed
    /// the rows since the pick was made.
    pub(crate) fn at(mut self, picked: usize, first: usize) -> Self {
        let rows = self.rows.len();
        self.picked = picked.min(rows.saturating_sub(1));
        self.first = first.min(rows.saturating_sub(self.height()));
        self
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
    drawn.push(list::edge('╭', '╮', width, palette.style(Role::Dim)));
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
    list::edge('├', '┤', width, palette.style(Role::Dim))
}

/// The row a list with nothing to offer shows: what happened, and what `Enter`
/// still does with the line.
///
/// The row is the box's own width. Counting the gap from the inside of the two
/// edges is what keeps the right edge on the screen: a row one cell over pushes it
/// off, and a box whose edge is missing stops reading as one object.
fn nothing(width: usize, palette: &Palette) -> Line<'static> {
    let room = width.saturating_sub(4);
    // What happened is kept whole; what `Enter` still does gives its cells up
    // first, because a line that matches nothing is about to be sent as text
    // whether or not the row can say so.
    let left = list::fit("no command matches", room);
    let right = list::fit(
        "enter sends it as text",
        room.saturating_sub(list::cells(&left) + 1),
    );
    let pad = room.saturating_sub(list::cells(&left) + list::cells(&right));
    Line::from(vec![
        Span::styled("│", palette.style(Role::Dim)),
        Span::raw(" "),
        Span::styled(left, palette.style(Role::Prose)),
        Span::raw(" ".repeat(pad)),
        Span::styled(right, palette.style(Role::Dim)),
        Span::raw(" "),
        Span::styled("│", palette.style(Role::Dim)),
    ])
}

/// One row: the name with the typed part of it bold, and what it does against the
/// right edge.
///
/// The name is fitted to what the summary leaves, so a long name is cut rather than
/// the summary pushed off the row.
fn line(
    width: usize,
    row: &Candidate,
    typed: &str,
    selected: bool,
    palette: &Palette,
) -> Line<'static> {
    let inner = width.saturating_sub(2);
    // Both ends are fitted here rather than left to the paragraph: a row wider
    // than the box pushes the right edge off the screen, and a box whose edge is
    // missing stops reading as one object.
    let name = list::fit(&format!("/{}", row.name), inner.saturating_sub(4).max(2));
    let prose = palette.style(Role::Prose);
    // The slash came with the line, not from the list: only what was typed after
    // it is the part the row answered.
    let matched = (list::cells(typed) + 1).min(list::cells(&name));
    let split = name
        .char_indices()
        .nth(matched)
        .map_or(name.len(), |(at, _)| at);
    let (head, tail) = name.split_at(split);
    let left = vec![
        Span::styled(head.to_owned(), prose.add_modifier(Modifier::BOLD)),
        Span::styled(tail.to_owned(), prose),
    ];
    let room = inner.saturating_sub(2 + list::cells(&name) + list::GAP);
    let right = vec![Span::styled(
        list::fit(&row.summary, room),
        palette.style(Role::Dim),
    )];
    list::row(width, left, right, selected, palette)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn width(line: &Line<'_>) -> usize {
        line.spans.iter().map(Span::width).sum()
    }

    /// Every row of the box is the box's width, however little it has to say: a
    /// row that is one cell over loses the right edge, and the list stops reading
    /// as one box.
    #[test]
    fn every_row_is_the_boxes_own_width() {
        let palette = Palette::new(true, false, false);
        for width_in in [80, 60, 43, 40, 20] {
            assert_eq!(width(&nothing(width_in, &palette)), width_in);
        }
        let rows = [
            Candidate {
                name: "resume".to_owned(),
                summary: "Resume a session from this directory".to_owned(),
                aliases: Vec::new(),
            },
            Candidate {
                name: "a-command-whose-name-is-longer-than-the-terminal-it-is-listed-in".to_owned(),
                summary: "and whose summary does not fit either, which is the point".to_owned(),
                aliases: Vec::new(),
            },
        ];
        for width_in in [80, 60, 40, 24] {
            for row in &rows {
                for selected in [false, true] {
                    assert_eq!(
                        width(&line(width_in, row, "re", selected, &palette)),
                        width_in,
                        "a row of {width_in} cells"
                    );
                }
            }
            assert_eq!(
                width(&list::edge('╭', '╮', width_in, palette.style(Role::Dim))),
                width_in
            );
        }
    }
}
