//! Where the motions and the text objects of vim editing reach.
//!
//! Everything here reads the field and moves nothing. A placeholder is one character, so
//! each step from one character to the next goes through [`Input::after_at`] and
//! [`Input::before_at`], and none of these can answer with a place inside one.

use std::ops::Range;

use super::super::{Input, at_column};

/// Where a motion goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Motion {
    Left,
    Right,
    Down,
    Up,
    Word,
    /// [`Motion::Word`] under an operator, where the last of them stops at the line's end.
    WordOnLine,
    Back,
    WordEnd,
    LineStart,
    FirstCharacter,
    LineEnd,
    /// The first line or the last, or the one a count names.
    Line {
        last: bool,
    },
    Find {
        find: Find,
        back: bool,
        /// Whether it is `;` or `,`, which must not stay where the find before left it.
        again: bool,
    },
}

/// What `f` or `t` looks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Find {
    pub(super) what: char,
    /// Whether it stops just before it.
    pub(super) short: bool,
}

/// A place a motion goes to, and what an operator covers on the way there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct To {
    pub(super) at: usize,
    pub(super) reach: Reach,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Reach {
    /// Up to the character, and not it.
    Before,
    Including,
    /// The whole of every line between.
    Lines,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Object {
    kind: ObjectKind,
    around: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ObjectKind {
    Word,
    Quotes,
    Parentheses,
}

/// What a character is to the motions that go by words.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Blank,
    Break,
    Letter,
    Mark,
    /// A placeholder, by where it starts: each is a word by itself.
    Held(usize),
}

impl Kind {
    fn is_blank(self) -> bool {
        matches!(self, Self::Blank | Self::Break)
    }
}

impl Motion {
    pub(super) fn of(key: char) -> Option<Self> {
        Some(match key {
            'h' => Self::Left,
            'l' => Self::Right,
            'j' => Self::Down,
            'k' => Self::Up,
            'w' => Self::Word,
            'b' => Self::Back,
            'e' => Self::WordEnd,
            '0' => Self::LineStart,
            '^' => Self::FirstCharacter,
            '$' => Self::LineEnd,
            'G' => Self::Line { last: true },
            _ => return None,
        })
    }
}

impl Object {
    pub(super) fn of(key: char, around: bool) -> Option<Self> {
        let kind = match key {
            'w' => ObjectKind::Word,
            '"' => ObjectKind::Quotes,
            '(' | ')' => ObjectKind::Parentheses,
            _ => return None,
        };
        Some(Self { kind, around })
    }
}

impl Input {
    /// Where `motion` goes from the cursor, `count` times. `None` when there is nowhere to go.
    ///
    /// `column` is the one `j` and `k` keep.
    pub(super) fn reach(
        &self,
        motion: Motion,
        count: Option<usize>,
        column: Option<usize>,
    ) -> Option<To> {
        let from = self.cursor;
        let times = count.unwrap_or(1);
        let (at, reach) = match motion {
            Motion::Left => {
                let start = self.start_of_line(from);
                let step = |at| self.before_at(at).filter(|before| *before >= start);
                (repeated(from, times, step), Reach::Before)
            }
            Motion::Right => {
                let step = |at| self.after_at(at).filter(|_| !self.at_line_end(at));
                (repeated(from, times, step), Reach::Before)
            }
            Motion::Down if self.on_last_line() => return None,
            Motion::Up if self.on_first_line() => return None,
            Motion::Down => {
                let line = self.start_of_line(self.lines_below(from, times));
                (self.on_line(line, column), Reach::Lines)
            }
            Motion::Up => {
                let step = |at: usize| Some(self.start_of_line(at.checked_sub(1)?));
                let line = repeated(self.start_of_line(from), times, step);
                (self.on_line(line, column), Reach::Lines)
            }
            Motion::Word => {
                let step = |at| Some(self.next_word(at)).filter(|next| *next > at);
                (repeated(from, times, step), Reach::Before)
            }
            Motion::WordOnLine => {
                let step = |at| Some(self.next_word(at)).filter(|next| *next > at);
                let last = repeated(from, times - 1, step);
                (self.next_word_on_line(last), Reach::Before)
            }
            Motion::Back => {
                self.before_at(from)?;
                (
                    repeated(from, times, |at| self.word_start(at)),
                    Reach::Before,
                )
            }
            Motion::WordEnd => {
                let step = |at| Some(self.word_end(at)).filter(|end| *end > at);
                (repeated(from, times, step), Reach::Including)
            }
            Motion::LineStart => (self.start_of_line(from), Reach::Before),
            Motion::FirstCharacter => (self.first_character(from), Reach::Before),
            Motion::LineEnd => {
                let end = self.end_of_line(self.lines_below(from, times - 1));
                let start = self.start_of_line(end);
                let last = self.before_at(end).filter(|last| *last >= start);
                (last.unwrap_or(end), Reach::Including)
            }
            Motion::Line { last } => {
                let line = match (count, last) {
                    (Some(number), _) => self.lines_below(0, number - 1),
                    (None, true) => self.text.len(),
                    (None, false) => 0,
                };
                (self.first_character(line), Reach::Lines)
            }
            Motion::Find { find, back, again } => return self.find(find, back, again, times),
        };
        Some(To { at, reach })
    }

    /// The `times`th of what `find` looks for, on the cursor's line.
    fn find(&self, find: Find, back: bool, again: bool, times: usize) -> Option<To> {
        let start = self.start_of_line(self.cursor);
        let step = |at: usize| match back {
            true => self.before_at(at).filter(|before| *before >= start),
            false => self
                .after_at(at)
                .filter(|after| !self.at_line_end(at) && !self.at_line_end(*after)),
        };
        let mut at = self.cursor;
        let mut left = times;
        let mut first = true;
        // The character beside the cursor is the one the last `t` stopped at.
        let beside = again && find.short && times == 1;
        while left > 0 {
            at = step(at)?;
            let skipped = std::mem::take(&mut first) && beside;
            if !skipped && self.is_char(at, find.what) {
                left -= 1;
            }
        }
        let at = match (find.short, back) {
            (false, _) => at,
            (true, false) => self.before_at(at)?,
            (true, true) => self.after_at(at)?,
        };
        let reach = match back {
            true => Reach::Before,
            false => Reach::Including,
        };
        Some(To { at, reach })
    }

    /// What `object` covers around the cursor.
    pub(super) fn object(&self, object: Object) -> Option<Range<usize>> {
        match object.kind {
            ObjectKind::Word => Some(self.word_object(object.around)),
            ObjectKind::Quotes => {
                let (start, end) = (
                    self.start_of_line(self.cursor),
                    self.end_of_line(self.cursor),
                );
                let marks: Vec<usize> = self
                    .characters(start..end)
                    .filter(|at| self.is_char(*at, '"'))
                    .collect();
                let mut pairs = marks.chunks_exact(2).map(|pair| (pair[0], pair[1]));
                let pair = pairs.find(|(_, close)| *close >= self.cursor)?;
                Some(between(pair, object.around))
            }
            ObjectKind::Parentheses => {
                let mut open = Vec::new();
                for at in self.characters(0..self.text.len()) {
                    if self.is_char(at, '(') {
                        open.push(at);
                    } else if self.is_char(at, ')')
                        && let Some(from) = open.pop()
                        && from <= self.cursor
                        && self.cursor <= at
                    {
                        // The first pair to close around the cursor is the nearest.
                        return Some(between((from, at), object.around));
                    }
                }
                None
            }
        }
    }

    fn word_object(&self, around: bool) -> Range<usize> {
        let (first, last) = (
            self.start_of_line(self.cursor),
            self.end_of_line(self.cursor),
        );
        if self.cursor >= last {
            return self.cursor..self.cursor;
        }
        let ahead = |from: usize| match from < last {
            true => self.run_end(from),
            false => from,
        };
        let behind = |from: usize| match self.before_at(from).filter(|at| *at >= first) {
            Some(before) => self.run_start(before),
            None => from,
        };
        let (start, end) = (self.run_start(self.cursor), ahead(self.cursor));
        if !around {
            return start..end;
        }
        // Blanks go with the word after them, and a word with the blanks after it.
        if self.is_blank(self.cursor) || (end < last && self.is_blank(end)) {
            return start..ahead(end);
        }
        match self.before_at(start).filter(|at| *at >= first) {
            Some(before) if self.is_blank(before) => behind(start)..end,
            _ => start..end,
        }
    }

    /// Where each character of `range` starts, a placeholder being one.
    fn characters(&self, range: Range<usize>) -> impl Iterator<Item = usize> {
        let next = move |at: &usize| self.after_at(*at).filter(|at| *at < range.end);
        let first = Some(range.start).filter(|_| !range.is_empty());
        std::iter::successors(first, next)
    }

    /// Whether the character at `at` is `what`. A placeholder is no character of its label.
    fn is_char(&self, at: usize, what: char) -> bool {
        self.text[at..].starts_with(what) && !matches!(self.kind(at), Kind::Held(_))
    }

    /// Whether `at` is after the last character of its line.
    pub(super) fn at_line_end(&self, at: usize) -> bool {
        matches!(self.text.as_bytes().get(at), None | Some(b'\n'))
    }

    /// Whether there is no word at `at`.
    pub(super) fn is_blank(&self, at: usize) -> bool {
        self.kind(at).is_blank()
    }

    /// The end of the text counts as a line break.
    fn kind(&self, at: usize) -> Kind {
        if let Some(paste) = self
            .pastes
            .iter()
            .find(|paste| paste.held.is_some() && paste.range.contains(&at))
        {
            return Kind::Held(paste.range.start);
        }
        match self.text[at..].chars().next() {
            None | Some('\n') => Kind::Break,
            Some(ch) if ch.is_whitespace() => Kind::Blank,
            Some(ch) if ch.is_alphanumeric() || ch == '_' => Kind::Letter,
            Some(_) => Kind::Mark,
        }
    }

    /// Whether `at` is on a line with nothing in it, which is a word.
    fn on_empty_line(&self, at: usize) -> bool {
        self.at_line_end(at) && self.start_of_line(at) == at
    }

    /// Past the last of the characters from `at` on that are of its kind.
    fn run_end(&self, at: usize) -> usize {
        let kind = self.kind(at);
        let step = |at| {
            self.after_at(at)
                .filter(|_| at < self.text.len() && self.kind(at) == kind)
        };
        repeated(at, usize::MAX, step)
    }

    /// The first of the characters before `at` that are of its kind with none between.
    fn run_start(&self, at: usize) -> usize {
        let kind = self.kind(at);
        let step = |at| self.before_at(at).filter(|at| self.kind(*at) == kind);
        repeated(at, usize::MAX, step)
    }

    /// Where the word after the one at `at` starts, or the end of the text.
    fn next_word(&self, at: usize) -> usize {
        let past = match self.is_blank(at) {
            false => self.run_end(at),
            true if self.on_empty_line(at) => self.after_at(at).unwrap_or(at),
            true => at,
        };
        let step = |at| {
            self.after_at(at)
                .filter(|_| self.is_blank(at) && !self.on_empty_line(at))
        };
        repeated(past, usize::MAX, step)
    }

    /// [`Input::next_word`], as far as it is on the same line.
    fn next_word_on_line(&self, at: usize) -> usize {
        self.next_word(at).min(self.end_of_line(at))
    }

    /// Where the word that ends before `at` starts.
    fn word_start(&self, at: usize) -> Option<usize> {
        let step = |at| {
            self.before_at(at)
                .filter(|_| self.is_blank(at) && !self.on_empty_line(at))
        };
        let last = repeated(self.before_at(at)?, usize::MAX, step);
        Some(match self.is_blank(last) {
            true => last,
            false => self.run_start(last),
        })
    }

    /// The last character of the word that ends after `at`, or of the text.
    fn word_end(&self, at: usize) -> usize {
        let step = |at| self.after_at(at).filter(|_| self.is_blank(at));
        let start = repeated(self.after_at(at).unwrap_or(at), usize::MAX, step);
        self.before_at(self.run_end(start)).unwrap_or(at).max(at)
    }

    /// Past the end of the word at `at`, or of the `times`th word counting it.
    pub(super) fn words_end(&self, at: usize, times: usize) -> usize {
        let last = self.before_at(self.run_end(at)).unwrap_or(at);
        let step = |at| Some(self.word_end(at)).filter(|end| *end > at);
        let last = repeated(last, times - 1, step);
        self.after_at(last).unwrap_or(last)
    }

    /// The first character of the line `at` is on that is no blank, or its last.
    pub(super) fn first_character(&self, at: usize) -> usize {
        let start = self.start_of_line(at);
        let line = &self.text[start..self.end_of_line(at)];
        start + (line.len() - line.trim_start().len())
    }

    /// A place on the line `count` below the one `at` is on, or on the last one.
    pub(super) fn lines_below(&self, at: usize, count: usize) -> usize {
        let step = |at| Some(self.end_of_line(at) + 1).filter(|next| *next <= self.text.len());
        repeated(at, count, step)
    }

    /// The place at `column` of the line that starts at `line`.
    fn on_line(&self, line: usize, column: Option<usize>) -> usize {
        let text = &self.text[line..self.end_of_line(line)];
        self.outside_held(line + at_column(text, column.unwrap_or(0)), false)
    }
}

/// `step` taken from `from` up to `times` times, as long as there is one to take.
fn repeated(from: usize, times: usize, step: impl Fn(usize) -> Option<usize>) -> usize {
    let mut at = from;
    for _ in 0..times {
        match step(at) {
            Some(next) => at = next,
            None => break,
        }
    }
    at
}

/// What stands between two marks of one byte each, or that and the marks.
fn between((open, close): (usize, usize), around: bool) -> Range<usize> {
    match around {
        true => open..close + 1,
        false => open + 1..close,
    }
}
