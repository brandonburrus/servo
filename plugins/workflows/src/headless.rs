//! A workflow that `servo run --workflow` or an automation starts, with nobody there to ask
//! about the start.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use servo_agent_plugin_sdk::protocol::Sha256Hex;
use servo_agent_plugin_sdk::{
    CancellationToken, Error, HostContext, Result, RunInput, RunWorkflow, SessionOps, SessionRef,
    WorkflowOutlook, WorkflowState, WorkflowSupport,
};

use crate::file::{Kind, Step};
use crate::folder::{Closed, Shelves};
use crate::given::{self, Given};
use crate::live;
use crate::start::{Begun, Who, Workflows, inputs, limits, looks_in, misfits, outline, refused};
use crate::typed;
use crate::value::{Field, Type};

/// One that can start: its files are right, and so are the inputs.
pub struct Ready {
    workflows: Workflows,
    name: String,
    given: Given,
    line: String,
    /// What it was approved as, when an automation starts it.
    approved: Option<Approved>,
}

/// What an automation starts it with, besides the inputs.
struct Approved {
    sha256: Option<Sha256Hex>,
    /// The inputs that an item filled.
    outside: BTreeSet<String>,
}

impl std::fmt::Debug for Ready {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ready")
            .field("line", &self.line)
            .finish_non_exhaustive()
    }
}

impl Ready {
    /// Look at the workflow `name` for a session on `host` that works in `cwd`. `words` are its
    /// inputs, each as `name=value`.
    ///
    /// # Errors
    ///
    /// Everything that keeps it from starting, a step among it that asks the user.
    pub async fn new(host: &HostContext, cwd: &Path, name: &str, words: &[String]) -> Result<Self> {
        let support = host.extension::<WorkflowSupport>().cloned();
        let workflows = Workflows::new(Shelves::of(host), support);
        let found = workflows.find(name, None)?;
        let workflow = match &found.read {
            Ok(workflow) => workflow,
            Err(problems) => return Err(refused(name, problems)),
        };
        let problems = workflows.problems(workflow, &found.at.path()).await;
        if !problems.is_empty() {
            return Err(refused(name, &problems));
        }
        if let Some(step) = asks(&workflow.steps) {
            return Err(Error::Invalid(format!(
                "{name} asks the user something at {}, and nobody could answer",
                step.name
            )));
        }
        let given = given::read(words, None).map_err(|wrong| Error::Invalid(wrong.join("\n")))?;
        // What the session may not read is looked at again when there is one.
        inputs(workflow, &given, cwd, &Closed::new(Vec::new(), None)).map_err(misfits)?;
        let line = typed::line(name, workflow, &given);
        Ok(Self {
            workflows,
            name: name.to_owned(),
            given,
            line,
            approved: None,
        })
    }

    /// Look at the workflow that the run of an automation in `cwd` begins with, in a session on
    /// `host`. Nothing is said of the inputs that an item fills but that they can be filled.
    ///
    /// # Errors
    ///
    /// Everything that keeps it from starting.
    pub async fn of_run(
        host: &HostContext,
        cwd: &Path,
        run: &RunWorkflow,
    ) -> Result<(Self, WorkflowOutlook)> {
        let support = host.extension::<WorkflowSupport>().cloned();
        let workflows = Workflows::new(Shelves::of(host), support);
        let name = run.name.as_str();
        if name.contains('/') {
            return Err(Error::Invalid(format!(
                "{name} is not the name of a workflow"
            )));
        }
        let found = workflows.find(name, None)?;
        let workflow = match &found.read {
            Ok(workflow) => workflow,
            Err(problems) => return Err(refused(name, problems)),
        };
        let sha256 = workflows.approvable(&found)?;
        let problems = workflows.problems(workflow, &found.at.path()).await;
        if !problems.is_empty() {
            return Err(refused(name, &problems));
        }
        let values = |input: &RunInput| (input.name.clone(), input.values.clone());
        let given: Given = run.inputs.iter().map(values).collect();
        let outside = run.inputs.iter().filter(|input| input.from_item);
        let outside: BTreeSet<String> = outside.map(|input| input.name.clone()).collect();
        let mut wrong: Vec<String> = Vec::new();
        for input in &workflow.inputs {
            let Field { name, ty } = &input.field;
            let fits = matches!(ty, Type::Text | Type::Number | Type::YesNo | Type::OneOf(_));
            if outside.contains(name) && !fits {
                wrong.push(format!(
                    "{name} is {ty}, and what a check found can only fill a text, a number, \
                     `yes/no`, or a choice"
                ));
            }
        }
        let mut known = given.clone();
        let is_input = |name: &String| workflow.inputs.iter().any(|it| it.field.name == *name);
        known.retain(|name, _| !(outside.contains(name) && is_input(name)));
        let checked = inputs(workflow, &known, cwd, &Closed::new(Vec::new(), None));
        let misfits = checked.err().unwrap_or_default().into_iter();
        let misfits = misfits.filter(|it| !(it.missing && outside.contains(&it.input)));
        wrong.extend(misfits.map(|wrong| wrong.text));
        if !wrong.is_empty() {
            return Err(Error::Invalid(wrong.join("\n")));
        }
        let mut steps = Vec::new();
        outline(&workflow.steps, 0, &mut steps);
        let outlook = WorkflowOutlook::new(sha256, steps, limits(&workflow.limits))
            .with_progress(looks_in(workflow));
        let line = typed::line(name, workflow, &given);
        let ready = Self {
            name: name.to_owned(),
            given,
            line,
            approved: Some(Approved {
                sha256: run.sha256.clone(),
                outside,
            }),
            workflows,
        };
        Ok((ready, outlook))
    }

