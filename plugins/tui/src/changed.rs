//! The lines of one changed file, made ready to draw. `/diff` shows them, and so does a
//! page that a command opens.
//!
//! Made once when the file arrives, off the thread that draws: a long file takes longer
//! to color than a frame has.

use std::fmt::Write as _;
use std::ops::Range;
use std::sync::{Mutex, PoisonError};

use servo_agent_sdk::palette::Code;
use servo_agent_sdk::{FileDiff, Hunk, LineSide, is_invisible};
use unicode_width::UnicodeWidthChar;

use crate::highlight::Highlighter;
use crate::markdown::syntaxes;

pub(crate) mod draw;

/// What a tab becomes: a terminal's own tab stop would count from the edge of the
/// screen and not from where the line starts.
const TAB: &str = "    ";

/// The most lines that are colored. A file with more is one nobody reads by its colors.
pub(crate) const MOST_COLORED: usize = 8_000;

/// How much of the longer line two lines have to share before the part that differs is
/// marked. With less, nearly all of both would be.
const SHARED: f64 = 0.35;

/// A changed file as it is drawn.
#[derive(Debug)]
pub(crate) struct Body {
    pub(crate) shown: Shown,
    /// Its name and its changed lines in lower case, for what is looked for.
    pub(crate) searched: String,
}

#[derive(Debug)]
pub(crate) enum Shown {
    Lines(Lines),
    Binary,
    Filtered,
    TooLarge,
    /// This surface is older than what the session sent.
    Unknown,
}

/// The rows of a file with lines.
#[derive(Debug)]
pub(crate) struct Lines {
    pub(crate) rows: Vec<Row>,
    /// The first row of each change.
    pub(crate) changes: Vec<usize>,
    /// The cells that the longest line number takes.
    pub(crate) digits: usize,
    /// Where each row starts at a width, for the last width it was asked for.
    starts: Mutex<(usize, Vec<usize>)>,
}

#[derive(Debug, PartialEq)]
pub(crate) enum Row {
    /// Lines that did not change are left out here. It has the line the next ones are
    /// under, when there is one.
    Gap(String),
    Line(Line),
}

#[derive(Debug, PartialEq)]
pub(crate) struct Line {
    pub(crate) side: LineSide,
    /// In the older file for a line that is gone, and in the newer one for any other.
    pub(crate) number: u64,
    /// Which change it belongs to, counted from zero. None for one that did not change.
    pub(crate) change: Option<usize>,
    pub(crate) runs: Vec<Run>,
    /// Whether the file ends here without a line break.
    pub(crate) unended: bool,
}

/// Characters next to each other that are drawn alike.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Run {
    pub(crate) text: String,
    pub(crate) code: Option<Code>,
    /// Whether this is the part that makes the line differ from the one it replaced.
    pub(crate) marked: bool,
}

impl Body {
    /// The file at `path`, which differs by `diff`.
    pub(crate) fn of(path: &str, diff: FileDiff) -> Self {
        let mut searched = path.to_lowercase();
        let shown = match diff {
            FileDiff::Hunks { hunks } => {
                for line in hunks.iter().flat_map(|hunk| &hunk.lines) {
                    if line.side != LineSide::Both {
                        searched.push('\n');
                        searched.push_str(&line.text.to_lowercase());
                    }
                }
                Shown::Lines(Lines::of(path, &hunks))
            }
            FileDiff::Binary => Shown::Binary,
            FileDiff::Filtered => Shown::Filtered,
            FileDiff::TooLarge => Shown::TooLarge,
            _ => Shown::Unknown,
        };
        Self { shown, searched }
    }

    pub(crate) fn lines(&self) -> Option<&Lines> {
        match &self.shown {
            Shown::Lines(lines) if !lines.rows.is_empty() => Some(lines),
            _ => None,
        }
    }
}

impl Lines {
    /// The first row that says `text`, which is in lower case.
    pub(crate) fn saying(&self, text: &str) -> Option<usize> {
        self.rows.iter().position(|row| match row {
            Row::Gap(_) => false,
            Row::Line(line) => line.text().to_lowercase().contains(text),
        })
    }

