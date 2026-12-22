//! The line being typed.
//!
//! A prompt is a `String` and a byte offset into it, and both move together: the
//! offset is always on a character boundary, so a cursor placed after a multi-byte
//! character is a cursor that can be drawn and can delete.
//!
//! The field also remembers which of its bytes arrived as a paste. A paste is
//! someone else's text: it never opens the completion list, never makes the line a
//! slash command, and is never read for mentions, however it starts. A large paste
//! is held out of the field and drawn as one `[Pasted N lines]` placeholder that
//! moves and deletes as a single character, and it is expanded where the line is
//! read for sending.

use std::ops::Range;

use unicode_width::UnicodeWidthChar;

/// A paste of more lines than this is held as a placeholder.
const HELD_LINES: usize = 10;
/// A paste of more characters than this is held as a placeholder.
const HELD_CHARS: usize = 1000;

/// What the field holds, as it is sent: every placeholder replaced by the text it
/// stands for, and the bytes that were pasted marked.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Draft {
    pub(crate) text: String,
    /// Byte ranges of `text` that arrived as a paste, in order.
    pub(crate) pasted: Vec<Range<usize>>,
}

impl Draft {
    /// Whether the byte at `at` was typed rather than pasted.
    pub(crate) fn typed_at(&self, at: usize) -> bool {
        !self.pasted.iter().any(|range| range.contains(&at))
    }
}

/// One paste in the field: where it sits in the text, and when it was too large to
/// show, the text the placeholder stands for.
#[derive(Clone)]
struct Paste {
    range: Range<usize>,
    held: Option<String>,
}

#[derive(Default)]
pub(crate) struct Input {
    text: String,
    cursor: usize,
    /// The pasted stretches of `text`, in order and never overlapping.
    pastes: Vec<Paste>,
    /// How many times the text has been edited, counted from the first.
    ///
    /// The completion list is read from the text rather than kept beside it, and a
    /// list closed with escape is closed only for the line it was closed on. The
    /// count is what says the line is a different one, so no way of changing the
    /// line — a key, a paste, a history walk, an answer taken back — has to tell
    /// the list that it did.
    edits: u64,
}

