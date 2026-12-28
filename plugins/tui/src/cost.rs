//! The `/cost` screen: what the session and its agents spent, and what limits that.
//!
//! The first level is a list, by agent, by message, or by model, with the details of the
//! row under the cursor beside it where the terminal has the room. Where it has not, Enter
//! shows them. It is told again while it is open what was spent.
//!
//! As with `/diff` the surface's loop goes on behind it: [`Screen`] is what is drawn and
//! what a key does to it, and [`Watch`] is what the loop waits on for it.

mod draw;
mod sum;

use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use crossterm::event::{KeyEvent, MouseEvent};
use futures::future::BoxFuture;
use servo_agent_sdk::{ModelNames, MsgId, Result, SessionHandle, SessionId, SpendingReport};

use crate::app::{App, notch, plain};
use crate::clicks::{Clicked, Clicks, Zone};
use crate::keymap::{Context, KeyAction, Keymap, Scroll};
use crate::list;

pub(crate) use draw::{PRICING, draw, one_line, tokens};
pub(crate) use sum::money;

/// The rows a notch of the wheel moves by.
const NOTCH: usize = 3;

/// How long after an answer it is asked again what was spent.
const AGAIN: Duration = Duration::from_secs(1);

/// What a keypress did to the screen.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Stay,
    Close,
    /// Show the cost of this in `/inspect`, which is what its command is given.
    Inspect(String),
}

/// What has the keyboard, for the keys the status row teaches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Mode {
    /// What Enter does to the row under the cursor.
    pub(crate) on: Option<&'static str>,
    /// Whether the details have the whole screen.
    pub(crate) open: bool,
}

/// What the rows are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum View {
    Agents,
    Messages,
    Models,
}

const VIEWS: [View; 3] = [View::Agents, View::Messages, View::Models];

impl View {
    fn name(self) -> &'static str {
        match self {
            Self::Agents => "By agent",
            Self::Messages => "By message",
            Self::Models => "By model",
        }
    }
}

/// What a row of the list is.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Place {
    Everything,
    Session(SessionId),
    /// A message, or what was asked before the first one.
    Message(Option<MsgId>),
    Model(String),
}

/// The `/cost` screen.
pub(crate) struct Screen {
    id: u64,
    /// `None` until the session has said. `None` inside when nothing keeps count.
    report: Option<std::result::Result<Option<SpendingReport>, String>>,
    names: ModelNames,
    view: View,
    at: Place,
    /// Whether the details have the whole screen, which they only do where there is no room
    /// beside the list.
    open: bool,
    notice: Option<(String, bool)>,
    /// The first row of the list that was drawn, and how far the details are scrolled.
    first: Cell<usize>,
    beside: Cell<usize>,
    /// The rows that the last draw had for the list and for the details, and the column
    /// the details start at, which is zero with none beside the list.
    room: Cell<usize>,
    room_beside: Cell<usize>,
    split: Cell<u16>,
    clicks: Clicks<Zone>,
}

