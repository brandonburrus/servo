//! What the service does each time it looks: which times have come, which runs have ended,
//! and which may start.

use std::fs;
use std::io::ErrorKind;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use jiff::{SignedDuration, Timestamp, ZonedDateTime};
use servo_agent_plugin_sdk::{
    AutomationRun, Error, Input, OnAsk, OutsideText, RunGlance, RunHost, RunItem, RunOutlook,
    RunRequest, RunState, RunStatus, RunTells, RunTerms, RunWorkflow, SessionId, StartRun,
};

use crate::check::script::Scripts;
use crate::check::{self, Around, Check};
use crate::file::{Asking, Automation, Flow, GoesTo, Missed, Tell};
use crate::limits::dollars;
use crate::log::{By, Line, Outcome};
use crate::state::{
    Approved, Began, Entry, Fix, Full, LINE_MAX, Place, Recent, Run, Spent, State, StateError,
    Store, TRIES, Waiting,
};

mod dispatch;

/// How late a time may be looked at and still be on time, where nobody says since when the
/// service was there to look.
const LATE: SignedDuration = SignedDuration::from_secs(60);

/// How long a session may take to start before it is looked for, in case whoever started it was
/// stopped before they wrote it down.
const LOST: SignedDuration = SignedDuration::from_secs(60);

/// How long a run that no longer works is kept when nothing can say how it went.
const UNREAD: SignedDuration = SignedDuration::from_hours(24);

/// How long a session may take to start before the run counts as cut off.
const STARTING: SignedDuration = SignedDuration::from_secs(10 * 60);

/// How much of an answer the next run is told.
const ANSWER_MAX: usize = 4 * 1024;

/// How much of the first line of an answer the log keeps.
const LINE_CHARS: usize = 200;

/// How much of an answer the model reads that picks a session.
const RECENT_CHARS: usize = 500;

/// What the model of a run is told that what a check found is from, as in a new session.
const FOUND: &str = "check";

/// How often what a run spent is taken in while it works.
const RECOUNT: SignedDuration = SignedDuration::from_secs(5 * 60);

/// The automations of one owner, with what starts their sessions.
#[derive(Clone)]
pub(crate) struct Desk {
    pub(crate) store: Store,
    pub(crate) host: Arc<dyn RunHost>,
    /// What all automations may cost in a day.
    pub(crate) day_cost_micros: u64,
    /// Since when the service has looked without a break, when it is the service.
    pub(crate) awake_since: Option<Timestamp>,
}

impl std::fmt::Debug for Desk {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Desk")
            .field("store", &self.store)
            .field("day_cost_micros", &self.day_cost_micros)
            .finish_non_exhaustive()
    }
}

/// Where an automation stands by its file and by what was approved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Standing {
    On(Box<Automation>),
    /// Off, and why when Servo turned it off.
    Off(Box<Automation>, Option<String>),
    /// Its file is not the one that was approved, or the script with this name is not.
    Changed(Box<Automation>, Option<String>),
    /// Its file cannot be read, for this reason.
    Broken(String),
}

impl Standing {
    pub(crate) fn automation(&self) -> Option<&Automation> {
        match self {
            Self::On(automation) | Self::Off(automation, _) | Self::Changed(automation, _) => {
                Some(automation)
            }
            Self::Broken(_) => None,
        }
    }
}

impl Desk {
    /// How the automation `name`, of which `entry` is kept, stands. `None` without a file.
    pub(crate) fn standing(&self, name: &str, entry: Option<&Entry>) -> Option<Standing> {
        let text = match self.store.text(&self.store.file(name)) {
            Ok(Some(text)) => text,
            Ok(None) => return None,
            Err(why) => return Some(Standing::Broken(why)),
        };
        let read = match Automation::parse(name, &text, self.host.user_home().as_deref()) {
            Ok(read) => Box::new(read),
            Err(why) => return Some(Standing::Broken(why)),
        };
        let approved = entry.and_then(|entry| entry.approved.as_ref());
        Some(match (entry, approved) {
            (Some(entry), Some(approved)) if approved.text == text => {
                match self.changed_script(approved) {
                    Some(file) => Standing::Changed(read, Some(file)),
                    None if entry.on => Standing::On(read),
                    None => Standing::Off(read, entry.off_why.clone()),
                }
            }
            (_, Some(_)) => Standing::Changed(read, None),
            _ => Standing::Off(read, None),
        })
    }

    /// A script that is not what was `approved`.
    fn changed_script(&self, approved: &Approved) -> Option<String> {
        let mut scripts = approved.scripts.iter();
        let changed = scripts.find(|(file, script)| {
            let text = self.store.text(&self.store.script(file));
            text.ok().flatten().as_ref() != Some(&script.text)
        });
        changed.map(|(file, _)| file.clone())
    }

    /// Do all that there is to do `now`, and say when the next time comes, if one is known.
    ///
    /// The owner can change any of them while this waits for a session to start or for a check,
    /// so each is taken as it is at its turn.
    pub(crate) async fn tick(&self, now: &ZonedDateTime) -> Result<Option<Timestamp>, StateError> {
        self.settle(now).await?;
        let state = self.store.read()?;
        let on = state.automations.into_iter().filter(|(_, entry)| entry.on);
        let mut names = Vec::new();
        for (name, _) in on {
            let Some((entry, automation)) = self.still_on(&name).await? else {
                continue;
            };
            self.look(&automation, now).await?;
            self.start_next(&automation, entry.since, now).await?;
            names.push(name);
        }
        let mut next: Option<Timestamp> = None;
        // After every time that has come, because a script can take a minute.
        for name in names {
            let Some((entry, automation)) = self.still_on(&name).await? else {
                continue;
            };
            let checks = self.look_at_checks(&automation, &entry, now).await?;
            self.start_next(&automation, entry.since, now).await?;
            let coming = upcoming(&automation, entry.since, now, 1);
            let coming = coming.first().map(ZonedDateTime::timestamp);
            match coming.into_iter().chain(checks).min() {
                Some(at) => next = Some(next.map_or(at, |next| next.min(at))),
                None if automation.checks.is_empty() => self.retire(&name, entry.since).await?,
                None => {}
            }
        }
        Ok(next)
    }

