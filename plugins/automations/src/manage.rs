//! What the owner does with their automations. `servo automation`, `/automation`, and the
//! model's `automation` command all come here.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use jiff::ZonedDateTime;
use servo_agent_sdk::{
    QuestionLine, QuestionPage, QuestionSection, RunHost, RunOutlook, SESSION_TMP_DIR,
    SESSIONS_DIR, SessionId,
};

use crate::desk::{Desk, Standing, upcoming};
use crate::file::{Automation, check_name};
use crate::log::Line;
use crate::state::{Approved, Day, Entry, State, StateError, Store};
use crate::words::{changes, note, past, plain, sections, time};

/// What the page says to an owner whose first automation it is.
const FIRST: &str = "Turning it on also installs a small background service, which goes again \
                     with the last one.";

/// What a new file has, for an editor.
const TEMPLATE: &str = "\
---
description: What it does, in one line
cwd: {cwd}
on:
  # The first is minutes, then hours, day of the month, month, and day of the week.
  - cron: \"0 9 * * 1-5\"
  # - every: 2h
  # - once: 2030-01-31T09:00
limits: { cost: 2, day_cost: 10, day_runs: 20, time: 1h }
---
Write here what it is to do, as you would tell Servo.
";

/// The automations of one owner.
#[derive(Clone, Debug)]
pub struct Automations {
    pub(crate) desk: Desk,
}

/// A version of an automation that the owner is asked about.
#[derive(Clone, Debug)]
pub struct Proposal {
    name: String,
    text: String,
    outlook: RunOutlook,
    /// Whether an earlier version is on meanwhile.
    runs_on: bool,
    page: QuestionPage,
}

impl Proposal {
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Everything that the owner has to have seen.
    #[must_use]
    pub fn page(&self) -> &QuestionPage {
        &self.page
    }

    /// The same as plain text.
    #[must_use]
    pub fn plain(&self) -> String {
        format!(
            "{}\n{}\n\n{}",
            self.page.path.join(" › "),
            self.page.about,
            plain(&self.page.sections)
        )
    }
}

/// An automation as a list has it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Listed {
    pub(crate) name: String,
    pub(crate) standing: Standing,
    pub(crate) entry: Entry,
    /// The next times, when it is on.
    pub(crate) next: Vec<ZonedDateTime>,
    /// The log, newest first.
    pub(crate) log: Vec<Line>,
    /// Whether a change was saved that is not on.
    pub(crate) drafted: bool,
}

impl Listed {
    /// Whether it does nothing until the owner looks at it.
    pub(crate) fn needs_owner(&self) -> bool {
        let stopped = matches!(&self.standing, Standing::Changed(_) | Standing::Broken(_));
        stopped || self.entry.runs.iter().any(|run| run.needs_you)
    }
}

impl Automations {
    /// The automations in Servo's home, of which all together may cost `day_cost_micros` in a
    /// day.
    ///
    /// # Errors
    ///
    /// When Servo's home is not known.
    pub fn new(host: Arc<dyn RunHost>, day_cost_micros: u64) -> servo_agent_sdk::Result<Self> {
        let store = Store::new(host.servo_home()?);
        Ok(Self {
            desk: Desk {
                store,
                host,
                day_cost_micros,
            },
        })
    }

    fn store(&self) -> &Store {
        &self.desk.store
    }

    /// Where the file of `name` is, whether or not it is there.
    ///
    /// # Errors
    ///
    /// When `name` cannot name an automation.
    pub fn file(&self, name: &str) -> Result<PathBuf, String> {
        check_name(name)?;
        Ok(self.store().file(name))
    }

    /// Write the new automation `name`, which is off, for the owner who wrote `text`.
    ///
    /// # Errors
    ///
    /// When there is one of that name, or it cannot be written.
    pub fn create(&self, name: &str, text: &str) -> Result<(), String> {
        let file = self.file(name)?;
        if fs::symlink_metadata(&file).is_ok() {
            return Err(format!("there is an automation {name} already"));
        }
        self.store().write(&file, text.as_bytes()).map_err(said)
    }

