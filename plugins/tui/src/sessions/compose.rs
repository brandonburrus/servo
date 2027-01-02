//! A new session, before there is one: what it should do, and the folder it should do that in.
//!
//! The task is written as a prompt is, in the field of an [`App`] of its own. The folder is
//! chosen from a list that takes the place of the task meanwhile.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crossterm::event::{KeyEvent, KeyEventKind, MouseEvent};
use servo_agent_plugin_sdk::{Machine, resume};

use super::drafts::Drafts;
use super::preview::{Look, goes_back};
use crate::app::vim::Field;
use crate::app::{App, notch, plain, shorten_on};
use crate::history::History;
use crate::input::{Draft, Input};
use crate::keymap::{Context, Key, KeyAction, Keymap};
use crate::list::Window;

/// A session that is to be started.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Starting {
    pub(crate) dir: PathBuf,
    pub(crate) task: String,
    /// Whether the person goes to it once it has begun.
    pub(crate) open: bool,
    /// What was written, for when it does not start.
    pub(crate) draft: Draft,
    /// Which of the starts that are out this is.
    pub(super) serial: u64,
}

impl Starting {
    /// What it is called until it has a title.
    pub(super) fn title(&self) -> String {
        // It has a word on its first line, or it was not taken.
        let first = self.task.lines().next().unwrap_or_default();
        crate::list::fit(&plain(first), 60)
    }
}

/// The words for an image, which only a session attaches.
const ATTACH: &str = "Start the session first, and open it to attach an image";

/// What a keypress did here.
pub(super) enum Did {
    Stay,
    Back,
    Refuse(String),
    Start(Starting),
}

/// The task that is written for a new session.
pub(crate) struct Compose {
    app: Box<App>,
    pub(super) dir: PathBuf,
    /// The folders to choose from, while the person does.
    pub(super) folders: Option<Folders>,
    /// Whether it is being started, and nothing more can be written.
    pub(super) waits: Option<u64>,
    /// Where what is written goes when this does.
    drafts: Drafts,
}

impl Compose {
    pub(super) fn new(dir: PathBuf, look: &Look, drafts: Drafts) -> Self {
        let mut app = App::new(String::new(), History::at(None));
        look.dress(&mut app);
        // What a list would offer is known only in a session.
        app.unlisted = true;
        app.input = drafts.take_new();
        let hands = app.hands.clone();
        app.edit_with(hands);
        Self {
            app: Box::new(app),
            dir,
            folders: None,
            waits: None,
            drafts,
        }
    }

    pub(super) fn app(&self) -> &App {
        &self.app
    }

    pub(super) fn input(&self) -> &Input {
        &self.app.input
    }

    /// A key. `known` are the folders of the projects that were worked in before.
    pub(super) fn key(&mut self, keymap: &Arc<Keymap>, key: &KeyEvent, known: &[PathBuf]) -> Did {
        if key.kind == KeyEventKind::Release {
            return Did::Stay;
        }
        if self.waits.is_some() {
            // It goes on starting, and is in the list once it has.
            return match keymap.sessions(key) {
                Some(KeyAction::SessionsClose) => Did::Back,
                _ => Did::Stay,
            };
        }
        if let Some(folders) = &mut self.folders {
            return match folders.key(keymap, key) {
                Went::Stay => Did::Stay,
                Went::Back => {
                    self.folders = None;
                    Did::Stay
                }
                Went::Refuse(why) => Did::Refuse(why),
                Went::To(dir) => {
                    self.dir = dir;
                    self.folders = None;
                    Did::Stay
                }
            };
        }
        let Some(key) = &self.app.vim_key(keymap, key, Field::Prompt) else {
            return Did::Stay;
        };
        match keymap.focus(key) {
            Some(KeyAction::Submit) if self.app.input.continues() => Did::Stay,
            Some(KeyAction::Submit) => self.submit(key, false),
            Some(KeyAction::SubmitAlternate) => self.submit(key, true),
            Some(KeyAction::Cancel | KeyAction::Interrupt) => Did::Back,
            _ if goes_back(keymap, key) => Did::Back,
            Some(KeyAction::AttachClipboard) => Did::Refuse(ATTACH.to_owned()),
            // What else a key of the prompt does is about a session.
            Some(
                KeyAction::Newline
                | KeyAction::CursorUp
                | KeyAction::CursorDown
                | KeyAction::CursorLeft
                | KeyAction::CursorRight
                | KeyAction::WordLeft
                | KeyAction::WordRight
                | KeyAction::LineStart
                | KeyAction::LineEnd
                | KeyAction::DeleteBackward
                | KeyAction::DeleteForward
                | KeyAction::DeleteWord
                | KeyAction::DeleteToEnd
                | KeyAction::Undo,
            ) => {
                self.app.route(keymap, key);
                Did::Stay
            }
            Some(_) => Did::Stay,
            None if !Key::of(key).is_typing()
                && keymap.sessions(key) == Some(KeyAction::SessionsScope) =>
            {
                self.folders = Some(Folders::new(&self.dir, known, self.app.machine.clone()));
                Did::Stay
            }
            None => {
                self.app.route(keymap, key);
                Did::Stay
            }
        }
    }

