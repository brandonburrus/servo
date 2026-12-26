//! What is being read for the prompt: the image on the clipboard, or the files that a paste
//! names.
//!
//! Each read holds its place in the field and is known by a [`ReadId`]. The surface around
//! the app does the reading, off the thread that draws ([`App::take_reads`]), and says what it
//! came to ([`App::read_came`]). One whose place is gone, because the line was cleared or the
//! place was deleted, is not read any further.

use servo_agent_sdk::{Attachment, Warning};

use super::modal::Shown;
use super::{Action, App, Front};
use crate::attach::{Paths, Read, over_the_line, without_room};
use crate::input::{Input, ReadId};
use crate::keymap::KeyAction;

/// Something to read for the prompt.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Wanted {
    /// The image on the clipboard.
    Clipboard,
    /// The files that a paste may name.
    Paths(Paths),
}

/// What is being read for the prompt.
#[derive(Default)]
pub(super) struct Reads {
    next: u64,
    /// What nobody has begun to read.
    asked: Vec<(ReadId, Wanted)>,
    /// How many of those were looked at before there was a session.
    probed: usize,
    /// All that has not come yet, and whether it is the clipboard.
    live: Vec<(ReadId, bool)>,
    /// The key that waits for them, and the edit of the line that it was pressed on.
    after: Option<(KeyAction, u64)>,
}

impl Reads {
    fn ask(&mut self, wanted: Wanted) -> ReadId {
        let read = ReadId(self.next);
        self.next += 1;
        self.live.push((read, wanted == Wanted::Clipboard));
        self.asked.push((read, wanted));
        read
    }

    fn is_live(&self, read: ReadId) -> bool {
        self.live.iter().any(|(live, _)| *live == read)
    }

    fn forget(&mut self, read: ReadId) {
        self.live.retain(|(live, _)| *live != read);
        if let Some(at) = self.asked.iter().position(|(asked, _)| *asked == read) {
            self.asked.remove(at);
            self.probed -= usize::from(at < self.probed);
        }
    }
}

impl App {
    /// Paste `text` into the prompt, where it may turn out to be files.
    pub(super) fn paste_into_prompt(&mut self, text: &str) {
        let paths = Paths::of(text, std::env::home_dir().as_deref());
        let read = paths.map(|paths| self.reads.ask(Wanted::Paths(paths)));
        self.input.paste_as(text, read);
    }

    /// Have the clipboard read for the prompt, unless it is being read. The answer to an ask
    /// is written in the same field, and is no message.
    pub(super) fn attach_clipboard(&mut self) {
        let is_reading = self.reads.live.iter().any(|(_, clipboard)| *clipboard);
        if self.modal.is_some() || is_reading {
            return;
        }
        self.stop_dictation();
        let read = self.reads.ask(Wanted::Clipboard);
        self.input.await_clipboard(read);
    }

    /// Have `key` wait for what is still being read for the line, if it sends the line or
    /// hands it off. Says whether it waits.
    pub(super) fn waits_for_a_file(&mut self, key: KeyAction) -> bool {
        let takes_the_line = matches!(
            key,
            KeyAction::Submit | KeyAction::SubmitAlternate | KeyAction::Edit
        );
        let waits = takes_the_line && self.awaits_a_file();
        if waits {
            self.reads.after = Some((key, self.input.edits()));
        }
        waits
    }

    /// Whether a key waits for what is being read.
    pub(crate) fn has_a_key_waiting(&self) -> bool {
        self.reads.after.is_some()
    }

    /// Whether something is still being read for the line in the field.
    fn awaits_a_file(&self) -> bool {
        let mut live = self.reads.live.iter();
        live.any(|(read, _)| self.input.awaits(*read))
    }

    /// Every field that a line of the person's can be in: the one on screen, and those that
    /// an ask or an open message took the place of.
    fn fields(&mut self) -> impl Iterator<Item = &mut Input> {
        let beneath = match self.modal.as_mut().map(|up| &mut up.shown) {
            Some(Shown::Ask { aside, .. }) => Some(aside.field()),
            _ => None,
        };
        let draft = self.editing.as_mut().map(|editing| editing.aside.field());
        std::iter::once(&mut self.input).chain(beneath).chain(draft)
    }

