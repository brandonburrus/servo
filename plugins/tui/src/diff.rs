//! The `/diff` screen: the files that changed, and what changed in each.
//!
//! The first level is the list of files, with the one under the cursor beside it where
//! the terminal has the room. Enter opens a file over the whole screen, or goes into the
//! work of an agent that has its own copy of the project. Esc goes back a level and then
//! closes. A comment on the lines of an open file is the session's until it is sent, which
//! puts it in the prompt. Nothing here changes a file.
//!
//! As with `/agents` the surface's loop goes on behind it: [`Screen`] is what is drawn and
//! what a key does to it, and [`Watch`] is what the loop waits on for it. What the screen
//! still needs is worked out from what it has ([`Screen::wants`]), so nothing that moves
//! it has to ask.

mod comments;
mod draw;
mod watch;

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent};
use jiff::tz::TimeZone;
use servo_agent_plugin_sdk::{
    AgentInfo, ChangeSet, ChangeStatus, ChangeView, ChangedFile, Error, Result,
};

use crate::app::{App, notch, plain};
use crate::changed::{Body, Lines, Row};
use crate::clicks::{Clicked, Clicks, Zone};
use crate::keymap::{Context, KeyAction, Keymap, Scroll};
use crate::list;
use comments::Writing;
use watch::Want;

pub(crate) use comments::Comments;
pub(crate) use draw::draw;
pub(crate) use watch::{News, Watch};

/// The rows a notch of the wheel moves by.
const NOTCH: usize = 3;

/// How long something may take before the screen says that it is at it, in milliseconds.
const SLOW: u64 = 400;

/// What a keypress did to the screen.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Stay,
    Close,
    /// Open a file in the person's editor.
    Edit(At),
    /// Show the command with this call id in `/inspect`.
    Inspect(String),
}

/// A file on disk, and the line in it that the cursor is on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct At {
    pub(crate) file: PathBuf,
    pub(crate) line: Option<u64>,
}

/// What has the keyboard, for the keys the status row teaches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// The list, with what Enter does to the row under the cursor, whether there is
    /// another view, and what Esc does.
    List {
        on: Option<&'static str>,
        tabs: bool,
        /// Whether it is known which command changed the file under the cursor.
        caused: bool,
        leave: &'static str,
    },
    /// What is looked for is being typed.
    Finding,
    /// One file, and whether it has lines.
    Open {
        changes: bool,
        /// Whether several lines are being selected.
        selecting: bool,
        /// Whether the line under the cursor has a comment.
        commented: bool,
    },
    /// A comment is being written.
    Writing,
}

/// A line the screen said about what just happened.
#[derive(Clone, Debug)]
struct Notice {
    text: String,
    /// Whether it says something failed.
    failed: bool,
}

/// What a row of the list is.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Place {
    /// A file, by its path.
    File(String),
    /// An agent's own copy, by the agent's id.
    Copy(String),
}

/// An agent that works in its own copy, with what it changed there.
#[derive(Clone, Debug)]
struct Copy {
    agent: AgentInfo,
    set: Arc<ChangeSet>,
}

/// One comparison with where the person is in it: a view of the session, or the work of an
/// agent.
struct Level {
    /// What an answer is known to be for.
    token: u64,
    view: ChangeView,
    /// The agent whose work it is.
    agent: Option<String>,
    /// `None` until the session has said.
    set: Option<std::result::Result<Arc<ChangeSet>, String>>,
    /// The files in the order of the list: folder by folder.
    order: Vec<usize>,
    bodies: HashMap<usize, std::result::Result<Arc<Body>, String>>,
    asked: HashSet<usize>,
    /// Whether the set was asked for and has not come.
    asking: bool,
    /// Whether it is wanted once more.
    again: bool,
    /// Whether that is for the screen's own sake, so nothing is said of it.
    quietly: bool,
    /// Whether the files are not as they were compared any more.
    stale: bool,
    /// When this was first waited for.
    since_ms: u64,
    at: Option<Place>,
    /// The first line of the list that was drawn.
    first: Cell<usize>,
    /// How far the file beside the list is scrolled.
    beside: Cell<usize>,
}

