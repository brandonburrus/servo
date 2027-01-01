//! Comments on the lines of a changed file, and the text that they are sent as.
//!
//! They are the session's, held for as long as the terminal is open. Each keeps the lines
//! it was written about, so that it still says what it meant once those have changed.

use std::fmt::Write as _;
use std::ops::RangeInclusive;
use std::path::PathBuf;

use servo_agent_plugin_sdk::changes::MOST_BYTES;
use servo_agent_plugin_sdk::{LineSide, display_safe};

use super::unique;
use crate::changed::{Lines, Row, spelled};
use crate::input::Input;

/// The most lines that a comment quotes.
const QUOTED: usize = 20;

/// One of the rows that a comment is about.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Quote {
    /// Lines that did not change and were left out here.
    Gap,
    Line {
        side: LineSide,
        number: u64,
        text: String,
    },
}

/// Which file a comment is on, and where that is.
#[derive(Clone, Debug)]
pub(super) struct Place {
    /// The agent whose own copy the file is in, by its id and by its name.
    pub(super) agent: Option<(String, String)>,
    pub(super) path: String,
    /// The file itself, when it can be read.
    pub(super) file: Option<PathBuf>,
}

/// A comment that was not sent yet.
#[derive(Clone, Debug)]
pub(super) struct Comment {
    id: u64,
    place: Place,
    /// Never empty, and the last one is a line.
    quotes: Vec<Quote>,
    text: String,
    /// Whether the lines are not in the file any more as they were.
    outdated: bool,
}

/// Every comment of a session that was not sent yet.
#[derive(Clone, Debug, Default)]
pub(crate) struct Comments(Vec<Comment>);

/// A comment that is being written.
pub(super) struct Writing {
    /// The one that it takes the place of.
    of: Option<u64>,
    comment: Comment,
    pub(super) field: Input,
}

/// The lines of the newer file that a comment is about, to look for in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Check {
    comment: u64,
    file: PathBuf,
    lines: Vec<(u64, String)>,
}

/// What became of the lines of a comment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Found {
    /// They are this many lines further down, or up.
    By(i64),
    Changed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Checked {
    comment: u64,
    found: Found,
}

impl Quote {
    fn of(row: &Row) -> Self {
        match row {
            Row::Gap(_) => Self::Gap,
            Row::Line(line) => Self::Line {
                side: line.side,
                number: line.number,
                text: line.text(),
            },
        }
    }

    /// The number and the text of a line that the newer file has.
    fn newer(&self) -> Option<(u64, &str)> {
        match self {
            Self::Line { side, number, text } if *side != LineSide::Before => Some((*number, text)),
            _ => None,
        }
    }
}

impl Comment {
    /// The number of the last line it is about, and which file has that line.
    fn last(&self) -> (LineSide, u64, &str) {
        match self.quotes.last() {
            Some(Quote::Line { side, number, text }) => (*side, *number, text),
            _ => (LineSide::Both, 1, ""),
        }
    }

    /// The row of `lines` that it is under, and whether that is the line it is about. In
    /// a comparison that does not show that line it is the closest one before it.
    fn row(&self, lines: &Lines) -> (usize, bool) {
        let (side, number, text) = self.last();
        let gone = side == LineSide::Before;
        let mut near = None;
        for (row, line) in lines.lines() {
            if (line.side == LineSide::Before) != gone {
                continue;
            }
            if line.number == number && line.text() == text {
                return (row, true);
            }
            if line.number <= number {
                near = Some(row);
            }
        }
        (near.unwrap_or_else(|| lines.line_near(0)), false)
    }

    /// How many lines it is about.
    pub(super) fn count(&self) -> usize {
        let is_line = |quote: &&Quote| !matches!(quote, Quote::Gap);
        self.quotes.iter().filter(is_line).count()
    }

