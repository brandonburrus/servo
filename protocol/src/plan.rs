//! A plan of the model's that the owner answers, and the tasks that come out of it.

use serde::{Deserialize, Serialize};

/// How a plan stands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PlanState {
    /// The model looks around and writes it. The project is held.
    #[default]
    Planning,
    /// The owner is to answer it, or a changed copy of it. The project is held.
    Waiting,
    /// It is approved, and its tasks are worked on.
    Working,
    /// No task is left to do.
    Completed,
    /// It is not worked on any more, or another session works on it.
    Ended,
    /// One that this build does not know.
    #[serde(other)]
    Unknown,
}

/// A plan, and how far it is.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PlanFacts {
    /// Its number in the session, from 1.
    pub id: u32,
    #[serde(default)]
    pub state: PlanState,
    /// Empty until one was proposed.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// Whether the sandbox keeps the project as it is while it is held.
    #[serde(default)]
    pub enforced: bool,
    /// Whether it was approved before, so that what waits is a changed copy.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub changed: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tasks: Vec<PlanItem>,
    #[serde(default)]
    pub done: usize,
    /// How many tasks there are, without those that were dropped or have others below them.
    #[serde(default)]
    pub total: usize,
    #[serde(default, skip_serializing_if = "is_none")]
    pub failed: usize,
    /// The names of the files that come with it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
}

impl PlanFacts {
    #[must_use]
    pub fn new(id: u32, state: PlanState) -> Self {
        Self {
            id,
            state,
            ..Self::default()
        }
    }

    /// Whether the plan is neither completed nor ended.
    #[must_use]
    pub fn is_open(&self) -> bool {
        matches!(
            self.state,
            PlanState::Planning | PlanState::Waiting | PlanState::Working
        )
    }
}

// serde hands a reference to `skip_serializing_if`.
#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_none(count: &usize) -> bool {
    *count == 0
}

/// How a task stands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum TaskState {
    #[default]
    Open,
    Done,
    /// It can't go on.
    Waiting,
    /// It was tried and did not work.
    Failed,
    /// It is not needed or wanted any more.
    Dropped,
}

impl TaskState {
    /// The mark that surfaces draw before a task.
    #[must_use]
    pub const fn mark(self) -> char {
        match self {
            Self::Open => '○',
            Self::Done => '✓',
            Self::Waiting => '…',
            Self::Failed => '✗',
            Self::Dropped => '–',
        }
    }
}

/// What a plan that waits for the owner does to a task.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum TaskChange {
    New,
    Removed,
}

/// One entry of a list of tasks. They are done from top to bottom.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum PlanItem {
    Task(PlanTask),
    /// Tasks that don't need each other.
    AnyOrder {
        tasks: Vec<PlanTask>,
    },
}

/// A task of a plan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PlanTask {
    /// Such as `1.2`. It stays with the task, and the order of the list says what comes next.
    pub number: String,
    /// One line of Markdown.
    pub words: String,
    /// With tasks below it, how those stand together.
    #[serde(default)]
    pub state: TaskState,
    /// Why it failed, waits, or was dropped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change: Option<TaskChange>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub below: Vec<PlanItem>,
}

impl PlanTask {
    #[must_use]
    pub fn new(number: impl Into<String>, words: impl Into<String>, state: TaskState) -> Self {
        Self {
            number: number.into(),
            words: words.into(),
            state,
            why: None,
            change: None,
            below: Vec::new(),
        }
    }

    with_fields!(
        with_why => why: Option<String>,
        with_change => change: Option<TaskChange>,
        with_below => below: Vec<PlanItem>,
    );

    fn texts_mut<'a>(&'a mut self, into: &mut Vec<&'a mut String>) {
        into.push(&mut self.words);
        into.extend(&mut self.why);
        for item in &mut self.below {
            item.texts_mut(into);
        }
    }
}

impl PlanItem {
    pub(crate) fn texts_mut<'a>(&'a mut self, into: &mut Vec<&'a mut String>) {
        match self {
            Self::Task(task) => task.texts_mut(into),
            Self::AnyOrder { tasks } => tasks.iter_mut().for_each(|task| task.texts_mut(into)),
        }
    }
}

/// What the log says of an answer of the owner to a plan, as a `plugin.event` of `plan`.
///
/// The notes are the owner's own words, and nothing else in it is.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PlanAnswered {
    pub id: u32,
    /// Such as `approve`, `hand_off`, `goal`, `send_back`, `cancel`, or `notes` for some that
    /// were sent while the plan was carried out.
    pub answer: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub notes: String,
}

impl PlanAnswered {
    /// The plugin that writes them.
    pub const PLUGIN: &str = "plan";
    /// The kind of the event.
    pub const KIND: &str = "plan.answered";

    #[must_use]
    pub fn new(id: u32, answer: impl Into<String>, notes: impl Into<String>) -> Self {
        Self {
            id,
            answer: answer.into(),
            notes: notes.into(),
        }
    }

    /// Read one from a `plugin.event`. `None` for any other.
    #[must_use]
    pub fn read(plugin: &str, kind: &str, data: &serde_json::Value) -> Option<Self> {
        let is_one = plugin == Self::PLUGIN && kind == Self::KIND;
        is_one.then(|| Self::deserialize(data).ok()).flatten()
    }
}
