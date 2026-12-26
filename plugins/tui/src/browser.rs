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
use std::collections::HashSet;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use servo_agent_sdk as sdk;
use servo_agent_sdk::{BrowserRow, BrowserRowKind, BrowserSheets, PagePart, Sheet};

use crate::keymap::{By, Context, Keymap};
use crate::pager::{Control, one_line};

mod draw;
mod lay;

pub(crate) use draw::draw;
use lay::{Act, Layout};

/// The fewest columns the rows and what is behind one stand beside each other in.
const BESIDE: usize = 110;

/// The answers that are kept. Going up and down a list shows what was just read at once.
const KEPT: usize = 64;

/// What the page has to be told before it can show what it is at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Ask {
    /// What a sheet of a row says.
    Sheet(usize, Sheet),
    /// The rows that say this.
    Find(String),
}

/// The answer to an [`Ask`].
#[derive(Debug)]
pub(crate) enum Got {
    Sheet(usize, Sheet, Vec<PagePart>),
    Found(String, Vec<usize>),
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
    focus: Option<usize>,
    scroll: Cell<usize>,
    /// Whether the next frame scrolls to the first place that says `find`.
    seek: Cell<bool>,
    /// What came of the last key that did something out of sight.
    told: Option<String>,

    held: Vec<(usize, Sheet, Vec<PagePart>)>,
    asked: HashSet<(usize, Sheet)>,
    asked_find: Option<String>,

    first: Cell<usize>,
    shape: Cell<Shape>,
    spots: RefCell<Vec<Spot>>,
    laid: RefCell<Option<(usize, Layout)>>,
}

impl Browser {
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
        let mut browser = Self {
            title,
            within: page.rows.get(at).and_then(|row| row.within),
            page,
            holds,
            sheets,
            view: 0,
            at,
            came: Vec::new(),
            sort: None,
            folded: HashSet::new(),
            find: String::new(),
            typing: false,
            found: None,
            open: false,
            sent: None,
            raw: Raw::No,
            all: false,
            turned: HashSet::new(),
            focus: None,
            scroll: Cell::new(0),
            seek: Cell::new(false),
            told: None,
            held: Vec::new(),
            asked: HashSet::new(),
            asked_find: None,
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
        browser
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

    /// Whether the line of the views has something to say. One view with no name has not,
    /// until something is looked for.
    fn names_views(&self) -> bool {
        self.typing || self.finding() || self.page.views.iter().any(|view| !view.name.is_empty())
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
            if row.kind != BrowserRowKind::Head && shown[at] {
                heads.extend(row.under);
            }
        }
        self.rows()
            .filter(|(at, row)| match row.kind {
                BrowserRowKind::Head => shown[*at] || heads.contains(at),
                _ => {
                    shown[*at]
                        && (self.finding()
                            || row.under.is_none_or(|under| !self.folded.contains(&under)))
                }
            })
            .map(|(at, _)| at)
            .collect()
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
            (None, Raw::No) => Sheet::Details,
            (None, _) => Sheet::Records,
            (Some(sent), Raw::No) => sent.sheet(),
            (Some(Sent::Model), _) => Sheet::RequestBody,
            (Some(Sent::Reviewer), _) => Sheet::ReviewBody,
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

    fn has(&self, sheet: Sheet) -> bool {
        self.row(self.at)
            .is_some_and(|row| row.sheets.contains(&sheet))
    }

    fn parts(&self) -> Option<&[PagePart]> {
        let (at, sheet) = (self.at, self.sheet());
        let held = self
            .held
            .iter()
            .find(|(row, of, _)| *row == at && *of == sheet)?;
        Some(&held.2)
    }

    /// Bring what is shown in line with what the rows are now, after anything changed.
    fn settle(&mut self) {
        let rows = self.visible();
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
        self.scroll.set(0);
        self.focus = None;
        self.all = false;
        self.turned.clear();
        self.seek.set(self.finding());
        self.laid.borrow_mut().take();
    }

    /// What has to be asked to show what the page is at.
    pub(crate) fn wants(&mut self) -> Vec<Ask> {
        let mut asks = Vec::new();
        let answered = self.found.as_ref().map(|(text, _)| text);
        if self.finding()
            && answered != Some(&self.find)
            && self.asked_find.as_ref() != Some(&self.find)
        {
            self.asked_find = Some(self.find.clone());
            asks.push(Ask::Find(self.find.clone()));
        }
        let wanted = (self.at, self.sheet());
        if !self.page.rows.is_empty() && self.parts().is_none() && self.asked.insert(wanted) {
            asks.push(Ask::Sheet(wanted.0, wanted.1));
        }
        asks
    }

    /// Take an answer, and say what is to be asked because of it.
    pub(crate) fn got(&mut self, got: Got) -> Vec<Ask> {
        match got {
            Got::Sheet(row, sheet, parts) => {
                self.asked.remove(&(row, sheet));
                if self.held.len() >= KEPT {
                    self.held.remove(0);
                }
                let parts = parts.into_iter().map(lay::spelled).collect();
                self.held.push((row, sheet, parts));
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
                    self.seek.set(true);
                    self.settle();
                }
            }
        }
        self.wants()
    }

