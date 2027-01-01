//! What Servo keeps of the automations: which are on, what was approved, what waits, what
//! runs, and what the day came to.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use jiff::civil::Date;
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use servo_agent_plugin_sdk::helpers::files::{self, FileLock};
use servo_agent_plugin_sdk::{
    AUTOMATIONS_DIR, LOCK_SUFFIX, LOCKS_DIR, RunCommit, RunItem, SessionId, Sha256Hex, TurnId,
};

use crate::check::Branches;
use crate::check::script::Scripts;
use crate::limits::Limits;
use crate::log::{Line, Outcome};

const STATE_FILE: &str = "state.json";

/// How many runs of an automation wait in line.
pub(crate) const LINE_MAX: usize = 10;

/// How many runs of an automation may wait for the owner before no other starts.
pub(crate) const WAITING_MAX: usize = 5;

/// How long a change waits for the one before it. Each reads and writes one small file.
const PATIENCE: Duration = Duration::from_secs(10);
const NEXT_LOOK: Duration = Duration::from_millis(5);

/// The lock of the state and of the logs.
const LOCK: &str = "automations";

const VERSION: u32 = 1;

/// More than the state ever comes to.
const STATE_MAX: u64 = 64 * 1024 * 1024;

/// How many sessions of an automation a model picks from.
const RECENT_MAX: usize = 20;

/// How many sessions that heard a stranger are remembered, over all automations.
const STRANGE_MAX: usize = 1000;

/// How many runs a branch gets whose checks go on failing.
pub(crate) const TRIES: u32 = 3;

/// How long the tries for a branch are known, and the commits that runs made.
const FIXES_KNOWN: SignedDuration = SignedDuration::from_hours(30 * 24);

/// How many of those commits are known.
const MADE_MAX: usize = 1_000;

/// How long after a run something still counts as its work.
const AFTER: SignedDuration = SignedDuration::from_secs(60);

/// How far the start of a run's work is put back: a repository keeps whole seconds, and that
/// a run goes on is seen only at the next look.
const BEFORE: SignedDuration = SignedDuration::from_secs(10);

/// How long it is known when a run worked. No check waits longer than half of it.
const KNOWN: SignedDuration = SignedDuration::from_hours(48);

/// How old it may be when a run was last looked at. It is no reason to write before that.
const LOOKED: Duration = Duration::from_secs(60);

/// Everything that is kept.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct State {
    version: u32,
    pub(crate) automations: BTreeMap<String, Entry>,
    /// What all of them came to today.
    pub(crate) day: Day,
    /// The day on which the owner was told that the limit of all of them is reached.
    pub(crate) told: Option<Date>,
    /// When the owner last started Servo, and was told what ran before that.
    #[serde(default)]
    pub(crate) greeted: Option<Timestamp>,
    /// When runs worked, so that no check starts one for what another did.
    #[serde(default)]
    pub(crate) worked: Vec<Worked>,
    /// The commits that runs made, the oldest first.
    #[serde(default)]
    pub(crate) made: Vec<Made>,
    /// The sessions in which a run was that a stranger had a say in, the last one last. Each
    /// later run in one reads what is there.
    #[serde(default)]
    pub(crate) strange: Vec<SessionId>,
    /// What a later version of Servo keeps besides, which stays as it is.
    #[serde(flatten)]
    more: Map<String, Value>,
}

/// A commit that a run made.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Made {
    pub(crate) id: String,
    pub(crate) at: Timestamp,
}

/// A branch on GitHub whose checks fail.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Fix {
    /// What tells it from the branches of other repositories, and of forks.
    pub(crate) key: String,
    pub(crate) branch: String,
    /// The number of its pull request.
    pub(crate) pull: Option<u64>,
    /// The names of the checks that failed.
    pub(crate) checks: Vec<String>,
    /// Whether the commit has the owner's login on it. A run's commits have that too.
    pub(crate) own: bool,
}