/// The `/diff` screen.
pub(crate) struct Screen {
    id: u64,
    /// The view that was asked for by name.
    named: Option<ChangeView>,
    /// The views there are. `None` until the session has said.
    views: Option<Vec<ChangeView>>,
    views_asked: bool,
    level: Level,
    /// The view of the session that an agent's work was opened from.
    outer: Option<Box<Level>>,
    copies: Vec<Copy>,
    copies_asked: bool,
    /// Whether a file is open over the whole screen, and the row of it the cursor is on.
    open: Option<usize>,
    /// The row of the open file that a selection of lines started on.
    anchor: Option<usize>,
    comments: Comments,
    writing: Option<Writing>,
    /// Whether the files of the comments are to be looked at, and whether they are.
    check: bool,
    checking: bool,
    /// Whether the comments are to be sent once that is known.
    sending: bool,
    /// The first row of the open file that was drawn.
    top: Cell<usize>,
    /// What is looked for, and whether it is still being typed.
    find: String,
    finding: bool,
    notice: Option<Notice>,
    now_ms: u64,
    zone: TimeZone,
    tint: bool,
    /// The key that shows the files as they are now, for the row that says they changed.
    refresh: Option<String>,
    /// The rows that the last draw had for the list or the open file, for the file beside
    /// the list, and the column that one starts at. The last is zero with none beside it.
    room: Cell<usize>,
    room_beside: Cell<usize>,
    split: Cell<u16>,
    clicks: Clicks<Zone>,
}

/// A number that nothing else has.
fn unique() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// The view that `/diff <name>` opens on, or `None` inside when it opens on the usual one.
/// `None` for a name that is none.
pub(crate) fn view_named(name: &str) -> Option<Option<ChangeView>> {
    match name {
        "" => Some(None),
        "uncommitted" => Some(Some(ChangeView::Uncommitted)),
        "session" => Some(Some(ChangeView::Session)),
        "branch" => Some(Some(ChangeView::Branch)),
        _ => None,
    }
}

/// What the tab of a view says.
fn tab(view: &ChangeView) -> &'static str {
    match view {
        ChangeView::Turn => "Last turn",
        ChangeView::Uncommitted => "Uncommitted",
        ChangeView::Session => "Session",
        ChangeView::Branch => "Branch",
        ChangeView::Commit { .. } => "Commit",
        _ => "Agent",
    }
}

/// Why there is no such view.
fn missing(view: &ChangeView) -> &'static str {
    match view {
        ChangeView::Turn => {
            "The last turn cannot be shown: that needs a git checkout and the checkpoints plugin"
        }
        ChangeView::Session => {
            "The session cannot be shown: that needs a git checkout and the checkpoints plugin"
        }
        ChangeView::Branch => "There is no default branch to compare this one with",
        _ => {
            "What is not committed cannot be shown: that needs a git checkout and the worktree plugin"
        }
    }
}

/// What is said of `error`, which has the words of git and of a plugin in it.
fn why(error: &Error) -> String {
    plain(&error.to_string())
}

