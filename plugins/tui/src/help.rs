//! The `/help` screen: every command by topic, the agents and skills a person set up, and
//! what each of them does.
//!
//! The screen reads and never runs anything. `Enter` on a command writes it in the prompt,
//! where the person finishes it and sends it. From [`BESIDE`] columns a list stands beside
//! what is known of the row the person is on. Below that one of the two has the screen.

mod draw;
mod topics;

use std::cell::{Cell, RefCell};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::text::Line;
use servo_agent_plugin_sdk::CommandDoc;

use crate::clicks::{Clicked, Clicks, Zone};
use crate::keymap::{By, Context, Keymap};

pub(crate) use draw::draw;
use topics::{Item, Place, SIGNS, Topic, below, found, topics};

/// The fewest columns a list and what is behind its row stand beside each other in.
const BESIDE: u16 = 110;

/// What a key came to, for the surface that holds the screen.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Stay,
    Close,
    /// Close, and write this in the prompt.
    Write(String),
}

/// What the status row teaches the keys of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// The topics, and whether `Enter` goes into the one the person is on.
    Topics { opens: bool },
    /// The commands of a topic. `reads` when their help takes the place of the list, and
    /// `any` when there are any.
    Items { reads: bool, any: bool },
    /// What a search found, with the same two.
    Search { reads: bool, any: bool },
    /// The help of one command, in place of the list.
    Reading,
}

/// What the last frame measured, which is what the keys move by.
#[derive(Clone, Copy, Debug, Default)]
struct Shape {
    narrow: bool,
    /// The rows a list or the help of a command has.
    rows: usize,
    /// The furthest the help of a command scrolls.
    furthest: usize,
    /// The first column that is not the list's.
    beside: u16,
}

/// What is behind a row, laid out, and what it was laid out for.
struct Laid {
    place: Place,
    find: String,
    width: usize,
    lines: Vec<Line<'static>>,
}

pub(crate) struct Screen {
    topics: Vec<Topic>,
    /// The topic the person is on, or in.
    topic: usize,
    /// The row they are on, once they are in a topic.
    item: Option<usize>,
    /// What is looked for, from the `/` that starts a search to the `Esc` that ends it.
    find: Option<String>,
    found: Vec<Place>,
    hit: usize,
    /// Whether the help of the row has the place of the list, on a narrow screen.
    reading: Cell<bool>,
    scroll: Cell<usize>,
    /// The first row the list draws.
    first: Cell<usize>,
    shape: Cell<Shape>,
    laid: RefCell<Option<Laid>>,
    clicks: Clicks<Zone>,
}

impl Screen {
    /// The screen over `docs`, whose words are shown as `clean` gives them.
    pub(crate) fn new(docs: Vec<CommandDoc>, clean: &dyn Fn(&str) -> String) -> Self {
        Self {
            topics: topics(docs, clean),
            topic: 0,
            item: None,
            find: None,
            found: Vec::new(),
            hit: 0,
            reading: Cell::new(false),
            scroll: Cell::new(0),
            first: Cell::new(0),
            shape: Cell::default(),
            laid: RefCell::new(None),
            clicks: Clicks::default(),
        }
    }

    pub(crate) fn mode(&self) -> Mode {
        let reads = self.shape.get().narrow;
        if self.reading.get() {
            return Mode::Reading;
        }
        if self.find.is_some() {
            let any = !self.found.is_empty();
            return Mode::Search { reads, any };
        }
        let any = !self.topic().items.is_empty();
        match self.item {
            Some(_) => Mode::Items { reads, any },
            None => Mode::Topics {
                opens: any || reads,
            },
        }
    }

    fn topic(&self) -> &Topic {
        &self.topics[self.topic]
    }

    /// What the person is on, when that is something with help of its own.
    fn place(&self) -> Option<Place> {
        if self.find.is_some() {
            return self.found.get(self.hit).cloned();
        }
        let item = self.item.filter(|item| *item < self.topic().items.len())?;
        Some(Place::Item(self.topic, item, Vec::new()))
    }

    /// How many rows the list has, and the one the person is on.
    fn rows(&self) -> (usize, usize) {
        match (&self.find, self.item) {
            (Some(_), _) => (self.found.len(), self.hit),
            (None, Some(item)) => (self.topic().items.len(), item),
            (None, None) => (self.topics.len(), self.topic),
        }
    }

    pub(crate) fn key(&mut self, keymap: &Keymap, key: &KeyEvent) -> Outcome {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let plain = !ctrl && !key.modifiers.contains(KeyModifiers::ALT);
        if key.code == KeyCode::Char('c') && ctrl {
            return Outcome::Close;
        }
        if plain && !self.reading.get() && self.typed(key.code) {
            return Outcome::Stay;
        }
        if let Some(scroll) = keymap.scroll(key, Context::Transcript) {
            let rows = self.shape.get().rows;
            let far = match scroll.by {
                By::Line => 1,
                By::HalfPage => (rows / 2).max(1),
                By::Page => rows.saturating_sub(1).max(1),
                By::End => usize::MAX,
            };
            self.scroll_by(!scroll.up, far);
            return Outcome::Stay;
        }
        match key.code {
            KeyCode::Esc => return self.back(),
            KeyCode::Up => self.step(false, 1),
            KeyCode::Down => self.step(true, 1),
            KeyCode::Home => self.step(false, usize::MAX),
            KeyCode::End => self.step(true, usize::MAX),
            KeyCode::PageUp => self.scroll_by(false, self.shape.get().rows.max(1)),
            KeyCode::PageDown => self.scroll_by(true, self.shape.get().rows.max(1)),
            KeyCode::Enter if plain => return self.enter(),
            KeyCode::Right if self.find.is_none() && self.item.is_none() => {
                return self.enter();
            }
            KeyCode::Left if self.reading.get() || self.item.is_some() => return self.back(),
            KeyCode::Char('j') if plain => self.step(true, 1),
            KeyCode::Char('k') if plain => self.step(false, 1),
            KeyCode::Char('/') if plain => self.look_for(String::new()),
            _ => {}
        }
        Outcome::Stay
    }