impl Input {
    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.text.trim().is_empty()
    }

    pub(crate) fn cursor(&self) -> usize {
        self.cursor
    }

    /// How many times the text has been edited, which is how the list knows the
    /// line it answered is not the line in the field any more.
    pub(crate) fn edits(&self) -> u64 {
        self.edits
    }

    /// Replace the prompt with `text`, cursor at the end: what the history hands back.
    ///
    /// Recalled text was sent as it stands, so none of it is a paste any more.
    pub(crate) fn replace(&mut self, text: impl Into<String>) {
        self.text = text.into();
        self.cursor = self.text.len();
        self.pastes.clear();
        self.edits = self.edits.wrapping_add(1);
    }

    /// Put back a draft that was set aside, with the stretches of it that were
    /// pasted still marked as pasted.
    ///
    /// They come back written out rather than as a placeholder: what was held out of
    /// sight is not worth having to read twice, and a line that is shown whole is
    /// the one a person can tell the words of.
    pub(crate) fn restore(&mut self, draft: Draft) {
        self.text = draft.text;
        self.cursor = self.text.len();
        self.pastes = draft
            .pasted
            .into_iter()
            .map(|range| Paste { range, held: None })
            .collect();
        self.edits = self.edits.wrapping_add(1);
    }

    /// Take the prompt out, leaving an empty one: what sending does.
    pub(crate) fn take(&mut self) -> String {
        self.take_draft().text
    }

    /// Take the prompt out as it is sent, with the stretches that were pasted.
    pub(crate) fn take_draft(&mut self) -> Draft {
        let draft = self.draft();
        self.clear();
        draft
    }

    /// What the prompt reads as when it is sent, without taking it.
    pub(crate) fn draft(&self) -> Draft {
        let mut draft = Draft {
            text: String::with_capacity(self.text.len()),
            pasted: Vec::with_capacity(self.pastes.len()),
        };
        let mut at = 0;
        for paste in &self.pastes {
            draft.text.push_str(&self.text[at..paste.range.start]);
            let from = draft.text.len();
            match &paste.held {
                Some(held) => draft.text.push_str(held),
                None => draft.text.push_str(&self.text[paste.range.clone()]),
            }
            draft.pasted.push(from..draft.text.len());
            at = paste.range.end;
        }
        draft.text.push_str(&self.text[at..]);
        draft
    }

    /// The field as a draft in its own coordinates, with held text still shown as
    /// its placeholder and every pasted stretch marked.
    pub(crate) fn as_draft(&self) -> Draft {
        Draft {
            text: self.text.clone(),
            pasted: self
                .pastes
                .iter()
                .map(|paste| paste.range.clone())
                .collect(),
        }
    }

    pub(crate) fn clear(&mut self) {
        self.cursor = 0;
        self.text.clear();
        self.pastes.clear();
        self.edits = self.edits.wrapping_add(1);
    }

    /// Type `text` at the cursor.
    pub(crate) fn insert(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.splice(self.cursor, self.cursor, text);
        self.cursor += text.len();
    }

    /// Put `text` where `range` was, and the cursor after it: what taking a row
    /// of the completion list does.
    pub(crate) fn replace_range(&mut self, range: Range<usize>, text: &str) {
        self.splice(range.start, range.end, text);
        self.cursor = range.start + text.len();
    }

    /// Paste `text` at the cursor.
    ///
    /// Line breaks are normalised, because a terminal sends a pasted one as `\r` or
    /// `\r\n` and the field only breaks lines on `\n`. A paste too large to read in
    /// the field is held out of it and shown as a placeholder.
    pub(crate) fn paste(&mut self, text: &str) {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        if text.is_empty() {
            return;
        }
        let lines = text.lines().count();
        let chars = text.chars().count();
        let (shown, held) = if lines > HELD_LINES {
            (format!("[Pasted {lines} lines]"), Some(text))
        } else if chars > HELD_CHARS {
            (format!("[Pasted {chars} characters]"), Some(text))
        } else {
            (text, None)
        };
        let at = self.cursor;
        self.splice(at, at, &shown);
        self.cursor = at + shown.len();
        // `splice` split or shifted every paste around the new one; this one goes in
        // among them in order.
        let range = at..self.cursor;
        let place = self
            .pastes
            .iter()
            .position(|paste| paste.range.start >= range.end)
            .unwrap_or(self.pastes.len());
        self.pastes.insert(place, Paste { range, held });
    }

    /// `range` drawn in so that neither end is inside a placeholder.
    ///
    /// A placeholder is one character with spaces in its label, and a word that is
    /// read from the text would end in the middle of it: replacing that range would
    /// leave the rest of the label as ordinary text and the paste it stood for gone.
    pub(crate) fn outside(&self, range: Range<usize>) -> Range<usize> {
        let start = self.outside_held(range.start, false);
        start..self.outside_held(range.end, false).max(start)
    }

    /// Whether the byte at `at` was typed rather than pasted.
    pub(crate) fn typed_at(&self, at: usize) -> bool {
        !self.pastes.iter().any(|paste| paste.range.contains(&at))
    }

    /// The placeholders in the text, which the view draws apart from what was typed.
    pub(crate) fn held(&self) -> Vec<Range<usize>> {
        self.pastes
            .iter()
            .filter(|paste| paste.held.is_some())
            .map(|paste| paste.range.clone())
            .collect()
    }

    /// Replace `text[start..end]` with `new`, and keep the pastes where they were.
    ///
    /// Typing next to a paste leaves the paste as it was, typing inside one splits
    /// it in two around the typed text, and a deletion clips or removes what it
    /// covers. The cursor is the caller's.
    fn splice(&mut self, start: usize, end: usize, new: &str) {
        self.text.replace_range(start..end, new);
        self.edits = self.edits.wrapping_add(1);
        let removed = end - start;
        let added = new.len();
        let moved = |at: usize| at - removed + added;
        let mut kept = Vec::with_capacity(self.pastes.len() + 1);
        for paste in std::mem::take(&mut self.pastes) {
            let (from, to) = (paste.range.start, paste.range.end);
            if to <= start {
                kept.push(paste);
            } else if from >= end {
                kept.push(Paste {
                    range: moved(from)..moved(to),
                    ..paste
                });
            } else if start == end {
                // Typed inside a paste: both halves are still the paste, and the
                // typed text between them is not. A placeholder is one character
                // and has no inside, so it could only get here by a bug; it keeps
                // its label as plain text rather than a label with no text behind
                // it.
                kept.push(Paste {
                    range: from..start,
                    held: None,
                });
                kept.push(Paste {
                    range: start + added..to + added,
                    held: None,
                });
            } else {
                // A deletion that reaches into the paste keeps what it did not
                // reach. A placeholder cut in part is no longer the thing it
                // stood for, so what is left of its label is plain text.
                if from < start {
                    kept.push(Paste {
                        range: from..start,
                        held: None,
                    });
                }
                if to > end {
                    kept.push(Paste {
                        range: start + added..moved(to),
                        held: None,
                    });
                }
            }
        }
        self.pastes = kept;
    }

    /// Delete the character before the cursor, or the whole placeholder.
    pub(crate) fn backspace(&mut self) -> bool {
        match self.before() {
            Some(index) => {
                self.splice(index, self.cursor, "");
                self.cursor = index;
                true
            }
            None => false,
        }
    }

    /// Delete the character after the cursor, or the whole placeholder.
    pub(crate) fn delete(&mut self) -> bool {
        match self.after() {
            Some(index) => {
                self.splice(self.cursor, index, "");
                true
            }
            None => false,
        }
    }

    pub(crate) fn left(&mut self) -> bool {
        match self.before() {
            Some(index) => {
                self.cursor = index;
                true
            }
            None => false,
        }
    }

    pub(crate) fn right(&mut self) -> bool {
        match self.after() {
            Some(index) => {
                self.cursor = index;
                true
            }
            None => false,
        }
    }

    /// The start of the line the cursor is on.
    pub(crate) fn line_start(&mut self) -> bool {
        let start = self.text[..self.cursor].rfind('\n').map_or(0, |at| at + 1);
        self.seek(start)
    }

    /// The end of the line the cursor is on.
    pub(crate) fn line_end(&mut self) -> bool {
        let end = self.text[self.cursor..]
            .find('\n')
            .map_or(self.text.len(), |at| self.cursor + at);
        self.seek(end)
    }

    /// Delete from the cursor back to the start of the word before it.
    pub(crate) fn delete_word(&mut self) -> bool {
        // The whitespace the cursor sits after is not a word of its own: a line
        // break at the end of the line before, or a tab, would be the whole of
        // what one press deletes and the word behind it would stay. Skipped
        // first, and taken with the word, which is what a shell does with it.
        let before = self.text[..self.cursor].trim_end();
        let start = match before
            .char_indices()
            .rev()
            .find(|(_, ch)| ch.is_whitespace())
        {
            Some((at, ch)) => at + ch.len_utf8(),
            None => 0,
        };
        // A placeholder's label has spaces in it and is one character, so a word
        // that starts inside one starts at its edge.
        let start = self.outside_held(start, false);
        if start == self.cursor {
            return false;
        }
        self.splice(start, self.cursor, "");
        self.cursor = start;
        true
    }

    /// Move the cursor a line up, keeping its column where the line is long enough.
    pub(crate) fn up_line(&mut self) -> bool {
        let start = self.text[..self.cursor].rfind('\n').map_or(0, |at| at + 1);
        if start == 0 {
            return false;
        }
        // The column is counted in what the terminal shows, not in bytes: the
        // same offset into two lines does not put the cursor under itself when
        // one of them is wider than the other.
        let column = columns(&self.text[start..self.cursor]);
        let previous = &self.text[..start - 1];
        let previous_start = previous.rfind('\n').map_or(0, |at| at + 1);
        let at = previous_start + at_column(&previous[previous_start..], column);
        self.seek(at)
    }

    /// Move the cursor a line down, keeping its column where the line is long enough.
    pub(crate) fn down_line(&mut self) -> bool {
        let start = self.text[..self.cursor].rfind('\n').map_or(0, |at| at + 1);
        let column = columns(&self.text[start..self.cursor]);
        let Some(end) = self.text[self.cursor..]
            .find('\n')
            .map(|at| self.cursor + at)
        else {
            return false;
        };
        let after = &self.text[end + 1..];
        let below = after.split('\n').next().unwrap_or_default();
        let at = end + 1 + at_column(below, column);
        self.seek(at)
    }

    /// Whether the cursor is on the first line.
    pub(crate) fn on_first_line(&self) -> bool {
        !self.text[..self.cursor].contains('\n')
    }

    /// Whether the cursor is on the last line.
    pub(crate) fn on_last_line(&self) -> bool {
        !self.text[self.cursor..].contains('\n')
    }

    /// The byte offset of the character before the cursor: the start of the
    /// placeholder when that is what it is.
    fn before(&self) -> Option<usize> {
        self.text[..self.cursor]
            .char_indices()
            .next_back()
            .map(|(at, _)| self.outside_held(at, false))
    }

    /// The byte offset just past the character at the cursor: the end of the
    /// placeholder when that is what it is.
    fn after(&self) -> Option<usize> {
        self.text[self.cursor..]
            .chars()
            .next()
            .map(|ch| self.outside_held(self.cursor + ch.len_utf8(), true))
    }

    /// `at`, moved to the edge of the placeholder it falls inside. The cursor is
    /// never between the two halves of one, since it is a single character.
    fn outside_held(&self, at: usize, forward: bool) -> usize {
        match self
            .pastes
            .iter()
            .find(|paste| paste.held.is_some() && paste.range.start < at && at < paste.range.end)
        {
            Some(paste) if forward => paste.range.end,
            Some(paste) => paste.range.start,
            None => at,
        }
    }

    fn seek(&mut self, at: usize) -> bool {
        let at = at.min(self.text.len());
        let at = (0..=at)
            .rev()
            .find(|at| self.text.is_char_boundary(*at))
            .unwrap_or(0);
        // A move that lands inside a placeholder lands on the nearer edge.
        let at =
            match self.pastes.iter().find(|paste| {
                paste.held.is_some() && paste.range.start < at && at < paste.range.end
            }) {
                Some(paste) if at - paste.range.start > paste.range.end - at => paste.range.end,
                Some(paste) => paste.range.start,
                None => at,
            };
        if at == self.cursor {
            return false;
        }
        self.cursor = at;
        true
    }
}

