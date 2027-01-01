//! A run: which steps have ended, what they gave, and which ones start next.
//!
//! Nothing here does the work of a step or waits for it. Whoever holds a [`Run`] carries out
//! its [`Action`]s and says how each step [ended](Run::ended). So the whole order of a
//! workflow can be tested without an agent, and written down after every change.
//!
//! A heading becomes a *stage* wherever it is reached. A stage has a *lane* for each entry
//! that runs beside the others, or one. A lane has *tries*, one more after each retry. A try
//! has *rounds*, one more each time the step repeats. Each round is a [`Work`], which is an
//! agent, a command, or the stages of a group.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::file::{Kind, Parallel, Step, Workflow};
use crate::plan::{Plan, at_once_many, in_turn};
use crate::value::Value;

mod advance;
mod change;
mod grow;
mod keep;
mod repair;
mod see;
mod tree;

pub(crate) use advance::NOT_PAUSED;
pub(crate) use change::{Changes, settings};
use grow::Grows;
pub(crate) use see::{Seen, whole, with_defaults};

/// The most steps that one run starts.
pub(crate) const STEPS_MAX: usize = 1_000;

/// How far a run is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Steps work, or are about to.
    #[default]
    Running,
    /// Only a repair lets it go on.
    Blocked,
    /// It was cut off, and goes on when somebody says so.
    Interrupted,
    /// A limit holds it up. It goes on when somebody says so.
    Limited,
    /// Every step has ended.
    Finished,
    /// A step failed that the run ends with.
    Failed,
    /// Somebody stopped it.
    Stopped,
}

impl State {
    /// Whether steps start by themselves.
    pub(crate) fn goes_on(self) -> bool {
        matches!(self, Self::Running | Self::Blocked)
    }

    /// Whether it waits to be [resumed](Run::resume).
    pub(crate) fn is_paused(self) -> bool {
        matches!(self, Self::Interrupted | Self::Limited)
    }
}

/// How far a step is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Progress {
    /// It has not started.
    Waiting,
    /// It works.
    Running,
    /// It was cut off, and starts again when the run goes on.
    Interrupted,
    /// It has ended and gave its results.
    Finished,
    /// It has ended without them.
    Failed,
    /// It does not run, because its condition does not hold or the owner said so.
    Skipped,
    /// It did not run, or was stopped, because what it is part of had already ended.
    LeftOut,
}

/// Something that whoever holds the run has to do. The number is that of the [`Work`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Prepare the folders of the workflow, and say when they [are](Run::prepared).
    Prepare,
    /// Start this agent or command.
    Start(usize),
    /// Ask the script of this group what comes next, and hand its [answer](Run::answered) in.
    Decide(usize),
    /// Stop it. How it ends does not matter any more.
    Stop(usize),
    /// End the worktree that began with it, and say what is [left](Run::closed).
    Close(usize),
}

/// How an agent or a command ended.
#[derive(Clone, Debug, PartialEq)]
pub enum Ended {
    /// With these results.
    Finished(BTreeMap<String, Value>),
    /// Without them, for this reason.
    Failed(String),
}

/// A heading at one place in the run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Stage {
    pub(crate) step: usize,
    /// The group that it is in.
    pub(crate) inside: Option<usize>,
    pub(crate) state: Progress,
    pub(crate) lanes: Vec<Lane>,
    /// What the script of its group gave it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) given: BTreeMap<String, Given>,
}

/// One of the entries that a stage runs for, or its only one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Lane {
    pub(crate) entry: Option<Given>,
    pub(crate) state: Progress,
    /// The rounds of each try.
    pub(crate) tries: Vec<Vec<usize>>,
    /// Whether the run goes on although it has failed.
    pub(crate) passed_over: bool,
    /// Whether it failed because its rounds ran out, so that the last one has results.
    pub(crate) ran_out: bool,
    /// Whether it met `keep if`.
    pub(crate) kept: Option<bool>,
    /// How far its worktree is.
    #[serde(default)]
    pub(crate) tree: Tree,
}

impl Lane {
    /// Whether the run is done with it. It is not with one that waits for a repair, nor with
    /// one that never came to run or to its end.
    pub(crate) fn is_done(&self) -> bool {
        match self.state {
            Progress::Finished | Progress::Skipped => true,
            Progress::Failed => self.passed_over,
            Progress::Waiting | Progress::Running | Progress::Interrupted | Progress::LeftOut => {
                false
            }
        }
    }
}

/// How far the worktree of a lane is.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Tree {
    /// It is there as soon as a step needs it, if the lane has one at all.
    #[default]
    Open,
    /// The work has ended, and the worktree is being looked at.
    Closing,
    /// It is over, with the branch that has its commits.
    Closed(Option<String>),
}

/// A value, and whether a step or somebody outside had a part in it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Given {
    pub(crate) value: Value,
    pub(crate) from_step: bool,
}