    /// Say `text` where the keys that led to it are taught.
    pub(crate) fn tell(&mut self, text: String) {
        self.told = Some(one_line(&text));
    }

    pub(crate) fn told(&self) -> Option<&str> {
        self.told.as_deref()
    }

    pub(crate) fn key(&mut self, keymap: &Keymap, key: KeyEvent) -> Control {
        self.told = None;
        let control = self.take(keymap, key);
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
                self.focus = None;
                self.laid.borrow_mut().take();
            }
            'r' if self.sent.is_some() || self.has(Sheet::Records) => {
                self.raw = match (self.sent, self.raw) {
                    (_, Raw::No) => Raw::Records,
                    (None, Raw::Records) => Raw::Lines,
                    _ => Raw::No,
                };
                self.turned();
            }
            'c' if self.raw != Raw::No => {
                if let Some(text) = self.parts().map(lay::copied) {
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
            self.scroll_by(down, 1);
            return;
        }
        self.step(down, true);
    }

    /// Go to the row after or before this one, from one end to the other when `wrap`.
    fn step(&mut self, down: bool, wrap: bool) {
        let rows = self.visible();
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
        let rows = self.visible();
        if let Some(row) = if down { rows.last() } else { rows.first() } {
            self.select(*row);
        }
    }

    /// Scroll what is behind the row, or the rows where that is not on the screen.
    fn scroll_by(&mut self, down: bool, lines: usize) {
        let shape = self.shape.get();
        if shape.narrow && !self.open {
            let rows = self.visible();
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
        self.scroll.set(match down {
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
            Some(Zone::Row(row)) if row == self.at => self.enter(),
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
            Some(Zone::Target(target)) => self.follow(target),
            Some(Zone::Behind) | None => {}
        }
        self.wants()
    }

    /// Open the row, or go into what is within it.
    fn enter(&mut self) {
        if self.open {
            if let Some(target) = self.focus {
                self.follow(target);
            }
        } else if self.holds.get(self.at).copied().unwrap_or(false) {
            let within = |head: bool| {
                self.rows().find(|(_, row)| {
                    row.within == Some(self.at) && (row.kind == BrowserRowKind::Head) == head
                })
            };
            if let Some((first, _)) = within(false).or_else(|| within(true)) {
                self.go_in(Some(self.at), first);
            }
        } else if self.row(self.at).is_some() {
            self.open = true;
            self.laid.borrow_mut().take();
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

    fn back(&mut self) -> Control {
        if self.open {
            self.open = false;
            self.focus = None;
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
            _ => row.under,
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
        let next = match (self.focus, on) {
            (Some(now), true) => (now + 1) % count,
            (Some(now), false) => (now + count - 1) % count,
            // The first one on the screen, or below it.
            (None, true) => {
                let from = self.scroll.get();
                let below = layout.targets.iter().position(|target| target.line >= from);
                below.unwrap_or(0)
            }
            (None, false) => count - 1,
        };
        let line = layout.targets[next].line;
        self.focus = Some(next);
        let first = self.scroll.get();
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
    pub(crate) fn hints(&self) -> Vec<(&'static str, &'static str)> {
        if self.typing {
            return vec![("Enter", "Keep"), ("Esc", "Clear")];
        }
        let raw = match (self.sent, self.raw) {
            (Some(Sent::Model), Raw::No) => "Exact body",
            (Some(Sent::Reviewer), Raw::No) => "As kept",
            (None, Raw::No) => "Records",
            (None, Raw::Records) => "Exact lines",
            _ => "Readable",
        };
        let mut hints = Vec::new();
        if self.open {
            hints.push(("↑↓", "Scroll"));
            hints.push(("←→", "Step"));
        } else {
            hints.push(("↑↓", "Move"));
            hints.push(match self.holds.get(self.at) {
                Some(true) => ("Enter", "Go in"),
                _ => ("Enter", "Open"),
            });
            if self.page.views.len() > 1 {
                hints.push(("Tab", "View"));
            }
            hints.push(("/", "Find"));
        }
        if self.raw != Raw::No {
            hints.push(("c", "Copy"));
        }
        match (self.sent, self.next_sent()) {
            (None, None) => {}
            (Some(_), None) => hints.push(("m", "Step")),
            (Some(_), Some(_)) => hints.push(("m", "Sent to reviewer")),
            (None, Some(_)) => hints.push(("m", "Sent")),
        }
        if let (Some(sent), Raw::No) = (self.sent, self.raw) {
            hints.push(match (self.all, sent) {
                (false, _) => ("e", "Expand"),
                (true, Sent::Model) => ("e", "Only new"),
                (true, Sent::Reviewer) => ("e", "Fold"),
            });
        }
        if self.sent.is_some() || self.has(Sheet::Records) {
            hints.push(("r", raw));
        }
        if self.sorts() && !self.open {
            hints.push(("o", "Sort"));
        }
        let level = self.row(self.at).and_then(|row| row.within);
        if level != self.within {
            hints.push(("g", "Go in"));
        }
        let back = self.open
            || self.sent.is_some()
            || self.raw != Raw::No
            || self.finding()
            || self.within.is_some();
        hints.push(("Esc", if back { "Back" } else { "Close" }));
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

#[cfg(test)]
mod tests;
