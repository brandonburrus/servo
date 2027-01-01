//! What the owner does with their automations. `servo automation`, `/automation`, and the
//! model's `automation` command all come here.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use jiff::{Timestamp, ZonedDateTime};
use servo_agent_plugin_sdk::helpers::files::FileLock;
use servo_agent_plugin_sdk::protocol::rpc::AutomationNews;
use servo_agent_plugin_sdk::{
    BrowserCell, QuestionLine, QuestionPage, QuestionSection, Role, RunHost, RunOutlook, Runner,
    SESSION_TMP_DIR, SESSIONS_DIR, SessionId,
};

use crate::check::script::{self, Script, Scripts};
use crate::check::{Check, Last};
use crate::desk::{Desk, Kept, Standing, Start, upcoming};
use crate::file::{Automation, check_name};
use crate::log::{By, Line, Outcome};
use crate::state::{Approved, Day, Entry, State, StateError, Store, TRIES};
use crate::words::{Paint, changes, clock, note, past, printed, program, sections, time};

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
  # - git: { branch: main }
  # - files: { paths: [\"docs/**\"] }
  # - session: { ends: true }
  # - github: { repo: owner/name, event: ci_failed, mine: true }
  # - check: watch-prices.py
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
    /// The scripts of its checks, with what runs them.
    pub(crate) scripts: Scripts,
    /// The program that has the login on GitHub, when a check needs that.
    pub(crate) gh: Option<PathBuf>,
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

    /// Its file, whole.
    pub(crate) fn written(&self) -> &str {
        &self.text
    }

    /// What a yes to it approves.
    pub(crate) fn approved(&self) -> Approved {
        let workflow = self.outlook.workflow.as_ref();
        Approved {
            text: self.text.clone(),
            agent_sha256: self.outlook.agent_sha256.clone(),
            workflow_sha256: workflow.map(|workflow| workflow.sha256.clone()),
            scripts: self.scripts.clone(),
            gh: self.gh.clone(),
        }
    }

    /// Everything that the owner has to have seen.
    #[must_use]
    pub fn page(&self) -> &QuestionPage {
        &self.page
    }

    /// A script that no sandbox would hold here.
    pub(crate) fn unconfined(&self) -> Option<&str> {
        let mut scripts = self.scripts.iter();
        let (file, _) = scripts.find(|(_, script)| !script.runner.confined)?;
        Some(file)
    }

    /// The same as text, in the colors of `paint`.
    #[must_use]
    pub fn text(&self, paint: Paint<'_>) -> String {
        format!(
            "{}\n{}\n\n{}",
            paint(Role::Heading, &self.page.path.join(" › ")),
            paint(Role::Dim, &self.page.about),
            printed(&self.page.sections, paint)
        )
    }
}

/// Why a run that the owner asked for did not start.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum NotStarted {
    /// A limit of the day is reached, which the owner can go past. This says which one, and
    /// what still holds.
    Full(String),
    /// Anything else.
    Kept(String),
}

impl From<String> for NotStarted {
    fn from(why: String) -> Self {
        Self::Kept(why)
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
    /// Its scripts as they are saved, and what runs each when that was approved.
    pub(crate) scripts: Vec<Shown>,
    /// When its last check was, and how it went.
    pub(crate) checked: Option<(Timestamp, Last)>,
}

impl Listed {
    /// The last run, or what kept one from starting.
    pub(crate) fn last(&self) -> Option<&Line> {
        let mut log = self.log.iter();
        log.find(|line| !matches!(line.outcome, Outcome::Ignored | Outcome::GaveUp))
    }

    /// What keeps it from doing all of its work while it is on, in a few words for a list.
    pub(crate) fn trouble(&self) -> Option<String> {
        if !matches!(self.standing, Standing::On(_)) {
            return None;
        }
        let login = self.checked.as_ref().map(|(_, last)| last);
        if let Some(why) = login.and_then(Last::login) {
            return Some(why.to_owned());
        }
        match self.entry.given_up().count() {
            0 => None,
            1 => Some("Gave up on 1 branch".to_owned()),
            count => Some(format!("Gave up on {count} branches")),
        }
    }