    /// The automation `name` as it is now, if it is on. One that is not what was approved is
    /// turned off.
    async fn still_on(&self, name: &str) -> Result<Option<(Entry, Box<Automation>)>, StateError> {
        let entry = self.store.read()?.automations.remove(name);
        let Some(entry) = entry.filter(|entry| entry.on) else {
            return Ok(None);
        };
        match self.standing(name, Some(&entry)) {
            Some(Standing::On(automation)) => return Ok(Some((entry, automation))),
            Some(Standing::Off(..)) => return Ok(None),
            _ => {}
        }
        // Decided again with nobody in between, who could have approved another version.
        let off = self.store.change(|state| {
            let entry = state.automations.get_mut(name);
            let entry = entry.filter(|entry| entry.on)?;
            let why = match self.standing(name, Some(entry)) {
                Some(Standing::On(_) | Standing::Off(..)) => return None,
                Some(Standing::Changed(_, script)) => {
                    let what = script.unwrap_or_else(|| "its file".to_owned());
                    format!("{what} has changed since you turned it on")
                }
                Some(Standing::Broken(why)) => why,
                None => "its file is gone".to_owned(),
            };
            entry.turn_off(Some(why.clone()));
            Some(why)
        });
        if let Some(why) = off.await? {
            self.tell_off(name, &why).await;
        }
        Ok(None)
    }

    /// Whether [`Desk::tick`] would do anything `now`. It is asked every few seconds, so it
    /// reads small files and starts nothing.
    pub(crate) fn wants(&self, now: &ZonedDateTime) -> Result<bool, StateError> {
        let state = self.store.read()?;
        let mut idle = true;
        for (name, entry) in &state.automations {
            idle &= !entry.on && entry.runs.is_empty();
            if entry.runs.iter().any(|run| self.has_news(run, now)) {
                return Ok(true);
            }
            if !entry.on {
                continue;
            }
            let Some(Standing::On(automation)) = self.standing(name, Some(entry)) else {
                return Ok(true);
            };
            let seen = entry.seen.to_zoned_datetime(now.time_zone().clone());
            let on = automation.on.iter();
            let due = entry.seen > now.timestamp()
                || on
                    .into_iter()
                    .any(|on| on.due(entry.since, &seen, now).is_some())
                || are_due(&automation, entry, now.timestamp());
            let starts = self.can_start(&automation, entry, &state, now.timestamp());
            let ended = entry.line.is_empty()
                && entry.runs.is_empty()
                && automation.checks.is_empty()
                && upcoming(&automation, entry.since, now, 1).is_empty();
            if due || starts || ended {
                return Ok(true);
            }
        }
        Ok(idle)
    }

    /// Whether `run` stands otherwise than is kept, or was not counted for a while.
    fn has_news(&self, run: &Run, now: &ZonedDateTime) -> bool {
        let since = now.timestamp().duration_since(run.looked);
        let looked = run.looked.to_zoned_datetime(now.time_zone().clone());
        let Some(session) = &run.session else {
            return now.timestamp().duration_since(run.started) > LOST;
        };
        match self.host.glance(session) {
            RunGlance::Working => run.needs_you || since > RECOUNT || looked.date() != now.date(),
            RunGlance::NeedsYou => !run.needs_you || looked.date() != now.date(),
            _ => true,
        }
    }

    /// Put the times that have come since the last look in line.
    async fn look(&self, automation: &Automation, now: &ZonedDateTime) -> Result<(), StateError> {
        let name = &automation.name;
        let dropped = self.store.change(|state| {
            let Some(entry) = state.automations.get_mut(name) else {
                return Vec::new();
            };
            // The clock can have been set back.
            let seen = entry.seen.min(now.timestamp());
            let seen = seen.to_zoned_datetime(now.time_zone().clone());
            entry.seen = now.timestamp();
            let due = automation
                .on
                .iter()
                .filter_map(|on| on.due(entry.since, &seen, now))
                .map(|(due, _)| due.timestamp())
                .max();
            let Some(due) = due else {
                return Vec::new();
            };
            let late = now.timestamp().duration_since(due) > LATE
                && self.awake_since.is_none_or(|since| due < since);
            if late && automation.missed == Missed::Skip {
                let why = "the machine was off or asleep at that time";
                return vec![Line::skipped(due, By::Time, Outcome::Skipped, why)];
            }
            entry.line.push_back(Waiting {
                due,
                ..Waiting::default()
            });
            shorten(entry)
        });
        self.log_all(name, dropped.await?).await
    }

    /// Ask the checks that are due, and put what they found in line. Says when one is due next.
    async fn look_at_checks(
        &self,
        automation: &Automation,
        entry: &Entry,
        now: &ZonedDateTime,
    ) -> Result<Option<Timestamp>, StateError> {
        let (name, at, since) = (&automation.name, now.timestamp(), entry.since);
        if !are_due(automation, entry, at) {
            return Ok(entry.check_at);
        }
        let worked = self.store.read()?.worked;
        let none = Scripts::new();
        let approved = entry.approved.as_ref();
        let around = Around {
            name,
            cwd: &automation.cwd,
            host: self.host.as_ref(),
            scripts: approved.map_or(&none, |approved| &approved.scripts),
            gh: approved.and_then(|approved| approved.gh.as_deref()),
            worked: &worked,
            now: at,
        };
        let known = self.store.memories(name)?;
        let look = check::look(&automation.checks, around, known).await;
        let mut lines: Vec<_> = look
            .passed
            .into_iter()
            .map(|why| Line::skipped(at, By::Check, Outcome::Ignored, why))
            .collect();
        let put = self.store.change(|state| {
            // It can have been turned off meanwhile, or on again.
            let entry = state.automations.get_mut(name);
            let entry = entry.filter(|kept| kept.on && kept.since == since)?;
            entry.check_at = look.next;
            let mut dropped = Vec::new();
            for branches in &look.branches {
                entry.stand(branches, at);
                let passes = |waiting: &Waiting| {
                    let fix = waiting.fix.as_ref();
                    fix.is_some_and(|fix| branches.passing.contains(&fix.key))
                };
                dropped.extend(drop_from(entry, passes, "its checks have passed since"));
            }
            for check::Thing { item, trigger, fix } in look.items {
                // Servo can have been stopped after the item was put in line, and before it
                // was known as seen.
                let has = |old: &Option<RunItem>| old.as_ref().is_some_and(|old| old.id == item.id);
                let waits = entry.line.iter().any(|waiting| has(&waiting.item));
                if !waits && !entry.runs.iter().any(|run| has(&run.item)) {
                    let same = |waiting: &Waiting| {
                        let (old, new) = (waiting.fix.as_ref(), fix.as_ref());
                        new.is_some_and(|new| old.is_some_and(|old| old.key == new.key))
                    };
                    dropped.extend(drop_from(entry, same, "its branch has a newer commit"));
                    entry.line.push_back(Waiting {
                        due: at,
                        item: Some(item),
                        trigger: Some(trigger.to_owned()),
                        fix,
                        ..Waiting::default()
                    });
                }
            }
            let before = std::mem::replace(&mut entry.check_problem, look.problem.clone());
            let news = look.problem.filter(|why| before.as_ref() != Some(why));
            dropped.extend(shorten(entry));
            Some((dropped, news))
        });
        let Some((dropped, problem)) = put.await? else {
            return Ok(None);
        };
        self.store.remember(name, &look.memories)?;
        lines.extend(dropped);
        self.log_all(name, lines).await?;
        if let Some(why) = look.stop {
            self.stop_since(name, since, &why).await?;
            return Ok(None);
        }
        if let Some(why) = problem.filter(|_| automation.tell != Tell::Never) {
            let line = format!("Could not look for something new: {why}");
            self.host.tell(&title(name), &line).await;
        }
        Ok(look.next)
    }

