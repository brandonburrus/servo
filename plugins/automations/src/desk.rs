//! What the service does each time it looks: which times have come, which runs have ended,
//! and which may start.

use std::fs;
use std::io::ErrorKind;
use std::sync::Arc;
use std::time::Duration;

use jiff::{SignedDuration, Timestamp, ZonedDateTime};
use servo_agent_sdk::{
    AutomationRun, OnAsk, RunGlance, RunHost, RunOutlook, RunRequest, RunState, RunTells, RunTerms,
    SessionId, StartRun,
};

use crate::file::{Asking, Automation, Missed, Tell};
use crate::limits::dollars;
use crate::log::{By, Line, Outcome};
use crate::state::{
    Approved, Entry, Full, LINE_MAX, Run, Spent, State, StateError, Store, Waiting,
};

/// How late a time may be looked at and still be on time.
const LATE: SignedDuration = SignedDuration::from_secs(60);

/// How long a session may take to start before the run counts as cut off.
const STARTING: SignedDuration = SignedDuration::from_secs(10 * 60);

/// How much of an answer the next run is told.
const ANSWER_MAX: usize = 4 * 1024;

/// How much of the first line of an answer the log keeps.
const LINE_CHARS: usize = 200;

/// How often what a run spent is taken in while it works.
const RECOUNT: SignedDuration = SignedDuration::from_secs(5 * 60);

/// The automations of one owner, with what starts their sessions.
#[derive(Clone)]
pub(crate) struct Desk {
    pub(crate) store: Store,
    pub(crate) host: Arc<dyn RunHost>,
    /// What all automations may cost in a day.
    pub(crate) day_cost_micros: u64,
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
    /// Its file is not the one that was approved.
    Changed(Box<Automation>),
    /// Its file cannot be read, for this reason.
    Broken(String),
}

impl Standing {
    pub(crate) fn automation(&self) -> Option<&Automation> {
        match self {
            Self::On(automation) | Self::Off(automation, _) | Self::Changed(automation) => {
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
            (Some(entry), Some(approved)) if approved.text == text => match entry.on {
                true => Standing::On(read),
                false => Standing::Off(read, entry.off_why.clone()),
            },
            (_, Some(_)) => Standing::Changed(read),
            _ => Standing::Off(read, None),
        })
    }

