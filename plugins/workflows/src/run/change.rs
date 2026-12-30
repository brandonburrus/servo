//! Another version of the workflow for a run that goes on.
//!
//! It applies to what has not started. What has started stays where it is, so every heading
//! that ran has to be there still, in the same group and in the same order.

use std::collections::{BTreeMap, BTreeSet};
use std::mem::discriminant;

use crate::file::{Input, Kind, Next, Repeat, Step, Workflow};
use crate::plan::{Plan, in_turn};

use super::{Progress, Record, Run, Stage, together, with_defaults};

/// What another version of a workflow has that differs, by the names of its steps.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Changes {
    pub(crate) added: Vec<String>,
    pub(crate) removed: Vec<String>,
    /// Each step with the settings that differ.
    pub(crate) changed: Vec<(String, Vec<&'static str>)>,
    /// What differs before the first step.
    pub(crate) front: Vec<&'static str>,
    /// Whether it may use more than before.
    pub(crate) raises: bool,
}

impl Changes {
    /// What differs between two versions of a workflow.
    pub(crate) fn between(old: &Workflow, new: &Workflow) -> Self {
        let (before, after) = (Plan::new(old), Plan::new(new));
        let mut changes = Self::default();
        for node in &after.nodes {
            let name = &node.step.name;
            let Some(was) = before.called(name) else {
                changes.added.push(name.clone());
                continue;
            };
            let mut differs = settings(before.nodes[was].step, node.step);
            if parent(&before, was)
                != node
                    .above
                    .map(|above| after.nodes[above].step.name.as_str())
            {
                differs.push("its group");
            }
            if !differs.is_empty() {
                changes.changed.push((name.clone(), differs));
            }
        }
        let gone = before.nodes.iter().map(|node| &node.step.name);
        let gone = gone.filter(|name| after.called(name).is_none());
        changes.removed = gone.cloned().collect();
        let line = |workflow: &'_ Workflow| workflow.setup.as_ref().map(|(line, _)| line.clone());
        let front = [
            ("description", old.description != new.description),
            ("inputs", !same_inputs(old, new)),
            (
                "uses",
                old.agents != new.agents
                    || old.skills != new.skills
                    || old.workflows != new.workflows,
            ),
            ("setup", line(old) != line(new)),
            ("limits", old.limits != new.limits),
            ("progress", old.progress != new.progress),
        ];
        changes.front = front.iter().filter(|it| it.1).map(|it| it.0).collect();
        changes.raises = raises(old, new);
        changes
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.added.is_empty()
            && self.removed.is_empty()
            && self.changed.is_empty()
            && self.front.is_empty()
    }
}

fn parent<'a>(plan: &Plan<'a>, at: usize) -> Option<&'a str> {
    let above = plan.nodes[at].above?;
    Some(plan.nodes[above].step.name.as_str())
}

fn same_inputs(old: &Workflow, new: &Workflow) -> bool {
    fn without_line(workflow: &Workflow) -> Vec<Input> {
        let mut inputs = workflow.inputs.clone();
        for input in &mut inputs {
            input.line = 0;
        }
        inputs
    }
    without_line(old) == without_line(new)
}

