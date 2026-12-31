//! The automations for an app, which shows them on pages of its own.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use jiff::{Timestamp, ZonedDateTime};
use servo_agent_sdk::protocol::rpc::{
    AutomationDay, AutomationDetail, AutomationFound, AutomationLimits, AutomationOffer,
    AutomationOutcome, AutomationRan, AutomationScript, AutomationStart, AutomationTrial,
    AutomationTrigger, AutomationTurnedOn, AutomationWork, OwnAutomation, OwnAutomationState,
    OwnAutomations,
};
use servo_agent_sdk::{QuestionSection, SessionId, shown_path};
use sha2::{Digest as _, Sha256};

use crate::check::script::{self, Script};
use crate::check::{Check, Source};
use crate::desk::Standing;
use crate::file::Automation;
use crate::limits::Limits;
use crate::listing::rfc3339;
use crate::log::{Line, Outcome};
use crate::manage::{Automations, Listed, NotStarted, Proposal};
use crate::state::{Approved, Day};
use crate::words::{sections, warning, when};

/// How many lines of its log an automation is shown with.
const RUNS: usize = 30;

/// The sections that a page of its own says in another way.
const SAID_APART: [&str; 4] = ["Task", "Workflow", "Its steps", "What it can cost"];

impl Automations {
    /// All of them, for a list.
    ///
    /// # Errors
    ///
    /// When what is kept of them cannot be read.
    pub async fn own(&self, now: &ZonedDateTime) -> Result<OwnAutomations, String> {
        let (all, today) = self.all(now).await?;
        let each = all.iter().map(|listed| own(listed, now)).collect();
        Ok(OwnAutomations::new(
            each,
            day(&today),
            self.desk.day_cost_micros,
        ))
    }

    /// Everything about `name`.
    ///
    /// # Errors
    ///
    /// When there is no such automation, or what is kept of it cannot be read.
    pub async fn detail(
        &self,
        name: &str,
        now: &ZonedDateTime,
    ) -> Result<AutomationDetail, String> {
        let listed = self.one(name, now).await?;
        let home = self.desk.host.user_home();
        let file = shown_path(&self.desk.store.file(name), home.as_deref());
        let approved = listed.entry.approved.is_some();
        let since = (approved && listed.entry.since > Timestamp::UNIX_EPOCH)
            .then(|| stamp(listed.entry.since, now));
        let runs = listed.log.iter().take(RUNS);
        let detail = AutomationDetail::new(own(&listed, now), file)
            .with_approved_at(since)
            .with_has_change(listed.drafted)
            .with_runs(runs.map(|line| ran(line, now)).collect());
        let Some(read) = listed.standing.automation() else {
            return Ok(detail);
        };
        let outlook = self.desk.outlook(read).await;
        let mut facts = sections(
            read,
            &listed.scripts,
            outlook.as_ref().ok(),
            home.as_deref(),
            listed.entry.since.max(Timestamp::UNIX_EPOCH),
            now,
        );
        facts.retain(|section| {
            let title = section.title.as_str();
            !SAID_APART.contains(&title) && !title.starts_with("Script: ")
        });
        if let Err(why) = &outlook {
            let lines = vec![warning("Problem", why.clone())];
            facts.insert(0, QuestionSection::new("", lines));
        }
        let is_priced = outlook.as_ref().map_or(true, |outlook| outlook.priced);
        let scripts = listed.scripts.iter().map(|shown| {
            let language = script::language(&shown.file);
            AutomationScript::new(&shown.file, &shown.text, language)
        });
        let inputs = read.workflow.iter().flat_map(|flow| &flow.inputs);
        let inputs: BTreeMap<_, _> = inputs
            .map(|(name, values)| (name.clone(), values.join(", ")))
            .collect();
        Ok(detail
            .with_task(read.task.clone())
            .with_inputs(inputs)
            .with_scripts(scripts.collect())
            .with_facts(facts)
            .with_limits(Some(limits(&read.limits, is_priced))))
    }