impl Fix {
    /// The branch as the owner is told of it, such as `fix-timer (#371)`.
    pub(crate) fn name(&self) -> String {
        match self.pull {
            Some(number) => format!("{} (#{number})", self.branch),
            None => self.branch.clone(),
        }
    }

    /// What failed there, such as `#371 Lint failed`.
    pub(crate) fn what(&self) -> String {
        let failed = match self.checks.as_slice() {
            [] => "a check failed".to_owned(),
            [one] => format!("{one} failed"),
            more => format!("{} checks failed", more.len()),
        };
        match self.pull {
            Some(number) => format!("#{number} {failed}"),
            None => format!("{}: {failed}", self.branch),
        }
    }
}

/// The runs that a branch got since its checks failed first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Tries {
    pub(crate) fix: Fix,
    pub(crate) runs: u32,
    /// The session of the last one.
    pub(crate) session: Option<SessionId>,
    pub(crate) gave_up: bool,
    pub(crate) at: Timestamp,
}

/// The one session in which each run goes on, with the settings that it was made with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Going {
    pub(crate) session: SessionId,
    pub(crate) settings: String,
}

/// A session that a run of the automation had, for the model that picks one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Recent {
    pub(crate) session: SessionId,
    /// What its last run was for.
    pub(crate) title: String,
    pub(crate) at: Timestamp,
    /// Absent while that goes on.
    #[serde(default)]
    pub(crate) outcome: Option<Outcome>,
    /// How its last answer begins.
    #[serde(default)]
    pub(crate) answer: Option<String>,
}

/// Where a run goes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Place {
    /// A session of its own.
    New,
    Session(SessionId),
}

/// A time in which a run worked, from its start or from the owner's answer up to its end or
/// to its next question.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Worked {
    /// The automation, and when its run started.
    pub(crate) name: String,
    pub(crate) started: Timestamp,
    pub(crate) cwd: PathBuf,
    /// Whether the run has a worktree, and leaves the files of `cwd` alone.
    pub(crate) worktree: bool,
    pub(crate) from: Timestamp,
    /// Absent while it still does.
    pub(crate) to: Option<Timestamp>,
}

impl Worked {
    /// Whether what happened `at` a time may be its work.
    pub(crate) fn covers(&self, at: Timestamp) -> bool {
        let since = self.from.duration_since(at) <= BEFORE;
        since && self.to.is_none_or(|to| at.duration_since(to) <= AFTER)
    }

    /// Whether it worked in `folder`, in one below, or in one around it.
    pub(crate) fn is_at(&self, folder: &Path) -> bool {
        self.cwd.starts_with(folder) || folder.starts_with(&self.cwd)
    }
}

impl Default for State {
    fn default() -> Self {
        Self {
            version: VERSION,
            automations: BTreeMap::new(),
            day: Day::default(),
            told: None,
            greeted: None,
            worked: Vec::new(),
            made: Vec::new(),
            strange: Vec::new(),
            more: Map::new(),
        }
    }
}

/// What is kept of one automation.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Entry {
    pub(crate) on: bool,
    /// Why Servo turned it off, when it did.
    pub(crate) off_why: Option<String>,
    pub(crate) approved: Option<Approved>,
    /// When it was turned on, which `every` counts from.
    pub(crate) since: Timestamp,
    /// The times up to here were looked at.
    pub(crate) seen: Timestamp,
    /// When one of its checks is due next. Absent before the first.
    pub(crate) check_at: Option<Timestamp>,
    /// Why a check could not be made, which the owner is told once.
    pub(crate) check_problem: Option<String>,
    pub(crate) line: VecDeque<Waiting>,
    pub(crate) runs: Vec<Run>,
    pub(crate) day: Day,
    /// The day on which the owner was told that its limit is reached.
    pub(crate) told: Option<Date>,
    /// What kept its last run from starting, which the owner is told once.
    pub(crate) problem: Option<String>,
    /// What its last run answered.
    pub(crate) answer: Option<String>,
    /// Whether a stranger had a say in that run.
    pub(crate) answer_by_stranger: bool,
    /// The session that `goes_to: continue` made.
    pub(crate) going: Option<Going>,
    /// The sessions of its last runs, the oldest first.
    pub(crate) recent: Vec<Recent>,
    /// The branches whose checks fail, by their [`Fix::key`].
    pub(crate) tries: BTreeMap<String, Tries>,
    /// See [`State::more`].
    #[serde(flatten)]
    more: Map<String, Value>,
}

