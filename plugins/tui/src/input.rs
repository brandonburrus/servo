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
//! line keeps the label, and the file goes to the session beside the line's own words. While
//! something is still being read, what stands for it has a [`ReadId`], by which it is found
//! when it came ([`Input::land`]).
//!
//! Text that came back to the field, from the history or an editor, is marked too. It is the
//! person's own and reads as typed, but nobody knows any more what of it was pasted, so a file
//! named in it is only looked for where the session works.
//!
//! With vim editing on, the field also keeps its mode and its undo history, which
//! [`vim`] reads and writes.

use std::ops::Range;
use std::sync::Arc;

use crossterm::event::KeyEvent;
use servo_agent_plugin_sdk::{Attachment, AttachmentKind, display_safe};

use crate::cells;
use crate::keymap::{Key, KeyAction, Keymap};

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
    /// Byte ranges of `text` that came back from the history, the editor, or the session, in
    /// order. They count as typed.
    pub(crate) recalled: Vec<Range<usize>>,
    /// Byte ranges of `text` that keys or a recording wrote here, in order. What is in none
    /// of the three was put there by Servo, such as a completion, or came in a burst.
    pub(crate) keyed: Vec<Range<usize>>,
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

    /// Whether the byte at `at` was typed here, for this line.
    pub(crate) fn typed_here_at(&self, at: usize) -> bool {
        self.typed_at(at) && !self.recalled.iter().any(|range| range.contains(&at))
    }

    /// `text` as a line that came back, of which nobody knows what was typed.
    pub(crate) fn recalled(text: String) -> Self {
        let recalled = match text.is_empty() {
            true => Vec::new(),
            false => std::iter::once(0..text.len()).collect(),
        };
        Self {
            text,
            recalled,
            ..Self::default()
        }
    }

    /// This line, where nobody is known to have typed what was not pasted.
    pub(crate) fn not_typed_here(mut self) -> Self {
        self.recalled.clear();
        self.keyed.clear();
        let mut at = 0;
        for pasted in self
            .pasted
            .iter()
            .cloned()
            .chain(std::iter::once(self.text.len()..self.text.len()))
        {
            if at < pasted.start {
                self.recalled.push(at..pasted.start);
            }
            at = pasted.end;
        }
        self
    }

    /// Put `files` in front of the line, each as its placeholder.
    pub(crate) fn led_by(self, files: Vec<Attachment>) -> Self {
        let mut lead = Input::default();
        for file in files {
            lead.attach(file);
        }
        let lead = lead.draft();
        let from = lead.text.len();
        let mut line = self;
        line.name_apart(&lead.placed_labels());
        Self {
            text: lead.text + &line.text,
            pasted: lead.pasted,
            recalled: Vec::new(),
            keyed: Vec::new(),
            placed: lead.placed,
            files: Vec::new(),
        }
        .joined(line, from)
    }

    /// Take over the marks and files of `next`, whose text begins at `from` of this one.
    fn joined(mut self, next: Self, from: usize) -> Self {
        let moved = |range: Range<usize>| from + range.start..from + range.end;
        self.files.extend(next.files);
        self.pasted.extend(next.pasted.into_iter().map(moved));
        self.recalled.extend(next.recalled.into_iter().map(moved));
        self.keyed.extend(next.keyed.into_iter().map(moved));
        self.placed
            .extend(next.placed.into_iter().map(|placed| Placed {
                range: moved(placed.range),
                ..placed
            }));
        self
    }

    /// The placeholder of each file on the line.
    fn placed_labels(&self) -> Vec<String> {
        let labels = self.placed.iter();
        labels
            .map(|placed| self.text[placed.range.clone()].to_owned())
            .collect()
    }

    /// Give each placeholder another number that reads like one of `taken`, so that the two
    /// lines can become one and a label still means one file.
    fn name_apart(&mut self, taken: &[String]) {
        let mut taken: Vec<String> = taken.to_vec();
        for at in 0..self.placed.len() {
            let range = self.placed[at].range.clone();
            let label = self.text[range.clone()].to_owned();
            if !taken.contains(&label) {
                taken.push(label);
                continue;
            }
            let mut others = self.placed_labels();
            others.extend(taken.iter().cloned());
            let new = label_of(&self.placed[at].file, |label| {
                others.iter().any(|other| other == label)
            });
            self.text.replace_range(range.clone(), &new);
            let end = |at: usize| match at >= range.end {
                true => at - range.len() + new.len(),
                false => at,
            };
            let moved = |range: &mut Range<usize>| *range = end(range.start)..end(range.end);
            self.pasted.iter_mut().for_each(moved);
            self.recalled.iter_mut().for_each(moved);
            self.keyed.iter_mut().for_each(moved);
            self.placed
                .iter_mut()
                .for_each(|placed| moved(&mut placed.range));
            taken.push(new);
        }
    }

    /// This draft, and `next` on a line of its own under it.
    pub(crate) fn then(mut self, mut next: Self) -> Self {
        next.name_apart(&self.placed_labels());
        if !self.text.is_empty() && !next.text.is_empty() {
            self.text.push('\n');
        }
        let from = self.text.len();
        self.text.push_str(&next.text);
        self.joined(next, from)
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

    /// What of [`Draft::words`] keys or a recording wrote.
    pub(crate) fn keyed_words(&self) -> Vec<Range<usize>> {
        self.keyed
            .iter()
            .map(|range| self.in_words(range))
            .collect()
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

/// Names something that is being read for the field.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ReadId(pub(crate) u64);

/// What stands for the clipboard while it is read. The space is part of it, so that nothing is
/// left when there was no image.
const READING: &str = "[Reading the clipboard] ";

/// One stretch of the field that was not typed there: where it sits in the text, and what a
/// placeholder there stands for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Paste {
    range: Range<usize>,
    held: Option<Behind>,
    /// Whether it came back to the field instead of being pasted.
    recalled: bool,
    /// What is being read that may take its place.
    read: Option<ReadId>,
}

/// What a placeholder stands for, shared with the undo steps and the register that name the
/// same one.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Behind {
    /// A paste too large to show.
    Text(Arc<str>),
    /// An attached file.
    File(Arc<Attachment>),
    /// The clipboard, which is being read.
    Clipboard,
}

