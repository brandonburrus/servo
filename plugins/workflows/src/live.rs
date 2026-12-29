//! A run that is going: it starts agents and commands, hears how they end, and tells the
//! session.
//!
//! [`Run`] decides what comes next, and everything here carries it out. Each change goes
//! through [`Live::change`], which holds the one lock, so the job, the stored state, and the
//! news always follow the same order.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::Duration;

use async_trait::async_trait;
use futures::future::join_all;
use servo_agent_sdk::protocol::WorkflowAt;
use servo_agent_sdk::{
    CancellationToken, ChildHandle, HostedWork, JobPost, JobStop, SessionOps, WorkflowState,
    WorkflowSupport,
};
use tokio::sync::Semaphore;

use crate::file::Kind;
use crate::run::{Action, Ended, Run, State};
use crate::store::{self, Stored, Told};

mod agent;
mod ask;
pub(crate) use agent::wanted;
pub(crate) use ask::CLOSED;
mod command;
mod news;

/// How often a run with a limit on its time looks at the clock.
const TICK: Duration = Duration::from_secs(1);

/// What a run is made of when it begins.
pub(crate) struct Begin {
    pub(crate) run: Run,
    /// The number among the runs of the session.
    pub(crate) number: u32,
    /// Its folder in the state of the plugin.
    pub(crate) dir: PathBuf,
    pub(crate) host: WorkflowSupport,
    pub(crate) session: Arc<dyn SessionOps>,
    /// Whether its read-only agents are only told not to write, as the owner said for this run.
    pub(crate) only_told: bool,
}

/// A run and the work of its steps.
pub(crate) struct Live {
    pub(crate) name: String,
    pub(crate) number: u32,
    dir: PathBuf,
    host: WorkflowSupport,
    only_told: bool,
    /// Gone once the run is over, so that it does not keep the session open.
    session: Mutex<Option<Arc<dyn SessionOps>>>,
    post: OnceLock<Arc<dyn JobPost>>,
    held: Mutex<Held>,
    /// How many commands run together.
    slots: Semaphore,
    cancel: CancellationToken,
}

struct Held {
    run: Run,
    stored: Stored,
    workers: BTreeMap<usize, Worker>,
    /// The failures that the session was told of.
    reported: BTreeSet<usize>,
    /// Those that its next news name.
    fresh: Vec<usize>,
}

/// One agent or command at work.
#[derive(Clone, Default)]
struct Worker {
    /// Ends a command, and an agent that has not begun.
    cancel: CancellationToken,
    /// Cancelled once nothing of it runs.
    gone: CancellationToken,
    agent: Option<Arc<dyn ChildHandle>>,
    /// Why Servo stopped it.
    stopped: Option<String>,
    /// The end of what a command has printed so far.
    tail: String,
}

/// A run at one moment, to show it.
#[derive(Clone)]
pub(crate) struct Moment {
    pub(crate) run: Run,
    pub(crate) stored: Stored,
    /// The end of what each command that runs has printed.
    pub(crate) tails: BTreeMap<usize, String>,
    pub(crate) is_live: bool,
}

impl Moment {
    /// Whether the run is still going, or waits for a repair.
    pub(crate) fn goes_on(&self) -> bool {
        self.is_live && !standing(self.run.state()).is_over()
    }

    /// The steps that failed and wait for a repair.
    pub(crate) fn repairs(&self) -> Vec<usize> {
        let lanes = self.run.repairs().into_iter();
        lanes.filter_map(|lane| self.run.last(lane)).collect()
    }
}

impl Live {
    /// Make the run, which does nothing before [`go`](Self::go).
    pub(crate) fn new(begin: Begin) -> Arc<Self> {
        let Begin {
            run,
            number,
            dir,
            host,
            session,
            only_told,
        } = begin;
        let slots = Semaphore::new(host.at_once().max(1));
        let stored = Stored::new(number, &run);
        Arc::new(Self {
            name: run.workflow().name.clone(),
            number,
            dir,
            host,
            only_told,
            session: Mutex::new(Some(session)),
            post: OnceLock::new(),
            held: Mutex::new(Held {
                run,
                stored,
                workers: BTreeMap::new(),
                reported: BTreeSet::new(),
                fresh: Vec::new(),
            }),
            slots,
            cancel: CancellationToken::new(),
        })
    }

    /// Start the first steps, as the job that `post` speaks for.
    pub(crate) fn go(self: &Arc<Self>, post: Arc<dyn JobPost>) {
        // Set once: a run is hosted before it starts and never again.
        let _ = self.post.set(post);
        self.log_start();
        self.change(|run| Ok::<_, String>(run.advance())).ok();
        if let Some(limit) = self.held().run.workflow().limits.time {
            tokio::spawn(timed(Arc::downgrade(self), limit));
        }
    }

