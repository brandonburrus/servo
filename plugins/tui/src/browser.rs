//! A page a person looks through: rows in several views, with what is behind the chosen
//! one beside them.
//!
//! The page is wide enough for both from [`BESIDE`] columns. Below that the rows have all
//! of it, and `Enter` puts what is behind one in their place, as it does on a wide page
//! for somebody who wants the room.
//!
//! What is behind a row can be in another process, so this asks for it and carries on.
//! Every key says what is to be asked ([`Control::Ask`](crate::pager::Control::Ask)), and
//! [`Browser::got`] is given the answer.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use servo_agent_plugin_sdk as sdk;
use servo_agent_plugin_sdk::{
    BrowserRow, BrowserRowKind, BrowserSheets, PageAct, PageAction, PageKey, PagePart, PagePreview,
    Sheet,
};

use crate::clipboard::Copied;
use crate::keymap::{By, Context, Key, Keymap};
use crate::pager::{Control, one_line};

mod draw;
mod form;
mod lay;
pub(crate) mod question;
pub(crate) mod reading;
mod typing;

pub(crate) use draw::draw;
pub(crate) use lay::Read;
use lay::{Act, Layout};
pub(crate) use question::{Question, Said, draw as draw_question};

/// The fewest columns the rows and what is behind one stand beside each other in.
const BESIDE: usize = 110;

/// The answers that are kept. Going up and down a list shows what was just read at once.
const KEPT: usize = 64;

/// The most actions the bottom row teaches. The rest are in the list of all of them.
const TAUGHT: usize = 4;

/// What the page has to be told before it can show what it is at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Ask {
    /// What a sheet of a row says.
    Sheet(usize, Sheet),
    /// The rows that say this.
    Find(String),
    /// What this comes to, which is being typed in answer to a question.
    Preview(PagePreview, String),
    /// To put this code on the clipboard.
    Copy(String),
    /// To open this address in the browser.
    Open(String),
    /// To open the picture in this file in the program for pictures.
    Picture(std::path::PathBuf),
}

/// The answer to an [`Ask`].
#[derive(Debug)]
pub(crate) enum Got {
    Sheet(usize, Sheet, Read),
    Found(String, Vec<usize>),
    Previewed(String, Read),
    /// What became of a code that was to be copied.
    Copied(Result<Copied, String>),
    /// Why the browser or the program for pictures did not open.
    Unopened(String),
}

/// What is behind a row, as it was answered.
struct Held {
    row: usize,
    sheet: Sheet,
    read: Read,
    /// Whether the page was shown anew since, so that it is asked again. It is on screen
    /// until then.
    stale: bool,
}

/// Whom something was sent to for a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sent {
    Model,
    Reviewer,
}

impl Sent {
    fn sheet(self) -> Sheet {
        match self {
            Self::Model => Sheet::Request,
            Self::Reviewer => Sheet::Review,
        }
    }
}

/// How much of what is behind a row is as it is stored.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Raw {
    #[default]
    No,
    /// The records laid out, or the exact body of a request.
    Records,
    /// The records as the lines they are.
    Lines,
}

/// Where the person is in the list.
#[derive(Clone, Debug)]
struct Place {
    within: Option<usize>,
    at: usize,
    view: usize,
    find: String,
    sort: Option<usize>,
}

/// What the last frame measured, which is what scrolling is measured in.
#[derive(Clone, Copy, Default)]
struct Shape {
    /// The rows the list has, and what is behind the chosen row.
    rows: usize,
    /// The furthest what is behind a row scrolls.
    furthest: usize,
    narrow: bool,
}

/// What is under a cell of the last frame.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Zone {
    Row(usize),
    View(usize),
    /// A step of the path to where the person is: the row it stands for, and whether that
    /// is a level to look from.
    Path(usize),
    /// The title of the page, which leads back to its list.
    List,
    Target(usize),
    /// What is behind the row, where nothing else is.
    Behind,
}

/// A stretch of a row of the screen, and what it is.
#[derive(Clone, Debug)]
struct Spot {
    y: u16,
    from: u16,
    to: u16,
    zone: Zone,
}

pub(crate) struct Browser {
    title: String,
    /// The titles of the pages under this one, which the path starts with.
    trail: Vec<String>,
    page: sdk::Browser,
    /// Whether any row is within the row.
    holds: Vec<bool>,
    sheets: BrowserSheets,

    view: usize,
    /// The row the person is on.
    at: usize,
    /// The row that was gone into.
    within: Option<usize>,
    /// Where the person was before they went into each level, the last one last.
    came: Vec<Place>,
    /// The column the rows are sorted by.
    sort: Option<usize>,
    folded: HashSet<usize>,

    find: String,
    typing: bool,
    /// The rows that say `find`, for the text it was last answered for.
    found: Option<(String, Vec<bool>)>,

    /// Whether what is behind the row has the whole page.
    open: bool,
    /// Whose request for the row it is, if it is one.
    sent: Option<Sent>,
    raw: Raw,
    /// Whether everything that opens is open.
    all: bool,
    /// The parts that open whose state the person changed.
    turned: HashSet<Vec<usize>>,
    /// The link or part that opens that the next `Enter` takes.
    focus: Cell<Option<usize>>,
    scroll: Cell<usize>,
    /// Whether the next frame scrolls to the first place that says `find`.
    seek: Cell<bool>,
    /// Whether the next frame scrolls to the line that a file is opened at.
    begin: Cell<bool>,
    /// What came of the last key that did something out of sight.
    told: Option<String>,
    /// What the last key or click asks the command to do.
    act: Option<PageAct>,
    /// The rows the command changes now, by their IDs.
    changes: Vec<String>,
    /// How far the mark of those rows has turned, once the person has waited for a while.
    turn: Option<u8>,

    held: Vec<Held>,
    /// What is said while there are no rows.
    empty: Read,
    /// Whether changed lines have a tint.
    tint: bool,
    asked: HashSet<(usize, Sheet)>,
    asked_find: Option<String>,
    /// Whether what was found is of the page as it was before it was shown anew.
    stale_find: bool,

    first: Cell<usize>,
    shape: Cell<Shape>,
    spots: RefCell<Vec<Spot>>,
    laid: RefCell<Option<((usize, bool), Layout)>>,
}

impl Browser {
    /// Whether it is there only to ask on.
    pub(crate) fn is_bare(&self) -> bool {
        self.page.bare
    }

