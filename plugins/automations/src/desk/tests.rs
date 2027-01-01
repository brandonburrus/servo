use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use async_trait::async_trait;
use jiff::ZonedDateTime;
use servo_agent_plugin_sdk::{
    AutomationRun, CheckScript, Checked, DecisionRequest, Error, GitHubReader, GitHubRepository,
    Input, ModelAnswer, OnAsk, PermissionMode, Result, RunGlance, RunHost, RunOutlook, RunRequest,
    RunState, RunStatus, RunTells, Runner, SeenSession, SessionId, Sha256Hex, StartRun, TurnId,
    WorkflowOutlook,
};

use super::{Desk, Kept, Standing, start_of};
use crate::check::github::tests::Hub;
use crate::check::script::Scripts;
use crate::log::{By, Outcome};
use crate::state::{Approved, Entry, State, Store};

/// A host whose sessions do what a test says.
#[derive(Default)]
pub(crate) struct FakeHost {
    /// Whether it does not know where Servo's home is.
    pub(crate) homeless: bool,
    pub(crate) home: PathBuf,
    pub(crate) started: Mutex<Vec<StartRun>>,
    pub(crate) status: Mutex<BTreeMap<String, RunStatus>>,
    pub(crate) stopped: Mutex<Vec<String>>,
    pub(crate) told: Mutex<Vec<String>>,
    /// Why no session starts.
    pub(crate) refuses: Mutex<Option<String>>,
    pub(crate) unpriced: Mutex<bool>,
    pub(crate) agent: Mutex<Option<Sha256Hex>>,
    /// What the files of every workflow come to.
    pub(crate) flow: Mutex<Option<Sha256Hex>>,
    /// The sessions of every folder.
    pub(crate) sessions: Mutex<Vec<SeenSession>>,
    /// What runs a script, how each run of one goes, the last one again and again, and those
    /// that there were.
    pub(crate) runner: Mutex<Option<Runner>>,
    pub(crate) checked: Mutex<Vec<Checked>>,
    pub(crate) checks: Mutex<Vec<CheckScript>>,
    /// What was sent to which session, and why nothing can be.
    pub(crate) sent: Mutex<Vec<(String, Input)>>,
    pub(crate) busy: Mutex<bool>,
    /// What the model that picks a session was asked, and what it says, one after another.
    pub(crate) asked: Mutex<Vec<DecisionRequest>>,
    pub(crate) answers: Mutex<Vec<ModelAnswer>>,
    /// What GitHub answers.
    pub(crate) hub: Hub,
    /// Whether its commands have a sandbox.
    pub(crate) sandboxed: Mutex<bool>,
    /// The service, and why it cannot be had.
    pub(crate) service: Mutex<bool>,
    pub(crate) no_service: Mutex<Option<String>>,
    /// What somebody else does while a session starts, or while the sessions are looked at.
    pub(crate) meanwhile: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// Why nothing can say how a run stands.
    pub(crate) unreadable: Mutex<Option<String>>,
    /// The session of a run whose start nobody wrote down.
    pub(crate) lost: Mutex<Option<SessionId>>,
}

impl FakeHost {
    pub(crate) fn told(&self) -> Vec<String> {
        std::mem::take(&mut *self.told.lock().expect("told"))
    }

    fn do_meanwhile(&self) {
        let other = self.meanwhile.lock().expect("meanwhile").take();
        if let Some(other) = other {
            other();
        }
    }

    pub(crate) fn count(&self) -> usize {
        self.started.lock().expect("started").len()
    }

    /// Say how the run that was started as the `nth` one stands.
    pub(crate) fn is(&self, nth: usize, status: RunStatus) {
        let mut held = self.status.lock().expect("status");
        held.insert(format!("sess_{nth}"), status);
    }
}

#[async_trait]
impl RunHost for FakeHost {
    fn servo_home(&self) -> Result<PathBuf> {
        match self.homeless {
            true => Err(Error::Invalid("the home folder is not known".to_owned())),
            false => Ok(self.home.join(".servo")),
        }
    }

    fn user_home(&self) -> Option<PathBuf> {
        Some(self.home.clone())
    }

