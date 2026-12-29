//! A step that an agent does.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use async_trait::async_trait;
use servo_agent_sdk::{
    AgentOutcome, AgentState, Assigner, Assignment, ChildHandle, ChildSpec, HandBackError, Result,
    StepAgent,
};

use super::{Live, Worker, kept};
use crate::file::{Kind, Step};
use crate::given;
use crate::run::Ended;
use crate::value::{Type, Value};
use crate::{show, task};

/// How often a step with a time limit looks whether its agent has a slot.
const QUEUED: Duration = Duration::from_secs(1);

impl Live {
    pub(super) async fn start_agent(self: &Arc<Self>, work: usize, worker: &Worker) {
        if worker.cancel.is_cancelled() {
            worker.gone.cancel();
            return;
        }
        // Not given up half-way, because an agent could then be left that nobody stops.
        let agent = match self.agent_for(work).await {
            Ok(agent) => agent,
            Err(error) => {
                worker.gone.cancel();
                self.ended(work, Ended::Failed(error.message().to_owned()), None);
                return;
            }
        };
        let id = agent.info().await.id;
        let limit = {
            let mut held = self.held();
            if let Some(told) = held.stored.steps.get_mut(&work) {
                told.agent = Some(id);
            }
            if let Some(worker) = held.workers.get_mut(&work) {
                worker.agent = Some(Arc::clone(&agent));
            }
            held.run.step(work).time_limit
        };
        if worker.cancel.is_cancelled() {
            let _ = agent.stop().await;
            return;
        }
        if let Some(limit) = limit {
            let (live, worker) = (Arc::downgrade(self), worker.clone());
            tokio::spawn(limited(live, work, worker, agent, limit));
        }
    }

    async fn agent_for(self: &Arc<Self>, work: usize) -> Result<Arc<dyn ChildHandle>> {
        let gone = || servo_agent_sdk::Error::Invalid("the run has ended".to_owned());
        let session = self.session().ok_or_else(gone)?;
        let job = self.post.get().ok_or_else(gone)?.id();
        let token = task::token()
            .map_err(|error| servo_agent_sdk::Error::Other(format!("no random token: {error}")))?;
        let (step, name, label, text) = {
            let held = self.held();
            let run = &held.run;
            let text = task::write(&run.pieces(work), &self.folder(), &token);
            (
                run.step(work).clone(),
                run.name(work),
                show::titled(run, work),
                text,
            )
        };
        let mut spec: ChildSpec = self.host.agent(&wanted(&step, self.folder())).await?;
        if let Some(told) = self.held().stored.steps.get_mut(&work) {
            told.task = Some(text.clone());
        }
        spec.task = text;
        spec.allow_unenforced_read_only |= self.only_told;
        let assigner = StepOf {
            live: Arc::downgrade(self),
            work,
            step,
            handed: Mutex::default(),
        };
        let spec = spec
            .with_label(Some(session.redact_text(&label)))
            .with_step(Some(name))
            .with_job(Some(job))
            .with_assignment(Some(Assignment::new(Arc::new(assigner))));
        session.start_child(spec).await
    }
}

/// The agent that `step` asks for.
pub(crate) fn wanted(step: &Step, folder: std::path::PathBuf) -> StepAgent {
    let Kind::Agent {
        agent,
        model,
        effort,
        skills,
        read_only,
        ..
    } = &step.kind
    else {
        return StepAgent::new();
    };
    StepAgent::new()
        .with_definition(agent.clone())
        .with_model(model.clone())
        .with_effort(effort.clone())
        .with_skills(skills.clone())
        .with_read_only(*read_only)
        .with_folder(Some(folder))
}

/// Stop `agent` once it has worked for `limit`. The time that it waits for a slot does not
/// count.
async fn limited(
    live: Weak<Live>,
    work: usize,
    worker: Worker,
    agent: Arc<dyn ChildHandle>,
    limit: Duration,
) {
    let wait = async {
        while agent.info().await.state == AgentState::Queued {
            tokio::time::sleep(QUEUED).await;
        }
        tokio::time::sleep(limit).await;
    };
    tokio::select! {
        () = worker.gone.cancelled() => return,
        () = wait => {}
    }
    let Some(live) = live.upgrade() else {
        return;
    };
    if let Some(worker) = live.held().workers.get_mut(&work) {
        let reason = format!(
            "it took longer than its time limit of {}",
            servo_agent_sdk::protocol::time_taken(limit)
        );
        worker.stopped = Some(reason);
    }
    let _ = agent.stop().await;
}

/// The step as its agent knows it.
struct StepOf {
    live: Weak<Live>,
    work: usize,
    step: Step,
    handed: Mutex<Handed>,
}

#[derive(Default)]
struct Handed {
    results: Option<BTreeMap<String, Value>>,
    /// What the last call was refused for.
    refused: Option<String>,
    /// Whether the step has its results, so that later ones change nothing.
    is_closed: bool,
}

