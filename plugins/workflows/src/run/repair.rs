//! What the coordinator and the owner do about a step that failed.

use std::collections::BTreeMap;

use crate::file::Repeat;
use crate::plan::Plan;
use crate::value::Value;

use super::see::View;
use super::{Action, Progress, Run};

impl Run {
    /// The lanes that have failed and wait for a repair, as stage and lane.
    pub(crate) fn repairs(&self) -> Vec<(usize, usize)> {
        if !self.record.state.goes_on() {
            return Vec::new();
        }
        self.unrepaired()
    }

    /// The lanes that a repair is needed for once the run goes on, also while it is paused.
    pub(crate) fn unrepaired(&self) -> Vec<(usize, usize)> {
        let stages = self.record.stages.iter().enumerate();
        // One that `stop when` has ended goes on without those that had failed.
        let stages = stages.filter(|(_, stage)| stage.state == Progress::Running);
        let lanes = stages.flat_map(|(at, stage)| {
            let lanes = stage.lanes.iter().enumerate();
            lanes
                .filter(|(_, lane)| lane.state == Progress::Failed && !lane.passed_over)
                .map(move |(lane, _)| (at, lane))
        });
        // What is inside a group that has failed or was left is repaired with the group.
        lanes
            .filter(|(stage, _)| {
                let mut groups = self.record.groups(*stage);
                groups.all(|work| self.record.works[work].state == Progress::Running)
            })
            .collect()
    }

    /// The work that last failed in a lane.
    pub(crate) fn last(&self, (stage, lane): (usize, usize)) -> Option<usize> {
        let lane = &self.record.stages[stage].lanes[lane];
        let mut tries = lane.tries.iter().rev();
        tries.find_map(|rounds| rounds.last().copied())
    }

    /// The failed step that somebody calls `name`.
    ///
    /// # Errors
    ///
    /// Says that nothing with this name waits for a repair, or that several do.
    pub(crate) fn failed(&self, name: &str) -> Result<(usize, usize), String> {
        if self.record.state.is_paused() {
            return Err(
                "the run does not go on at the moment; `workflow resume` comes first".to_owned(),
            );
        }
        let repairs = self.repairs();
        let called = |lane: &(usize, usize)| self.last(*lane).map(|work| self.name(work));
        let exact = repairs
            .iter()
            .find(|lane| called(lane).is_some_and(|it| it.eq_ignore_ascii_case(name)));
        if let Some(lane) = exact {
            return Ok(*lane);
        }
        let plan = Plan::new(&self.workflow);
        let heading = |(stage, _): &(usize, usize)| {
            plan.nodes[self.record.stages[*stage].step]
                .step
                .name
                .as_str()
        };
        let fitting: Vec<_> = repairs
            .iter()
            .filter(|lane| heading(lane).eq_ignore_ascii_case(name))
            .collect();
        let names = |lanes: Vec<&(usize, usize)>| {
            let names: Vec<_> = lanes.into_iter().filter_map(called).collect();
            names.join(", ")
        };
        match fitting.as_slice() {
            [lane] => Ok(**lane),
            [] if repairs.is_empty() => Err(format!(
                "{name} does not wait for a repair, and nothing else does"
            )),
            [] => Err(format!(
                "{name} does not wait for a repair; these do: {}",
                names(repairs.iter().collect())
            )),
            _ => Err(format!("{name} is several steps: {}", names(fitting))),
        }
    }

    /// Run a failed step or group again.
    ///
    /// # Errors
    ///
    /// Says why it cannot be.
    pub fn redo(&mut self, name: &str) -> Result<Vec<Action>, String> {
        let (stage, lane) = self.failed(name)?;
        if self.record.stages[stage].lanes[lane].ran_out {
            return self.go_round(name, stage, lane);
        }
        // A script finds everything that its group has done so far, so it is only asked again.
        if let Some(work) = self.last((stage, lane))
            && let Some(grows) = &mut self.record.works[work].grows
        {
            grows.heard = None;
            self.record.works[work].state = Progress::Running;
            self.record.works[work].reason = None;
            self.record.stages[stage].lanes[lane].state = Progress::Running;
            return Ok(self.advance());
        }
        let lane = &mut self.record.stages[stage].lanes[lane];
        lane.state = Progress::Running;
        lane.tries.push(Vec::new());
        Ok(self.advance())
    }

    /// Go on with a loop that ran out, once a change allows it more rounds.
    fn go_round(&mut self, name: &str, stage: usize, lane: usize) -> Result<Vec<Action>, String> {
        let plan = Plan::new(&self.workflow);
        let step = plan.nodes[self.record.stages[stage].step].step;
        let rounds = self.record.stages[stage].lanes[lane].tries.last();
        let rounds = rounds.cloned().unwrap_or_default();
        let most = match &step.repeat {
            Some(Repeat::Until { most, .. }) => {
                let view = View {
                    plan: &plan,
                    inputs: &self.inputs,
                    record: &self.record,
                };
                view.count(most, self.record.stages[stage].inside)
            }
            _ => 0,
        };
        let Some(last) = rounds.last().filter(|_| rounds.len() < most) else {
            return Err(format!(
                "{name} did all of its rounds; take the last one as it is with \
                 `workflow finish {name}`, go on without it with `workflow skip {name}`, or allow \
                 it more with a higher number in its `repeat` and `workflow change`"
            ));
        };
        let at = &mut self.record.stages[stage].lanes[lane];
        at.state = Progress::Running;
        at.ran_out = false;
        // The steps behind the condition were left out, because no round was to follow.
        self.record.works[*last].state = Progress::Running;
        for inner in self.record.works[*last].stages.clone() {
            let inner = &mut self.record.stages[inner];
            if inner.state == Progress::LeftOut && inner.lanes.is_empty() {
                inner.state = Progress::Waiting;
            }
        }
        Ok(self.advance())
    }