    /// What the file of a new automation begins as, for work in `cwd`.
    #[must_use]
    pub fn template(cwd: &str) -> String {
        TEMPLATE.replace("{cwd}", &serde_json::Value::from(cwd).to_string())
    }

    /// The folder that the commands of `session` have for temporary files.
    pub(crate) fn scratch(&self, session: &SessionId) -> PathBuf {
        let sessions = self.store().home().join(SESSIONS_DIR);
        sessions.join(session.as_str()).join(SESSION_TMP_DIR)
    }

    /// What is kept, or nothing when it cannot be read. Every automation is off then.
    fn state(&self) -> Result<State, String> {
        match self.store().read() {
            Ok(state) => Ok(state),
            Err(StateError::Unreadable(_)) => Ok(State::default()),
            Err(error) => Err(error.to_string()),
        }
    }

    /// Ask the owner about `text` as the automation `name`.
    ///
    /// # Errors
    ///
    /// When it cannot run as it is, or is on already.
    pub async fn propose(
        &self,
        name: &str,
        text: String,
        now: &ZonedDateTime,
    ) -> Result<Proposal, String> {
        let home = self.desk.host.user_home();
        let automation = Automation::parse(name, &text, home.as_deref())?;
        if upcoming(&automation, now.timestamp(), now, 1).is_empty() {
            return Err("it would never run, because its time has passed".to_owned());
        }
        let outlook = self.desk.outlook(&automation).await?;
        let state = self.state()?;
        let entry = state.automations.get(name);
        let approved = entry.and_then(|entry| entry.approved.as_ref());
        let runs_on = entry.is_some_and(|entry| entry.on)
            && matches!(self.desk.standing(name, entry), Some(Standing::On(_)));
        let same = approved.is_some_and(|approved| approved.text == text);
        let agent = approved.is_some_and(|approved| {
            approved.agent_sha256.is_some() && approved.agent_sha256 != outlook.agent_sha256
        });
        if runs_on && same && !agent {
            return Err(format!("{name} is on already, exactly as it is here"));
        }
        let saved = self.store().text(&self.store().file(name)).unwrap_or(None);
        let before = approved.map(|approved| &approved.text).or(saved.as_ref());

        let mut parts = Vec::new();
        let mut different = match before {
            Some(before) => changes(before, &text),
            None => Vec::new(),
        };
        if let Some(name) = automation.agent.as_ref().filter(|_| agent) {
            different.push(note(format!("The definition of the agent {name} changed.")));
        }
        if !different.is_empty() {
            if let Some(entry) = entry.filter(|_| runs_on) {
                let on = entry.since.to_zoned_datetime(now.time_zone().clone());
                different.push(note(format!(
                    "The version you approved on {} runs until you turn this one on.",
                    on.strftime("%b %-d")
                )));
            }
            parts.push(QuestionSection::new("What is different", different));
        }
        parts.extend(sections(
            &automation,
            Some(&outlook),
            home.as_deref(),
            now.timestamp(),
            now,
        ));
        if !state.automations.values().any(|entry| entry.on) {
            let first = match state.automations.is_empty() && self.names()?.is_empty() {
                true => format!("This is your first automation. {FIRST}"),
                false => FIRST.to_owned(),
            };
            let said = vec![
                QuestionLine::Text {
                    text: String::new(),
                },
                note(first),
            ];
            parts.push(QuestionSection::new("", said));
        }
        let what = match before {
            Some(_) => "Proposed change",
            None => "Proposed automation",
        };
        let path = vec![what.to_owned(), name.to_owned()];
        Ok(Proposal {
            name: name.to_owned(),
            text,
            outlook,
            runs_on,
            page: QuestionPage::new(path, automation.description, parts),
        })
    }