    fn submit(&mut self, key: &KeyEvent, open: bool) -> Did {
        // A held key repeats, and what it was pressed for is done.
        if key.kind != KeyEventKind::Press {
            return Did::Stay;
        }
        let draft = self.app.input.draft();
        if draft.text.trim().is_empty() {
            return Did::Refuse("Write what the session should do first".to_owned());
        }
        if draft.typed_at(0) && draft.text.starts_with(['/', '!']) {
            return Did::Refuse("A new session starts with a task, not with a command".to_owned());
        }
        static STARTS: AtomicU64 = AtomicU64::new(0);
        let serial = STARTS.fetch_add(1, Ordering::Relaxed);
        self.waits = Some(serial);
        Did::Start(Starting {
            serial,
            dir: self.dir.clone(),
            task: draft.text.trim().to_owned(),
            open,
            draft,
        })
    }

    /// Give back the task of another one that did not start, ahead of this one.
    pub(super) fn give_back(&mut self, draft: Draft) {
        self.app.input.restore_ahead(draft);
    }

    pub(super) fn paste(&mut self, text: &str) {
        match &mut self.folders {
            _ if self.waits.is_some() => {}
            Some(folders) => folders.paste(text),
            None => self.app.input.paste(text),
        }
    }

    /// Mark a folder of the list that is up. Says whether it was marked already.
    pub(super) fn marks(&mut self, row: usize) -> bool {
        self.folders
            .as_mut()
            .is_some_and(|folders| std::mem::replace(&mut folders.picked, row) == row)
    }

    pub(super) fn wheel(&mut self, event: &MouseEvent) -> bool {
        match (&mut self.folders, notch(event)) {
            (Some(folders), Some(down)) => folders.wheel(down),
            _ => false,
        }
    }
}

impl Drop for Compose {
    /// What is written is there again when the person comes back. A task that was handed over
    /// comes back only when it did not start.
    fn drop(&mut self) {
        if self.waits.is_none() {
            let written = std::mem::take(&mut self.app.input);
            self.drafts.keep_new(written);
        }
    }
}

/// What a keypress did in the list of folders.
enum Went {
    Stay,
    Back,
    Refuse(String),
    To(PathBuf),
}

/// The folders a new session can work in.
pub(super) struct Folders {
    /// The machine that they are on, when it is not this one.
    machine: Option<Arc<Machine>>,
    all: Vec<PathBuf>,
    /// What is looked for, or the path that is typed.
    pub(super) search: Input,
    pub(super) searching: bool,
    pub(super) picked: usize,
    /// The first row that the last draw showed, and how many it had room for.
    pub(super) first: Cell<usize>,
    pub(super) room: Cell<usize>,
}

impl Folders {
    /// The folders `known`, with the cursor on `dir`, which is among them either way.
    fn new(dir: &Path, known: &[PathBuf], machine: Option<Arc<Machine>>) -> Self {
        let others = known.iter().filter(|known| *known != dir);
        Self {
            machine,
            all: std::iter::once(dir.to_path_buf())
                .chain(others.cloned())
                .collect(),
            search: Input::default(),
            searching: false,
            picked: 0,
            first: Cell::default(),
            room: Cell::new(1),
        }
    }

