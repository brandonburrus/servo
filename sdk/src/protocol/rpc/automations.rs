//! The owner's automations, for the page of an app that lists them.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::protocol::{AutomationRun, QuestionLine, QuestionPage, QuestionSection, SessionId};

/// Ask which automations the owner has.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ListAutomations {}

/// The automations of the owner.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct OwnAutomations {
    /// Those that need the owner first, and each part by name.
    pub automations: Vec<OwnAutomation>,
    /// What all of them came to today, those that are deleted included.
    pub today: AutomationDay,
    /// What all of them together may cost in a day, in millionths of a dollar.
    pub day_cost_micros: u64,
}

impl OwnAutomations {
    #[must_use]
    pub fn new(
        automations: Vec<OwnAutomation>,
        today: AutomationDay,
        day_cost_micros: u64,
    ) -> Self {
        Self {
            automations,
            today,
            day_cost_micros,
        }
    }

    /// Every text of it that comes from the owner's files or from a run.
    pub fn texts_mut(&mut self) -> impl Iterator<Item = &mut String> {
        self.automations
            .iter_mut()
            .flat_map(OwnAutomation::texts_mut)
    }
}

/// What runs came to in a day.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AutomationDay {
    /// In millionths of a dollar.
    pub cost_micros: u64,
    pub tokens: u64,
    pub runs: u64,
}

impl AutomationDay {
    #[must_use]
    pub const fn new(cost_micros: u64, tokens: u64, runs: u64) -> Self {
        Self {
            cost_micros,
            tokens,
            runs,
        }
    }
}

/// Whether an automation is on, or why it is not.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum OwnAutomationState {
    On,
    Off,
    /// Its file or a script of it is not the one that the owner said yes to.
    Changed,
    /// Its file can't be read.
    Broken,
}

/// What starts an automation. One that has several has the first of them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum AutomationTrigger {
    #[default]
    Time,
    /// New commits on a branch.
    Git,
    /// Files that change.
    Files,
    /// A session that ends.
    Session,
    /// Something on GitHub.
    Github,
    /// What a script finds.
    Script,
}

/// One automation of the owner.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct OwnAutomation {
    pub name: String,
    pub state: OwnAutomationState,
    /// What it is for. Empty for one whose file can't be read.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub about: String,
    /// Why Servo turned it off, or why its file can't be used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// What keeps one that is on from doing all of its work.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trouble: Option<String>,
    /// Whether it does nothing until the owner looks at it, or answers a run.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub needs_you: bool,
    /// Whether the owner turned it on before, and it is still what they said yes to, so that it
    /// can run and be turned on without another look.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_approved: bool,
    #[serde(default)]
    pub trigger: AutomationTrigger,
    /// What starts it, in words.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub when: String,
    /// The folder that it works in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// The workflow that a run starts, in place of a task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow: Option<String>,
    /// The next times at which it starts, as RFC 3339.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub next: Vec<String>,
    /// When it last looked whether there is something for it, as RFC 3339.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_at: Option<String>,
    /// When it looks again, as RFC 3339.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_at: Option<String>,
    /// The runs that have not ended.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub running: Vec<AutomationWork>,
    /// Its last run that ended, or what kept one from starting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<AutomationRan>,
    pub today: AutomationDay,
}

impl OwnAutomation {
    #[must_use]
    pub fn new(name: impl Into<String>, state: OwnAutomationState) -> Self {
        Self {
            name: name.into(),
            state,
            about: String::new(),
            why: None,
            trouble: None,
            needs_you: false,
            is_approved: false,
            trigger: AutomationTrigger::default(),
            when: String::new(),
            cwd: None,
            workflow: None,
            next: Vec::new(),
            checked_at: None,
            check_at: None,
            running: Vec::new(),
            last: None,
            today: AutomationDay::default(),
        }
    }

    with_fields!(
        with_about => about: String,
        with_why => why: Option<String>,
        with_trouble => trouble: Option<String>,
        with_needs_you => needs_you: bool,
        with_is_approved => is_approved: bool,
        with_trigger => trigger: AutomationTrigger,
        with_when => when: String,
        with_cwd => cwd: Option<String>,
        with_workflow => workflow: Option<String>,
        with_next => next: Vec<String>,
        with_checked_at => checked_at: Option<String>,
        with_check_at => check_at: Option<String>,
        with_running => running: Vec<AutomationWork>,
        with_last => last: Option<AutomationRan>,
        with_today => today: AutomationDay,
    );

    /// Every text of it that comes from the owner's files or from a run.
    pub fn texts_mut(&mut self) -> impl Iterator<Item = &mut String> {
        let items = self.running.iter_mut().filter_map(|run| run.item.as_mut());
        [&mut self.about, &mut self.when]
            .into_iter()
            .chain(&mut self.why)
            .chain(&mut self.trouble)
            .chain(items)
            .chain(self.last.iter_mut().flat_map(AutomationRan::texts_mut))
    }
}