impl Screen {
    /// The screen, which calls the models by `names`.
    pub(crate) fn new(names: ModelNames) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            names,
            report: None,
            view: View::Agents,
            at: Place::Everything,
            open: false,
            notice: None,
            first: Cell::new(0),
            beside: Cell::new(0),
            room: Cell::new(1),
            room_beside: Cell::new(1),
            split: Cell::new(0),
            clicks: Clicks::default(),
        }
    }

    /// The screen, by model with the cursor on `model` when one is given.
    pub(crate) fn on(names: ModelNames, model: Option<String>) -> Self {
        let mut screen = Self::new(names);
        if let Some(model) = model {
            screen.view = View::Models;
            screen.at = Place::Model(model);
        }
        screen
    }

    fn report(&self) -> Option<&SpendingReport> {
        self.report.as_ref()?.as_ref().ok()?.as_ref()
    }

    /// Put the details beside the list where a terminal of `width` columns has the room.
    /// It is called before anything of a frame is drawn, since what the keys do goes by it.
    pub(crate) fn sized(&self, width: u16) {
        let split = match width >= draw::ROOM && self.report().is_some() {
            true => draw::list_width(width) + 2,
            false => 0,
        };
        self.split.set(split);
    }

    /// Whether the details are beside the list.
    fn wide(&self) -> bool {
        self.split.get() > 0
    }

    /// Whether the details are over the list, which a terminal that was made wider ends.
    fn over_the_list(&self) -> bool {
        self.open && !self.wide()
    }

    pub(crate) fn mode(&self) -> Mode {
        let inspect = self.inspected().map(|_| "Steps in /inspect");
        Mode {
            on: match self.report() {
                Some(_) if !self.wide() && !self.open => Some("Details"),
                Some(_) => inspect,
                None => None,
            },
            open: self.over_the_list(),
        }
    }

    /// Everything the cursor can be on.
    fn places(&self) -> Vec<Place> {
        let Some(report) = self.report() else {
            return Vec::new();
        };
        let mut places = vec![Place::Everything];
        match self.view {
            View::Agents => places.extend(
                report
                    .sessions
                    .iter()
                    .map(|session| Place::Session(session.id.clone())),
            ),
            View::Messages => {
                if report.entries.iter().any(|entry| entry.message.is_none()) {
                    places.push(Place::Message(None));
                }
                places.extend(
                    report
                        .messages
                        .iter()
                        .map(|message| Place::Message(Some(message.id.clone()))),
                );
            }
            View::Models => places.extend(sum::models(report).into_iter().map(Place::Model)),
        }
        places
    }

    /// What the cursor is on: where it was put, and the first row when that is gone.
    fn picked(&self) -> Place {
        match self.places().contains(&self.at) {
            true => self.at.clone(),
            false => Place::Everything,
        }
    }

    /// What `/inspect` is asked for to show the steps of the row, when it can.
    fn inspected(&self) -> Option<String> {
        let top = self.report()?.sessions.first()?;
        Some(match self.picked() {
            Place::Everything if self.view == View::Models => return None,
            Place::Everything => "cost".to_owned(),
            Place::Session(id) if id == top.id => "cost".to_owned(),
            Place::Session(id) => format!("cost {id}"),
            Place::Message(id) => format!("cost {}", id?),
            Place::Model(_) => return None,
        })
    }

    pub(crate) fn key(&mut self, keymap: &Keymap, key: &KeyEvent) -> Outcome {
        self.notice = None;
        if let Some(scroll) = keymap.scroll(key, Context::Cost) {
            self.scroll(scroll);
            return Outcome::Stay;
        }
        match keymap.cost(key) {
            Some(KeyAction::CostPrevious) => self.step(false),
            Some(KeyAction::CostNext) => self.step(true),
            Some(KeyAction::CostPreviousView) => self.turn_view(false),
            Some(KeyAction::CostNextView) => self.turn_view(true),
            Some(KeyAction::CostOpen) => return self.enter(),
            Some(KeyAction::CostClose) => {
                if !self.over_the_list() {
                    return Outcome::Close;
                }
                self.open = false;
            }
            _ => {}
        }
        Outcome::Stay
    }

    fn enter(&mut self) -> Outcome {
        if self.report().is_some() && !self.wide() && !self.open {
            self.open = true;
            self.beside.set(0);
            return Outcome::Stay;
        }
        self.inspected().map_or(Outcome::Stay, Outcome::Inspect)
    }

    fn go(&mut self, to: Place) {
        self.at = to;
        self.beside.set(0);
    }

    /// Move the cursor by a row, round the list. With the details on the whole screen they
    /// become those of that row.
    fn step(&mut self, down: bool) {
        let places = self.places();
        let picked = self.picked();
        let Some(at) = places.iter().position(|place| *place == picked) else {
            return;
        };
        let to = match down {
            true => (at + 1) % places.len(),
            false => (at + places.len() - 1) % places.len(),
        };
        self.go(places[to].clone());
    }

    /// Show the view after or before this one.
    fn turn_view(&mut self, forward: bool) {
        if self.over_the_list() {
            return;
        }
        let at = VIEWS.iter().position(|view| *view == self.view);
        let by = if forward { 1 } else { VIEWS.len() - 1 };
        self.show(VIEWS[(at.unwrap_or(0) + by) % VIEWS.len()]);
    }

    fn show(&mut self, view: View) {
        self.view = view;
        self.first.set(0);
        self.go(Place::Everything);
    }

    /// Take a click at a cell of the screen.
    pub(crate) fn click(&mut self, x: u16, y: u16, keymap: &Keymap) -> Clicked {
        let Some((zone, _)) = self.clicks.at(x, y) else {
            return Clicked::Missed;
        };
        self.notice = None;
        match zone {
            Zone::Row(at) => match self.places().get(at) {
                Some(place) if *place == self.picked() => {
                    return Clicked::key(keymap.first(KeyAction::CostOpen));
                }
                Some(place) => self.go(place.clone()),
                None => {}
            },
            Zone::Tab(at) => self.show(VIEWS[at]),
            Zone::Path(part) => {
                self.open = false;
                // After the screen and the view come the agents that this one is below.
                let above = match (self.report(), self.picked(), part.checked_sub(2)) {
                    (Some(report), Place::Session(id), Some(part)) => {
                        let above = sum::above(report, &id).into_iter().nth(part);
                        above.map(|above| Place::Session(above.id.clone()))
                    }
                    _ => None,
                };
                self.go(above.unwrap_or(Place::Everything));
            }
            Zone::Inside | Zone::Within(_) | Zone::Find => {}
        }
        Clicked::Moved
    }

    /// Move by more than a row: through the details, or over the list when none are shown.
    fn scroll(&mut self, scroll: Scroll) {
        if self.open || self.wide() {
            let rows = scroll.rows(self.room_beside.get());
            return self.scroll_beside(!scroll.up, rows);
        }
        let places = self.places();
        let picked = self.picked();
        if let Some(at) = places.iter().position(|place| *place == picked) {
            let mut window = list::Window {
                picked: at,
                first: 0,
            };
            window.scroll(places.len(), self.room.get(), scroll);
            self.go(places[window.picked].clone());
        }
    }

    fn scroll_beside(&self, down: bool, rows: usize) {
        // The draw brings it back to the end, which it alone knows.
        self.beside.set(match down {
            true => self.beside.get().saturating_add(rows),
            false => self.beside.get().saturating_sub(rows),
        });
    }

    /// Move the details or the cursor of the list, whichever the pointer is over. Says
    /// whether that moved.
    pub(crate) fn wheel(&mut self, event: &MouseEvent) -> bool {
        let Some(down) = notch(event) else {
            return false;
        };
        if self.open || (self.wide() && event.column >= self.split.get()) {
            self.scroll_beside(down, NOTCH);
            return true;
        }
        // A list moved by the wheel stops at its ends.
        let places = self.places();
        let end = match down {
            true => places.last(),
            false => places.first(),
        };
        if end.is_none_or(|end| *end == self.picked()) {
            return false;
        }
        self.step(down);
        true
    }

    /// Say what a command that was run from here said, which is under the screen.
    pub(crate) fn told(&mut self, text: &str, failed: bool) {
        self.notice = Some((plain(text), failed));
    }

    /// Take what was spent. Says whether that is something new.
    fn counted(&mut self, report: Result<Option<SpendingReport>>) -> bool {
        let report = match report {
            Ok(report) => Ok(report),
            // What is shown was right when it was asked for, and the next answer may be.
            Err(_) if self.report().is_some() => return false,
            Err(error) => Err(plain(&error.to_string())),
        };
        let report = Some(report);
        if self.report == report {
            return false;
        }
        self.report = report;
        true
    }
}

