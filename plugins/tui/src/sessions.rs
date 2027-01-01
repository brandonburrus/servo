//! The `/sessions` screen: every session that runs, whatever its project, then the stored
//! ones of this project, and one of them to open.
//!
//! It is a screen in the surface's own loop, as [`crate::agents`] is, because the session
//! behind it goes on. [`Screen`] is what is drawn and what a key does to it, and [`Watch`]
//! is what the loop waits on for it. It also comes up before there is a session, from
//! [`crate::opening::choose`].

mod compose;
mod deleting;
mod drafts;
mod draw;
#[cfg(test)]
pub(crate) mod fake;
mod looking;
mod place;
mod preview;
mod rows;
mod watch;

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crossterm::event::{KeyEvent, KeyEventKind, MouseEvent};
use servo_agent_plugin_sdk::{
    Deletion, Ended, Error, FoundSession, Machine, PickItem, Result, RunningSession, SearchItem,
    SessionId, SessionMeta,
};

use crate::app::{App, notch, plain, shorten_on};
use crate::clicks::{Clicked, Clicks, Zone};
use crate::input::Input;
use crate::keymap::{Context, Key, KeyAction, Keymap};
use crate::list;
use crate::picker::{self, Picker};
use crate::words::Words;

use compose::Compose;
pub(crate) use compose::Starting;
use deleting::Question;
pub(crate) use drafts::Drafts;
pub(crate) use draw::draw;
pub(crate) use place::{Place, Places};
pub(crate) use preview::{Answer, Foot, Sending};
use preview::{Did, Look, Preview};
use rows::{Mark, Row};
use watch::Project;
pub(crate) use watch::{Told, Watch};

/// What a key asks for one of the sessions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Ask {
    Open(Chosen),
    /// Go to a place in the session that is open here.
    Go(Place),
    Stop {
        id: SessionId,
        title: String,
    },
    Rename {
        id: SessionId,
        name: String,
    },
    Seen(SessionId),
    /// Keep its files from every cleanup, or stop that.
    Keep {
        id: SessionId,
        kept: bool,
    },
    /// Write it down as Markdown.
    Export(SessionId),
    /// Put it out of sight, or back.
    Archive {
        id: SessionId,
        archived: bool,
    },
    /// Find out what would go with it, to ask whether to delete it.
    Deletion {
        id: SessionId,
        title: String,
    },
    /// Delete what was agreed to.
    Delete {
        id: SessionId,
        title: String,
        deletion: Box<Deletion>,
    },
    Send(Box<Sending>),
    Start(Box<Starting>),
    Answer {
        id: SessionId,
        title: String,
        answer: Answer,
    },
}

/// The session that is to be opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Chosen {
    pub(crate) id: SessionId,
    pub(crate) title: String,
    /// The folder it works in, unless it runs already. Its project may have to be trusted
    /// first, which one that runs has settled.
    pub(crate) dir: Option<PathBuf>,
    /// What was found in it, when that is why it is opened.
    pub(crate) place: Option<Place>,
    /// Whether it is archived, which it is not any more once it is open.
    pub(crate) archived: bool,
}

/// What a keypress did to the screen.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Stay,
    Close,
    Ask(Ask),
    /// Copy this from the conversation that is previewed.
    Copy(crate::app::Copying),
}

/// What has the keyboard, for the keys the status row teaches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// The list, and whether there is a session in it to act on.
    List { any: bool },
    /// The search, and what is under the cursor.
    Search(Hit),
    /// The question whether to stop a session.
    Confirm,
    /// What goes with a session is being read, to ask whether to delete it.
    Reading,
    /// The question whether to delete one, on the line under the list.
    Delete,
    /// The list of everything else that can be done.
    More,
    /// The new name of a session.
    Rename,
    /// One session in place of the list, and what is at its foot.
    Preview(Foot),
    /// The task of a new session.
    Task,
    /// The folder of one.
    Folder,
    /// A new session that is being started.
    Starting,
    /// A session is being opened, and whether that can be left.
    Opening { left: bool },
}

/// What the cursor is on in a search.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Hit {
    Nothing,
    /// A session that is found by its title.
    Title,
    /// Something that was said in one.
    Said,
}

/// What `Ctrl+K` lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    Stop,
    Scope,
    Rename,
    Seen,
    Keep,
    Export,
    Archive,
    Delete,
}

/// What is over the list.
enum Over {
    Confirm {
        id: SessionId,
        title: String,
    },
    More {
        picker: Picker,
        acts: Vec<Act>,
        /// The session that had the cursor when this came up.
        id: Option<SessionId>,
    },
    /// What goes with a session is being read. It takes the keys at once, or an `Enter` that
    /// was meant for the question would open the session.
    Reading {
        id: SessionId,
        title: String,
    },
    /// The question whether to delete a session.
    Delete(Box<Question>),
    Rename {
        id: SessionId,
        was: String,
        name: Input,
    },
    Opening(String),
}

/// A line about what just happened.
struct Notice {
    text: String,
    /// Whether it says something was refused rather than done.
    refused: bool,
}

/// The stored sessions, and which of them are this project's.
#[derive(Default)]
pub(crate) struct Stored {
    pub(crate) sessions: Vec<Saved>,
    /// How the work in some ended, which the owner has not seen.
    pub(crate) ended: Vec<(SessionId, Ended)>,
    /// How many could not be read.
    pub(crate) unread: usize,
    /// The folders of the projects they work in, the latest first.
    pub(crate) projects: Vec<PathBuf>,
}

