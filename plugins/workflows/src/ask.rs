//! What the owner is asked when the check before a start finds something, and what comes of it.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use servo_agent_plugin_sdk::protocol::{WorkflowNews, workflow_title};
use servo_agent_plugin_sdk::{
    CancellationToken, OwnTurn, QuestionReply, QuestionRequest, Result, SessionOps,
};

use crate::ID;
use crate::file::Problem;
use crate::folder::FILE;
use crate::given::Given;

const RUN: &str = "Run anyway";
const FIX: &str = "Fix it for me";
const CANCEL: &str = "Cancel";
const TURN_ON: &str = "Turn it on";

/// The file with the start that the owner has said yes to.
const ALLOWED: &str = "allowed.json";

/// What the check found, once the workflow itself can be read.
#[derive(Debug, Default)]
pub(crate) struct Findings {
    /// What fails when its turn comes, or keeps the workflow from being one.
    pub(crate) wrong: Vec<Problem>,
    /// The steps that should only read, with nothing that keeps them to it.
    pub(crate) loose: Vec<String>,
    /// Whether it cannot run at all as it is.
    pub(crate) is_broken: bool,
    /// Whether this machine has a sandbox that could be turned on.
    pub(crate) has_sandbox: bool,
}

/// What the owner said.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Answer {
    Run,
    Fix,
    Cancel,
    /// There was nobody to ask.
    Nobody,
}

impl Answer {
    /// The words of an answer that something comes of.
    pub(crate) fn label(self) -> Option<&'static str> {
        match self {
            Self::Run => Some(RUN),
            Self::Fix => Some(FIX),
            Self::Cancel | Self::Nobody => None,
        }
    }
}

/// `Judge`, `Judge and Verify`, or `Judge, Verify, and Test`.
fn listed(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [one, two] => format!("{one} and {two}"),
        [most @ .., last] => format!("{}, and {last}", most.join(", ")),
    }
}

impl Findings {
    /// What was found, for a person: a line for each problem.
    pub(crate) fn said(&self) -> String {
        let wrong = self.wrong.iter().map(|problem| {
            let step = problem.step.as_ref();
            let step = step.map_or_else(String::new, |step| format!(" ({step})"));
            let file = problem.of.as_ref();
            let file = file.map_or_else(|| FILE.to_owned(), |of| format!("{of}/{FILE}"));
            format!("{file}, line {}{step}: {}", problem.line, problem.text)
        });
        let mut lines: Vec<String> = wrong.collect();
        if !self.loose.is_empty() {
            let them = if self.loose.len() == 1 { "it" } else { "them" };
            let why = match self.has_sandbox {
                true => "the sandbox is off",
                false => "Servo has no sandbox on this computer",
            };
            lines.push(format!(
                "{} should only read, but {why}, so nothing keeps {them} from changing files.",
                listed(&self.loose)
            ));
        }
        lines.join("\n")
    }

    fn question(&self, workflow: &str, by_person: bool) -> QuestionRequest {
        let mut choices = Vec::new();
        let mut offer = |label: &str, about: &str| {
            choices.push((label.to_owned(), about.to_owned()));
        };
        if !self.is_broken {
            offer(
                RUN,
                match self.wrong.is_empty() {
                    true => "It is told not to write. Only for this run, and no setting changes",
                    false => "What is wrong fails when its turn comes, and the run waits for you",
                },
            );
        }
        if self.can_be_fixed() {
            offer(
                FIX,
                match self.wrong.is_empty() {
                    true => "Servo asks you before it changes a setting",
                    false => "Servo changes the workflow and starts it",
                },
            );
        }
        offer(
            CANCEL,
            match by_person {
                true => "Nothing starts, and your line is back in the prompt",
                false => "Nothing starts, and the session is told",
            },
        );
        // The safest that still gets the work done, and else the one that starts nothing.
        let fix = choices.iter().position(|(label, _)| label == FIX);
        let first = fix.unwrap_or(choices.len() - 1);
        QuestionRequest::new(format!("▲ {}", self.said()))
            .about_workflow(&workflow_title(workflow))
            .with_explained(choices, first)
    }

    fn can_be_fixed(&self) -> bool {
        !self.wrong.is_empty() || self.has_sandbox
    }

    /// Ask the owner what to do about it, before `workflow` starts.
    pub(crate) async fn ask(
        &self,
        workflow: &str,
        session: &dyn SessionOps,
        by_person: bool,
        cancel: Option<&CancellationToken>,
    ) -> Answer {
        match put(session, self.question(workflow, by_person), cancel).await {
            Some(chosen) => match chosen.as_str() {
                RUN => Answer::Run,
                FIX => Answer::Fix,
                _ => Answer::Cancel,
            },
            None => Answer::Nobody,
        }
    }