    /// The branches that it leaves alone now, in words.
    pub(crate) fn gave_up(&self) -> Option<String> {
        let names: Vec<_> = self
            .entry
            .given_up()
            .map(|tries| tries.fix.name())
            .collect();
        let (branches, fail, them) = match names.as_slice() {
            [] => return None,
            [one] => (one.clone(), "fails", "It starts"),
            _ => (names.join(", "), "fail", "They start"),
        };
        Some(format!(
            "{branches} still {fail} after {TRIES} tries. {them} again once the checks pass, you push a \
             commit, or you turn the automation on again"
        ))
    }

    /// Whether it does nothing until the owner looks at it.
    pub(crate) fn needs_owner(&self) -> bool {
        let stopped = matches!(&self.standing, Standing::Changed(..) | Standing::Broken(_));
        stopped || self.trouble().is_some() || self.entry.runs.iter().any(|run| run.needs_you)
    }
}

impl Automations {
    /// The automations in Servo's home, of which all together may cost `day_cost_micros` in a
    /// day.
    ///
    /// # Errors
    ///
    /// When Servo's home is not known.
    pub fn new(
        host: Arc<dyn RunHost>,
        day_cost_micros: u64,
    ) -> servo_agent_plugin_sdk::Result<Self> {
        let store = Store::new(host.servo_home()?);
        Ok(Self {
            desk: Desk {
                store,
                host,
                day_cost_micros,
                awake_since: None,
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
    pub(crate) fn state(&self) -> Result<State, String> {
        match self.store().read() {
            Ok(state) => Ok(state),
            Err(StateError::Unreadable(_)) => Ok(State::default()),
            Err(error) => Err(error.to_string()),
        }
    }

    /// Ask the owner about `text` as the automation `name`, whose scripts `read` reads.
    ///
    /// # Errors
    ///
    /// When it cannot run as it is, or is on already.
    pub(crate) async fn propose(
        &self,
        name: &str,
        text: String,
        read: impl Fn(&str) -> Result<String, String>,
        now: &ZonedDateTime,
    ) -> Result<Proposal, String> {
        let home = self.desk.host.user_home();
        let automation = Automation::parse(name, &text, home.as_deref())?;
        let times = upcoming(&automation, now.timestamp(), now, 1);
        if times.is_empty() && automation.checks.is_empty() {
            return Err("it would never run, because its time has passed".to_owned());
        }
        let outlook = self.desk.outlook(&automation).await?;
        let mut scripts = Scripts::new();
        for Script { file, .. } in automation.checks.iter().filter_map(Check::script) {
            let text = read(file)?;
            let line = script::first_line(file, &text)?;
            let runner = self.desk.host.runner(line, &automation.cwd).await;
            let runner = runner.map_err(|error| format!("{file} cannot run: {error}"))?;
            scripts.insert(file.clone(), script::Approved { text, runner });
        }
        let gh = self.gh_of(&automation).await?;
        let state = self.state()?;
        let entry = state.automations.get(name);
        let approved = entry.and_then(|entry| entry.approved.as_ref());
        let runs_on = entry.is_some_and(|entry| entry.on)
            && matches!(self.desk.standing(name, entry), Some(Standing::On(_)));
        let same = approved.is_some_and(|approved| approved.text == text);
        let agent = approved.is_some_and(|approved| {
            approved.agent_sha256.is_some() && approved.agent_sha256 != outlook.agent_sha256
        });
        let digest = outlook.workflow.as_ref().map(|workflow| &workflow.sha256);
        let workflow = approved.is_some_and(|approved| {
            let was = approved.workflow_sha256.as_ref();
            was.is_some() && was != digest
        });
        let was = approved.map(|approved| &approved.scripts);
        let same_scripts = was.is_some_and(|was| {
            let is = |(file, script): (&String, &script::Approved)| {
                was.get(file).is_some_and(|was| was.is(script))
            };
            scripts.iter().all(is)
        });
        if runs_on && same && same_scripts && !agent && !workflow {
            return Err(format!("{name} is on already, exactly as it is here"));
        }
        let saved = self.store().text(&self.store().file(name)).unwrap_or(None);
        let before = approved.map(|approved| &approved.text).or(saved.as_ref());

        let mut parts = Vec::new();
        let mut different = match before {
            Some(before) => changes(before, &text),
            None => Vec::new(),
        };
        if !scripts.is_empty() && !different.is_empty() {
            different.insert(0, note(format!("{name}.md")));
        }
        for (file, script) in &scripts {
            let saved = || {
                self.store()
                    .text(&self.store().script(file))
                    .unwrap_or(None)
            };
            let known = was.and_then(|was| was.get(file));
            let before = match (known, was) {
                (Some(known), _) => Some(known.text.clone()),
                // What was approved had no such script, so all of it is new.
                (None, Some(_)) => Some(String::new()),
                (None, None) => saved(),
            };
            different.extend(script_changes(file, known, before, script));
        }
        if let Some(name) = automation.agent.as_ref().filter(|_| agent) {
            different.push(note(format!("The definition of the agent {name} changed.")));
        }
        if let Some(flow) = automation.workflow.as_ref().filter(|_| workflow) {
            let name = &flow.name;
            different.push(note(format!("The files of the workflow {name} changed.")));
        }
        let what = match before {
            None => "Proposed automation",
            Some(_) if different.is_empty() => "Turn on automation",
            Some(_) => "Proposed change",
        };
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
            &shown(&automation, Some(&scripts), |_| None),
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
            let said = vec![QuestionLine::text(""), note(first)];
            parts.push(QuestionSection::new("", said));
        }
        let path = vec![what.to_owned(), name.to_owned()];
        Ok(Proposal {
            name: name.to_owned(),
            text,
            scripts,
            gh,
            outlook,
            runs_on,
            page: QuestionPage::new(path, automation.description, parts),
        })
    }

    /// The program that has the owner's login on GitHub, if `automation` needs that.
    pub(crate) async fn gh_of(&self, automation: &Automation) -> Result<Option<PathBuf>, String> {
        let mut checks = automation.checks.iter();
        if checks.all(|check| check.github().is_none()) {
            return Ok(None);
        }
        let found = self.desk.host.gh(&automation.cwd).await;
        found.map(Some).map_err(|error| error.to_string())
    }

    /// Ask the owner about what is saved as `name`: a change to it, when there is one.
    ///
    /// # Errors
    ///
    /// When there is no such automation, or [`Automations::propose`] refuses it.
    pub async fn saved(&self, name: &str, now: &ZonedDateTime) -> Result<Proposal, String> {
        check_name(name)?;
        let store = self.store();
        let draft = store.text(&store.draft(name))?;
        self.of_saved(name, draft, now).await
    }

    /// The same without a change to it that waits.
    pub(crate) async fn in_place(
        &self,
        name: &str,
        now: &ZonedDateTime,
    ) -> Result<Proposal, String> {
        self.of_saved(name, None, now).await
    }

    async fn of_saved(
        &self,
        name: &str,
        draft: Option<String>,
        now: &ZonedDateTime,
    ) -> Result<Proposal, String> {
        let store = self.store();
        let drafted = draft.is_some();
        let text = match draft {
            Some(text) => text,
            None => store
                .text(&store.file(name))?
                .ok_or_else(|| unknown(name))?,
        };
        let read = |file: &str| {
            let draft = match drafted {
                true => store.text(&store.script_draft(file))?,
                false => None,
            };
            let text = match draft {
                Some(text) => Some(text),
                None => store.text(&store.script(file))?,
            };
            let dir = store.dir();
            text.ok_or_else(|| format!("its script {file} is not in {}", dir.display()))
        };
        self.propose(name, text, read, now).await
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
            for (file, script) in &proposal.scripts {
                let draft = store.script_draft(file);
                store.write(&draft, script.text.as_bytes()).map_err(said)?;
            }
            return store.write(&draft, bytes).map_err(said);
        }
        self.put(proposal)?;
        let forgotten = store.change_now(|state| {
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
        for (file, script) in &proposal.scripts {
            let path = store.script(file);
            store.write(&path, script.text.as_bytes()).map_err(said)?;
            let _ = fs::remove_file(store.script_draft(file));
        }
        store.write(&file, bytes).map_err(said)?;
        let _ = fs::remove_file(store.draft(&proposal.name));
        Ok(())
    }

    /// Save `proposal` and turn it on, with the service that starts it. Says in a sentence when
    /// it runs.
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
        let approved = proposal.approved();
        self.desk.turn_on(name, approved, now).await.map_err(said)?;
        // After it is on, because a service that finds none that is on goes away.
        let installed = {
            let _alone = self.store().lock(INSTALLING).await.map_err(said)?;
            self.desk.host.install_service().await
        };
        if let Err(error) = installed {
            let off = self.desk.turn_off(name).await;
            off.map_err(said)?;
            return Err(format!(
                "{name} is saved, and off, because its background service could not be \
                 installed: {error}"
            ));
        }
        let home = self.desk.host.user_home();
        let read = Automation::parse(name, &proposal.text, home.as_deref())?;
        let mut when: Vec<_> = read.checks.iter().map(Check::when).collect();
        let next = upcoming(&read, now.timestamp(), now, 1);
        if let Some(at) = next.first() {
            when.insert(0, format!("next {}", spoken(at, now)));
        }
        Ok(format!("It runs {}", when.join(", and ")))
    }

    /// Turn `name` off. A run that is at work goes on. Whether it was on.
    ///
    /// # Errors
    ///
    /// When there is no such automation, or the state cannot be used.
    pub async fn turn_off(&self, name: &str) -> Result<bool, String> {
        let state = self.known(name)?;
        let on = state.automations.get(name).is_some_and(|entry| entry.on);
        self.desk.turn_off(name).await.map_err(said)?;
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
        self.desk.turn_off(name).await.map_err(said)?;
        let mut gone = vec![store.file(name), store.draft(name), store.log_file(name)];
        let mut others = Vec::new();
        for other in self.names()?.iter().filter(|other| *other != name) {
            others.extend(self.scripts_of(other)?);
        }
        let own = self.scripts_of(name)?.into_iter();
        for file in own.filter(|file| !others.contains(file)) {
            gone.extend([store.script(&file), store.script_draft(&file)]);
        }
        for path in gone {
            match fs::remove_file(&path) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    return Err(format!("{} could not be removed: {error}", path.display()));
                }
                _ => {}
            }
        }
        store.forget(name).map_err(|error| error.to_string())?;
        let notes = store.checks_dir(name);
        match fs::remove_dir_all(&notes) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(format!("{} could not be removed: {error}", notes.display()));
            }
            _ => {}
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
        forgotten.await.map_err(said)?;
        self.rest().await
    }