    fn of(path: &str, hunks: &[Hunk]) -> Self {
        let total: usize = hunks.iter().map(|hunk| hunk.lines.len()).sum();
        // A file that ends its lines the way Windows does would show it on every line.
        // One that does so on some lines only is worth seeing.
        let returns = hunks
            .iter()
            .flat_map(|hunk| &hunk.lines)
            .all(|line| line.text.ends_with('\r'));
        let mut rows = Vec::with_capacity(total + hunks.len());
        let mut changes = Vec::new();
        let mut last = 0;
        for (index, hunk) in hunks.iter().enumerate() {
            if index > 0 || hunk.before.max(hunk.after) > 1 {
                rows.push(Row::Gap(spelled(&hunk.under)));
            }
            let mut colors =
                (total <= MOST_COLORED).then(|| Highlighter::new(syntaxes(), language(path)));
            let (mut before, mut after) = (hunk.before, hunk.after);
            let mut changed = false;
            let from = rows.len();
            for line in &hunk.lines {
                let text = match returns {
                    true => line.text.strip_suffix('\r').unwrap_or(&line.text),
                    false => &line.text,
                };
                let text = spelled(text);
                let number = match line.side {
                    LineSide::Before => before,
                    _ => after,
                };
                before += u64::from(line.side != LineSide::After);
                after += u64::from(line.side != LineSide::Before);
                let change = (line.side != LineSide::Both).then(|| {
                    if !changed {
                        changes.push(rows.len());
                    }
                    changes.len() - 1
                });
                changed = change.is_some();
                last = last.max(number);
                rows.push(Row::Line(Line {
                    side: line.side,
                    number,
                    change,
                    // What is gone is dimmed as a whole, and is no part of the newer
                    // file, whose colors go on past it.
                    runs: match line.side {
                        LineSide::Before => vec![Run::plain(text)],
                        _ => colored(text, colors.as_mut()),
                    },
                    unended: line.unended,
                }));
            }
            mark(&mut rows[from..]);
        }
        Self {
            rows,
            changes,
            digits: last.to_string().len().max(4),
            starts: Mutex::default(),
        }
    }

    /// The rows that are lines.
    pub(crate) fn lines(&self) -> impl Iterator<Item = (usize, &Line)> {
        self.rows
            .iter()
            .enumerate()
            .filter_map(|(row, each)| match each {
                Row::Line(line) => Some((row, line)),
                Row::Gap(_) => None,
            })
    }

    /// The number that the line at `row` has in the newer file. One that is gone from it has
    /// that of the line that follows.
    pub(crate) fn newer(&self, row: usize) -> Option<u64> {
        let is_newer = |(_, line): &(usize, &Line)| line.side != LineSide::Before;
        let after = self.lines().skip_while(|(at, _)| *at < row).find(is_newer);
        let last = || self.lines().filter(is_newer).last();
        after.or_else(last).map(|(_, line)| line.number)
    }

    /// The first row at or after `row`, or else before it, that is a line.
    pub(crate) fn line_near(&self, row: usize) -> usize {
        let is_line = |row: &usize| matches!(self.rows.get(*row), Some(Row::Line(_)));
        (row..self.rows.len())
            .find(is_line)
            .or_else(|| (0..row.min(self.rows.len())).rev().find(is_line))
            .unwrap_or(0)
    }

    /// The cells that a line's text has in `width`: the number, the sign, and a space
    /// after each stand in front of it.
    pub(crate) fn room(&self, width: usize) -> usize {
        width.saturating_sub(self.digits + 4).max(1)
    }

    /// Give `read` where each row starts when the text has `room` cells, with where the
    /// last one ends behind them.
    pub(crate) fn starts<T>(&self, room: usize, read: impl FnOnce(&[usize]) -> T) -> T {
        let mut cache = self.starts.lock().unwrap_or_else(PoisonError::into_inner);
        if cache.0 != room || cache.1.is_empty() {
            let mut at = 0;
            let mut starts = Vec::with_capacity(self.rows.len() + 1);
            for row in &self.rows {
                starts.push(at);
                at += match row {
                    Row::Gap(_) => 1,
                    Row::Line(line) => line.wrapped(room).len(),
                };
            }
            starts.push(at);
            *cache = (room, starts);
        }
        read(&cache.1)
    }
}