    /// The pastes to be read that nobody has looked at yet, while no session can say where a
    /// file may be read from. They are still to be read when there is one.
    pub(crate) fn take_probes(&mut self) -> Vec<(ReadId, Paths)> {
        self.let_go();
        let new = self.reads.asked.iter().skip(self.reads.probed);
        let paths = new.filter_map(|(read, wanted)| match wanted {
            Wanted::Paths(paths) => Some((*read, paths.clone())),
            Wanted::Clipboard => None,
        });
        let paths = paths.collect();
        self.reads.probed = self.reads.asked.len();
        paths
    }

    /// What is to be read that nobody has begun to.
    pub(crate) fn take_reads(&mut self) -> Vec<(ReadId, Wanted)> {
        self.let_go();
        self.reads.probed = 0;
        std::mem::take(&mut self.reads.asked)
    }

    /// Let go of what has no place in a field any more.
    fn let_go(&mut self) {
        let live = self.reads.live.iter().map(|(read, _)| *read);
        for read in live.collect::<Vec<_>>() {
            if !self.fields().any(|field| field.awaits(read)) {
                self.stops_reading(read);
            }
        }
    }

    /// Whether what `read` reads is still wanted.
    pub(crate) fn wants(&self, read: ReadId) -> bool {
        self.reads.is_live(read)
    }

    /// Give up on the clipboard, as another session takes the place of this one, and on the
    /// key that waited: it was pressed for this session.
    pub(crate) fn stop_reading(&mut self) {
        let clipboard = self.reads.live.iter().filter(|(_, clipboard)| *clipboard);
        for read in clipboard.map(|(read, _)| *read).collect::<Vec<_>>() {
            self.stops_reading(read);
        }
        self.reads.after = None;
    }

    fn stops_reading(&mut self, read: ReadId) {
        self.reads.forget(read);
        // An undo could bring its place back.
        self.fields().for_each(|field| field.land(read, Vec::new()));
    }

    /// Take in what `read` came to, and do what the key asked for that waited for it. A line
    /// that is not what was sent stays in the field: one that changed since, and one that
    /// has less on it than the person meant.
    pub(crate) fn read_came(&mut self, read: ReadId, came: Read) -> Action {
        if !self.reads.is_live(read) {
            return Action::None;
        }
        self.reads.forget(read);
        let edits = self.input.edits();
        let refused = match came {
            Read::Files(files) => self.attaches(read, files),
            Read::Nothing => {
                self.fields().for_each(|field| field.land(read, Vec::new()));
                None
            }
            Read::Refused(why) => {
                self.fields().for_each(|field| field.land(read, Vec::new()));
                Some(why)
            }
        };
        let after = self.reads.after.take();
        if let Some(why) = refused {
            self.warning(why.message, why.hint);
            return Action::None;
        }
        let Some((key, _)) = after.filter(|(_, pressed_on)| *pressed_on == edits) else {
            return Action::None;
        };
        if self.awaits_a_file() {
            self.reads.after = Some((key, self.input.edits()));
            return Action::None;
        }
        match self.front() {
            Front::Prompt => self.press(key),
            _ => Action::None,
        }
    }

    /// Put `files` where `read` holds a place, unless they have no room on that line, and
    /// answer why then.
    fn attaches(&mut self, read: ReadId, files: Vec<Attachment>) -> Option<Warning> {
        let mut refused = None;
        for field in self.fields() {
            let mut files = files.clone();
            if field.awaits(read) {
                let draft = field.draft();
                let held: Vec<&Attachment> =
                    draft.attached().into_iter().chain(&field.files).collect();
                refused = without_room(&held, &files).map(over_the_line);
                if refused.is_some() {
                    files.clear();
                }
            }
            field.land(read, files);
        }
        refused
    }
}

#[cfg(test)]
mod tests;