    pub(crate) fn new(title: String, mut page: sdk::Browser, sheets: BrowserSheets) -> Self {
        if page.views.is_empty() {
            page.views.push(sdk::BrowserView::new("", Vec::new()));
        }
        for view in &mut page.views {
            view.name = one_line(&view.name);
        }
        for column in &mut page.columns {
            column.name = one_line(&column.name);
            column.sorted = column.sorted.as_deref().map(one_line);
        }
        if page.empty.is_empty() {
            page.empty = vec![PagePart::note("There is nothing here")];
        }
        for view in &mut page.views {
            view.table = view.table.as_deref().map(one_line);
        }
        for fact in &mut page.facts {
            fact.text = one_line(&fact.text);
        }
        let empty = Read::of(std::mem::take(&mut page.empty));
        page.actions.iter_mut().for_each(spell_action);
        for row in &mut page.rows {
            spell_row(row);
        }
        let mut holds = vec![false; page.rows.len()];
        for row in &mut page.rows {
            // A row that names one there is not is not lost with it.
            row.under = row.under.filter(|under| *under < holds.len());
            row.within = row.within.filter(|within| *within < holds.len());
            if let Some(within) = row.within {
                holds[within] = true;
            }
        }
        let at = page.start.min(page.rows.len().saturating_sub(1));
        let page_open = page.open;
        let mut browser = Self {
            title,
            trail: Vec::new(),
            within: page.rows.get(at).and_then(|row| row.within),
            view: page.view.min(page.views.len() - 1),
            page,
            empty,
            holds,
            sheets,
            at,
            came: Vec::new(),
            sort: None,
            folded: HashSet::new(),
            find: String::new(),
            typing: false,
            found: None,
            open: page_open,
            sent: None,
            raw: Raw::No,
            all: false,
            turned: HashSet::new(),
            focus: Cell::new(None),
            scroll: Cell::new(0),
            seek: Cell::new(false),
            begin: Cell::new(true),
            told: None,
            act: None,
            changes: Vec::new(),
            turn: None,
            held: Vec::new(),
            tint: true,
            asked: HashSet::new(),
            asked_find: None,
            stale_find: false,
            first: Cell::new(0),
            shape: Cell::new(Shape {
                rows: 1,
                furthest: 0,
                narrow: false,
            }),
            spots: RefCell::new(Vec::new()),
            laid: RefCell::new(None),
        };
        browser.settle();
        browser.scroll.set(browser.start_of_sheet());
        browser
    }

    /// Leave the tint of changed lines out unless `tint`.
    pub(crate) fn set_tint(&mut self, tint: bool) {
        self.tint = tint;
    }

    /// Be the page `page`, where the person was on this one.
    pub(crate) fn show(&mut self, title: String, page: sdk::Browser, sheets: BrowserSheets) {
        let starts = page.start;
        let mut to = Self::new(title, page, sheets);
        to.shape = Cell::new(self.shape.get());
        to.told = self.told.take();
        to.changes = std::mem::take(&mut self.changes);
        to.turn = self.turn;
        to.trail = std::mem::take(&mut self.trail);
        to.tint = self.tint;
        let old = std::mem::replace(self, to);
        // Where each row is now, by its id. One without is itself while its place says the
        // same.
        let ids: HashMap<&str, usize> = self
            .rows()
            .filter(|(_, row)| !row.id.is_empty())
            .map(|(at, row)| (row.id.as_str(), at))
            .collect();
        let moved: Vec<Option<usize>> = old
            .rows()
            .map(|(at, row)| match row.id.as_str() {
                "" => self
                    .row(at)
                    .filter(|now| now.id.is_empty() && now.text == row.text)
                    .map(|_| at),
                id => ids.get(id).copied(),
            })
            .collect();
        let moved = |row: usize| moved.get(row).copied().flatten();
        let view = |view: usize| view.min(self.page.views.len() - 1);

        let mut held = Vec::new();
        for old in &old.held {
            if let Some(row) =
                moved(old.row).filter(|row| self.page.rows[*row].sheets.contains(&old.sheet))
            {
                held.push(Held {
                    row,
                    sheet: old.sheet,
                    read: old.read.clone(),
                    stale: true,
                });
            }
        }
        let folded = old.folded.iter().filter_map(|row| moved(*row)).collect();
        let found = old.found.as_ref().map(|(text, hits)| {
            let mut now = vec![false; self.page.rows.len()];
            for (row, _) in hits.iter().enumerate().filter(|(_, hit)| **hit) {
                if let Some(row) = moved(row) {
                    now[row] = true;
                }
            }
            (text.clone(), now)
        });
        let came = old
            .came
            .iter()
            .filter_map(|place| {
                let within = match place.within {
                    Some(level) => Some(moved(level)?),
                    None => None,
                };
                Some(Place {
                    within,
                    at: moved(place.at)?,
                    view: view(place.view),
                    ..place.clone()
                })
            })
            .collect();
        let now = view(old.view);
        let within = old.within.map(&moved);
        let on = moved(old.at);

        self.held = held;
        self.folded = folded;
        if starts != 0 {
            // The command puts the person where it wants them.
            self.open = old.open && self.shape.get().narrow;
            return self.settle();
        }
        self.view = now;
        self.sort = old.sort;
        self.found = found;
        self.stale_find = self.found.is_some();
        self.find = old.find.clone();
        self.typing = old.typing;
        // A level that is gone is left for the one around it.
        if within != Some(None) {
            self.within = within.flatten();
            self.came = came;
        }
        match on {
            Some(on) => {
                self.at = on;
                self.open = old.open;
                self.sent = old.sent;
                self.raw = old.raw;
                self.all = old.all;
                self.turned = old.turned.clone();
                self.focus.set(old.focus.get());
                self.scroll = Cell::new(old.scroll.get());
                self.begin.set(old.begin.get());
            }
            None => {
                let before = old.stops().iter().position(|row| *row == old.at);
                let rows = self.stops();
                let last = rows.len().saturating_sub(1);
                if let Some(row) = rows.get(before.unwrap_or(0).min(last)) {
                    self.at = *row;
                }
            }
        }
        self.first = Cell::new(old.first.get());
        self.settle();
    }

    /// Be on top of the pages with these titles, the lowest first.
    pub(crate) fn follow_on(&mut self, trail: Vec<String>) {
        self.trail = trail;
    }

    /// The titles that a page on top of this one starts its path with.
    pub(crate) fn trail(&self) -> Vec<String> {
        let own = std::iter::once(self.title.clone());
        self.trail.iter().cloned().chain(own).collect()
    }