    /// Whether a session without a sandbox can run it.
    ///
    /// # Errors
    ///
    /// Names the steps that only a sandbox keeps from changing files.
    pub async fn unconfined(&self) -> Result<()> {
        let found = self.workflows.find(&self.name, None)?;
        let Ok(workflow) = &found.read else {
            return Ok(());
        };
        let findings = self.workflows.loose(workflow, &found.at.path()).await;
        match findings.loose.is_empty() {
            true => Ok(()),
            false => Err(Error::Invalid(findings.said())),
        }
    }

    /// Look at the workflow `name`, to have only its `setup` run in a session on `host`.
    ///
    /// # Errors
    ///
    /// Everything that is wrong with it.
    pub async fn to_set_up(host: &HostContext, name: &str) -> Result<Self> {
        let support = host.extension::<WorkflowSupport>().cloned();
        let workflows = Workflows::new(Shelves::of(host), support);
        let found = workflows.find(name, None)?;
        let problems = match &found.read {
            Ok(workflow) => workflows.problems(workflow, &found.at.path()).await,
            Err(problems) => problems.clone(),
        };
        if !problems.is_empty() {
            return Err(refused(name, &problems));
        }
        Ok(Self {
            workflows,
            name: name.to_owned(),
            given: Given::new(),
            line: String::new(),
            approved: None,
        })
    }

    /// Prepare it and those that it runs by the rules and in the sandbox of `session`, and get
    /// what is to be said about that.
    ///
    /// # Errors
    ///
    /// Why one of them is not prepared, with what its `setup` printed.
    pub async fn set_up(
        &self,
        session: &dyn SessionOps,
        cancel: &CancellationToken,
    ) -> Result<String> {
        self.workflows.set_up(&self.name, session, cancel).await
    }

    /// Start it in `session`, which hears how it goes on.
    ///
    /// # Errors
    ///
    /// Why it does not start after all.
    pub async fn start(&self, session: Arc<dyn SessionOps>) -> Result<()> {
        let who = match &self.approved {
            Some(Approved { sha256, outside }) => Who::Automation {
                line: &self.line,
                sha256: sha256.as_ref(),
                outside,
            },
            None => Who::Person {
                line: &self.line,
                is_news: true,
            },
        };
        let begun = self
            .workflows
            .start(session, who, &self.name, &self.given)
            .await?;
        match begun {
            Begun::Runs(_) => Ok(()),
            // Those are answers, and nobody gave one.
            _ => Err(Error::Invalid(format!("{} did not start", self.name))),
        }
    }
}

/// How the newest workflow of `session` stands, and why when it says so.
#[must_use]
pub fn stands(session: &(impl SessionRef + ?Sized)) -> Option<(WorkflowState, Option<String>)> {
    let moment = live::of(session)?.moment();
    let reason = moment.run.reason().map(str::to_owned);
    Some((live::standing(moment.run.state()), reason))
}

/// The first step that is a question to the user.
fn asks(steps: &[Step]) -> Option<&Step> {
    steps.iter().find_map(|step| match step.kind {
        Kind::Ask { .. } => Some(step),
        _ => asks(step.steps()),
    })
}

#[cfg(test)]
mod tests;