impl Behind {
    /// The bytes it holds, whose address tells it from every other.
    fn bytes(&self) -> &[u8] {
        match self {
            Self::Text(text) => text.as_bytes(),
            Self::File(file) => file.bytes(),
            Self::Clipboard => &[],
        }
    }
}

/// `ranges` of a text after `cut` of it gave way to `added` bytes, which are in none of them.
fn without(ranges: Vec<Range<usize>>, cut: Range<usize>, added: usize) -> Vec<Range<usize>> {
    let moved = |at: usize| at - cut.len() + added;
    let parts = ranges.into_iter().flat_map(|range| {
        let before = range.start..range.end.min(cut.start);
        let after = range.start.max(cut.end)..range.end;
        let after = (after.start < after.end).then(|| moved(after.start)..moved(after.end));
        let before = (before.start < before.end).then_some(before);
        before.into_iter().chain(after)
    });
    parts.collect()
}

/// The marks of `draft`: its pastes written out, but for the files.
fn pastes_of(draft: &Draft) -> Vec<Paste> {
    let pasted = draft.pasted.iter().map(|range| Paste {
        range: range.clone(),
        held: draft
            .placed
            .iter()
            .find(|placed| placed.range == *range)
            .map(|placed| Behind::File(Arc::clone(&placed.file))),
        ..Paste::default()
    });
    let recalled = draft.recalled.iter().map(|range| Paste {
        range: range.clone(),
        recalled: true,
        ..Paste::default()
    });
    let mut pastes: Vec<Paste> = pasted.chain(recalled).collect();
    pastes.sort_by_key(|paste| paste.range.start);
    pastes
}

/// What the placeholder of `file` reads, unlike every one that is `taken`.
fn label_of(file: &Attachment, taken: impl Fn(&str) -> bool) -> String {
    label(
        file.kind().ok().map(AttachmentKind::media_type),
        file.name(),
        taken,
    )
}