    /// What answers for the rows.
    pub(crate) fn sheets(&self) -> BrowserSheets {
        self.sheets.clone()
    }

    fn row(&self, row: usize) -> Option<&BrowserRow> {
        self.page.rows.get(row)
    }

    fn rows(&self) -> impl Iterator<Item = (usize, &BrowserRow)> {
        self.page.rows.iter().enumerate()
    }

    fn view(&self) -> &sdk::BrowserView {
        &self.page.views[self.view.min(self.page.views.len() - 1)]
    }

    /// Whether the rows are the ones that say something.
    fn finding(&self) -> bool {
        !self.find.is_empty()
    }

    fn hit(&self, row: usize) -> bool {
        match &self.found {
            Some((_, hits)) if self.finding() => hits.get(row).copied().unwrap_or(false),
            _ => true,
        }
    }

    /// The rows that are opened to see `row`, the outermost first.
    fn above(&self, row: usize) -> Vec<usize> {
        let mut above = Vec::new();
        let mut at = self.row(row).and_then(|row| row.within);
        while let Some(within) = at.filter(|within| !above.contains(within)) {
            above.push(within);
            at = self.row(within).and_then(|row| row.within);
        }
        above.reverse();
        above
    }

    /// The levels that the person went into, the outermost first.
    fn levels(&self) -> Vec<usize> {
        let mut levels = match self.within {
            Some(within) => self.above(within),
            None => Vec::new(),
        };
        levels.extend(self.within);
        levels
    }

    /// Whether `view` lists `row` from where the person is.
    fn lists(&self, view: usize, row: usize) -> bool {
        let (Some(listed), Some(view_of)) = (self.row(row), self.page.views.get(view)) else {
            return false;
        };
        if !listed.views.contains(&view) {
            return false;
        }
        if listed.within == self.within {
            return true;
        }
        let deep = view_of.within || self.finding() || (view == self.view && self.sort.is_some());
        deep && listed.kind != BrowserRowKind::Whole
            && self
                .within
                .is_none_or(|within| self.above(row).contains(&within))
    }

    /// The rows the list has now, in order.
    fn visible(&self) -> Vec<usize> {
        let listed = |row: usize| self.lists(self.view, row) && self.hit(row);
        if let Some(column) = self.sort {
            let value = |row: usize| {
                let cells = &self.page.rows[row].cells;
                cells.get(column).and_then(|cell| cell.value)
            };
            let mut rows: Vec<(usize, u64)> = self
                .rows()
                .filter(|(at, row)| {
                    row.kind == BrowserRowKind::Item && !self.holds[*at] && listed(*at)
                })
                .filter_map(|(at, _)| Some((at, value(at)?)))
                .collect();
            rows.sort_by_key(|(_, value)| std::cmp::Reverse(*value));
            return rows.into_iter().map(|(at, _)| at).collect();
        }
        let mut heads = HashSet::new();
        let mut shown = vec![false; self.page.rows.len()];
        for (at, row) in self.rows() {
            shown[at] = listed(at);
            if !matches!(row.kind, BrowserRowKind::Head | BrowserRowKind::Label) && shown[at] {
                heads.extend(row.under);
            }
        }
        self.rows()
            .filter(|(at, row)| match row.kind {
                BrowserRowKind::Head => shown[*at] || heads.contains(at),
                BrowserRowKind::Label => heads.contains(at),
                _ => {
                    shown[*at]
                        && (self.finding()
                            || row.under.is_none_or(|under| !self.folded.contains(&under)))
                }
            })
            .map(|(at, _)| at)
            .collect()
    }

    /// The rows the person can be on.
    fn stops(&self) -> Vec<usize> {
        let mut rows = self.visible();
        rows.retain(|row| self.page.rows[*row].kind != BrowserRowKind::Label);
        rows
    }

    /// The row of the kind that opens and closes what is under it, for one of those.
    fn head(&self, row: &BrowserRow) -> Option<usize> {
        let head = |under: &usize| self.page.rows[*under].kind == BrowserRowKind::Head;
        row.under.filter(head)
    }

    /// How many rows `view` has.
    fn count(&self, view: usize) -> usize {
        self.rows()
            .filter(|(at, row)| {
                row.kind == BrowserRowKind::Item && self.lists(view, *at) && self.hit(*at)
            })
            .count()
    }

    /// What is shown of the row the person is on.
    fn sheet(&self) -> Sheet {
        match (self.sent, self.raw) {
            (None, Raw::No) if self.open && self.has(Sheet::Whole) => Sheet::Whole,
            (None, Raw::No) => Sheet::Details,
            (None, _) => Sheet::Records,
            (Some(sent), Raw::No) => sent.sheet(),
            (Some(_), _) => self.raw_sheet(),
        }
    }

    /// What `m` goes to: what was sent to the model, then to the reviewer, then the step.
    fn next_sent(&self) -> Option<Sent> {
        let all = [Sent::Model, Sent::Reviewer];
        let from = match self.sent {
            None => 0,
            Some(Sent::Model) => 1,
            Some(Sent::Reviewer) => 2,
        };
        all[from..]
            .iter()
            .copied()
            .find(|sent| self.has(sent.sheet()))
    }

    /// What `r` shows of what is on screen.
    fn raw_sheet(&self) -> Sheet {
        match self.sent {
            None => Sheet::Records,
            Some(Sent::Model) => Sheet::RequestBody,
            Some(Sent::Reviewer) => Sheet::ReviewBody,
        }
    }

    fn has(&self, sheet: Sheet) -> bool {
        self.row(self.at)
            .is_some_and(|row| row.sheets.contains(&sheet))
    }

    fn held(&self) -> Option<&Held> {
        let (at, sheet) = (self.at, self.sheet());
        self.held
            .iter()
            .find(|held| held.row == at && held.sheet == sheet)
    }

    fn read(&self) -> Option<&Read> {
        self.held().map(|held| &held.read)
    }

    /// Have `width` columns, which decides what `Enter` does and is taught to do. Says
    /// whether the rows have all of them.
    pub(crate) fn at_width(&self, width: u16) -> bool {
        let narrow = usize::from(width) < BESIDE || self.view().table.is_some();
        self.shape.set(Shape {
            narrow,
            ..self.shape.get()
        });
        narrow
    }

    /// The row the person is on.
    pub(crate) fn on(&self) -> Option<&BrowserRow> {
        self.row(self.at).filter(|_| !self.stops().is_empty())
    }