    /// The title of what the run of `name` in `session` was for, when a check found something.
    #[must_use]
    pub fn item_of(&self, name: &str, session: &SessionId) -> Option<String> {
        self.file(name).ok()?;
        let state = self.state().ok()?;
        let running = state.automations.get(name).into_iter();
        let running = running.flat_map(|entry| &entry.runs);
        let mut running = running.filter(|run| run.session.as_ref() == Some(session));
        if let Some(run) = running.next() {
            return run.item.as_ref().map(|item| item.title.clone());
        }
        let log = self.desk.store.read_log(name).ok()?;
        let line = log
            .into_iter()
            .rfind(|line| line.session.as_ref() == Some(session))?;
        line.item.map(|item| item.title)
    }

    /// What the owner has to see before `name` is on, with a change to it when one waits.
    ///
    /// # Errors
    ///
    /// When there is no such automation, or it cannot run as it is.
    pub async fn offer(&self, name: &str, now: &ZonedDateTime) -> Result<AutomationOffer, String> {
        let proposal = self.saved(name, now).await?;
        let listed = self.one(name, now).await?;
        let before = listed.entry.approved.as_ref();
        let had = before.map_or_else(Vec::new, |approved| self.hosts(name, &approved.text));
        let mut new = self.hosts(name, proposal.written());
        // One that was never on reaches nothing that is new.
        new.retain(|host| before.is_some() && !had.contains(host));
        Ok(AutomationOffer::new(proposal.digest(), proposal.page().clone()).with_new_hosts(new))
    }

    /// Turn `name` on as the owner saw it with `digest`, or without one as they approved it.
    ///
    /// # Errors
    ///
    /// When it is something else by now, or cannot be turned on.
    pub async fn turn_on_seen(
        &self,
        name: &str,
        digest: Option<&str>,
        now: &ZonedDateTime,
    ) -> Result<AutomationTurnedOn, String> {
        let proposal = self.saved(name, now).await?;
        match digest {
            Some(digest) => proposal.was_seen(digest)?,
            None => {
                let listed = self.one(name, now).await?;
                let approved = listed.entry.approved.as_ref();
                if !approved.is_some_and(|approved| proposal.is_what(approved)) {
                    return Err(format!(
                        "{name} is not what you approved, so look at it before you turn it on"
                    ));
                }
            }
        }
        let says = self.turn_on(&proposal, now).await?;
        Ok(AutomationTurnedOn::new(says))
    }

    /// Start a run of `name` now. A limit of the day that is reached is an answer, because the
    /// owner can go past it.
    ///
    /// # Errors
    ///
    /// When it is not what the owner approved, or something else keeps it from starting.
    pub async fn start_now(
        &self,
        name: &str,
        past_limits: bool,
        now: &ZonedDateTime,
    ) -> Result<AutomationStart, String> {
        match self.run(name, past_limits, now).await {
            Ok(session) => Ok(AutomationStart::started(session)),
            Err(NotStarted::Full(why)) => Ok(AutomationStart::full(why)),
            Err(NotStarted::Kept(why)) => Err(why),
        }
    }