    async fn outlook(&self, run: &RunRequest) -> Result<RunOutlook> {
        let mode = run.permissions.unwrap_or(PermissionMode::Manual);
        let digest = self.flow.lock().expect("flow").clone();
        let digest = digest.unwrap_or_else(|| Sha256Hex::new("one"));
        let known = || WorkflowOutlook::new(digest.clone(), vec!["Look".to_owned()], "10m");
        Ok(RunOutlook::new(mode, "test/model")
            .with_priced(!*self.unpriced.lock().expect("unpriced"))
            .with_sandboxed(*self.sandboxed.lock().expect("sandboxed"))
            .with_title(run.session.as_ref().map(|_| "Release notes".to_owned()))
            .with_reviewer((mode == PermissionMode::Auto).then(|| "test/small".to_owned()))
            .with_small_model("test/small".to_owned())
            .with_agent_sha256(self.agent.lock().expect("agent").clone())
            .with_workflow(run.workflow.as_ref().map(|_| known())))
    }

    async fn begun(&self, _: &AutomationRun, _: SystemTime) -> Result<Option<SessionId>> {
        Ok(self.lost.lock().expect("lost").clone())
    }

    async fn start(&self, run: StartRun) -> Result<SessionId> {
        self.do_meanwhile();
        if let Some(why) = &*self.refuses.lock().expect("refuses") {
            return Err(Error::Other(why.clone()));
        }
        let mut started = self.started.lock().expect("started");
        started.push(run);
        let id = format!("sess_{}", started.len());
        let mut status = self.status.lock().expect("status");
        status.insert(id.clone(), RunStatus::new(RunState::Working));
        Ok(SessionId::from(id))
    }

    async fn send(&self, session: &SessionId, input: Input) -> Result<TurnId> {
        if *self.busy.lock().expect("busy") {
            return Err(Error::Busy("it is at work".to_owned()));
        }
        let mut sent = self.sent.lock().expect("sent");
        sent.push((session.to_string(), input));
        let mut status = self.status.lock().expect("status");
        let of = status.get_mut(session.as_str()).expect("its session");
        of.state = RunState::Working;
        Ok(TurnId::new(format!("turn_{}", sent.len())))
    }

    async fn status(&self, session: &SessionId, _: Option<&TurnId>) -> Result<RunStatus> {
        if let Some(why) = &*self.unreadable.lock().expect("unreadable") {
            return Err(Error::Other(why.clone()));
        }
        let status = self.status.lock().expect("status");
        let status = status.get(session.as_str()).cloned();
        status.ok_or_else(|| Error::Other("its session is gone".to_owned()))
    }

    fn glance(&self, session: &SessionId) -> RunGlance {
        let status = self.status.lock().expect("status");
        match status.get(session.as_str()).map(|status| &status.state) {
            Some(RunState::Working) => RunGlance::Working,
            Some(RunState::NeedsYou) => RunGlance::NeedsYou,
            Some(_) => RunGlance::Over,
            None => RunGlance::Gone,
        }
    }

    async fn ask_model(&self, question: DecisionRequest) -> Result<ModelAnswer> {
        self.asked.lock().expect("asked").push(question);
        let mut answers = self.answers.lock().expect("answers");
        match answers.is_empty() {
            true => Err(Error::Other("there is no model".to_owned())),
            false => Ok(answers.remove(0)),
        }
    }

    async fn gh(&self, _: &Path) -> Result<PathBuf> {
        Ok(PathBuf::from("/usr/bin/gh"))
    }

    async fn github(
        &self,
        _: &Path,
        _: &Path,
        _: &GitHubRepository,
    ) -> Result<Arc<dyn GitHubReader>> {
        Ok(Arc::new(self.hub.clone()))
    }

    async fn sessions(
        &self,
        _: &Path,
        since: SystemTime,
        known: &[SessionId],
    ) -> Result<Vec<SeenSession>> {
        self.do_meanwhile();
        let sessions = self.sessions.lock().expect("sessions").clone();
        let seen = sessions.into_iter();
        Ok(seen
            .filter(|s| s.open || s.changed > since || known.contains(&s.id))
            .collect())
    }

    async fn runner(&self, line: &str, _: &Path) -> Result<Runner> {
        let runner = self.runner.lock().expect("runner").clone();
        match line {
            "/usr/bin/env python3" => Ok(runner.unwrap_or_else(python)),
            _ => Err(Error::Invalid(format!("{line} is not Python or Node"))),
        }
    }

    async fn check(&self, script: CheckScript) -> Result<Checked> {
        self.checks.lock().expect("checks").push(script);
        let mut checked = self.checked.lock().expect("checked");
        Ok(match checked.len() {
            0 => Checked::Printed(String::new()),
            1 => checked[0].clone(),
            _ => checked.remove(0),
        })
    }

