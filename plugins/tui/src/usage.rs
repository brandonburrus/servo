//! The `/usage` screen: what was used over time, in this session, this project, or all
//! sessions.
//!
//! It is one table of the models, and for more than this session of the days too. Enter goes
//! into a row: the days of a model, or the models of a day.
//!
//! As with `/cost` the surface's loop goes on behind it: [`Screen`] is what is drawn and
//! what a key does to it, and [`Watch`] is what the loop waits on for it.

mod draw;
mod sum;

use std::cell::Cell;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use crossterm::event::{KeyEvent, MouseEvent};
use futures::future::BoxFuture;
use futures::{StreamExt, TryStreamExt, stream};
use jiff::civil::Date;
use jiff::{Span, Timestamp, tz::Offset};
use servo_agent_sdk::{
    Error, ModelNames, Result, SessionHandle, SessionLibrary, SpendingReport, UsageNews,
    UsageQuery, UsageReport, UsageStream,
};

use crate::app::{App, notch, plain};
use crate::clicks::{Clicked, Clicks, Zone};
use crate::keymap::{Context, KeyAction, Keymap, Scroll};
use crate::list;

pub(crate) use draw::draw;
use sum::Fact;

/// How long after an answer it is asked again what this session used.
const AGAIN: Duration = Duration::from_secs(1);

/// What a keypress did to the screen.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Stay,
    Close,
    /// Show in `/cost` what this session spent, on this model when there is one.
    Split(Option<String>),
}

/// What the keys do now, for the status row that teaches them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Mode {
    /// What Enter does to the row under the cursor.
    pub(crate) on: Option<&'static str>,
    pub(crate) periods: bool,
    pub(crate) scopes: bool,
    /// What Esc does.
    pub(crate) leave: &'static str,
}

/// Whose use is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    Session,
    Project,
    All,
}

const SCOPES: [Scope; 3] = [Scope::Session, Scope::Project, Scope::All];

impl Scope {
    fn name(self) -> &'static str {
        match self {
            Self::Session => "This session",
            Self::Project => "This project",
            Self::All => "All sessions",
        }
    }
}

/// From which day on it is counted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Period {
    /// The last so many days, today being one of them.
    Last(i64),
    Since(Date),
    AllTime,
}

impl Period {
    fn start(self, today: Date) -> Option<Date> {
        match self {
            Self::Last(days) => Some(today.saturating_sub(Span::new().days(days - 1))),
            Self::Since(day) => Some(day),
            Self::AllTime => None,
        }
    }

    fn name(self) -> String {
        match self {
            Self::Last(days) => format!("Last {days} days"),
            Self::Since(day) => format!("Since {}", day.strftime("%b %-d, %Y")),
            Self::AllTime => "All time".to_owned(),
        }
    }
}

/// What a row of the table is.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Place {
    Total,
    Model(String),
    Day(String),
}

/// What is known of a scope that is read from the logs of its sessions.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Load {
    Reading { done: usize, of: usize },
    Done(UsageReport),
    Failed(String),
}

/// The `/usage` screen.
pub(crate) struct Screen {
    id: u64,
    names: ModelNames,
    /// What the session is called.
    title: Option<String>,
    /// The folder of the session, when it can say.
    project: Option<PathBuf>,
    /// The day it was opened on. The days that were read stay the same while it is open.
    today: Date,
    scope: Scope,
    /// The shortest first.
    periods: Vec<Period>,
    period: usize,
    /// The model or the day that was gone into.
    inside: Option<Place>,
    at: Place,
    /// `None` until the session has said. `None` inside when nothing keeps count.
    session: Option<std::result::Result<Option<SpendingReport>, String>>,
    /// Of the project and of all sessions. They are read once.
    read: [Option<Load>; 2],
    /// The first row that was drawn, and the rows that the last draw had room for.
    first: Cell<usize>,
    room: Cell<usize>,
    clicks: Clicks<Zone>,
}