/// A run of an automation that has not ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AutomationWork {
    /// Absent until its session is there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
    /// As RFC 3339.
    pub started_at: String,
    /// The title of what it is for, when a check found something.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
    /// Whether all that is left of it waits for the owner.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub needs_you: bool,
}

impl AutomationWork {
    #[must_use]
    pub fn new(session: Option<SessionId>, started_at: impl Into<String>) -> Self {
        Self {
            session,
            started_at: started_at.into(),
            item: None,
            needs_you: false,
        }
    }

    with_fields!(
        with_item => item: Option<String>,
        with_needs_you => needs_you: bool,
    );
}

/// How a run ended, or why none started.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum AutomationOutcome {
    Completed,
    /// A limit or somebody stopped it.
    Stopped,
    Failed,
    /// It did not start.
    Skipped,
    /// It did not start, because the runs before it did not help.
    GaveUp,
    /// What was found was the work of an automation, or a model said that there is nothing to
    /// do about it.
    Ignored,
}

/// A run that ended, or one that did not start.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AutomationRan {
    /// When it began or was passed over, as RFC 3339.
    pub at: String,
    /// As RFC 3339.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<String>,
    pub outcome: AutomationOutcome,
    /// The title of what it was for, when a check found something.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
    /// The first line of its answer, or why it stopped or did not start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub says: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionId>,
    /// In millionths of a dollar.
    pub cost_micros: u64,
}

impl AutomationRan {
    #[must_use]
    pub fn new(at: impl Into<String>, outcome: AutomationOutcome) -> Self {
        Self {
            at: at.into(),
            ended_at: None,
            outcome,
            item: None,
            says: None,
            session: None,
            cost_micros: 0,
        }
    }

    with_fields!(
        with_ended_at => ended_at: Option<String>,
        with_item => item: Option<String>,
        with_says => says: Option<String>,
        with_session => session: Option<SessionId>,
        with_cost_micros => cost_micros: u64,
    );

    fn texts_mut(&mut self) -> impl Iterator<Item = &mut String> {
        self.item.iter_mut().chain(&mut self.says)
    }
}

/// Read one automation whole.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadAutomation {
    pub name: String,
}

/// Asks which automation started a session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadAutomationOf {
    pub session: SessionId,
}

impl ReadAutomationOf {
    #[must_use]
    pub const fn new(session: SessionId) -> Self {
        Self { session }
    }
}

/// The run of an automation that a session is.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AutomationOf {
    /// Absent for a session that the owner started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<AutomationRun>,
    /// The title of what it was for, when a check found something.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
}

impl AutomationOf {
    #[must_use]
    pub const fn new(run: Option<AutomationRun>, item: Option<String>) -> Self {
        Self { run, item }
    }

    /// The texts in it that somebody else wrote.
    pub fn texts_mut(&mut self) -> impl Iterator<Item = &mut String> {
        self.item.iter_mut()
    }
}

impl ReadAutomation {
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into() }
    }
}

/// One automation whole.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AutomationDetail {
    pub automation: OwnAutomation,
    /// Where its file is.
    pub file: String,
    /// When the owner turned on what they said yes to, as RFC 3339.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_at: Option<String>,
    /// Whether a change to it is saved that the owner has not turned on.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub has_change: bool,
    /// What a run is told to do. Empty for one that starts a workflow.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub task: String,
    /// What the workflow is given.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub inputs: BTreeMap<String, String>,
    /// The scripts that look whether there is something for it, as they are saved.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scripts: Vec<AutomationScript>,
    /// When it starts and what it may do, in the words of the page that turns it on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub facts: Vec<QuestionSection>,
    /// Absent when its file can't be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<AutomationLimits>,
    /// The last lines of its log, the newest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub runs: Vec<AutomationRan>,
}

impl AutomationDetail {
    #[must_use]
    pub fn new(automation: OwnAutomation, file: impl Into<String>) -> Self {
        Self {
            automation,
            file: file.into(),
            approved_at: None,
            has_change: false,
            task: String::new(),
            inputs: BTreeMap::new(),
            scripts: Vec::new(),
            facts: Vec::new(),
            limits: None,
            runs: Vec::new(),
        }
    }

    with_fields!(
        with_approved_at => approved_at: Option<String>,
        with_has_change => has_change: bool,
        with_task => task: String,
        with_inputs => inputs: BTreeMap<String, String>,
        with_scripts => scripts: Vec<AutomationScript>,
        with_facts => facts: Vec<QuestionSection>,
        with_limits => limits: Option<AutomationLimits>,
        with_runs => runs: Vec<AutomationRan>,
    );