/// How many display cells `text` takes.
fn columns(text: &str) -> usize {
    text.chars()
        .map(|ch| UnicodeWidthChar::width(ch).unwrap_or(0))
        .sum()
}

/// The byte offset in `line` nearest display column `column`.
fn at_column(line: &str, column: usize) -> usize {
    let mut used = 0usize;
    let mut at = 0usize;
    for (index, ch) in line.char_indices() {
        let wide = UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + wide > column {
            return index;
        }
        used += wide;
        at = index + ch.len_utf8();
    }
    at
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cursor_steps_over_whole_characters() {
        let mut input = Input::default();
        input.insert("é");
        assert_eq!(input.cursor(), "é".len());
        input.left();
        assert_eq!(
            input.cursor(),
            0,
            "the cursor never lands inside a character"
        );
        input.backspace();
        assert_eq!(
            input.text(),
            "é",
            "deleting before the first character does nothing"
        );
        input.delete();
        assert!(
            input.is_empty(),
            "deleting over a character takes all of it"
        );
    }

    #[test]
    fn a_word_is_deleted_back_to_its_space() {
        let mut input = Input::default();
        input.insert("run the tests");
        input.delete_word();
        assert_eq!(input.text(), "run the ");
        input.delete_word();
        assert_eq!(input.text(), "run ");
    }

    /// The whitespace at the cursor is not a word of its own: one press takes it
    /// with the word behind it, whether it is a line break or a tab, and a press
    /// that has nothing to take leaves the text alone.
    #[test]
    fn a_word_is_deleted_across_the_whitespace_after_it() {
        let mut input = Input::default();
        input.insert("one\n");
        assert!(input.delete_word());
        assert_eq!(input.text(), "");
        let mut input = Input::default();
        input.insert("one\ttwo");
        assert!(input.delete_word());
        assert_eq!(input.text(), "one\t");
        let mut input = Input::default();
        assert!(!input.delete_word());
    }

    #[test]
    fn a_line_up_keeps_the_column_when_the_line_is_long_enough() {
        let mut input = Input::default();
        input.insert("abcde\nxz\njkl");
        assert!(input.up_line());
        assert!(input.up_line());
        assert_eq!(input.cursor(), 2);
        assert!(input.on_first_line());
    }

    #[test]
    fn a_line_up_keeps_the_column_the_terminal_shows() {
        let mut input = Input::default();
        input.insert("abcd\néa");
        assert!(input.up_line());
        assert_eq!(
            input.cursor(),
            2,
            "the column is counted in cells, so the wide line puts the cursor under itself"
        );
        assert!(input.down_line());
        assert_eq!(input.cursor(), "abcd\néa".len());
    }

    /// Stepping right is the one move that has nowhere to go on an empty prompt,
    /// and an empty insert is not an edit at all: the prompt does not change.
    #[test]
    fn the_cursor_steps_right_until_the_prompt_runs_out() {
        let mut input = Input::default();
        assert!(!input.right(), "an empty prompt has nowhere to step");
        assert!(!input.left(), "nor anywhere to step back to");
        assert!(!input.delete(), "and nothing after the cursor to take");
        let edits = input.edits();
        input.insert("");
        assert_eq!(input.edits(), edits, "an empty insert is not an edit");
        input.insert("ab");
        input.line_start();
        assert!(input.right());
        assert_eq!(input.cursor(), 1, "one character a press");
        assert!(input.right());
        assert!(!input.right(), "the end of the prompt is where it stops");
        assert_eq!(input.cursor(), "ab".len());
    }

    /// Home and end belong to the line the cursor is on rather than to the
    /// prompt, and a move that would not move is not an edit.
    #[test]
    fn home_and_end_reach_the_ends_of_the_line_under_the_cursor() {
        let mut input = Input::default();
        input.insert("one\ntwo\nthree");
        assert!(
            !input.line_end(),
            "the cursor is already at the end of the last line"
        );
        assert!(input.line_start(), "the last line starts after the break");
        assert_eq!(input.cursor(), "one\ntwo\n".len());
        assert!(!input.line_start(), "already there");
        assert!(input.line_end());
        assert_eq!(input.cursor(), "one\ntwo\nthree".len());
        // Up through the middle line to the first, where the end of a line is
        // the break rather than the end of the prompt.
        assert!(input.up_line());
        assert_eq!(input.cursor(), "one\ntwo".len(), "the middle line, kept to");
        assert!(input.up_line());
        assert_eq!(
            input.cursor(),
            3,
            "the first line, kept to as far as it goes"
        );
        assert!(!input.line_end(), "already at the end of its line");
        assert!(input.line_start());
        assert_eq!(input.cursor(), 0);
        assert!(
            !input.line_start(),
            "the first line starts where the prompt does"
        );
    }

    /// The moves stop at the edges of the prompt, and a move that would not move
    /// is not a move.
    #[test]
    fn a_move_past_the_edge_of_the_prompt_stays_where_it_is() {
        let mut input = Input::default();
        input.insert("one");
        assert!(!input.up_line(), "the first line has no line above it");
        assert!(!input.down_line(), "the last line has no line below it");
        assert!(input.on_first_line());
        assert!(input.on_last_line(), "one line is both the first and last");
        input.insert("\ntwo");
        assert!(!input.on_first_line(), "the cursor is on the line below");
        assert!(input.on_last_line());
        assert!(!input.down_line(), "there is no line below the last one");
        assert!(input.up_line(), "the line above is where a move lands");
        assert_eq!(input.cursor(), 3, "the column is kept as far as it reaches");
        assert!(input.on_first_line());
        assert!(!input.up_line(), "already on the first line");
        assert!(input.down_line(), "and down is back onto the line below");
        assert_eq!(input.cursor(), 7, "the short line below takes the column");
    }

    fn lines(count: usize) -> String {
        (1..=count)
            .map(|n| format!("line {n}"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// A paste is the text it was and is remembered as pasted; what is typed next
    /// to it is not part of it, on either side.
    #[test]
    fn a_paste_is_remembered_and_the_typing_around_it_is_not() {
        let mut input = Input::default();
        input.insert("see ");
        input.paste("/etc/hosts");
        input.insert(" now");
        assert_eq!(input.text(), "see /etc/hosts now");
        assert!(input.typed_at(0), "the words before it were typed");
        assert!(!input.typed_at(4), "its first byte was pasted");
        assert!(!input.typed_at(13), "so was its last");
        assert!(input.typed_at(14), "the words after it were typed");
        let draft = input.draft();
        assert_eq!(draft.text, "see /etc/hosts now");
        assert_eq!(draft.pasted, vec![4..14]);
        assert!(!draft.typed_at(5));
    }

    /// A terminal sends a pasted line break as a carriage return, and the field
    /// only breaks lines on a line feed.
    #[test]
    fn a_pastes_line_breaks_are_line_feeds() {
        let mut input = Input::default();
        input.paste("one\r\ntwo\rthree\nfour");
        assert_eq!(input.text(), "one\ntwo\nthree\nfour");
        input.paste("");
        assert_eq!(
            input.text(),
            "one\ntwo\nthree\nfour",
            "nothing is not a paste"
        );
    }

    /// A paste too large to read in the field is one placeholder in it and the
    /// whole text where the line is read, whichever way it is large.
    #[test]
    fn a_large_paste_is_held_behind_a_placeholder() {
        let mut input = Input::default();
        input.insert("read ");
        let long = lines(42);
        input.paste(&long);
        assert_eq!(input.text(), "read [Pasted 42 lines]");
        assert_eq!(input.held(), vec![5..22]);
        let draft = input.draft();
        assert_eq!(draft.text, format!("read {long}"));
        assert_eq!(draft.pasted, vec![5..5 + long.len()]);

        let mut input = Input::default();
        input.paste(&"x".repeat(1001));
        assert_eq!(input.text(), "[Pasted 1001 characters]");
        assert_eq!(input.draft().text.len(), 1001);

        let mut input = Input::default();
        input.paste(&lines(10));
        input.paste(&"y".repeat(1000));
        assert!(
            input.held().is_empty(),
            "ten lines and a thousand characters still show"
        );
    }

    /// The placeholder is one character to every key that moves or deletes.
    #[test]
    fn a_placeholder_moves_and_deletes_as_one_character() {
        let mut input = Input::default();
        input.insert("a");
        input.paste(&lines(11));
        input.insert("b");
        assert_eq!(input.text(), "a[Pasted 11 lines]b");
        assert!(input.left());
        assert!(input.left());
        assert_eq!(input.cursor(), 1, "one step back crosses the placeholder");
        assert!(input.right());
        assert_eq!(input.cursor(), 18, "one step forward crosses it again");
        assert!(input.left());
        assert!(input.delete());
        assert_eq!(input.text(), "ab", "the whole placeholder goes");
        assert_eq!(
            input.draft().text,
            "ab",
            "and the text it stood for with it"
        );
        assert!(input.held().is_empty());

        let mut input = Input::default();
        input.paste(&lines(11));
        assert!(input.backspace());
        assert!(input.is_empty());

        let mut input = Input::default();
        input.insert("run ");
        input.paste(&lines(11));
        assert!(input.delete_word());
        assert_eq!(
            input.text(),
            "run ",
            "a word does not start inside a placeholder"
        );
        assert!(input.delete_word());
        assert_eq!(input.text(), "");
    }

    /// A move between lines that lands inside a placeholder lands on its nearer
    /// edge rather than between the halves of a character.
    #[test]
    fn a_line_move_never_lands_inside_a_placeholder() {
        let mut input = Input::default();
        input.paste(&lines(11));
        input.insert("\nabcde");
        assert!(input.up_line());
        assert_eq!(
            input.cursor(),
            0,
            "column 5 is nearer the start than the end"
        );
        let mut input = Input::default();
        input.paste(&lines(11));
        input.insert("\nabcdefghijklm");
        assert!(input.up_line());
        assert_eq!(input.cursor(), 17, "column 13 is nearer the end");
    }

    /// Typing inside a pasted stretch splits it around the typed text, and a
    /// deletion keeps what it did not reach.
    #[test]
    fn editing_a_paste_keeps_what_is_still_pasted() {
        let mut input = Input::default();
        input.paste("abcdef");
        input.left();
        input.left();
        input.left();
        input.insert("X");
        assert_eq!(input.text(), "abcXdef");
        assert_eq!(input.draft().pasted, vec![0..3, 4..7]);
        assert!(input.typed_at(3));

        input.backspace();
        input.backspace();
        assert_eq!(input.text(), "abdef");
        assert_eq!(input.draft().pasted, vec![0..2, 2..5]);
        assert!((0..5).all(|at| !input.typed_at(at)));

        let mut input = Input::default();
        input.paste("abc def");
        assert!(input.delete_word());
        assert_eq!(input.text(), "abc ");
        assert_eq!(input.draft().pasted, vec![0..4]);
    }

    /// Text put in the field from outside the keys was sent before and was not a
    /// paste, and sending takes the pastes with the text.
    #[test]
    fn only_a_paste_is_a_paste() {
        let mut input = Input::default();
        input.paste("/a");
        input.replace("/b");
        assert!(input.typed_at(0), "a recalled line is the person's own");
        input.paste(&lines(11));
        input.insert("!");
        let taken = input.take_draft();
        assert!(taken.text.ends_with('!'));
        assert_eq!(taken.pasted, vec![2..2 + lines(11).len()]);
        assert!(input.text().is_empty());
        assert!(input.held().is_empty());
        input.paste("kept");
        input.clear();
        assert!(input.draft().pasted.is_empty());
    }

    /// A range read out of the text that ends inside a placeholder is drawn in to
    /// its edge, so replacing it never cuts the placeholder in two.
    #[test]
    fn a_range_is_drawn_in_to_the_edge_of_a_placeholder() {
        let mut input = Input::default();
        input.insert("@sr");
        input.paste(&lines(12));
        assert_eq!(input.text(), "@sr[Pasted 12 lines]");
        // The word `@sr[Pasted` read from the text ends inside the label.
        assert_eq!(input.outside(0..10), 0..3);
        assert_eq!(
            input.outside(0..3),
            0..3,
            "a range that is clear is as it was"
        );
        assert_eq!(
            input.outside(0..20),
            0..20,
            "and one that takes the whole of it"
        );
        assert_eq!(input.outside(10..12), 3..3, "one wholly inside is nothing");
        input.replace_range(input.outside(0..10), "@src/");
        assert_eq!(input.draft().text, format!("@src/{}", lines(12)));
        assert_eq!(input.held().len(), 1, "the placeholder is still one");
    }
}