    /// The number that says where it is.
    pub(super) fn number(&self) -> u64 {
        let first = self.quotes.iter().find_map(|quote| match quote {
            Quote::Line { number, .. } => Some(*number),
            Quote::Gap => None,
        });
        let newer = self.quotes.iter().find_map(Quote::newer);
        newer.map(|(number, _)| number).or(first).unwrap_or(1)
    }

    pub(super) fn text(&self) -> &str {
        &self.text
    }

    pub(super) fn outdated(&self) -> bool {
        self.outdated
    }

    /// The comment as the model reads it.
    fn write(&self, out: &mut String) {
        if let Some((_, agent)) = &self.place.agent {
            let _ = write!(out, "{agent}: ");
        }
        let _ = write!(out, "{}:{}", spelled(&self.place.path), self.number());
        out.push_str(match self.outdated {
            true => " (may be out of date)\n",
            false => "\n",
        });
        for quote in self.quotes.iter().take(QUOTED) {
            let _ = match quote {
                Quote::Gap => writeln!(out, "> \u{22ef}"),
                Quote::Line { side, text, .. } => {
                    let sign = match side {
                        LineSide::Before => '-',
                        LineSide::After => '+',
                        _ => ' ',
                    };
                    writeln!(out, "> {sign}{text}")
                }
            };
        }
        match self.quotes.len().saturating_sub(QUOTED) {
            0 => {}
            1 => out.push_str("> \u{2026} 1 more line\n"),
            more => {
                let _ = writeln!(out, "> \u{2026} {more} more lines");
            }
        }
        let _ = writeln!(out, "{}", self.text);
    }
}

impl Comments {
    pub(super) fn len(&self) -> usize {
        self.0.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The comments on the file `path` of the project, or of the copy that `agent` has.
    pub(super) fn on(&self, agent: Option<&str>, path: &str) -> impl Iterator<Item = &Comment> {
        self.0.iter().filter(move |comment| {
            let place = &comment.place;
            place.path == path && place.agent.as_ref().map(|(id, _)| id.as_str()) == agent
        })
    }

    /// The comments on that file by the row of `lines` that each is under, and whether that
    /// is the line it is about.
    pub(super) fn placed(
        &self,
        agent: Option<&str>,
        path: &str,
        lines: &Lines,
    ) -> Vec<(usize, bool, &Comment)> {
        let mut placed: Vec<_> = self
            .on(agent, path)
            .map(|comment| {
                let (row, exact) = comment.row(lines);
                (row, exact, comment)
            })
            .collect();
        placed.sort_by_key(|(row, _, comment)| (*row, comment.number()));
        placed
    }

    /// Start to write about the rows `of` of the file at `place`, or go on with the comment
    /// that is there already.
    pub(super) fn write(
        &self,
        place: Place,
        lines: &Lines,
        rows: &RangeInclusive<usize>,
    ) -> Writing {
        let agent = place.agent.as_ref().map(|(id, _)| id.as_str());
        let had = self
            .placed(agent, &place.path, lines)
            .into_iter()
            .find(|(row, _, _)| row == rows.end())
            .map(|(_, _, comment)| comment.clone());
        let mut field = Input::default();
        let of = had.as_ref().map(|had| had.id);
        if let Some(had) = &had {
            field.insert(&had.text);
        }
        let comment = match had {
            Some(had) if rows.start() == rows.end() => had,
            _ => Comment {
                id: unique(),
                place,
                quotes: lines.rows[rows.clone()].iter().map(Quote::of).collect(),
                text: String::new(),
                outdated: false,
            },
        };
        Writing { of, comment, field }
    }

    /// Keep what was written in the place of what was there. With nothing written, that is
    /// all that goes.
    pub(super) fn keep(&mut self, writing: Writing) {
        let Writing {
            of,
            mut comment,
            field,
        } = writing;
        let at = self.0.iter().position(|had| Some(had.id) == of);
        if let Some(at) = at {
            self.0.remove(at);
        }
        field.text().trim().clone_into(&mut comment.text);
        if !comment.text.is_empty() {
            self.0.insert(at.unwrap_or(self.0.len()), comment);
        }
    }

    /// What to look for in the files, to know whether the lines are still there.
    pub(super) fn checks(&self) -> Vec<Check> {
        self.0
            .iter()
            .filter_map(|comment| {
                let lines: Vec<(u64, String)> = comment
                    .quotes
                    .iter()
                    .filter_map(Quote::newer)
                    .map(|(number, text)| (number, text.to_owned()))
                    .collect();
                (!lines.is_empty()).then_some(Check {
                    comment: comment.id,
                    file: comment.place.file.clone()?,
                    lines,
                })
            })
            .collect()
    }

    /// Take what the checks found. Says whether a comment is not as it was.
    pub(super) fn checked(&mut self, checked: Vec<Checked>) -> bool {
        let mut other = false;
        for Checked { comment, found } in checked {
            let Some(comment) = self.0.iter_mut().find(|had| had.id == comment) else {
                continue;
            };
            let outdated = found == Found::Changed;
            other |= outdated != comment.outdated;
            comment.outdated = outdated;
            if let Found::By(lines) = found {
                other |= lines != 0;
                for quote in &mut comment.quotes {
                    if let Quote::Line { side, number, .. } = quote
                        && *side != LineSide::Before
                    {
                        *number = number.saturating_add_signed(lines);
                    }
                }
            }
        }
        other
    }

    /// All of them as text for the model, in the order that they were written.
    pub(super) fn message(&self) -> String {
        let mut out = String::new();
        for (index, comment) in self.0.iter().enumerate() {
            if index > 0 {
                out.push('\n');
            }
            comment.write(&mut out);
        }
        out
    }
}

impl Writing {
    /// Whether it takes the place of `comment`.
    pub(super) fn replaces(&self, comment: &Comment) -> bool {
        self.of == Some(comment.id)
    }