    /// What can be done now, those of the row first.
    pub(crate) fn actions(&self) -> Vec<&PageAction> {
        let row = self.on();
        let mut actions: Vec<&PageAction> = row.iter().flat_map(|row| &row.actions).collect();
        for action in &self.page.actions {
            let taken = |other: &&PageAction| action.key.is_some() && other.key == action.key;
            if !actions.iter().any(taken) {
                actions.push(action);
            }
        }
        actions
    }

    /// `action` done to the row the person is on.
    pub(crate) fn act_on(&self, action: &PageAction) -> PageAct {
        let row = self.row(self.at).filter(|row| !row.id.is_empty());
        let rows = row.map(|row| row.id.clone()).into_iter().collect();
        PageAct::new(&action.id, rows)
    }

    /// Whether a click may not do what this key does now.
    pub(crate) fn takes_key(&self, key: &str, verb: &str) -> bool {
        let actions = self.actions();
        let named = |action: &&&PageAction| {
            action.label == verb && action.key.map(key_name).as_deref() == Some(key)
        };
        actions.iter().find(named).is_some_and(|it| by_key(it))
    }

    /// Whether `action` says yes to something whose end is not on screen.
    pub(crate) fn is_unread(&self, action: &PageAction) -> bool {
        let shown = self.read().is_some() && self.laid.borrow().is_some();
        let beside = self.open || !self.shape.get().narrow;
        action.read_first && !(shown && beside && self.scroll.get() >= self.shape.get().furthest)
    }

    /// Have the action with this key done, if there is one.
    fn act(&mut self, key: PageKey) -> bool {
        let actions = self.actions();
        let action = actions.iter().find(|action| action.key == Some(key));
        if action.is_some_and(|action| self.is_unread(action)) {
            let page = self.shape.get().rows.saturating_sub(1).max(1);
            self.scroll_by(true, page);
            self.told = Some("Read it to the end first".to_owned());
            return true;
        }
        let act = action.map(|action| self.act_on(action));
        let does = act.is_some();
        self.act = act.or_else(|| self.act.take());
        does
    }

    /// What a click asks the command to do.
    pub(crate) fn take_act(&mut self) -> Option<PageAct> {
        self.act.take()
    }

    /// Whether what to find is being typed, so that letters are not keys.
    pub(crate) fn is_typing(&self) -> bool {
        self.typing
    }

    /// The cell of the screen the row starts at, while the rows are on it.
    pub(crate) fn beside(&self) -> Option<(u16, u16)> {
        let spots = self.spots.borrow();
        let mut spots = spots.iter();
        spots
            .find(|spot| spot.zone == Zone::Row(self.at))
            .map(|spot| (spot.from, spot.y))
    }

    /// Bring what is shown in line with what the rows are now, after anything changed.
    fn settle(&mut self) {
        let rows = self.stops();
        if !rows.contains(&self.at) {
            let item = |row: &&usize| self.page.rows[**row].kind == BrowserRowKind::Item;
            // What it is within, then what comes after it, then what came before.
            let above = self.above(self.at);
            let holder = above.iter().rev().find(|row| rows.contains(row));
            let next = rows.iter().filter(|row| **row > self.at).find(item);
            let near = holder.or(next);
            if let Some(row) = near.or(rows.iter().rev().find(item)).or(rows.last()) {
                self.at = *row;
                self.turned();
            }
        }
        if self.sent.is_some_and(|sent| !self.has(sent.sheet())) {
            self.sent = None;
            self.raw = Raw::No;
        }
        if self.sent.is_none() && !self.has(Sheet::Records) {
            self.raw = Raw::No;
        }
        self.laid.borrow_mut().take();
    }

    /// What is behind the row is another thing now.
    fn turned(&mut self) {
        self.scroll.set(self.start_of_sheet());
        self.focus.set(None);
        self.all = false;
        self.turned.clear();
        self.seek.set(self.finding());
        self.begin.set(!self.finding());
        self.laid.borrow_mut().take();
    }

    /// Where what is behind the row starts out: at its end while it grows.
    fn start_of_sheet(&self) -> usize {
        match self.row(self.at) {
            Some(row) if row.follow => usize::MAX,
            _ => 0,
        }
    }

    /// What has to be asked to show what the page is at.
    pub(crate) fn wants(&mut self) -> Vec<Ask> {
        let mut asks = Vec::new();
        let answered = self.found.as_ref().map(|(text, _)| text);
        if self.finding()
            && (answered != Some(&self.find) || self.stale_find)
            && self.asked_find.as_ref() != Some(&self.find)
        {
            self.asked_find = Some(self.find.clone());
            asks.push(Ask::Find(self.find.clone()));
        }
        let wanted = (self.at, self.sheet());
        let known = self.held().is_some_and(|held| !held.stale);
        if self.has(wanted.1) && !known && self.asked.insert(wanted) {
            asks.push(Ask::Sheet(wanted.0, wanted.1));
        }
        asks
    }

    /// Take an answer, and say what is to be asked because of it.
    pub(crate) fn got(&mut self, got: Got) -> Vec<Ask> {
        match got {
            Got::Sheet(row, sheet, parts) => {
                self.asked.remove(&(row, sheet));
                let same = |held: &Held| held.row == row && held.sheet == sheet;
                self.held.retain(|held| !same(held));
                if self.held.len() >= KEPT {
                    self.held.remove(0);
                }
                self.held.push(Held {
                    row,
                    sheet,
                    read: parts,
                    stale: false,
                });
                self.laid.borrow_mut().take();
            }
            Got::Found(text, rows) => {
                if text == self.find {
                    let mut hits = vec![false; self.page.rows.len()];
                    for row in rows {
                        if let Some(hit) = hits.get_mut(row) {
                            *hit = true;
                        }
                    }
                    self.found = Some((text, hits));
                    // What was found again does not move what is being read.
                    if !std::mem::take(&mut self.stale_find) {
                        self.seek.set(true);
                    }
                    self.settle();
                }
            }
            // The question has it.
            Got::Previewed(..) | Got::Copied(_) | Got::Unopened(_) => {}
        }
        self.wants()
    }

    /// Say `text` where the keys that led to it are taught.
    pub(crate) fn tell(&mut self, text: String) {
        self.told = Some(one_line(&text));
    }

