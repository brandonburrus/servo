//! The run of a session for a surface that is not a terminal. `/workflows` shows the same one
//! there.

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::protocol::{WorkflowGiven, WorkflowRepair, WorkflowState};
use servo_agent_plugin_sdk::{
    Error, PlannedStep, ReadWorkflowStep, RepairWorkflowStep, RpcError, RunStep, SaveWorkflow,
    SavedWorkflow, SessionHandle, SessionWorkflows, WorkflowEntries, WorkflowLimits, WorkflowLook,
    WorkflowRun, WorkflowStepDetail, WorkflowStepKind, WorkflowStepState,
};

use crate::command::{current, moment, runs_of, work_named};
use crate::file::{Count, Entries, Kind, Limits, Parallel, Repeat, Step, Workflow};
use crate::folder::{Scope, Shelves};
use crate::live::{self, Moment, standing};
use crate::page::{end_of, last_lines};
use crate::run::{Progress, Run};
use crate::show;
use crate::start::Workflows;
use crate::store;

/// More entries than this are counted in one row for each state.
const ENTRIES_MAX: usize = 60;

/// The most characters of an input that a run was given.
const GIVEN_MAX: usize = 200;

pub(crate) struct App(pub(crate) Arc<Workflows>);

fn failed(error: Error) -> RpcError {
    RpcError::failed(&error)
}

#[async_trait]
impl SessionWorkflows for App {
    async fn run(&self, session: Arc<dyn SessionHandle>) -> Result<WorkflowLook, RpcError> {
        if live::of(session.as_ref()).is_none() {
            let runs = runs_of(session.as_ref());
            if runs.is_none_or(|runs| store::numbers(&runs).is_empty()) {
                return Ok(WorkflowLook::new(None));
            }
        }
        let moment = moment(session.as_ref(), None).map_err(failed)?;
        let mut run = seen(&moment, self.0.shelves());
        for text in run.texts_mut() {
            *text = session.redact_text(text);
        }
        Ok(WorkflowLook::new(Some(run)))
    }

    async fn step(
        &self,
        session: Arc<dyn SessionHandle>,
        asked: ReadWorkflowStep,
    ) -> Result<WorkflowStepDetail, RpcError> {
        let moment = moment(session.as_ref(), None).map_err(failed)?;
        let work = work_named(&moment, &asked.step).map_err(failed)?;
        let agent = live::of(session.as_ref()).and_then(|live| live.agent(work));
        let did = match agent {
            Some(agent) => Some(last_lines(&*agent).await),
            None => None,
        };
        let mut detail = in_full(&moment, work, did);
        for text in detail.texts_mut() {
            *text = session.redact_text(text);
        }
        Ok(detail)
    }

    async fn repair(
        &self,
        session: Arc<dyn SessionHandle>,
        asked: RepairWorkflowStep,
    ) -> Result<(), RpcError> {
        let how = match asked.skip {
            true => WorkflowRepair::Skip,
            false => WorkflowRepair::Redo,
        };
        let live = current(session.as_ref()).map_err(failed)?;
        live.repair(&asked.step, how).map_err(failed)
    }

    async fn stop(&self, session: Arc<dyn SessionHandle>) -> Result<(), RpcError> {
        let stopped = self.0.stop(session.as_ref(), true).await;
        stopped.map(|_| ()).map_err(failed)
    }

    async fn resume(&self, session: Arc<dyn SessionHandle>) -> Result<(), RpcError> {
        let resumed = self.0.resume(session, true).await;
        resumed.map(|_| ()).map_err(failed)
    }

    async fn save(
        &self,
        session: Arc<dyn SessionHandle>,
        asked: SaveWorkflow,
    ) -> Result<SavedWorkflow, RpcError> {
        let scope = match asked.global {
            true => Scope::User,
            false => Scope::Project,
        };
        let saved = self.0.save(session.as_ref(), None, scope, None).await;
        let at = saved.map_err(failed)?;
        Ok(SavedWorkflow::new(self.0.shelves().called(&at)))
    }
}

/// The run as it is at `moment`.
fn seen(moment: &Moment, shelves: &Shelves) -> WorkflowRun {
    let (run, stored) = (&moment.run, &moment.stored);
    let workflow = run.workflow();
    let state = match run.is_preparing() {
        true => WorkflowState::Preparing,
        false => standing(run.state()),
    };
    let inputs = run.inputs().iter().map(|(name, value)| {
        let entries = value.entries().join(", ");
        WorkflowGiven::new(name, show::brief(&entries, GIVEN_MAX), value.is_file())
    });
    let kept = [Scope::Project, Scope::User].into_iter();
    let mut kept = kept.filter_map(|scope| shelves.place(scope, &workflow.name));
    let is_kept = kept.any(|at| stored.from.as_deref() == Some(&*at.path()));
    WorkflowRun::new(
        stored.number,
        &workflow.name,
        state,
        stored.started_ms,
        stored.lasted_ms(store::now_ms()),
    )
    .with_about(show::brief(&workflow.description, GIVEN_MAX))
    .with_reason(run.reason().map(str::to_owned))
    .with_ended_at_ms(stored.ended_ms)
    .with_cost_micros(stored.cost_micros)
    .with_tokens(stored.tokens)
    .with_limits(limits(&workflow.limits))
    .with_inputs(inputs.collect())
    .with_plan(planned(workflow))
    .with_steps(steps(moment))
    .with_can_save(!is_kept)
}