    async fn log_all(&self, name: &str, lines: Vec<Line>) -> Result<(), StateError> {
        for line in &lines {
            self.store.log(name, line).await?;
        }
        Ok(())
    }

    /// Start the run that is first in line and can go where it is to go, unless one works or
    /// too many wait for the owner. `since` is when that was turned on which `automation` is.
    async fn start_next(
        &self,
        automation: &Automation,
        since: Timestamp,
        now: &ZonedDateTime,
    ) -> Result<(), StateError> {
        loop {
            let (first, place) = match self.next(automation, since, now).await? {
                Next::Nothing => return Ok(()),
                Next::Pick(waiting) => {
                    self.pick(automation, &waiting, now).await?;
                    continue;
                }
                Next::GivesUp(waiting, news) => {
                    self.give_up(automation, &waiting, news).await?;
                    continue;
                }
                Next::Start(first, place) => (first, place),
            };
            let start = Start::Due {
                first: Box::new(first.clone()),
                place,
                since,
            };
            match self.start(automation, start, now).await? {
                Ok(_) => return Ok(()),
                // Somebody was faster. It is looked at again.
                Err(Kept::Held) => {
                    let put_back = self.store.change(|state| {
                        if let Some(entry) = state.on_since(&automation.name, since) {
                            entry.line.push_front(first);
                        }
                    });
                    return put_back.await;
                }
                Err(kept) => {
                    let (due, item) = (first.due, first.item.as_ref());
                    let mut line = Line::skipped(due, by(item), kept.outcome(), kept.to_string());
                    line.what = first.fix.as_ref().map(Fix::what);
                    let line = line.about(item);
                    self.store.log(&automation.name, &line).await?;
                    return self.tell_of(automation, &kept, now).await;
                }
            }
        }
    }

    /// What is to be done about the line of `automation`.
    async fn next(
        &self,
        automation: &Automation,
        since: Timestamp,
        now: &ZonedDateTime,
    ) -> Result<Next, StateError> {
        let at = now.timestamp();
        let next = self.store.change(|state| {
            let State {
                automations, made, ..
            } = state;
            let entry = automations.get_mut(&automation.name);
            let Some(entry) = entry.filter(|entry| entry.on && entry.since == since) else {
                return Next::Nothing;
            };
            if entry.works() || entry.is_full_of_waiting() {
                return Next::Nothing;
            }
            for index in 0..entry.line.len() {
                let mut waiting = entry.line[index].clone();
                let id = waiting.item.as_ref().map(|item| &item.id);
                let ours = id.is_some_and(|id| made.iter().any(|made| made.id == *id));
                if let Some(fix) = &waiting.fix {
                    // What the owner pushed themselves is a new beginning.
                    if fix.own && !ours {
                        entry.tries.remove(&fix.key);
                    }
                    let tries = entry.tries.get_mut(&fix.key);
                    if let Some(tries) = tries.filter(|tries| tries.runs >= TRIES) {
                        let news = !std::mem::replace(&mut tries.gave_up, true);
                        tries.fix = fix.clone();
                        entry.line.remove(index);
                        return Next::GivesUp(waiting, news);
                    }
                }
                let Some(place) = place_of(automation, entry, &waiting, ours) else {
                    return Next::Pick(waiting);
                };
                let Place::Session(session) = &place else {
                    entry.line.remove(index);
                    return Next::Start(waiting, place);
                };
                let elsewhere = match self.host.glance(session) {
                    RunGlance::Working => continue,
                    RunGlance::NeedsYou => {
                        let since = *waiting.held.get_or_insert(at);
                        entry.line[index].held = waiting.held;
                        if is_patient(automation.on_ask, since, at) {
                            continue;
                        }
                        "in a new session, because the one it goes on in still waited for you"
                    }
                    RunGlance::Gone => "in a new session, because the one it goes on in is gone",
                    _ => {
                        entry.line.remove(index);
                        return Next::Start(waiting, place);
                    }
                };
                waiting.note = Some(elsewhere.to_owned());
                entry.line.remove(index);
                return Next::Start(waiting, Place::New);
            }
            Next::Nothing
        });
        next.await
    }

    /// Whether something in line can start, as far as its session goes.
    fn can_start(
        &self,
        automation: &Automation,
        entry: &Entry,
        state: &State,
        now: Timestamp,
    ) -> bool {
        if entry.works() || entry.is_full_of_waiting() {
            return false;
        }
        entry.line.iter().any(|waiting| {
            let id = waiting.item.as_ref().map(|item| &item.id);
            let ours = id.is_some_and(|id| state.is_made(id));
            let Some(Place::Session(session)) = place_of(automation, entry, waiting, ours) else {
                return true;
            };
            match (self.host.glance(&session), waiting.held) {
                (RunGlance::Working, _) => false,
                (RunGlance::NeedsYou, Some(since)) => !is_patient(automation.on_ask, since, now),
                _ => true,
            }
        })
    }