impl Screen {
    /// The screen on this session, which calls the models by `names`.
    pub(crate) fn new(names: ModelNames, title: Option<String>, project: Option<PathBuf>) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            names,
            title: title.map(|title| plain(&title)),
            project,
            today: Offset::UTC.to_datetime(Timestamp::now()).date(),
            scope: Scope::Session,
            periods: vec![Period::Last(7), Period::Last(30), Period::AllTime],
            period: 1,
            inside: None,
            at: Place::Total,
            session: None,
            read: [None, None],
            first: Cell::new(0),
            room: Cell::new(1),
            clicks: Clicks::default(),
        }
    }

    /// The screen on all sessions from `day` on.
    pub(crate) fn since(mut self, day: Date) -> Self {
        let shorter = |period: &Period| period.start(self.today).is_some_and(|start| start > day);
        self.period = self.periods.iter().filter(|period| shorter(period)).count();
        self.periods.insert(self.period, Period::Since(day));
        self.scope = Scope::All;
        self
    }

    fn period(&self) -> Period {
        self.periods[self.period]
    }

    /// Where what is known of the scope is kept, when that is read from logs.
    fn slot(&self) -> Option<usize> {
        match self.scope {
            Scope::Session => None,
            Scope::Project => Some(0),
            Scope::All => Some(1),
        }
    }

    fn load(&self) -> Option<&Load> {
        self.read[self.slot()?].as_ref()
    }

    /// What the logs of the scope came to.
    fn report(&self) -> Option<&UsageReport> {
        match self.load()? {
            Load::Done(report) => Some(report),
            _ => None,
        }
    }

    fn spending(&self) -> Option<&SpendingReport> {
        self.session.as_ref()?.as_ref().ok()?.as_ref()
    }

    /// Whether the logs of the scope are being read.
    fn reading(&self) -> bool {
        self.scope != Scope::Session && matches!(self.load(), None | Some(Load::Reading { .. }))
    }

    /// What there is to count, or `None` with nothing to show yet or at all.
    fn facts(&self) -> Option<Vec<Fact<'_>>> {
        if self.scope == Scope::Session {
            return Some(self.spending()?.entries.iter().map(Fact::from).collect());
        }
        let start = self
            .period()
            .start(self.today)
            .map(|start| start.to_string());
        // A day is written so that a later one sorts after it.
        let within = |day: &str| start.as_deref().is_none_or(|start| day >= start);
        let rows = self.report()?.rows.iter().filter(|row| within(&row.day));
        let facts = rows.map(Fact::from).filter(|fact| match &self.inside {
            Some(inside) => fact.is_of(inside),
            None => true,
        });
        Some(facts.collect())
    }

    /// Everything the cursor can be on.
    fn places(&self) -> Vec<Place> {
        let Some(facts) = self.facts() else {
            return Vec::new();
        };
        let mut places = vec![Place::Total];
        if !matches!(self.inside, Some(Place::Model(_))) {
            places.extend(sum::models(&facts).into_iter().map(Place::Model));
        }
        if self.scope != Scope::Session && !matches!(self.inside, Some(Place::Day(_))) {
            places.extend(sum::days(&facts).into_iter().map(Place::Day));
        }
        places
    }

    /// What the cursor is on: where it was put, and the first row when that is gone.
    fn picked(&self) -> Place {
        match self.places().contains(&self.at) {
            true => self.at.clone(),
            false => Place::Total,
        }
    }

    pub(crate) fn mode(&self) -> Mode {
        let shown = self.facts().is_some();
        let on = match (self.scope, self.picked()) {
            _ if !shown || self.inside.is_some() => None,
            (Scope::Session, _) => Some("Split in /cost"),
            (_, Place::Model(_)) => Some("Its days"),
            (_, Place::Day(_)) => Some("Its models"),
            (_, Place::Total) => None,
        };
        Mode {
            on,
            periods: shown && self.has_periods(),
            scopes: self.inside.is_none() && !self.reading(),
            leave: match (self.reading(), &self.inside) {
                (true, _) => "Stop",
                (false, Some(_)) => "Back",
                (false, None) => "Close",
            },
        }
    }

    /// Whether the period can be chosen. A day is as long as it is.
    fn has_periods(&self) -> bool {
        self.scope != Scope::Session && !matches!(self.inside, Some(Place::Day(_)))
    }

    pub(crate) fn key(&mut self, keymap: &Keymap, key: &KeyEvent) -> Outcome {
        if let Some(scroll) = keymap.scroll(key, Context::Usage) {
            self.scroll(scroll);
            return Outcome::Stay;
        }
        match keymap.usage(key) {
            Some(KeyAction::UsagePrevious) => self.step(false),
            Some(KeyAction::UsageNext) => self.step(true),
            Some(KeyAction::UsagePreviousScope) => self.turn_scope(false),
            Some(KeyAction::UsageNextScope) => self.turn_scope(true),
            Some(KeyAction::UsageShorter) => self.turn_period(false),
            Some(KeyAction::UsageLonger) => self.turn_period(true),
            Some(KeyAction::UsageOpen) => return self.enter(),
            Some(KeyAction::UsageClose) => return self.leave(),
            _ => {}
        }
        Outcome::Stay
    }

    fn enter(&mut self) -> Outcome {
        if self.inside.is_some() || self.facts().is_none() {
            return Outcome::Stay;
        }
        match (self.scope, self.picked()) {
            (Scope::Session, Place::Model(model)) => return Outcome::Split(Some(model)),
            (Scope::Session, _) => return Outcome::Split(None),
            (_, Place::Total) => {}
            (_, row) => {
                self.inside = Some(row);
                self.go(Place::Total);
            }
        }
        Outcome::Stay
    }

    fn leave(&mut self) -> Outcome {
        if self.reading() {
            self.show(Scope::Session);
        } else if let Some(row) = self.inside.take() {
            self.go(row);
        } else {
            return Outcome::Close;
        }
        Outcome::Stay
    }

    fn go(&mut self, to: Place) {
        self.at = to;
        self.first.set(0);
    }

    /// Show `scope`. What was half read of the one before is read anew the next time.
    fn show(&mut self, scope: Scope) {
        if self.reading()
            && let Some(slot) = self.slot()
        {
            self.read[slot] = None;
        }
        self.scope = scope;
        self.go(Place::Total);
    }

    /// Show the scope after or before this one.
    fn turn_scope(&mut self, forward: bool) {
        if self.inside.is_some() {
            return;
        }
        let at = SCOPES.iter().position(|scope| *scope == self.scope);
        let by = if forward { 1 } else { SCOPES.len() - 1 };
        self.show(SCOPES[(at.unwrap_or(0) + by) % SCOPES.len()]);
    }

    /// Count more days or fewer, up to the longest and down to the shortest period.
    fn turn_period(&mut self, longer: bool) {
        if self.has_periods() {
            self.period = match longer {
                true => (self.period + 1).min(self.periods.len() - 1),
                false => self.period.saturating_sub(1),
            };
        }
    }

    /// Take a click at a cell of the screen.
    pub(crate) fn click(&mut self, x: u16, y: u16, keymap: &Keymap) -> Clicked {
        let Some((zone, _)) = self.clicks.at(x, y) else {
            return Clicked::Missed;
        };
        match zone {
            Zone::Row(at) => match self.places().get(at) {
                Some(place) if *place == self.picked() => {
                    return Clicked::key(keymap.first(KeyAction::UsageOpen));
                }
                Some(place) => self.at = place.clone(),
                None => {}
            },
            Zone::Tab(at) if SCOPES[at] != self.scope => self.show(SCOPES[at]),
            Zone::Path(_) => {
                if let Some(row) = self.inside.take() {
                    self.go(row);
                }
            }
            Zone::Tab(_) | Zone::Inside | Zone::Within(_) | Zone::Find => {}
        }
        Clicked::Moved
    }

    /// Move the cursor by a row, round the table.
    fn step(&mut self, down: bool) {
        let places = self.places();
        let picked = self.picked();
        if let Some(at) = places.iter().position(|place| *place == picked) {
            let by = if down { 1 } else { places.len() - 1 };
            self.at = places[(at + by) % places.len()].clone();
        }
    }

    /// Move by more than a row.
    fn scroll(&mut self, scroll: Scroll) {
        let places = self.places();
        let picked = self.picked();
        if let Some(at) = places.iter().position(|place| *place == picked) {
            let mut window = list::Window {
                picked: at,
                first: 0,
            };
            window.scroll(places.len(), self.room.get(), scroll);
            self.at = places[window.picked].clone();
        }
    }

    /// Move the cursor by a notch of the wheel, which stops at the ends. Says whether that
    /// moved.
    pub(crate) fn wheel(&mut self, event: &MouseEvent) -> bool {
        let Some(down) = notch(event) else {
            return false;
        };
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

    /// Take what this session used. Says whether that is something new.
    fn counted(&mut self, report: Result<Option<SpendingReport>>) -> bool {
        let report = match report {
            Ok(report) => Ok(report),
            // What is shown was right when it was asked for, and the next answer may be.
            Err(_) if self.spending().is_some() => return false,
            Err(error) => Err(plain(&error.to_string())),
        };
        let report = Some(report);
        let new = self.session != report;
        self.session = report;
        new
    }
}

