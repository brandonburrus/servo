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
//!
//! An attached file is a placeholder too, `[Image: shot.png]`. It stands for no text: the
//! line keeps the label, and the file goes to the session beside the line's own words.

use std::ops::Range;
use std::sync::Arc;

use servo_agent_sdk::{Attachment, AttachmentKind, display_safe};
use unicode_width::UnicodeWidthChar;

/// A paste of more lines than this is held as a placeholder.
const HELD_LINES: usize = 10;
/// A paste of more characters than this is held as a placeholder.
const HELD_CHARS: usize = 1000;
/// The most characters of a file's name its placeholder shows.
const LABEL_NAME: usize = 40;

/// What the field holds, as it is sent: every placeholder replaced by the text it
/// stands for, and the bytes that were pasted marked.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Draft {
    pub(crate) text: String,
    /// Byte ranges of `text` that arrived as a paste, in order. The label of a file is
    /// one of them: it was not typed.
    pub(crate) pasted: Vec<Range<usize>>,
    /// The files the line carries, in order, each where its label is in `text`.
    pub(crate) files: Vec<Placed>,
}

/// A file on a line, and where the label is that stands for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Placed {
    pub(crate) range: Range<usize>,
    pub(crate) file: Arc<Attachment>,
}

impl Draft {
    /// Whether the byte at `at` was typed rather than pasted.
    pub(crate) fn typed_at(&self, at: usize) -> bool {
        !self.pasted.iter().any(|range| range.contains(&at))
    }

    /// This draft, and `next` on a line of its own under it.
    pub(crate) fn then(mut self, next: Self) -> Self {
        self.text.push('\n');
        let from = self.text.len();
        self.text.push_str(&next.text);
        let moved = next.pasted.into_iter();
        self.pasted
            .extend(moved.map(|range| from + range.start..from + range.end));
        let moved = next.files.into_iter();
        self.files.extend(moved.map(|placed| Placed {
            range: from + placed.range.start..from + placed.range.end,
            ..placed
        }));
        self
    }

    /// The line's own words, without the label of each file and one space after it: what
    /// the model is sent, and what the history keeps.
    pub(crate) fn words(&self) -> String {
        let mut words = String::with_capacity(self.text.len());
        let mut at = 0;
        for placed in &self.files {
            words.push_str(&self.text[at..placed.range.start]);
            at = placed.range.end;
            at += usize::from(self.text[at..].starts_with(' '));
        }
        words.push_str(&self.text[at..]);
        words
    }

    /// The files of the line, the same bytes only once.
    pub(crate) fn attachments(&self) -> Vec<Attachment> {
        let mut files: Vec<Attachment> = Vec::new();
        for placed in &self.files {
            if !files.iter().any(|file| file.bytes() == placed.file.bytes()) {
                files.push((*placed.file).clone());
            }
        }
        files
    }
}

/// One paste in the field: where it sits in the text, and what a placeholder there
/// stands for.
#[derive(Clone)]
struct Paste {
    range: Range<usize>,
    held: Option<Behind>,
}

/// What a placeholder stands for.
#[derive(Clone)]
enum Behind {
    /// A paste too large to show.
    Text(String),
    /// An attached file.
    File(Arc<Attachment>),
}

