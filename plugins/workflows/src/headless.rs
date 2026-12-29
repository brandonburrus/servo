//! A workflow that `servo run --workflow` starts, with nobody there to ask.

use std::path::Path;
use std::sync::Arc;

use servo_agent_sdk::{
    Error, HostContext, Result, SessionOps, SessionRef, WorkflowState, WorkflowSupport,
};

use crate::file::{Kind, Step};
use crate::folder::{Closed, Shelves};
use crate::given::{self, Given};
use crate::live;
use crate::start::{Begun, Who, Workflows, inputs, misfits, refused};
use crate::typed;

/// One that can start: its files are right, and so are the inputs.
pub struct Ready {
    workflows: Workflows,
    name: String,
    given: Given,
    line: String,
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
        })
    }

    /// Start it in `session`, which hears how it goes on.
    ///
    /// # Errors
    ///
    /// Why it does not start after all.
    pub async fn start(&self, session: Arc<dyn SessionOps>) -> Result<()> {
        let who = Who::Person {
            line: &self.line,
            is_news: true,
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