/// What the owner agreed to: the file as it was, and what else it depends on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Approved {
    pub(crate) text: String,
    /// The digest of the agent definition that it names.
    #[serde(default)]
    pub(crate) agent_sha256: Option<Sha256Hex>,
    /// The digest of the workflow that it starts.
    #[serde(default)]
    pub(crate) workflow_sha256: Option<Sha256Hex>,
    /// The scripts of its checks.
    #[serde(default)]
    pub(crate) scripts: Scripts,
    /// The program that has the login on GitHub, when a check needs that.
    #[serde(default)]
    pub(crate) gh: Option<PathBuf>,
}

/// A run that has yet to start.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Waiting {
    pub(crate) due: Timestamp,
    /// What a check found, when it is not for a time.
    #[serde(default)]
    pub(crate) item: Option<RunItem>,
    /// What kind of thing that is, in words that go on from "because of".
    #[serde(default)]
    pub(crate) trigger: Option<String>,
    /// The branch that it is to fix.
    #[serde(default)]
    pub(crate) fix: Option<Fix>,
    /// Where it goes, once a model has picked that, and why.
    #[serde(default)]
    pub(crate) place: Option<Place>,
    #[serde(default)]
    pub(crate) note: Option<String>,
    /// Since when the session that it goes to waits for the owner.
    #[serde(default)]
    pub(crate) held: Option<Timestamp>,
}

/// A run that has not ended.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Run {
    /// The time it is for. Absent for one that a person started.
    pub(crate) due: Option<Timestamp>,
    /// What it is for, when a check found something.
    #[serde(default)]
    pub(crate) item: Option<RunItem>,
    pub(crate) started: Timestamp,
    /// Absent until its session is there.
    pub(crate) session: Option<SessionId>,
    /// Whether a stranger had a say in it.
    #[serde(default)]
    pub(crate) by_stranger: bool,
    /// The turn it began with, in a session that was there before.
    #[serde(default)]
    pub(crate) turn: Option<TurnId>,
    /// What that session had cost before.
    #[serde(default)]
    pub(crate) base: Spent,
    /// The branch that it is to fix, and which try that is.
    #[serde(default)]
    pub(crate) fix: Option<Fix>,
    #[serde(default)]
    pub(crate) nth: Option<u32>,
    /// Why it went where it did, when there is something to say.
    #[serde(default)]
    pub(crate) note: Option<String>,
    /// What it may spend, and how much of that is counted already.
    pub(crate) most: Spent,
    pub(crate) counted: Spent,
    /// Whether all that is left of it waits for the owner.
    #[serde(default)]
    pub(crate) needs_you: bool,
    /// When it was last looked at how it stands.
    #[serde(default)]
    pub(crate) looked: Timestamp,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Spent {
    pub(crate) cost_micros: u64,
    pub(crate) tokens: u64,
}

impl Spent {
    fn add(&mut self, more: Self) {
        self.cost_micros = self.cost_micros.saturating_add(more.cost_micros);
        self.tokens = self.tokens.saturating_add(more.tokens);
    }

    pub(crate) fn less(self, other: Self) -> Self {
        Self {
            cost_micros: self.cost_micros.saturating_sub(other.cost_micros),
            tokens: self.tokens.saturating_sub(other.tokens),
        }
    }
}

/// What a day came to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Day {
    pub(crate) date: Option<Date>,
    pub(crate) spent: Spent,
    pub(crate) runs: u64,
    /// How often a model picked a session.
    #[serde(default)]
    pub(crate) asked: u64,
}

