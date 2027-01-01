//! The tasks of a plan: their numbers, how each stands, and what the model and the owner read
//! of them.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use servo_agent_plugin_sdk::protocol::{PlanItem, PlanTask, TaskChange, TaskState};

use crate::files::with_files;
use crate::parse::{self, LEVELS, Listed, MOST};
use crate::words::tasks as counted;

/// Why a task was given up that a changed plan leaves out.
const REPLACED: &str = "replaced by the changed plan";

/// One entry of the list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Item {
    Task(Task),
    /// Tasks that don't need each other. It has no number and no state.
    AnyOrder(Vec<Task>),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Task {
    /// Such as `1.2`. It stays with the task.
    pub(crate) number: String,
    pub(crate) words: String,
    /// How it stands, when no task is below it. With some below, it goes by them.
    state: TaskState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    why: Option<String>,
    /// What a plan that the owner has not answered does to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    change: Option<TaskChange>,
    below: Below,
}

/// The tasks of one level. The number of the last one that was given stays when the task goes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Below {
    items: Vec<Item>,
    last: u32,
}

/// All tasks of a plan.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct Tasks(Below);

/// How many tasks there are, by how they stand. Only those with none below them count, and
/// not the dropped ones.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Counts {
    pub(crate) total: usize,
    pub(crate) done: usize,
    pub(crate) failed: usize,
    pub(crate) waiting: usize,
}

impl Counts {
    /// Whether nothing is left to do.
    pub(crate) const fn is_over(self) -> bool {
        self.done + self.failed == self.total
    }
}

/// Where a new task goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    End,
    Under(String),
    Before(String),
}

impl Task {
    fn new(number: String, words: String) -> Self {
        Self {
            number,
            words,
            state: TaskState::Open,
            why: None,
            change: None,
            below: Below::default(),
        }
    }

    pub(crate) fn state(&self) -> TaskState {
        if self.below.items.is_empty() {
            return self.state;
        }
        let mut leaves = Vec::new();
        self.below.leaves(&mut leaves);
        let has = |state| leaves.iter().any(|task| task.state == state);
        // The first that some task has says how the whole stands.
        let order = [
            TaskState::Open,
            TaskState::Waiting,
            TaskState::Failed,
            TaskState::Done,
        ];
        order
            .into_iter()
            .find(|state| has(*state))
            .unwrap_or(TaskState::Dropped)
    }

    fn is_over(&self) -> bool {
        matches!(self.state(), TaskState::Done | TaskState::Dropped)
    }

    fn set(&mut self, state: TaskState, why: Option<&str>) {
        self.state = state;
        self.why = why.map(str::to_owned);
    }

    /// Mark it, or with tasks below it those that the mark is meant for.
    fn mark(&mut self, state: TaskState, why: Option<&str>) {
        if self.below.items.is_empty() {
            return self.set(state, why);
        }
        self.below.each_leaf(&mut |task| {
            let goes = match state {
                TaskState::Open => true,
                TaskState::Done => task.state != TaskState::Dropped,
                _ => matches!(task.state, TaskState::Open | TaskState::Waiting),
            };
            if goes {
                task.set(state, why);
            }
        });
    }

    /// Drop what is not finished in it, because a changed plan has it no more.
    fn replace(&mut self) {
        if self.below.items.is_empty() {
            if !matches!(self.state, TaskState::Done | TaskState::Dropped) {
                self.set(TaskState::Dropped, Some(REPLACED));
                self.change = Some(TaskChange::Removed);
            }
            return;
        }
        for task in self.below.tasks_mut() {
            task.replace();
        }
        if self.state() == TaskState::Dropped {
            let mut leaves = Vec::new();
            self.below.leaves(&mut leaves);
            if leaves.iter().any(|task| task.change.is_some()) {
                self.change = Some(TaskChange::Removed);
            }
        }
    }

    fn suffix(&self) -> String {
        let why = self.why.as_deref();
        let because = |state: &str| match why {
            Some(why) => format!(" ({state}: {why})"),
            None => format!(" ({state})"),
        };
        match (self.state(), self.below.items.is_empty()) {
            (TaskState::Done, _) => " (done)".to_owned(),
            (_, false) => String::new(),
            (TaskState::Waiting, _) => because("waiting"),
            (TaskState::Failed, _) => because("failed"),
            (TaskState::Dropped, _) => because("dropped"),
            _ => String::new(),
        }
    }

    /// As the model reads it, such as `1. Add the store`.
    pub(crate) fn line(&self) -> String {
        format!("{} {}", dotted(&self.number), self.words)
    }