pub(crate) fn limits(limits: &Limits) -> WorkflowLimits {
    let time = limits.time.map(|time| time.as_millis());
    WorkflowLimits::new()
        .with_cost_micros(limits.spend.cost_micros)
        .with_tokens(limits.spend.tokens)
        .with_requests(limits.spend.requests)
        .with_time_ms(time.map(|time| u64::try_from(time).unwrap_or(u64::MAX)))
}

fn kind(step: &Step) -> WorkflowStepKind {
    match &step.kind {
        Kind::Agent { .. } => WorkflowStepKind::Agent,
        Kind::Command { .. } => WorkflowStepKind::Command,
        Kind::Ask { .. } => WorkflowStepKind::Ask,
        Kind::Group {
            parallel: Parallel::Yes,
            ..
        } => WorkflowStepKind::Together,
        Kind::Group { .. } => WorkflowStepKind::Group,
        Kind::Uses { .. } => WorkflowStepKind::Workflow,
    }
}

/// The steps of `workflow` as its file has them, those in a group below it.
pub(crate) fn planned(workflow: &Workflow) -> Vec<PlannedStep> {
    let mut plan = Vec::new();
    plan_steps(&workflow.steps, 0, &mut plan);
    plan
}

fn plan_steps(steps: &[Step], depth: u32, plan: &mut Vec<PlannedStep>) {
    for step in steps {
        let text = match &step.kind {
            Kind::Agent { task, .. } => task.trim(),
            Kind::Command { line } => line,
            Kind::Ask { question, .. } => question.trim(),
            Kind::Group { .. } | Kind::Uses { .. } => "",
        };
        plan.push(
            PlannedStep::new(depth, step.heading(), kind(step))
                .with_each(step.each.as_ref().map(|each| match &each.from {
                    Entries::Written(_) => "one".to_owned(),
                    _ => each.entry.clone(),
                }))
                .with_repeats(step.repeat.is_some())
                .with_notes(notes(step))
                .with_text(text.to_owned()),
        );
        plan_steps(step.steps(), depth + 1, plan);
    }
}

/// What the file says about `step` besides its task, a few words for each.
fn notes(step: &Step) -> Vec<String> {
    let count = |count: &Count| match count {
        Count::Fixed(count) => count.to_string(),
        Count::Input(name) => format!("{{{{{name}}}}}"),
    };
    let mut notes = Vec::new();
    if let Some(each) = &step.each {
        notes.push(match &each.from {
            Entries::Written(list) => format!("For each of {}", list.join(", ")),
            _ => format!("For each {}", each.entry),
        });
    }
    match &step.repeat {
        Some(Repeat::Times { count: times, .. }) => notes.push(format!("{} times", count(times))),
        Some(Repeat::Until { most, .. }) => notes.push(format!("Up to {} times", count(most))),
        None => {}
    }
    if let Some(most) = &step.at_once {
        notes.push(format!("{} at once", count(most)));
    }
    match &step.kind {
        Kind::Agent {
            agent,
            model,
            effort,
            skills,
            read_only,
            ..
        } => {
            notes.extend(read_only.then(|| "Read only".to_owned()));
            notes.extend(agent.as_ref().map(|agent| format!("Agent {agent}")));
            notes.extend(model.clone());
            notes.extend(effort.as_ref().map(|effort| format!("Effort {effort}")));
            notes.extend(skills.iter().map(|skill| format!("Skill {skill}")));
        }
        Kind::Ask { choices, .. } => notes.extend(choices.iter().cloned()),
        Kind::Group {
            next: Some(next), ..
        } => notes.push(format!("A script starts up to {} steps", count(&next.most))),
        Kind::Group {
            parallel: Parallel::Yes,
            ..
        } => notes.push("Together".to_owned()),
        Kind::Uses { name, .. } => notes.push(format!("The workflow {name}")),
        Kind::Group { .. } | Kind::Command { .. } => {}
    }
    notes.extend(step.when.is_some().then(|| "Under a condition".to_owned()));
    notes.extend(step.worktree.then(|| "Worktree".to_owned()));
    let gives = step.outputs.iter().map(|field| field.name.as_str());
    let gives = gives.collect::<Vec<_>>().join(", ");
    notes.extend((!gives.is_empty()).then(|| format!("Gives {gives}")));
    notes
}

fn state(progress: Progress) -> WorkflowStepState {
    match progress {
        Progress::Waiting => WorkflowStepState::Waiting,
        Progress::Running => WorkflowStepState::Running,
        Progress::Interrupted => WorkflowStepState::Interrupted,
        Progress::Finished => WorkflowStepState::Finished,
        Progress::Failed => WorkflowStepState::Failed,
        Progress::Skipped => WorkflowStepState::Skipped,
        Progress::LeftOut => WorkflowStepState::LeftOut,
    }
}