/// One time that a heading was started.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Work {
    pub(crate) stage: usize,
    pub(crate) lane: usize,
    /// How many of this heading there are up to this one.
    pub(crate) number: u32,
    pub(crate) state: Progress,
    /// What it gave.
    pub(crate) results: BTreeMap<String, Value>,
    /// Why it failed or was stopped.
    pub(crate) reason: Option<String>,
    /// The stages of a group.
    pub(crate) stages: Vec<usize>,
    /// Whether `until` held in it, once that was looked at.
    pub(crate) held: Option<bool>,
    /// The inputs of the workflow that the step runs.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) given: BTreeMap<String, Given>,
    /// How far the script is that starts the steps of this group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) grows: Option<Grows>,
}

impl Work {
    /// Whether it is an agent, a command, or a question, and not a group of steps.
    pub(crate) fn is_leaf(&self) -> bool {
        self.stages.is_empty() && self.grows.is_none()
    }
}

/// A workflow that is carried out.
#[derive(Clone, Debug)]
pub struct Run {
    workflow: Workflow,
    inputs: BTreeMap<String, Value>,
    pub(crate) record: Record,
    actions: Vec<Action>,
    /// Whether somebody is told to prepare its folders.
    is_preparing: bool,
}

/// Everything about a run that changes.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Record {
    pub(crate) state: State,
    /// Why it has failed or was stopped.
    pub(crate) reason: Option<String>,
    pub(crate) tops: Vec<usize>,
    pub(crate) stages: Vec<Stage>,
    pub(crate) works: Vec<Work>,
    /// Whether nothing can start yet, because the folders of the workflow are not prepared.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) unprepared: bool,
    /// The inputs that nobody here wrote.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(crate) outside: BTreeSet<String>,
}

impl Run {
    /// A run of `workflow` with these inputs, which have the types it asks for. Nothing has
    /// started before the first [`advance`](Self::advance).
    #[must_use]
    pub fn new(workflow: Workflow, inputs: BTreeMap<String, Value>) -> Self {
        let mut record = Record {
            state: State::Running,
            reason: None,
            tops: Vec::new(),
            stages: Vec::new(),
            works: Vec::new(),
            unprepared: workflow.is_prepared_first(),
            outside: BTreeSet::new(),
        };
        for step in Plan::new(&workflow).tops {
            let stage = record.stage(step, None);
            record.tops.push(stage);
        }
        Self {
            workflow,
            inputs,
            record,
            actions: Vec::new(),
            is_preparing: false,
        }
    }

    /// The same run, whose inputs `outside` nobody here wrote. They are held as a result of a
    /// step is.
    pub(crate) fn with_outside(mut self, outside: BTreeSet<String>) -> Self {
        self.record.outside = outside;
        self
    }

    /// The run that `record` was written down of.
    pub(crate) fn restored(
        workflow: Workflow,
        inputs: BTreeMap<String, Value>,
        record: Record,
    ) -> Self {
        Self {
            workflow,
            inputs,
            record,
            actions: Vec::new(),
            is_preparing: false,
        }
    }

    /// What it was given.
    pub(crate) fn inputs(&self) -> &BTreeMap<String, Value> {
        &self.inputs
    }

    /// Whether the steps directly in the group `work` start together.
    pub(crate) fn is_together(&self, work: usize) -> bool {
        together(&self.step(work).kind)
    }

    /// Whether a heading is called `name`.
    pub(crate) fn workflow_has(&self, name: &str) -> bool {
        Plan::new(&self.workflow).called(name).is_some()
    }

    /// The heading at place `step` of the file.
    pub(crate) fn heading(&self, step: usize) -> &Step {
        Plan::new(&self.workflow).nodes[step].step
    }

    /// Whether `work` is a question to the owner.
    pub(crate) fn is_question(&self, work: usize) -> bool {
        matches!(self.step(work).kind, Kind::Ask { .. })
    }

    /// The questions that wait for the owner.
    pub(crate) fn questions(&self) -> Vec<usize> {
        let mut working = self.working();
        working.retain(|work| self.is_question(*work));
        working
    }

    /// The step that `work` is one time of.
    pub(crate) fn step(&self, work: usize) -> &Step {
        self.heading(self.record.stages[self.record.works[work].stage].step)
    }

    /// Whether `work` is the last round of a loop that ran out.
    pub(crate) fn has_run_out(&self, work: usize) -> bool {
        let Work { stage, lane, .. } = self.record.works[work];
        let lane = &self.record.stages[stage].lanes[lane];
        let last = lane.tries.last().and_then(|rounds| rounds.last());
        lane.ran_out && last == Some(&work)
    }

    /// Why `work` failed or was stopped, as a phrase.
    pub(crate) fn why(&self, work: usize) -> String {
        if self.has_run_out(work) {
            return "its rounds ran out before its condition held".to_owned();
        }
        self.record.works[work].reason.clone().unwrap_or_default()
    }