    /// Have a model pick where `waiting` goes, which is written down with it.
    async fn pick(
        &self,
        automation: &Automation,
        waiting: &Waiting,
        now: &ZonedDateTime,
    ) -> Result<(), StateError> {
        let name = &automation.name;
        let Some(item) = &waiting.item else {
            return self.place(name, waiting, Place::New, None).await;
        };
        let state = self.store.read()?;
        let Some(entry) = state.automations.get(name) else {
            return Ok(());
        };
        let there = |one: &&Recent| self.host.glance(&one.session) != RunGlance::Gone;
        let recent: Vec<_> = entry.recent.iter().filter(there).cloned().collect();
        if entry.day.on(now.date()).asked >= dispatch::MOST {
            let why = format!(
                "in a new session, because the model has picked {} times today",
                dispatch::MOST
            );
            return self.place(name, waiting, Place::New, Some(why)).await;
        }
        let question = dispatch::question(automation, item, &recent, now.timestamp());
        let answer = self.host.ask_model(question).await;
        let spent = answer.as_ref().map_or_else(
            |_| Spent::default(),
            |answer| Spent {
                cost_micros: answer.cost_micros,
                tokens: answer.tokens,
            },
        );
        let paid = self.store.change(|state| {
            state.turn_to(now.date());
            state.pay(name, spent);
            if let Some(entry) = state.automations.get_mut(name) {
                entry.day.asked += 1;
            }
        });
        paid.await?;
        let decision = match answer {
            Ok(answer) => answer.decision,
            Err(error) => {
                let why = format!("in a new session, because no model could pick one: {error}");
                return self.place(name, waiting, Place::New, Some(why)).await;
            }
        };
        if let Some(place) = dispatch::picked(&decision, &recent) {
            let why = decision.reason.map(|why| format!("picked: {why}"));
            return self.place(name, waiting, place, why).await;
        }
        let was_there = self.store.change(|state| {
            let entry = state.automations.get_mut(name);
            let at = entry.and_then(|entry| {
                let at = entry.line.iter().position(|kept| kept == waiting)?;
                entry.line.remove(at)
            });
            at.is_some()
        });
        if !was_there.await? {
            return Ok(());
        }
        let (outcome, why) = dispatch::passed_over(decision.reason.as_deref());
        let line = Line::skipped(waiting.due, By::Check, outcome, why).about(Some(item));
        let line = Line {
            cost_micros: spent.cost_micros,
            tokens: spent.tokens,
            what: waiting.fix.as_ref().map(Fix::what),
            ..line
        };
        self.store.log(name, &line).await
    }

    /// Write down that `waiting` goes to `place`, because of `note`.
    async fn place(
        &self,
        name: &str,
        waiting: &Waiting,
        place: Place,
        note: Option<String>,
    ) -> Result<(), StateError> {
        let placed = self.store.change(|state| {
            let entry = state.automations.get_mut(name);
            let line = entry.map(|entry| &mut entry.line);
            let kept = line.and_then(|line| line.iter_mut().find(|kept| *kept == waiting));
            if let Some(kept) = kept {
                kept.place = Some(place);
                kept.note = note;
            }
        });
        placed.await
    }

    /// Leave the branch alone that `waiting` was to fix. The owner hears of it when that is
    /// `news`, whatever they are told of otherwise.
    async fn give_up(
        &self,
        automation: &Automation,
        waiting: &Waiting,
        news: bool,
    ) -> Result<(), StateError> {
        let name = &automation.name;
        let why = format!("gave up after {TRIES} tries");
        let mut line = Line::skipped(waiting.due, By::Check, Outcome::GaveUp, why);
        line.what = waiting.fix.as_ref().map(Fix::what);
        let line = line.about(waiting.item.as_ref());
        self.store.log(name, &line).await?;
        if let Some(fix) = waiting.fix.as_ref().filter(|_| news) {
            let what = match fix.pull {
                Some(number) => format!("#{number}"),
                None => "It".to_owned(),
            };
            let checks = match fix.checks.is_empty() {
                true => String::new(),
                false => format!(": {}", fix.checks.join(", ")),
            };
            let title = format!("{name} gave up on {}", fix.branch);
            let line = format!("{what} still fails after {TRIES} tries{checks}");
            self.host.tell(&title, &line).await;
        }
        Ok(())
    }