/// What the placeholder reads of a file called `name`, unlike every one that is `taken`.
/// `kind` is its media type, when that is known.
pub(crate) fn label(kind: Option<&str>, name: &str, taken: impl Fn(&str) -> bool) -> String {
    let kind = match kind.unwrap_or_default().split_once('/') {
        Some(("image", _)) => "Image",
        Some(("audio", _)) => "Audio",
        Some(("application", "pdf")) => "PDF",
        _ => "File",
    };
    let name = display_safe(name);
    let mut shown: String = name.chars().take(LABEL_NAME).collect();
    if shown.len() < name.len() {
        shown.push('…');
    }
    let first = format!("[{kind}: {shown}]");
    if !taken(&first) {
        return first;
    }
    (2..)
        .map(|number| format!("[{kind}: {shown} {number}]"))
        .find(|label| !taken(label))
        .unwrap_or(first)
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

    /// Put `new` where the mark of `read` is, and say where that was.
    fn land(&mut self, read: ReadId, new: &Self) -> Option<Range<usize>> {
        let is_it = |paste: &Paste| {
            let gives_way = !new.text.is_empty() || paste.held == Some(Behind::Clipboard);
            paste.read == Some(read) && gives_way
        };
        let at = self.pastes.iter().position(is_it)?;
        let range = self.pastes.remove(at).range;
        self.text.replace_range(range.clone(), &new.text);
        for paste in &mut self.pastes[at..] {
            let moved = |at: usize| at - range.len() + new.text.len();
            paste.range = moved(paste.range.start)..moved(paste.range.end);
        }
        let landed = new.pastes.iter().map(|paste| paste.moved(range.start));
        self.pastes.splice(at..at, landed);
        Some(range)
    }

    /// This clip for another place: nothing that is still being read goes there.
    fn at_rest(mut self) -> Self {
        let reads = |clip: &Self| {
            let reading = clip.pastes.iter();
            let mut reading = reading.filter(|paste| paste.held == Some(Behind::Clipboard));
            reading.find_map(|paste| paste.read)
        };
        while let Some(read) = reads(&self) {
            self.land(read, &Self::default());
        }
        for paste in &mut self.pastes {
            paste.read = None;
        }
        self
    }
}

impl Paste {
    /// This paste, `by` bytes further on.
    fn moved(&self, by: usize) -> Self {
        Self {
            range: self.range.start + by..self.range.end + by,
            ..self.clone()
        }
    }

    /// What is left of this one in `range`, when it was cut or typed into. It stands for
    /// nothing any more: what is left of a label is plain text, and what was being read was
    /// not read for this.
    fn cut(&self, range: Range<usize>) -> Self {
        Self {
            range,
            recalled: self.recalled,
            ..Self::default()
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

/// The actions of the prompt that edit a line or move in it.
pub(crate) const LINE_EDITS: [KeyAction; 11] = [
    KeyAction::CursorLeft,
    KeyAction::CursorRight,
    KeyAction::WordLeft,
    KeyAction::WordRight,
    KeyAction::LineStart,
    KeyAction::LineEnd,
    KeyAction::DeleteBackward,
    KeyAction::DeleteForward,
    KeyAction::DeleteWord,
    KeyAction::DeleteToEnd,
    KeyAction::Undo,
];

/// How many steps back the field can go without vim editing.
const STEPS_BACK: usize = 100;

/// The field as it was before an edit.
struct Was {
    text: String,
    cursor: usize,
    pastes: Vec<Paste>,
    keyed: Vec<Range<usize>>,
}

#[derive(Default)]
pub(crate) struct Input {
    text: String,
    cursor: usize,
    /// The pasted stretches of `text`, in order and never overlapping.
    pastes: Vec<Paste>,
    /// The stretches of `text` that keys or a recording wrote, in order and apart. Every
    /// other edit leaves its text out, since only this is known to be the person's words.
    keyed: Vec<Range<usize>>,
    /// Whether the keys come in a burst, as a terminal hands over a paste that it does not
    /// mark.
    bursts: bool,
    /// The files of what came back to the field from the session, which have no label. They
    /// stay in it whatever becomes of the words, until a message is sent or the field is
    /// cleared.
    pub(crate) files: Vec<Attachment>,
    /// What the recording that is on, or whose last words are awaited, wrote.
    dictated: Option<Dictated>,
    /// Every placeholder that a file had on this line, the ones that are gone too: a label
    /// means one file for as long as the line is written.
    labels: Vec<String>,
    /// How many times the text has been edited, counted from the first.
    ///
    /// The completion list is read from the text rather than kept beside it, and a
    /// list closed with escape is closed only for the line it was closed on. The
    /// count is what says the line is a different one, so no way of changing the
    /// line — a key, a paste, a history walk, an answer taken back — has to tell
    /// the list that it did.
    edits: u64,
    /// What the line was before each edit, oldest first. Vim editing keeps its own.
    past: Vec<Was>,
    /// Where the word that is being typed ends, which is one step however long it gets.
    word_end: Option<usize>,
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
        let draft = Draft::recalled(text.into());
        self.pastes = pastes_of(&draft);
        self.keyed.clear();
        self.text = draft.text;
        self.cursor = self.text.len();
        self.labels.clear();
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
        self.labels = draft.placed_labels();
        self.keyed.clone_from(&draft.keyed);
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
                draft.name_apart(&self.labels);
                self.labels.extend(draft.placed_labels());
                self.prepend(&format!("{}\n", draft.text));
                self.pastes.splice(0..0, pastes_of(&draft));
                self.keyed.splice(0..0, draft.keyed);
            }
        }
        self.start_over();
    }