    /// The command begins on `act`. What the page itself offers changes none of its rows.
    pub(crate) fn begin(&mut self, act: &PageAct) {
        let rows = self.page.rows.iter().filter(|row| {
            act.rows.contains(&row.id) && row.actions.iter().any(|action| action.id == act.action)
        });
        self.changes = rows.map(|row| row.id.clone()).collect();
        self.turn = None;
    }

    /// Turn the mark of the rows that the command changes, or stop with `None`.
    pub(crate) fn turn(&mut self, phase: Option<u8>) {
        self.turn = phase;
    }

    /// How far the mark of `row` has turned, while the command changes it.
    fn turning(&self, row: &BrowserRow) -> Option<u8> {
        self.turn.filter(|_| self.changes.contains(&row.id))
    }

    pub(crate) fn told(&self) -> Option<&str> {
        self.told.as_deref()
    }

    pub(crate) fn key(&mut self, keymap: &Keymap, key: KeyEvent) -> Control {
        self.told = None;
        self.act = None;
        let control = self.take(keymap, key);
        if let Some(act) = self.act.take() {
            return Control::Act(act);
        }
        match control {
            Control::Stay => match self.wants() {
                asks if asks.is_empty() => Control::Stay,
                asks => Control::Ask(asks),
            },
            other => other,
        }
    }

    fn take(&mut self, keymap: &Keymap, key: KeyEvent) -> Control {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let plain = !ctrl && !key.modifiers.contains(KeyModifiers::ALT);
        if key.code == KeyCode::Char('c') && ctrl {
            return Control::Close;
        }
        if self.typing && self.type_key(&key, plain) {
            return Control::Stay;
        }
        if let KeyCode::Char(ch) = key.code
            && let chord = match ctrl {
                true => PageKey::Ctrl(ch.to_ascii_lowercase()),
                false => PageKey::Letter(ch),
            }
            && (ctrl || plain)
            && !self.typing
            && self.act(chord)
        {
            return Control::Stay;
        }
        if let Some(scroll) = keymap.scroll(&key, Context::Transcript) {
            let shape = self.shape.get();
            let rows = match scroll.by {
                By::Line => 1,
                By::HalfPage => (shape.rows / 2).max(1),
                By::Page => shape.rows.saturating_sub(1).max(1),
                By::End => usize::MAX,
            };
            self.scroll_by(!scroll.up, rows);
            return Control::Stay;
        }
        match key.code {
            KeyCode::Esc => return self.back(),
            KeyCode::Up => self.move_by(false),
            KeyCode::Down => self.move_by(true),
            KeyCode::Home => self.end(false),
            KeyCode::End => self.end(true),
            KeyCode::Enter if plain => self.enter(),
            KeyCode::Tab | KeyCode::BackTab => {
                let back =
                    key.code == KeyCode::BackTab || key.modifiers.contains(KeyModifiers::SHIFT);
                match self.open {
                    true => self.next_target(!back),
                    false => self.next_view(!back),
                }
            }
            KeyCode::Left => self.sideways(false),
            KeyCode::Right => self.sideways(true),
            KeyCode::Char(ch) if plain => return self.letter(ch),
            _ => {}
        }
        Control::Stay
    }

    fn letter(&mut self, ch: char) -> Control {
        match ch {
            'j' => self.move_by(true),
            'k' => self.move_by(false),
            '/' => {
                self.typing = true;
                self.open = false;
                self.find.clear();
                self.settle();
            }
            'g' => {
                let level = self.row(self.at).and_then(|row| row.within);
                if level != self.within {
                    self.go_in(level, self.at);
                }
            }
            'm' if self.sent.is_some() || self.next_sent().is_some() => {
                self.sent = self.next_sent();
                self.raw = Raw::No;
                self.turned();
            }
            'e' if self.sent.is_some() && self.raw == Raw::No => {
                self.all = !self.all;
                self.turned.clear();
                self.focus.set(None);
                self.laid.borrow_mut().take();
            }
            'r' if self.raw != Raw::No || self.has(self.raw_sheet()) => {
                self.raw = match (self.sent, self.raw) {
                    (_, Raw::No) => Raw::Records,
                    (None, Raw::Records) => Raw::Lines,
                    _ => Raw::No,
                };
                self.turned();
            }
            'c' if self.can_copy() => {
                if let Some(text) = self.read().map(|read| lay::copied(&read.parts)) {
                    return Control::Copy(text);
                }
            }
            'o' => {
                let columns = &self.view().columns;
                let sorts: Vec<usize> = columns
                    .iter()
                    .copied()
                    .filter(|column| {
                        let column = self.page.columns.get(*column);
                        column.is_some_and(|column| column.sorted.is_some())
                    })
                    .collect();
                self.sort = match self.sort {
                    None => sorts.first().copied(),
                    Some(now) => sorts
                        .iter()
                        .position(|sort| *sort == now)
                        .and_then(|at| sorts.get(at + 1).copied()),
                };
                let rows = self.visible();
                if let Some(row) = rows.first().filter(|_| self.sort.is_some()) {
                    self.at = *row;
                    self.turned();
                }
                self.settle();
            }
            '[' => self.next_head(false),
            ']' => self.next_head(true),
            _ => {}
        }
        Control::Stay
    }

    /// Take a key while what to find is typed. `false` when it is not one of those.
    fn type_key(&mut self, key: &KeyEvent, plain: bool) -> bool {
        match key.code {
            KeyCode::Enter => self.typing = false,
            KeyCode::Esc => {
                self.typing = false;
                self.find.clear();
                self.settle();
            }
            KeyCode::Backspace => {
                self.find.pop();
                self.settle();
            }
            KeyCode::Char(ch) if plain => {
                self.find.push(ch);
                self.settle();
            }
            KeyCode::Up | KeyCode::Down => {
                self.typing = false;
                return false;
            }
            _ => return false,
        }
        true
    }

    /// Type what was pasted, when something is being typed.
    pub(crate) fn paste(&mut self, text: &str) -> Vec<Ask> {
        if self.typing {
            self.find.push_str(&one_line(text));
            self.settle();
        }
        self.wants()
    }

    fn select(&mut self, row: usize) {
        if self.at != row {
            self.at = row;
            self.turned();
            self.settle();
        }
    }

    /// Go one row up or down, or scroll what is open.
    fn move_by(&mut self, down: bool) {
        if self.open {
            if !self.next_entry(down) {
                self.scroll_by(down, 1);
            }
            return;
        }
        self.step(down, true);
    }