    /// What the list shows: the path that is typed, and the folders with every word in them.
    pub(super) fn shown(&self) -> Vec<PathBuf> {
        let typed = path_of(self.search.text(), self.machine.as_deref());
        let words = self.search.text().to_lowercase();
        let has = |dir: &&PathBuf| {
            let name = shorten_on(dir, self.machine.as_deref()).to_lowercase();
            words.split_whitespace().all(|word| name.contains(word))
        };
        let found = self.all.iter().filter(has);
        let found = found.filter(|dir| typed.as_ref() != Some(*dir)).cloned();
        typed.clone().into_iter().chain(found).collect()
    }

    fn key(&mut self, keymap: &Keymap, key: &KeyEvent) -> Went {
        // A letter moves in the list, and is text in the search.
        let typed = self.searching && Key::of(key).is_typing();
        match keymap.sessions(key).filter(|_| !typed) {
            Some(KeyAction::SessionsClose) if self.searching => {
                self.searching = false;
                self.search.clear();
                self.picked = 0;
            }
            Some(KeyAction::SessionsClose) => return Went::Back,
            Some(KeyAction::SessionsSearch) => self.searching = true,
            Some(KeyAction::SessionsPrevious) => self.step(false),
            Some(KeyAction::SessionsNext) => self.step(true),
            Some(KeyAction::SessionsOpen) if key.kind == KeyEventKind::Press => {
                return self.choose();
            }
            _ => {
                let len = self.shown().len();
                if let Some(scroll) = keymap.scroll(key, Context::Sessions) {
                    let mut window = Window {
                        picked: self.picked,
                        first: 0,
                    };
                    window.scroll(len, self.room.get(), scroll);
                    self.picked = window.picked;
                } else if self.searching {
                    let before = self.search.edits();
                    self.search.edit_line(keymap, key);
                    if self.search.edits() != before {
                        self.picked = 0;
                    }
                }
            }
        }
        Went::Stay
    }

    fn step(&mut self, down: bool) {
        let len = self.shown().len();
        if len > 0 {
            self.picked = match down {
                true => (self.picked + 1) % len,
                false => (self.picked + len - 1) % len,
            };
        }
    }

    fn choose(&self) -> Went {
        match self.shown().into_iter().nth(self.picked) {
            // Only the other machine knows whether it is there, and says so once it starts.
            Some(dir) if self.machine.is_some() || dir.is_dir() => Went::To(dir),
            Some(dir) => Went::Refuse(format!("There is no folder {}", shorten_on(&dir, None))),
            None => Went::Refuse("Type a path that begins with / or ~".to_owned()),
        }
    }

    fn paste(&mut self, text: &str) {
        // A field of one line.
        let text = text.lines().collect::<Vec<_>>().join(" ");
        self.searching = true;
        self.search.insert(text.trim());
        self.picked = 0;
    }

    fn wheel(&mut self, down: bool) -> bool {
        let last = self.shown().len().saturating_sub(1);
        let to = match down {
            true => (self.picked + 1).min(last),
            false => self.picked.saturating_sub(1),
        };
        std::mem::replace(&mut self.picked, to) != to
    }
}

/// The path that `text` spells, when it is one from the root or from the home folder, which is
/// that of `machine` if it is one there.
fn path_of(text: &str, machine: Option<&Machine>) -> Option<PathBuf> {
    let text = text.trim();
    let path = match text.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => {
            home(machine)?.join(rest.trim_start_matches('/'))
        }
        _ => Some(PathBuf::from(text)).filter(|path| path.is_absolute())?,
    };
    // Without the `/` that a completed name ends in.
    Some(path.components().collect())
}

fn home(machine: Option<&Machine>) -> Option<PathBuf> {
    match machine {
        Some(machine) => machine.home.clone(),
        None => std::env::var_os("HOME").map(PathBuf::from),
    }
}

/// The folder that a session starts in for the project that `dir` is in: the repository
/// itself, for a worktree that some session was given.
pub(super) fn main_of(dir: &Path) -> PathBuf {
    let own = resume::checkout(dir);
    // A worktree has a file where the repository has a folder.
    if own.as_ref().is_none_or(|own| own.join(".git").is_dir()) {
        return dir.to_path_buf();
    }
    let checkouts = resume::checkouts(dir);
    let main = checkouts
        .into_iter()
        .find(|root| root.join(".git").is_dir());
    main.or(own).unwrap_or_else(|| dir.to_path_buf())
}