    /// Put a draft on lines of its own behind what is there, and the cursor after it.
    pub(crate) fn append(&mut self, mut draft: Draft) {
        self.files.append(&mut draft.files);
        if draft.text.trim().is_empty() {
            return;
        }
        draft.name_apart(&self.labels);
        self.labels.extend(draft.placed_labels());
        self.cursor = self.text.len();
        if !self.text.is_empty() {
            self.insert("\n");
        }
        let clip = Clip {
            pastes: pastes_of(&draft),
            text: draft.text,
        };
        let at = self.cursor;
        self.put(at..at, &clip);
        let keyed = draft.keyed.iter();
        self.keyed
            .extend(keyed.map(|range| at + range.start..at + range.end));
        self.cursor = self.text.len();
        self.settle();
    }

    /// Mark each file of `was` where its label still is in the text, after an editor had the
    /// line. One whose label is gone is dropped. The rest of the text came back.
    fn mark_files(&mut self, was: Draft) {
        let mut files: Vec<Paste> = Vec::with_capacity(was.placed.len());
        for placed in was.placed {
            let label = &was.text[placed.range];
            let taken = |at: usize| files.iter().any(|file| file.range.contains(&at));
            let found = self.text.match_indices(label).map(|(at, _)| at);
            if let Some(at) = found.into_iter().find(|at| !taken(*at)) {
                files.push(Paste {
                    range: at..at + label.len(),
                    held: Some(Behind::File(placed.file)),
                    ..Paste::default()
                });
            }
        }
        files.sort_by_key(|file| file.range.start);
        self.pastes.clear();
        self.keyed.clear();
        let mut at = 0;
        for file in files {
            self.mark_recalled(at..file.range.start);
            at = file.range.end;
            self.pastes.push(file);
        }
        self.mark_recalled(at..self.text.len());
    }

