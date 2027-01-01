//! The message that is being written, looked at for what may not say what was meant, and the
//! list of what a misspelled word may have been meant to be.

use std::ops::Range;

use servo_agent_plugin_sdk::palette::Role;

use super::App;
use crate::input::Draft;
use crate::menu::{Kind, Menu};
use crate::proof::{Doubts, Page};
use crate::view::prompt_marks;
use crate::written::Looks;

/// The most rows of the list: the words that are offered, and the one to add it.
const ROWS: usize = 6;

/// The file of the words that the person added, in Servo's home.
const ADDED: &str = "words.txt";

type Marks = Vec<(Range<usize>, Role)>;

/// The list, which is for the text and the cursor as they were when it came up.
pub(crate) struct Spelling {
    at: (u64, usize),
    range: Range<usize>,
    word: String,
    offered: Vec<String>,
}

impl App {
    /// What in the field is no plain text, and how its Markdown looks.
    pub(crate) fn marked(&self, draft: &Draft) -> (Marks, Looks) {
        let marks: Marks = (self.input.unsettled())
            .map(|range| (range, Role::Dim))
            .into_iter()
            .chain(self.others.marks(draft))
            .chain(prompt_marks(
                draft,
                &self.candidates,
                self.files.agents(),
                &self.numbers,
            ))
            .collect();
        let written = match draft.text.starts_with(['/', '!']) {
            true => Looks::default(),
            false => {
                let own = marks.iter().map(|(range, _)| range.clone()).collect();
                self.written.borrow_mut().of(&draft.text, own)
            }
        };
        (marks, written)
    }

    pub(crate) fn doubts(&self, draft: &Draft, marks: &Marks, looks: &Looks) -> Doubts {
        self.proofread(draft, marks, looks, |page| self.proof.read(page))
    }

    fn proofread<T>(
        &self,
        draft: &Draft,
        marks: &Marks,
        looks: &Looks,
        look: impl FnOnce(Page<'_>) -> T,
    ) -> T {
        let own: Vec<_> = marks.iter().map(|(range, _)| range.clone()).collect();
        let added = self.history.beside(ADDED);
        look(Page {
            draft,
            cursor: self.input.cursor(),
            commands: &self.candidates,
            agents: self.files.agents(),
            folder: self.checkout.as_deref(),
            added: added.as_deref(),
            own: &own,
            looks,
            spelling: self.look.spelling,
        })
    }

    fn misspelled(&self) -> Vec<Range<usize>> {
        let draft = self.input.as_draft();
        let (marks, looks) = self.marked(&draft);
        self.proofread(&draft, &marks, &looks, |page| self.proof.misspelled(page))
    }

    /// Show the list for the misspelled word at the cursor, or the last one before it, or the
    /// first there is. While the list is up, for the one before that.
    pub(super) fn show_spelling(&mut self) {
        if !self.look.spelling {
            return self.say("Spelling is turned off".to_owned());
        }
        let words = self.misspelled();
        let up = self.spells().map(|menu| menu.range.start);
        let before = |word: &&Range<usize>| match up {
            Some(up) => word.start < up,
            None => word.start <= self.input.cursor(),
        };
        let word = words.iter().rfind(before);
        let word = word.or(if up.is_some() {
            words.last()
        } else {
            words.first()
        });
        match word {
            Some(word) => self.spells_word(word.clone()),
            None => self.say("No misspelled words".to_owned()),
        }
    }

    /// Show it for the word at `at`, if that is misspelled.
    pub(super) fn spells_at(&mut self, at: usize) {
        if !self.look.spelling {
            return;
        }
        let mut words = self.misspelled().into_iter();
        if let Some(word) = words.find(|word| word.contains(&at)) {
            self.spells_word(word);
        }
    }

    fn spells_word(&mut self, range: Range<usize>) {
        let word = self.input.text()[range.clone()].to_owned();
        self.closed = None;
        self.walk = None;
        self.spelling = Some(Spelling {
            at: (self.input.edits(), self.input.cursor()),
            offered: self.proof.suggest(&word),
            range,
            word,
        });
    }

    /// The list, while the text and the cursor are where they were.
    pub(super) fn spells(&self) -> Option<Menu> {
        let open = self.spelling.as_ref()?;
        let edits = self.input.edits();
        let anchor = open.range.start;
        if open.at != (edits, self.input.cursor()) || self.closed == Some((edits, anchor)) {
            return None;
        }
        let menu = Menu::spelling(&open.word, open.range.clone(), &open.offered).of_at_most(ROWS);
        Some(match self.walk {
            Some((at, from, picked, first)) if (at, from) == (edits, anchor) => {
                menu.at(picked, first)
            }
            _ => menu,
        })
    }

    /// Take the row that `menu` has picked, and leave the cursor where it was in the text.
    pub(super) fn spell(&mut self, menu: &Menu) {
        self.spelling = None;
        let Some(word) = menu.word() else {
            return;
        };
        if menu.picked().is_some_and(|row| row.kind == Kind::Learn) {
            let added = self.history.beside(ADDED);
            match self.proof.learn(word, added.as_deref()) {
                Ok(()) => self.say(format!("Added {word} to your words")),
                Err(why) => self.warning(
                    format!("{word} was not saved to your words: {why}"),
                    "It is not marked again in this session.",
                ),
            }
            return;
        }
        let Some(done) = menu.completed(self.input.text()) else {
            return;
        };
        let cursor = self.input.cursor();
        let after = cursor.checked_sub(done.range.end);
        self.input.replace_range(done.range.clone(), &done.text);
        let cursor = match after {
            Some(after) => self.input.cursor() + after,
            None if cursor > done.range.start => self.input.cursor(),
            None => cursor,
        };
        self.input.goes_to(cursor);
    }
}

#[cfg(test)]
mod tests;