    fn shown(&self) -> PlanTask {
        PlanTask::new(self.number.clone(), with_files(&self.words), self.state())
            .with_why(self.why.clone().filter(|_| self.below.items.is_empty()))
            .with_change(self.change)
            .with_below(self.below.shown())
    }
}

/// The number as the model reads it. One of the first level has a dot, since it would read as
/// a part of the words.
pub(crate) fn dotted(number: &str) -> String {
    match number.contains('.') {
        true => number.to_owned(),
        false => format!("{number}."),
    }
}

impl Below {
    fn tasks(&self) -> impl Iterator<Item = &Task> {
        self.items.iter().flat_map(|item| match item {
            Item::Task(task) => std::slice::from_ref(task),
            Item::AnyOrder(tasks) => tasks.as_slice(),
        })
    }

    fn tasks_mut(&mut self) -> impl Iterator<Item = &mut Task> {
        self.items.iter_mut().flat_map(|item| match item {
            Item::Task(task) => std::slice::from_mut(task),
            Item::AnyOrder(tasks) => tasks.as_mut_slice(),
        })
    }

    fn leaves<'a>(&'a self, into: &mut Vec<&'a Task>) {
        for task in self.tasks() {
            match task.below.items.is_empty() {
                true => into.push(task),
                false => task.below.leaves(into),
            }
        }
    }

    fn each_leaf(&mut self, change: &mut impl FnMut(&mut Task)) {
        for task in self.tasks_mut() {
            match task.below.items.is_empty() {
                true => change(task),
                false => task.below.each_leaf(change),
            }
        }
    }

    fn each(&mut self, change: &mut impl FnMut(&mut Task)) {
        for task in self.tasks_mut() {
            change(task);
            task.below.each(change);
        }
    }

    fn count(&self) -> usize {
        self.tasks().map(|task| 1 + task.below.count()).sum()
    }

    /// The next free number below `above`.
    fn number(&mut self, above: &str) -> String {
        self.last += 1;
        match above {
            "" => self.last.to_string(),
            above => format!("{above}.{}", self.last),
        }
    }

    fn fresh(above: &str, listed: &[Listed]) -> Self {
        Self::merged(&Self::default(), above, listed, None)
    }

    /// `listed` as the tasks below `above`, where `was` has what stood there. What is the same
    /// stays as it is, and what `listed` leaves out stays when it is finished and is dropped
    /// otherwise.
    fn merged(was: &Self, above: &str, listed: &[Listed], change: Option<TaskChange>) -> Self {
        let mut old: Vec<Option<Task>> = was.tasks().cloned().map(Some).collect();
        // Which of the old ones stands at a place, to find the way back to where it was.
        let mut is_now: Vec<Option<String>> = vec![None; old.len()];
        let mut now = Self {
            items: Vec::with_capacity(listed.len()),
            last: was.last,
        };
        let mut task = |now: &mut Self, words: &str, below: &[Listed]| {
            let same = old.iter().position(|task| {
                task.as_ref().is_some_and(|task| {
                    let was_whole = below.is_empty() && !task.below.items.is_empty();
                    task.words == words && (!was_whole || task.is_over())
                })
            });
            let taken = same.and_then(|at| Some((at, old[at].take()?)));
            let Some((at, mut task)) = taken else {
                let mut task = Task::new(now.number(above), words.to_owned());
                task.change = change;
                task.below = Self::merged(&Self::default(), &task.number, below, change);
                return task;
            };
            task.change = None;
            is_now[at] = Some(task.number.clone());
            // Whoever lists it again wants it again.
            if task.state() == TaskState::Dropped {
                task.mark(TaskState::Open, None);
            }
            if !below.is_empty() {
                task.below = Self::merged(&task.below, &task.number, below, change);
            }
            task
        };
        for item in listed {
            let item = match item {
                Listed::Task { words, below } => Item::Task(task(&mut now, words, below)),
                Listed::AnyOrder(group) => {
                    let each = group.iter().filter_map(|item| match item {
                        Listed::Task { words, below } => Some(task(&mut now, words, below)),
                        Listed::AnyOrder(_) => None,
                    });
                    Item::AnyOrder(each.collect())
                }
            };
            now.items.push(item);
        }
        let mut before: Option<String> = None;
        for (left, is_now) in old.into_iter().zip(is_now) {
            let Some(mut left) = left else {
                before = is_now;
                continue;
            };
            left.change = None;
            left.replace();
            let number = left.number.clone();
            now.put_after(before.as_deref(), left);
            before = Some(number);
        }
        now
    }

    /// Put `task` behind the one with the number `before`, or first.
    fn put_after(&mut self, before: Option<&str>, task: Task) {
        for (at, item) in self.items.iter_mut().enumerate() {
            match item {
                Item::Task(other) if before == Some(other.number.as_str()) => {
                    return self.items.insert(at + 1, Item::Task(task));
                }
                Item::AnyOrder(tasks) => {
                    let is_it = |other: &Task| before == Some(other.number.as_str());
                    if let Some(at) = tasks.iter().position(is_it) {
                        return tasks.insert(at + 1, task);
                    }
                }
                Item::Task(_) => {}
            }
        }
        self.items.insert(0, Item::Task(task));
    }

    fn find(&mut self, number: &str) -> Option<&mut Task> {
        for task in self.tasks_mut() {
            if task.number == number {
                return Some(task);
            }
            let is_below = number
                .strip_prefix(task.number.as_str())
                .is_some_and(|rest| rest.starts_with('.'));
            if is_below {
                return task.below.find(number);
            }
        }
        None
    }

    /// Put a task with `words` before the one with `number`, on its level.
    fn add_before(&mut self, above: &str, number: &str, words: &str) -> Option<Task> {
        let at = self.items.iter().position(|item| match item {
            Item::Task(task) => task.number == number,
            Item::AnyOrder(tasks) => tasks.iter().any(|task| task.number == number),
        });
        let Some(at) = at else {
            return self.tasks_mut().find_map(|task| {
                let above = task.number.clone();
                task.below.add_before(&above, number, words)
            });
        };
        let task = Task::new(self.number(above), words.to_owned());
        match &mut self.items[at] {
            Item::Task(_) => self.items.insert(at, Item::Task(task.clone())),
            Item::AnyOrder(tasks) => {
                let at = tasks.iter().position(|task| task.number == number);
                tasks.insert(at.unwrap_or(0), task.clone());
            }
        }
        Some(task)
    }

    fn list(&self, depth: usize, into: &mut String) {
        let indent = "   ".repeat(depth);
        for item in &self.items {
            match item {
                Item::Task(task) => task.list(depth, into),
                Item::AnyOrder(tasks) => {
                    into.push_str(&format!("{indent}In any order:\n"));
                    for task in tasks {
                        task.list(depth + 1, into);
                    }
                }
            }
        }
    }

    fn source(&self, indent: usize, into: &mut String) {
        for item in &self.items {
            match item {
                Item::Task(task) => task.source(indent, into),
                Item::AnyOrder(tasks) => {
                    let left = |task: &&Task| task.state() != TaskState::Dropped;
                    if tasks.iter().any(|task| left(&task)) {
                        into.push_str(&format!("{}- any order:\n", " ".repeat(indent)));
                    }
                    for task in tasks {
                        task.source(indent + 4, into);
                    }
                }
            }
        }
    }

    fn shown(&self) -> Vec<PlanItem> {
        let item = |item: &Item| match item {
            Item::Task(task) => PlanItem::Task(task.shown()),
            Item::AnyOrder(tasks) => PlanItem::AnyOrder {
                tasks: tasks.iter().map(Task::shown).collect(),
            },
        };
        self.items.iter().map(item).collect()
    }
}