impl Day {
    /// The same day, or a new one with nothing in it.
    pub(crate) fn on(self, date: Date) -> Self {
        match self.date == Some(date) {
            true => self,
            false => Self {
                date: Some(date),
                ..Self::default()
            },
        }
    }
}

/// Why no run starts for the rest of a day.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Full {
    /// The automation has come to its own limit.
    Own(&'static str),
    /// All of them have come to theirs.
    All,
}

/// How a run began that [`State::begin`] set the share of aside.
#[derive(Debug)]
pub(crate) struct Began {
    pub(crate) session: SessionId,
    /// The turn it began with, in a session that was there before.
    pub(crate) turn: Option<TurnId>,
    /// What it is for.
    pub(crate) title: String,
    /// The settings that the session was made with, when the next run is to go on in it.
    pub(crate) goes_on: Option<String>,
}

impl Entry {
    /// Off from now on, because of `why` when the owner did not do it.
    pub(crate) fn turn_off(&mut self, why: Option<String>) {
        self.on = false;
        self.off_why = why;
        self.line.clear();
    }

    /// What the runs that have not ended may still spend.
    fn aside(&self) -> Spent {
        let mut aside = Spent::default();
        for run in &self.runs {
            aside.add(run.most.less(run.counted));
        }
        aside
    }

    /// What it spent today, and what its runs that have not ended may still.
    pub(crate) fn taken(&self) -> Spent {
        let mut taken = self.day.spent;
        taken.add(self.aside());
        taken
    }

    /// Whether a run of it works now, and not only waits for the owner.
    pub(crate) fn works(&self) -> bool {
        self.runs.iter().any(|run| !run.needs_you)
    }

    pub(crate) fn is_full_of_waiting(&self) -> bool {
        self.runs.len() >= WAITING_MAX
    }

    /// Take in that `session` had a run at `at` that was for `title`, or how that ended.
    pub(crate) fn had(&mut self, recent: Recent) {
        self.recent.retain(|old| old.session != recent.session);
        self.recent.push(recent);
        let more = self.recent.len().saturating_sub(RECENT_MAX);
        self.recent.drain(..more);
    }

    /// Take in how the branches of a repository stand at `now`.
    pub(crate) fn stand(&mut self, branches: &Branches, now: Timestamp) {
        let of = format!("{} ", branches.repository);
        self.tries.retain(|key, tries| {
            let gone = branches.there.as_ref().is_some_and(|t| !t.contains(key));
            let over = branches.passing.contains(key) || gone;
            let old = now.duration_since(tries.at) > FIXES_KNOWN;
            !(old || over && key.starts_with(&of))
        });
    }

    /// The branches that get no more runs.
    pub(crate) fn given_up(&self) -> impl Iterator<Item = &Tries> {
        self.tries.values().filter(|tries| tries.gave_up)
    }
}

impl State {
    /// Turn `name` on with what was `approved`.
    pub(crate) fn turn_on(&mut self, name: &str, approved: Approved, now: Timestamp) {
        let entry = self.automations.entry(name.to_owned()).or_default();
        entry.on = true;
        entry.off_why = None;
        entry.approved = Some(approved);
        entry.since = now;
        entry.seen = now;
        entry.line.clear();
        entry.problem = None;
        entry.check_at = None;
        entry.check_problem = None;
        entry.tries.clear();
    }

    /// `name`, if it is on and was turned on at `since`. Everything that was read before
    /// something else was waited for is about that version alone.
    pub(crate) fn on_since(&mut self, name: &str, since: Timestamp) -> Option<&mut Entry> {
        let entry = self.automations.get_mut(name);
        entry.filter(|entry| entry.on && entry.since == since)
    }

    /// Take in that a stranger had a say in a run in `session`.
    pub(crate) fn heard_a_stranger(&mut self, session: &SessionId) {
        self.strange.retain(|held| held != session);
        self.strange.push(session.clone());
        let more = self.strange.len().saturating_sub(STRANGE_MAX);
        self.strange.drain(..more);
    }