/// What the host found.
#[derive(Default)]
struct Found {
    sessions: Vec<FoundSession>,
    /// Whether these are of a search before the one that goes on, which has found nothing
    /// yet. They are shown until it does, or the list would flash with each letter.
    stale: bool,
    /// How many sessions could not be read.
    unread: usize,
    /// Whether that was all.
    ended: bool,
}

impl Found {
    /// Leave out what is shown of the sessions that does not have `words`.
    fn narrow(&mut self, words: &Words) {
        self.stale = true;
        self.ended = false;
        self.sessions.retain_mut(|session| {
            session.matches.retain(|line| words.are_in(&line.text));
            !session.matches.is_empty()
        });
    }
}

pub(crate) struct Saved {
    pub(crate) meta: SessionMeta,
    /// The folder of its project, when only the machine that it is on can say it.
    pub(crate) root: Option<PathBuf>,
    pub(crate) here: bool,
    pub(crate) archived: bool,
    pub(crate) kept: bool,
}

/// The `/sessions` screen.
pub(crate) struct Screen {
    /// The session that the screen is over.
    current: Option<SessionId>,
    /// The project whose stored sessions are listed.
    project: PathBuf,
    /// Both are `None` until they were read once.
    running: Option<Vec<RunningSession>>,
    stored: Option<Stored>,
    search: Input,
    /// Whether what is typed goes to the search. The search is empty otherwise.
    searching: bool,
    /// Whether a search looks only through the sessions of this project.
    only: bool,
    found: Found,
    /// Whether the stored sessions of every project are listed.
    everywhere: bool,
    /// What the list shows now, in its order.
    rows: Vec<Row>,
    picked: usize,
    /// The first line that the last draw showed, and how many sessions it had room for.
    first: Cell<usize>,
    room: Cell<usize>,
    /// Whether the person has moved to a row, which then keeps the cursor.
    moved: bool,
    /// The session that is shown in place of the list.
    preview: Option<Box<Preview>>,
    /// The new session that is written in place of the list.
    compose: Option<Compose>,
    /// The session that was just started, which gets the cursor once it is listed.
    started: Option<SessionId>,
    /// The sessions whose deletion was agreed to. They leave the list at once, or the next key
    /// would act on one that is about to go.
    gone: Vec<SessionId>,
    over: Option<Over>,
    notice: Option<Notice>,
    /// Whether the running sessions could not be read the last time, which the notice says.
    running_unread: bool,
    /// How the surface draws and edits, for the preview.
    look: Look,
    drafts: Drafts,
    now_ms: u64,
    ticks: u8,
    clicks: Clicks<Zone>,
}

impl Screen {
    /// The screen on the surface of `app` for `project`, over the session `current` if there
    /// is one.
    pub(crate) fn new(
        app: &App,
        project: PathBuf,
        current: Option<SessionId>,
        drafts: Drafts,
    ) -> Self {
        let is_first = current.is_none();
        Self {
            current,
            project,
            running: None,
            stored: None,
            search: Input::default(),
            searching: false,
            only: false,
            found: Found::default(),
            // What is behind the list says which project is meant.
            everywhere: app.machine.is_some() && is_first,
            rows: Vec::new(),
            picked: 0,
            first: Cell::default(),
            room: Cell::new(1),
            moved: false,
            preview: None,
            compose: None,
            started: None,
            gone: Vec::new(),
            over: None,
            notice: None,
            running_unread: false,
            look: Look::of(app),
            drafts,
            clicks: Clicks::default(),
            now_ms: crate::agents::now_ms(),
            ticks: 0,
        }
    }

    pub(crate) fn project(&self) -> &Path {
        &self.project
    }

    /// The machine that the sessions are on, when it is not this one.
    pub(crate) fn machine(&self) -> Option<&Arc<Machine>> {
        self.look.machine()
    }

    /// `path` as the person knows it, on the machine that the sessions are on.
    fn shorten(&self, path: &Path) -> String {
        shorten_on(path, self.machine().map(|machine| &**machine))
    }

    pub(crate) fn mode(&self) -> Mode {
        let any = self.selected().is_some();
        if let Some(compose) = &self.compose {
            return match compose.waits.is_some() {
                true => Mode::Starting,
                false if compose.folders.is_some() => Mode::Folder,
                false => Mode::Task,
            };
        }
        if let (None, Some(preview)) = (&self.over, &self.preview) {
            return Mode::Preview(preview.foot());
        }
        match &self.over {
            None if self.searching => Mode::Search(match self.selected() {
                None => Hit::Nothing,
                Some(row) if row.said.is_some() => Hit::Said,
                Some(_) => Hit::Title,
            }),
            None => Mode::List { any },
            Some(Over::Confirm { .. }) => Mode::Confirm,
            Some(Over::Reading { .. }) => Mode::Reading,
            Some(Over::Delete(question)) if question.is_short() => Mode::Delete,
            Some(Over::More { .. } | Over::Delete(_)) => Mode::More,
            Some(Over::Rename { .. }) => Mode::Rename,
            Some(Over::Opening(_)) => Mode::Opening {
                left: self.current.is_none(),
            },
        }
    }

    /// The surface of the session that is shown in place of the list.
    pub(crate) fn preview(&self) -> Option<&App> {
        self.preview.as_deref().map(Preview::app)
    }