    /// The names of the scripts that `name` has: in its file, in a change to it, and as it was
    /// approved.
    fn scripts_of(&self, name: &str) -> Result<Vec<String>, String> {
        let (store, home) = (self.store(), self.desk.host.user_home());
        let state = self.state()?;
        let approved = state.automations.get(name);
        let approved = approved.and_then(|entry| entry.approved.as_ref());
        let mut scripts: Vec<String> = approved
            .map(|approved| approved.scripts.keys().cloned().collect())
            .unwrap_or_default();
        for path in [store.file(name), store.draft(name)] {
            let text = store.text(&path).ok().flatten().unwrap_or_default();
            let Ok(read) = Automation::parse(name, &text, home.as_deref()) else {
                continue;
            };
            let read = read.checks.iter().filter_map(Check::script);
            scripts.extend(read.map(|script| script.file.clone()));
        }
        Ok(scripts)
    }

    /// The runs that ended since this was last asked, for the owner who starts Servo now.
    ///
    /// # Errors
    ///
    /// When what is kept of the automations cannot be read or written.
    pub fn ran_since(&self, now: Timestamp) -> Result<AutomationNews, String> {
        let store = &self.desk.store;
        // Whoever has none gets no file, and no wait for one.
        if store.read().map_err(said)?.automations.is_empty() {
            return Ok(AutomationNews::default());
        }
        let greeted = |state: &mut State| {
            let names: Vec<_> = state.automations.keys().cloned().collect();
            (state.greeted.replace(now), names)
        };
        let (before, names) = store.change_now(greeted).map_err(said)?;
        let (mut ran, mut unfinished) = (0, 0);
        for name in names {
            for line in store.read_log(&name).map_err(said)? {
                let is_new = line.ended.is_some_and(|ended| before < Some(ended));
                if is_new && line.by != By::Owner && line.outcome != Outcome::Skipped {
                    ran += 1;
                    unfinished += u64::from(line.outcome != Outcome::Completed);
                }
            }
        }
        Ok(AutomationNews::new(ran, unfinished))
    }