    /// Ask each check of `name` once. A script that the owner has not approved runs only when
    /// they saw it with `digest`.
    ///
    /// # Errors
    ///
    /// When there is no such automation, or the owner has to look at it first.
    pub async fn try_seen(
        &self,
        name: &str,
        digest: Option<&str>,
        now: &ZonedDateTime,
    ) -> Result<AutomationTrial, String> {
        // What was looked at has the change that waits in it, so that is what is tried.
        let seen = match digest {
            Some(digest) => {
                let proposal = self.saved(name, now).await?;
                proposal.was_seen(digest)?;
                Some(proposal)
            }
            None => None,
        };
        if seen.is_none() && self.unseen(name, now).await?.is_some() {
            return Err(format!(
                "you have not approved the script of {name}, so look at it before it runs"
            ));
        }
        let listed = self.one(name, now).await?;
        let home = self.desk.host.user_home();
        let read = match &seen {
            Some(seen) => Automation::parse(name, seen.written(), home.as_deref())?,
            None => listed
                .standing
                .automation()
                .cloned()
                .ok_or_else(|| format!("the file of {name} cannot be read"))?,
        };
        let tries = self.try_all(&listed, &read, seen.as_ref(), now).await?;
        let tried = tries.tried.iter().map(|(_, tried)| tried);
        let is_first = tried.clone().any(|tried| tried.first);
        let new = tried.clone().flat_map(|tried| &tried.new);
        let old = tried.flat_map(|tried| &tried.seen);
        let found = new
            .map(|item| AutomationFound::new(&item.title, true))
            .chain(old.map(|item| AutomationFound::new(&item.title, false)));
        Ok(AutomationTrial::new(found.collect(), tries.problems).with_is_first(is_first))
    }

    /// The hosts that the scripts of `text` reach. What cannot be read reaches none.
    fn hosts(&self, name: &str, text: &str) -> Vec<String> {
        let home = self.desk.host.user_home();
        let read = Automation::parse(name, text, home.as_deref());
        let checks = read.map(|read| read.checks).unwrap_or_default();
        let scripts = checks.iter().filter_map(Check::script);
        let mut hosts: Vec<String> = Vec::new();
        for host in scripts.flat_map(|Script { hosts, .. }| hosts) {
            if !hosts.contains(host) {
                hosts.push(host.clone());
            }
        }
        hosts
    }
}

impl Proposal {
    /// Names the file, the scripts, and the definitions that a yes to its page approves.
    fn digest(&self) -> String {
        let approved = self.approved();
        let mut hash = Sha256::new();
        // With its length, so that no part can pass for the end of another one.
        let mut add = |part: &str| {
            hash.update((part.len() as u64).to_le_bytes());
            hash.update(part.as_bytes());
        };
        add(&approved.text);
        let digests = [&approved.agent_sha256, &approved.workflow_sha256];
        for digest in digests {
            add(&digest.as_ref().map(ToString::to_string).unwrap_or_default());
        }
        let gh = approved.gh.as_ref().map(|gh| gh.display().to_string());
        add(&gh.unwrap_or_default());
        for (file, script) in &approved.scripts {
            add(file);
            add(&serde_json::to_string(script).unwrap_or_default());
        }
        let mut text = String::with_capacity(64);
        for byte in hash.finalize() {
            let _ = write!(text, "{byte:02x}");
        }
        text
    }

    fn was_seen(&self, digest: &str) -> Result<(), String> {
        match self.digest() == digest {
            true => Ok(()),
            false => Err(format!(
                "{} changed since you looked at it, so look at it again",
                self.name()
            )),
        }
    }

    /// Whether turning it on approves nothing that is not `approved` already.
    fn is_what(&self, approved: &Approved) -> bool {
        let now = self.approved();
        let same = |(file, script): (&String, &script::Approved)| {
            let was = approved.scripts.get(file);
            was.is_some_and(|was| was.is(script))
        };
        now.text == approved.text
            && now.agent_sha256 == approved.agent_sha256
            && now.workflow_sha256 == approved.workflow_sha256
            && now.scripts.iter().all(same)
    }
}