    pub(crate) fn turn_to(&mut self, today: Date) {
        self.day = self.day.on(today);
        for entry in self.automations.values_mut() {
            entry.day = entry.day.on(today);
        }
    }

    /// Whether the limits of today leave room for a run of `name` that may spend `most`.
    /// `all` is what all automations may cost in a day.
    pub(crate) fn has_room(
        &self,
        name: &str,
        most: Spent,
        limits: &Limits,
        all: u64,
    ) -> Result<(), Full> {
        let entry = self.automations.get(name);
        if entry.is_some_and(|entry| entry.day.runs >= limits.day_runs) {
            return Err(Full::Own("day_runs"));
        }
        let mut own = entry.map(Entry::taken).unwrap_or_default();
        own.add(most);
        if own.cost_micros > limits.day_cost_micros {
            return Err(Full::Own("day_cost"));
        }
        if limits.day_tokens.is_some_and(|day| own.tokens > day) {
            return Err(Full::Own("day_tokens"));
        }
        let mut every = self.taken();
        every.add(most);
        if every.cost_micros > all {
            return Err(Full::All);
        }
        Ok(())
    }

    /// What all automations spent today, and what their runs that have not ended may still.
    pub(crate) fn taken(&self) -> Spent {
        let mut taken = self.day.spent;
        for entry in self.automations.values() {
            taken.add(entry.aside());
        }
        taken
    }

    /// Set the share of a run of `name` in `cwd` aside, from now on.
    pub(crate) fn begin(&mut self, name: &str, run: Run, cwd: &Path, worktree: bool) {
        self.worked.push(Worked {
            name: name.to_owned(),
            started: run.started,
            cwd: cwd.to_path_buf(),
            worktree,
            from: run.started,
            to: None,
        });
        let entry = self.automations.entry(name.to_owned()).or_default();
        entry.day.runs += 1;
        self.day.runs += 1;
        entry.runs.push(run);
    }

    /// The run of `name` that was `started` then has its session. To say so twice is no harm.
    pub(crate) fn began(&mut self, name: &str, started: Timestamp, began: Began) {
        let Began {
            session,
            turn,
            title,
            goes_on,
        } = began;
        let Some(entry) = self.automations.get_mut(name) else {
            return;
        };
        let is = |run: &&mut Run| run.session.is_none() && run.started == started;
        let Some(run) = entry.runs.iter_mut().find(is) else {
            return;
        };
        run.session = Some(session.clone());
        run.turn = turn;
        let (by_stranger, fix) = (run.by_stranger, run.fix.clone());
        entry.problem = None;
        if let Some(settings) = goes_on {
            entry.going = Some(Going {
                session: session.clone(),
                settings,
            });
        }
        entry.had(Recent {
            session: session.clone(),
            title,
            at: started,
            outcome: None,
            answer: None,
        });
        if let Some(fix) = fix {
            let runs = entry.tries.get(&fix.key).map_or(0, |tries| tries.runs);
            let tries = Tries {
                runs: runs + 1,
                session: Some(session.clone()),
                gave_up: false,
                at: started,
                fix,
            };
            entry.tries.insert(tries.fix.key.clone(), tries);
        }
        if by_stranger {
            self.heard_a_stranger(&session);
        }
    }

    /// The run of `name` in `session` has come to `spent` by `now`, and works or waits for the
    /// owner. Nothing is changed when that is known.
    pub(crate) fn goes_on(
        &mut self,
        name: &str,
        session: &SessionId,
        spent: Spent,
        needs_you: bool,
        now: Timestamp,
    ) {
        let is = |run: &Run| run.session.as_ref() == Some(session);
        self.count(name, is, spent);
        let entry = self.automations.get_mut(name);
        let Some(run) = entry.and_then(|entry| entry.runs.iter_mut().find(|run| is(run))) else {
            return;
        };
        let (known, started) = (run.needs_you == needs_you, run.started);
        run.needs_you = needs_you;
        if !known || now.duration_since(run.looked).unsigned_abs() >= LOOKED {
            run.looked = now;
        }
        self.works(name, started, !needs_you, now);
    }