/// What the open screen is waiting on.
#[derive(Default)]
pub(crate) struct Watch {
    /// The screen it is for.
    screen: Option<u64>,
    out: Option<BoxFuture<'static, News>>,
}

/// What was spent, as of now.
pub(crate) struct News(Result<Option<SpendingReport>>);

impl Watch {
    /// Ask what was spent, at once for a screen that has just opened and else after a while,
    /// and drop what is out for one that closed.
    pub(crate) fn follow(&mut self, app: &App, session: &Arc<dyn SessionHandle>) {
        let screen = app.cost.as_ref().map(|screen| screen.id);
        let opened = self.screen != screen;
        if opened {
            self.screen = screen;
            self.out = None;
        }
        if screen.is_none() || self.out.is_some() {
            return;
        }
        let session = Arc::clone(session);
        self.out = Some(Box::pin(async move {
            if !opened {
                tokio::time::sleep(AGAIN).await;
            }
            News(session.spending_report().await)
        }));
    }

    /// The next answer, which with nothing waited for is never. What is waited for is held
    /// here, so a `select` that drops this call loses none of it.
    pub(crate) async fn next(&mut self) -> News {
        let Some(out) = &mut self.out else {
            return std::future::pending().await;
        };
        let news = out.await;
        self.out = None;
        news
    }
}

/// Put what was spent on the screen. Says whether there is something new to draw.
pub(crate) fn heard(app: &mut App, news: News) -> bool {
    app.cost
        .as_mut()
        .is_some_and(|screen| screen.counted(news.0))
}

#[cfg(test)]
mod tests;