    /// Start a run of `automation`. The inner error says why there is none.
    pub(crate) async fn start(
        &self,
        automation: &Automation,
        start: Start,
        now: &ZonedDateTime,
    ) -> Result<Result<SessionId, Kept>, StateError> {
        let name = &automation.name;
        let past_limits = start == Start::PastLimits;
        let was_on = match &start {
            Start::Due { since, .. } => Some(*since),
            _ => None,
        };
        let (due, waiting, place) = match start {
            Start::Due { first, place, .. } => (Some(first.due), *first, place),
            Start::ByOwner | Start::PastLimits => {
                let state = self.store.read()?;
                let entry = state.automations.get(name).cloned().unwrap_or_default();
                let mut waiting = Waiting::default();
                let place = place_of(automation, &entry, &waiting, false);
                let place = match place.unwrap_or(Place::New) {
                    Place::Session(session) => match self.host.glance(&session) {
                        RunGlance::Working | RunGlance::NeedsYou => return Ok(Err(Kept::Held)),
                        RunGlance::Gone => {
                            let why = "in a new session, because the one it goes on in is gone";
                            waiting.note = Some(why.to_owned());
                            Place::New
                        }
                        _ => Place::Session(session),
                    },
                    Place::New => Place::New,
                };
                (None, waiting, place)
            }
        };
        let into = match &place {
            Place::Session(session) => Some(session),
            Place::New => None,
        };
        let flow = automation.workflow.as_ref();
        let flow = match flow.map(|flow| flow.of(waiting.item.as_ref())).transpose() {
            Ok(flow) => flow,
            Err(why) => return Ok(Err(Kept::Refused(why))),
        };
        let outlook = match self.outlook_in(automation, into, flow.clone()).await {
            Ok(outlook) => outlook,
            Err(why) => return Ok(Err(Kept::Refused(why))),
        };
        // What the session has cost before is not this run's.
        let base = match into {
            Some(session) => match self.host.status(session, None).await {
                Ok(status) => spent_of(&status),
                // It is there, so this passes. What is due stays in line for it.
                Err(_) if was_on.is_some() => return Ok(Err(Kept::Held)),
                Err(error) => return Ok(Err(Kept::Refused(error.to_string()))),
            },
            None => Spent::default(),
        };
        let limits = automation.limits.of_a_run(outlook.priced);
        let most = Spent {
            cost_micros: limits.cost_micros.unwrap_or_default(),
            tokens: limits.tokens.unwrap_or_default(),
        };
        let started = now.timestamp();
        let Waiting {
            item,
            trigger,
            fix,
            note,
            ..
        } = waiting;
        // A stranger can have started it, or have written what it is about.
        let hears_one = item.as_ref().is_some_and(|item| item.by_stranger)
            || automation.checks.iter().any(Check::hears_strangers);
        let begun = self.store.change(|state| {
            state.turn_to(now.date());
            // What was due was so for the version that was on.
            if was_on.is_some_and(|since| state.on_since(name, since).is_none()) {
                return Err(Kept::Held);
            }
            let entry = state.automations.get(name);
            let since = entry.map(|entry| entry.since).unwrap_or_default();
            let approved = entry.and_then(|entry| entry.approved.as_ref());
            // A session that is there has the definition that it began with.
            let agent = approved.map(|approved| &approved.agent_sha256);
            if into.is_none() && agent.is_some_and(|agent| *agent != outlook.agent_sha256) {
                return Err(Kept::Changed(Kept::AGENT, since));
            }
            let digest = outlook.workflow.as_ref().map(|workflow| &workflow.sha256);
            if approved.is_some_and(|approved| approved.workflow_sha256.as_ref() != digest) {
                return Err(Kept::Changed(Kept::WORKFLOW, since));
            }
            if entry.is_some_and(Entry::works) {
                return Err(Kept::Busy);
            }
            if entry.is_some_and(Entry::is_full_of_waiting) {
                return Err(Kept::TooManyWait);
            }
            if !past_limits {
                let room = state.has_room(name, most, &automation.limits, self.day_cost_micros);
                room.map_err(|full| Kept::Full {
                    full,
                    why: self.words(full, automation),
                    figures: self.figures(full, automation, state, most),
                })?;
            }
            let entry = state.automations.get(name);
            let tries = |fix: &Fix| entry?.tries.get(&fix.key).map(|tries| tries.runs + 1);
            let nth = fix.as_ref().and_then(tries);
            // Nor does one get the network that goes on where a stranger was heard.
            let by_stranger =
                hears_one || into.is_some_and(|session| state.strange.contains(session));
            // What a stranger had a say in is for no run that has the network.
            let last_answer = entry
                .filter(|entry| by_stranger || !entry.answer_by_stranger)
                .and_then(|entry| entry.answer.clone());
            state.begin(
                name,
                Run {
                    due,
                    item: item.clone(),
                    started,
                    session: None,
                    by_stranger,
                    turn: None,
                    base,
                    fix: fix.clone(),
                    nth,
                    note: note.clone(),
                    most,
                    counted: Spent::default(),
                    needs_you: false,
                    looked: started,
                },
                &automation.cwd,
                automation.worktree,
            );
            Ok((last_answer, by_stranger))
        });
        let (last_answer, by_stranger) = match begun.await? {
            Ok(begun) => begun,
            Err(Kept::Changed(what, since)) => {
                self.stop_since(name, since, what).await?;
                return Ok(Err(Kept::Changed(what, since)));
            }
            Err(kept) => return Ok(Err(kept)),
        };
        let of = AutomationRun::new(name.as_str())
            .with_item(item.as_ref().map(|item| item.id.clone()))
            .with_trigger(trigger);
        let terms = terms(automation)
            .with_offline(by_stranger)
            .with_limits(limits)
            .with_automation(Some(of.clone()));
        let title = title_of(automation, item.as_ref());
        let session = match into {
            Some(session) => {
                let terms = terms
                    .with_permissions(Some(outlook.permissions))
                    .with_tells(Some(tells(automation)));
                let beside = item
                    .iter()
                    .map(|item| OutsideText::new(FOUND, item.whole()));
                let input = Input::new(automation.task.as_str())
                    .with_terms(Some(terms))
                    .with_beside(beside.collect());
                let sent = self.host.send(session, input).await;
                sent.map(|turn| (session.clone(), Some(turn)))
            }
            None => {
                let digest = outlook.workflow.map(|workflow| workflow.sha256);
                let flow = flow.map(|flow| flow.with_sha256(digest));
                let request = request(automation).with_workflow(flow);
                let run = StartRun::new(request, of, automation.task.as_str())
                    .with_title(format!("{name}: {}", automation.description))
                    .with_terms(terms)
                    .with_last_answer(last_answer)
                    .with_item(item)
                    .with_tells(tells(automation));
                self.host.start(run).await.map(|session| (session, None))
            }
        };
        let is_new = into.is_none();
        let taken_in = self.store.change(|state| {
            // One that did not start is none of today's runs, whatever kept it.
            let Ok((session, turn)) = &session else {
                return state.undo(name, started);
            };
            let entry = state.automations.get(name);
            let goes_on = is_new && automation.goes_to == GoesTo::Continue;
            let goes_on = entry.filter(|_| goes_on);
            let began = Began {
                session: session.clone(),
                turn: turn.clone(),
                title,
                goes_on: goes_on.map(|entry| settings(automation, entry)),
            };
            state.began(name, started, began);
        });
        taken_in.await?;
        Ok(match session {
            Ok((session, _)) => Ok(session),
            Err(Error::Busy(_)) => Err(Kept::Held),
            Err(error) => Err(Kept::Refused(error.to_string())),
        })
    }

    /// What a run of `automation` would be, or why there cannot be one.
    pub(crate) async fn outlook(&self, automation: &Automation) -> Result<RunOutlook, String> {
        let into = match &automation.goes_to {
            GoesTo::Session(session) => match self.host.glance(session) {
                RunGlance::Gone => return Err(format!("there is no session {session}")),
                _ => Some(session),
            },
            _ => None,
        };
        let flow = automation.workflow.as_ref().map(Flow::outlook);
        self.outlook_in(automation, into, flow).await
    }

    /// What a run of `automation` would be in the session `into`, or in a new one that begins
    /// with `flow`.
    async fn outlook_in(
        &self,
        automation: &Automation,
        into: Option<&SessionId>,
        flow: Option<RunWorkflow>,
    ) -> Result<RunOutlook, String> {
        if let Err(error) = fs::read_dir(&automation.cwd) {
            let cwd = automation.cwd.display();
            return Err(match error.kind() {
                ErrorKind::NotFound | ErrorKind::NotADirectory => {
                    format!("its folder {cwd} is not there")
                }
                _ => format!("its folder {cwd} cannot be read: {error}"),
            });
        }
        let request = request(automation)
            .with_session(into.cloned())
            .with_workflow(flow);
        let outlook = self.host.outlook(&request).await;
        let outlook = outlook.map_err(|error| error.to_string())?;
        if !outlook.priced && automation.limits.tokens.is_none() {
            return Err(format!(
                "the price of {} is not known, so limits needs tokens and day_tokens",
                outlook.model
            ));
        }
        let mut watched = automation.checks.iter().filter_map(Check::github);
        if !outlook.sandboxed && watched.any(|watch| watch.anyone) {
            return Err(
                "by: anyone lets strangers write to a run, and there is no sandbox here to hold it"
                    .to_owned(),
            );
        }
        Ok(outlook)
    }

    /// Take in how the runs stand that have not ended.
    pub(crate) async fn settle(&self, now: &ZonedDateTime) -> Result<(), StateError> {
        let state = self.store.read()?;
        for (name, entry) in &state.automations {
            for run in &entry.runs {
                match &run.session {
                    Some(session) => self.settle_one(name, run, session, now).await?,
                    None => self.settle_start(name, entry, run, now).await?,
                }
            }
        }
        Ok(())
    }