    /// Go on without a failed step.
    ///
    /// # Errors
    ///
    /// Says why it cannot be.
    pub fn skip(&mut self, name: &str) -> Result<Vec<Action>, String> {
        let (stage, lane) = self.failed(name)?;
        self.halt(stage, lane, "its group was skipped");
        let keeps = self
            .heading(self.record.stages[stage].step)
            .keep_if
            .is_some();
        let lane = &mut self.record.stages[stage].lanes[lane];
        lane.ran_out = false;
        lane.pass_over(keeps);
        Ok(self.advance())
    }

    /// Stop what still works in a group whose script failed, now that it goes on without it.
    fn halt(&mut self, stage: usize, lane: usize, reason: &str) {
        if let Some(work) = self.last((stage, lane)) {
            let left = self.record.leave_work(work, reason);
            self.actions.extend(left.into_iter().map(Action::Stop));
        }
    }

    /// What the failed step `name` has to give. Nothing when `finish` would refuse it.
    pub(crate) fn owed(&self, name: &str) -> &[crate::value::Field] {
        self.failed(name).map_or(&[], |(stage, _)| {
            &self.heading(self.record.stages[stage].step).outputs
        })
    }

    /// Give the results of a failed step by hand. A loop that ran out takes its last round as
    /// it is, and needs none.
    ///
    /// # Errors
    ///
    /// Says why it cannot be.
    pub fn finish(
        &mut self,
        name: &str,
        results: &BTreeMap<String, Vec<String>>,
    ) -> Result<Vec<Action>, String> {
        let (stage, lane) = self.failed(name)?;
        let work = self.last((stage, lane)).ok_or("it never started")?;
        let plan = Plan::new(&self.workflow);
        let step = plan.nodes[self.record.stages[stage].step].step;
        if self.record.stages[stage].lanes[lane].ran_out {
            if !results.is_empty() {
                return Err(format!(
                    "{name} takes its last round as it is, so it needs no results"
                ));
            }
            let has_tree = step.worktree;
            let lane = &mut self.record.stages[stage].lanes[lane];
            lane.state = Progress::Finished;
            if has_tree {
                self.actions.extend(lane.close());
            }
            return Ok(self.advance());
        }
        if matches!(step.kind, crate::file::Kind::Ask { .. }) {
            return Err(format!(
                "{name} is a question to the user, which only they can answer; \
                 `workflow redo {name}` asks it again"
            ));
        }
        if !step.steps().is_empty() && step.next().is_none() {
            return Err(format!(
                "{name} is a group, and its results come from its steps; use `workflow redo` or \
                 `workflow skip`"
            ));
        }
        let results = step.results(results).map_err(|wrong| wrong.join("\n"))?;
        self.halt(stage, lane, "its group was finished by hand");
        self.record.works[work].state = Progress::Finished;
        self.record.works[work].results = results;
        self.record.stages[stage].lanes[lane].state = Progress::Running;
        Ok(self.advance())
    }
}

impl crate::file::Step {
    /// Read what was handed back for each result of this step.
    ///
    /// # Errors
    ///
    /// Each result that is missing, unknown, or of the wrong type.
    pub fn results(
        &self,
        given: &BTreeMap<String, Vec<String>>,
    ) -> Result<BTreeMap<String, Value>, Vec<String>> {
        let mut fields = self.outputs.clone();
        if fields.is_empty() {
            let own: &[(&str, crate::value::Type)] = match self.kind {
                crate::file::Kind::Agent { .. } => &[("answer", crate::value::Type::Text)],
                _ => &[],
            };
            fields.extend(own.iter().map(|(name, ty)| crate::value::Field {
                name: (*name).to_owned(),
                ty: ty.clone(),
            }));
        }
        fitting(&fields, given)
    }
}

/// The value of each of `fields`, from what was given for it.
///
/// # Errors
///
/// Each one that is missing, unknown, or of the wrong type.
pub(super) fn fitting(
    fields: &[crate::value::Field],
    given: &BTreeMap<String, Vec<String>>,
) -> Result<BTreeMap<String, Value>, Vec<String>> {
    let mut wrong = Vec::new();
    let mut results = BTreeMap::new();
    for name in given.keys() {
        if !fields.iter().any(|field| field.name == *name) {
            let known: Vec<_> = fields.iter().map(|field| field.name.as_str()).collect();
            wrong.push(match known.is_empty() {
                true => format!("{name} is unknown, and there is nothing to give here"),
                false => format!("{name} is unknown; there is {}", known.join(", ")),
            });
        }
    }
    for field in fields {
        match given.get(&field.name) {
            None if field.ty.is_list() => {
                wrong.push(format!(
                    "{0} is missing; for an empty list write {0}=",
                    field.name
                ));
            }
            None => wrong.push(format!("{} is missing", field.name)),
            Some(given) => {
                // One empty value is how an empty list is written.
                let empty =
                    field.ty.is_list() && matches!(given.as_slice(), [one] if one.is_empty());
                match field.ty.value(if empty { &[] } else { given }) {
                    Ok(value) => {
                        results.insert(field.name.clone(), value);
                    }
                    Err(why) => wrong.push(format!("{} {why}", field.name)),
                }
            }
        }
    }
    if wrong.is_empty() {
        Ok(results)
    } else {
        Err(wrong)
    }
}