    fn mark_recalled(&mut self, range: Range<usize>) {
        if !range.is_empty() {
            self.pastes.push(Paste {
                range,
                recalled: true,
                ..Paste::default()
            });
        }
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
    /// label stay with it, and what is still being read has no part in it.
    pub(crate) fn draft(&self) -> Draft {
        let mut draft = Draft {
            text: String::with_capacity(self.text.len()),
            ..Draft::default()
        };
        let mut at = 0;
        // What was typed is between the pastes, and a held one is longer than its label.
        let keyed = |gap: Range<usize>, from: usize| {
            let start = gap.start;
            let parts = self
                .keyed
                .iter()
                .map(move |range| range.start.max(gap.start)..range.end.min(gap.end));
            let parts = parts.filter(|part| part.start < part.end);
            parts.map(move |part| part.start - start + from..part.end - start + from)
        };
        for paste in &self.pastes {
            draft
                .keyed
                .extend(keyed(at..paste.range.start, draft.text.len()));
            draft.text.push_str(&self.text[at..paste.range.start]);
            at = paste.range.end;
            let from = draft.text.len();
            match &paste.held {
                Some(Behind::Clipboard) => continue,
                Some(Behind::Text(held)) => draft.text.push_str(held),
                Some(Behind::File(_)) | None => {
                    draft.text.push_str(&self.text[paste.range.clone()]);
                }
            }
            let range = from..draft.text.len();
            match paste.recalled {
                true => draft.recalled.push(range.clone()),
                false => draft.pasted.push(range.clone()),
            }
            if let Some(Behind::File(file)) = &paste.held {
                draft.placed.push(Placed {
                    range,
                    file: Arc::clone(file),
                });
            }
        }
        draft
            .keyed
            .extend(keyed(at..self.text.len(), draft.text.len()));
        draft.text.push_str(&self.text[at..]);
        draft
    }

    /// The field as a draft in its own coordinates, with held text still shown as
    /// its placeholder and every pasted stretch marked.
    pub(crate) fn as_draft(&self) -> Draft {
        let ranges = |recalled: bool| {
            let pastes = self.pastes.iter();
            let pastes = pastes.filter(move |paste| paste.recalled == recalled);
            pastes.map(|paste| paste.range.clone()).collect()
        };
        Draft {
            text: self.text.clone(),
            pasted: ranges(false),
            recalled: ranges(true),
            keyed: self.keyed.clone(),
            ..Draft::default()
        }
    }

    pub(crate) fn clear(&mut self) {
        self.keep_change();
        self.cursor = 0;
        self.text.clear();
        self.pastes.clear();
        self.keyed.clear();
        self.files.clear();
        self.labels.clear();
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

    /// Type a key that no binding claims, if it types anything.
    pub(crate) fn type_key(&mut self, key: &KeyEvent) {
        if let Some(ch) = Key::typed(key) {
            self.write_key(&ch.to_string());
        }
    }

    /// Break the line with a key.
    pub(crate) fn break_line(&mut self) {
        self.write_key("\n");
    }

    /// Break the line where a `\` was typed right before the cursor, and say whether it did.
    ///
    /// Not every terminal can tell `Shift+Enter` from `Enter`. This is the new line that each
    /// of them can send, and the `\` goes, except in a shell command, which reads it.
    pub(crate) fn continues(&mut self) -> bool {
        let at = self.cursor;
        let is_typed = !self
            .pastes
            .iter()
            .any(|it| it.range.end == at && it.held.is_some());
        let breaks = is_typed && self.text[..at].ends_with('\\');
        if breaks {
            if !self.text.starts_with('!') {
                self.backspace();
            }
            self.break_line();
        }
        breaks
    }

    fn write_key(&mut self, text: &str) {
        let at = self.cursor;
        self.insert(text);
        if !self.bursts {
            self.mark_keyed(at..self.cursor);
        }
    }

    /// The next key comes in a burst or does not. In the first one that is known to, the
    /// `before` keys ahead of it came in it too.
    pub(crate) fn paced(&mut self, bursts: bool, before: usize) {
        self.bursts = bursts;
        if bursts && before > 0 {
            let written = self.text[..self.cursor].char_indices().rev();
            let from = written
                .take(before)
                .last()
                .map_or(self.cursor, |(at, _)| at);
            let keyed = std::mem::take(&mut self.keyed);
            self.keyed = without(keyed, from..self.cursor, self.cursor - from);
        }
    }

    /// Say that keys or a recording wrote `range`, which was just put there.
    fn mark_keyed(&mut self, range: Range<usize>) {
        if range.is_empty() {
            return;
        }
        let at = self.keyed.partition_point(|keyed| keyed.end <= range.start);
        self.keyed.insert(at, range);
        self.keyed.dedup_by(|next, last| {
            let touch = last.end == next.start;
            if touch {
                last.end = next.end;
            }
            touch
        });
    }

    /// Edit a field that has one line with a key of the prompt.
    pub(crate) fn edit_line(&mut self, keymap: &Keymap, key: &KeyEvent) {
        match keymap.focus(key) {
            Some(action) => drop(self.edit_by(action)),
            None => self.type_key(key),
        }
    }

    /// Do what `action` does to a line, if it is one of [`LINE_EDITS`]. Says whether it is.
    pub(crate) fn edit_by(&mut self, action: KeyAction) -> bool {
        match action {
            KeyAction::CursorLeft => self.left(),
            KeyAction::CursorRight => self.right(),
            KeyAction::WordLeft => self.word_left(),
            KeyAction::WordRight => self.word_right(),
            KeyAction::LineStart => self.line_start(),
            KeyAction::LineEnd => self.line_end(),
            KeyAction::DeleteBackward => self.backspace(),
            KeyAction::DeleteForward => self.delete(),
            KeyAction::DeleteWord => self.delete_word(),
            KeyAction::DeleteToEnd => self.delete_to_end(),
            KeyAction::Undo => self.undo_edit(),
            _ => return false,
        };
        true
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
        self.paste_as(text, None);
    }

    /// [`Input::paste`], where the text gives way to the files it names if `read` says so.
    pub(crate) fn paste_as(&mut self, text: &str, read: Option<ReadId>) {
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
        self.hold(&shown, held, read);
        self.settle();
    }

    /// Add `text` after what is there, a blank line apart, and leave the cursor behind it.
    /// It counts as pasted, since the person did not type it, and shows in full however long
    /// it is, because it is there to be edited.
    pub(crate) fn append_answer(&mut self, text: &str) {
        self.cursor = self.text.len();
        let kept = self.text.trim_end().len();
        if kept > 0 {
            self.splice(kept, self.text.len(), "\n\n");
            self.cursor = self.text.len();
        }
        self.hold(text, None, None);
        self.settle();
    }

    /// Attach `file` at the cursor: its placeholder and a space after it, so that what is
    /// typed next stands apart.
    pub(crate) fn attach(&mut self, file: Attachment) {
        let at = self.cursor;
        let clip = self.placeholders(vec![file]);
        self.put(at..at, &clip);
        self.cursor = at + clip.text.len();
        self.settle();
    }

    /// Hold the place at the cursor for the image that `read` finds on the clipboard.
    pub(crate) fn await_clipboard(&mut self, read: ReadId) {
        self.hold(READING, Some(Behind::Clipboard), Some(read));
        self.settle();
    }

    /// Whether what `read` reads still has its place in the field.
    pub(crate) fn awaits(&self, read: ReadId) -> bool {
        self.pastes.iter().any(|paste| paste.read == Some(read))
    }

    /// Put `files` in the place that was held for `read`. With none the clipboard's place
    /// goes, and a paste is the text it was.
    ///
    /// This is no edit of the person's, so undoing does not go back to before it: the place is
    /// given up in every step of the history as it is in the field.
    pub(crate) fn land(&mut self, read: ReadId, files: Vec<Attachment>) {
        let held = self.pastes.iter().find(|paste| paste.read == Some(read));
        let is_paste = held.is_some_and(|paste| paste.held != Some(Behind::Clipboard));
        if files.is_empty() && is_paste {
            for paste in self.past.iter_mut().flat_map(|was| &mut was.pastes) {
                paste.read = paste.read.filter(|held| *held != read);
            }
            return;
        }
        let new = self.placeholders(files);
        let place = held_place(&self.pastes, read);
        if let Some(Range { start, end }) = place.clone() {
            // Out of the way, so that this is no step of its own.
            let vim = self.vim.take();
            self.put(start..end, &new);
            self.vim = vim;
            if self.cursor >= end {
                self.cursor = self.cursor - end + start + new.text.len();
            } else if self.cursor > start {
                self.cursor = start + new.text.len();
            }
        }
        self.land_in_history(read, &new, place);
        // Nothing would ever land in a place that an older step still holds.
        self.past
            .retain(|was| held_place(&was.pastes, read).is_none());
        self.word_end = None;
    }

    /// The placeholders of `files` and a space after each.
    fn placeholders(&mut self, files: Vec<Attachment>) -> Clip {
        let mut clip = Clip::default();
        for file in files {
            let label = label_of(&file, |label| {
                self.labels.iter().any(|known| known == label)
            });
            let from = clip.text.len();
            clip.text.push_str(&label);
            clip.pastes.push(Paste {
                range: from..clip.text.len(),
                held: Some(Behind::File(Arc::new(file))),
                ..Paste::default()
            });
            clip.text.push(' ');
            self.labels.push(label);
        }
        clip
    }

    /// Put `shown` at the cursor as something that was not typed, with what it stands for and
    /// what is read that may take its place.
    fn hold(&mut self, shown: &str, held: Option<Behind>, read: Option<ReadId>) {
        let at = self.cursor;
        let clip = Clip {
            text: shown.to_owned(),
            pastes: vec![Paste {
                range: 0..shown.len(),
                held,
                read,
                recalled: false,
            }],
        };
        self.put(at..at, &clip);
        self.cursor = at + clip.text.len();
    }

    /// The stretch of the field in `range`, whose ends are inside no placeholder.
    fn clip(&self, range: Range<usize>) -> Clip {
        let pastes = self.pastes.iter().filter_map(|paste| {
            let start = paste.range.start.max(range.start);
            let end = paste.range.end.min(range.end);
            let is_whole = (start, end) == (paste.range.start, paste.range.end);
            (start < end).then(|| Paste {
                range: start - range.start..end - range.start,
                // A part of a path is not what is being read.
                read: paste.read.filter(|_| is_whole),
                ..paste.clone()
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
        let mut pasted = self.pastes.iter().filter(|paste| !paste.recalled);
        !pasted.any(|paste| paste.range.contains(&at))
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
        self.keep_past(start..end, new);
        self.keyed = without(std::mem::take(&mut self.keyed), start..end, new.len());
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
                kept.push(paste.cut(from..start));
                kept.push(paste.cut(start + added..to + added));
            } else {
                // A deletion that reaches into the paste keeps what it did not
                // reach. A placeholder cut in part is no longer the thing it
                // stood for, so what is left of its label is plain text.
                if from < start {
                    kept.push(paste.cut(from..start));
                }
                if to > end {
                    kept.push(paste.cut(start + added..moved(to)));
                }
            }
        }
        self.pastes = kept;
    }

    /// Keep the line as it is before `new` takes the place of `range`, for [`Input::undo_edit`].
    fn keep_past(&mut self, range: Range<usize>, new: &str) {
        if self.vim.is_some() {
            return;
        }
        let types = range.is_empty() && new.chars().count() == 1;
        let goes_on = types && self.word_end == Some(range.start);
        // The space ends the word that it comes behind.
        let ends = new.chars().any(char::is_whitespace);
        self.word_end = (types && !ends).then(|| range.start + new.len());
        if goes_on {
            return;
        }
        if self.past.len() == STEPS_BACK {
            self.past.remove(0);
        }
        self.past.push(Was {
            text: self.text.clone(),
            cursor: self.cursor,
            pastes: self.pastes.clone(),
            keyed: self.keyed.clone(),
        });
    }

    /// Put the line back as it was before the last edit. What is typed in one go is undone a
    /// word at a time.
    pub(crate) fn undo_edit(&mut self) -> bool {
        if self.vim.is_some() {
            return self.undo_step();
        }
        self.word_end = None;
        let Some(was) = self.past.pop() else {
            return false;
        };
        self.text = was.text;
        self.cursor = was.cursor;
        self.pastes = was.pastes;
        self.keyed = was.keyed;
        self.dictated = None;
        self.edits = self.edits.wrapping_add(1);
        true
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
        self.mark_keyed(start..after);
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

    /// Put the cursor at the byte `at`, or beside what cannot be gone into there.
    pub(crate) fn goes_to(&mut self, at: usize) -> bool {
        let moved = self.seek(at);
        self.settle();
        moved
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

    /// Move to the start of the word before the cursor, which is where [`Input::delete_word`]
    /// deletes to.
    pub(crate) fn word_left(&mut self) -> bool {
        let start = self.word_before();
        self.seek(start)
    }

    /// Move to the end of the word after the cursor.
    pub(crate) fn word_right(&mut self) -> bool {
        let rest = &self.text[self.cursor..];
        let word = rest.len() - rest.trim_start().len();
        let end = rest[word..]
            .find(char::is_whitespace)
            .map_or(self.text.len(), |at| self.cursor + word + at);
        let end = self.outside_held(end, true);
        self.seek(end)
    }

    /// Where the word before the cursor starts.
    fn word_before(&self) -> usize {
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
        self.outside_held(start, false)
    }

    /// Delete from the cursor back to the start of the word before it.
    pub(crate) fn delete_word(&mut self) -> bool {
        let start = self.word_before();
        if start == self.cursor {
            return false;
        }
        self.splice(start, self.cursor, "");
        self.cursor = start;
        true
    }

    /// Delete from the cursor to the end of the line, or the line break when it is there.
    pub(crate) fn delete_to_end(&mut self) -> bool {
        let end = match self.end_of_line(self.cursor) {
            end if end == self.cursor => match self.after() {
                Some(next) => next,
                None => return false,
            },
            end => end,
        };
        self.splice(self.cursor, end, "");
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

/// Where the mark of `read` is among `pastes`.
fn held_place(pastes: &[Paste], read: ReadId) -> Option<Range<usize>> {
    let held = pastes.iter().find(|paste| paste.read == Some(read));
    held.map(|paste| paste.range.clone())
}

/// How many display cells `text` takes.
fn columns(text: &str) -> usize {
    cells::width(text)
}

/// The byte offset in `line` nearest display column `column`.
fn at_column(line: &str, column: usize) -> usize {
    let mut used = 0usize;
    let mut at = 0usize;
    for ((index, ch), (_, wide)) in line.char_indices().zip(cells::steps(line)) {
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
