//! The line being typed.
//!
//! A prompt is a `String` and a byte offset into it, and both move together: the
//! offset is always on a character boundary, so a cursor placed after a multi-byte
//! character is a cursor that can be drawn and can delete.

use unicode_width::UnicodeWidthChar;

#[derive(Default)]
pub(crate) struct Input {
    text: String,
    cursor: usize,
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
    pub(crate) fn replace(&mut self, text: impl Into<String>) {
        self.text = text.into();
        self.cursor = self.text.len();
        self.edits = self.edits.wrapping_add(1);
    }

    /// Take the prompt out, leaving an empty one: what sending does.
    pub(crate) fn take(&mut self) -> String {
        self.cursor = 0;
        self.edits = self.edits.wrapping_add(1);
        std::mem::take(&mut self.text)
    }

    pub(crate) fn clear(&mut self) {
        self.cursor = 0;
        self.text.clear();
        self.edits = self.edits.wrapping_add(1);
    }

    pub(crate) fn insert(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.text.insert_str(self.cursor, text);
        self.cursor += text.len();
        self.edits = self.edits.wrapping_add(1);
    }

    /// Delete the character before the cursor.
    pub(crate) fn backspace(&mut self) -> bool {
        match self.before() {
            Some(index) => {
                self.text.replace_range(index..self.cursor, "");
                self.cursor = index;
                self.edits = self.edits.wrapping_add(1);
                true
            }
            None => false,
        }
    }

    /// Delete the character after the cursor.
    pub(crate) fn delete(&mut self) -> bool {
        match self.after() {
            Some(index) => {
                self.text.replace_range(self.cursor..index, "");
                self.edits = self.edits.wrapping_add(1);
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
        if start == self.cursor {
            return false;
        }
        self.text.replace_range(start..self.cursor, "");
        self.cursor = start;
        self.edits = self.edits.wrapping_add(1);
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

    /// The byte offset of the character before the cursor.
    fn before(&self) -> Option<usize> {
        self.text[..self.cursor]
            .char_indices()
            .next_back()
            .map(|(at, _)| at)
    }

    /// The byte offset just past the character at the cursor.
    fn after(&self) -> Option<usize> {
        self.text[self.cursor..]
            .chars()
            .next()
            .map(|ch| self.cursor + ch.len_utf8())
    }

    fn seek(&mut self, at: usize) -> bool {
        let at = at.min(self.text.len());
        let at = (0..=at)
            .rev()
            .find(|at| self.text.is_char_boundary(*at))
            .unwrap_or(0);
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
}