fn own(listed: &Listed, now: &ZonedDateTime) -> OwnAutomation {
    let approved = listed.entry.approved.is_some();
    let (state, why) = match &listed.standing {
        Standing::On(_) => (OwnAutomationState::On, None),
        Standing::Off(_, why) => (OwnAutomationState::Off, why.clone()),
        Standing::Changed(_, script) => {
            let what = script.as_deref().unwrap_or("Its file");
            let why = format!("{what} is not the one that you approved");
            (OwnAutomationState::Changed, Some(why))
        }
        Standing::Broken(why) => (OwnAutomationState::Broken, Some(why.clone())),
    };
    let runs = listed.entry.runs.iter().map(|run| {
        AutomationWork::new(run.session.clone(), stamp(run.started, now))
            .with_item(run.item.as_ref().map(|item| item.title.clone()))
            .with_needs_you(run.needs_you)
    });
    let is_known = matches!(state, OwnAutomationState::On | OwnAutomationState::Off);
    let checked = listed.checked.as_ref();
    let is_on = state == OwnAutomationState::On;
    let check_at = listed.entry.check_at.filter(|_| is_on);
    let said = OwnAutomation::new(&listed.name, state)
        .with_why(why)
        .with_trouble(
            listed
                .gave_up()
                .filter(|_| is_on)
                .or_else(|| listed.trouble()),
        )
        .with_needs_you(listed.needs_owner())
        .with_is_approved(approved && is_known)
        .with_next(listed.next.iter().map(rfc3339).collect())
        .with_checked_at(checked.map(|(at, _)| stamp(*at, now)))
        .with_check_at(check_at.map(|at| stamp(at, now)))
        .with_running(runs.collect())
        .with_last(listed.last().map(|line| ran(line, now)))
        .with_today(day(&listed.entry.day.on(now.date())));
    let Some(read) = listed.standing.automation() else {
        return said;
    };
    said.with_about(read.description.clone())
        .with_trigger(trigger(read))
        .with_when(when(read))
        .with_cwd(Some(read.cwd.display().to_string()))
        .with_workflow(read.workflow.as_ref().map(|flow| flow.name.clone()))
}

fn trigger(read: &Automation) -> AutomationTrigger {
    let check = read.checks.first().filter(|_| read.on.is_empty());
    check.map_or(AutomationTrigger::Time, |check| match &check.source {
        Source::Git { .. } => AutomationTrigger::Git,
        Source::Files { .. } => AutomationTrigger::Files,
        Source::Session => AutomationTrigger::Session,
        Source::GitHub(_) => AutomationTrigger::Github,
        Source::Script(_) => AutomationTrigger::Script,
    })
}

fn ran(line: &Line, now: &ZonedDateTime) -> AutomationRan {
    let outcome = match line.outcome {
        Outcome::Completed => AutomationOutcome::Completed,
        Outcome::Stopped => AutomationOutcome::Stopped,
        Outcome::Failed => AutomationOutcome::Failed,
        Outcome::Skipped => AutomationOutcome::Skipped,
        Outcome::GaveUp => AutomationOutcome::GaveUp,
        Outcome::Ignored => AutomationOutcome::Ignored,
    };
    AutomationRan::new(stamp(line.at, now), outcome)
        .with_ended_at(line.ended.map(|at| stamp(at, now)))
        .with_item(line.item.as_ref().map(|item| item.title.clone()))
        .with_says(line.said())
        .with_session(line.session.clone())
        .with_cost_micros(line.cost_micros)
}

fn day(day: &Day) -> AutomationDay {
    AutomationDay::new(day.spent.cost_micros, day.spent.tokens, day.runs.into())
}

/// What it is held to. Where no price is known, that is its tokens and no cost.
fn limits(limits: &Limits, is_priced: bool) -> AutomationLimits {
    let time = u64::try_from(limits.time.as_millis()).unwrap_or(u64::MAX);
    AutomationLimits::new(limits.day_runs.into(), time)
        .with_cost_micros(is_priced.then_some(limits.cost_micros))
        .with_day_cost_micros(is_priced.then_some(limits.day_cost_micros))
        .with_tokens(limits.tokens.filter(|_| !is_priced))
        .with_day_tokens(limits.day_tokens.filter(|_| !is_priced))
}

fn stamp(at: Timestamp, now: &ZonedDateTime) -> String {
    rfc3339(&at.to_zoned_datetime(now.time_zone().clone()))
}

#[cfg(test)]
mod tests;