    /// Ask the owner about what is saved as `name`: a change to it, when there is one.
    ///
    /// # Errors
    ///
    /// When there is no such automation, or [`Automations::propose`] refuses it.
    pub async fn saved(&self, name: &str, now: &ZonedDateTime) -> Result<Proposal, String> {
        check_name(name)?;
        let store = self.store();
        let text = match store.text(&store.draft(name))? {
            Some(text) => text,
            None => store
                .text(&store.file(name))?
                .ok_or_else(|| unknown(name))?,
        };
        self.propose(name, text, now).await
    }

    /// Keep `proposal` for later. An earlier version that is on goes on.
    ///
    /// # Errors
    ///
    /// When it cannot be written.
    pub fn save(&self, proposal: &Proposal) -> Result<(), String> {
        let store = self.store();
        let bytes = proposal.text.as_bytes();
        if proposal.runs_on {
            let draft = store.draft(&proposal.name);
            return store.write(&draft, bytes).map_err(said);
        }
        self.put(proposal)?;
        let forgotten = store.change(|state| {
            // What was approved earlier is not in the file any more, and the owner knows.
            if let Some(entry) = state.automations.get_mut(&proposal.name) {
                entry.approved = None;
                entry.off_why = None;
                entry.on = false;
            }
        });
        forgotten.map_err(said)
    }

    /// Write `proposal` as the automation itself, in place of a change that waited.
    fn put(&self, proposal: &Proposal) -> Result<(), String> {
        let store = self.store();
        let file = store.file(&proposal.name);
        let bytes = proposal.text.as_bytes();
        store.write(&file, bytes).map_err(said)?;
        let _ = fs::remove_file(store.draft(&proposal.name));
        Ok(())
    }

    /// Save `proposal` and turn it on, with the service that starts it. Says when it runs next.
    ///
    /// # Errors
    ///
    /// When it cannot be written, or the service cannot be installed. It is off then.
    pub async fn turn_on(
        &self,
        proposal: &Proposal,
        now: &ZonedDateTime,
    ) -> Result<String, String> {
        self.put(proposal)?;
        let name = &proposal.name;
        let approved = Approved {
            text: proposal.text.clone(),
            agent_sha256: proposal.outlook.agent_sha256.clone(),
        };
        self.desk.turn_on(name, approved, now).map_err(said)?;
        // After it is on, because a service that finds none that is on goes away.
        let installed = {
            let _alone = self.store().lock(INSTALLING).map_err(said)?;
            self.desk.host.install_service().await
        };
        if let Err(error) = installed {
            let off = self.desk.turn_off(name, "", false).await;
            off.map_err(said)?;
            return Err(format!(
                "{name} is saved, and off, because its background service could not be \
                 installed: {error}"
            ));
        }
        let home = self.desk.host.user_home();
        let read = Automation::parse(name, &proposal.text, home.as_deref())?;
        let next = upcoming(&read, now.timestamp(), now, 1);
        Ok(next.first().map_or_else(String::new, |at| spoken(at, now)))
    }

    /// Turn `name` off. A run that is at work goes on. Whether it was on.
    ///
    /// # Errors
    ///
    /// When there is no such automation, or the state cannot be used.
    pub async fn turn_off(&self, name: &str) -> Result<bool, String> {
        let state = self.known(name)?;
        let on = state.automations.get(name).is_some_and(|entry| entry.on);
        self.desk.turn_off(name, "", false).await.map_err(said)?;
        self.rest().await?;
        Ok(on)
    }