const AGAIN: &str = "nothing was handed back; run it again with every result";

impl StepOf {
    fn handed(&self) -> MutexGuard<'_, Handed> {
        self.handed.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What became of the step, with what its agent said.
    fn ending(&self, outcome: &AgentOutcome) -> (Ended, Option<String>) {
        let said = outcome
            .answer
            .clone()
            .filter(|said| !said.trim().is_empty());
        let info = &outcome.info;
        let because = |what: &str| match &info.reason {
            Some(reason) => format!("{what}: {reason}"),
            None => what.to_owned(),
        };
        let reason = match info.state {
            AgentState::Finished => None,
            AgentState::Limited => Some(because("its agent reached a limit")),
            AgentState::Stopped => Some(because("its agent was stopped")),
            AgentState::Interrupted => Some(because("its agent was cut off")),
            _ => Some(because("its agent failed")),
        };
        if let Some(reason) = reason {
            return (Ended::Failed(reason), said);
        }
        if self.step.outputs.is_empty() {
            return match &said {
                Some(answer) => {
                    let answer = Value::Text(kept(answer.trim()));
                    let results = BTreeMap::from([("answer".to_owned(), answer)]);
                    (Ended::Finished(results), said)
                }
                None => (Ended::Failed("its agent said nothing".to_owned()), None),
            };
        }
        let mut handed = self.handed();
        if let Some(results) = &handed.results {
            let results = results.clone();
            handed.is_closed = true;
            return (Ended::Finished(results), said);
        }
        let (why, refused) = match handed.refused.take() {
            Some(refused) => ("what it handed back was refused", Some(refused)),
            None => ("it ended without handing back its results", None),
        };
        // Both are the agent's words, or have some of them in it.
        let said = match (refused, said) {
            (Some(refused), Some(said)) => Some(format!("Refused:\n{refused}\n\n{said}")),
            (Some(refused), None) => Some(format!("Refused:\n{refused}")),
            (None, said) => said,
        };
        (Ended::Failed(why.to_owned()), said)
    }
}

#[async_trait]
impl Assigner for StepOf {
    fn closing(&self) -> Option<String> {
        if self.step.outputs.is_empty() {
            return None;
        }
        let results = self.step.outputs.iter().map(|field| {
            let name = &field.name;
            match &field.ty {
                Type::List => format!("{name}=<text> {name}=<text>..."),
                Type::ListOf(fields) => {
                    let fields = fields.iter().map(|field| match field.ty {
                        Type::Number => format!("\"{}\": <number>", field.name),
                        _ => format!("\"{}\": \"<{}>\"", field.name, shape(&field.ty)),
                    });
                    let entry = format!("{{{}}}", fields.collect::<Vec<_>>().join(", "));
                    format!("{name}='{entry}' {name}='...'")
                }
                ty => format!("{name}=<{}>", shape(ty)),
            }
        });
        Some(format!(
            "When your task is complete, hand back your results with this command, and then end \
             your turn:\n\n  workflow finish {}\n\nIf it is refused, correct what it names and \
             run it again. If you cannot complete the task, end your turn without it and say why.",
            results.collect::<Vec<_>>().join(" ")
        ))
    }

    fn hand_back(
        &self,
        words: &[String],
        stdin: Option<&[u8]>,
    ) -> std::result::Result<String, HandBackError> {
        let mut handed = self.handed();
        if handed.is_closed || self.live.upgrade().is_none_or(|live| live.is_over()) {
            let ended = vec!["this step has ended, and its results are final".to_owned()];
            return Err(HandBackError::new(ended, "end your turn"));
        }
        let read = given::read(words, stdin).and_then(|given| self.step.results(&given));
        match read {
            Ok(results) => {
                handed.results = Some(results);
                handed.refused = None;
                Ok("Handed back. End your turn now.".to_owned())
            }
            Err(problems) => {
                handed.refused = Some(problems.join("\n"));
                // Results that came before stay out: it is told that nothing was taken.
                handed.results = None;
                Err(HandBackError::new(problems, AGAIN))
            }
        }
    }

    async fn ended(&self, outcome: AgentOutcome) {
        let Some(live) = self.live.upgrade() else {
            return;
        };
        let worker = live.held().workers.remove(&self.work);
        let (mut ended, said) = self.ending(&outcome);
        if let Some(worker) = worker {
            worker.gone.cancel();
            if let (Some(reason), Ended::Failed(_)) = (worker.stopped, &ended) {
                ended = Ended::Failed(reason);
            }
        }
        live.ended(self.work, ended, said);
    }
}

/// What stands for a value in the line that a step is shown.
fn shape(ty: &Type) -> String {
    match ty {
        Type::Number => "number".to_owned(),
        Type::YesNo => "yes or no".to_owned(),
        Type::OneOf(choices) => choices.join(" or "),
        _ => "text".to_owned(),
    }
}
