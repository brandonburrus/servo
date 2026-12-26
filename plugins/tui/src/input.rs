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
//!
//! With vim editing on, the field also keeps its mode and its undo history, which
//! [`vim`] reads and writes.

use std::ops::Range;
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use servo_agent_sdk::{Attachment, AttachmentKind, display_safe};
use unicode_width::UnicodeWidthChar;

use crate::keymap::{KeyAction, Keymap};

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
    pub(crate) placed: Vec<Placed>,
    /// The files that go with it and have no label in `text`: those of a message that came
    /// back from the session.
    pub(crate) files: Vec<Attachment>,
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
        self.files.extend(next.files);
        if !self.text.is_empty() && !next.text.is_empty() {
            self.text.push('\n');
        }
        let from = self.text.len();
        self.text.push_str(&next.text);
        let moved = next.pasted.into_iter();
        self.pasted
            .extend(moved.map(|range| from + range.start..from + range.end));
        let moved = next.placed.into_iter();
        self.placed.extend(moved.map(|placed| Placed {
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
        for cut in self.labels() {
            words.push_str(&self.text[at..cut.start]);
            at = cut.end;
        }
        words.push_str(&self.text[at..]);
        words
    }

    /// Where `range` of the line is in [`Draft::words`].
    pub(crate) fn in_words(&self, range: &Range<usize>) -> Range<usize> {
        let moved = |at: usize| {
            let before = self.labels().take_while(|cut| cut.start < at);
            at - before.map(|cut| cut.end.min(at) - cut.start).sum::<usize>()
        };
        moved(range.start)..moved(range.end)
    }

    /// What of the line is not in its words: the label of each file and one space after it.
    fn labels(&self) -> impl Iterator<Item = Range<usize>> {
        self.placed.iter().map(|placed| {
            let Range { start, end } = placed.range;
            start..end + usize::from(self.text[end..].starts_with(' '))
        })
    }

    /// The files of the line, the same bytes only once.
    pub(crate) fn attached(&self) -> Vec<&Attachment> {
        let placed = self.placed.iter().map(|placed| &*placed.file);
        let mut files: Vec<&Attachment> = Vec::new();
        for file in placed.chain(&self.files) {
            if !files.iter().any(|known| known.bytes() == file.bytes()) {
                files.push(file);
            }
        }
        files
    }

    /// [`Draft::attached`], to be sent.
    pub(crate) fn attachments(&self) -> Vec<Attachment> {
        self.attached().into_iter().cloned().collect()
    }
}

/// One paste in the field: where it sits in the text, and what a placeholder there
/// stands for.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Paste {
    range: Range<usize>,
    held: Option<Behind>,
}

/// What a placeholder stands for, shared with the undo steps and the register that name the
/// same one.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Behind {
    /// A paste too large to show.
    Text(Arc<str>),
    /// An attached file.
    File(Arc<Attachment>),
}

impl Behind {
    /// The bytes it holds, whose address tells it from every other.
    fn bytes(&self) -> &[u8] {
        match self {
            Self::Text(text) => text.as_bytes(),
            Self::File(file) => file.bytes(),
        }
    }
}

/// The pastes of `draft`: written out, but for the files.
fn pastes_of(draft: &Draft) -> Vec<Paste> {
    draft
        .pasted
        .iter()
        .map(|range| Paste {
            range: range.clone(),
            held: draft
                .placed
                .iter()
                .find(|placed| placed.range == *range)
                .map(|placed| Behind::File(Arc::clone(&placed.file))),
        })
        .collect()
}

/// A stretch of a field, with the pastes in it still marked and still standing for
/// their text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Clip {
    text: String,
    /// In order, in the bytes of `text`.
    pastes: Vec<Paste>,
}

impl Clip {
    fn push(&mut self, next: &Self) {
        let from = self.text.len();
        self.text.push_str(&next.text);
        self.pastes
            .extend(next.pastes.iter().map(|paste| paste.moved(from)));
    }
}

impl Paste {
    /// This paste, `by` bytes further on.
    fn moved(&self, by: usize) -> Self {
        Self {
            range: self.range.start + by..self.range.end + by,
            held: self.held.clone(),
        }
    }
}