    /// The run of `name` that `is` the one has ended `now`. Whether it was still kept.
    pub(crate) fn ended(
        &mut self,
        name: &str,
        started: Timestamp,
        is: impl Fn(&Run) -> bool,
        spent: Spent,
        now: Timestamp,
    ) -> bool {
        self.count(name, &is, spent);
        let Some(entry) = self.automations.get_mut(name) else {
            return false;
        };
        let before = entry.runs.len();
        entry.runs.retain(|run| !is(run));
        let ended = entry.runs.len() < before;
        self.works(name, started, false, now);
        ended
    }

    /// Take in whether the run of `name` that was `started` then works `now`.
    pub(crate) fn works(&mut self, name: &str, started: Timestamp, works: bool, now: Timestamp) {
        let is = |worked: &Worked| worked.name == name && worked.started == started;
        let Some(last) = self.worked.iter_mut().rev().find(|worked| is(worked)) else {
            return;
        };
        match (last.to, works) {
            (None, false) => last.to = Some(now),
            (Some(_), true) => {
                let again = Worked {
                    from: now,
                    to: None,
                    ..last.clone()
                };
                self.worked.push(again);
            }
            _ => {}
        }
        let automations = &self.automations;
        self.worked.retain(|worked| {
            let recent = worked.to.is_none_or(|to| now.duration_since(to) < KNOWN);
            let entry = automations.get(&worked.name);
            // One that waits for the owner may work again.
            let goes_on = |entry: &Entry| entry.runs.iter().any(|r| r.started == worked.started);
            recent || entry.is_some_and(goes_on)
        });
    }

    /// Take in the `commits` that a run made.
    pub(crate) fn made(&mut self, commits: &[RunCommit], now: Timestamp) {
        let known: BTreeSet<&str> = self.made.iter().map(|made| made.id.as_str()).collect();
        let new = commits
            .iter()
            .filter(|new| !known.contains(new.id.as_str()));
        let mut new: Vec<_> = new
            .map(|new| Made {
                id: new.id.clone(),
                at: Timestamp::try_from(new.at).unwrap_or(now),
            })
            .collect();
        new.sort_by_key(|made| made.at);
        self.made.extend(new);
        self.made
            .retain(|made| now.duration_since(made.at) <= FIXES_KNOWN);
        let more = self.made.len().saturating_sub(MADE_MAX);
        self.made.drain(..more);
    }

    /// Whether a run made the commit `id`.
    pub(crate) fn is_made(&self, id: &str) -> bool {
        self.made.iter().any(|made| made.id == id)
    }

    /// The run of `name` that was `started` then did not begin, and is none of today's.
    pub(crate) fn undo(&mut self, name: &str, started: Timestamp) {
        let is = |worked: &Worked| worked.name == name && worked.started == started;
        self.worked.retain(|worked| !is(worked));
        self.day.runs = self.day.runs.saturating_sub(1);
        if let Some(entry) = self.automations.get_mut(name) {
            entry.day.runs = entry.day.runs.saturating_sub(1);
            let begun = |run: &Run| run.session.is_none() && run.started == started;
            entry.runs.retain(|run| !begun(run));
        }
    }

    /// Count `spent` toward today, for `name` besides its runs.
    pub(crate) fn pay(&mut self, name: &str, spent: Spent) {
        if let Some(entry) = self.automations.get_mut(name) {
            entry.day.spent.add(spent);
        }
        self.day.spent.add(spent);
    }

    /// Take in what the run of `name` that `is` the one has spent by now.
    pub(crate) fn count(&mut self, name: &str, is: impl Fn(&Run) -> bool, spent: Spent) {
        let Some(entry) = self.automations.get_mut(name) else {
            return;
        };
        let Some(run) = entry.runs.iter_mut().find(|run| is(run)) else {
            return;
        };
        let more = spent.less(run.counted);
        run.counted.add(more);
        entry.day.spent.add(more);
        self.day.spent.add(more);
    }
}