/// The pastes of `draft`: written out, but for the files.
fn pastes_of(draft: &Draft) -> Vec<Paste> {
    draft
        .pasted
        .iter()
        .map(|range| Paste {
            range: range.clone(),
            held: draft
                .files
                .iter()
                .find(|placed| placed.range == *range)
                .map(|placed| Behind::File(Arc::clone(&placed.file))),
        })
        .collect()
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
    /// The field as it is shown, with a held paste as its placeholder. Anything that
    /// sends the line or hands it off reads [`Input::draft`] instead, or it sends the
    /// label.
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
        self.pastes = pastes_of(&draft);
        self.text = draft.text;
        self.cursor = self.text.len();
        self.edits = self.edits.wrapping_add(1);
    }

    /// Put a draft back on lines of its own ahead of what is there, and leave the cursor
    /// on the same words.
    pub(crate) fn restore_ahead(&mut self, draft: Draft) {
        if self.text.is_empty() {
            self.restore(draft);
            return;
        }
        self.prepend(&format!("{}\n", draft.text));
        self.pastes.splice(0..0, pastes_of(&draft));
    }

    /// Replace the prompt with what an editor left of it. Each file goes back to where its
    /// label still is, and one whose label is gone is dropped.
    pub(crate) fn edited(&mut self, text: String) {
        let files = self.draft();
        self.replace(text);
        for placed in files.files {
            let label = &files.text[placed.range];
            let taken = |at: usize| self.pastes.iter().any(|paste| paste.range.contains(&at));
            let found = self
                .text
                .match_indices(label)
                .map(|(at, _)| at)
                .find(|at| !taken(*at));
            if let Some(at) = found {
                self.pastes.push(Paste {
                    range: at..at + label.len(),
                    held: Some(Behind::File(placed.file)),
                });
            }
        }
        self.pastes.sort_by_key(|paste| paste.range.start);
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
            files: Vec::new(),
        };
        let mut at = 0;
        for paste in &self.pastes {
            draft.text.push_str(&self.text[at..paste.range.start]);
            let from = draft.text.len();
            match &paste.held {
                Some(Behind::Text(held)) => draft.text.push_str(held),
                Some(Behind::File(_)) | None => {
                    draft.text.push_str(&self.text[paste.range.clone()]);
                }
            }
            let range = from..draft.text.len();
            draft.pasted.push(range.clone());
            if let Some(Behind::File(file)) = &paste.held {
                draft.files.push(Placed {
                    range,
                    file: Arc::clone(file),
                });
            }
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
            files: Vec::new(),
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

    /// Put `text` ahead of what is there, and leave the cursor on the same words.
    pub(crate) fn prepend(&mut self, text: &str) {
        self.splice(0, 0, text);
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
            (format!("[Pasted {lines} lines]"), Some(Behind::Text(text)))
        } else if chars > HELD_CHARS {
            (
                format!("[Pasted {chars} characters]"),
                Some(Behind::Text(text)),
            )
        } else {
            (text, None)
        };
        self.hold(&shown, held);
    }

    /// Attach `file` at the cursor: its placeholder and a space after it, so that what is
    /// typed next stands apart.
    pub(crate) fn attach(&mut self, file: Attachment) {
        let label = self.label_for(&file);
        self.hold(&label, Some(Behind::File(Arc::new(file))));
        self.insert(" ");
    }

    /// What the placeholder of `file` reads: unlike every other in the field, so that a
    /// label always means one file.
    fn label_for(&self, file: &Attachment) -> String {
        let kind = match file.kind() {
            Ok(AttachmentKind::Pdf) => "PDF",
            Ok(AttachmentKind::Wav | AttachmentKind::Mp3) => "Audio",
            Ok(_) => "Image",
            Err(_) => "File",
        };
        let name = display_safe(file.name());
        let mut shown: String = name.chars().take(LABEL_NAME).collect();
        if shown.len() < name.len() {
            shown.push('…');
        }
        let taken = |label: &str| {
            let mut pastes = self.pastes.iter();
            pastes.any(|paste| paste.held.is_some() && self.text[paste.range.clone()] == *label)
        };
        let first = format!("[{kind}: {shown}]");
        if !taken(&first) {
            return first;
        }
        (2..)
            .map(|number| format!("[{kind}: {shown} {number}]"))
            .find(|label| !taken(label))
            .unwrap_or(first)
    }

    /// Put `shown` at the cursor as something that was not typed, with what it stands for.
    fn hold(&mut self, shown: &str, held: Option<Behind>) {
        let at = self.cursor;
        self.splice(at, at, shown);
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
    ///
    /// Every edit goes through here: one that changed `text` directly would leave the
    /// pastes on the wrong bytes and the edit count, which reopens the completion
    /// list, unmoved.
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
mod tests;