/// What a recording has put in the field so far.
#[derive(Clone, Debug, Default)]
struct Dictated {
    /// Where it is in the text, with the space that parts it from what was before.
    range: Range<usize>,
    /// The words that will not change, as they were heard.
    settled: String,
    /// The words that still may.
    partial: String,
    /// Where in the text the words that still may change begin.
    unsettled: usize,
}

#[derive(Default)]
pub(crate) struct Input {
    text: String,
    cursor: usize,
    /// The pasted stretches of `text`, in order and never overlapping.
    pastes: Vec<Paste>,
    /// The files of what came back to the field from the session, which have no label. They
    /// stay in it whatever becomes of the words, until a message is sent or the field is
    /// cleared.
    pub(crate) files: Vec<Attachment>,
    /// What the recording that is on, or whose last words are awaited, wrote.
    dictated: Option<Dictated>,
    /// How many times the text has been edited, counted from the first.
    ///
    /// The completion list is read from the text rather than kept beside it, and a
    /// list closed with escape is closed only for the line it was closed on. The
    /// count is what says the line is a different one, so no way of changing the
    /// line — a key, a paste, a history walk, an answer taken back — has to tell
    /// the list that it did.
    edits: u64,
    /// The mode, the undo history and the rest of vim editing, when it is on.
    vim: Option<Box<vim::Vim>>,
}

