//! A step that an agent does.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use async_trait::async_trait;
use servo_agent_plugin_sdk::protocol::RunOfWorkflow;
use servo_agent_plugin_sdk::{
    AgentOutcome, AgentState, AgentWorkspace, Assigner, Assignment, Attachment, ChildHandle,
    ChildSpec, HandBackError, Invocation, Result, SessionOps, StepAgent,
};

use super::{Held, Live, Worker, kept};
use crate::file::{Kind, Step};
use crate::flows::{Folders, read_copy};
use crate::given;
use crate::plan::Plan;
use crate::run::{Ended, settings};
use crate::value::{Type, Value};
use crate::{files, show, store, task};

/// How often a step with a time limit looks whether its agent has a slot.
const QUEUED: Duration = Duration::from_secs(1);

/// What the agent of a step is told that was cut off.
const AGAIN_HERE: &str = "\n\nThis step was started before and was cut off, so some of its work \
     may be there already. Look before you begin.";

impl Live {
    pub(super) async fn start_agent(self: &Arc<Self>, work: usize, worker: &Worker) {
        if worker.cancel.is_cancelled() {
            worker.gone.cancel();
            return;
        }
        // Not given up half-way, because an agent could then be left that nobody stops.
        let agent = match self.agent_for(work, worker).await {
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

    async fn agent_for(
        self: &Arc<Self>,
        work: usize,
        worker: &Worker,
    ) -> Result<Arc<dyn ChildHandle>> {
        let gone = || servo_agent_plugin_sdk::Error::Invalid("the run has ended".to_owned());
        let session = self.session().ok_or_else(gone)?;
        let job = self.post.get().ok_or_else(gone)?.id();
        let token = task::token().map_err(|error| {
            servo_agent_plugin_sdk::Error::Other(format!("no random token: {error}"))
        })?;
        let (step, name, label, mut text, named, folders) = {
            let held = self.held();
            let run = &held.run;
            let pieces = run.pieces(work);
            let folders = self.folders(&held, work);
            let text = task::write(&pieces, &folders.own, &token);
            (
                run.step(work).clone(),
                run.name(work),
                show::titled(run, work),
                text,
                task::files(&pieces),
                folders,
            )
        };
        let tree = self.tree(work, &named, &session).await;
        let tree = tree.map_err(servo_agent_plugin_sdk::Error::Invalid)?;
        let looks = Looks {
            session: session.as_ref(),
            tree: tree.as_ref(),
            worker,
        };
        let images = self.images(work, &named, &looks).await;
        let images = images.map_err(servo_agent_plugin_sdk::Error::Invalid)?;
        if let Some(told) = self.held().stored.steps.get_mut(&work) {
            if told.is_again {
                text.push_str(AGAIN_HERE);
            }
            told.task = Some(text.clone());
            told.copy = self.copy.load(Relaxed);
        }
        if let Some(agent) = self.kept_agent(work, &step).await {
            let next = Next {
                text: &text,
                assignment: &self.assignment(work, &step, images.clone()),
                job: &job,
            };
            if next.sent(&agent, worker).await {
                return Ok(agent);
            }
        }
        let mut spec: ChildSpec = self.host.agent(&wanted(&step, &folders)).await?;
        spec.task = text;
        spec.allow_unenforced_read_only |= self.only_told;
        let spec = spec
            .with_label(Some(session.redact_text(&label)))
            .with_step(Some(name))
            .with_workflow(Some(RunOfWorkflow::new(&self.name, self.number)))
            .with_job(Some(job))
            .with_workspace(tree.map_or(AgentWorkspace::Given, |tree| {
                AgentWorkspace::Shared(tree.worktree)
            }))
            .with_assignment(Some(self.assignment(work, &step, images)));
        session.start_child(spec).await
    }

    /// `work` for one agent, which speaks for it from now on.
    fn assignment(
        self: &Arc<Self>,
        work: usize,
        step: &Step,
        images: Vec<Attachment>,
    ) -> Assignment {
        let voice = Arc::new(());
        self.held().speaks.insert(work, Arc::clone(&voice));
        Assignment::new(Arc::new(StepOf {
            live: Arc::downgrade(self),
            work,
            voice,
            step: step.clone(),
            handed: Mutex::default(),
            handing: tokio::sync::Mutex::default(),
            images: Mutex::new(images),
        }))
    }

    /// The images among `named`, which are the files of the task of `work`, for its agent.
    ///
    /// # Errors
    ///
    /// Which file is not there any more.
    async fn images(
        &self,
        work: usize,
        named: &[Value],
        looks: &Looks<'_>,
    ) -> std::result::Result<Vec<Attachment>, String> {
        let mut images = Vec::new();
        for value in named {
            let path = value.text();
            // Those are Servo's own copies, and any other is read as a command reads it.
            let copy = files::is_copy(&self.dir, Path::new(&path));
            if copy && !Path::new(&path).is_file() {
                return Err(files::gone(&path));
            }
            if !matches!(value, Value::Image(_)) {
                continue;
            }
            images.extend(match copy {
                true => files::attached(Path::new(&path)),
                false => {
                    let own = self.made_own(work)?;
                    let from = files::From {
                        session: looks.session,
                        own: &own,
                        dir: looks.tree.map(|tree| tree.dir.clone()),
                        worktree: looks.tree.map(|tree| tree.worktree.clone()),
                        cancel: &looks.worker.cancel,
                    };
                    let into = own.join(format!("image-{}", images.len()));
                    let read = files::read(&path, &from, &into).await;
                    let image = files::attached(&into);
                    let _ = std::fs::remove_dir_all(&own);
                    read?;
                    image
                }
            });
        }
        Ok(images)
    }

    /// The agent of the round before, which does `work` as well. One keeps what it was started
    /// with, so a change of more than the text needs a new one.
    async fn kept_agent(&self, work: usize, step: &Step) -> Option<Arc<dyn ChildHandle>> {
        let session = self.session()?;
        let (id, copy) = {
            let held = self.held();
            let before = held.run.goes_on_from(work)?;
            // Its own worktree is over then.
            if held.run.tree_of(before) != held.run.tree_of(work) {
                return None;
            }
            let told = held.stored.steps.get(&before)?;
            (told.agent.clone()?, told.copy)
        };
        if copy != self.copy.load(Relaxed) {
            let (old, new) = (store::folder(&self.dir, copy), self.folder());
            if !same_agent(&old, &new, step) {
                return None;
            }
        }
        session.agent(&id).await.ok()?
    }
}

/// Who looks at the files that a task names, and where.
struct Looks<'a> {
    session: &'a dyn SessionOps,
    tree: Option<&'a store::Tree>,
    worker: &'a Worker,
}

/// Whether an agent that was started for `step` as the copy `old` has it is one for the copy
/// `new` as well.
fn same_agent(old: &Path, new: &Path, step: &Step) -> bool {
    let (Ok(Ok(before)), Ok(Ok(now))) = (read_copy(old), read_copy(new)) else {
        return false;
    };
    let (before, now) = (Plan::new(&before), Plan::new(&now));
    let (Some(was), Some(is)) = (before.called(&step.name), now.called(&step.name)) else {
        return false;
    };
    let mut differs = settings(before.nodes[was].step, step);
    differs.retain(|what| *what != "text");
    let Kind::Agent { skills, .. } = &step.kind else {
        return false;
    };
    // What it has read of a skill stays in its conversation.
    let skill = |folders: &Folders, name: &String| {
        let mut all = [Some(&folders.own), folders.holder.as_ref()]
            .into_iter()
            .flatten();
        all.find_map(|it| std::fs::read(it.join("skills").join(name).join("SKILL.md")).ok())
    };
    let (old, new) = (before.folders(was, old), now.folders(is, new));
    differs.is_empty() && skills.iter().all(|it| skill(&old, it) == skill(&new, it))
}

/// What an agent that goes on is told.
struct Next<'a> {
    text: &'a str,
    assignment: &'a Assignment,
    job: &'a str,
}