/// Where the state and the files of the automations are.
#[derive(Clone, Debug)]
pub(crate) struct Store {
    home: PathBuf,
}

/// Why the state cannot be used.
#[derive(Debug)]
pub(crate) enum StateError {
    Io(PathBuf, io::Error),
    /// Its file is broken.
    Unreadable(PathBuf),
    /// A later version of Servo wrote it, which it is left for.
    Later(PathBuf),
}

impl StateError {
    /// Whether this process may not open it, as in the sandbox, which keeps it closed.
    pub(crate) fn is_closed(&self) -> bool {
        matches!(self, Self::Io(_, error) if error.kind() == io::ErrorKind::PermissionDenied)
    }
}

impl std::fmt::Display for StateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(path, error) => write!(f, "{} could not be used: {error}", path.display()),
            Self::Unreadable(path) => write!(
                f,
                "{} could not be read, so every automation is off until it is enabled again",
                path.display()
            ),
            Self::Later(path) => write!(
                f,
                "{} is from a later version of Servo; start that one, or update this one",
                path.display()
            ),
        }
    }
}

impl Store {
    pub(crate) fn new(home: impl Into<PathBuf>) -> Self {
        Self { home: home.into() }
    }

    /// Servo's own folder.
    pub(crate) fn home(&self) -> &Path {
        &self.home
    }

    pub(crate) fn dir(&self) -> PathBuf {
        self.home.join(AUTOMATIONS_DIR)
    }

    /// The file of the automation `name`.
    pub(crate) fn file(&self, name: &str) -> PathBuf {
        self.dir().join(format!("{name}.md"))
    }

    /// A change to it that was saved and not turned on.
    pub(crate) fn draft(&self, name: &str) -> PathBuf {
        self.dir().join(format!("{name}.new.md"))
    }

    /// The script `file` of the automations that name it.
    pub(crate) fn script(&self, file: &str) -> PathBuf {
        self.dir().join(file)
    }

    /// A change to it that was saved with an automation and not turned on.
    pub(crate) fn script_draft(&self, file: &str) -> PathBuf {
        self.dir().join(format!("{file}.new"))
    }

    /// Where the checks of `name` have what is their own.
    pub(crate) fn checks_dir(&self, name: &str) -> PathBuf {
        self.dir().join("checks").join(name)
    }

    pub(crate) fn state_file(&self) -> PathBuf {
        self.dir().join(STATE_FILE)
    }

    /// What is kept. Nothing is, before the first automation is saved.
    pub(crate) fn read(&self) -> Result<State, StateError> {
        #[derive(Deserialize)]
        struct Only {
            version: u32,
        }
        let path = self.state_file();
        let text = match files::read(&path, STATE_MAX) {
            Ok(Some(text)) => text,
            Ok(None) => return Ok(State::default()),
            Err(error) => return Err(StateError::Io(path, error)),
        };
        if serde_json::from_slice(&text).is_ok_and(|of: Only| of.version > VERSION) {
            return Err(StateError::Later(path));
        }
        match serde_json::from_slice::<State>(&text) {
            Ok(state) if state.version == VERSION => Ok(state),
            _ => Err(StateError::Unreadable(path)),
        }
    }

    /// Change what is kept, with no other process in between. A state that is broken is
    /// begun anew, with every automation off.
    pub(crate) async fn change<T>(
        &self,
        change: impl FnOnce(&mut State) -> T + Send,
    ) -> Result<T, StateError> {
        let lock = self.lock(LOCK).await?;
        self.change_held(&lock, change)
    }

    /// The same for a caller that is no async code.
    pub(crate) fn change_now<T>(
        &self,
        change: impl FnOnce(&mut State) -> T,
    ) -> Result<T, StateError> {
        let lock = self.lock_within(LOCK, PATIENCE)?;
        self.change_held(&lock, change)
    }