/// What is asked for with `args`: a day to count from, or nothing. `None` when `args` say
/// something else, which the command then refuses.
pub(crate) fn since_named(args: &str) -> Option<Option<Date>> {
    let args = args.trim();
    if args.is_empty() {
        return Some(None);
    }
    let day = args
        .strip_prefix("--since")?
        .strip_prefix(['=', ' '])?
        .trim();
    let date: Date = day.parse().ok()?;
    // A date can be written in more ways than the one that is taught.
    (date.to_string() == day).then_some(Some(date))
}

/// What the open screen is waiting on.
#[derive(Default)]
pub(crate) struct Watch {
    /// The screen it is for.
    screen: Option<u64>,
    session: Option<BoxFuture<'static, News>>,
    /// The reading of the logs, and the slot it is for.
    logs: Option<(usize, UsageStream)>,
}

/// What was used, or how far the reading is.
pub(crate) enum News {
    Session(Result<Option<SpendingReport>>),
    Logs(usize, Result<UsageNews>),
}

impl Watch {
    /// Ask for what the screen shows and does not have, and drop what it no longer shows.
    pub(crate) fn follow(
        &mut self,
        app: &App,
        session: &Arc<dyn SessionHandle>,
        library: Option<&Arc<dyn SessionLibrary>>,
    ) {
        let screen = app.used.as_ref();
        if self.screen != screen.map(|screen| screen.id) {
            *self = Self {
                screen: screen.map(|screen| screen.id),
                ..Self::default()
            };
        }
        let Some(screen) = screen else { return };
        match screen.scope {
            Scope::Session if self.session.is_none() => {
                let session = Arc::clone(session);
                let again = screen.session.is_some();
                self.session = Some(Box::pin(async move {
                    if again {
                        tokio::time::sleep(AGAIN).await;
                    }
                    News::Session(session.spending_report().await)
                }));
            }
            Scope::Session => {}
            _ => self.session = None,
        }
        let wanted = screen.slot().filter(|_| screen.reading());
        if self.logs.as_ref().map(|(slot, _)| *slot) == wanted {
            return;
        }
        self.logs = wanted.map(|slot| (slot, reading(screen, library)));
    }