impl Next<'_> {
    /// Put `agent` to work on it. It says no when that cannot be, such as for one that has
    /// reached a limit of its own, and then another agent does it.
    async fn sent(&self, agent: &Arc<dyn ChildHandle>, worker: &Worker) -> bool {
        // The user may have gone on with it, and what it does for them is not this step.
        while agent.info().await.state.is_live() {
            tokio::select! {
                () = worker.cancel.cancelled() => return false,
                waited = agent.wait() => if waited.is_err() {
                    return false;
                }
            }
        }
        let job = Some(self.job.to_owned());
        if agent.assign(self.assignment.clone(), job).await.is_err() {
            return false;
        }
        let mut message = self.text.to_owned();
        if let Some(closing) = self.assignment.closing() {
            message.push_str("\n\n");
            message.push_str(&closing);
        }
        agent.send(&message).await.is_ok()
    }
}

/// The agent that `step` asks for.
pub(crate) fn wanted(step: &Step, folders: &Folders) -> StepAgent {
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
        .with_folder(Some(folders.own.clone()))
        .with_holder(folders.holder.clone())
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
    {
        let mut held = live.held();
        // The step may have started again meanwhile, with another agent.
        if worker.gone.is_cancelled() {
            return;
        }
        let reason = format!(
            "it took longer than its time limit of {}",
            servo_agent_plugin_sdk::protocol::time_taken(limit)
        );
        if let Some(worker) = held.workers.get_mut(&work) {
            worker.stopped = Some(reason);
        }
    }
    let _ = agent.stop().await;
}