    /// Take `name` away, with its log and what is kept of it. Its sessions stay.
    ///
    /// # Errors
    ///
    /// When there is no such automation, or it cannot be removed.
    pub async fn remove(&self, name: &str) -> Result<(), String> {
        self.known(name)?;
        let store = self.store();
        self.desk.turn_off(name, "", false).await.map_err(said)?;
        for path in [store.file(name), store.draft(name), store.log_file(name)] {
            match fs::remove_file(&path) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    return Err(format!("{} could not be removed: {error}", path.display()));
                }
                _ => {}
            }
        }
        let forgotten = store.change(|state| {
            // One with a run is kept until that has ended, for the limit of the day.
            let ended = |entry: &mut Entry| {
                entry.approved = None;
                entry.runs.is_empty()
            };
            if state.automations.get_mut(name).is_some_and(ended) {
                state.automations.remove(name);
            }
        });
        forgotten.map_err(said)?;
        self.rest().await
    }

    /// Start a run of `name` now, inside its limits.
    ///
    /// # Errors
    ///
    /// When it is not what the owner approved, or something keeps it from starting.
    pub async fn run(&self, name: &str, now: &ZonedDateTime) -> Result<SessionId, String> {
        self.known(name)?;
        self.desk.settle(now).await.map_err(said)?;
        let state = self.state()?;
        let entry = state.automations.get(name);
        let approved = entry.is_some_and(|entry| entry.approved.is_some());
        let automation = match self.desk.standing(name, entry) {
            Some(Standing::On(automation)) => automation,
            Some(Standing::Off(automation, _)) if approved => automation,
            Some(Standing::Broken(why)) => return Err(why),
            Some(Standing::Changed(_)) => {
                return Err(format!(
                    "the file of {name} is not the one you approved; turn it on to see what is \
                     different"
                ));
            }
            _ => {
                return Err(format!(
                    "{name} was never turned on, so you have not approved what it does"
                ));
            }
        };
        let started = self.desk.start(&automation, None, now).await;
        started.map_err(said)?.map_err(|kept| kept.to_string())
    }

    /// What the service does each time something is to be done.
    ///
    /// # Errors
    ///
    /// When the state cannot be used.
    pub async fn tick(&self, now: &ZonedDateTime) -> Result<(), String> {
        self.desk.tick(now).await.map_err(said)?;
        self.rest().await
    }

    /// Whether [`Automations::tick`] would do anything `now`.
    ///
    /// # Errors
    ///
    /// When the state cannot be used.
    pub fn wants(&self, now: &ZonedDateTime) -> Result<bool, String> {
        self.desk.wants(now).map_err(said)
    }

    /// Whether any is on, so that there has to be a service.
    ///
    /// # Errors
    ///
    /// When the state cannot be used.
    pub fn any_on(&self) -> Result<bool, String> {
        let state = self.state()?;
        Ok(state.automations.values().any(|entry| entry.on))
    }

    /// The folders that those which are on work in.
    ///
    /// # Errors
    ///
    /// When the state cannot be used.
    pub fn folders(&self) -> Result<Vec<PathBuf>, String> {
        let state = self.state()?;
        let standing = state.automations.iter().filter_map(|(name, entry)| {
            match self.desk.standing(name, Some(entry)) {
                Some(Standing::On(automation)) => Some(automation.cwd),
                _ => None,
            }
        });
        Ok(standing.collect())
    }

    /// Keep others from starting the service twice, until what is returned is dropped. `None`
    /// when one runs already.
    ///
    /// # Errors
    ///
    /// When the lock cannot be used.
    pub fn serve_alone(&self) -> Result<Option<fs::File>, String> {
        self.store().try_lock(SERVING).map_err(said)
    }

    /// Take the service away once nothing is on and nothing runs.
    async fn rest(&self) -> Result<(), String> {
        let _alone = self.store().lock(INSTALLING).map_err(said)?;
        let state = self.state()?;
        let busy = |entry: &Entry| entry.on || !entry.runs.is_empty();
        if state.automations.values().any(busy) {
            return Ok(());
        }
        let removed = self.desk.host.remove_service().await;
        removed.map_err(|error| format!("the background service could not be removed: {error}"))
    }

    /// What is kept, once it is sure that there is an automation `name`.
    fn known(&self, name: &str) -> Result<State, String> {
        let file = self.file(name)?;
        match fs::symlink_metadata(&file) {
            Ok(_) => self.state(),
            Err(_) => Err(unknown(name)),
        }
    }

    /// The names of all of them.
    ///
    /// # Errors
    ///
    /// When their folder cannot be read.
    pub fn names(&self) -> Result<Vec<String>, String> {
        self.store().names().map_err(said)
    }

    /// All of them as they stand, those that need the owner first.
    pub(crate) async fn all(&self, now: &ZonedDateTime) -> Result<(Vec<Listed>, Day), String> {
        self.look(now).await;
        let state = self.state()?;
        let mut all = Vec::new();
        for name in self.names()? {
            all.extend(self.listed(&name, &state, now)?);
        }
        all.sort_by_key(|listed| !listed.needs_owner());
        Ok((all, state.day.on(now.date())))
    }

    /// The one that is called `name`.
    pub(crate) async fn one(&self, name: &str, now: &ZonedDateTime) -> Result<Listed, String> {
        self.known(name)?;
        self.look(now).await;
        let listed = self.listed(name, &self.state()?, now)?;
        listed.ok_or_else(|| unknown(name))
    }

    /// Take in how the runs stand, so that a list is right also without the service. One that
    /// cannot be had now is shown as it was.
    async fn look(&self, now: &ZonedDateTime) {
        let _ = self.desk.settle(now).await;
    }

    fn listed(
        &self,
        name: &str,
        state: &State,
        now: &ZonedDateTime,
    ) -> Result<Option<Listed>, String> {
        let entry = state.automations.get(name);
        let Some(standing) = self.desk.standing(name, entry) else {
            return Ok(None);
        };
        let mut entry = entry.cloned().unwrap_or_default();
        entry.day = entry.day.on(now.date());
        let next = match &standing {
            Standing::On(automation) => upcoming(automation, entry.since, now, 3),
            _ => Vec::new(),
        };
        let mut log = self.store().read_log(name).map_err(said)?;
        log.reverse();
        Ok(Some(Listed {
            name: name.to_owned(),
            standing,
            entry,
            next,
            log,
            drafted: self.store().draft(name).exists(),
        }))
    }
}