    /// The next answer, which with nothing waited for is never. What is waited for is held
    /// here, so a `select` that drops this call loses none of it.
    pub(crate) async fn next(&mut self) -> News {
        let session = async {
            match &mut self.session {
                Some(out) => out.await,
                None => std::future::pending().await,
            }
        };
        let logs = async {
            match &mut self.logs {
                Some((slot, stream)) => {
                    let news = stream.next().await;
                    let ended = || Err(Error::Invalid("the reading ended early".to_owned()));
                    News::Logs(*slot, news.unwrap_or_else(ended))
                }
                None => std::future::pending().await,
            }
        };
        let news = tokio::select! {
            news = session => news,
            news = logs => news,
        };
        match &news {
            News::Session(_) => self.session = None,
            News::Logs(_, Ok(UsageNews::Read { .. })) => {}
            News::Logs(..) => self.logs = None,
        }
        news
    }
}

/// Start to read the logs that `screen` shows.
fn reading(screen: &Screen, library: Option<&Arc<dyn SessionLibrary>>) -> UsageStream {
    let refused = |why: &str| -> UsageStream {
        let error = Error::Invalid(why.to_owned());
        Box::pin(stream::once(std::future::ready(Err(error))))
    };
    let Some(library) = library.cloned() else {
        return refused("the other sessions cannot be read from here");
    };
    let query = match (screen.scope, &screen.project) {
        (Scope::Project, None) => return refused("the folder of this session is not known"),
        (Scope::Project, project) => UsageQuery::new().with_project(project.clone()),
        _ => UsageQuery::new(),
    };
    Box::pin(stream::once(async move { library.usage(query).await }).try_flatten())
}

/// Put what was used on the screen. Says whether there is something new to draw.
pub(crate) fn heard(app: &mut App, news: News) -> bool {
    let Some(screen) = &mut app.used else {
        return false;
    };
    let (slot, load) = match news {
        News::Session(report) => return screen.counted(report),
        News::Logs(slot, Ok(UsageNews::Read { done, of })) => (slot, Load::Reading { done, of }),
        News::Logs(slot, Ok(UsageNews::Report(report))) => (slot, Load::Done(report)),
        News::Logs(_, Ok(_)) => return false,
        News::Logs(slot, Err(error)) => (slot, Load::Failed(plain(&error.to_string()))),
    };
    screen.read[slot] = Some(load);
    true
}

#[cfg(test)]
mod tests;