    async fn stop(&self, session: &SessionId) -> Result<()> {
        let mut stopped = self.stopped.lock().expect("stopped");
        stopped.push(session.to_string());
        Ok(())
    }

    async fn tell(&self, title: &str, line: &str) {
        let mut told = self.told.lock().expect("told");
        told.push(format!("{title}: {line}"));
    }

    async fn install_service(&self) -> Result<()> {
        if let Some(why) = &*self.no_service.lock().expect("no service") {
            return Err(Error::Other(why.clone()));
        }
        *self.service.lock().expect("service") = true;
        Ok(())
    }

    async fn remove_service(&self) -> Result<()> {
        *self.service.lock().expect("service") = false;
        Ok(())
    }
}

/// A Python from Homebrew, held by a sandbox.
pub(crate) fn python() -> Runner {
    Runner::new("/opt/homebrew/Cellar/python@3.14/3.14.1/bin/python3.14")
        .with_package(Some("python@3.14".to_owned()))
        .with_confined(true)
}

/// A desk with a home of its own.
pub(crate) struct Office {
    pub(crate) desk: Desk,
    pub(crate) host: Arc<FakeHost>,
    _home: tempfile::TempDir,
}

impl Office {
    pub(crate) fn new() -> Self {
        let home = tempfile::tempdir().expect("a home");
        fs::create_dir_all(home.path().join("news")).expect("a folder to work in");
        let host = Arc::new(FakeHost {
            home: home.path().to_path_buf(),
            ..FakeHost::default()
        });
        let desk = Desk {
            store: Store::new(home.path().join(".servo")),
            host: Arc::clone(&host) as _,
            day_cost_micros: 25_000_000,
            awake_since: None,
        };
        Self {
            desk,
            host,
            _home: home,
        }
    }

    /// Write the file of `news`, with these lines more in its settings.
    pub(crate) fn write(&self, on: &str, more: &str) -> String {
        let text = format!(
            "---\ndescription: Read the news\ncwd: ~/news\non:\n  - {on}\n{more}---\nRead it.\n"
        );
        let store = &self.desk.store;
        store
            .write(&store.file("news"), text.as_bytes())
            .expect("written");
        text
    }

    pub(crate) fn turn_on(&self, on: &str, more: &str, at: &str) {
        self.approve(self.write(on, more), Scripts::new(), at);
    }

    /// Turn `news` on with the `scripts` of its checks.
    pub(crate) fn turn_on_with(&self, on: &str, scripts: Scripts, at: &str) {
        self.approve(self.write(on, ""), scripts, at);
    }

    fn approve(&self, text: String, scripts: Scripts, at: &str) {
        let approved = Approved {
            text,
            agent_sha256: None,
            workflow_sha256: None,
            scripts,
            gh: Some(PathBuf::from("/usr/bin/gh")),
        };
        let at = clock(at).timestamp();
        let store = &self.desk.store;
        store.forget_old("news", at).expect("forgotten");
        let on = store.change_now(|state| state.turn_on("news", approved, at));
        on.expect("turned on");
    }

    pub(crate) async fn tick(&self, at: &str) -> Option<String> {
        let next = self.desk.tick(&clock(at)).await.expect("a look");
        next.map(|at| at.strftime("%d %H:%M").to_string())
    }

    pub(crate) fn state(&self) -> State {
        self.desk.store.read().expect("a state")
    }

    pub(crate) fn entry(&self) -> Entry {
        self.state().automations["news"].clone()
    }

    /// The log, as `outcome: why`.
    pub(crate) fn log(&self) -> Vec<String> {
        let log = self.desk.store.read_log("news").expect("a log");
        log.iter()
            .map(|line| {
                format!(
                    "{}: {}",
                    line.outcome.as_str(),
                    line.why.as_deref().unwrap_or("")
                )
            })
            .collect()
    }
}

/// `28 09:00` as a time in December 2026, or a whole one such as `2027-01-04T09:00`.
pub(crate) fn clock(at: &str) -> ZonedDateTime {
    let at = match at.split_once(' ') {
        Some((day, time)) => format!("2026-12-{day}T{time}"),
        None => at.to_owned(),
    };
    format!("{at}:00+00:00[UTC]").parse().expect("a time")
}

const DAILY: &str = "cron: \"0 9 * * *\"";
const HOURLY: &str = "every: 1h";