    /// Have the conversation show what was found before `workflow` started, and the owner's
    /// choice.
    pub(crate) fn log(&self, session: &dyn SessionOps, workflow: &str, label: &str) {
        let (kind, data) =
            WorkflowNews::checked(workflow, self.said().replace('\n', "; "), label).event();
        // The start does not depend on the line that says it.
        let _ = session.log_event(ID, &kind, data);
    }

    /// Whether the owner wants the sandbox on.
    pub(crate) async fn may_turn_on(
        &self,
        workflow: &str,
        session: &dyn SessionOps,
        cancel: Option<&CancellationToken>,
    ) -> bool {
        let text = format!(
            "Turn the sandbox on, so that {} can only read?",
            listed(&self.loose)
        );
        let choice = |label: &str, about: &str| (label.to_owned(), about.to_owned());
        let request = QuestionRequest::new(text)
            .about_workflow(&workflow_title(workflow))
            .with_explained(
                vec![
                    choice(
                        TURN_ON,
                        "Sets sandbox.mode in your own config, for every session from here on",
                    ),
                    choice("Leave it off", "Nothing starts"),
                ],
                0,
            );
        put(session, request, cancel).await.as_deref() == Some(TURN_ON)
    }
}

/// The choice that the owner takes, which is empty when they turn the question down. `None`
/// when nobody was there.
async fn put(
    session: &dyn SessionOps,
    request: QuestionRequest,
    cancel: Option<&CancellationToken>,
) -> Option<String> {
    let never = CancellationToken::new();
    let reply = tokio::select! {
        reply = session.ask_owner(request) => reply,
        () = cancel.unwrap_or(&never).cancelled() => return Some(String::new()),
    };
    match reply {
        Ok(Some(QuestionReply::AnsweredChoices { choices, .. })) => {
            Some(choices.into_iter().next().unwrap_or_default())
        }
        Ok(Some(_)) => Some(String::new()),
        Ok(None) | Err(_) => None,
    }
}

/// A start that the owner has said yes to, and that the model makes once something is fixed.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Allowed {
    name: String,
    /// `None` when the workflow could not be read, so that nobody knew its inputs.
    given: Option<Given>,
}

impl Allowed {
    pub(crate) fn new(name: &str, given: Option<&Given>) -> Self {
        Self {
            name: name.to_owned(),
            given: given.cloned(),
        }
    }

    /// Keep it in `state`, which a command in the sandbox cannot write to.
    pub(crate) fn keep(&self, state: &Path) -> Result<()> {
        let text = serde_json::to_vec(self).map_err(std::io::Error::from);
        let kept = text.and_then(|text| {
            fs::create_dir_all(state)?;
            fs::write(state.join(ALLOWED), text)
        });
        kept.map_err(|error| {
            servo_agent_plugin_sdk::Error::Other(format!("the start could not be kept: {error}"))
        })
    }

    /// Whether `state` has a yes for this start.
    pub(crate) fn covers(state: &Path, name: &str, given: &Given) -> bool {
        let kept = fs::read(state.join(ALLOWED)).ok();
        let kept = kept.and_then(|text| serde_json::from_slice::<Self>(&text).ok());
        kept.is_some_and(|kept| {
            kept.name == name && kept.given.as_ref().is_none_or(|kept| kept == given)
        })
    }

    /// A yes is for one start.
    pub(crate) fn forget(state: &Path) {
        let _ = fs::remove_file(state.join(ALLOWED));
    }
}

/// Have the model go on with the start that `line` asked for, after `first`. `asked` is what the
/// owner just chose.
pub(crate) async fn hand_over(
    session: &dyn SessionOps,
    workflow: &str,
    line: &str,
    first: &str,
    asked: &'static str,
) -> Result<()> {
    let text = format!(
        "The user wants the workflow {workflow} to run, and asked with this line:\n\n{line}\n\n\
         {first}\n\nThen start it with `workflow start {workflow}` and the same inputs. They have \
         said yes to that start already, so they are not asked again. Change nothing else, and \
         no setting."
    );
    let turn = OwnTurn::new(ID, "the check of a workflow", text).with_asked(Some(asked));
    session.start_turn(turn).await?;
    Ok(())
}

#[cfg(test)]
mod tests;