impl Line {
    /// The line in pieces of `room` cells. There is always one, which is empty for an
    /// empty line.
    pub(crate) fn wrapped(&self, room: usize) -> Vec<Vec<Run>> {
        let mut pieces = vec![Vec::new()];
        let mut used = 0;
        for run in &self.runs {
            let mut rest = Run {
                text: String::new(),
                ..run.clone()
            };
            for ch in run.text.chars() {
                let wide = ch.width().unwrap_or(0);
                if used + wide > room && used > 0 {
                    let full = std::mem::take(&mut rest.text);
                    push(&mut pieces, &rest, full);
                    pieces.push(Vec::new());
                    used = 0;
                }
                used += wide;
                rest.text.push(ch);
            }
            let full = std::mem::take(&mut rest.text);
            push(&mut pieces, &rest, full);
        }
        pieces
    }
}

fn push(pieces: &mut [Vec<Run>], like: &Run, text: String) {
    if let Some(piece) = pieces.last_mut().filter(|_| !text.is_empty()) {
        piece.push(Run {
            text,
            ..like.clone()
        });
    }
}

impl Run {
    fn plain(text: String) -> Self {
        Self {
            text,
            code: None,
            marked: false,
        }
    }
}

/// What the highlighter knows the language of `path` by: its extension, or its name when
/// it has none, as `Makefile`.
fn language(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.')
        .map_or(name, |(_, extension)| extension)
}

fn colored(text: String, colors: Option<&mut Highlighter>) -> Vec<Run> {
    let Some(styled) = colors.and_then(|colors| colors.line(&text, syntaxes())) else {
        return vec![Run::plain(text)];
    };
    styled
        .into_iter()
        .map(|styled| Run {
            text: styled.text,
            code: Some(styled.group),
            marked: false,
        })
        .collect()
}

/// `text` with every character that a terminal would act on, or draw as nothing, spelled
/// out in its place, so that what is read here is what the file has.
pub(crate) fn spelled(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\t' => out.push_str(TAB),
            ch if ch.is_control() || is_invisible(ch) => {
                let _ = write!(out, "\\u{{{:x}}}", ch as u32);
            }
            ch => out.push(ch),
        }
    }
    out
}

/// Mark what differs in lines that replaced as many others.
fn mark(rows: &mut [Row]) {
    let side = |row: Option<&Row>| match row {
        Some(Row::Line(line)) => Some(line.side),
        _ => None,
    };
    let mut at = 0;
    while at < rows.len() {
        let gone = at;
        while side(rows.get(at)) == Some(LineSide::Before) {
            at += 1;
        }
        let new = at;
        while side(rows.get(at)) == Some(LineSide::After) {
            at += 1;
        }
        if at == gone {
            at += 1;
            continue;
        }
        if at - new != new - gone {
            continue;
        }
        let (older, newer) = rows[gone..at].split_at_mut(new - gone);
        for pair in older.iter_mut().zip(newer) {
            if let (Row::Line(older), Row::Line(newer)) = pair
                && let Some((was, is)) = differs(&older.text(), &newer.text())
            {
                older.mark(&was);
                newer.mark(&is);
            }
        }
    }
}

/// Where two lines differ, in characters, when they share enough for that to help.
fn differs(older: &str, newer: &str) -> Option<(Range<usize>, Range<usize>)> {
    let older: Vec<char> = older.chars().collect();
    let newer: Vec<char> = newer.chars().collect();
    let same = |(one, other): &(&char, &char)| one == other;
    let head = older.iter().zip(&newer).take_while(same).count();
    let tail = older[head..]
        .iter()
        .rev()
        .zip(newer[head..].iter().rev())
        .take_while(same)
        .count();
    let longer = older.len().max(newer.len());
    ((head + tail) as f64 >= longer as f64 * SHARED)
        .then(|| (head..older.len() - tail, head..newer.len() - tail))
}

impl Line {
    pub(crate) fn text(&self) -> String {
        self.runs.iter().map(|run| run.text.as_str()).collect()
    }

    /// Mark the characters in `range`.
    fn mark(&mut self, range: &Range<usize>) {
        let mut at = 0;
        let mut runs = Vec::with_capacity(self.runs.len() + 2);
        for run in self.runs.drain(..) {
            let mut part = Run {
                text: String::new(),
                ..run
            };
            for ch in run.text.chars() {
                let marked = range.contains(&at);
                if marked != part.marked && !part.text.is_empty() {
                    runs.push(part.clone());
                    part.text.clear();
                }
                part.marked = marked;
                part.text.push(ch);
                at += 1;
            }
            if !part.text.is_empty() {
                runs.push(part);
            }
        }
        self.runs = runs;
    }
}

#[cfg(test)]
mod tests;