pub(crate) fn done(answer: &str, cost: u64) -> RunStatus {
    RunStatus::new(RunState::Completed(Some(answer.to_owned()))).with_cost_micros(cost)
}

#[tokio::test]
async fn a_run_starts_at_its_time_and_is_logged_when_it_ends() {
    let office = Office::new();
    office.turn_on(DAILY, "on_ask: 2h\nlimits: { cost: 1 }\n", "28 08:00");
    assert_eq!(office.tick("28 08:59").await.as_deref(), Some("28 09:00"));
    assert_eq!(office.host.count(), 0);

    assert_eq!(office.tick("28 09:00").await.as_deref(), Some("29 09:00"));
    let run = office.host.started.lock().expect("started")[0].clone();
    assert_eq!(
        (run.title.as_str(), run.task.as_str()),
        ("news: Read the news", "Read it.")
    );
    assert_eq!(run.automation.name, "news");
    assert_eq!(run.terms.limits.cost_micros, Some(1_000_000));
    assert_eq!(run.terms.on_ask, Some(OnAsk::Wait));
    assert_eq!(run.terms.ask_timeout_ms, Some(7_200_000));
    assert_eq!(run.terms.max_active_ms, Some(3_600_000));
    assert_eq!((run.last_answer, run.tells), (None, RunTells::Problems));

    office.host.is(1, done("Nothing new.", 40_000));
    office.tick("28 09:05").await;
    let log = office.desk.store.read_log("news").expect("a log");
    assert_eq!(log.len(), 1);
    assert_eq!((log[0].by, log[0].outcome), (By::Time, Outcome::Completed));
    assert_eq!(
        (log[0].cost_micros, log[0].ended),
        (40_000, Some(clock("28 09:05").timestamp()))
    );
    assert!(office.entry().runs.is_empty());
    assert_eq!(office.state().day.spent.cost_micros, 40_000);

    // The next one is told what this one said.
    office.tick("29 09:00").await;
    let run = office.host.started.lock().expect("started")[1].clone();
    assert_eq!(run.last_answer.as_deref(), Some("Nothing new."));
    assert!(office.host.told().is_empty());
}

#[tokio::test]
async fn times_that_were_missed_run_once_or_not_at_all() {
    let office = Office::new();
    office.turn_on(HOURLY, "", "25 08:00");
    office.tick("28 08:30").await;
    office.host.is(1, done("", 0));
    office.tick("28 08:31").await;
    assert_eq!(office.host.count(), 1);

    let office = Office::new();
    office.turn_on(HOURLY, "missed: skip\n", "25 08:00");
    office.tick("28 08:30").await;
    assert_eq!(office.host.count(), 0);
    assert_eq!(
        office.log(),
        ["skipped: the machine was off or asleep at that time"]
    );
    office.tick("28 09:00").await;
    assert_eq!(office.host.count(), 1);
}

#[tokio::test]
async fn one_run_works_at_a_time_and_ten_wait_in_line() {
    let office = Office::new();
    office.turn_on("every: 5m", "", "28 08:00");
    for minute in (5..=55).step_by(5) {
        office.tick(&format!("28 08:{minute:02}")).await;
    }
    office.tick("28 09:00").await;
    assert_eq!(office.host.count(), 1);
    assert_eq!(office.entry().line.len(), 10);
    assert_eq!(office.log(), ["skipped: 10 others were already waiting"]);

    // One that only waits for the owner lets the next one start, up to five.
    for nth in 1..=5 {
        office.host.is(nth, RunStatus::new(RunState::NeedsYou));
        office.tick("28 09:01").await;
    }
    assert_eq!(office.host.count(), 5);
    office.host.is(3, done("", 0));
    office.tick("28 09:02").await;
    assert_eq!(office.host.count(), 6);
}

#[tokio::test]
async fn a_day_that_is_full_starts_nothing_and_tells_once() {
    let office = Office::new();
    office.turn_on(HOURLY, "limits: { cost: 2, day_cost: 3 }\n", "28 08:00");
    office.tick("28 09:00").await;
    office.host.is(1, done("", 1_500_000));
    office.tick("28 10:00").await;
    office.tick("28 11:00").await;
    assert_eq!(office.host.count(), 1);
    let told = office.host.told();
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains("its limit of $3.00 for a day"), "{told:?}");
    assert_eq!(office.log().len(), 3);

    office.tick("29 00:00").await;
    assert_eq!(office.host.count(), 2);
}