    /// Look for the session of `run`, whose start nobody wrote down the end of. It has failed
    /// when there is none after a while.
    async fn settle_start(
        &self,
        name: &str,
        entry: &Entry,
        run: &Run,
        now: &ZonedDateTime,
    ) -> Result<(), StateError> {
        let since = now.timestamp().duration_since(run.started);
        if since <= LOST {
            return Ok(());
        }
        let item = run.item.as_ref();
        let of = AutomationRun::new(name).with_item(item.map(|item| item.id.clone()));
        let found = match SystemTime::try_from(run.started) {
            Ok(started) => self.host.begun(&of, started).await.ok().flatten(),
            Err(_) => None,
        };
        let known = |id: &SessionId| entry.recent.iter().any(|recent| recent.session == *id);
        if let Some(session) = found.filter(|id| !known(id)) {
            let standing = self.standing(name, Some(entry));
            let automation = standing.as_ref().and_then(Standing::automation);
            let goes_on = automation.filter(|read| read.goes_to == GoesTo::Continue);
            let title = automation.map(|read| title_of(read, item));
            let began = Began {
                session,
                turn: None,
                title: title.unwrap_or_else(|| name.to_owned()),
                goes_on: goes_on.map(|read| settings(read, entry)),
            };
            let began = self
                .store
                .change(|state| state.began(name, run.started, began));
            return began.await;
        }
        if since <= STARTING {
            return Ok(());
        }
        let is = |kept: &Run| kept.session.is_none() && kept.started == run.started;
        let why = "Servo was stopped while it began".to_owned();
        let end = End::new(Outcome::Failed, Some(why));
        self.over(name, run, is, end, now).await
    }

    async fn settle_one(
        &self,
        name: &str,
        run: &Run,
        session: &SessionId,
        now: &ZonedDateTime,
    ) -> Result<(), StateError> {
        let is = |kept: &Run| kept.session.as_ref() == Some(session);
        let status = match self.host.status(session, run.turn.as_ref()).await {
            Ok(status) => status,
            Err(error) => {
                // That nothing can say how it stands now does not end it. It goes on being the
                // one run at a time, and keeps its share of the day.
                let over = match self.host.glance(session) {
                    RunGlance::Gone => true,
                    RunGlance::Over => now.timestamp().duration_since(run.looked) > UNREAD,
                    _ => false,
                };
                if !over {
                    return Ok(());
                }
                let end = End {
                    spent: run.counted,
                    ..End::new(Outcome::Failed, Some(error.to_string()))
                };
                return self.over(name, run, is, end, now).await;
            }
        };
        let spent = spent_of(&status).less(run.base);
        if !status.commits.is_empty() {
            let made = self
                .store
                .change(|state| state.made(&status.commits, now.timestamp()));
            made.await?;
        }
        let end = match status.state {
            RunState::Working | RunState::NeedsYou => {
                let needs_you = status.state == RunState::NeedsYou;
                let goes_on = self.store.change(|state| {
                    state.turn_to(now.date());
                    state.goes_on(name, session, spent, needs_you, now.timestamp());
                });
                return goes_on.await;
            }
            RunState::Completed(answer) => {
                let (first, whole) = (answer.as_deref().and_then(first_line), answer.clone());
                let answered = self.store.change(|state| {
                    if let Some(entry) = state.automations.get_mut(name) {
                        entry.answer = answer.map(|answer| start_of(&answer, ANSWER_MAX));
                        entry.answer_by_stranger = run.by_stranger;
                    }
                });
                answered.await?;
                End {
                    answer: first,
                    whole,
                    ..End::new(Outcome::Completed, None)
                }
            }
            RunState::Stopped(why) => End::new(Outcome::Stopped, why),
            RunState::Failed(why) => End::new(Outcome::Failed, why),
            _ => End::new(Outcome::Failed, None),
        };
        if status.busy {
            // What it left at work would go on spending, and no limit holds a job. One that
            // cannot be stopped now is tried again at the next look.
            if self.host.stop(session).await.is_err() {
                return Ok(());
            }
        }
        self.over(name, run, is, End { spent, ..end }, now).await
    }

    /// The run of `name` that `is` the one has ended.
    async fn over(
        &self,
        name: &str,
        run: &Run,
        is: impl Fn(&Run) -> bool + Send,
        end: End,
        now: &ZonedDateTime,
    ) -> Result<(), StateError> {
        let there = self.store.file(name).exists();
        let ended = self.store.change(|state| {
            state.turn_to(now.date());
            let ended = state.ended(name, run.started, is, end.spent, now.timestamp());
            let Some(entry) = state.automations.get_mut(name) else {
                return false;
            };
            if let Some(session) = &run.session {
                let known = entry.recent.iter_mut().find(|one| one.session == *session);
                if let Some(known) = known {
                    known.at = now.timestamp();
                    known.outcome = Some(end.outcome);
                    let answer = end.whole.as_deref().map(str::trim);
                    known.answer = answer.map(|answer| answer.chars().take(RECENT_CHARS).collect());
                }
            }
            let gone = entry.runs.is_empty() && !there && !entry.on;
            // One that was removed is kept only until its last run has ended.
            if gone {
                state.automations.remove(name);
            }
            ended
        });
        let ended = ended.await?;
        // Another process can have been first.
        if !ended || !there {
            return Ok(());
        }
        let line = Line {
            at: run.started,
            by: run.due.map_or(By::Owner, |_| by(run.item.as_ref())),
            item: None,
            outcome: end.outcome,
            why: end.why,
            session: run.session.clone(),
            ended: Some(now.timestamp()),
            answer: end.answer,
            cost_micros: end.spent.cost_micros,
            tokens: end.spent.tokens,
            what: run.fix.as_ref().map(Fix::what),
            nth: run.nth,
            note: run.note.clone(),
        };
        let line = line.about(run.item.as_ref());
        self.store.log(name, &line).await
    }

    /// Turn `name` on with what was `approved`.
    pub(crate) async fn turn_on(
        &self,
        name: &str,
        approved: Approved,
        now: &ZonedDateTime,
    ) -> Result<(), StateError> {
        let forgotten = self.store.forget_old(name, now.timestamp());
        forgotten.map_err(|error| StateError::Io(self.store.dir(), error))?;
        let on = self
            .store
            .change(|state| state.turn_on(name, approved, now.timestamp()));
        on.await
    }

    /// Turn `name` off, as the owner says.
    pub(crate) async fn turn_off(&self, name: &str) -> Result<(), StateError> {
        let off = self.store.change(|state| {
            if let Some(entry) = state.automations.get_mut(name) {
                entry.turn_off(None);
            }
        });
        off.await
    }