    /// The same as the pieces of one line. There is nothing to say when none ran.
    ///
    /// # Errors
    ///
    /// As for [`ran_since`](Self::ran_since).
    pub fn news(&self, now: Timestamp) -> Result<Vec<BrowserCell>, String> {
        let AutomationNews {
            ran, unfinished, ..
        } = self.ran_since(now)?;
        let dim = |text: String| BrowserCell::new(text, Role::Dim);
        let mut news = match ran {
            0 => return Ok(Vec::new()),
            1 => vec![dim("1 automation ran since last time".to_owned())],
            ran => vec![dim(format!("{ran} automation runs since last time"))],
        };
        if unfinished > 0 {
            let failed = match ran {
                1 => "it did not finish".to_owned(),
                _ => format!("{unfinished} did not finish"),
            };
            news.push(dim(", ".to_owned()));
            news.push(BrowserCell::new(failed, Role::Warn));
        }
        let see = if ran == 1 { "it" } else { "them" };
        news.push(dim(format!(". See {see} with ")));
        news.push(BrowserCell::new("/automation", Role::Accent));
        Ok(news)
    }

    /// Start a run of `name` now, because the owner says so. `past_limits` is for one who was
    /// asked whether to go past a [`NotStarted::Full`] day. The run's own limits always hold.
    ///
    /// # Errors
    ///
    /// When it is not what the owner approved, or something keeps it from starting.
    pub async fn run(
        &self,
        name: &str,
        past_limits: bool,
        now: &ZonedDateTime,
    ) -> Result<SessionId, NotStarted> {
        let automation = self.approved(name, now).await?;
        let start = match past_limits {
            true => Start::PastLimits,
            false => Start::ByOwner,
        };
        let started = self.desk.start(&automation, start, now).await;
        started.map_err(said)?.map_err(|kept| match kept {
            Kept::Full { figures, .. } => NotStarted::Full(format!(
                "{figures} This run stops at its own limits, and counts toward today."
            )),
            kept => NotStarted::Kept(kept.to_string()),
        })
    }