    /// The surface whose field has the keyboard, when it is one that is edited as the prompt.
    pub(crate) fn field(&self) -> Option<&App> {
        let task = self.compose.as_ref();
        let task = task.filter(|compose| compose.folders.is_none());
        task.map(Compose::app).or_else(|| self.preview())
    }

    /// The folder of the session under the cursor, for the status row.
    pub(crate) fn folder(&self) -> String {
        if let Some(compose) = &self.compose {
            return self.shorten(&compose.dir);
        }
        if let Some(preview) = &self.preview {
            return preview.place.clone();
        }
        self.selected()
            .map_or_else(String::new, |row| row.place.clone())
    }

    /// Where a search looks once the key for that is pressed.
    pub(crate) fn other_scope(&self) -> &'static str {
        match self.only {
            true => "Every project",
            false => "This project",
        }
    }

    fn words(&self) -> Words {
        Words::parse(self.search.text())
    }

    /// Start with a search for `text`.
    pub(crate) fn search_for(&mut self, text: &str) {
        self.searching = true;
        self.search.insert(text);
        self.searched();
    }

    /// What the host is to look for, and whether only in this project.
    fn wanted(&self) -> Option<(&str, bool)> {
        (!self.words().is_empty()).then(|| (self.search.text(), self.only))
    }

    /// The host begins to look for what is wanted now.
    fn seeks(&mut self) {
        self.found.stale = true;
        self.found.unread = 0;
        self.found.ended = false;
    }

    /// Take what the host found, or `None` once that was all.
    fn sought(&mut self, item: Option<Result<SearchItem>>) {
        if std::mem::take(&mut self.found.stale) {
            self.found.sessions.clear();
        }
        match item {
            Some(Ok(SearchItem::Found(session))) => self.found.sessions.push(session),
            Some(Ok(SearchItem::Unread(_))) => self.found.unread += 1,
            Some(Ok(_)) => {}
            Some(Err(error)) => {
                self.found.ended = true;
                self.refuse(&format!("The search did not work: {}", why(&error)));
            }
            None => self.found.ended = true,
        }
        self.arrange();
    }

    /// What was found in the session of `row`, to go to.
    fn place_of(&self, row: &Row) -> Option<Place> {
        let said = row.said.as_ref()?;
        Some(Place {
            agent: (said.session != row.id).then(|| said.session.clone()),
            at: Some((said.seq, self.words())),
        })
    }

    fn selected(&self) -> Option<&Row> {
        self.rows.get(self.picked)
    }

    /// Whether the session under the cursor is one that can be deleted now.
    pub(crate) fn can_delete(&self) -> bool {
        self.selected()
            .is_some_and(|row| !row.runs && !self.is_current(&row.id))
    }

    fn is_current(&self, id: &SessionId) -> bool {
        self.current.as_ref() == Some(id)
    }

    pub(crate) fn say(&mut self, text: String) {
        self.notice = Some(Notice {
            text,
            refused: false,
        });
    }

    pub(crate) fn refuse(&mut self, text: &str) {
        self.notice = Some(Notice {
            text: plain(text),
            refused: true,
        });
    }

    /// Nothing is being opened any more, and the list takes keys again.
    pub(crate) fn not_opened(&mut self) {
        self.over = None;
    }

    pub(crate) fn key(&mut self, keymap: &Keymap, key: &KeyEvent) -> Outcome {
        self.notice = None;
        match &mut self.over {
            None if self.compose.is_some() => self.key_compose(key),
            None if self.preview.is_some() => self.key_preview(keymap, key),
            None => self.key_list(keymap, key),
            // Over a session it is only waited for. At a start, whoever goes back is not
            // taken to the one that opens.
            Some(Over::Opening(_)) => match keymap.sessions(key) {
                Some(KeyAction::SessionsClose) if self.current.is_none() => Outcome::Close,
                _ => Outcome::Stay,
            },
            Some(Over::Confirm { id, title }) => {
                // A held key repeats, and a repeat is no answer to a question that came
                // after it was pressed.
                if key.kind != KeyEventKind::Press {
                    return Outcome::Stay;
                }
                match keymap.sessions(key) {
                    Some(KeyAction::SessionsOpen) => {
                        let ask = Ask::Stop {
                            id: id.clone(),
                            title: title.clone(),
                        };
                        let said = format!("Stopping {title}");
                        self.over = None;
                        self.say(said);
                        Outcome::Ask(ask)
                    }
                    Some(KeyAction::SessionsClose) => {
                        self.over = None;
                        Outcome::Stay
                    }
                    _ => Outcome::Stay,
                }
            }
            Some(Over::More { picker, acts, id }) => {
                if let Some(scroll) = keymap.scroll(key, Context::Picker) {
                    picker.scroll(scroll);
                    return Outcome::Stay;
                }
                match keymap.picker(key) {
                    Some(KeyAction::PickerPrevious) => picker.step(false),
                    Some(KeyAction::PickerNext) => picker.step(true),
                    Some(KeyAction::PickerCancel) => self.over = None,
                    Some(KeyAction::PickerChoose) => {
                        let act = picker.picked().and_then(|at| acts.get(at)).copied();
                        let id = id.take();
                        self.over = None;
                        return act.map_or(Outcome::Stay, |act| self.act_on(act, id));
                    }
                    _ => {}
                }
                Outcome::Stay
            }
            Some(Over::Reading { .. }) => {
                if keymap.sessions(key) == Some(KeyAction::SessionsClose) {
                    self.over = None;
                }
                Outcome::Stay
            }
            Some(Over::Delete(question)) => match question.key(keymap, key) {
                deleting::Answer::None => Outcome::Stay,
                deleting::Answer::No => {
                    self.over = None;
                    Outcome::Stay
                }
                deleting::Answer::Yes(deletion) => {
                    let (id, title) = (question.id().clone(), question.title().to_owned());
                    self.over = None;
                    self.say(format!("Deleting {title}"));
                    self.gone.push(id.clone());
                    // The cursor stays where it is, which is on the next session then.
                    self.moved = true;
                    self.arrange();
                    Outcome::Ask(Ask::Delete {
                        id,
                        title,
                        deletion,
                    })
                }
            },
            Some(Over::Rename { id, name, .. }) => {
                match keymap.sessions(key) {
                    Some(KeyAction::SessionsClose) => self.over = None,
                    Some(KeyAction::SessionsOpen) => {
                        let ask = Ask::Rename {
                            id: id.clone(),
                            name: name.text().trim().to_owned(),
                        };
                        self.over = None;
                        return match &ask {
                            Ask::Rename { name, .. } if name.is_empty() => Outcome::Stay,
                            _ => Outcome::Ask(ask),
                        };
                    }
                    _ => name.edit_line(keymap, key),
                }
                Outcome::Stay
            }
        }
    }

    fn key_list(&mut self, keymap: &Keymap, key: &KeyEvent) -> Outcome {
        // A letter moves in the list, and is text in the search.
        let typed = self.searching && Key::of(key).is_typing();
        match keymap.sessions(key).filter(|_| !typed) {
            Some(KeyAction::SessionsClose) => {
                if !self.searching {
                    return Outcome::Close;
                }
                self.ends_search();
            }
            Some(KeyAction::SessionsSearch) => self.searching = true,
            Some(KeyAction::SessionsPrevious) => self.step(false),
            Some(KeyAction::SessionsNext) => self.step(true),
            Some(KeyAction::SessionsOpen) => return self.open(),
            Some(KeyAction::SessionsPreview) if self.search_ends() => self.previews(),
            Some(KeyAction::SessionsNew) => self.composes(),
            Some(KeyAction::SessionsScope) => return self.act(Act::Scope),
            Some(KeyAction::SessionsStop) => return self.act(Act::Stop),
            Some(KeyAction::SessionsKeep) => return self.act(Act::Keep),
            Some(KeyAction::SessionsExport) => return self.act(Act::Export),
            Some(KeyAction::SessionsArchive) => return self.act(Act::Archive),
            Some(KeyAction::SessionsDelete) => return self.act(Act::Delete),
            Some(KeyAction::SessionsMore) => self.more(keymap),
            _ => {
                if let Some(scroll) = keymap.scroll(key, Context::Sessions) {
                    let mut window = list::Window {
                        picked: self.picked,
                        first: 0,
                    };
                    window.scroll(self.rows.len(), self.room.get(), scroll);
                    self.goes_to(window.picked);
                    return Outcome::Stay;
                }
                if !self.searching {
                    return Outcome::Stay;
                }
                let before = self.search.edits();
                self.search.edit_line(keymap, key);
                if self.search.edits() != before {
                    self.searched();
                }
            }
        }
        Outcome::Stay
    }

    /// Whether the caret is at the end of the search, where a key that moves it to the right
    /// has nothing to do there.
    fn search_ends(&self) -> bool {
        self.search.cursor() == self.search.text().len()
    }

    /// Show the session under the cursor in place of the list.
    fn previews(&mut self) {
        let Some(row) = self.selected() else {
            return;
        };
        let place = self.place_of(row);
        if self.is_current(&row.id) && place.is_none() {
            return self.refuse("This session is open in this terminal. Press Enter to go to it");
        }
        let mut preview = Preview::new(
            row.id.clone(),
            row.title.clone(),
            (row.cwd.clone(), row.place.clone()),
            row.runs,
            self.look.clone(),
            self.drafts.clone(),
        );
        preview.found = place;
        self.preview = Some(Box::new(preview));
        // Going back is to the same session.
        self.moved = true;
    }

    /// Write a new session in place of the list.
    fn composes(&mut self) {
        let dir = match self.machine() {
            // The folder of the session under the cursor is where the person looks at.
            Some(_) => self.other_dir(),
            // Where the terminal was opened, unless a session of another project is on screen.
            None => {
                let here = std::env::current_dir().ok();
                let here =
                    here.filter(|here| Project::of(&self.project).has(&here.to_string_lossy()));
                here.unwrap_or_else(|| compose::main_of(&self.project))
            }
        };
        self.compose = Some(Compose::new(dir, &self.look, self.drafts.clone()));
    }

    /// The folder of a new session on another machine, where nothing here can look around: the
    /// project of the session behind the list, or else of the one under the cursor.
    fn other_dir(&self) -> PathBuf {
        let cwd = match (&self.current, self.selected()) {
            (None, Some(row)) => row.cwd.clone(),
            _ => self.project.clone(),
        };
        let stored = self.stored.iter().flat_map(|stored| &stored.sessions);
        let mut same = stored.filter(|saved| Path::new(&saved.meta.cwd) == cwd);
        let root = same.find_map(|saved| saved.root.clone());
        root.unwrap_or(cwd)
    }

    fn key_compose(&mut self, key: &KeyEvent) -> Outcome {
        let known = self.stored.as_ref().map(|stored| &stored.projects[..]);
        let Some(compose) = &mut self.compose else {
            return Outcome::Stay;
        };
        let keymap = Arc::clone(&compose.app().keymap);
        match compose.key(&keymap, key, known.unwrap_or_default()) {
            compose::Did::Stay => {}
            compose::Did::Back => self.compose = None,
            compose::Did::Refuse(why) => self.refuse(&why),
            compose::Did::Start(starting) => {
                self.say(format!(
                    "Starting in {}",
                    shorten_on(&starting.dir, self.look.machine().map(|it| &**it))
                ));
                return Outcome::Ask(Ask::Start(Box::new(starting)));
            }
        }
        Outcome::Stay
    }

    fn key_preview(&mut self, keymap: &Keymap, key: &KeyEvent) -> Outcome {
        let Some(preview) = &mut self.preview else {
            return Outcome::Stay;
        };
        let did = preview.key(keymap, key);
        let (id, title) = (preview.id.clone(), preview.title.clone());
        let dir = (!preview.runs()).then(|| preview.cwd.clone());
        let place = preview.found.clone();
        let archived = self.rows.iter().any(|row| row.id == id && row.archived);
        match did {
            Did::Stay => Outcome::Stay,
            Did::Copy(copying) => Outcome::Copy(copying),
            Did::Back => {
                self.preview = None;
                Outcome::Stay
            }
            Did::Refuse(why) => {
                self.refuse(why);
                Outcome::Stay
            }
            Did::Open => match place {
                Some(place) if self.is_current(&id) => Outcome::Ask(Ask::Go(place)),
                place => self.opens(Chosen {
                    id,
                    title,
                    dir,
                    place,
                    archived,
                }),
            },
            Did::Send {
                input,
                steer,
                draft,
            } => {
                if dir.is_some() {
                    self.say(format!("Starting {title}"));
                }
                Outcome::Ask(Ask::Send(Box::new(Sending {
                    id,
                    title,
                    dir,
                    input: *input,
                    steer,
                    draft,
                })))
            }
            Did::Answer(answer) => Outcome::Ask(Ask::Answer { id, title, answer }),
        }
    }

    fn step(&mut self, down: bool) {
        let len = self.rows.len();
        if len > 0 {
            self.goes_to(match down {
                true => (self.picked + 1) % len,
                false => (self.picked + len - 1) % len,
            });
        }
    }

    fn goes_to(&mut self, row: usize) {
        self.started = None;
        self.moved = true;
        self.picked = row;
    }

    /// Go back to the whole list, with the cursor on the session it is on now.
    fn ends_search(&mut self) {
        self.searching = false;
        self.only = false;
        self.found = Found::default();
        if !self.search.is_empty() {
            self.search.clear();
            self.moved = self.selected().is_some();
            self.arrange();
        }
    }

    /// What was found for other words is another list, with its own first row.
    fn searched(&mut self) {
        self.moved = false;
        self.found.narrow(&self.words());
        self.arrange();
    }

    fn open(&mut self) -> Outcome {
        let Some(row) = self.selected() else {
            return Outcome::Stay;
        };
        let place = self.place_of(row);
        if self.is_current(&row.id) {
            return match place {
                Some(place) => Outcome::Ask(Ask::Go(place)),
                None => Outcome::Close,
            };
        }
        let chosen = Chosen {
            place,
            id: row.id.clone(),
            title: row.title.clone(),
            dir: (!row.runs).then(|| row.cwd.clone()),
            archived: row.archived,
        };
        self.opens(chosen)
    }

    fn opens(&mut self, chosen: Chosen) -> Outcome {
        self.over = Some(Over::Opening(chosen.title.clone()));
        Outcome::Ask(Ask::Open(chosen))
    }

    /// What can be done now besides opening, in the order that it is listed.
    fn acts(&self) -> Vec<Act> {
        let row = self.selected();
        let mut acts = Vec::new();
        if row.is_some_and(|row| row.runs && !self.is_current(&row.id)) {
            acts.push(Act::Stop);
        }
        if row.is_some_and(|row| matches!(row.mark, Mark::Done | Mark::Failed)) {
            acts.push(Act::Seen);
        }
        if row.is_some() {
            acts.extend([Act::Rename, Act::Keep, Act::Export]);
        }
        if self.can_delete() {
            acts.extend([Act::Archive, Act::Delete]);
        }
        acts.push(Act::Scope);
        acts
    }

    fn more(&mut self, keymap: &Keymap) {
        let acts = self.acts();
        let is = |said: fn(&Row) -> bool| self.selected().is_some_and(said);
        let (kept, archived) = (is(|row| row.kept), is(|row| row.archived));
        let items = acts.iter().map(|act| {
            let (label, key) = match act {
                Act::Scope if self.searching && self.only => {
                    ("Search every project", Some(KeyAction::SessionsScope))
                }
                Act::Scope if self.searching => {
                    ("Search only this project", Some(KeyAction::SessionsScope))
                }
                Act::Stop => ("Stop", Some(KeyAction::SessionsStop)),
                Act::Seen => ("Mark as seen", None),
                Act::Rename => ("Rename", None),
                Act::Keep if kept => ("Stop keeping its files", Some(KeyAction::SessionsKeep)),
                Act::Keep => ("Keep its files", Some(KeyAction::SessionsKeep)),
                Act::Export => ("Export as Markdown", Some(KeyAction::SessionsExport)),
                Act::Archive if archived => ("Unarchive", Some(KeyAction::SessionsArchive)),
                Act::Archive => ("Archive", Some(KeyAction::SessionsArchive)),
                Act::Delete => ("Delete", Some(KeyAction::SessionsDelete)),
                Act::Scope if self.everywhere => {
                    ("Show only this project", Some(KeyAction::SessionsScope))
                }
                Act::Scope => ("Show all projects", Some(KeyAction::SessionsScope)),
            };
            let item = PickItem::new(label);
            match key.and_then(|key| keymap.first(key)) {
                Some(key) => item.with_trailing(key.spelled()),
                None => item,
            }
        });
        let title = self.selected().map_or("Sessions", |row| &row.title);
        let picker = Picker::new(title, items.collect(), acts.len());
        // The list moves under this one, so what is chosen is done to this session.
        let id = self.selected().map(|row| row.id.clone());
        self.over = Some(Over::More { picker, acts, id });
    }

    fn act(&mut self, act: Act) -> Outcome {
        let id = self.selected().map(|row| row.id.clone());
        self.act_on(act, id)
    }

    /// Do `act`, to the session `id` where it is one that a session takes.
    fn act_on(&mut self, act: Act, id: Option<SessionId>) -> Outcome {
        if act == Act::Scope {
            match self.searching {
                true => {
                    self.only = !self.only;
                    self.searched();
                }
                false => {
                    self.everywhere = !self.everywhere;
                    self.arrange();
                }
            }
            return Outcome::Stay;
        }
        let Some(id) = id else {
            return Outcome::Stay;
        };
        let Some(row) = self.rows.iter().find(|row| row.id == id) else {
            self.refuse("That session is not listed any more");
            return Outcome::Stay;
        };
        let title = row.title.clone();
        match act {
            Act::Stop if self.is_current(&id) => {
                self.refuse("This session is open here, and /quit ends it");
            }
            Act::Stop if !row.runs => self.refuse(&format!("{title} is not running")),
            Act::Stop => self.over = Some(Over::Confirm { id, title }),
            Act::Archive | Act::Delete if self.is_current(&id) => {
                self.refuse("This session is open here. Go to another one first");
            }
            Act::Archive | Act::Delete if row.runs => {
                self.refuse(&format!("{title} is running. Stop it first"));
            }
            Act::Rename => {
                let mut name = Input::default();
                name.insert(&title);
                self.over = Some(Over::Rename {
                    id,
                    was: title,
                    name,
                });
            }
            Act::Seen => return Outcome::Ask(Ask::Seen(id)),
            Act::Keep => {
                let kept = !row.kept;
                return Outcome::Ask(Ask::Keep { id, kept });
            }
            Act::Export => return Outcome::Ask(Ask::Export(id)),
            Act::Archive => {
                let archived = !row.archived;
                return Outcome::Ask(Ask::Archive { id, archived });
            }
            Act::Delete => {
                self.over = Some(Over::Reading {
                    id: id.clone(),
                    title: title.clone(),
                });
                return Outcome::Ask(Ask::Deletion { id, title });
            }
            Act::Scope => {}
        }
        Outcome::Stay
    }

    /// Ask whether to delete the session called `title` that a command named, unless the person
    /// has gone on to something else. It is in a box, since the cursor is on another session.
    pub(crate) fn asks_to_delete(&mut self, title: String, deletion: Deletion) {
        self.notice = None;
        if self.over.is_none() && self.preview.is_none() && self.compose.is_none() {
            let question = Question::new(deletion.id.clone(), title, deletion).in_a_box();
            self.over = Some(Over::Delete(Box::new(question)));
        }
    }

    /// Take what goes with the session `id`, and ask whether to delete it, unless the person
    /// has gone back meanwhile.
    fn asks_with(&mut self, id: SessionId, title: String, deletion: Result<Deletion>) {
        if !matches!(&self.over, Some(Over::Reading { id: read, .. }) if *read == id) {
            return;
        }
        self.over = match deletion {
            Ok(deletion) => Some(Over::Delete(Box::new(Question::new(id, title, deletion)))),
            Err(error) => {
                self.refuse(&format!("It can't be deleted: {}", why(&error)));
                None
            }
        };
    }

    pub(crate) fn paste(&mut self, text: &str) {
        if let Some(compose) = &mut self.compose {
            return compose.paste(text);
        }
        if let Some(preview) = self.preview.as_mut().filter(|_| self.over.is_none()) {
            return preview.paste(text);
        }
        // A field of one line.
        let text = text.lines().collect::<Vec<_>>().join(" ");
        match &mut self.over {
            None if self.searching => {
                self.search.insert(&text);
                self.searched();
            }
            None => {}
            Some(Over::Rename { name, .. }) => name.insert(&text),
            Some(_) => {}
        }
    }

    /// Take a click at a cell of the screen.
    pub(crate) fn click(&mut self, event: &MouseEvent, keymap: &Keymap) -> Clicked {
        if let Some(preview) = &mut self.preview {
            return match self.over {
                None => preview.click(event),
                Some(_) => Clicked::Missed,
            };
        }
        let zone = self.clicks.at(event.column, event.row);
        let row = match zone {
            Some((Zone::Row(row), _)) => row,
            Some((Zone::Find, _)) if !self.looks() => {
                return Clicked::key(keymap.first(KeyAction::SessionsSearch));
            }
            _ => return Clicked::Missed,
        };
        let opens = match (&mut self.over, &mut self.compose) {
            (Some(Over::More { picker, .. }), _) => {
                return match picker.marks(row) {
                    true => Clicked::key(keymap.first(KeyAction::PickerChoose)),
                    false => Clicked::Moved,
                };
            }
            (Some(Over::Delete(question)), _) => {
                question.marks(row);
                false
            }
            (Some(_), _) => false,
            (None, Some(compose)) => compose.marks(row),
            (None, None) if row == self.picked => true,
            (None, None) => {
                self.notice = None;
                self.goes_to(row);
                false
            }
        };
        match opens {
            true => Clicked::key(keymap.first(KeyAction::SessionsOpen)),
            false => Clicked::Moved,
        }
    }

    /// Whether what is typed goes to a search already.
    fn looks(&self) -> bool {
        match &self.compose {
            Some(compose) => compose.folders.as_ref().is_none_or(|it| it.searching),
            None => self.searching,
        }
    }

    /// Move the cursor, which stops at the ends. Says whether that moved it.
    pub(crate) fn wheel(&mut self, event: &MouseEvent) -> bool {
        if let Some(compose) = &mut self.compose {
            return compose.wheel(event);
        }
        if let Some(preview) = &mut self.preview {
            return self.over.is_none() && preview.wheel(event);
        }
        let Some(down) = notch(event) else {
            return false;
        };
        let at_the_end = match down {
            true => self.picked + 1 >= self.rows.len(),
            false => self.picked == 0,
        };
        if at_the_end || self.over.is_some() {
            return false;
        }
        self.step(down);
        true
    }

    /// Move the clocks to `now_ms` and turn the marks. Says whether anything drawn changed.
    pub(crate) fn spin(&mut self, now_ms: u64) -> bool {
        const EVERY: u8 = 4;
        let ticked = self.now_ms / 60_000 != now_ms / 60_000;
        self.now_ms = now_ms;
        self.ticks = self.ticks.wrapping_add(1);
        if let Some(preview) = &mut self.preview {
            return preview.spin();
        }
        let turns = self.rows.iter().any(Row::turns) && self.ticks.is_multiple_of(EVERY);
        ticked || turns
    }

    /// Take where the last draw left the preview.
    pub(crate) fn settle(&mut self) {
        if let Some(preview) = &mut self.preview {
            preview.settle();
        }
    }

    /// Nothing waits to be read, as [`App::caught_up`] says it.
    pub(crate) fn caught_up(&mut self) {
        if let Some(preview) = &mut self.preview {
            preview.caught_up();
        }
    }

    /// Take the sessions that run now. Says whether that changed anything.
    fn runs(&mut self, running: Result<Vec<RunningSession>>) -> bool {
        let was_unread = std::mem::replace(&mut self.running_unread, running.is_err());
        match running {
            Ok(running) => {
                if was_unread {
                    self.notice = None;
                }
                if self.running.as_ref() == Some(&running) {
                    return was_unread;
                }
                self.running = Some(running);
                self.arrange();
                true
            }
            Err(error) => {
                self.refuse(&format!(
                    "The running sessions could not be read: {}",
                    why(&error)
                ));
                true
            }
        }
    }

    fn stored(&mut self, stored: Result<Stored>) {
        match stored {
            Ok(stored) => {
                self.stored = Some(stored);
                self.arrange();
            }
            Err(error) => {
                self.refuse(&format!(
                    "The saved sessions could not be read: {}",
                    why(&error)
                ));
            }
        }
    }

    /// Whether a session that ran before is not among `running`, or has another name now:
    /// what is stored has changed then.
    fn has_ended_one(&self, running: &[RunningSession]) -> bool {
        let before = self.running.as_deref().unwrap_or_default();
        before.iter().any(|was| {
            let now = running.iter().find(|now| now.id == was.id);
            now.is_none_or(|now| now.title != was.title)
        })
    }

    fn arrange(&mut self) {
        let held = self.selected().map(|row| row.id.clone());
        self.rows = rows::of(self);
        self.rows.retain(|row| !self.gone.contains(&row.id));
        let place = |id: &SessionId| self.rows.iter().position(|row| row.id == *id);
        let started = self.started.as_ref().and_then(place);
        let kept = held.filter(|_| self.moved).as_ref().and_then(place);
        // The session that is open here is not one to go to.
        let other = || self.rows.iter().position(|row| !self.is_current(&row.id));
        let moved = self.moved || started.is_some();
        self.picked = match (started.or(kept), moved) {
            (Some(row), _) => row,
            (None, true) => self.picked.min(self.rows.len().saturating_sub(1)),
            (None, false) => other().unwrap_or(0),
        };
        if started.is_some() {
            self.started = None;
            self.moved = true;
        }
        if let Some(preview) = &mut self.preview
            && let Some(row) = self.rows.iter().find(|row| row.id == preview.id)
        {
            preview.title.clone_from(&row.title);
            preview.listed = row.runs;
        }
    }

    /// Say what came of what was asked. Answers with a session that is to be opened now.
    fn told(&mut self, told: Told) -> Option<Chosen> {
        if let Some((said, refused)) = told.says(self.look.machine().map(|it| &**it)) {
            match refused {
                true => self.refuse(&said),
                false => self.say(said),
            }
        }
        match told {
            Told::Started(starting, started) => return self.has_started(*starting, started),
            Told::Sent { sent: Ok(()), .. } => self.notice = None,
            Told::Sent {
                id,
                draft,
                sent: Err(_),
                ..
            } => match self.preview.as_mut().filter(|preview| preview.id == id) {
                Some(preview) => preview.give_back(draft),
                None => self.drafts.give_back(&id, draft),
            },
            Told::Deletion {
                id,
                title,
                deletion,
            } => self.asks_with(id, title, deletion),
            Told::Deleted {
                id,
                deleted: Err(_),
                ..
            } => {
                // The cursor is on another one by now.
                self.gone.retain(|gone| *gone != id);
                self.arrange();
            }
            _ => {}
        }
        None
    }

    fn has_started(&mut self, starting: Starting, started: Result<SessionId>) -> Option<Chosen> {
        // Whoever went back meanwhile is not taken to it, and may write another one.
        let waits = self
            .compose
            .as_ref()
            .is_some_and(|compose| compose.waits == Some(starting.serial));
        let title = starting.title();
        let id = match started {
            Ok(id) => id,
            Err(error) if waits => {
                if let Some(compose) = &mut self.compose {
                    compose.waits = None;
                }
                self.refuse(&format!("It did not start: {}", why(&error)));
                return None;
            }
            Err(error) => {
                // One that waits for another start does not keep what is put in it.
                match &mut self.compose {
                    Some(compose) if compose.waits.is_none() => compose.give_back(starting.draft),
                    _ => self.drafts.give_back_new(starting.draft),
                }
                self.refuse(&format!("{title} did not start: {}", why(&error)));
                return None;
            }
        };
        if waits {
            self.compose = None;
            self.ends_search();
            self.started = Some(id.clone());
        }
        if waits && starting.open {
            self.over = Some(Over::Opening(title.clone()));
            let dir = None;
            return Some(Chosen {
                id,
                title,
                dir,
                place: None,
                archived: false,
            });
        }
        self.say(format!("Started {title}"));
        None
    }
}