    /// Every text of it that comes from the owner's files or from a run.
    pub fn texts_mut(&mut self) -> impl Iterator<Item = &mut String> {
        let facts = self.facts.iter_mut().flat_map(section_texts);
        self.automation
            .texts_mut()
            .chain([&mut self.task])
            .chain(self.inputs.values_mut())
            .chain(self.scripts.iter_mut().map(|script| &mut script.text))
            .chain(facts)
            .chain(self.runs.iter_mut().flat_map(AutomationRan::texts_mut))
    }
}

fn section_texts(section: &mut QuestionSection) -> impl Iterator<Item = &mut String> {
    let lines = section.lines.iter_mut().flat_map(QuestionLine::texts_mut);
    std::iter::once(&mut section.title).chain(lines)
}

/// A script of an automation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AutomationScript {
    pub file: String,
    pub text: String,
    /// The language that it is in, such as `python`.
    pub language: String,
}

impl AutomationScript {
    #[must_use]
    pub fn new(
        file: impl Into<String>,
        text: impl Into<String>,
        language: impl Into<String>,
    ) -> Self {
        Self {
            file: file.into(),
            text: text.into(),
            language: language.into(),
        }
    }
}

/// What the runs of an automation may use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AutomationLimits {
    /// What one run may cost, in millionths of a dollar. Absent when its model has no known
    /// price, and `tokens` holds it instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_micros: Option<u64>,
    /// The same for all of a day.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub day_cost_micros: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub day_tokens: Option<u64>,
    pub day_runs: u64,
    /// How long one run may take, in milliseconds.
    pub time_ms: u64,
}

impl AutomationLimits {
    #[must_use]
    pub fn new(day_runs: u64, time_ms: u64) -> Self {
        Self {
            cost_micros: None,
            day_cost_micros: None,
            tokens: None,
            day_tokens: None,
            day_runs,
            time_ms,
        }
    }

    with_fields!(
        with_cost_micros => cost_micros: Option<u64>,
        with_day_cost_micros => day_cost_micros: Option<u64>,
        with_tokens => tokens: Option<u64>,
        with_day_tokens => day_tokens: Option<u64>,
    );
}

/// Read what the owner has to know before an automation is on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct LookAtAutomation {
    pub name: String,
}

impl LookAtAutomation {
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into() }
    }
}

/// What to ask the owner before an automation is on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AutomationOffer {
    /// Names what the page shows, for [`TurnOnAutomation`] and [`TestAutomation`].
    pub digest: String,
    /// The whole automation, which begins with what is different.
    pub page: QuestionPage,
    /// The hosts that its scripts reach now, and did not when the owner last said yes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub new_hosts: Vec<String>,
}

impl AutomationOffer {
    #[must_use]
    pub fn new(digest: impl Into<String>, page: QuestionPage) -> Self {
        Self {
            digest: digest.into(),
            page,
            new_hosts: Vec::new(),
        }
    }

    with_fields!(with_new_hosts => new_hosts: Vec<String>);

    /// Every text of it that comes from the automation.
    pub fn texts_mut(&mut self) -> impl Iterator<Item = &mut String> {
        self.page.texts_mut()
    }
}

/// Turn an automation on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct TurnOnAutomation {
    pub name: String,
    /// What the owner saw in its [`AutomationOffer`], and anything else is refused. Without one,
    /// only an automation is turned on that [is approved](OwnAutomation::is_approved).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
}

impl TurnOnAutomation {
    #[must_use]
    pub fn new(name: impl Into<String>, digest: Option<String>) -> Self {
        Self {
            name: name.into(),
            digest,
        }
    }
}

/// An automation is on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AutomationTurnedOn {
    /// When it runs, as a sentence without its full stop.
    pub says: String,
}

impl AutomationTurnedOn {
    #[must_use]
    pub fn new(says: impl Into<String>) -> Self {
        Self { says: says.into() }
    }
}

/// Turn an automation off. A run that is at work goes on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct TurnOffAutomation {
    pub name: String,
}

impl TurnOffAutomation {
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into() }
    }
}

/// Start a run of an automation now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct RunAutomation {
    pub name: String,
    /// Whether the owner was told that a limit of the day is reached, and goes past it. The
    /// limits of the run hold all the same.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub past_limits: bool,
}

impl RunAutomation {
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            past_limits: false,
        }
    }

    with_fields!(with_past_limits => past_limits: bool);
}

/// What became of [`RunAutomation`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "is", rename_all = "snake_case")]
#[non_exhaustive]
pub enum AutomationStart {
    #[non_exhaustive]
    Started { session: SessionId },
    /// A limit of the day is reached, which the owner can go past.
    #[non_exhaustive]
    Full {
        /// Which one, and what still holds.
        why: String,
    },
}

impl AutomationStart {
    #[must_use]
    pub fn started(session: SessionId) -> Self {
        Self::Started { session }
    }