    /// The automation `name`, if it is what the owner approved.
    async fn approved(&self, name: &str, now: &ZonedDateTime) -> Result<Box<Automation>, String> {
        self.known(name)?;
        self.desk.settle(now).await.map_err(said)?;
        let state = self.state()?;
        let entry = state.automations.get(name);
        let approved = entry.is_some_and(|entry| entry.approved.is_some());
        match self.desk.standing(name, entry) {
            Some(Standing::On(automation)) => Ok(automation),
            Some(Standing::Off(automation, _)) if approved => Ok(automation),
            Some(Standing::Broken(why)) => Err(why),
            Some(Standing::Changed(_, script)) => Err(format!(
                "{} is not the one you approved; turn it on to see what is different",
                script.unwrap_or_else(|| format!("the file of {name}"))
            )),
            _ => Err(format!(
                "{name} was never turned on, so you have not approved what it does"
            )),
        }
    }

    /// The same for the service, which has looked without a break since `awake_since`. A time
    /// that has come after that is not late, however long the look before took.
    #[must_use]
    pub fn awake_since(mut self, awake_since: Option<Timestamp>) -> Self {
        self.desk.awake_since = awake_since;
        self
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

    /// The file with what is kept of them, when this process may not open it. The sandbox keeps
    /// it from commands, because it has what runs answered and what strangers wrote.
    #[must_use]
    pub fn closed(&self) -> Option<PathBuf> {
        let error = self.store().read().err()?;
        error.is_closed().then(|| self.store().state_file())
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
    pub fn serve_alone(&self) -> Result<Option<FileLock>, String> {
        self.store().try_lock(SERVING).map_err(said)
    }

    /// Take the service away once nothing is on and nothing runs.
    async fn rest(&self) -> Result<(), String> {
        let _alone = self.store().lock(INSTALLING).await.map_err(said)?;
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
        self.kept(now)
    }

    /// The same without a look at the runs, which reads everything that they did.
    pub(crate) fn kept(&self, now: &ZonedDateTime) -> Result<(Vec<Listed>, Day), String> {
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
        let approved = entry.approved.as_ref().map(|approved| &approved.scripts);
        let saved = |file: &str| self.store().text(&self.store().script(file)).ok().flatten();
        let scripts = standing.automation().map(|read| {
            // What is saved is what is said, whether or not it is what was approved.
            let mut scripts = shown(read, approved, saved);
            for script in &mut scripts {
                script.text = saved(&script.file).unwrap_or_default();
            }
            scripts
        });
        let scripts = scripts.unwrap_or_default();
        let memories = self.store().memories(name).map_err(said)?;
        let checked = memories.last().map(|(at, last)| (at, last.clone()));
        let mut log = self.store().read_log(name).map_err(said)?;
        log.reverse();
        Ok(Some(Listed {
            name: name.to_owned(),
            standing,
            entry,
            next,
            log,
            drafted: self.store().draft(name).exists(),
            scripts,
            checked,
        }))
    }
}

/// The locks of the service: one is held as long as it runs, and one while it is installed or
/// taken away.
pub(crate) const SERVING: &str = "automations-service";
const INSTALLING: &str = "automations-installing";

/// A script as it is shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Shown {
    pub(crate) file: String,
    pub(crate) text: String,
    /// Absent while it was not approved.
    pub(crate) runner: Option<Runner>,
}

/// The scripts of `automation`, of which some may be `approved`, and the others are `saved`.
fn shown(
    automation: &Automation,
    approved: Option<&Scripts>,
    saved: impl Fn(&str) -> Option<String>,
) -> Vec<Shown> {
    let scripts = automation.checks.iter().filter_map(Check::script);
    let each = scripts.map(|Script { file, .. }| {
        let approved = approved.and_then(|scripts| scripts.get(file));
        Shown {
            file: file.clone(),
            text: approved.map_or_else(
                || saved(file).unwrap_or_default(),
                |script| script.text.clone(),
            ),
            runner: approved.map(|script| script.runner.clone()),
        }
    });
    each.collect()
}

/// What is different in the script `file`, which had the text `before`, and `was` approved.
fn script_changes(
    file: &str,
    was: Option<&script::Approved>,
    before: Option<String>,
    is: &script::Approved,
) -> Vec<QuestionLine> {
    let mut lines = Vec::new();
    if let Some(before) = before {
        let changed = changes(&before, &is.text);
        if !changed.is_empty() {
            lines.push(note(file));
            lines.extend(changed);
        }
    }
    if let Some(was) = was.filter(|was| !script::is_same(&was.runner, &is.runner)) {
        lines.push(note(match (was.runner.confined, is.runner.confined) {
            (true, false) => format!("No sandbox holds {file} any more."),
            _ => format!(
                "What runs {file} changed. It is {} now.",
                program(&is.runner)
            ),
        }));
    }
    lines
}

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
    let line = listed.last()?;
    Some(format!("{}, {}", line.outcome.as_str(), past(line.at, now)))
}

/// When it runs next, or why it does not.
pub(crate) fn next(listed: &Listed, now: &ZonedDateTime) -> String {
    if let Some(trouble) = listed.trouble() {
        return trouble;
    }
    match &listed.standing {
        Standing::On(automation) => match listed.next.first() {
            Some(at) => time(at, now),
            None if automation
                .checks
                .iter()
                .any(|check| check.script().is_some()) =>
            {
                match listed.entry.check_at {
                    Some(at) => format!("Checks at {}", clock(at, now)),
                    None => "Checks in a moment".to_owned(),
                }
            }
            None if !automation.checks.is_empty() => {
                let checks: Vec<_> = automation.checks.iter().map(Check::short).collect();
                checks.join("; ")
            }
            None => "No other time".to_owned(),
        },
        Standing::Off(_, None) => "Off".to_owned(),
        Standing::Off(_, Some(why)) => format!("Off: {why}"),
        Standing::Changed(_, None) => "Off: the file changed".to_owned(),
        Standing::Changed(_, Some(_)) => "Off: the script changed".to_owned(),
        Standing::Broken(_) => "Off: the file cannot be read".to_owned(),
    }
}

#[cfg(test)]
mod tests;