/// The settings that differ between two versions of a step, by name.
pub(crate) fn settings(old: &Step, new: &Step) -> Vec<&'static str> {
    let mut differs = Vec::new();
    let mut look = |name, differ: bool| {
        if differ {
            differs.push(name);
        }
    };
    match (&old.kind, &new.kind) {
        (
            Kind::Agent {
                task,
                agent,
                model,
                effort,
                skills,
                read_only,
                keep,
                ..
            },
            Kind::Agent {
                task: new_task,
                agent: new_agent,
                model: new_model,
                effort: new_effort,
                skills: new_skills,
                read_only: new_read_only,
                keep: new_keep,
                ..
            },
        ) => {
            look("text", task != new_task);
            look("agent", agent != new_agent);
            look("model", model != new_model);
            look("effort", effort != new_effort);
            look("skills", skills != new_skills);
            look("read only", read_only != new_read_only);
            look("keep agent", keep != new_keep);
        }
        (Kind::Command { line }, Kind::Command { line: new }) => look("run", line != new),
        (
            Kind::Ask {
                question, choices, ..
            },
            Kind::Ask {
                question: new_question,
                choices: new_choices,
                ..
            },
        ) => {
            look("text", question != new_question);
            look("ask", choices != new_choices);
        }
        (
            Kind::Group { parallel, next, .. },
            Kind::Group {
                parallel: new_parallel,
                next: new_next,
                ..
            },
        ) => {
            look("steps", parallel != new_parallel);
            let line = |next: &Option<Next>| next.as_ref().map(|next| next.line.clone());
            let most = |next: &Option<Next>| next.as_ref().map(|next| next.most.clone());
            look("next", line(next) != line(new_next));
            look("at most", most(next) != most(new_next));
        }
        (
            Kind::Uses { name, with, .. },
            Kind::Uses {
                name: new_name,
                with: new_with,
                ..
            },
        ) => {
            look("workflow", name != new_name);
            look("with", with != new_with);
        }
        _ => look("what it does", true),
    }
    look("inputs", old.takes != new.takes);
    look("outputs", old.outputs != new.outputs);
    look("for each", old.each != new.each);
    look("repeat", old.repeat != new.repeat);
    look("at once", old.at_once != new.at_once);
    look("if", old.when != new.when);
    look("keep if", old.keep_if != new.keep_if);
    look("stop when", old.stop_when != new.stop_when);
    look("retry", old.retry != new.retry);
    look("time limit", old.time_limit != new.time_limit);
    look("worktree", old.worktree != new.worktree);
    differs
}

/// Whether a limit of `old` is higher in `new`, or gone.
fn raises(old: &Workflow, new: &Workflow) -> bool {
    fn more<T: PartialOrd>(old: Option<T>, new: Option<T>) -> bool {
        old.is_some_and(|old| new.is_none_or(|new| new > old))
    }
    let (old, new) = (&old.limits, &new.limits);
    more(old.spend.cost_micros, new.spend.cost_micros)
        || more(old.spend.tokens, new.spend.tokens)
        || more(old.spend.requests, new.spend.requests)
        || more(old.time, new.time)
}

/// Whether a step that has begun as `old` can go on as `new`: its entries and rounds are
/// counted in the same way.
fn same_shape(old: &Step, new: &Step) -> bool {
    let repeat = |step: &Step| match &step.repeat {
        None => (0, false),
        Some(Repeat::Times { parallel, .. }) => (1, *parallel == crate::file::Parallel::Yes),
        Some(Repeat::Until { .. }) => (2, false),
    };
    old.each.is_some() == new.each.is_some() && repeat(old) == repeat(new)
}

impl Run {
    /// This run as it goes on by `new`.
    ///
    /// # Errors
    ///
    /// Every reason why it cannot.
    pub(crate) fn changed(&self, new: &Workflow) -> Result<Self, Vec<String>> {
        let old = &self.workflow;
        if old.name != new.name {
            return Err(vec![format!(
                "the workflow of a run keeps its name, which is `{}`; `workflow save <name>` \
                 writes it down under another one",
                old.name
            )]);
        }
        let mut wrong = Vec::new();
        for input in &old.inputs {
            let same = new
                .inputs
                .iter()
                .find(|it| it.field.name == input.field.name);
            if same.is_some_and(|same| same.field.ty != input.field.ty) {
                wrong.push(format!(
                    "the input {} keeps its type, because the run was given it",
                    input.field.name
                ));
            }
        }
        let mut inputs = self.inputs.clone();
        inputs.retain(|name, _| new.inputs.iter().any(|input| input.field.name == *name));
        let inputs = match with_defaults(&new.inputs, inputs) {
            Ok(inputs) => inputs,
            Err(missing) => {
                let names = missing.iter().map(|(name, _)| {
                    format!("the new input {name} needs a default, because the run has started")
                });
                wrong.extend(names);
                BTreeMap::new()
            }
        };
        let remap = Remap {
            before: Plan::new(old),
            after: Plan::new(new),
            record: &self.record,
        };
        wrong.extend(remap.wrong());
        if !wrong.is_empty() {
            return Err(wrong);
        }
        let record = remap.record();
        Ok(Self {
            workflow: new.clone(),
            inputs,
            record,
            actions: self.actions.clone(),
            is_preparing: self.is_preparing,
        })
    }
}