    /// Go to the row after or before this one, from one end to the other when `wrap`.
    fn step(&mut self, down: bool, wrap: bool) {
        let rows = self.stops();
        let Some(place) = rows.iter().position(|row| *row == self.at) else {
            return;
        };
        let next = match (down, wrap) {
            (true, true) => (place + 1) % rows.len(),
            (false, true) => (place + rows.len() - 1) % rows.len(),
            (true, false) => (place + 1).min(rows.len() - 1),
            (false, false) => place.saturating_sub(1),
        };
        self.select(rows[next]);
    }

    fn end(&mut self, down: bool) {
        if self.open {
            self.scroll_by(down, usize::MAX);
            return;
        }
        let rows = self.stops();
        if let Some(row) = if down { rows.last() } else { rows.first() } {
            self.select(*row);
        }
    }

    /// Scroll what is behind the row, or the rows where that is not on the screen.
    fn scroll_by(&mut self, down: bool, lines: usize) {
        let shape = self.shape.get();
        if shape.narrow && !self.open {
            let rows = self.stops();
            let Some(place) = rows.iter().position(|row| *row == self.at) else {
                return;
            };
            let next = match down {
                true => place.saturating_add(lines).min(rows.len() - 1),
                false => place.saturating_sub(lines),
            };
            self.select(rows[next]);
            return;
        }
        let now = self.scroll.get().min(shape.furthest);
        let follows = self.row(self.at).is_some_and(|row| row.follow);
        self.scroll.set(match down {
            // The end is wherever that is by then.
            true if follows && now.saturating_add(lines) >= shape.furthest => usize::MAX,
            true => now.saturating_add(lines).min(shape.furthest),
            false => now.saturating_sub(lines),
        });
    }

    /// Move for a notch of the wheel at a cell of the screen.
    pub(crate) fn wheel(&mut self, down: bool, lines: usize, x: u16, y: u16) -> Vec<Ask> {
        let behind = matches!(self.under(x, y), Some(Zone::Behind | Zone::Target(_)));
        match self.open || behind {
            true => self.scroll_by(down, lines),
            false => self.step(down, false),
        }
        self.wants()
    }

    fn under(&self, x: u16, y: u16) -> Option<Zone> {
        let spots = self.spots.borrow();
        let mut under = spots
            .iter()
            .filter(|spot| spot.y == y && (spot.from..spot.to).contains(&x));
        under.next().map(|spot| spot.zone.clone())
    }

    /// Take a click at a cell of the screen.
    pub(crate) fn click(&mut self, x: u16, y: u16) -> Vec<Ask> {
        self.told = None;
        match self.under(x, y) {
            // A click on the row the person is on is what `Enter` is.
            Some(Zone::Row(row)) if row == self.at => {
                let does = !self.open && !self.goes_in() && !self.opens();
                let enter = |action: &&PageAction| action.key == Some(PageKey::Enter);
                match self.actions().into_iter().find(enter) {
                    Some(action) if does && by_key(action) => {
                        self.told = Some(format!("Press Enter to {}", action.label.to_lowercase()));
                    }
                    _ => self.enter(),
                }
            }
            Some(Zone::Row(row)) => self.select(row),
            Some(Zone::View(view)) => {
                self.view = view;
                self.sort = None;
                self.settle();
            }
            Some(Zone::Path(row)) => {
                let level = self.row(row).and_then(|row| row.within);
                self.sent = None;
                self.raw = Raw::No;
                self.open = self.open && self.at == row;
                self.leave_to(level);
                self.reveal(row);
            }
            Some(Zone::List) => {
                self.sent = None;
                self.raw = Raw::No;
                self.open = false;
                self.turned();
            }
            Some(Zone::Target(target)) => self.follow(target),
            Some(Zone::Behind) | None => {}
        }
        self.wants()
    }

    /// Open the row, or go into what is within it.
    fn enter(&mut self) {
        if self.open {
            match self.focus.get() {
                Some(target) => self.follow(target),
                None => drop(self.act(PageKey::Enter)),
            }
        } else if self.goes_in() {
            let within = |head: bool| {
                self.rows().find(|(_, row)| {
                    row.within == Some(self.at)
                        && row.kind != BrowserRowKind::Label
                        && (row.kind == BrowserRowKind::Head) == head
                })
            };
            if let Some((first, _)) = within(false).or_else(|| within(true)) {
                self.go_in(Some(self.at), first);
            }
        } else if self.opens() {
            self.open = true;
            self.turn_whole();
        } else {
            self.act(PageKey::Enter);
        }
    }

    fn goes_in(&self) -> bool {
        self.holds.get(self.at).copied().unwrap_or(false)
    }

    /// Whether `Enter` gives what is behind the row the whole page. What it does to the
    /// row comes first, but not before the person has seen what that is.
    fn opens(&self) -> bool {
        let does = self
            .actions()
            .iter()
            .any(|action| action.key == Some(PageKey::Enter));
        let row = self.row(self.at).filter(|_| !self.open);
        row.is_some_and(|row| !row.sheets.is_empty()) && (self.shape.get().narrow || !does)
    }

    /// The row has the whole page now, or no longer does.
    fn turn_whole(&mut self) {
        match self.has(Sheet::Whole) {
            true => self.turned(),
            false => drop(self.laid.borrow_mut().take()),
        }
    }

    /// Look at the rows within `level`, on `row`.
    fn go_in(&mut self, level: Option<usize>, row: usize) {
        self.came.push(Place {
            within: self.within,
            at: self.at,
            view: self.view,
            find: std::mem::take(&mut self.find),
            sort: self.sort.take(),
        });
        self.within = level;
        self.view = 0;
        self.open = false;
        self.at = row;
        self.turned();
        self.reveal(row);
    }

    /// Go back to where the person was, or to the row that this level is within.
    fn go_out(&mut self) {
        let place = self.came.pop().or_else(|| {
            let at = self.within?;
            Some(Place {
                within: self.row(at)?.within,
                at,
                view: 0,
                find: String::new(),
                sort: None,
            })
        });
        let Some(place) = place else {
            return;
        };
        self.within = place.within;
        self.at = place.at;
        self.view = place.view;
        self.find = place.find;
        self.sort = place.sort;
        self.turned();
        self.settle();
    }

    /// Go out until the rows are the ones within `level`, or into it.
    fn leave_to(&mut self, level: Option<usize>) {
        while self.within != level && !self.came.is_empty() {
            self.go_out();
        }
        self.within = level;
    }