#[tokio::test]
async fn the_limit_of_all_automations_holds() {
    let mut office = Office::new();
    office.desk.day_cost_micros = 1_000_000;
    office.turn_on(HOURLY, "", "28 08:00");
    office.tick("28 09:00").await;
    assert_eq!(office.host.count(), 0);
    let told = office.host.told();
    assert!(
        told[0].contains("the limit of $1.00 for all automations"),
        "{told:?}"
    );
}

#[tokio::test]
async fn a_file_that_changed_turns_the_automation_off() {
    let office = Office::new();
    office.turn_on(DAILY, "", "28 08:00");
    office.write(DAILY, "tell: never\n");
    let entry = office.entry();
    let standing = office.desk.standing("news", Some(&entry));
    assert!(matches!(standing, Some(Standing::Changed(..))));
    office.tick("28 09:00").await;
    assert_eq!(office.host.count(), 0);
    assert!(!office.entry().on);
    let told = office.host.told();
    assert!(
        told[0].contains("Turned off: its file has changed"),
        "{told:?}"
    );
}

#[tokio::test]
async fn a_file_that_is_gone_or_broken_turns_the_automation_off() {
    let office = Office::new();
    office.turn_on(DAILY, "", "28 08:00");
    fs::remove_file(office.desk.store.file("news")).expect("removed");
    office.tick("28 09:00").await;
    assert_eq!(office.entry().off_why.as_deref(), Some("its file is gone"));

    office.turn_on(DAILY, "colour: red\n", "28 08:00");
    let entry = office.entry();
    let standing = office.desk.standing("news", Some(&entry)).expect("a file");
    assert_eq!(standing.automation(), None);
    office.tick("28 09:00").await;
    let why = office.entry().off_why.expect("a reason");
    assert!(why.contains("colour is not a setting"), "{why}");
}

#[tokio::test]
async fn an_agent_that_changed_turns_the_automation_off() {
    let office = Office::new();
    office.turn_on(DAILY, "agent: reader\n", "28 08:00");
    *office.host.agent.lock().expect("agent") = Some(Sha256Hex::new("ab".repeat(32)));
    office.tick("28 09:00").await;
    assert_eq!(office.host.count(), 0);
    assert!(!office.entry().on);
    assert_eq!(office.host.told().len(), 1);
}

#[tokio::test]
async fn a_run_that_cannot_start_is_told_once_for_each_reason() {
    let office = Office::new();
    office.turn_on(HOURLY, "", "28 08:00");
    *office.host.refuses.lock().expect("refuses") = Some("the project is not trusted".to_owned());
    office.tick("28 09:00").await;
    office.tick("28 10:00").await;
    assert_eq!(
        office.host.told(),
        ["Automation news: Did not run: the project is not trusted"]
    );
    assert_eq!(office.log().len(), 2);
    assert_eq!(office.state().day.runs, 0, "none of them ran");
    assert!(office.entry().runs.is_empty(), "its share is given back");

    *office.host.refuses.lock().expect("refuses") = None;
    *office.host.unpriced.lock().expect("unpriced") = true;
    office.tick("28 11:00").await;
    let told = office.host.told();
    assert!(
        told[0].contains("limits needs tokens and day_tokens"),
        "{told:?}"
    );

    fs::remove_dir(office.host.home.join("news")).expect("removed");
    office.tick("28 12:00").await;
    assert!(office.host.told()[0].contains("is not there"));
}

#[tokio::test]
async fn what_a_run_left_at_work_is_stopped_with_it() {
    let office = Office::new();
    office.turn_on(DAILY, "", "28 08:00");
    office.tick("28 09:00").await;
    let limit = RunState::Stopped(Some("time limit reached".to_owned()));
    office.host.is(1, RunStatus::new(limit).with_busy(true));
    office.tick("28 10:00").await;
    assert_eq!(*office.host.stopped.lock().expect("stopped"), ["sess_1"]);
    assert_eq!(office.log(), ["stopped: time limit reached"]);
}

#[tokio::test]
async fn a_run_whose_session_or_start_was_lost_has_failed() {
    let office = Office::new();
    office.turn_on(HOURLY, "", "28 08:00");
    office.tick("28 09:00").await;
    office.host.status.lock().expect("status").clear();
    office.tick("28 09:01").await;
    assert_eq!(office.log(), ["failed: its session is gone"]);

    // As a crash in the middle of a start leaves it.
    office.tick("28 10:00").await;
    office
        .desk
        .store
        .change_now(|state| {
            let entry = state.automations.get_mut("news").expect("it");
            entry.runs[0].session = None;
        })
        .expect("changed");
    office.tick("28 10:05").await;
    assert_eq!(office.entry().runs.len(), 1);
    office.tick("28 10:11").await;
    assert_eq!(office.log()[1], "failed: Servo was stopped while it began");
}