    fn change_held<T>(
        &self,
        _: &FileLock,
        change: impl FnOnce(&mut State) -> T,
    ) -> Result<T, StateError> {
        let (mut state, broken) = match self.read() {
            Ok(state) => (state, false),
            Err(StateError::Unreadable(_)) => (State::default(), true),
            Err(error) => return Err(error),
        };
        let before = state.clone();
        let made = change(&mut state);
        if broken || state != before {
            let text = serde_json::to_vec(&state).unwrap_or_default();
            self.write(&self.state_file(), &text)?;
        }
        Ok(made)
    }

    /// Add `line` to the log of `name`, with no other process in between.
    pub(crate) async fn log(&self, name: &str, line: &Line) -> Result<(), StateError> {
        let _lock = self.lock(LOCK).await?;
        self.add_line(name, line)
    }

    /// Hold the lock `name` until what is returned is dropped. No thread is kept waiting.
    pub(crate) async fn lock(&self, name: &str) -> Result<FileLock, StateError> {
        let started = Instant::now();
        loop {
            match self.lock_within(name, Duration::ZERO) {
                Err(StateError::Io(_, error))
                    if error.kind() == io::ErrorKind::TimedOut && started.elapsed() < PATIENCE => {}
                locked => return locked,
            }
            tokio::time::sleep(NEXT_LOOK).await;
        }
    }

    /// Hold the lock `name`, unless another process does.
    pub(crate) fn try_lock(&self, name: &str) -> Result<Option<FileLock>, StateError> {
        match self.lock_within(name, Duration::ZERO) {
            Ok(lock) => Ok(Some(lock)),
            Err(StateError::Io(_, error)) if error.kind() == io::ErrorKind::TimedOut => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn lock_within(&self, name: &str, limit: Duration) -> Result<FileLock, StateError> {
        let locks = self.home.join(LOCKS_DIR);
        let path = locks.join(format!("{name}{LOCK_SUFFIX}"));
        files::private_dir(&locks)
            .and_then(|()| files::lock(&path, limit))
            .map_err(|error| StateError::Io(path, error))
    }

    /// Put `bytes` in place of `path` in one step.
    pub(crate) fn write(&self, path: &Path, bytes: &[u8]) -> Result<(), StateError> {
        files::private_dir(path.parent().unwrap_or(&self.home))
            .and_then(|()| files::replace(path, bytes))
            .map_err(|error| StateError::Io(path.to_path_buf(), error))
    }

    /// The names of the automations that have a file, in order.
    pub(crate) fn names(&self) -> Result<Vec<String>, StateError> {
        let dir = self.dir();
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(StateError::Io(dir, error)),
        };
        let mut names: Vec<String> = entries
            .flatten()
            .filter_map(|entry| {
                let file = entry.file_name().into_string().ok()?;
                let name = file.strip_suffix(".md")?;
                crate::file::check_name(name).ok().map(|()| name.to_owned())
            })
            .collect();
        names.sort();
        Ok(names)
    }

    /// The text of the file at `path`, or `None` when it is not there. A link is refused, as
    /// is a file too large to be an automation, which is said in words.
    pub(crate) fn text(&self, path: &Path) -> Result<Option<String>, String> {
        read_text(path)
    }
}

/// See [`Store::text`].
pub(crate) fn read_text(path: &Path) -> Result<Option<String>, String> {
    let cannot = |why: &dyn std::fmt::Display| format!("{} {why}", path.display());
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(cannot(&format_args!("could not be read: {error}"))),
    };
    if !meta.is_file() {
        return Err(cannot(&"is not a file, or is a link to one"));
    }
    if meta.len() > crate::file::FILE_MAX as u64 {
        let most = crate::file::FILE_MAX / 1024;
        return Err(cannot(&format_args!("is larger than {most} KiB")));
    }
    let text =
        fs::read(path).map_err(|error| cannot(&format_args!("could not be read: {error}")))?;
    String::from_utf8(text)
        .map(Some)
        .map_err(|_| cannot(&"is not text"))
}

#[cfg(test)]
mod tests;