impl Task {
    fn list(&self, depth: usize, into: &mut String) {
        let indent = "   ".repeat(depth);
        into.push_str(&format!("{indent}{}{}\n", self.line(), self.suffix()));
        if !self.is_over() {
            self.below.list(depth + 1, into);
        }
    }

    fn source(&self, indent: usize, into: &mut String) {
        if self.state() == TaskState::Dropped {
            return;
        }
        let spaces = " ".repeat(indent);
        let colon = if self.below.items.is_empty() { "" } else { ":" };
        into.push_str(&format!("{spaces}- {}{colon}\n", self.words));
        self.below.source(indent + 4, into);
    }
}

impl Tasks {
    pub(crate) fn new(listed: &[Listed]) -> Self {
        Self(Below::fresh("", listed))
    }

    /// These tasks as a changed plan with `listed` leaves them, with a mark at each that it
    /// adds or takes away.
    pub(crate) fn changed(&self, listed: &[Listed]) -> Self {
        Self(Below::merged(&self.0, "", listed, Some(TaskChange::New)))
    }

    /// The same without the marks, once the owner said yes.
    pub(crate) fn settled(mut self) -> Self {
        self.0.each(&mut |task| task.change = None);
        self
    }

    /// Drop what is not finished.
    pub(crate) fn give_up(&mut self, why: &str) {
        self.0.each_leaf(&mut |task| {
            if !matches!(task.state, TaskState::Done | TaskState::Dropped) {
                task.set(TaskState::Dropped, Some(why));
            }
        });
    }