#[tokio::test]
async fn a_run_goes_on_while_nothing_can_say_how_it_stands() {
    let office = Office::new();
    office.turn_on(HOURLY, "", "28 08:00");
    office.tick("28 09:00").await;
    let before = office.entry().runs;
    *office.host.unreadable.lock().expect("unreadable") = Some("config.json is wrong".to_owned());
    office.tick("28 10:00").await;
    assert_eq!(office.entry().runs, before);
    assert_eq!(office.host.count(), 1, "it is one run at a time");
    assert!(office.log().is_empty());

    *office.host.unreadable.lock().expect("unreadable") = None;
    office.host.is(1, done("All read", 700_000));
    office.tick("28 10:01").await;
    assert_eq!(office.state().day.spent.cost_micros, 700_000);
    assert_eq!(office.host.count(), 2);

    // It has stopped, and nothing says how for a whole day.
    office.host.is(2, done("Lost", 0));
    *office.host.unreadable.lock().expect("unreadable") = Some("the log is broken".to_owned());
    office.tick("29 10:00").await;
    assert_eq!(office.entry().runs.len(), 1);
    office.tick("29 10:02").await;
    assert_eq!(
        office.log().last().expect("a line"),
        "failed: the log is broken"
    );
}

#[tokio::test]
async fn a_session_that_nobody_wrote_down_is_found_again() {
    let office = Office::new();
    office.turn_on(HOURLY, "goes_to: continue\n", "28 08:00");
    office.tick("28 09:00").await;
    let lose = office.desk.store.change_now(|state| {
        let entry = state.automations.get_mut("news").expect("it");
        entry.runs[0].session = None;
        entry.recent.clear();
        entry.going = None;
    });
    lose.expect("changed");
    *office.host.lost.lock().expect("lost") = Some(SessionId::from("sess_1".to_owned()));
    let now = |at: &str| office.desk.wants(&clock(at)).expect("a state");
    assert!(!now("28 09:01"));
    assert!(now("28 09:02"));
    office.tick("28 09:02").await;
    let entry = office.entry();
    assert_eq!(
        entry.runs[0].session.as_ref().map(SessionId::as_str),
        Some("sess_1")
    );
    assert!(entry.going.is_some());
    office.host.is(1, done("Read", 5));
    office.tick("28 09:03").await;
    assert_eq!(office.log(), ["completed: "]);
}

/// What the owner approves of `news` while something else goes on.
fn approves(office: &Office, text: String, at: &str) {
    let (store, at) = (office.desk.store.clone(), clock(at).timestamp());
    let approved = office.entry().approved.expect("it was on");
    let approve = move || {
        store
            .write(&store.file("news"), text.as_bytes())
            .expect("written");
        let approved = Approved { text, ..approved };
        let on = store.change_now(|state| state.turn_on("news", approved, at));
        on.expect("on");
    };
    *office.host.meanwhile.lock().expect("meanwhile") = Some(Box::new(approve));
}

#[tokio::test]
async fn one_that_is_approved_again_meanwhile_stays_on() {
    // While a check of it is made.
    let office = Office::new();
    office.turn_on("session: { ends: true }", "", "28 08:00");
    let text = office.entry().approved.expect("it").text;
    approves(&office, text.clone(), "28 08:01");
    office.tick("28 08:01").await;
    assert!(office.entry().on, "{:?}", office.entry().off_why);

    // While a run of the one before it starts.
    let office = Office::new();
    office.turn_on(DAILY, "", "28 08:00");
    let entry = office.entry();
    let store = &office.desk.store;
    let other = store.change_now(|state| {
        state.automations.insert("alpha".to_owned(), entry.clone());
    });
    other.expect("changed");
    let text = entry.approved.expect("it").text;
    store
        .write(&store.file("alpha"), text.as_bytes())
        .expect("written");
    approves(&office, text.replace(DAILY, HOURLY), "28 08:59");
    office.tick("28 09:00").await;
    assert_eq!(office.host.count(), 1);
    assert!(office.entry().on, "{:?}", office.entry().off_why);
    assert!(office.host.told().is_empty());
}

