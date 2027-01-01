//! The owner's workflows and those of their projects, for an app that lists them where there
//! is no session.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use servo_agent_plugin_sdk::protocol::rpc::{
    OwnWorkflow, WorkflowDetail, WorkflowFile, WorkflowRan,
};
use servo_agent_plugin_sdk::protocol::workflow_step;
use servo_agent_plugin_sdk::{
    Error, HostContext, PLUGIN_STATE_DIR, Result, SESSIONS_DIR, SessionId,
};

use crate::app::{limits, planned};
use crate::file::{Kind, Step};
use crate::folder::{self, Found, Scope, Shelves};
use crate::live::standing;
use crate::typed::asked;
use crate::{ID, store};

/// How many runs are read to say when a workflow was used, the newest first.
const RUNS_READ: usize = 300;

/// How many runs of one workflow are listed.
const RUNS_LISTED: usize = 10;

/// The folders of workflows that a session on some host has.
#[derive(Clone, Debug)]
pub struct Shelf {
    shelves: Shelves,
}

/// The runs of every session that is kept, by where their workflow was.
#[derive(Debug, Default)]
pub struct Runs(BTreeMap<PathBuf, Vec<WorkflowRan>>);

impl Runs {
    /// The newest runs of the sessions below `home`, which this reads.
    #[must_use]
    pub fn of(home: &Path) -> Self {
        let Ok(sessions) = fs::read_dir(home.join(SESSIONS_DIR)) else {
            return Self::default();
        };
        let mut found: Vec<(SystemTime, SessionId, PathBuf, u32)> = Vec::new();
        for session in sessions.flatten() {
            let Ok(id) = session.file_name().into_string() else {
                continue;
            };
            let runs = store::runs(&session.path().join(PLUGIN_STATE_DIR).join(ID));
            for number in store::numbers(&runs) {
                let changed = fs::metadata(runs.join(number.to_string()));
                if let Ok(at) = changed.and_then(|it| it.modified()) {
                    found.push((at, SessionId::from(id.clone()), runs.clone(), number));
                }
            }
        }
        found.sort_by(|a, b| b.0.cmp(&a.0));
        let mut by_place: BTreeMap<PathBuf, Vec<WorkflowRan>> = BTreeMap::new();
        for (_, session, runs, number) in found.into_iter().take(RUNS_READ) {
            let Ok(moment) = store::load(&runs, number) else {
                continue;
            };
            let stored = &moment.stored;
            let Some(from) = stored.from.clone() else {
                continue;
            };
            by_place.entry(from).or_default().push(WorkflowRan::new(
                session,
                stored.started_ms,
                standing(moment.run.state()),
                stored.lasted_ms(store::now_ms()),
                stored.cost_micros,
            ));
        }
        for runs in by_place.values_mut() {
            runs.sort_by_key(|run| std::cmp::Reverse(run.started_at_ms));
        }
        Self(by_place)
    }

    fn at(&self, place: &Path) -> &[WorkflowRan] {
        self.0.get(place).map(Vec::as_slice).unwrap_or_default()
    }
}

impl Shelf {
    #[must_use]
    pub fn of(host: &HostContext) -> Self {
        Self {
            shelves: Shelves::of(host),
        }
    }

    /// The owner's own workflows, by name.
    #[must_use]
    pub fn own(&self, runs: &Runs) -> Vec<OwnWorkflow> {
        let shelves = Shelves {
            project: None,
            ..self.shelves.clone()
        };
        let found = shelves.list().found;
        found.iter().map(|found| self.about(found, runs)).collect()
    }

    /// Those of the project, by name.
    #[must_use]
    pub fn of_project(&self, runs: &Runs) -> Vec<OwnWorkflow> {
        let found = self.shelves.list().found.into_iter();
        let found = found.filter(|found| found.scope == Scope::Project);
        found.map(|found| self.about(&found, runs)).collect()
    }

    /// The workflow `name` whole, of the project or of the owner.
    ///
    /// # Errors
    ///
    /// When there is none.
    pub fn read(&self, name: &str, is_project: bool, runs: &Runs) -> Result<WorkflowDetail> {
        // As a run finds it: the project's comes first, and the owner's is there for the rest.
        let project = is_project.then(|| self.shelves.on(Scope::Project, name));
        let found = project
            .flatten()
            .or_else(|| self.shelves.on(Scope::User, name));
        let found = found
            .ok_or_else(|| Error::Invalid(format!("there is no workflow {name} here any more")))?;
        let files = folder::shown(&found.at).map(|(files, _)| files);
        let files = files.unwrap_or_default().into_iter();
        let files = files.map(|file| WorkflowFile::new(file.name, file.text));
        let plan = found.read.as_ref().map(planned).unwrap_or_default();
        let ran = runs.at(&found.at.path());
        Ok(WorkflowDetail::new(self.about(&found, runs))
            .with_plan(plan)
            .with_files(files.collect())
            .with_runs(ran.iter().take(RUNS_LISTED).cloned().collect()))
    }

    fn about(&self, found: &Found, runs: &Runs) -> OwnWorkflow {
        let at = found.at.path();
        let used = runs.at(&at).first().map(|run| run.started_at_ms);
        let said = OwnWorkflow::new(&found.name, self.shelves.called(&at)).with_used_at_ms(used);
        let workflow = match &found.read {
            Ok(workflow) => workflow,
            Err(problems) => {
                let first = problems.first().map(|problem| match problem.line {
                    0 => problem.text.clone(),
                    line => format!("Line {line}: {}", problem.text),
                });
                return said.with_trouble(first.or(Some("It cannot be read".to_owned())));
            }
        };
        let mut steps = Vec::new();
        leaves(&workflow.steps, &mut steps);
        let inputs = workflow.inputs.iter();
        let inputs = inputs.map(|input| asked(input, Vec::new(), None));
        said.with_about(workflow.description.clone())
            .with_steps(steps)
            .with_inputs(inputs.collect())
            .with_limits(limits(&workflow.limits))
    }
}

/// The names of the agents, the commands, and the questions in `steps`.
fn leaves(steps: &[Step], names: &mut Vec<String>) {
    for step in steps {
        match (&step.kind, step.steps()) {
            // One that the plan of another workflow is in says more by its own name.
            (Kind::Uses { .. }, _) | (_, []) => {
                names.push(workflow_step(step.heading()).0.to_owned());
            }
            (_, inside) => leaves(inside, names),
        }
    }
}

#[cfg(test)]
mod tests;