fn folder(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

fn file_name(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

/// Whether two comparisons show the same.
fn same(one: &ChangeSet, other: &ChangeSet) -> bool {
    one.files.len() == other.files.len()
        && one
            .files
            .iter()
            .zip(&other.files)
            .all(|(one, other)| same_file(one, other))
}

fn same_file(one: &ChangedFile, other: &ChangedFile) -> bool {
    one.path == other.path
        && one.renamed_from == other.renamed_from
        && one.status == other.status
        && one.sizes == other.sizes
        && one.content == other.content
}

impl Level {
    fn new(view: ChangeView, now_ms: u64) -> Self {
        Self {
            token: unique(),
            view,
            agent: None,
            set: None,
            order: Vec::new(),
            bodies: HashMap::new(),
            asked: HashSet::new(),
            asking: false,
            again: false,
            quietly: false,
            stale: false,
            since_ms: now_ms,
            at: None,
            first: Cell::new(0),
            beside: Cell::new(0),
        }
    }

    fn files(&self) -> Option<&Arc<ChangeSet>> {
        self.set.as_ref().and_then(|set| set.as_ref().ok())
    }

    /// Show `set`, with what is known already of the files that are the same in it.
    fn take(&mut self, set: Arc<ChangeSet>) {
        let mut known = HashMap::new();
        if let Some(before) = self.files().cloned() {
            for (index, file) in set.files.iter().enumerate() {
                let was = before.files.iter().position(|was| same_file(was, file));
                if let Some(body) = was.and_then(|was| self.bodies.remove(&was)) {
                    known.insert(index, body);
                }
            }
        }
        self.token = unique();
        self.asked = known.keys().copied().collect();
        self.bodies = known;
        self.order = (0..set.files.len()).collect();
        self.order.sort_by_key(|index| {
            let path = set.files[*index].path.as_str();
            (folder(path), file_name(path))
        });
        self.set = Some(Ok(set));
        self.stale = false;
    }
}

impl Screen {
    /// The screen over `app`, on `named` or else on the last turn.
    pub(crate) fn new(app: &mut App, named: Option<ChangeView>) -> Self {
        app.close_diff();
        let now_ms = crate::agents::now_ms();
        let comments = std::mem::take(&mut app.comments);
        Self {
            id: unique(),
            level: Level::new(named.clone().unwrap_or(ChangeView::Turn), now_ms),
            named,
            views: None,
            views_asked: false,
            outer: None,
            copies: Vec::new(),
            copies_asked: false,
            open: None,
            anchor: None,
            check: !comments.is_empty(),
            comments,
            writing: None,
            checking: false,
            sending: false,
            top: Cell::new(0),
            find: String::new(),
            finding: false,
            notice: None,
            now_ms,
            zone: TimeZone::system(),
            tint: app.diff_tint,
            refresh: app
                .keymap
                .first(KeyAction::DiffRefresh)
                .map(|key| key.caps().join("+")),
            room: Cell::new(1),
            room_beside: Cell::new(1),
            split: Cell::new(0),
            clicks: Clicks::default(),
        }
    }

    pub(crate) fn mode(&self) -> Mode {
        if self.finding {
            return Mode::Finding;
        }
        if self.writing.is_some() {
            return Mode::Writing;
        }
        if self.open.is_some() {
            return Mode::Open {
                changes: self.lines().is_some(),
                selecting: self.anchor.is_some(),
                commented: self.commented(),
            };
        }
        Mode::List {
            on: match self.picked() {
                Some(Place::File(_)) => Some("Open"),
                Some(Place::Copy(_)) => Some("Go into agent"),
                None => None,
            },
            tabs: self.outer.is_none() && self.views().len() > 1,
            caused: self.cause().is_some(),
            leave: match &self.outer {
                _ if !self.find.is_empty() => "Clear",
                Some(outer) => match outer.view {
                    ChangeView::Turn => "Back to last turn",
                    ChangeView::Uncommitted => "Back to uncommitted",
                    ChangeView::Session => "Back to session",
                    _ => "Back to branch",
                },
                None => "Close",
            },
        }
    }

    /// How many comments were not sent.
    pub(crate) fn unsent(&self) -> usize {
        self.comments.len()
    }

    fn views(&self) -> &[ChangeView] {
        self.views.as_deref().unwrap_or_default()
    }

    /// Whether `file` has what is looked for in its name or in its changed lines.
    fn matches(&self, index: usize, file: &ChangedFile) -> bool {
        let wanted = self.find.to_lowercase();
        file.path.to_lowercase().contains(&wanted)
            || matches!(self.level.bodies.get(&index), Some(Ok(body)) if body.searched.contains(&wanted))
    }

    /// The files of the list, in its order.
    fn files(&self) -> Vec<(usize, &ChangedFile)> {
        let Some(set) = self.level.files() else {
            return Vec::new();
        };
        self.level
            .order
            .iter()
            .map(|index| (*index, &set.files[*index]))
            .filter(|(index, file)| self.find.is_empty() || self.matches(*index, file))
            .collect()
    }

    /// The agents in the list: none in an agent's own work, and none while something is
    /// looked for.
    fn copies(&self) -> &[Copy] {
        match self.outer.is_none() && self.find.is_empty() {
            true => &self.copies,
            false => &[],
        }
    }

    /// Everything the cursor can be on.
    fn places(&self) -> Vec<Place> {
        self.files()
            .into_iter()
            .map(|(_, file)| Place::File(file.path.clone()))
            .chain(
                self.copies()
                    .iter()
                    .map(|copy| Place::Copy(copy.agent.id.clone())),
            )
            .collect()
    }

    /// What the cursor is on: where it was put, and the first row when that is gone.
    fn picked(&self) -> Option<Place> {
        let places = self.places();
        self.level
            .at
            .as_ref()
            .filter(|at| places.contains(at))
            .or(places.first())
            .cloned()
    }

    /// The file under the cursor, or the open one.
    fn file(&self) -> Option<(usize, &ChangedFile)> {
        let Some(Place::File(path)) = self.picked() else {
            return None;
        };
        self.files().into_iter().find(|(_, file)| file.path == path)
    }

    fn copy(&self) -> Option<&Copy> {
        let Some(Place::Copy(id)) = self.picked() else {
            return None;
        };
        self.copies.iter().find(|copy| copy.agent.id == id)
    }

    fn body(&self, file: usize) -> Option<&std::result::Result<Arc<Body>, String>> {
        self.level.bodies.get(&file)
    }

    /// The lines of the file under the cursor, once they are here and when it has any.
    fn lines(&self) -> Option<&Lines> {
        let (index, _) = self.file()?;
        self.body(index)?.as_ref().ok()?.lines()
    }

    /// Whether some of the files were not looked through yet.
    fn searching(&self) -> bool {
        !self.find.is_empty() && self.level.bodies.len() < self.level.order.len()
    }

    fn say(&mut self, text: impl Into<String>) {
        self.notice = Some(Notice {
            text: text.into(),
            failed: false,
        });
    }

    fn fail(&mut self, text: impl Into<String>) {
        self.notice = Some(Notice {
            text: text.into(),
            failed: true,
        });
    }

    /// The next thing the screen needs and has not asked for.
    fn wants(&mut self) -> Option<Want> {
        if self.check && !self.checking {
            self.check = false;
            self.checking = true;
            return Some(Want::Check(self.comments.checks()));
        }
        if !std::mem::replace(&mut self.views_asked, true) {
            return Some(Want::Views);
        }
        // Which view to open on is only known then.
        self.views.as_ref().filter(|views| !views.is_empty())?;
        let level = &mut self.level;
        // The lines that a comment is being written on stay where they are.
        let again = level.again && self.writing.is_none();
        if (level.set.is_none() || again) && !level.asking {
            level.asking = true;
            return Some(Want::Set {
                level: level.token,
                view: level.view.clone(),
            });
        }
        if let Some(file) = self.next_file() {
            self.level.asked.insert(file);
            let set = Arc::clone(self.level.files()?);
            return Some(Want::File {
                level: self.level.token,
                set,
                file,
            });
        }
        if !std::mem::replace(&mut self.copies_asked, true) {
            return Some(Want::Copies);
        }
        None
    }

    /// The file to read next: the one under the cursor, then the ones a key would go to,
    /// and all of them while something is looked for.
    fn next_file(&self) -> Option<usize> {
        let missing = |index: &usize| !self.level.asked.contains(index);
        let files: Vec<usize> = self.files().into_iter().map(|(index, _)| index).collect();
        let at = self.file().map(|(index, _)| index);
        let near = at
            .and_then(|at| files.iter().position(|index| *index == at))
            .into_iter()
            .flat_map(|at| [Some(at), at.checked_add(1), at.checked_sub(1)])
            .flatten()
            .filter_map(|at| files.get(at).copied());
        near.into_iter().find(missing).or_else(|| {
            (!self.find.is_empty())
                .then(|| self.level.order.iter().copied().find(missing))
                .flatten()
        })
    }

    /// The comparison to make once more after a while. One that was found to have changed
    /// is not looked at again until the person asks.
    fn looks(&self) -> Option<Want> {
        let level = &self.level;
        (level.files().is_some() && !level.stale && !level.asking).then(|| Want::Look {
            level: level.token,
            view: level.view.clone(),
        })
    }

    pub(crate) fn key(&mut self, keymap: &Keymap, key: &KeyEvent) -> Outcome {
        if self.finding && self.find_key(key) {
            return Outcome::Stay;
        }
        if self.writing.is_some() {
            self.write_key(keymap, key);
            return Outcome::Stay;
        }
        self.notice = None;
        if let Some(scroll) = keymap.scroll(key, Context::Diff) {
            self.scroll(scroll);
            return Outcome::Stay;
        }
        match keymap.diff(key) {
            Some(KeyAction::DiffPrevious) => self.step(false, 1),
            Some(KeyAction::DiffNext) => self.step(true, 1),
            Some(KeyAction::DiffPreviousFile) => self.next(false),
            Some(KeyAction::DiffNextFile) => self.next(true),
            Some(KeyAction::DiffPreviousChange) => self.change(false),
            Some(KeyAction::DiffNextChange) => self.change(true),
            Some(KeyAction::DiffPreviousView) => self.turn_view(false),
            Some(KeyAction::DiffNextView) => self.turn_view(true),
            Some(KeyAction::DiffOpen) => self.enter(),
            Some(KeyAction::DiffFind) if self.open.is_none() => {
                self.find.clear();
                self.finding = true;
            }
            Some(KeyAction::DiffRefresh) => {
                self.level.again = true;
                self.level.quietly = false;
                self.copies_asked = false;
            }
            Some(KeyAction::DiffSelect) => self.select(),
            Some(KeyAction::DiffComment) => self.comment(),
            Some(KeyAction::DiffSend) => self.send(),
            Some(KeyAction::DiffEdit) => return self.edit(),
            Some(KeyAction::DiffInspect) => return self.inspect(),
            Some(KeyAction::DiffClose) => return self.leave(),
            _ => {}
        }
        Outcome::Stay
    }

    /// A key while what is looked for is typed. Says whether it was one of those: a key
    /// that moves ends the typing and moves.
    fn find_key(&mut self, key: &KeyEvent) -> bool {
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        let held = control || key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            KeyCode::Enter => self.finding = false,
            KeyCode::Esc => {
                self.finding = false;
                self.find.clear();
            }
            KeyCode::Char('c') if control => {
                self.finding = false;
                self.find.clear();
            }
            KeyCode::Char('u') if control => self.find.clear(),
            KeyCode::Backspace => {
                self.find.pop();
            }
            KeyCode::Char(ch) if !held => self.find.push(ch),
            KeyCode::Up | KeyCode::Down => {
                self.finding = false;
                return false;
            }
            _ => {}
        }
        true
    }

    pub(crate) fn paste(&mut self, text: &str) {
        if self.finding {
            self.find.push_str(&plain(text));
        } else if let Some(writing) = &mut self.writing {
            writing.paste(text);
        }
    }

    /// The agent whose own copy is shown, by its id.
    fn agent(&self) -> Option<&str> {
        match &self.level.view {
            ChangeView::Agent { id } => Some(id),
            _ => None,
        }
    }

    /// The rows of the open file that a key is for: the selected ones, or the cursor's.
    fn selected(&self) -> Option<std::ops::RangeInclusive<usize>> {
        let line = self.lines()?.line_near(self.open?);
        let anchor = self.anchor.unwrap_or(line);
        Some(anchor.min(line)..=anchor.max(line))
    }

    /// Whether a key would go on with a comment and not start one.
    fn commented(&self) -> bool {
        let (Some(rows), Some((_, file)), Some(lines)) =
            (self.selected(), self.file(), self.lines())
        else {
            return false;
        };
        self.comments
            .placed(self.agent(), &file.path, lines)
            .iter()
            .any(|(row, _, _)| row == rows.end())
    }

    /// Start to select lines, or stop.
    fn select(&mut self) {
        if let Some(rows) = self.selected() {
            self.anchor = match self.anchor {
                Some(_) => None,
                None => Some(*rows.end()),
            };
        }
    }

    /// Write about the selected lines.
    fn comment(&mut self) {
        if self.open.is_none() {
            if self.file().is_some() {
                self.say("Open the file first, then comment on a line");
            }
            return;
        }
        let (Some(rows), Some((_, file)), Some(lines)) =
            (self.selected(), self.file(), self.lines())
        else {
            return self.say("There are no lines here to comment on");
        };
        let place = comments::Place {
            agent: self
                .agent()
                .map(|id| (id.to_owned(), self.level.agent.clone().unwrap_or_default())),
            path: file.path.clone(),
            file: self.on_disk(file),
        };
        let writing = self.comments.write(place, lines, &rows);
        // It is written under the last line, which the cursor goes to with it.
        if self.anchor.is_some() {
            self.anchor = Some(*rows.start());
        }
        self.open = Some(*rows.end());
        self.writing = Some(writing);
    }

    /// A key while a comment is written.
    fn write_key(&mut self, keymap: &Keymap, key: &KeyEvent) {
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Enter => {
                if let Some(writing) = self.writing.take() {
                    self.comments.keep(writing);
                }
                self.anchor = None;
            }
            KeyCode::Esc => self.writing = None,
            KeyCode::Char('c') if control => self.writing = None,
            _ => {
                if let Some(writing) = &mut self.writing {
                    writing.field.edit_line(keymap, key);
                }
            }
        }
    }

    /// Send the comments, once it is known whether their lines are still there.
    fn send(&mut self) {
        if self.comments.is_empty() {
            return self.say("There are no comments to send");
        }
        self.sending = true;
        self.check = true;
    }

    /// Take what the files of the comments have now. Says whether the comments are to go to
    /// the prompt.
    fn checked(&mut self, checked: Vec<comments::Checked>) -> bool {
        self.checking = false;
        self.comments.checked(checked);
        // What was asked before the person sent them may have been answered before the last
        // change.
        self.sending && !self.check
    }

    /// Where the newer side of `file` is, when it can be opened.
    fn on_disk(&self, file: &ChangedFile) -> Option<PathBuf> {
        let root = self.level.files()?.root.as_ref()?;
        (file.status != ChangeStatus::Deleted).then(|| root.join(&file.path))
    }

    /// Open the file under the cursor in the editor, at the cursor's line or else at the
    /// first change.
    fn edit(&mut self) -> Outcome {
        let Some((_, file)) = self.file() else {
            return Outcome::Stay;
        };
        if let Some(on_disk) = self.on_disk(file) {
            let row = self.open.unwrap_or_else(|| self.first_change());
            let line = self.lines().and_then(|lines| lines.newer(row));
            return Outcome::Edit(At {
                file: on_disk,
                line,
            });
        }
        self.say(match file.status {
            ChangeStatus::Deleted => "A deleted file has nothing to open",
            _ => "The folder this file was in is gone, so there is nothing to open",
        });
        Outcome::Stay
    }

    /// Compare the files once more after the editor had them, or say why it did not.
    pub(crate) fn edited(&mut self, edited: std::result::Result<(), String>) {
        match edited {
            Ok(()) => {
                self.level.again = true;
                self.level.quietly = true;
            }
            Err(why) => self.fail(why),
        }
    }

    /// The call that last changed the file under the cursor.
    fn cause(&self) -> Option<&str> {
        let (_, file) = self.file()?;
        let causes = file.causes.as_ref()?;
        causes.iter().rev().find_map(|cause| cause.call.as_deref())
    }

    fn inspect(&mut self) -> Outcome {
        if let Some(call) = self.cause() {
            return Outcome::Inspect(call.to_owned());
        }
        if self.file().is_some() {
            self.say("No command is known to have changed this file");
        }
        Outcome::Stay
    }

    #[cfg(test)]
    pub(crate) fn said(&self) -> &str {
        self.notice.as_ref().map_or("", |notice| &notice.text)
    }

    /// Say what a command that was run from here said, which is under the screen.
    pub(crate) fn told(&mut self, text: &str, failed: bool) {
        self.notice = Some(Notice {
            text: plain(text),
            failed,
        });
    }

    /// Go into what the cursor is on.
    fn enter(&mut self) {
        if self.open.is_some() {
            return;
        }
        if let Some(copy) = self.copy().cloned() {
            let mut level = Level::new(ChangeView::agent(&copy.agent.id), self.now_ms);
            level.agent = Some(plain(&copy.agent.label));
            level.take(copy.set);
            self.level.at = Some(Place::Copy(copy.agent.id));
            self.outer = Some(Box::new(std::mem::replace(&mut self.level, level)));
        } else if let Some(at) = self.picked() {
            self.level.at = Some(at);
            self.open_file();
        }
    }

    /// Show the file under the cursor over the whole screen, at its first change.
    fn open_file(&mut self) {
        self.top.set(0);
        self.anchor = None;
        self.open = Some(self.first_change());
    }

    fn first_change(&self) -> usize {
        self.lines()
            .and_then(|lines| lines.changes.first().copied())
            .unwrap_or(0)
    }

    /// Show a level again that was under another. An answer to what it asked for may have
    /// come meanwhile, when nothing took it, so it is asked for once more.
    fn restore(&mut self, mut level: Level) {
        if std::mem::replace(&mut level.asking, false) {
            level.again = true;
            level.quietly = true;
        }
        self.level = level;
    }

    /// Go back a level, or say that there is none.
    fn leave(&mut self) -> Outcome {
        if self.anchor.take().is_some() || self.open.take().is_some() {
            return Outcome::Stay;
        }
        if !self.find.is_empty() {
            self.find.clear();
            return Outcome::Stay;
        }
        match self.outer.take() {
            Some(outer) => {
                self.restore(*outer);
                Outcome::Stay
            }
            None => Outcome::Close,
        }
    }

    /// Move the cursor by `rows`: over the lines of the open file, stopping at its ends, or
    /// round the list.
    fn step(&mut self, down: bool, rows: usize) {
        if let Some(line) = self.open {
            let Some(lines) = self.lines() else {
                return;
            };
            let wanted = match down {
                true => line.saturating_add(rows).min(lines.rows.len() - 1),
                false => line.saturating_sub(rows),
            };
            // A gap is no line to stand on, so the cursor goes past it.
            let is_line = |row: &usize| matches!(lines.rows[*row], Row::Line(_));
            let to = match down {
                true => (wanted..lines.rows.len()).find(is_line),
                false => (0..=wanted).rev().find(is_line),
            };
            self.open = Some(to.unwrap_or_else(|| lines.line_near(wanted)));
            return;
        }
        let places = self.places();
        let Some(at) = self
            .picked()
            .and_then(|picked| places.iter().position(|place| *place == picked))
        else {
            return;
        };
        let to = match down {
            true => (at + 1) % places.len(),
            false => (at + places.len() - 1) % places.len(),
        };
        self.go(places[to].clone());
    }

    fn go(&mut self, to: Place) {
        self.level.at = Some(to);
        self.level.beside.set(0);
        self.level.since_ms = self.now_ms;
    }

    /// Go to the file after or before this one.
    fn next(&mut self, forward: bool) {
        let files: Vec<String> = self
            .files()
            .into_iter()
            .map(|(_, file)| file.path.clone())
            .collect();
        if files.is_empty() {
            return;
        }
        let at = self
            .file()
            .and_then(|(_, file)| files.iter().position(|path| *path == file.path));
        let to = match (at, forward) {
            (Some(at), true) => (at + 1) % files.len(),
            (Some(at), false) => (at + files.len() - 1) % files.len(),
            (None, true) => 0,
            (None, false) => files.len() - 1,
        };
        self.go(Place::File(files[to].clone()));
        if self.open.is_some() {
            self.open_file();
        }
    }

    /// Go to the change after or before the cursor.
    fn change(&mut self, forward: bool) {
        let (Some(line), Some(lines)) = (self.open, self.lines()) else {
            return;
        };
        let to = match forward {
            true => lines.changes.iter().find(|start| **start > line),
            false => lines.changes.iter().rfind(|start| **start < line),
        };
        match (to.copied(), forward) {
            (Some(to), _) => self.open = Some(to),
            (None, true) => self.say("That was the last change in this file"),
            (None, false) => self.say("That was the first change in this file"),
        }
    }

    /// Show the view after or before this one.
    fn turn_view(&mut self, forward: bool) {
        if self.open.is_some() || self.outer.is_some() {
            return;
        }
        let views = self.views();
        let Some(at) = views.iter().position(|view| *view == self.level.view) else {
            return;
        };
        let to = match forward {
            true => (at + 1) % views.len(),
            false => (at + views.len() - 1) % views.len(),
        };
        if to != at {
            self.show(views[to].clone());
        }
    }

    /// Show `view`, with the cursor on the same file when it has that too.
    fn show(&mut self, view: ChangeView) {
        let at = self.level.at.take();
        self.level = Level::new(view, self.now_ms);
        self.level.at = at;
    }

    /// Move by more than a row: through the open file, or through the one beside the list,
    /// or over the list when none is.
    fn scroll(&mut self, scroll: Scroll) {
        if self.open.is_some() {
            let rows = scroll.rows(self.room.get());
            return self.step(!scroll.up, rows);
        }
        if self.split.get() > 0 {
            let rows = scroll.rows(self.room_beside.get());
            return self.scroll_beside(!scroll.up, rows);
        }
        let places = self.places();
        let at = self
            .picked()
            .and_then(|picked| places.iter().position(|place| *place == picked));
        if let Some(at) = at {
            let mut window = list::Window {
                picked: at,
                first: 0,
            };
            window.scroll(places.len(), self.room.get(), scroll);
            self.go(places[window.picked].clone());
        }
    }

    fn scroll_beside(&self, down: bool, rows: usize) {
        let beside = &self.level.beside;
        // The draw brings it back to the end, which it alone knows.
        beside.set(match down {
            true => beside.get().saturating_add(rows),
            false => beside.get().saturating_sub(rows),
        });
    }

    /// Move the open file, the file beside the list, or the cursor of the list, whichever
    /// the pointer is over. Says whether that moved.
    pub(crate) fn wheel(&mut self, event: &MouseEvent) -> bool {
        let Some(down) = notch(event) else {
            return false;
        };
        let over_file = self.split.get() > 0 && event.column >= self.split.get();
        if self.open.is_none() && over_file {
            self.scroll_beside(down, NOTCH);
            return true;
        }
        if self.open.is_some() {
            let before = self.open;
            self.step(down, NOTCH);
            return self.open != before;
        }
        // A list moved by the wheel stops at its ends.
        let places = self.places();
        let end = match down {
            true => places.last(),
            false => places.first(),
        };
        if self.picked().as_ref() == end {
            return false;
        }
        self.step(down, 1);
        true
    }

    /// Take a click at a cell of the screen.
    pub(crate) fn click(&mut self, x: u16, y: u16, keymap: &Keymap) -> Clicked {
        let Some((zone, _)) = self.clicks.at(x, y) else {
            return Clicked::Missed;
        };
        // A comment that is being written has every key, and so every click.
        if self.writing.is_some() {
            return Clicked::Missed;
        }
        self.finding = false;
        self.notice = None;
        let opens = || Clicked::key(keymap.first(KeyAction::DiffOpen));
        match zone {
            Zone::Row(line) if self.open.is_some() => self.open = Some(line),
            Zone::Row(at) => match self.places().get(at) {
                Some(place) if self.picked().as_ref() == Some(place) => return opens(),
                Some(place) => self.go(place.clone()),
                None => {}
            },
            Zone::Inside => return opens(),
            Zone::Tab(at) => {
                if let Some(view) = self.views().get(at).cloned()
                    && view != self.level.view
                {
                    self.show(view);
                }
            }
            // The first is the screen and the second the view, whose list both are of. Those
            // of an agent's own files are under the list that has the agent.
            Zone::Path(part) => {
                self.anchor = None;
                self.open = None;
                if part == 0
                    && let Some(outer) = self.outer.take()
                {
                    self.restore(*outer);
                }
            }
            Zone::Within(_) | Zone::Find => {}
        }
        Clicked::Moved
    }

    /// Move the clock, and say whether something that is drawn by it changed.
    pub(crate) fn spin(&mut self, now_ms: u64) -> bool {
        let slow = self.slow();
        let seconds = self.now_ms / 1_000;
        self.now_ms = now_ms;
        slow != self.slow() || (self.copy().is_some() && seconds != now_ms / 1_000)
    }

    /// Whether what is waited for takes long enough to say so.
    fn slow(&self) -> bool {
        self.now_ms.saturating_sub(self.level.since_ms) >= SLOW
    }

    /// Take the views there are, and open on the one that was asked for.
    fn viewed(&mut self, views: Vec<ChangeView>) {
        let wanted = self.named.clone().unwrap_or(ChangeView::Turn);
        if let Some(first) = views.first()
            && !views.contains(&wanted)
        {
            self.fail(missing(&wanted));
            self.show(first.clone());
        }
        self.views = Some(views);
    }

    fn compared(&mut self, set: Result<ChangeSet>) {
        self.level.asking = false;
        // It was asked for before the comment was begun, and is once more after it.
        if self.writing.is_some() {
            self.level.again = true;
            return;
        }
        let again = std::mem::take(&mut self.level.again);
        let quietly = std::mem::take(&mut self.level.quietly);
        match set {
            Ok(set) => {
                let unchanged = self.level.files().is_some_and(|before| same(before, &set));
                if again && unchanged {
                    self.level.stale = false;
                    if quietly {
                        return;
                    }
                    self.say("Nothing has changed since");
                    return;
                }
                let open = self.file().map(|(_, file)| file.path.clone());
                let line = self.open.and_then(|row| self.number(row));
                self.level.take(Arc::new(set));
                self.anchor = None;
                self.check |= !self.comments.is_empty();
                if again && !quietly {
                    self.say("Showing the files as they are now");
                }
                if self.open.is_none() {
                    return;
                }
                // The open file stays open, about where it was, unless it is gone.
                match self.file().map(|(_, file)| file.path.clone()) == open {
                    true => self.reopen(line),
                    false => self.open = None,
                }
            }
            Err(error) if self.level.files().is_some() => {
                self.fail(format!("The files could not be compared: {}", why(&error)));
            }
            Err(error) => self.level.set = Some(Err(why(&error))),
        }
    }

    /// The number of the line at `row` of the open file.
    fn number(&self, row: usize) -> Option<u64> {
        match self.lines()?.rows.get(row)? {
            Row::Line(line) => Some(line.number),
            Row::Gap(_) => None,
        }
    }

    /// Put the cursor of the open file on the line numbered `number`, or the next one there
    /// is.
    fn reopen(&mut self, number: Option<u64>) {
        let Some(lines) = self.lines() else {
            // It is put at the first change once the lines are here.
            self.open = Some(0);
            return;
        };
        let row = number.and_then(|number| {
            lines
                .rows
                .iter()
                .position(|row| matches!(row, Row::Line(line) if line.number >= number))
        });
        self.open = Some(row.unwrap_or_else(|| self.first_change()));
    }

    fn read(&mut self, file: usize, body: Result<Body>) {
        let body = body.map(Arc::new).map_err(|error| why(&error));
        self.level.bodies.insert(file, body);
        // An open file that was not here yet is shown from its first change.
        if self.open == Some(0) && self.file().is_some_and(|(index, _)| index == file) {
            self.open = Some(self.first_change());
        }
    }

    fn copied(&mut self, copies: Vec<(AgentInfo, ChangeSet)>) {
        self.copies = copies
            .into_iter()
            .map(|(agent, set)| Copy {
                agent,
                set: Arc::new(set),
            })
            .collect();
    }
}