#[tokio::test]
async fn a_time_is_late_only_when_the_service_was_away() {
    for (awake, runs) in [("28 08:00", 1), ("28 09:01", 0)] {
        let mut office = Office::new();
        office.turn_on(DAILY, "missed: skip\n", "28 08:00");
        office.desk.awake_since = Some(clock(awake).timestamp());
        office.tick("28 09:02").await;
        assert_eq!(office.host.count(), runs, "{:?}", office.log());
    }
}

#[tokio::test]
async fn a_state_of_a_later_version_is_left_alone() {
    let office = Office::new();
    office.turn_on(DAILY, "", "28 08:00");
    let store = &office.desk.store;
    let text = fs::read_to_string(store.state_file()).expect("a state");
    let newer = text.replacen("\"on\":true", "\"on\":true,\"mood\":\"calm\"", 1);
    store
        .write(&store.state_file(), newer.as_bytes())
        .expect("written");
    office.tick("28 09:00").await;
    let kept = fs::read_to_string(store.state_file()).expect("a state");
    assert!(kept.contains("\"mood\":\"calm\""), "{kept}");

    let later = kept.replacen("\"version\":1", "\"version\":2", 1);
    store
        .write(&store.state_file(), later.as_bytes())
        .expect("written");
    assert!(store.change_now(|state| state.automations.clear()).is_err());
    assert_eq!(
        fs::read_to_string(store.state_file()).expect("a state"),
        later
    );
}

#[tokio::test]
async fn one_that_has_no_time_left_is_off_after_its_run() {
    let office = Office::new();
    office.turn_on("once: 2026-12-28T09:00", "", "28 08:00");
    office.tick("28 09:00").await;
    assert!(office.entry().on, "it runs");
    office.host.is(1, done("", 0));
    assert_eq!(office.tick("28 09:01").await, None);
    let entry = office.entry();
    assert!(!entry.on);
    assert!(entry.off_why.expect("a reason").contains("no other time"));
    assert!(office.host.told().is_empty());
}

#[tokio::test]
async fn a_person_starts_one_inside_the_limits() {
    let office = Office::new();
    office.turn_on(DAILY, "limits: { day_runs: 2 }\n", "28 08:00");
    let entry = office.entry();
    let standing = office.desk.standing("news", Some(&entry)).expect("a file");
    let news = standing.automation().expect("it can be read");
    let now = clock("28 08:30");
    let start = async || {
        office
            .desk
            .start(news, super::Start::ByOwner, &now)
            .await
            .expect("a state")
    };
    start().await.expect("a run");
    assert_eq!(start().await, Err(Kept::Busy));
    office.host.is(1, done("", 0));
    office.desk.settle(&now).await.expect("settled");
    let log = office.desk.store.read_log("news").expect("a log");
    assert_eq!(log[0].by, By::Owner);
    start().await.expect("a run");
    office.host.is(2, done("", 0));
    office.desk.settle(&now).await.expect("settled");
    let kept = start().await.expect_err("the day is full").to_string();
    assert!(kept.contains("its limit of 2 runs"), "{kept}");
}

#[tokio::test]
async fn a_removed_automation_is_kept_until_its_run_ends() {
    let office = Office::new();
    office.turn_on(DAILY, "", "28 08:00");
    office.tick("28 09:00").await;
    office.desk.turn_off("news").await.expect("off");
    fs::remove_file(office.desk.store.file("news")).expect("removed");
    office.tick("28 09:01").await;
    assert_eq!(office.state().automations.len(), 1);
    office.host.is(1, done("", 5));
    office.tick("28 09:02").await;
    assert!(office.state().automations.is_empty());
    assert_eq!(office.state().day.spent.cost_micros, 5);
    assert!(office.log().is_empty());
}

#[test]
fn an_answer_is_cut_at_a_whole_character() {
    assert_eq!(start_of("aé", 2), "a");
    assert_eq!(start_of("aé", 9), "aé");
}