    fn leaves(&self) -> Vec<&Task> {
        let mut leaves = Vec::new();
        self.0.leaves(&mut leaves);
        leaves
    }

    pub(crate) fn counts(&self) -> Counts {
        let mut counts = Counts::default();
        for task in self.leaves() {
            counts.total += usize::from(task.state != TaskState::Dropped);
            counts.done += usize::from(task.state == TaskState::Done);
            counts.failed += usize::from(task.state == TaskState::Failed);
            counts.waiting += usize::from(task.state == TaskState::Waiting);
        }
        counts
    }

    /// How many a changed plan adds and takes away, by those with nothing below them.
    pub(crate) fn changes(&self) -> (usize, usize) {
        let leaves = self.leaves();
        let count = |change| {
            let those = leaves.iter().filter(|task| task.change == Some(change));
            those.count()
        };
        (count(TaskChange::New), count(TaskChange::Removed))
    }

    /// Those with nothing below them that stand so, as the model reads them.
    pub(crate) fn that_are(&self, state: TaskState) -> Vec<String> {
        let leaves = self.leaves().into_iter();
        let those = leaves.filter(|task| task.state == state);
        those.map(Task::line).collect()
    }

    /// What comes next, as the model reads it.
    pub(crate) fn next(&self) -> Option<String> {
        let mut leaves = self.leaves().into_iter();
        leaves
            .find(|task| task.state == TaskState::Open)
            .map(Task::line)
    }

    /// Mark the tasks with these numbers. All of them are known, or none is marked. Gives them
    /// back as they were named, each once.
    pub(crate) fn mark(
        &mut self,
        numbers: &[String],
        state: TaskState,
        why: Option<&str>,
    ) -> Result<Vec<Task>, String> {
        let mut seen = HashSet::new();
        let mut marked = Vec::new();
        for number in numbers {
            let number = number.trim_end_matches('.');
            if self.0.find(number).is_none() {
                return Err(self.unknown(number));
            }
            if seen.insert(number) {
                marked.push(number);
            }
        }
        let mark = |number| {
            let task = self.0.find(number)?;
            task.mark(state, why);
            Some(task.clone())
        };
        Ok(marked.into_iter().filter_map(mark).collect())
    }

    fn unknown(&self, number: &str) -> String {
        format!("there is no task {number}. The tasks are:\n{}", self.list())
    }

    /// Add a task that the plan does not have.
    pub(crate) fn add(&mut self, words: &str, place: &Place) -> Result<Task, String> {
        let words = parse::check(words)?;
        if self.0.count() >= MOST {
            return Err(format!(
                "the plan has {}, and no more are kept",
                counted(MOST)
            ));
        }
        let number = match place {
            Place::End => {
                let task = Task::new(self.0.number(""), words);
                self.0.items.push(Item::Task(task.clone()));
                return Ok(task);
            }
            Place::Under(number) | Place::Before(number) => number.trim_end_matches('.'),
        };
        let unknown = self.unknown(number);
        if matches!(place, Place::Before(_)) {
            return self.0.add_before("", number, &words).ok_or(unknown);
        }
        let above = self.0.find(number).ok_or(unknown)?;
        if number.split('.').count() >= LEVELS {
            return Err(format!(
                "task {number} is on the lowest of {LEVELS} levels. Add it before or after that one"
            ));
        }
        // From now on it goes by what is below it.
        above.set(TaskState::Open, None);
        let task = Task::new(above.below.number(number), words);
        above.below.items.push(Item::Task(task.clone()));
        Ok(task)
    }

    /// The list as the model reads it.
    pub(crate) fn list(&self) -> String {
        let mut list = String::new();
        self.0.list(0, &mut list);
        list.truncate(list.trim_end().len());
        list
    }

    /// The list as `plan.md` has it, without the dropped ones.
    pub(crate) fn source(&self) -> String {
        let mut source = "tasks:\n".to_owned();
        self.0.source(2, &mut source);
        source
    }

    /// The list as a surface draws it.
    pub(crate) fn shown(&self) -> Vec<PlanItem> {
        self.0.shown()
    }
}

#[cfg(test)]
mod tests;