    /// Turn `name` off because of `why`, and tell the owner, unless they have turned it on
    /// again after `since`.
    async fn stop_since(&self, name: &str, since: Timestamp, why: &str) -> Result<(), StateError> {
        let off = self.store.change(|state| {
            let entry = state.on_since(name, since);
            entry.map(|entry| entry.turn_off(Some(why.to_owned())))
        });
        if off.await?.is_some() {
            self.tell_off(name, why).await;
        }
        Ok(())
    }

    async fn tell_off(&self, name: &str, why: &str) {
        let line = format!("Turned off: {why}");
        self.host.tell(&title(name), &line).await;
    }

    /// Turn off an automation that has no time left since it was turned on at `since`, once
    /// its last run is over.
    async fn retire(&self, name: &str, since: Timestamp) -> Result<(), StateError> {
        let off = self.store.change(|state| {
            let entry = state.on_since(name, since);
            if let Some(entry) = entry.filter(|e| e.line.is_empty() && e.runs.is_empty()) {
                entry.turn_off(Some("it has run, and has no other time".to_owned()));
            }
        });
        off.await
    }

    /// Tell the owner that a run did not start, once for each reason.
    async fn tell_of(
        &self,
        automation: &Automation,
        kept: &Kept,
        now: &ZonedDateTime,
    ) -> Result<(), StateError> {
        let name = &automation.name;
        let line = kept.to_string();
        let news = self.store.change(|state| match kept {
            // They were told as it was turned off.
            Kept::Changed(..) => false,
            Kept::Full {
                full: Full::All, ..
            } => state.told.replace(now.date()) != Some(now.date()),
            Kept::Full { .. } => match state.automations.get_mut(name) {
                Some(entry) => entry.told.replace(now.date()) != Some(now.date()),
                None => false,
            },
            _ => match state.automations.get_mut(name) {
                Some(entry) => entry.problem.replace(line.clone()).as_ref() != Some(&line),
                None => false,
            },
        });
        if news.await? && automation.tell != Tell::Never {
            let line = format!("Did not run: {line}");
            self.host.tell(&title(name), &line).await;
        }
        Ok(())
    }

    fn words(&self, full: Full, automation: &Automation) -> String {
        let limits = &automation.limits;
        let what = match full {
            Full::Own("day_runs") => format!("its limit of {} runs", limits.day_runs),
            Full::Own("day_tokens") => {
                let most = limits.day_tokens.unwrap_or_default();
                format!("its limit of {most} tokens")
            }
            Full::Own(_) => format!("its limit of {}", dollars(limits.day_cost_micros)),
            Full::All => format!(
                "the limit of {} for all automations",
                dollars(self.day_cost_micros)
            ),
        };
        format!("{what} for a day leaves no room for another run until midnight")
    }

    /// The same in the numbers of today, for an owner who is about to go past the limit with
    /// a run that can come to `most`.
    fn figures(&self, full: Full, automation: &Automation, state: &State, most: Spent) -> String {
        let (name, limits) = (&automation.name, &automation.limits);
        let own = state
            .automations
            .get(name)
            .map(Entry::taken)
            .unwrap_or_default();
        let tokens = |count: u64| format!("{count} tokens");
        let (whose, day, today, run) = match full {
            Full::Own("day_runs") => {
                let times = match limits.day_runs {
                    1 => "once".to_owned(),
                    count => format!("{count} times"),
                };
                return format!("{name} can run {times} a day, and has today.");
            }
            Full::Own("day_tokens") => (
                name.as_str(),
                tokens(limits.day_tokens.unwrap_or_default()),
                tokens(own.tokens),
                tokens(most.tokens),
            ),
            Full::Own(_) => (
                name.as_str(),
                dollars(limits.day_cost_micros),
                dollars(own.cost_micros),
                dollars(most.cost_micros),
            ),
            Full::All => (
                "All automations together",
                dollars(self.day_cost_micros),
                dollars(state.taken().cost_micros),
                dollars(most.cost_micros),
            ),
        };
        format!("{whose} can use {day} a day. Today it is at {today}, and a run can use {run}.")
    }
}

/// What a run is started for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Start {
    /// What was first in line, and where it goes.
    Due {
        first: Box<Waiting>,
        place: Place,
        /// When the version was turned on that it was in line for.
        since: Timestamp,
    },
    /// The owner, inside the limits of the day.
    ByOwner,
    /// The owner, who was told that a limit of the day is reached. The limits of the run
    /// itself still hold.
    PastLimits,
}

/// What starts a run that the owner did not, and that is for `item` if a check does.
fn by(item: Option<&RunItem>) -> By {
    item.map_or(By::Time, |_| By::Check)
}

/// What is to be done about a line.
enum Next {
    /// Nobody waits in it, or nobody can start.
    Nothing,
    /// A model has to say where this one goes.
    Pick(Waiting),
    /// This one is for a branch that had all its tries, which the owner may have been told.
    GivesUp(Waiting, bool),
    Start(Waiting, Place),
}

/// Where `waiting` goes. `ours` says whether a run made the commit that it is about. `None` is
/// for a model to say.
fn place_of(
    automation: &Automation,
    entry: &Entry,
    waiting: &Waiting,
    ours: bool,
) -> Option<Place> {
    if waiting.place.is_some() {
        return waiting.place.clone();
    }
    // The session that broke it knows what it tried. A workflow is done with its session.
    let goes_on = ours && automation.workflow.is_none();
    let tries = waiting.fix.as_ref().filter(|_| goes_on);
    let tries = tries.and_then(|fix| entry.tries.get(&fix.key));
    if let Some(session) = tries.and_then(|tries| tries.session.clone()) {
        return Some(Place::Session(session));
    }
    match &automation.goes_to {
        GoesTo::New => Some(Place::New),
        GoesTo::Session(session) => Some(Place::Session(session.clone())),
        GoesTo::Continue => {
            let going = entry.going.as_ref();
            let going = going.filter(|going| going.settings == settings(automation, entry));
            Some(going.map_or(Place::New, |going| Place::Session(going.session.clone())))
        }
        GoesTo::Dispatch => waiting.item.is_none().then_some(Place::New),
    }
}

/// The settings that a session is made with. One with others is not gone on in.
fn settings(automation: &Automation, entry: &Entry) -> String {
    let approved = entry.approved.as_ref();
    let settings = serde_json::json!({
        "cwd": automation.cwd,
        "worktree": automation.worktree,
        "model": automation.model,
        "effort": automation.effort,
        "agent": automation.agent,
        "agent_sha256": approved.map(|approved| &approved.agent_sha256),
        "permissions": automation.permissions,
    });
    settings.to_string()
}