    /// The entry of the innermost `for each` around `work`, itself included.
    pub(crate) fn entry(&self, work: usize) -> Option<&Value> {
        let mut at = Some(work);
        while let Some(work) = at {
            let Work { stage, lane, .. } = self.record.works[work];
            let stage = &self.record.stages[stage];
            if let Some(entry) = &stage.lanes[lane].entry {
                return Some(&entry.value);
            }
            at = stage.inside;
        }
        None
    }

    /// The workflow it carries out.
    #[must_use]
    pub fn workflow(&self) -> &Workflow {
        &self.workflow
    }

    /// How far it is.
    #[must_use]
    pub fn state(&self) -> State {
        self.record.state
    }

    /// Why it failed or was stopped.
    #[must_use]
    pub fn reason(&self) -> Option<&str> {
        self.record.reason.as_deref()
    }

    /// What `work` is called: its heading, with a number when there can be several.
    #[must_use]
    pub fn name(&self, work: usize) -> String {
        let plan = Plan::new(&self.workflow);
        let Work { stage, number, .. } = &self.record.works[work];
        let step = self.record.stages[*stage].step;
        let mut around = plan.around(step);
        let many = around.any(|at| {
            let step = plan.nodes[at].step;
            let above = plan.nodes[at].above;
            let is_grown = above.is_some_and(|above| plan.nodes[above].step.next().is_some());
            at_once_many(step) || in_turn(step) || is_grown
        });
        let name = &plan.nodes[step].step.name;
        if many || *number > 1 {
            format!("{name}#{number}")
        } else {
            name.clone()
        }
    }

    /// Say how the work of a [`Start`](Action::Start) ended, and get what follows.
    ///
    /// Nothing happens for one that was stopped meanwhile. One that has failed and waits for
    /// a repair can still finish, when somebody went on with its agent.
    pub fn ended(&mut self, work: usize, ended: Ended) -> Vec<Action> {
        let record = &mut self.record;
        let Work { stage, lane, .. } = record.works[work];
        let state = record.works[work].state;
        let waits = state == Progress::Failed
            && self.last((stage, lane)) == Some(work)
            && self.repairs().contains(&(stage, lane));
        let record = &mut self.record;
        match ended {
            Ended::Finished(results) if state == Progress::Running || waits => {
                record.works[work].state = Progress::Finished;
                record.works[work].results = results;
                record.works[work].reason = None;
                record.stages[stage].lanes[lane].state = Progress::Running;
            }
            Ended::Failed(reason) if state == Progress::Running => {
                record.works[work].state = Progress::Failed;
                record.works[work].reason = Some(reason);
            }
            _ => return Vec::new(),
        }
        self.advance()
    }

    /// Whether some step or condition reads `result` of the step of `work`.
    pub(crate) fn is_read(&self, work: usize, result: &str) -> bool {
        let stage = self.record.works[work].stage;
        let step = self.record.stages[stage].step;
        Plan::new(&self.workflow).readers(result).contains(&step)
    }

    /// Whether a script hears what the step of `work` gave.
    pub(crate) fn is_told(&self, work: usize) -> bool {
        let mut groups = self.record.groups(self.record.works[work].stage);
        groups.any(|group| self.record.works[group].grows.is_some())
    }

    /// How many agents and commands have ended by themselves.
    pub(crate) fn ended_steps(&self) -> usize {
        let works = self.record.works.iter();
        let leaves = works.filter(|work| work.is_leaf());
        let ended = [Progress::Finished, Progress::Failed];
        leaves.filter(|work| ended.contains(&work.state)).count()
    }

    /// The agents and commands that work now, and the questions that wait.
    #[must_use]
    pub fn working(&self) -> Vec<usize> {
        let works = self.record.works.iter().enumerate();
        works
            .filter(|(_, work)| work.state == Progress::Running && work.is_leaf())
            .map(|(at, _)| at)
            .collect()
    }
}

impl Record {
    fn stage(&mut self, step: usize, inside: Option<usize>) -> usize {
        self.stages.push(Stage {
            step,
            inside,
            state: Progress::Waiting,
            lanes: Vec::new(),
            given: BTreeMap::new(),
        });
        self.stages.len() - 1
    }

    /// The groups that `stage` is in, from the inside out.
    pub(crate) fn groups(&self, stage: usize) -> impl Iterator<Item = usize> + '_ {
        std::iter::successors(self.stages[stage].inside, |work| {
            self.stages[self.works[*work].stage].inside
        })
    }
}

/// Whether the steps directly in a group start together.
pub(crate) fn together(kind: &Kind) -> bool {
    matches!(
        kind,
        Kind::Group {
            parallel: Parallel::Yes,
            ..
        }
    )
}

#[cfg(test)]
mod tests;
