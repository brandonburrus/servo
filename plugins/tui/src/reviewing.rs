//! Something long on the whole screen, in tabs, with a box under it that takes the person's
//! notes while they read, and then their answer.
//!
//! A question and a page of a command both have one. The box is always there: what is typed
//! goes into it, whatever part is shown, and `Enter` turns it into the answers.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use servo_agent_plugin_sdk::protocol::{
    QuestionReview, ReviewChoice, ReviewField, ReviewMore, ReviewPart, ReviewReply,
};

use crate::app::permission::spell::spell_lines;
use crate::clicks::Clicks;
use crate::input::Input;
use crate::keymap::{By, Context, KeyAction, Keymap, Scroll};
use crate::pager::one_line;

mod draw;
mod tasks;

pub(crate) use draw::draw;

/// What a key or a click came to.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Came {
    Stay,
    /// It is closed without an answer.
    Later(ReviewReply),
    Answered(ReviewReply),
    /// The notes are to be sent, where there is nothing to answer.
    Sent(String),
    /// Open the picture in this file in another program.
    Open(PathBuf),
}

/// What the box is for now.
enum Stage {
    /// What is typed goes into the notes.
    Notes,
    Answers {
        /// The answer that is selected. None is once there are notes, so that nobody approves
        /// what they wrote against.
        pick: Option<usize>,
        /// Whether the notes have the keyboard.
        edits: bool,
        /// Whether they chose an answer that needs notes and wrote none.
        wants: bool,
    },
    /// What can be said about an answer first.
    More {
        pick: usize,
        /// The field that has the keyboard.
        at: usize,
        fields: Vec<Filled>,
    },
}

/// A field, and what it has by now.
struct Filled {
    line: Input,
    /// The choice that is selected, where it has some.
    pick: usize,
}

impl Filled {
    fn of(field: &ReviewField, given: Option<&str>) -> Self {
        let value = given.unwrap_or(&field.value);
        let mut line = Input::default();
        line.insert(value);
        let pick = field.choices.iter().position(|choice| choice == value);
        Self {
            line,
            pick: pick.unwrap_or(0),
        }
    }

    fn value(&self, field: &ReviewField) -> String {
        match field.choices.get(self.pick) {
            Some(choice) => choice.clone(),
            None => self.line.text().trim().to_owned(),
        }
    }
}

/// What a click finds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Spot {
    Tab(usize),
    Answer(usize),
    Choice(usize),
    Notes,
}

