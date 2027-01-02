//! What a drawn row says of itself to a copy: where its words are between what only the
//! screen needs, and whether its line goes on in the next row.
//!
//! The marks are spans without a cell, so they take no room and nothing of them is drawn.

use std::ops::Range;

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use crate::cells;

/// What stands in the cells of a picture, which has no words.
const PICTURE: char = '\u{10eeee}';

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mark {
    /// The words begin here.
    Begins,
    /// The words end here.
    Ends,
    /// The line goes on in the next row, after this many spaces.
    GoesOn(u8),
    /// The row is the edge of a frame.
    Edge,
}

impl Mark {
    fn span(self) -> Span<'static> {
        let said = match self {
            Self::Begins => (0, 0),
            Self::Ends => (1, 0),
            Self::GoesOn(spaces) => (2, spaces),
            Self::Edge => (3, 0),
        };
        let style = Style::new()
            .fg(Color::Rgb(said.0, said.1, 0))
            .add_modifier(Modifier::HIDDEN);
        Span::styled("", style)
    }

    fn of(span: &Span<'_>) -> Option<Self> {
        if !span.content.is_empty() || !span.style.add_modifier.contains(Modifier::HIDDEN) {
            return None;
        }
        Some(match span.style.fg {
            Some(Color::Rgb(0, ..)) => Self::Begins,
            Some(Color::Rgb(1, ..)) => Self::Ends,
            Some(Color::Rgb(2, spaces, _)) => Self::GoesOn(spaces),
            Some(Color::Rgb(3, ..)) => Self::Edge,
            _ => return None,
        })
    }
}

/// The words of the row begin here, after a border or an indent.
pub(crate) fn begins() -> Span<'static> {
    Mark::Begins.span()
}

/// The words of the row end here, before what fills it up.
pub(crate) fn ends() -> Span<'static> {
    Mark::Ends.span()
}

/// The row is the edge of a frame.
pub(crate) fn edge() -> Span<'static> {
    Mark::Edge.span()
}

/// The line of this row goes on in the next one, `spaces` after its last word.
pub(crate) fn goes_on(spaces: usize) -> Span<'static> {
    Mark::GoesOn(u8::try_from(spaces).unwrap_or(u8::MAX)).span()
}

/// The same for a line that was broken into `row` and `next` with every space kept.
pub(crate) fn goes_on_to(row: &str, next: &str) -> Span<'static> {
    let after = row.len() - row.trim_end_matches(' ').len();
    let before = next.len() - next.trim_start_matches(' ').len();
    goes_on(after + before)
}

/// Whether `span` is a mark.
pub(crate) fn is_mark(span: &Span<'_>) -> bool {
    Mark::of(span).is_some()
}

/// What a row has to copy.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Said {
    /// Its characters, each with the column it is in.
    words: Vec<(usize, char)>,
    /// The spaces before what the next row has of the same line.
    goes_on: Option<usize>,
    /// The row is no words at all.
    is_edge: bool,
}

impl Said {
    /// What `line` has after the first `gutter` columns, where only marks stand.
    pub(crate) fn of(line: &Line<'_>, gutter: usize) -> Self {
        let mut said = Self::default();
        let (mut from, mut to) = (gutter, usize::MAX);
        let mut text = String::new();
        let mut column = 0;
        for span in &line.spans {
            match Mark::of(span) {
                Some(Mark::Begins) => from = from.max(column),
                Some(Mark::Ends) => to = to.min(column),
                Some(Mark::GoesOn(spaces)) => said.goes_on = Some(spaces.into()),
                Some(Mark::Edge) => said.is_edge = true,
                None => {
                    column += cells::width(&span.content);
                    text.push_str(&span.content);
                }
            }
        }
        said.takes(&text, from..to);
        said.is_edge |= text.contains(PICTURE);
        said
    }