/// The locks of the service: one is held as long as it runs, and one while it is installed or
/// taken away.
pub(crate) const SERVING: &str = "automations-service";
const INSTALLING: &str = "automations-installing";

fn said(error: StateError) -> String {
    error.to_string()
}

fn unknown(name: &str) -> String {
    format!("there is no automation {name}")
}

/// A time to come in a sentence, such as `Monday at 09:00`.
fn spoken(at: &ZonedDateTime, now: &ZonedDateTime) -> String {
    let days = (at.date() - now.date()).get_days();
    match days {
        0 => at.strftime("today at %H:%M").to_string(),
        1 => at.strftime("tomorrow at %H:%M").to_string(),
        2..7 => at.strftime("on %A at %H:%M").to_string(),
        _ => format!("on {}", at.strftime("%b %-d %Y at %H:%M")),
    }
}

/// When the last run was, for a list.
pub(crate) fn last(listed: &Listed, now: &ZonedDateTime) -> Option<String> {
    let line = listed.log.first()?;
    Some(format!("{}, {}", line.outcome.as_str(), past(line.at, now)))
}

/// When it runs next, or why it does not.
pub(crate) fn next(listed: &Listed, now: &ZonedDateTime) -> String {
    match &listed.standing {
        Standing::On(_) => match listed.next.first() {
            Some(at) => time(at, now),
            None => "No other time".to_owned(),
        },
        Standing::Off(_, None) => "Off".to_owned(),
        Standing::Off(_, Some(why)) => format!("Off: {why}"),
        Standing::Changed(_) => "Off: the file changed".to_owned(),
        Standing::Broken(_) => "Off: the file cannot be read".to_owned(),
    }
}

#[cfg(test)]
mod tests;