    /// Take a key as part of what is looked for. `false` when it is not one.
    fn typed(&mut self, key: KeyCode) -> bool {
        let Some(find) = &self.find else {
            return false;
        };
        let mut find = find.clone();
        match key {
            KeyCode::Char(ch) => find.push(ch),
            // On an empty line there is nothing left to take back but the search.
            KeyCode::Backspace if find.is_empty() => {
                self.back();
                return true;
            }
            KeyCode::Backspace => {
                find.pop();
            }
            _ => return false,
        }
        self.look_for(find);
        true
    }

    /// Type what was pasted, when something is looked for.
    pub(crate) fn paste(&mut self, text: &str) {
        if let Some(find) = &self.find {
            let text = text.replace(['\n', '\r', '\t'], " ");
            let text: String = text.chars().filter(|ch| !ch.is_control()).collect();
            self.look_for(format!("{find}{text}"));
        }
    }

    fn look_for(&mut self, text: String) {
        self.found = found(&self.topics, &text);
        self.find = Some(text);
        self.hit = 0;
        self.reading.set(false);
        self.first.set(0);
        self.scroll.set(0);
    }

    /// Go `far` rows through the list, or through the help that has its place.
    fn step(&mut self, down: bool, far: usize) {
        if self.reading.get() {
            self.scroll_by(down, far);
            return;
        }
        let (len, at) = self.rows();
        let next = match down {
            true => at.saturating_add(far).min(len.saturating_sub(1)),
            false => at.saturating_sub(far),
        };
        if next == at {
            return;
        }
        match (&self.find, &mut self.item) {
            (Some(_), _) => self.hit = next,
            (None, Some(item)) => *item = next,
            (None, None) => self.topic = next,
        }
        self.scroll.set(0);
    }

    /// Scroll what is behind the row, or go through the rows where that is not shown.
    fn scroll_by(&mut self, down: bool, far: usize) {
        let shape = self.shape.get();
        if shape.narrow && !self.reading.get() {
            self.step(down, far);
            return;
        }
        let now = self.scroll.get().min(shape.furthest);
        self.scroll.set(match down {
            true => now.saturating_add(far).min(shape.furthest),
            false => now.saturating_sub(far),
        });
    }

    /// Move for a notch of the wheel over `column`.
    pub(crate) fn wheel(&mut self, down: bool, rows: usize, column: u16) {
        let shape = self.shape.get();
        match shape.narrow || column >= shape.beside {
            true if self.reading.get() || !shape.narrow => self.scroll_by(down, rows),
            _ => self.step(down, 1),
        }
    }

    /// Take a click at a cell of the screen.
    pub(crate) fn click(&mut self, x: u16, y: u16) -> Clicked {
        let Some((zone, _)) = self.clicks.at(x, y) else {
            return Clicked::Missed;
        };
        match zone {
            Zone::Row(row) if row == self.rows().1 => return Clicked::code(KeyCode::Enter),
            Zone::Row(row) => {
                match (&self.find, &mut self.item) {
                    (Some(_), _) => self.hit = row,
                    (None, Some(item)) => *item = row,
                    (None, None) => self.topic = row,
                }
                self.scroll.set(0);
            }
            // What is in the topic is beside it.
            Zone::Within(item) => {
                self.item = Some(item);
                self.first.set(0);
                self.scroll.set(0);
            }
            Zone::Path(part) => {
                let place = self.place();
                self.reading.set(false);
                self.scroll.set(0);
                self.first.set(0);
                self.find = None;
                // The first is all of the help, and what is under it is in a topic.
                let (topic, item) = match place {
                    Some(Place::Item(topic, item, _)) => (topic, Some(item)),
                    Some(Place::Sign(topic, _)) => (topic, None),
                    None => (self.topic, self.item),
                };
                self.topic = topic;
                self.item = item.filter(|_| part > 0);
            }
            Zone::Inside | Zone::Tab(_) | Zone::Find => return Clicked::Missed,
        }
        Clicked::Moved
    }

    /// Go into the topic, open the help of the row, or write it in the prompt.
    fn enter(&mut self) -> Outcome {
        let narrow = self.shape.get().narrow;
        if self.find.is_none() && self.item.is_none() {
            // Beside the topics a list with nothing in it has said so already.
            if narrow || !self.topic().items.is_empty() {
                self.item = Some(0);
                self.first.set(0);
                self.scroll.set(0);
            }
            return Outcome::Stay;
        }
        let Some(place) = self.place() else {
            return Outcome::Stay;
        };
        if narrow && !self.reading.get() {
            self.reading.set(true);
            self.scroll.set(0);
            return Outcome::Stay;
        }
        Outcome::Write(match place {
            Place::Sign(_, sign) => SIGNS[sign].sign.to_owned(),
            Place::Item(topic, item, path) => self.item(topic, item, &path).insert.clone(),
        })
    }

    fn item(&self, topic: usize, item: usize, path: &[usize]) -> &Item {
        below(&self.topics[topic].items[item], path)
    }

    /// Back to the list, then out of the search or the topic, then away.
    fn back(&mut self) -> Outcome {
        self.scroll.set(0);
        if self.reading.replace(false) {
            return Outcome::Stay;
        }
        self.first.set(0);
        if self.find.take().is_none() && self.item.take().is_none() {
            return Outcome::Close;
        }
        Outcome::Stay
    }
}

#[cfg(test)]
mod tests;