    /// Be on `row` in a list that has it.
    fn reveal(&mut self, row: usize) {
        self.at = row;
        self.turned();
        if !self.visible().contains(&row) {
            self.view = 0;
            self.sort = None;
            self.find.clear();
            let under = self.row(row).and_then(|row| row.under);
            if let Some(under) = under {
                self.folded.remove(&under);
            }
        }
        self.settle();
    }

    /// Whether what is on the screen is something as it is stored.
    fn can_copy(&self) -> bool {
        let is_file = |part: &PagePart| matches!(part, PagePart::Source { .. });
        self.raw != Raw::No
            || self
                .read()
                .is_some_and(|read| read.parts.iter().any(is_file))
    }

    fn back(&mut self) -> Control {
        if self.open && self.page.open && self.stops().len() == 1 {
            return Control::Close;
        }
        if self.open {
            self.open = false;
            self.focus.set(None);
            self.turn_whole();
        } else if self.sent.is_some() || self.raw != Raw::No {
            self.sent = None;
            self.raw = Raw::No;
            self.turned();
        } else if self.finding() {
            self.find.clear();
        } else if self.within.is_some() {
            self.go_out();
        } else {
            return Control::Close;
        }
        self.settle();
        Control::Stay
    }

    fn next_view(&mut self, on: bool) {
        let views = self.page.views.len();
        self.view = match on {
            true => (self.view + 1) % views,
            false => (self.view + views - 1) % views,
        };
        self.sort = None;
        self.settle();
    }

    fn next_head(&mut self, on: bool) {
        let rows = self.visible();
        let mut heads = rows
            .into_iter()
            .filter(|row| self.page.rows[*row].kind == BrowserRowKind::Head);
        let next = match on {
            true => heads.find(|head| *head > self.at),
            false => heads.take_while(|head| *head < self.at).last(),
        };
        if let Some(next) = next {
            self.select(next);
        }
    }

    /// To the row before or after when one is open. In the list, open or close the rows
    /// under a head.
    fn sideways(&mut self, on: bool) {
        if self.open {
            self.step(on, false);
            return;
        }
        let Some(row) = self.row(self.at) else {
            return;
        };
        let head = match row.kind {
            BrowserRowKind::Head => Some(self.at),
            _ => self.head(row),
        };
        let Some(head) = head else {
            return;
        };
        match on {
            true => {
                self.folded.remove(&head);
            }
            false => {
                self.folded.insert(head);
                self.select(head);
            }
        }
        self.settle();
    }

    /// Go to the entry after or before the one the person is on, unless there is none that way
    /// or the one they are on is out of sight there. They then read on.
    fn next_entry(&mut self, on: bool) -> bool {
        let shape = self.shape.get();
        let first = self.scroll.get().min(shape.furthest);
        let (next, line) = {
            let laid = self.laid.borrow();
            let Some((_, layout)) = &*laid else {
                return false;
            };
            let entries = layout.targets.iter().enumerate();
            let entries = entries.filter(|(_, target)| matches!(target.act, Act::Tell(..)));
            let entries: Vec<(usize, usize)> =
                entries.map(|(at, target)| (at, target.line)).collect();
            let place = entries
                .iter()
                .position(|(at, _)| Some(*at) == self.focus.get());
            let next = match (place, on) {
                (Some(place), true) if entries[place].1 < first + shape.rows => place + 1,
                (Some(place), false) if place > 0 && entries[place].1 >= first => place - 1,
                (None, true) => 0,
                _ => return false,
            };
            match entries.get(next) {
                Some(entry) => *entry,
                None => return false,
            }
        };
        self.focus.set(Some(next));
        self.reveal_line(line);
        true
    }

    /// What taking the entry that the person is on does.
    fn takes(&self) -> Option<String> {
        let laid = self.laid.borrow();
        let (_, layout) = laid.as_ref()?;
        match &layout.targets.get(self.focus.get()?)?.act {
            Act::Tell(_, label) => Some(label.clone()),
            _ => None,
        }
    }

    fn has_entries(&self) -> bool {
        let laid = self.laid.borrow();
        let mut targets = laid.iter().flat_map(|(_, layout)| &layout.targets);
        targets.any(|target| matches!(target.act, Act::Tell(..)))
    }

    /// The next thing that `Enter` takes in what is open, and into view.
    fn next_target(&mut self, on: bool) {
        let shape = self.shape.get();
        let laid = self.laid.borrow();
        let Some((_, layout)) = &*laid else {
            return;
        };
        let count = layout.targets.len();
        if count == 0 {
            return;
        }
        let next = match (self.focus.get(), on) {
            (Some(now), true) => (now + 1) % count,
            (Some(now), false) => (now + count - 1) % count,
            // The first one on the screen, or below it.
            (None, true) => {
                let from = self.scroll.get().min(shape.furthest);
                let below = layout.targets.iter().position(|target| target.line >= from);
                below.unwrap_or(0)
            }
            (None, false) => count - 1,
        };
        let line = layout.targets[next].line;
        drop(laid);
        self.focus.set(Some(next));
        self.reveal_line(line);
    }

    /// Scroll what is open until `line` of it is on the screen.
    fn reveal_line(&self, line: usize) {
        let shape = self.shape.get();
        let first = self.scroll.get().min(shape.furthest);
        if line < first {
            self.scroll.set(line);
        } else if line >= first + shape.rows {
            self.scroll.set(line + 1 - shape.rows);
        }
    }

    /// Do what the target `target` of what is behind the row does.
    fn follow(&mut self, target: usize) {
        let act = {
            let laid = self.laid.borrow();
            let targets = laid.as_ref().map(|(_, layout)| &layout.targets);
            targets
                .and_then(|targets| targets.get(target))
                .map(|target| target.act.clone())
        };
        match act {
            Some(Act::Turn(path)) => {
                if !self.turned.remove(&path) {
                    self.turned.insert(path);
                }
                self.laid.borrow_mut().take();
            }
            Some(Act::Tell(act, _)) => {
                self.focus.set(Some(target));
                self.act = Some(act);
            }
            Some(Act::Into) => {
                let level = self.row(self.at).and_then(|row| row.within);
                self.go_in(level, self.at);
            }
            Some(Act::Go(row, sheet)) => {
                (self.sent, self.raw) = match sheet {
                    Some(Sheet::Request) => (Some(Sent::Model), Raw::No),
                    Some(Sheet::RequestBody) => (Some(Sent::Model), Raw::Records),
                    Some(Sheet::Review) => (Some(Sent::Reviewer), Raw::No),
                    Some(Sheet::ReviewBody) => (Some(Sent::Reviewer), Raw::Records),
                    Some(Sheet::Records) => (None, Raw::Records),
                    _ => (None, Raw::No),
                };
                match row {
                    Some(row) if row < self.page.rows.len() => self.go_to(row),
                    _ => {
                        self.turned();
                        self.settle();
                    }
                }
            }
            None => {}
        }
    }