    /// Do all that there is to do `now`, and say when the next time comes, if one is known.
    pub(crate) async fn tick(&self, now: &ZonedDateTime) -> Result<Option<Timestamp>, StateError> {
        self.settle(now).await?;
        let mut next: Option<Timestamp> = None;
        let state = self.store.read()?;
        for (name, entry) in state.automations.iter().filter(|(_, entry)| entry.on) {
            let automation = match self.standing(name, Some(entry)) {
                Some(Standing::On(automation)) => automation,
                Some(Standing::Changed(_)) => {
                    let why = "its file has changed since you turned it on";
                    self.turn_off(name, why, true).await?;
                    continue;
                }
                Some(Standing::Broken(why)) => {
                    self.turn_off(name, &why, true).await?;
                    continue;
                }
                Some(Standing::Off(..)) => continue,
                None => {
                    self.turn_off(name, "its file is gone", true).await?;
                    continue;
                }
            };
            self.look(&automation, now)?;
            self.start_next(&automation, now).await?;
            let coming = upcoming(&automation, entry.since, now, 1);
            match coming.first() {
                Some(at) => {
                    let at = at.timestamp();
                    next = Some(next.map_or(at, |next| next.min(at)));
                }
                None => self.retire(name).await?,
            }
        }
        Ok(next)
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
                    .any(|on| on.due(entry.since, &seen, now).is_some());
            let starts = !entry.line.is_empty() && !entry.works() && !entry.is_full_of_waiting();
            let ended = entry.line.is_empty()
                && entry.runs.is_empty()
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
            return now.timestamp().duration_since(run.started) > STARTING;
        };
        match self.host.glance(session) {
            RunGlance::Working => run.needs_you || since > RECOUNT || looked.date() != now.date(),
            RunGlance::NeedsYou => !run.needs_you || looked.date() != now.date(),
            _ => true,
        }
    }

    /// Put the times that have come since the last look in line.
    fn look(&self, automation: &Automation, now: &ZonedDateTime) -> Result<(), StateError> {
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
            let late = now.timestamp().duration_since(due) > LATE;
            if late && automation.missed == Missed::Skip {
                return vec![(due, "the machine was off or asleep at that time")];
            }
            entry.line.push_back(Waiting { due, late });
            let over = entry.line.len().saturating_sub(LINE_MAX);
            let over = entry.line.drain(..over);
            over.map(|old| (old.due, "10 others were already waiting"))
                .collect()
        })?;
        for (due, why) in dropped {
            let line = Line::skipped(due, By::Time, Outcome::Skipped, why);
            self.store.log(name, &line)?;
        }
        Ok(())
    }

    /// Start the run that is first in line, unless one works or too many wait for the owner.
    async fn start_next(
        &self,
        automation: &Automation,
        now: &ZonedDateTime,
    ) -> Result<(), StateError> {
        let name = &automation.name;
        let first = self.store.change(|state| {
            let entry = state.automations.get_mut(name)?;
            if !entry.on || entry.works() || entry.is_full_of_waiting() {
                return None;
            }
            entry.line.pop_front()
        })?;
        let Some(first) = first else {
            return Ok(());
        };
        let due = first.due;
        match self.start(automation, Start::At(due), now).await? {
            Ok(_) => Ok(()),
            Err(kept) => {
                let line = Line::skipped(due, By::Time, kept.outcome(), kept.to_string());
                self.store.log(name, &line)?;
                self.tell_of(automation, &kept, now).await
            }
        }
    }

    /// Start a run of `automation`. The inner error says why there is none.
    pub(crate) async fn start(
        &self,
        automation: &Automation,
        start: Start,
        now: &ZonedDateTime,
    ) -> Result<Result<SessionId, Kept>, StateError> {
        let name = &automation.name;
        let outlook = match self.outlook(automation).await {
            Ok(outlook) => outlook,
            Err(why) => return Ok(Err(Kept::Refused(why))),
        };
        let limits = automation.limits.of_a_run(outlook.priced);
        let most = Spent {
            cost_micros: limits.cost_micros.unwrap_or_default(),
            tokens: limits.tokens.unwrap_or_default(),
        };
        let started = now.timestamp();
        let begun = self.store.change(|state| {
            state.turn_to(now.date());
            let entry = state.automations.get(name);
            let approved = entry.and_then(|entry| entry.approved.as_ref());
            if approved.is_some_and(|approved| approved.agent_sha256 != outlook.agent_sha256) {
                return Err(Kept::Changed);
            }
            if entry.is_some_and(Entry::works) {
                return Err(Kept::Busy);
            }
            if entry.is_some_and(Entry::is_full_of_waiting) {
                return Err(Kept::TooManyWait);
            }
            if start != Start::PastLimits {
                let room = state.has_room(name, most, &automation.limits, self.day_cost_micros);
                room.map_err(|full| Kept::Full {
                    full,
                    why: self.words(full, automation),
                    figures: self.figures(full, automation, state, most),
                })?;
            }
            state.begin(
                name,
                Run {
                    due: start.due(),
                    started,
                    session: None,
                    most,
                    counted: Spent::default(),
                    needs_you: false,
                    looked: started,
                },
            );
            Ok(state
                .automations
                .get(name)
                .and_then(|entry| entry.answer.clone()))
        })?;
        let last_answer = match begun {
            Ok(last_answer) => last_answer,
            Err(Kept::Changed) => {
                self.turn_off(name, Kept::CHANGED, true).await?;
                return Ok(Err(Kept::Changed));
            }
            Err(kept) => return Ok(Err(kept)),
        };
        let run = StartRun::new(
            request(automation),
            AutomationRun::new(name.as_str()),
            automation.task.as_str(),
        )
        .with_title(format!("{name}: {}", automation.description))
        .with_terms(terms(automation).with_limits(limits))
        .with_last_answer(last_answer)
        .with_tells(match automation.tell {
            Tell::Always => RunTells::Always,
            Tell::Problems => RunTells::Problems,
            Tell::Never => RunTells::Never,
        });
        let session = self.host.start(run).await;
        self.store.change(|state| {
            let Some(entry) = state.automations.get_mut(name) else {
                return;
            };
            let at = |run: &Run| run.session.is_none() && run.started == started;
            match &session {
                Ok(session) => {
                    entry.problem = None;
                    if let Some(run) = entry.runs.iter_mut().find(|run| at(run)) {
                        run.session = Some(session.clone());
                    }
                }
                Err(_) => entry.runs.retain(|run| !at(run)),
            }
        })?;
        Ok(session.map_err(|error| Kept::Refused(error.to_string())))
    }

    /// What a run of `automation` would be, or why there cannot be one.
    pub(crate) async fn outlook(&self, automation: &Automation) -> Result<RunOutlook, String> {
        if let Err(error) = fs::read_dir(&automation.cwd) {
            let cwd = automation.cwd.display();
            return Err(match error.kind() {
                ErrorKind::NotFound | ErrorKind::NotADirectory => {
                    format!("its folder {cwd} is not there")
                }
                _ => format!("its folder {cwd} cannot be read: {error}"),
            });
        }
        let outlook = self.host.outlook(&request(automation)).await;
        let outlook = outlook.map_err(|error| error.to_string())?;
        if !outlook.priced && automation.limits.tokens.is_none() {
            return Err(format!(
                "the price of {} is not known, so limits needs tokens and day_tokens",
                outlook.model
            ));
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
                    None if now.timestamp().duration_since(run.started) > STARTING => {
                        let is = |kept: &Run| kept.session.is_none() && kept.started == run.started;
                        let why = "Servo was stopped while it began".to_owned();
                        let end = End::new(Outcome::Failed, Some(why));
                        self.over(name, run, is, end, now)?;
                    }
                    None => {}
                }
            }
        }
        Ok(())
    }

    async fn settle_one(
        &self,
        name: &str,
        run: &Run,
        session: &SessionId,
        now: &ZonedDateTime,
    ) -> Result<(), StateError> {
        let is = |kept: &Run| kept.session.as_ref() == Some(session);
        let status = match self.host.status(session).await {
            Ok(status) => status,
            Err(error) => {
                let why = Some(error.to_string());
                let end = End::new(Outcome::Failed, why);
                let spent = run.counted;
                return self.over(name, run, is, End { spent, ..end }, now);
            }
        };
        let spent = Spent {
            cost_micros: status.cost_micros,
            tokens: status.tokens,
        };
        let end = match status.state {
            RunState::Working | RunState::NeedsYou => {
                let needs_you = status.state == RunState::NeedsYou;
                return self.store.change(|state| {
                    state.turn_to(now.date());
                    state.count(name, is, spent);
                    let entry = state.automations.get_mut(name);
                    let run = entry.and_then(|entry| entry.runs.iter_mut().find(|run| is(run)));
                    if let Some(run) = run {
                        run.needs_you = needs_you;
                        run.looked = now.timestamp();
                    }
                });
            }
            RunState::Completed(answer) => {
                let first = answer.as_deref().and_then(first_line);
                self.store.change(|state| {
                    if let Some(entry) = state.automations.get_mut(name) {
                        entry.answer = answer.map(|answer| start_of(&answer, ANSWER_MAX));
                    }
                })?;
                End {
                    answer: first,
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
        self.over(name, run, is, End { spent, ..end }, now)
    }

    /// The run of `name` that `is` the one has ended.
    fn over(
        &self,
        name: &str,
        run: &Run,
        is: impl Fn(&Run) -> bool,
        end: End,
        now: &ZonedDateTime,
    ) -> Result<(), StateError> {
        let there = self.store.file(name).exists();
        let ended = self.store.change(|state| {
            state.turn_to(now.date());
            state.count(name, &is, end.spent);
            let Some(entry) = state.automations.get_mut(name) else {
                return false;
            };
            let before = entry.runs.len();
            entry.runs.retain(|run| !is(run));
            let ended = entry.runs.len() < before;
            // One that was removed is kept only until its last run has ended.
            if entry.runs.is_empty() && !there && !entry.on {
                state.automations.remove(name);
            }
            ended
        })?;
        // Another process can have been first.
        if !ended || !there {
            return Ok(());
        }
        let line = Line {
            at: run.started,
            by: run.due.map_or(By::Owner, |_| By::Time),
            outcome: end.outcome,
            why: end.why,
            session: run.session.clone(),
            ended: Some(now.timestamp()),
            answer: end.answer,
            cost_micros: end.spent.cost_micros,
            tokens: end.spent.tokens,
        };
        self.store.log(name, &line)
    }

    /// Turn `name` on with what was `approved`.
    pub(crate) fn turn_on(
        &self,
        name: &str,
        approved: Approved,
        now: &ZonedDateTime,
    ) -> Result<(), StateError> {
        self.store.change(|state| {
            let entry = state.automations.entry(name.to_owned()).or_default();
            entry.on = true;
            entry.off_why = None;
            entry.approved = Some(approved);
            entry.since = now.timestamp();
            entry.seen = now.timestamp();
            entry.line.clear();
            entry.problem = None;
        })
    }

    /// Turn `name` off because of `why`, and tell the owner when they did not do it.
    pub(crate) async fn turn_off(
        &self,
        name: &str,
        why: &str,
        tell: bool,
    ) -> Result<(), StateError> {
        self.store.change(|state| {
            if let Some(entry) = state.automations.get_mut(name) {
                entry.on = false;
                entry.off_why = tell.then(|| why.to_owned());
                entry.line.clear();
            }
        })?;
        if tell {
            let line = format!("Turned off: {why}");
            self.host.tell(&title(name), &line).await;
        }
        Ok(())
    }

    /// Turn off an automation that has no time left, once its last run is over.
    async fn retire(&self, name: &str) -> Result<(), StateError> {
        self.store.change(|state| {
            if let Some(entry) = state.automations.get_mut(name)
                && entry.line.is_empty()
                && entry.runs.is_empty()
            {
                entry.on = false;
                entry.off_why = Some("it has run, and has no other time".to_owned());
            }
        })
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
            Kept::Changed => false,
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
        })?;
        if news && automation.tell != Tell::Never {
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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Start {
    /// The time at which it was due.
    At(Timestamp),
    /// The owner, inside the limits of the day.
    ByOwner,
    /// The owner, who was told that a limit of the day is reached. The limits of the run
    /// itself still hold.
    PastLimits,
}

impl Start {
    fn due(self) -> Option<Timestamp> {
        match self {
            Self::At(due) => Some(due),
            Self::ByOwner | Self::PastLimits => None,
        }
    }
}

/// How a run ended.
struct End {
    outcome: Outcome,
    why: Option<String>,
    /// The first line of its answer.
    answer: Option<String>,
    spent: Spent,
}

impl End {
    fn new(outcome: Outcome, why: Option<String>) -> Self {
        Self {
            outcome,
            why,
            answer: None,
            spent: Spent::default(),
        }
    }
}

/// What kept a run from starting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Kept {
    /// Something it depends on is not what was approved.
    Changed,
    /// A run of it works already.
    Busy,
    TooManyWait,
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
    const CHANGED: &'static str = "the agent it runs as has changed since you turned it on";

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
            Self::Changed => f.write_str(Self::CHANGED),
            Self::Busy => f.write_str("a run of it is at work already"),
            Self::TooManyWait => f.write_str("5 runs of it already wait for you"),
            Self::Full { why, .. } | Self::Refused(why) => f.write_str(why),
        }
    }
}

fn title(name: &str) -> String {
    format!("Automation {name}")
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