/// How the keys of a hint are found: ones that are fixed, or those of an action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Keys {
    Fixed(&'static str),
    Of(KeyAction, &'static str),
}

pub(crate) struct Review {
    path: Vec<String>,
    review: QuestionReview,
    notes: Input,
    /// What was sent last, for when it did not arrive.
    sent: String,
    /// What just happened, in place of the hint.
    told: Option<String>,
    stage: Stage,
    /// What was given for the fields of each answer.
    given: HashMap<usize, Vec<(String, String)>>,
    tab: usize,
    /// The first line of each tab on screen.
    scrolls: Vec<Cell<usize>>,
    furthest: Cell<usize>,
    room: Cell<usize>,
    laid: RefCell<Option<draw::Laid>>,
    clicks: Clicks<Spot>,
}

/// `review` with every hidden character written out, but for its notes, which are the person's.
fn spelled(mut review: QuestionReview) -> QuestionReview {
    let notes = std::mem::take(&mut review.notes);
    review.texts_mut().for_each(spell_lines);
    review.notes = notes;
    for tab in &mut review.tabs {
        tab.name = one_line(&tab.name);
        tab.note = one_line(&tab.note);
        tab.warns = one_line(&tab.warns);
    }
    review
}

impl Review {
    pub(crate) fn new(path: Vec<String>, review: QuestionReview) -> Self {
        let review = spelled(review);
        let mut notes = Input::default();
        notes.insert(&review.notes);
        Self {
            path: path.iter().map(|step| one_line(step)).collect(),
            tab: review.start.min(review.tabs.len().saturating_sub(1)),
            scrolls: review.tabs.iter().map(|_| Cell::new(0)).collect(),
            review,
            notes,
            sent: String::new(),
            told: None,
            stage: Stage::Notes,
            given: HashMap::new(),
            furthest: Cell::new(0),
            room: Cell::new(1),
            laid: RefCell::new(None),
            clicks: Clicks::default(),
        }
    }

    /// Show `review` instead, and leave the person where they are, with what they wrote.
    pub(crate) fn show(&mut self, path: Vec<String>, review: QuestionReview) {
        let mut next = Self::new(path, review);
        next.notes = std::mem::take(&mut self.notes);
        next.sent = std::mem::take(&mut self.sent);
        for (at, old) in self.review.tabs.iter().enumerate() {
            let name = &old.name;
            let Some(now) = next.review.tabs.iter().position(|tab| tab.name == *name) else {
                continue;
            };
            next.scrolls[now].set(self.scrolls[at].get());
            if at == self.tab {
                next.tab = now;
            }
        }
        *self = next;
    }

    /// Say `text` once. What was sent last did not arrive, so it is back in the box.
    pub(crate) fn tell(&mut self, text: &str) {
        self.told = Some(one_line(text));
        if self.notes.is_empty() {
            self.notes.insert(&self.sent);
        }
    }

    /// What the notes come to, pasted text and all.
    pub(crate) fn notes(&self) -> String {
        self.notes.draft().text
    }

    fn is_noted(&self) -> bool {
        !self.notes().trim().is_empty()
    }

    fn answer(&self, at: usize) -> Option<&ReviewChoice> {
        self.review.answers.get(at)
    }

    fn given(&self, at: usize) -> &[(String, String)] {
        self.given.get(&at).map_or(&[], Vec::as_slice)
    }

    /// What there is to say about the answer that is selected.
    fn more(&self) -> Option<(usize, &ReviewMore)> {
        let Stage::Answers {
            pick: Some(pick),
            edits: false,
            ..
        } = self.stage
        else {
            return None;
        };
        Some((pick, self.answer(pick)?.more.as_ref()?))
    }

    /// The picture that the tab on screen is for.
    fn picture(&self) -> Option<&Path> {
        let tab = self.review.tabs.get(self.tab)?;
        tab.parts.iter().find_map(|part| match part {
            ReviewPart::Picture { path, .. } => Some(path.as_path()),
            _ => None,
        })
    }

    /// The input that is typed into, or none where keys choose.
    fn typed(&mut self) -> Option<&mut Input> {
        match &mut self.stage {
            Stage::Notes | Stage::Answers { edits: true, .. } => Some(&mut self.notes),
            Stage::Answers { .. } => None,
            Stage::More { pick, at, fields } => {
                let more = self.review.answers.get(*pick)?.more.as_ref()?;
                let is_typed = more.fields.get(*at)?.choices.is_empty();
                is_typed.then(|| &mut fields[*at].line)
            }
        }
    }

    pub(crate) fn paste(&mut self, text: &str) {
        self.told = None;
        let is_field = matches!(self.stage, Stage::More { .. });
        if let Some(input) = self.typed() {
            match is_field {
                true => input.insert(&text.replace(['\n', '\r'], " ")),
                false => input.paste(text),
            }
        }
    }

    /// What the surface runs once `answer` was given.
    pub(crate) fn then(&self, answer: &str) -> Option<String> {
        let mut answers = self.review.answers.iter();
        answers.find(|it| it.id == answer)?.then.clone()
    }

    /// Take a key. One that ends the review does nothing until it is `settled`.
    pub(crate) fn key(&mut self, keymap: &Keymap, key: &KeyEvent, settled: bool) -> Came {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let plain = !ctrl && !key.modifiers.contains(KeyModifiers::ALT);
        if ctrl && key.code == KeyCode::Char('o') {
            return self
                .picture()
                .map_or(Came::Stay, |path| Came::Open(path.to_owned()));
        }
        let action = keymap.question(key);
        let submits = matches!(
            action,
            Some(KeyAction::QuestionSubmit | KeyAction::SubmitAlternate)
        );
        let leaves = matches!(action, Some(KeyAction::QuestionDecline | KeyAction::Cancel));
        if let Stage::More { .. } = self.stage {
            return self.more_key(keymap, key, submits, leaves);
        }
        if let Some(scroll) = keymap.scroll(key, Context::Question) {
            self.scroll(scroll);
            return Came::Stay;
        }
        if plain && matches!(key.code, KeyCode::PageUp | KeyCode::PageDown) {
            let up = key.code == KeyCode::PageUp;
            self.scroll(Scroll { up, by: By::Page });
            return Came::Stay;
        }
        let tab = plain && matches!(key.code, KeyCode::Tab | KeyCode::BackTab);
        let Stage::Answers { pick, edits, .. } = &mut self.stage else {
            return match action {
                _ if tab => {
                    self.turn(key.code == KeyCode::Tab);
                    Came::Stay
                }
                Some(KeyAction::QuestionSubmit) if self.notes.continues() => Came::Stay,
                _ if submits => self.done_reading(settled),
                _ if leaves => Came::Later(ReviewReply::later(self.notes())),
                Some(KeyAction::CursorUp | KeyAction::CursorDown) => {
                    let up = action == Some(KeyAction::CursorUp);
                    self.scroll(Scroll { up, by: By::Line });
                    Came::Stay
                }
                _ => self.write(keymap, key),
            };
        };
        if *edits {
            if action == Some(KeyAction::QuestionSubmit) && self.notes.continues() {
                return Came::Stay;
            }
            if submits || leaves {
                self.done_writing();
                return Came::Stay;
            }
            return self.write(keymap, key);
        }
        let last = self.review.answers.len().saturating_sub(1);
        let step = |down: bool| match (*pick, down) {
            (None, true) => 0,
            (None, false) => last,
            (Some(at), true) => (at + 1).min(last),
            (Some(at), false) => at.saturating_sub(1),
        };
        match (action, key.code) {
            _ if tab => self.open_more(),
            _ if submits => return self.choose(settled),
            _ if leaves => self.stage = Stage::Notes,
            (Some(KeyAction::CursorUp), _) => *pick = Some(step(false)),
            (Some(KeyAction::CursorDown), _) => *pick = Some(step(true)),
            (_, KeyCode::Char('k')) if plain => *pick = Some(step(false)),
            (_, KeyCode::Char('j')) if plain => *pick = Some(step(true)),
            (_, KeyCode::Char('n')) if plain => *edits = true,
            _ => {}
        }
        Came::Stay
    }

    /// Edit the notes with a key.
    fn write(&mut self, keymap: &Keymap, key: &KeyEvent) -> Came {
        self.told = None;
        let action = keymap.question(key);
        match action {
            Some(KeyAction::QuestionNewline | KeyAction::Newline) => self.notes.break_line(),
            Some(KeyAction::CursorUp) => drop(self.notes.up_line()),
            Some(KeyAction::CursorDown) => drop(self.notes.down_line()),
            Some(action) => drop(self.notes.edit_by(action)),
            None => self.notes.type_key(key),
        }
        Came::Stay
    }

    /// Go from the notes to the answers, or send the notes where there are none.
    fn done_reading(&mut self, settled: bool) -> Came {
        if !settled {
            return Came::Stay;
        }
        let noted = self.is_noted();
        if !self.review.answers.is_empty() {
            self.stage = Stage::Answers {
                pick: (!noted).then_some(0),
                edits: false,
                wants: false,
            };
            return Came::Stay;
        }
        if !noted {
            return Came::Stay;
        }
        self.sent = self.notes();
        self.notes.clear();
        self.told = None;
        Came::Sent(self.sent.clone())
    }

    /// The notes are written, and the answers have the keyboard again.
    fn done_writing(&mut self) {
        let noted = self.is_noted();
        let needs = |at: usize| self.review.answers.get(at).is_some_and(|it| it.needs_notes);
        if let Stage::Answers { pick, edits, wants } = &mut self.stage {
            *edits = false;
            *wants = false;
            // An answer that says something else with notes is to be chosen again.
            if noted && pick.is_some_and(|at| !needs(at)) {
                *pick = None;
            }
        }
    }

    fn choose(&mut self, settled: bool) -> Came {
        let noted = self.is_noted();
        let Stage::Answers {
            pick: Some(at),
            edits,
            wants,
        } = &mut self.stage
        else {
            return Came::Stay;
        };
        let Some(answer) = self.review.answers.get(*at).filter(|_| settled) else {
            return Came::Stay;
        };
        if answer.needs_notes && !noted {
            (*edits, *wants) = (true, true);
            return Came::Stay;
        }
        let at = *at;
        let reply = ReviewReply::new(answer.id.clone(), self.notes());
        Came::Answered(reply.with_given(self.given(at).to_vec()))
    }

    fn open_more(&mut self) {
        let Some((pick, more)) = self.more() else {
            return;
        };
        let given = self.given(pick);
        let value = |field: &ReviewField| {
            let given = given.iter().find(|(id, _)| *id == field.id);
            given.map(|(_, value)| value.as_str())
        };
        let fields = more.fields.iter();
        let fields = fields.map(|field| Filled::of(field, value(field)));
        let fields = fields.collect();
        self.stage = Stage::More {
            pick,
            at: 0,
            fields,
        };
    }

    fn more_key(&mut self, keymap: &Keymap, key: &KeyEvent, submits: bool, leaves: bool) -> Came {
        let Stage::More { pick, at, fields } = &mut self.stage else {
            return Came::Stay;
        };
        let answers = &self.review.answers;
        let more = answers.get(*pick).and_then(|answer| answer.more.as_ref());
        let known = more.map_or(&[][..], |more| &more.fields);
        if submits {
            let changed = known.iter().zip(&*fields);
            let changed = changed.map(|(field, filled)| (field, filled.value(field)));
            let changed = changed.filter(|(field, value)| *value != field.value);
            let changed = changed.map(|(field, value)| (field.id.clone(), value));
            self.given.insert(*pick, changed.collect());
        }
        if submits || leaves {
            self.stage = Stage::Answers {
                pick: Some(*pick),
                edits: false,
                wants: false,
            };
            return Came::Stay;
        }
        let action = keymap.question(key);
        let last = known.len().saturating_sub(1);
        let choices = known.get(*at).map_or(0, |field| field.choices.len());
        let to = match (key.code, action) {
            (KeyCode::Tab, _) => Some((*at + 1) % (last + 1)),
            (KeyCode::BackTab, _) => Some(at.checked_sub(1).unwrap_or(last)),
            (_, Some(KeyAction::CursorDown)) if choices == 0 => Some((*at + 1).min(last)),
            (_, Some(KeyAction::CursorUp)) if choices == 0 => Some(at.saturating_sub(1)),
            _ => None,
        };
        if let Some(to) = to {
            *at = to;
            return Came::Stay;
        }
        let Some(filled) = fields.get_mut(*at) else {
            return Came::Stay;
        };
        if choices == 0 {
            match action {
                Some(action) => drop(filled.line.edit_by(action)),
                None => filled.line.type_key(key),
            }
            return Came::Stay;
        }
        match (key.code, action) {
            (_, Some(KeyAction::CursorDown)) | (KeyCode::Char('j'), _) => {
                filled.pick = (filled.pick + 1).min(choices - 1);
            }
            (_, Some(KeyAction::CursorUp)) | (KeyCode::Char('k'), _) => {
                filled.pick = filled.pick.saturating_sub(1);
            }
            _ => {}
        }
        Came::Stay
    }

    /// Go to the next tab, or the one before it, around the ends.
    fn turn(&mut self, on: bool) {
        let tabs = self.review.tabs.len().max(1);
        self.tab = match on {
            true => (self.tab + 1) % tabs,
            false => (self.tab + tabs - 1) % tabs,
        };
    }

    fn scroll(&self, scroll: Scroll) {
        let lines = match scroll.by {
            By::Line => 1,
            By::HalfPage => (self.room.get() / 2).max(1),
            By::Page => self.room.get().saturating_sub(1).max(1),
            By::End => usize::MAX,
        };
        self.scroll_by(!scroll.up, lines);
    }

    /// Whether there was somewhere to go.
    pub(crate) fn scroll_by(&self, down: bool, lines: usize) -> bool {
        let Some(scroll) = self.scrolls.get(self.tab) else {
            return false;
        };
        let at = scroll.get().min(self.furthest.get());
        let to = match down {
            true => at.saturating_add(lines).min(self.furthest.get()),
            false => at.saturating_sub(lines),
        };
        scroll.set(to);
        to != at
    }

    /// Take a click. It selects an answer, and `Enter` gives it.
    pub(crate) fn click(&mut self, x: u16, y: u16) {
        match (self.clicks.at(x, y).map(|(spot, _)| spot), &mut self.stage) {
            (Some(Spot::Tab(tab)), _) => self.tab = tab,
            (Some(Spot::Answer(at)), Stage::Answers { pick, edits, .. }) => {
                (*pick, *edits) = (Some(at), false);
            }
            (Some(Spot::Notes), Stage::Answers { edits, .. }) => *edits = true,
            (Some(Spot::Choice(to)), Stage::More { at, fields, .. }) => {
                if let Some(field) = fields.get_mut(*at) {
                    field.pick = to;
                }
            }
            _ => {}
        }
    }

    /// The keys worth teaching now, with what each does.
    pub(crate) fn hints(&self) -> Vec<(Keys, String)> {
        use Keys::{Fixed, Of};
        let submit = Of(KeyAction::QuestionSubmit, "Enter");
        let leave = Of(KeyAction::QuestionDecline, "Esc");
        let newline = Of(KeyAction::QuestionNewline, "Shift+Enter");
        let mut hints: Vec<(Keys, &str)> = Vec::new();
        let answers = !self.review.answers.is_empty();
        match &self.stage {
            Stage::Notes => {
                hints.push((Fixed("↑↓"), "Scroll"));
                if self.review.tabs.len() > 1 {
                    hints.push((Fixed("Tab"), "Next part"));
                }
                hints.push((submit, if answers { "Answer" } else { "Send" }));
                hints.push((leave, if answers { "Later" } else { "Close" }));
                hints.push((newline, "Newline"));
                if self.picture().is_some() {
                    hints.push((Fixed("Ctrl+O"), "Open"));
                }
            }
            Stage::Answers { edits: true, .. } => {
                hints.extend([(submit, "Done"), (newline, "Newline")]);
            }
            Stage::Answers { pick, .. } => {
                let noted = self.is_noted();
                hints.push((Fixed("↑↓"), "Move"));
                let label = pick.and_then(|at| self.answer(at));
                hints.extend(label.map(|answer| (submit, answer.words(noted, &[]).0)));
                hints.push((Fixed("n"), if noted { "Edit notes" } else { "Add notes" }));
                hints.extend(self.more().map(|(_, more)| (Fixed("Tab"), &*more.label)));
                hints.push((leave, "Back to the plan"));
            }
            Stage::More { pick, at, .. } => {
                let more = self.answer(*pick).and_then(|answer| answer.more.as_ref());
                let fields = more.map_or(&[][..], |more| &more.fields);
                let chooses = fields.get(*at).is_some_and(|it| !it.choices.is_empty());
                if chooses {
                    hints.push((Fixed("↑↓"), "Move"));
                }
                if fields.len() > 1 {
                    hints.push((Fixed("Tab"), "Next"));
                }
                hints.push((submit, if chooses { "Choose" } else { "Keep" }));
                hints.push((leave, "Back"));
            }
        }
        let owned = hints.into_iter();
        owned.map(|(keys, verb)| (keys, verb.to_owned())).collect()
    }

    /// The tabs that are files, whose names in other tabs lead to them.
    fn files(&self) -> impl Iterator<Item = (usize, &str)> {
        let tabs = self.review.tabs.iter().enumerate();
        tabs.filter(|(_, tab)| tab.name.contains('.'))
            .map(|(at, tab)| (at, tab.name.as_str()))
    }

    /// The part of the picture that a link to `target` names.
    fn embedded(&self, target: &str) -> Option<&ReviewPart> {
        let name = target.strip_prefix("./").unwrap_or(target);
        let (at, _) = self.files().find(|(_, tab)| *tab == name)?;
        let parts = &self.review.tabs[at].parts;
        parts
            .iter()
            .find(|part| matches!(part, ReviewPart::Picture { .. }))
    }
}

/// The lines of `count` that are on screen when `room` fit and `at` is to be among them.
fn window(at: usize, count: usize, room: usize) -> Range<usize> {
    let first = (at + 1)
        .saturating_sub(room)
        .min(count.saturating_sub(room));
    first..(first + room).min(count)
}

#[cfg(test)]
mod tests;