impl Input {
    /// The field as it is shown, with a held paste as its placeholder. Anything that
    /// sends the line or hands it off reads [`Input::draft`] instead, or it sends the
    /// label.
    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    /// Whether there is nothing to send: no word, and no file either.
    pub(crate) fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && self.files.is_empty()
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
        self.dictated = None;
        self.edits = self.edits.wrapping_add(1);
        self.replaced();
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
        self.dictated = None;
        self.cursor = self.text.len();
        self.files.splice(0..0, draft.files);
        self.edits = self.edits.wrapping_add(1);
        self.replaced();
    }

    /// Put a draft back on lines of its own ahead of what is there, and leave the cursor
    /// on the same words.
    pub(crate) fn restore_ahead(&mut self, mut draft: Draft) {
        if self.text.is_empty() {
            self.restore(draft);
        } else {
            self.files.splice(0..0, std::mem::take(&mut draft.files));
            if !draft.text.is_empty() {
                self.prepend(&format!("{}\n", draft.text));
                self.pastes.splice(0..0, pastes_of(&draft));
            }
        }
        self.start_over();
    }

    /// Mark each file of `was` where its label still is in the text, after an editor had the
    /// line. One whose label is gone is dropped.
    fn mark_files(&mut self, was: Draft) {
        for placed in was.placed {
            let label = &was.text[placed.range];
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

    /// What the prompt reads as when it is sent, without taking it. The files that have no
    /// label stay with it.
    pub(crate) fn draft(&self) -> Draft {
        let mut draft = Draft {
            text: String::with_capacity(self.text.len()),
            pasted: Vec::with_capacity(self.pastes.len()),
            ..Draft::default()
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
                draft.placed.push(Placed {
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
            ..Draft::default()
        }
    }

    pub(crate) fn clear(&mut self) {
        self.keep_change();
        self.cursor = 0;
        self.text.clear();
        self.pastes.clear();
        self.files.clear();
        self.dictated = None;
        self.edits = self.edits.wrapping_add(1);
        self.start_over();
    }

    /// Type `text` at the cursor.
    pub(crate) fn insert(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.splice(self.cursor, self.cursor, text);
        self.cursor += text.len();
    }

    /// Type a key that no binding claims, unless Ctrl is held.
    pub(crate) fn type_key(&mut self, key: &KeyEvent) {
        if let KeyCode::Char(ch) = key.code
            && !key.modifiers.contains(KeyModifiers::CONTROL)
        {
            self.insert(&ch.to_string());
        }
    }

    /// Edit a field that has one line with a key of the prompt.
    pub(crate) fn edit_line(&mut self, keymap: &Keymap, key: &KeyEvent) {
        match keymap.focus(key) {
            Some(KeyAction::CursorLeft) => drop(self.left()),
            Some(KeyAction::CursorRight) => drop(self.right()),
            Some(KeyAction::LineStart) => drop(self.line_start()),
            Some(KeyAction::LineEnd) => drop(self.line_end()),
            Some(KeyAction::DeleteBackward) => drop(self.backspace()),
            Some(KeyAction::DeleteForward) => drop(self.delete()),
            Some(KeyAction::DeleteWord) => drop(self.delete_word()),
            Some(_) => {}
            None => self.type_key(key),
        }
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
            (
                format!("[Pasted {lines} lines]"),
                Some(Behind::Text(text.into())),
            )
        } else if chars > HELD_CHARS {
            (
                format!("[Pasted {chars} characters]"),
                Some(Behind::Text(text.into())),
            )
        } else {
            (text, None)
        };
        self.hold(&shown, held);
        self.settle();
    }

    /// Attach `file` at the cursor: its placeholder and a space after it, so that what is
    /// typed next stands apart.
    pub(crate) fn attach(&mut self, file: Attachment) {
        let label = self.label_for(&file);
        self.hold(&label, Some(Behind::File(Arc::new(file))));
        self.insert(" ");
        self.settle();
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
        let range = 0..shown.len();
        let clip = Clip {
            text: shown.to_owned(),
            pastes: vec![Paste { range, held }],
        };
        self.put(at..at, &clip);
        self.cursor = at + clip.text.len();
    }

    /// The stretch of the field in `range`, whose ends are inside no placeholder.
    fn clip(&self, range: Range<usize>) -> Clip {
        let pastes = self.pastes.iter().filter_map(|paste| {
            let start = paste.range.start.max(range.start);
            let end = paste.range.end.min(range.end);
            (start < end).then(|| Paste {
                range: start - range.start..end - range.start,
                held: paste.held.clone(),
            })
        });
        Clip {
            pastes: pastes.collect(),
            text: self.text[range].to_owned(),
        }
    }

    /// Put `clip` where `range` was, with its pastes still pastes. The cursor is the
    /// caller's.
    fn put(&mut self, range: Range<usize>, clip: &Clip) {
        self.splice(range.start, range.end, &clip.text);
        // `splice` split or shifted every paste around the new text; its own go in among
        // them in order.
        let end = range.start + clip.text.len();
        let place = self
            .pastes
            .iter()
            .position(|paste| paste.range.start >= end)
            .unwrap_or(self.pastes.len());
        let pastes = clip.pastes.iter().map(|paste| paste.moved(range.start));
        self.pastes.splice(place..place, pastes);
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
    /// pastes on the wrong bytes, the edit count, which reopens the completion list,
    /// unmoved, and the undo history of vim editing without a step for it.
    fn splice(&mut self, start: usize, end: usize, new: &str) {
        self.move_dictated(start, end, new.len());
        self.track(start..end, new.len());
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

    /// Keep what a recording wrote on its own words through an edit of `start..end`.
    ///
    /// Text typed where the recording writes goes after it: the words that are still to
    /// come were said first. An edit of the recorded words themselves makes them the
    /// person's, and nothing more is written over them.
    fn move_dictated(&mut self, start: usize, end: usize, added: usize) {
        let Some(dictated) = &mut self.dictated else {
            return;
        };
        let range = &dictated.range;
        if start >= range.end {
            return;
        }
        if end > range.start {
            self.dictated = None;
            return;
        }
        let moved = |at: usize| at - (end - start) + added;
        dictated.range = moved(range.start)..moved(range.end);
        dictated.unsettled = moved(dictated.unsettled);
    }

    /// Have a recording write at the cursor, or after the character it is on in NORMAL,
    /// which goes to INSERT.
    pub(crate) fn begin_dictation(&mut self) {
        if self.normal() == Some(true) {
            self.drop_command();
            self.press('a');
        }
        self.dictated = Some(Dictated {
            range: self.cursor..self.cursor,
            unsettled: self.cursor,
            ..Dictated::default()
        });
    }

    /// Whether a recording may still write here. It may not once the line was sent, thrown
    /// away, or edited where the recording wrote.
    pub(crate) fn dictating(&self) -> bool {
        self.dictated.is_some()
    }

    /// Show `text` as the words that may still change, in place of those before.
    pub(crate) fn dictate_partial(&mut self, text: &str) {
        self.write_dictated(|dictated| dictated.partial = spoken(text));
    }

    /// Keep `text`, in place of the words that could still change.
    pub(crate) fn dictate_settled(&mut self, text: &str) {
        self.write_dictated(|dictated| {
            dictated.settled.push_str(&spoken(text));
            dictated.partial.clear();
        });
    }

    /// The recording is over: only what was settled stays.
    pub(crate) fn finish_dictation(&mut self) {
        self.write_dictated(|dictated| dictated.partial.clear());
        let Some(dictated) = self.dictated.take() else {
            return;
        };
        // Words said in the middle of a line do not run into the one after them.
        let end = dictated.range.end;
        let follows = self.text[end..].chars().next();
        if !dictated.range.is_empty()
            && follows.is_some_and(char::is_alphanumeric)
            && !self.text[..end].ends_with(char::is_whitespace)
        {
            self.splice(end, end, " ");
            if self.cursor >= end {
                self.cursor += 1;
            }
        }
        // The person can have gone to NORMAL while the last words settled.
        self.settle();
    }

    /// Keep every word that is shown, and write no more.
    pub(crate) fn accept_dictation(&mut self) {
        self.dictated = None;
    }

    /// Take out what the recording wrote, and write no more.
    pub(crate) fn drop_dictation(&mut self) {
        self.write_dictated(|dictated| {
            dictated.settled.clear();
            dictated.partial.clear();
        });
        self.dictated = None;
    }

    /// The words that may still change, which the view draws apart.
    pub(crate) fn unsettled(&self) -> Option<Range<usize>> {
        self.dictated
            .as_ref()
            .map(|dictated| dictated.unsettled..dictated.range.end)
            .filter(|range| !range.is_empty())
    }

    /// Change what the recording said, and write it where it stands.
    fn write_dictated(&mut self, change: impl FnOnce(&mut Dictated)) {
        // Out of the field while it is written, so `splice` does not take it for an edit
        // of the recorded words.
        let Some(mut dictated) = self.dictated.take() else {
            return;
        };
        change(&mut dictated);
        let Range { start, end } = dictated.range;
        let said = format!("{}{}", dictated.settled, dictated.partial);
        let parted = self.text[..start]
            .chars()
            .next_back()
            .is_none_or(char::is_whitespace);
        // The source spaces its own words, and the field knows what they follow.
        let words = said.trim_start();
        let lead = if parted || words.is_empty() { "" } else { " " };
        let cut = said.len() - words.len();
        let settled = dictated.settled.len().saturating_sub(cut);
        let new = format!("{lead}{words}");
        self.splice(start, end, &new);
        let after = start + new.len();
        if self.cursor >= end {
            self.cursor = self.cursor - end + after;
        } else if self.cursor > start {
            self.cursor = after;
        }
        dictated.unsettled = start
            + if settled == 0 {
                0
            } else {
                lead.len() + settled
            };
        dictated.range = start..after;
        self.dictated = Some(dictated);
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
                self.pass_line_end();
                true
            }
            None => false,
        }
    }

    /// The start of the line the cursor is on.
    pub(crate) fn line_start(&mut self) -> bool {
        self.seek(self.start_of_line(self.cursor))
    }

    /// The end of the line the cursor is on.
    pub(crate) fn line_end(&mut self) -> bool {
        self.seek(self.end_of_line(self.cursor))
    }

    fn start_of_line(&self, at: usize) -> usize {
        self.text[..at].rfind('\n').map_or(0, |at| at + 1)
    }

    /// Where the line that `at` is on ends: at its line break, or at the end of the text.
    fn end_of_line(&self, at: usize) -> usize {
        self.text[at..]
            .find('\n')
            .map_or(self.text.len(), |end| at + end)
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
        self.before_at(self.cursor)
    }

    fn before_at(&self, at: usize) -> Option<usize> {
        self.text[..at]
            .char_indices()
            .next_back()
            .map(|(at, _)| self.outside_held(at, false))
    }

    /// The byte offset just past the character at the cursor: the end of the
    /// placeholder when that is what it is.
    fn after(&self) -> Option<usize> {
        self.after_at(self.cursor)
    }

    fn after_at(&self, at: usize) -> Option<usize> {
        self.text[at..]
            .chars()
            .next()
            .map(|ch| self.outside_held(at + ch.len_utf8(), true))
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

/// Recognized text as the field takes it: words on one line, and nothing that a terminal
/// would act on.
fn spoken(text: &str) -> String {
    text.chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect()
}

pub(crate) mod vim;

#[cfg(test)]
mod tests;