impl Told {
    /// What there is to say of it, and whether it says that something was refused. It is the
    /// same with the screen up and without it. A start is for [`Screen::has_started`], and
    /// what goes with a session is a question and not a line.
    pub(super) fn says(&self, machine: Option<&Machine>) -> Option<(String, bool)> {
        let done = |said: String| Some((said, false));
        let not = |said: String| Some((said, true));
        match self {
            Told::Started(..) | Told::Deletion { .. } => None,
            Told::Sent { sent: Ok(()), .. } | Told::Seen(Ok(())) => None,
            Told::Stopped { title, stopped } => match stopped {
                Ok(()) => done(format!("{title} was stopped")),
                Err(error) => not(format!("{title} could not be stopped: {}", why(error))),
            },
            Told::Renamed(Ok(name)) => done(format!("It is called {} now", plain(name))),
            Told::Renamed(Err(error)) => not(format!("It was not renamed: {}", why(error))),
            Told::Sent {
                title,
                sent: Err(error),
                ..
            } => not(format!("{title} did not take it: {}", why(error))),
            Told::Answered { title, came } => came
                .problem()
                .map(|problem| (format!("{title}: {problem}"), true)),
            Told::Kept(kept, Ok(_)) => done(match kept {
                true => "Its files are kept from every cleanup".to_owned(),
                false => "A cleanup may remove its files again".to_owned(),
            }),
            Told::Kept(_, Err(error)) => not(format!("That could not be changed: {}", why(error))),
            Told::Exported(Ok(path)) => done(exported(path, machine)),
            Told::Exported(Err(error)) => not(format!("It was not exported: {}", why(error))),
            Told::Archived(archived, Ok(_)) => done(match archived {
                true => "Archived. A search still finds it".to_owned(),
                false => "Not archived any more".to_owned(),
            }),
            Told::Archived(true, Err(error)) => not(format!("It was not archived: {}", why(error))),
            Told::Archived(false, Err(error)) => {
                not(format!("It is still archived: {}", why(error)))
            }
            Told::Deleted {
                title,
                deleted: Ok(deleted),
                ..
            } => {
                let mut said = vec![format!("Deleted {title}")];
                said.extend(deleted.kept.iter().map(|kept| {
                    format!(
                        "Its worktree {} stays, because a hook blocked its removal: {}",
                        plain(&kept.place),
                        plain(&kept.reason)
                    )
                }));
                if !deleted.left.is_empty() {
                    said.push(format!(
                        "The next start tries again to remove the rest: {}",
                        plain(&deleted.left.join("; "))
                    ));
                }
                done(said.join(". "))
            }
            Told::Deleted {
                title,
                deleted: Err(error),
                ..
            } => not(format!("{title} was not deleted: {}", why(error))),
            Told::Seen(Err(error)) => {
                not(format!("It could not be marked as seen: {}", why(error)))
            }
        }
    }
}

/// Where a session was written down, which is on the `machine` that it is on, and what whoever shares it has to know.
pub(crate) fn exported(path: &Path, machine: Option<&Machine>) -> String {
    let on = machine.map(|machine| format!(" on {}", plain(&machine.name)));
    format!(
        "Exported to {}{}. It can still hold secrets Servo doesn't know",
        plain(&shorten_on(path, machine)),
        on.unwrap_or_default()
    )
}

/// Why something was refused, in the words of whoever refused it.
pub(crate) fn why(error: &Error) -> String {
    match error {
        Error::Invalid(why) | Error::Locked(why) | Error::Other(why) => why.clone(),
        other => other.to_string(),
    }
}

/// The rows of a list that is `room` lines high, for the note on its edge.
fn range(first: usize, last: usize, total: usize) -> Option<String> {
    picker::range(first, last, total)
}

#[cfg(test)]
mod tests;