    /// The copy of the workflow that the run goes by.
    pub(crate) fn folder(&self) -> PathBuf {
        store::folder(&self.dir)
    }

    pub(crate) fn moment(&self) -> Moment {
        let held = self.held();
        let tails = held.workers.iter();
        Moment {
            run: held.run.clone(),
            stored: self.stored(&held),
            tails: tails.map(|(at, it)| (*at, it.tail.clone())).collect(),
            is_live: true,
        }
    }

    pub(crate) fn is_over(&self) -> bool {
        standing(self.held().run.state()).is_over()
    }

    /// The agent that works on `work`.
    pub(crate) fn agent(&self, work: usize) -> Option<Arc<dyn ChildHandle>> {
        self.held().workers.get(&work)?.agent.clone()
    }

    /// Change the run, start and stop what follows, and tell the session.
    ///
    /// # Errors
    ///
    /// What `with` refuses, and then nothing has changed.
    pub(crate) fn change<E>(
        self: &Arc<Self>,
        with: impl FnOnce(&mut Run) -> Result<Vec<Action>, E>,
    ) -> Result<(), E> {
        let stopped = self.apply(with)?;
        if !stopped.is_empty() {
            tokio::spawn(stop_all(stopped));
        }
        Ok(())
    }

    /// End the run for `reason`, and wait until nothing of it works.
    pub(crate) async fn stop(self: &Arc<Self>, reason: &str) {
        let stopped = self
            .apply(|run| Ok::<_, String>(run.stop(reason)))
            .unwrap_or_default();
        stop_all(stopped).await;
        // Some may have been told to stop before, and still be at it.
        let left: Vec<Worker> = self.held().workers.values().cloned().collect();
        join_all(left.iter().map(|worker| worker.gone.cancelled())).await;
    }

    /// [`change`](Self::change), but the workers that have to stop are given back.
    fn apply<E>(
        self: &Arc<Self>,
        with: impl FnOnce(&mut Run) -> Result<Vec<Action>, E>,
    ) -> Result<Vec<Worker>, E> {
        let mut held = self.held();
        let actions = with(&mut held.run)?;
        let mut stopped = Vec::new();
        for action in actions {
            match action {
                Action::Start(work) => {
                    let worker = Worker {
                        cancel: self.cancel.child_token(),
                        ..Worker::default()
                    };
                    held.workers.insert(work, worker.clone());
                    held.stored.steps.insert(work, Told::now());
                    tokio::spawn(work_on(Arc::clone(self), work, worker));
                }
                Action::Stop(work) => {
                    if let Some(worker) = held.workers.get(&work) {
                        worker.cancel.cancel();
                        stopped.push(worker.clone());
                    }
                }
            }
        }
        held.close();
        self.tell(&mut held);
        if let Err(error) = store::save(&self.dir, &self.stored(&held)) {
            self.warn(&error);
        }
        let is_over = standing(held.run.state()).is_over();
        drop(held);
        if is_over {
            self.cancel.cancel();
            self.lock_session().take();
        }
        Ok(stopped)
    }