#[tokio::test]
async fn one_that_continues_goes_on_in_its_session() {
    let office = Office::new();
    office.turn_on(HOURLY, "goes_to: continue\ntell: always\n", "28 08:00");
    office.tick("28 09:00").await;
    office.host.is(1, done("First.", 40_000));
    office.tick("28 10:00").await;
    assert_eq!(office.host.count(), 1);
    {
        let sent = office.host.sent.lock().expect("sent");
        let (session, input) = &sent[0];
        assert_eq!(
            (session.as_str(), input.text.as_str()),
            ("sess_1", "Read it.")
        );
        let terms = input.terms.as_ref().expect("terms");
        assert_eq!(terms.tells, Some(RunTells::Always));
        assert_eq!(terms.max_active_ms, Some(3_600_000));
        assert_eq!(terms.permissions, Some(PermissionMode::Manual));
        let of = terms.automation.as_ref().expect("its automation");
        assert_eq!(of.name, "news");
    }
    // The session's cost counts the run before, which this one did not spend.
    office.host.is(1, done("Second.", 100_000));
    office.tick("28 10:05").await;
    let log = office.desk.store.read_log("news").expect("a log");
    let costs: Vec<_> = log.iter().map(|line| line.cost_micros).collect();
    assert_eq!(costs, [40_000, 60_000]);
    assert_eq!(office.state().day.spent.cost_micros, 100_000);

    // The owner is at work there, so the next one waits.
    office.host.is(1, RunStatus::new(RunState::Working));
    office.tick("28 11:00").await;
    office.host.is(1, done("", 100_000));
    *office.host.busy.lock().expect("busy") = true;
    office.tick("28 11:01").await;
    assert_eq!(office.entry().line.len(), 1);
    assert!(office.entry().runs.is_empty());
    *office.host.busy.lock().expect("busy") = false;
    office.tick("28 11:02").await;
    assert_eq!(office.host.sent.lock().expect("sent").len(), 2);

    // One that is gone gets a successor.
    office.host.is(1, done("", 100_000));
    office.tick("28 11:03").await;
    office.host.status.lock().expect("status").clear();
    office.tick("28 12:00").await;
    assert_eq!(office.host.count(), 2);
    let run = &office.entry().runs[0];
    let note = run.note.as_deref().expect("a note");
    assert!(note.contains("is gone"), "{note}");
}

#[tokio::test]
async fn a_new_session_starts_when_the_settings_change() {
    let office = Office::new();
    office.turn_on(HOURLY, "goes_to: continue\n", "28 08:00");
    office.tick("28 09:00").await;
    office.host.is(1, done("", 0));
    office.tick("28 09:01").await;
    office.turn_on(HOURLY, "goes_to: continue\ntell: never\n", "28 09:01");
    office.tick("28 10:01").await;
    assert_eq!(office.host.count(), 1, "that is no setting of a session");
    assert_eq!(office.host.sent.lock().expect("sent").len(), 1);
    office.host.is(1, done("", 0));
    office.tick("28 10:02").await;
    office.turn_on(HOURLY, "goes_to: continue\nmodel: test/other\n", "28 10:02");
    office.tick("28 11:02").await;
    assert_eq!(office.host.count(), 2);
}

#[tokio::test]
async fn a_session_that_waits_for_the_owner_holds_the_next_run_as_long_as_it_asks() {
    for (on_ask, held) in [("wait", true), ("refuse", false), ("30m", false)] {
        let office = Office::new();
        let more = format!("goes_to: continue\non_ask: {on_ask}\n");
        office.turn_on(HOURLY, &more, "28 08:00");
        office.tick("28 09:00").await;
        office.host.is(1, RunStatus::new(RunState::NeedsYou));
        office.tick("28 10:00").await;
        office.tick("28 10:40").await;
        let count = if held { 1 } else { 2 };
        assert_eq!(office.host.count(), count, "{on_ask}");
    }
}

#[tokio::test]
async fn a_named_session_is_the_one_and_has_to_be_there() {
    let office = Office::new();
    let more = "goes_to: continue\nsession: sess_mine\n";
    office.turn_on(HOURLY, more, "28 08:00");
    let entry = office.entry();
    let standing = office.desk.standing("news", Some(&entry)).expect("a file");
    let news = standing.automation().expect("it can be read").clone();
    let why = office
        .desk
        .outlook(&news)
        .await
        .expect_err("it is not there");
    assert_eq!(why, "there is no session sess_mine");
    {
        let mut status = office.host.status.lock().expect("status");
        status.insert("sess_mine".to_owned(), done("", 5));
    }
    office.tick("28 09:00").await;
    assert_eq!(office.host.count(), 0);
    assert_eq!(office.host.sent.lock().expect("sent")[0].0, "sess_mine");

    // The owner's own words in it are not in the way of `Run now`, but its work is.
    let now = clock("28 09:10");
    let run = office.desk.start(&news, super::Start::ByOwner, &now).await;
    assert_eq!(run.expect("a state"), Err(Kept::Held));
}