struct Remap<'a> {
    before: Plan<'a>,
    after: Plan<'a>,
    record: &'a Record,
}

impl Remap<'_> {
    /// Whether a stage has begun, or was passed over, so that it stays in the run.
    fn stays(&self, stage: usize) -> bool {
        // One that a script started belongs to the run, although it waits for its place.
        self.record.stages[stage].state != Progress::Waiting || self.record.is_grown(stage)
    }

    fn to(&self, step: usize) -> Option<usize> {
        self.after.called(&self.before.nodes[step].step.name)
    }

    /// Why what has started does not fit the new version.
    fn wrong(&self) -> Vec<String> {
        let stages = &self.record.stages;
        let begun = (0..stages.len()).filter(|at| self.stays(*at));
        let begun: BTreeSet<usize> = begun.map(|at| stages[at].step).collect();
        let mut wrong = Vec::new();
        for step in begun {
            let old = self.before.nodes[step].step;
            let name = &old.name;
            let Some(to) = self.to(step) else {
                wrong.push(format!(
                    "{name} has started, so it cannot be removed or renamed"
                ));
                continue;
            };
            let new = self.after.nodes[to].step;
            if parent(&self.before, step) != parent(&self.after, to) {
                wrong.push(format!("{name} has started, so it stays in its group"));
            }
            let is_going = stages
                .iter()
                .any(|stage| stage.step == step && stage.state == Progress::Running);
            let comes_again = self
                .before
                .around(step)
                .any(|at| in_turn(self.before.nodes[at].step));
            let is_group = !old.steps().is_empty();
            let same_kind = discriminant(&old.kind) == discriminant(&new.kind);
            let same_kind = same_kind && old.next().is_some() == new.next().is_some();
            if is_group == new.steps().is_empty() || ((!comes_again || is_going) && !same_kind) {
                wrong.push(format!("{name} has started, so it stays what it is"));
            } else if is_going && !same_shape(old, new) {
                wrong.push(format!(
                    "{name} has started, so its `for each` and `repeat` can only get other values"
                ));
            }
            let flows = (self.before.flow(step), self.after.flow(to));
            let same_flow = match flows {
                (Some(old), Some(new)) => same_inputs(&old.workflow, &new.workflow),
                _ => true,
            };
            if is_going && !same_flow {
                wrong.push(format!(
                    "{name} has started, so the workflow that it runs keeps its `inputs`"
                ));
            }
            if is_going && old.takes != new.takes {
                wrong.push(format!("{name} has started, so it keeps its `inputs`"));
            }
            if old.worktree != new.worktree {
                wrong.push(format!(
                    "{name} has started, so it cannot get or lose its `worktree`"
                ));
            }
            if !comes_again && same_kind && old.outputs != new.outputs {
                wrong.push(format!("{name} has started, so it keeps its `outputs`"));
            }
        }
        if wrong.is_empty() {
            let works = 0..self.record.works.len();
            let going = works.filter(|at| self.goes_on(*at)).map(Some);
            for group in std::iter::once(None).chain(going) {
                wrong.extend(self.order(group));
            }
            wrong.dedup();
        }
        wrong
    }

    fn goes_on(&self, work: usize) -> bool {
        let work = &self.record.works[work];
        let is_open = matches!(work.state, Progress::Running | Progress::Failed);
        is_open && !work.stages.is_empty()
    }

    /// The stages directly in a group that works, or at the top.
    fn inside(&self, group: Option<usize>) -> &[usize] {
        group.map_or(&self.record.tops, |work| &self.record.works[work].stages)
    }

    /// The steps directly in the same group in the new version.
    fn below(&self, group: Option<usize>) -> Vec<usize> {
        let step = group.map(|work| self.record.stages[self.record.works[work].stage].step);
        match step.and_then(|step| self.to(step)) {
            Some(step) => self.after.nodes[step].below.clone(),
            None => self.after.tops.clone(),
        }
    }

    /// Whether a script says which steps of the group run, and when.
    fn is_grown(&self, group: Option<usize>) -> bool {
        group.is_some_and(|work| self.record.works[work].grows.is_some())
    }

    fn is_together(&self, group: Option<usize>) -> bool {
        group.is_some_and(|work| {
            let step = self.record.stages[self.record.works[work].stage].step;
            self.to(step)
                .is_some_and(|to| together(&self.after.nodes[to].step.kind))
        })
    }

    /// Whether another round follows this one, in which a new step can have its place.
    fn comes_again(&self, group: usize) -> bool {
        let step = self.record.stages[self.record.works[group].stage].step;
        self.before
            .around(step)
            .any(|at| in_turn(self.before.nodes[at].step))
    }

    /// The new steps of a group: those that this round still runs, and those that come too
    /// late for it, as places among the steps of the new version.
    fn fresh(&self, group: Option<usize>) -> (Vec<usize>, Vec<usize>) {
        if self.is_grown(group) {
            return (Vec::new(), Vec::new());
        }
        let begun = self.inside(group).iter().filter(|at| self.stays(**at));
        let begun: Vec<usize> = begun
            .filter_map(|at| self.to(self.record.stages[*at].step))
            .collect();
        let below = self.below(group);
        let last = below.iter().rposition(|step| begun.contains(step));
        let fresh = below.iter().enumerate();
        let fresh = fresh.filter(|(_, step)| !begun.contains(step));
        let (late, early): (Vec<_>, Vec<_>) = fresh
            .partition(|(at, _)| !self.is_together(group) && last.is_some_and(|last| *at < last));
        let steps = |of: Vec<(usize, &usize)>| of.into_iter().map(|(_, step)| *step).collect();
        (steps(early), steps(late))
    }

    fn order(&self, group: Option<usize>) -> Vec<String> {
        if self.is_together(group) || self.is_grown(group) {
            return Vec::new();
        }
        let mut wrong = Vec::new();
        let below = self.below(group);
        let begun = self.inside(group).iter().filter(|at| self.stays(**at));
        let places: Vec<(usize, usize)> = begun
            .filter_map(|at| {
                let to = self.to(self.record.stages[*at].step)?;
                Some((below.iter().position(|step| *step == to)?, to))
            })
            .collect();
        let name = |step: usize| &self.after.nodes[step].step.name;
        for pair in places.windows(2) {
            if pair[0].0 > pair[1].0 {
                wrong.push(format!(
                    "{} has started, so it cannot stand behind {}",
                    name(pair[0].1),
                    name(pair[1].1)
                ));
            }
        }
        let is_last = group.is_none_or(|work| !self.comes_again(work));
        if is_last && let Some((_, last)) = places.last() {
            for step in self.fresh(group).1 {
                wrong.push(format!(
                    "{} cannot stand before {}, which has started",
                    name(step),
                    name(*last)
                ));
            }
        }
        wrong
    }

    /// The record of the run with the steps of the new version. Only for one that fits.
    fn record(&self) -> Record {
        let mut record = self.record.clone();
        record.stages.clear();
        let mut places = BTreeMap::new();
        for (at, stage) in self.record.stages.iter().enumerate() {
            if let (true, Some(step)) = (self.stays(at), self.to(stage.step)) {
                places.insert(at, record.stages.len());
                record.stages.push(Stage {
                    step,
                    ..stage.clone()
                });
            }
        }
        for work in &mut record.works {
            work.stage = places.get(&work.stage).copied().unwrap_or_default();
            // A script that is another one now has not said anything yet.
            if let Some(grows) = &mut work.grows {
                grows.heard = None;
            }
        }
        let works = 0..record.works.len();
        for group in std::iter::once(None).chain(works.map(Some)) {
            let kept = self.inside(group).iter().filter_map(|at| places.get(at));
            let mut stages: Vec<usize> = kept.copied().collect();
            let is_open = group.is_none_or(|work| self.goes_on(work));
            if is_open {
                for step in self.fresh(group).0 {
                    stages.push(record.stage(step, group));
                }
            }
            match group {
                Some(work) => record.works[work].stages = stages,
                None => record.tops = stages,
            }
        }
        record
    }
}