/// The step as its agent knows it.
struct StepOf {
    live: Weak<Live>,
    work: usize,
    /// What its agent speaks for the step with.
    voice: Arc<()>,
    step: Step,
    handed: Mutex<Handed>,
    /// Held by the one call that hands back.
    handing: tokio::sync::Mutex<()>,
    /// Those of its task, until its agent has them.
    images: Mutex<Vec<Attachment>>,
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
    /// Whether the step still goes by what its agent does.
    fn speaks(&self, held: &Held) -> bool {
        let voice = held.speaks.get(&self.work);
        voice.is_some_and(|voice| Arc::ptr_eq(voice, &self.voice))
    }

    fn handed(&self) -> MutexGuard<'_, Handed> {
        self.handed.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The results that `words` hand back, with the files among them copied.
    async fn read(
        &self,
        live: &Live,
        words: &[String],
        call: &Invocation,
    ) -> std::result::Result<BTreeMap<String, Value>, Vec<String>> {
        let given = given::read(words, call.stdin.as_deref())?;
        if !self.step.outputs.iter().any(|field| field.ty.is_file()) {
            return self.step.results(&given);
        }
        let session = call.session.as_deref();
        let session = session.ok_or_else(|| vec!["no session hosts this command".to_owned()])?;
        let own = files::Own::of(session).map_err(|why| vec![why])?;
        live.handed(&self.step, given, &own.from(session, call))
            .await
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

    fn attachments(&self) -> Vec<Attachment> {
        let mut images = self.images.lock().unwrap_or_else(PoisonError::into_inner);
        std::mem::take(&mut images)
    }

    async fn hand_back(
        &self,
        words: &[String],
        call: &Invocation,
    ) -> std::result::Result<String, HandBackError> {
        let ended = || {
            let ended = vec!["this step has ended, and its results are final".to_owned()];
            Err(HandBackError::new(ended, "end your turn"))
        };
        let _one = self.handing.lock().await;
        let live = self.live.upgrade().filter(|live| !live.is_over());
        let live = live.filter(|live| self.speaks(&live.held()));
        let Some(live) = live.filter(|_| !self.handed().is_closed) else {
            return ended();
        };
        let read = self.read(&live, words, call).await;
        let mut handed = self.handed();
        if handed.is_closed || live.is_over() {
            if let Ok(results) = read {
                live.discard(&results);
            }
            return ended();
        }
        // Whether these are taken or not, those that came before are out.
        if let Some(before) = handed.results.take() {
            live.discard(&before);
        }
        match read {
            Ok(results) => {
                handed.results = Some(results);
                handed.refused = None;
                Ok("Handed back. End your turn now.".to_owned())
            }
            Err(problems) => {
                handed.refused = Some(problems.join("\n"));
                Err(HandBackError::new(problems, AGAIN))
            }
        }
    }

    async fn ended(&self, outcome: AgentOutcome) {
        let Some(live) = self.live.upgrade() else {
            return;
        };
        let worker = {
            let mut held = live.held();
            if !self.speaks(&held) {
                return;
            }
            held.workers.remove(&self.work)
        };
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
        Type::File => "path of the file".to_owned(),
        Type::Image => "path of the image".to_owned(),
        _ => "text".to_owned(),
    }
}