fn is_over(progress: Progress) -> bool {
    !matches!(
        progress,
        Progress::Waiting | Progress::Running | Progress::Interrupted
    )
}

fn number(count: usize) -> u64 {
    u64::try_from(count).unwrap_or(u64::MAX)
}

/// Every step of the run, those in a group below it.
fn steps(moment: &Moment) -> Vec<RunStep> {
    let mut rows = Rows {
        moment,
        repairs: moment.repairs(),
        rows: Vec::new(),
    };
    for stage in &moment.run.record.tops {
        rows.stage(*stage, 0);
    }
    rows.rows
}

struct Rows<'a> {
    moment: &'a Moment,
    repairs: Vec<usize>,
    rows: Vec<RunStep>,
}

impl Rows<'_> {
    fn stage(&mut self, at: usize, depth: u32) {
        let run: &Run = &self.moment.run;
        let stage = &run.record.stages[at];
        let step = run.heading(stage.step);
        let name = step.heading();
        let lanes = &stage.lanes;
        let has_entries = step.each.is_some() || lanes.len() > 1;
        if lanes.is_empty() || (!has_entries && lanes[0].tries.iter().all(Vec::is_empty)) {
            let state = match (stage.state, lanes.first()) {
                (Progress::Running, Some(lane)) => state(lane.state),
                (Progress::Running, None) => WorkflowStepState::Waiting,
                (other, _) => state(other),
            };
            self.rows.push(RunStep::new(depth, name, kind(step), state));
            return;
        }
        let mut below = depth;
        if has_entries {
            // One that waits for a repair is not done with.
            let ended = lanes.iter().filter(|lane| {
                is_over(lane.state) && (lane.state != Progress::Failed || lane.passed_over)
            });
            let entries = WorkflowEntries::new(number(ended.count()), number(lanes.len()));
            let row = RunStep::new(depth, name, kind(step), state(stage.state));
            self.rows.push(row.with_entries(Some(entries)));
            below += 1;
        }
        let folds = lanes.len() > ENTRIES_MAX;
        let mut folded: Vec<(Progress, usize)> = Vec::new();
        for lane in lanes {
            let is_near = matches!(
                lane.state,
                Progress::Running | Progress::Interrupted | Progress::Failed
            );
            if folds && !is_near {
                match folded.iter_mut().find(|(state, _)| *state == lane.state) {
                    Some((_, count)) => *count += 1,
                    None => folded.push((lane.state, 1)),
                }
                continue;
            }
            let mut works = lane.tries.iter().flatten().peekable();
            if works.peek().is_none() {
                let entry = lane.entry.as_ref().map(|entry| show::entry(&entry.value));
                let row = RunStep::new(below, name, kind(step), state(lane.state));
                self.rows.push(row.with_input(entry));
            }
            for work in works {
                self.work(*work, lane.state, below);
            }
        }
        for (progress, count) in folded {
            let row = RunStep::new(below, name, kind(step), state(progress));
            self.rows.push(row.with_many(Some(number(count))));
        }
    }

    fn work(&mut self, work: usize, lane: Progress, depth: u32) {
        let run: &Run = &self.moment.run;
        let record = &run.record.works[work];
        let progress = match run.has_run_out(work) {
            true => lane,
            false => record.state,
        };
        let told = self.moment.stored.steps.get(&work);
        let says = match progress {
            Progress::Failed | Progress::Skipped | Progress::LeftOut => run.why(work),
            Progress::Finished => show::results_brief(&record.results),
            _ => String::new(),
        };
        let step = run.step(work);
        self.rows.push(
            RunStep::new(depth, step.heading(), kind(step), state(progress))
                .with_id(Some(run.name(work)))
                .with_input(show::input(run, work))
                .with_agent(told.and_then(|told| told.agent.clone()))
                .with_started_at_ms(told.map(|told| told.started_ms))
                .with_ended_at_ms(told.and_then(|told| told.ended_ms))
                .with_says(Some(says).filter(|says| !says.is_empty()))
                .with_needs_repair(self.repairs.contains(&work)),
        );
        for stage in &record.stages {
            self.stage(*stage, depth + 1);
        }
    }
}

/// One step in full. `did` is what its agent did last, while it works.
fn in_full(moment: &Moment, work: usize, did: Option<String>) -> WorkflowStepDetail {
    let run = &moment.run;
    let some = |text: String| Some(text).filter(|text| !text.trim().is_empty());
    let told = moment.stored.steps.get(&work);
    let gave = show::results(&run.record.works[work].results);
    let said = told.and_then(|told| told.said.as_deref()).map(end_of);
    let said = said.filter(|said| !gave.contains(said.trim()));
    let tail = moment.tails.get(&work).cloned();
    WorkflowStepDetail::new()
        .with_task(told.and_then(|told| told.task.clone()).and_then(some))
        .with_line(told.and_then(|told| told.line.clone()).and_then(some))
        .with_tail(did.or(tail).or(said).and_then(some))
        .with_gave(some(gave))
        .with_why(some(run.why(work)))
        .with_branch(run.branch(work).map(str::to_owned))
}

#[cfg(test)]
mod tests;