    #[must_use]
    pub fn full(why: impl Into<String>) -> Self {
        Self::Full { why: why.into() }
    }
}

/// Look once what an automation would start for. Nothing starts, and nothing counts as seen.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct TestAutomation {
    pub name: String,
    /// What the owner saw in its [`AutomationOffer`]. A script that they have not said yes to
    /// only runs with this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
}

impl TestAutomation {
    #[must_use]
    pub fn new(name: impl Into<String>, digest: Option<String>) -> Self {
        Self {
            name: name.into(),
            digest,
        }
    }
}

/// What a [`TestAutomation`] found.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AutomationTrial {
    /// The new ones first.
    pub found: Vec<AutomationFound>,
    /// Whether it never looked before. What is there then starts nothing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_first: bool,
    /// What did not work, each with the end of what its script printed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub problems: Vec<String>,
}

impl AutomationTrial {
    #[must_use]
    pub fn new(found: Vec<AutomationFound>, problems: Vec<String>) -> Self {
        Self {
            found,
            is_first: false,
            problems,
        }
    }

    with_fields!(with_is_first => is_first: bool);

    /// Every text of it that comes from outside.
    pub fn texts_mut(&mut self) -> impl Iterator<Item = &mut String> {
        let titles = self.found.iter_mut().map(|found| &mut found.title);
        titles.chain(&mut self.problems)
    }
}

/// Something that an automation would start for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AutomationFound {
    pub title: String,
    pub is_new: bool,
}

impl AutomationFound {
    #[must_use]
    pub fn new(title: impl Into<String>, is_new: bool) -> Self {
        Self {
            title: title.into(),
            is_new,
        }
    }
}

/// Write an automation from what a person filled in. One that needs a script, several starts, or
/// other settings is written as a file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CreateAutomation {
    /// What a run is told to do. Its name and its line in a list come from its first sentence.
    pub task: String,
    /// The folder that it works in.
    pub cwd: PathBuf,
    pub start: NewAutomationStart,
    /// Whether each run has a worktree of its own.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub worktree: bool,
    /// What one run may cost, in millionths of a dollar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_micros: Option<u64>,
    /// Whether the person also said yes to turning it on.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub turn_on: bool,
}

impl CreateAutomation {
    #[must_use]
    pub fn new(
        task: impl Into<String>,
        cwd: impl Into<PathBuf>,
        start: NewAutomationStart,
    ) -> Self {
        Self {
            task: task.into(),
            cwd: cwd.into(),
            start,
            worktree: false,
            cost_micros: None,
            turn_on: false,
        }
    }

    with_fields!(
        with_worktree => worktree: bool,
        with_cost_micros => cost_micros: Option<u64>,
        with_turn_on => turn_on: bool,
    );
}

/// What starts a [`CreateAutomation`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "is", rename_all = "snake_case")]
#[non_exhaustive]
pub enum NewAutomationStart {
    /// Each time that a cron line of five fields names, in the time zone of this computer.
    Cron { line: String },
    /// Again and again, such as `1h`.
    Every { every: String },
    /// Once, at a local time such as `2027-01-04T09:00`.
    Once { at: String },
    /// New commits on a branch.
    Git { branch: String },
    /// Files that change, as patterns below the folder.
    Files { paths: Vec<String> },
    /// Something in the repository that the folder has on GitHub.
    Github {
        event: NewAutomationEvent,
        /// Which label, for [`NewAutomationEvent::Labeled`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        /// Whether only what the owner opened counts.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        mine: bool,
    },
}

/// What happens on GitHub that starts an automation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum NewAutomationEvent {
    CiFailed,
    ReviewRequested,
    Assigned,
    Labeled,
    Commented,
}

/// What became of a [`CreateAutomation`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AutomationCreated {
    pub name: String,
    /// When it runs, as a sentence without its full stop. Absent for one that is off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub says: Option<String>,
    /// Why it is off, when it was to be on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trouble: Option<String>,
}

impl AutomationCreated {
    #[must_use]
    pub fn new(name: impl Into<String>, says: Option<String>) -> Self {
        Self {
            name: name.into(),
            says,
            trouble: None,
        }
    }

    with_fields!(with_trouble => trouble: Option<String>);
}

/// Delete an automation, with its scripts and its log. Its sessions stay.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct RemoveAutomation {
    pub name: String,
}

impl RemoveAutomation {
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into() }
    }
}

/// Ask what ran since this was last asked, by an app or by a terminal that started. Whoever
/// asks is told once.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ReadAutomationNews {}

/// The runs that ended meanwhile. Those that the owner started are not among them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AutomationNews {
    pub ran: u64,
    /// How many of them did not finish.
    pub unfinished: u64,
}

impl AutomationNews {
    #[must_use]
    pub const fn new(ran: u64, unfinished: u64) -> Self {
        Self { ran, unfinished }
    }
}