    /// A comment is one paragraph, so what is pasted into it becomes one.
    pub(super) fn paste(&mut self, text: &str) {
        let words: Vec<&str> = text.split_whitespace().collect();
        self.field.insert(&display_safe(&words.join(" ")));
    }
}

/// Look for the lines of each comment in its file, which can take as long as a disk does.
pub(super) fn look_for(checks: Vec<Check>) -> Vec<Checked> {
    checks
        .into_iter()
        .map(|check| Checked {
            comment: check.comment,
            found: found(&check),
        })
        .collect()
}

fn found(check: &Check) -> Found {
    let Some(text) = read(&check.file) else {
        return Found::Changed;
    };
    // The way that the lines of the comment were read.
    let file: Vec<String> = text
        .split('\n')
        .map(|line| spelled(line.strip_suffix('\r').unwrap_or(line)))
        .collect();
    let first = check.lines[0].0;
    let same_from = |start: usize| {
        check.lines.iter().all(|(number, text)| {
            let at = usize::try_from(number - first).map_or(usize::MAX, |by| start + by);
            // Only a file that does not end every line alike has these.
            let text = text.strip_suffix("\\u{d}").unwrap_or(text);
            file.get(at).is_some_and(|line| line == text)
        })
    };
    let was = usize::try_from(first.saturating_sub(1)).unwrap_or(usize::MAX);
    if same_from(was) {
        return Found::By(0);
    }
    // Lines that were put in or taken out above move them. With the same lines at two
    // places nobody can say which are meant.
    let mut others = (0..file.len()).filter(|start| same_from(*start));
    match (others.next(), others.next()) {
        (Some(at), None) => Found::By(at as i64 - was as i64),
        _ => Found::Changed,
    }
}

/// What a diff reads of the file at `path`: a link is where it leads, and what is no file
/// can hold up whoever opens it.
fn read(path: &std::path::Path) -> Option<String> {
    let kind = std::fs::symlink_metadata(path).ok()?;
    if kind.is_symlink() {
        let to = std::fs::read_link(path).ok()?;
        return Some(to.to_string_lossy().into_owned());
    }
    if !kind.is_file() || kind.len() > MOST_BYTES {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
mod tests;