/// Put what happened on the screen. Says whether there is something new to draw.
pub(crate) fn heard(app: &mut App, news: News) -> bool {
    let Some(screen) = &mut app.diff else {
        return false;
    };
    let shown = screen.level.token;
    if let News::Checked(checked) = news {
        if screen.checked(checked) {
            app.send_comments();
        }
        return true;
    }
    match news {
        News::Views(views) => screen.viewed(views.unwrap_or_default()),
        News::Set { level, set } if level == shown => screen.compared(set),
        News::Looked { level, set } if level == shown => {
            // One that failed says nothing of the files, and the next one may not fail.
            let changed = matches!(
                (&set, screen.level.files()),
                (Ok(set), Some(before)) if !same(before, set)
            );
            screen.level.stale |= changed;
            return changed;
        }
        News::File { level, file, body } if level == shown => screen.read(file, body),
        News::Copies(copies) => screen.copied(copies),
        // Asked for a view that is no longer shown.
        _ => return false,
    }
    true
}

impl App {
    /// Take the screen down. What was commented on it and not sent is kept.
    pub(crate) fn close_diff(&mut self) {
        if let Some(screen) = self.diff.take() {
            self.comments = screen.comments;
        }
    }

    /// Close the screen and put the comments in the prompt, as text that was pasted: a line
    /// of code in them names no file and runs no command.
    fn send_comments(&mut self) {
        self.close_diff();
        let message = std::mem::take(&mut self.comments).message();
        self.stop_dictation();
        let before = &self.input.text()[..self.input.cursor()];
        if !before.is_empty() && !before.ends_with('\n') {
            self.input.insert("\n");
        }
        self.input.paste(&message);
    }

    /// What waits for an answer behind the screen, in a few words.
    pub(crate) fn asks_behind(&self) -> Option<String> {
        if let Some(approval) = &self.approval {
            return Some(plain(&approval.question.question));
        }
        if let Some(grant) = self.grants.front() {
            return Some(plain(&grant.question.question));
        }
        if let Some(ask) = self.permissions.front() {
            return Some(match ask.rerun {
                true => format!("Run {} again?", plain(&ask.line)),
                false => format!("Run {}?", plain(&ask.line)),
            });
        }
        self.question.as_ref().map(|open| plain(&open.text))
    }
}

#[cfg(test)]
mod tests;