    /// How `work` ended.
    fn ended(self: &Arc<Self>, work: usize, ended: Ended, said: Option<String>) {
        {
            let mut held = self.held();
            if let Some(told) = held.stored.steps.get_mut(&work) {
                told.said = said;
            }
        }
        let reached = self.post.get().and_then(|post| post.spent().reached);
        let limited = reached.map(|reached| format!("it has reached its limit: {reached}"));
        // It is the run's limit that ended the agent, and no repair of the step helps.
        let done = self.change(|run| {
            Ok::<_, String>(match (&ended, limited) {
                (Ended::Failed(_), Some(reason)) => run.fail(&reason),
                _ => run.ended(work, ended),
            })
        });
        done.ok();
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lock_session(&self) -> MutexGuard<'_, Option<Arc<dyn SessionOps>>> {
        self.session.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn session(&self) -> Option<Arc<dyn SessionOps>> {
        self.lock_session().clone()
    }

    /// Where `work` can keep files.
    fn own(&self, work: usize) -> PathBuf {
        self.dir.join("work").join(work.to_string())
    }

    fn stored(&self, held: &Held) -> Stored {
        let mut stored = held.stored.clone();
        stored.record = held.run.record.clone();
        if let Some(post) = self.post.get() {
            let spent = post.spent();
            (stored.requests, stored.tokens) = (spent.requests, spent.tokens);
            stored.cost_micros = spent.cost_micros;
        }
        stored
    }
}

impl Held {
    /// Write down when what works no more has ended.
    fn close(&mut self) {
        let working: BTreeSet<usize> = self.run.working().into_iter().collect();
        for (work, told) in &mut self.stored.steps {
            if !working.contains(work) && told.ended_ms.is_none() {
                told.ended_ms = Some(store::now_ms());
            }
        }
        if standing(self.run.state()).is_over() && self.stored.ended_ms.is_none() {
            self.stored.ended_ms = Some(store::now_ms());
        }
        let reported = &mut self.reported;
        let failed = self.run.repairs().into_iter();
        let failed = failed.filter_map(|lane| self.run.last(lane));
        let fresh: Vec<_> = failed.filter(|work| reported.insert(*work)).collect();
        self.fresh.extend(fresh);
    }
}

/// How the job stands when the run does so.
pub(crate) fn standing(state: State) -> WorkflowState {
    match state {
        State::Running => WorkflowState::Running,
        State::Blocked => WorkflowState::Blocked,
        State::Finished => WorkflowState::Finished,
        State::Failed => WorkflowState::Failed,
        State::Stopped => WorkflowState::Stopped,
    }
}

async fn work_on(live: Arc<Live>, work: usize, worker: Worker) {
    let (is_agent, is_question) = {
        let held = live.held();
        let kind = &held.run.step(work).kind;
        let is_agent = matches!(kind, Kind::Agent { .. });
        (is_agent, matches!(kind, Kind::Ask { .. }))
    };
    if is_agent {
        // Its agent goes on after this, and says itself when it is gone.
        live.start_agent(work, &worker).await;
        return;
    }
    match is_question {
        true => live.ask(work, &worker).await,
        false => live.run_command(work, &worker).await,
    }
    live.held().workers.remove(&work);
    worker.gone.cancel();
}

async fn stop_all(workers: Vec<Worker>) {
    let stops = workers.iter().map(|worker| async {
        if let Some(agent) = &worker.agent {
            // One that cannot be stopped has ended already.
            let _ = agent.stop().await;
        }
    });
    join_all(stops).await;
}

/// End the run once it has worked for `limit`, without the time that it waited for a repair.
async fn timed(live: Weak<Live>, limit: Duration) {
    let mut left = limit;
    loop {
        let wait = left.min(TICK);
        tokio::time::sleep(wait).await;
        let Some(live) = live.upgrade() else {
            return;
        };
        let state = live.held().run.state();
        if standing(state).is_over() {
            return;
        }
        if state == State::Running {
            left = left.saturating_sub(wait);
        }
        if left.is_zero() {
            let reason = format!(
                "it has reached its limit of {}",
                servo_agent_sdk::protocol::time_taken(limit)
            );
            let failed = live.change(|run| Ok::<_, String>(run.fail(&reason)));
            failed.ok();
            return;
        }
    }
}

#[async_trait]
impl HostedWork for Hosted {
    async fn stop(&self, why: JobStop) {
        let reason = match why {
            JobStop::SessionEnded => "the session ended",
            JobStop::Exiting => store::EXITED,
            _ => "it was stopped",
        };
        self.0.stop(reason).await;
    }

    fn beside_message(&self) -> Option<String> {
        Some(crate::show::beside_message(&self.0.moment()))
    }

    fn at(&self) -> Option<WorkflowAt> {
        crate::show::at(&self.0.held().run)
    }
}

/// The run as the job that the session holds.
pub(crate) struct Hosted(pub(crate) Arc<Live>);

/// The newest run of `session` in this process, whether it goes on or not.
pub(crate) fn of(session: &(impl servo_agent_sdk::SessionRef + ?Sized)) -> Option<Arc<Live>> {
    let work: Arc<dyn std::any::Any + Send + Sync> = session.hosted_work(crate::ID)?;
    let hosted = work.downcast::<Hosted>().ok()?;
    Some(Arc::clone(&hosted.0))
}

/// The last `most` bytes of `text`, from the beginning of a character.
fn end_of(text: &str, most: usize) -> &str {
    if text.len() <= most {
        return text;
    }
    let mut from = text.len() - most;
    while !text.is_char_boundary(from) {
        from += 1;
    }
    &text[from..]
}

/// `text` as a value keeps it: its last 64 KiB, which it says when that is not all.
fn kept(text: &str) -> String {
    const NOTE: &str = "[the start is cut off]\n";
    let most = crate::value::TEXT_MAX;
    if text.len() <= most {
        return text.to_owned();
    }
    format!("{NOTE}{}", end_of(text, most - NOTE.len()))
}

fn script_line(line: &str, folder: &Path) -> String {
    match crate::folder::script(line) {
        Some(script) => {
            let path = folder.join("scripts").join(script).display().to_string();
            let rest = &line.trim_start()[script.len()..];
            format!("python3 {}{rest}", crate::shell::quote(&path))
        }
        None => line.to_owned(),
    }
}

#[cfg(test)]
mod tests;