/// Whether something goes on waiting for a session that waits for the owner itself `since` then.
fn is_patient(on_ask: Asking, since: Timestamp, now: Timestamp) -> bool {
    match on_ask {
        Asking::Wait => true,
        Asking::Refuse => false,
        Asking::After(time) => now.duration_since(since).unsigned_abs() < time,
    }
}

/// What the session of `status` has cost by now.
fn spent_of(status: &RunStatus) -> Spent {
    Spent {
        cost_micros: status.cost_micros,
        tokens: status.tokens,
    }
}

fn tells(automation: &Automation) -> RunTells {
    match automation.tell {
        Tell::Always => RunTells::Always,
        Tell::Problems => RunTells::Problems,
        Tell::Never => RunTells::Never,
    }
}

/// Let go of those in the line of `entry` that `goes` says, because of `why`.
fn drop_from(entry: &mut Entry, goes: impl Fn(&Waiting) -> bool, why: &str) -> Vec<Line> {
    let line = std::mem::take(&mut entry.line);
    let (gone, kept): (Vec<_>, Vec<_>) = line.into_iter().partition(goes);
    entry.line = kept.into();
    let gone = gone.iter();
    gone.map(|old| {
        let item = old.item.as_ref();
        dropped(old.due, item, old.fix.as_ref(), why)
    })
    .collect()
}

/// The line of the log for something that left the line without a run.
fn dropped(due: Timestamp, item: Option<&RunItem>, fix: Option<&Fix>, why: &str) -> Line {
    let mut line = Line::skipped(due, by(item), Outcome::Skipped, why).about(item);
    line.what = fix.map(Fix::what);
    line
}

/// Let go of the oldest in a line that is too long, and say so in the log.
fn shorten(entry: &mut Entry) -> Vec<Line> {
    let over = entry.line.len().saturating_sub(LINE_MAX);
    let over = entry.line.drain(..over);
    over.map(|old| {
        let (item, why) = (old.item.as_ref(), "10 others were already waiting");
        dropped(old.due, item, old.fix.as_ref(), why)
    })
    .collect()
}

/// Whether a check of `automation` is to be made.
fn are_due(automation: &Automation, entry: &Entry, now: Timestamp) -> bool {
    // A time further off than a check can wait is from before the clock was set back.
    let far = |at: Timestamp| at.duration_since(now) > check::AHEAD;
    let due = entry.check_at.is_none_or(|at| at <= now || far(at));
    due && !automation.checks.is_empty()
}

/// How a run ended.
struct End {
    outcome: Outcome,
    why: Option<String>,
    /// The first line of its answer.
    answer: Option<String>,
    /// All of that.
    whole: Option<String>,
    spent: Spent,
}

impl End {
    fn new(outcome: Outcome, why: Option<String>) -> Self {
        Self {
            outcome,
            why,
            answer: None,
            whole: None,
            spent: Spent::default(),
        }
    }
}

/// What kept a run from starting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Kept {
    /// Something it depends on is not what was approved at this time: which, as a phrase.
    Changed(&'static str, Timestamp),
    /// A run of it works already.
    Busy,
    TooManyWait,
    /// The session that it goes on in is at work, or waits for the owner.
    Held,
    /// A limit of the day, in words, and in the numbers of today.
    Full {
        full: Full,
        why: String,
        figures: String,
    },
    /// Its session would not start, for this reason.
    Refused(String),
}

impl Kept {
    const AGENT: &'static str = "the agent it runs as has changed since you turned it on";
    const WORKFLOW: &'static str = "the workflow it starts has changed since you turned it on";

    fn outcome(&self) -> Outcome {
        match self {
            Self::Refused(_) => Outcome::Failed,
            _ => Outcome::Skipped,
        }
    }
}

impl std::fmt::Display for Kept {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Changed(what, _) => f.write_str(what),
            Self::Busy => f.write_str("a run of it is at work already"),
            Self::TooManyWait => f.write_str("5 runs of it already wait for you"),
            Self::Held => f.write_str("the session it goes on in is at work, or waits for you"),
            Self::Full { why, .. } | Self::Refused(why) => f.write_str(why),
        }
    }
}

pub(crate) fn title(name: &str) -> String {
    format!("Automation {name}")
}

/// What a run of `automation` is for, in a few words.
fn title_of(automation: &Automation, item: Option<&RunItem>) -> String {
    let title = item.map(|item| item.title.clone());
    title.unwrap_or_else(|| automation.description.clone())
}

/// The session that a run of `automation` gets.
fn request(automation: &Automation) -> RunRequest {
    RunRequest::new(&automation.cwd)
        .with_worktree(automation.worktree)
        .with_model(automation.model.clone())
        .with_effort(automation.effort.clone())
        .with_agent(automation.agent.clone())
        .with_permissions(automation.permissions)
}

fn terms(automation: &Automation) -> RunTerms {
    let millis = |time: Duration| u64::try_from(time.as_millis()).unwrap_or(u64::MAX);
    let (on_ask, timeout) = match automation.on_ask {
        Asking::Wait => (OnAsk::Wait, None),
        Asking::Refuse => (OnAsk::Refuse, None),
        Asking::After(time) => (OnAsk::Wait, Some(millis(time))),
    };
    RunTerms::default()
        .with_on_ask(Some(on_ask))
        .with_ask_timeout_ms(timeout)
        .with_max_active_ms(Some(millis(automation.limits.time)))
}

/// The next `count` times of `automation` after `now`, when it was turned on at `since`.
pub(crate) fn upcoming(
    automation: &Automation,
    since: Timestamp,
    now: &ZonedDateTime,
    count: usize,
) -> Vec<ZonedDateTime> {
    let mut times = Vec::new();
    let mut after = now.clone();
    while times.len() < count {
        let next = automation
            .on
            .iter()
            .filter_map(|on| on.next(since, &after))
            .min_by_key(|at| at.timestamp());
        let Some(next) = next else { break };
        after = next.clone();
        times.push(next);
    }
    times
}

/// The first line of an answer that says something, for lists.
fn first_line(answer: &str) -> Option<String> {
    let line = answer
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())?;
    Some(match line.char_indices().nth(LINE_CHARS) {
        Some((cut, _)) => format!("{}…", &line[..cut]),
        None => line.to_owned(),
    })
}

/// The first `most` bytes of `text`, up to a whole character.
fn start_of(text: &str, most: usize) -> String {
    text[..text.floor_char_boundary(most)].to_owned()
}

#[cfg(test)]
pub(crate) mod tests;