    fn go_to(&mut self, row: usize) {
        let level = self.page.rows[row].within;
        if level != self.within && !self.lists(self.view, row) {
            let open = self.open;
            if self.came.iter().any(|place| place.within == level) {
                self.leave_to(level);
            } else {
                self.go_in(level, row);
            }
            self.open = open;
        }
        self.reveal(row);
    }

    /// Whether a row too narrow for every key still has this one: a person who does not know
    /// it cannot get further, or back.
    pub(crate) fn keeps(key: &str) -> bool {
        matches!(key, "Enter" | "Tab" | "/" | "Esc")
    }

    /// The keys worth teaching now, the most useful first, with what each does.
    pub(crate) fn hints(&self) -> Vec<(String, String)> {
        let hint = |key: &str, verb: &str| (key.to_owned(), verb.to_owned());
        if self.typing {
            return vec![hint("Enter", "Keep"), hint("Esc", "Clear")];
        }
        let raw = match (self.sent, self.raw) {
            (Some(Sent::Model), Raw::No) => "Exact body",
            (Some(Sent::Reviewer), Raw::No) => "As kept",
            (None, Raw::No) => "Records",
            (None, Raw::Records) => "Exact lines",
            _ => "Readable",
        };
        let mut hints = Vec::new();
        let takes = self.takes().filter(|_| self.open);
        if self.open {
            let entries = self.has_entries();
            hints.push(hint("↑↓", if entries { "Choose" } else { "Scroll" }));
            if self.stops().len() > 1 {
                hints.push(hint("←→", "Step"));
            }
        } else {
            hints.push(hint("↑↓", "Move"));
        }
        let actions = self.actions();
        let enter = actions
            .iter()
            .find(|action| action.key == Some(PageKey::Enter));
        if let Some(takes) = takes {
            hints.push(hint("Enter", &takes));
        } else if !self.open && self.goes_in() {
            hints.push(hint("Enter", "Go in"));
        } else if self.opens() {
            hints.push(hint("Enter", "Open"));
        } else if let Some(enter) = enter {
            hints.push(hint("Enter", &enter.label));
        }
        let keyed = |action: &&&PageAction| !matches!(action.key, None | Some(PageKey::Enter));
        for action in actions.iter().filter(keyed).take(TAUGHT) {
            let key = action.key.map(key_name).unwrap_or_default();
            hints.push(hint(&key, &action.label));
        }
        if actions.iter().filter(keyed).count() > TAUGHT
            || actions.iter().any(|action| action.key.is_none())
        {
            hints.push(hint(&key_name(PageKey::Ctrl('k')), "More"));
        }
        if !self.open {
            if self.page.views.len() > 1 {
                hints.push(hint("Tab", "View"));
            }
            hints.push(hint("/", "Find"));
        }
        if self.can_copy() {
            hints.push(hint("c", "Copy"));
        }
        match (self.sent, self.next_sent()) {
            (None, None) => {}
            (Some(_), None) => hints.push(hint("m", "Step")),
            (Some(_), Some(_)) => hints.push(hint("m", "Sent to reviewer")),
            (None, Some(_)) => hints.push(hint("m", "Sent")),
        }
        if let (Some(sent), Raw::No) = (self.sent, self.raw) {
            hints.push(match (self.all, sent) {
                (false, _) => hint("e", "Expand"),
                (true, Sent::Model) => hint("e", "Only new"),
                (true, Sent::Reviewer) => hint("e", "Fold"),
            });
        }
        if self.raw != Raw::No || self.has(self.raw_sheet()) {
            hints.push(hint("r", raw));
        }
        if self.sorts() && !self.open {
            hints.push(hint("o", "Sort"));
        }
        let level = self.row(self.at).and_then(|row| row.within);
        if level != self.within {
            hints.push(hint("g", "Go in"));
        }
        let back = self.open
            || self.sent.is_some()
            || self.raw != Raw::No
            || self.finding()
            || self.within.is_some()
            // There is a page under this one.
            || !self.trail.is_empty();
        hints.push(hint("Esc", if back { "Back" } else { "Close" }));
        hints
    }

    fn sorts(&self) -> bool {
        self.view().columns.iter().any(|column| {
            let column = self.page.columns.get(*column);
            column.is_some_and(|column| column.sorted.is_some())
        })
    }
}

/// Everything a row says with what a terminal would act on spelled out, on one line.
fn spell_row(row: &mut BrowserRow) {
    row.actions.iter_mut().for_each(spell_action);
    let some = |text: &mut Option<String>| *text = text.as_deref().map(one_line);
    row.text = one_line(&row.text);
    row.at = one_line(&row.at);
    some(&mut row.other);
    some(&mut row.name);
    some(&mut row.title);
    let cells = row.cells.iter_mut().chain(&mut row.facts);
    for cell in cells.chain(std::iter::once(&mut row.mark)) {
        cell.text = one_line(&cell.text);
    }
}

/// An action as it is shown, without a key that is the surface's own.
pub(crate) fn spell_action(action: &mut PageAction) {
    action.label = one_line(&action.label);
    if let Some(PageKey::Ctrl(ch)) = &mut action.key {
        *ch = ch.to_ascii_lowercase();
    }
    let own = match action.key {
        Some(PageKey::Letter(ch)) => matches!(ch, 'j' | 'k' | 'g' | '/'),
        Some(PageKey::Ctrl(ch)) => matches!(ch, 'c' | 'k'),
        _ => false,
    };
    if own {
        action.key = None;
    }
}

/// Whether `action` is done by its key alone.
pub(crate) fn by_key(action: &PageAction) -> bool {
    action.key_only || action.read_first
}

/// `key` as the keys of the page are taught.
pub(crate) fn key_name(key: PageKey) -> String {
    match key {
        PageKey::Enter => "Enter".to_owned(),
        PageKey::Letter(' ') => "Space".to_owned(),
        PageKey::Letter(ch) => ch.to_string(),
        PageKey::Ctrl(ch) => Key::ctrl(ch.to_ascii_lowercase()).spelled(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests;