    /// What is in `cells` of a row of the screen, each with its column.
    pub(crate) fn drawn<'a>(cells: impl Iterator<Item = (usize, &'a str)>) -> Self {
        let words = cells.flat_map(|(at, symbol)| symbol.chars().map(move |ch| (at, ch)));
        let mut said = Self {
            words: words.collect(),
            ..Self::default()
        };
        said.ends();
        // Boxes are drawn with these, and nobody writes a row of them.
        let is_line = |ch: char| ('\u{2500}'..='\u{259f}').contains(&ch);
        said.is_edge =
            !said.words.is_empty() && said.words.iter().all(|&(_, ch)| is_line(ch) || ch == ' ');
        said.is_edge |= said.words.iter().any(|(_, ch)| *ch == PICTURE);
        said
    }

    /// The column of its first word.
    pub(crate) fn first(&self) -> Option<usize> {
        let word = self.words.iter().find(|(_, ch)| *ch != ' ');
        word.map(|(column, _)| *column)
    }

    fn takes(&mut self, text: &str, columns: Range<usize>) {
        let mut column = 0;
        for (ch, wide) in cells::steps(text) {
            // What takes no cell belongs to the character before it.
            let at = if wide == 0 { column.max(1) - 1 } else { column };
            if columns.contains(&at) {
                self.words.push((at, ch));
            }
            column += wide;
        }
        self.ends();
    }

    fn ends(&mut self) {
        while self.words.last().is_some_and(|(_, ch)| *ch == ' ') {
            self.words.pop();
        }
    }

    /// The columns with words in them, as far as they are in `chosen`.
    pub(crate) fn columns(&self, chosen: &Range<usize>) -> Option<Range<usize>> {
        if self.is_edge {
            return None;
        }
        let mut columns = self.words.iter().map(|(column, _)| *column);
        let first = columns.find(|at| chosen.contains(at))?;
        let last = columns.take_while(|at| chosen.contains(at)).last();
        // A wide character has its second cell too.
        let end = self
            .words
            .iter()
            .map(|(column, _)| *column)
            .find(|at| *at > last.unwrap_or(first));
        Some(first..end.unwrap_or(last.unwrap_or(first) + 1))
    }

    fn text(&self, chosen: &Range<usize>) -> String {
        let words = self.words.iter();
        let words = words.filter(|(column, _)| chosen.contains(column));
        words.map(|(_, ch)| *ch).collect()
    }
}

/// The text of rows one under the other, of each as much as its columns say: lines as they were
/// written, where a row says that it goes on, without the empty ones around them.
pub(crate) fn joined(rows: impl IntoIterator<Item = (Said, Range<usize>)>) -> String {
    let mut out = String::new();
    // The spaces before the next row, when it goes on with the line.
    let mut goes_on = None;
    let mut is_first = true;
    for (said, chosen) in rows.into_iter().filter(|(said, _)| !said.is_edge) {
        let text = said.text(&chosen);
        match goes_on {
            Some(spaces) => {
                out.push_str(&" ".repeat(spaces));
                out.push_str(text.trim_start_matches(' '));
            }
            None => {
                if !is_first {
                    out.push('\n');
                }
                out.push_str(&text);
            }
        }
        out.truncate(out.trim_end_matches(' ').len());
        goes_on = said.goes_on;
        is_first = false;
    }
    out.trim_matches('\n').to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Range<usize> = 0..usize::MAX;

    fn copied(rows: &[Line<'_>]) -> String {
        joined(rows.iter().map(|row| (Said::of(row, 2), ALL)))
    }

    #[test]
    fn a_line_that_was_broken_is_one_line_again() {
        let rows = [
            Line::from(vec!["● one two".into(), goes_on(1)]),
            Line::from(vec!["  three".into(), goes_on(0)]),
            Line::from("  four"),
            Line::from("  five   "),
            Line::default(),
            Line::from("    six"),
        ];
        assert_eq!(copied(&rows), "one two threefour\nfive\n\n  six");
    }

    #[test]
    fn a_frame_is_left_out_with_what_fills_it_up() {
        let row = |words: &'static str| {
            let pad = Span::raw("   ");
            let (left, right) = (Span::raw("  │ "), Span::raw(" │"));
            Line::from(vec![left, begins(), words.into(), ends(), pad, right])
        };
        let rows = [
            Line::from(vec!["  ╭── rust ─╮".into(), edge()]),
            row("fn a() {"),
            row("    b │ c"),
            row(""),
            row("}"),
            Line::from(vec!["  ╰─────────╯".into(), edge()]),
        ];
        assert_eq!(copied(&rows), "fn a() {\n    b │ c\n\n}");
        assert_eq!(Said::of(&rows[1], 2).columns(&ALL), Some(4..12));
        assert_eq!(Said::of(&rows[0], 2).columns(&ALL), None);
    }

    #[test]
    fn columns_count_wide_characters_and_what_joins_them() {
        let said = Said::of(&Line::from("  日本 e\u{301}x"), 2);
        assert_eq!(said.columns(&(2..4)), Some(2..4));
        assert_eq!(said.text(&(4..8)), "本 e\u{301}");
    }
}
