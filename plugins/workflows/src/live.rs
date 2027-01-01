//! A run that is going: it starts agents and commands, hears how they end, and tells the
//! session.
//!
//! [`Run`] decides what comes next, and everything here carries it out. Each change goes
//! through [`Live::change`], which holds the one lock, so the job, the stored state, and the
//! news always follow the same order.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use futures::future::join_all;
use servo_agent_plugin_sdk::protocol::{WorkflowAt, time_taken};
use servo_agent_plugin_sdk::{
    CancellationToken, ChildHandle, HostedWork, JobPost, JobStop, SessionOps, WorkflowState,
    WorkflowSupport,
};
use tokio::sync::Semaphore;

use crate::file::{Kind, Workflow};
use crate::flows::Folders;
use crate::plan::Plan;
use crate::run::{Action, Ended, NOT_PAUSED, Progress, Record, Run, State};
use crate::store::{self, Stored, Told};

mod agent;
mod ask;
pub(crate) use agent::wanted;
pub(crate) use ask::CLOSED;
mod command;
mod decide;
mod news;
mod ready;
mod tree;
pub(crate) use tree::end_all;

/// How often a run with a limit on its time looks at the clock.
const TICK: Duration = Duration::from_secs(1);

/// What a limit is told as that is not one of the run.
const SESSIONS_LIMIT: &str = "the session has reached its limit";

/// What a run is made of when it begins.
pub(crate) struct Begin {
    pub(crate) run: Run,
    /// How it is written down, which has more in it when another process began it.
    pub(crate) stored: Stored,
    /// Its folder in the state of the plugin.
    pub(crate) dir: PathBuf,
    pub(crate) host: WorkflowSupport,
    pub(crate) session: Arc<dyn SessionOps>,
    /// The servo home, where prepared folders are.
    pub(crate) home: Option<PathBuf>,
}

/// A run and the work of its steps.
pub(crate) struct Live {
    pub(crate) name: String,
    pub(crate) number: u32,
    dir: PathBuf,
    /// Which copy of the workflow it goes by.
    copy: AtomicU32,
    host: WorkflowSupport,
    home: Option<PathBuf>,
    /// Whether its read-only agents are only told not to write, as the owner said for this run.
    only_told: bool,
    /// Gone once the run is over, so that it does not keep the session open.
    session: Mutex<Option<Arc<dyn SessionOps>>>,
    post: OnceLock<Arc<dyn JobPost>>,
    held: Mutex<Held>,
    /// How many commands run together.
    slots: Semaphore,
    /// Held while a worktree is made.
    making: tokio::sync::Mutex<()>,
    cancel: CancellationToken,
}

struct Held {
    run: Run,
    /// What is written down beside the run. Its record is that of the run, and only there
    /// while it is written.
    stored: Stored,
    workers: BTreeMap<usize, Worker>,
    /// The assignment that speaks for each agent's step. One that was given before, to an
    /// agent that was cut off or did not take it, has no part in the step any more.
    speaks: BTreeMap<usize, Arc<()>>,
    /// The failures that the session was told of.
    reported: BTreeSet<usize>,
    /// Those that its next news name.
    fresh: Vec<usize>,
    /// Whether the session was told that the run is interrupted.
    told_paused: bool,
    /// Whether its end was told, which is news once.
    told_over: bool,
    /// The worktrees that are being ended.
    closing: BTreeSet<usize>,
    /// What prepares the folders of the workflow.
    preparing: Option<Worker>,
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
    /// Whether the run is still going, or waits for a repair or to be resumed.
    pub(crate) fn goes_on(&self) -> bool {
        let state = self.run.state();
        state.is_paused() || (self.is_live && !standing(state).is_over())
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
            stored,
            dir,
            host,
            session,
            home,
        } = begin;
        let mut stored = stored;
        stored.record = Record::default();
        let slots = Semaphore::new(host.at_once().max(1));
        // It heard of these before.
        let repairs = run.unrepaired().into_iter();
        let reported = repairs.filter_map(|lane| run.last(lane)).collect();
        let told_paused = run.state().is_paused();
        Arc::new(Self {
            name: run.workflow().name.clone(),
            number: stored.number,
            dir,
            copy: AtomicU32::new(stored.copy),
            host,
            home,
            only_told: stored.only_told,
            session: Mutex::new(Some(session)),
            post: OnceLock::new(),
            held: Mutex::new(Held {
                run,
                stored,
                workers: BTreeMap::new(),
                speaks: BTreeMap::new(),
                reported,
                fresh: Vec::new(),
                told_paused,
                told_over: false,
                closing: BTreeSet::new(),
                preparing: None,
            }),
            slots,
            making: tokio::sync::Mutex::default(),
            cancel: CancellationToken::new(),
        })
    }

    /// Start the first steps, as the job that `post` speaks for.
    pub(crate) fn go(self: &Arc<Self>, post: Arc<dyn JobPost>) {
        self.hosted_as(post);
        self.log_start();
        self.change(|run| Ok::<_, String>(run.advance())).ok();
    }

    /// Be the job that `post` speaks for.
    pub(crate) fn hosted_as(self: &Arc<Self>, post: Arc<dyn JobPost>) {
        // Set once: a run is hosted before it starts and never again.
        let _ = self.post.set(post);
        tokio::spawn(timed(Arc::downgrade(self)));
    }

    /// Go on with a run that was interrupted.
    ///
    /// # Errors
    ///
    /// When it was not, or is still over a limit.
    pub(crate) async fn resume(self: &Arc<Self>) -> Result<(), String> {
        if !self.held().run.state().is_paused() {
            return Err(NOT_PAUSED.to_owned());
        }
        // Nothing of what was cut off may still work beside what starts again.
        self.all_gone().await;
        if self.held().run.state().is_paused()
            && let Some(limit) = self.over_limit()
        {
            return Err(format!("{limit}, so nothing could go on; raise it first"));
        }
        self.change(Run::resume)
    }

    /// The limit that lets nothing of the run go on, as a sentence.
    fn over_limit(&self) -> Option<String> {
        let held = self.held();
        if let Some(limit) = held.run.workflow().limits.time
            && Duration::from_millis(held.stored.worked_ms) >= limit
        {
            return Some(format!("it has reached its limit of {}", time_taken(limit)));
        }
        drop(held);
        let mut reached = self.post.get()?.spent().reached?;
        let whose = match reached.above.take() {
            Some(_) => SESSIONS_LIMIT,
            None => "it has reached its limit",
        };
        Some(format!("{whose}: {reached}"))
    }

    /// Wait until nothing of it works that was told to stop.
    async fn all_gone(&self) {
        let left: Vec<Worker> = {
            let held = self.held();
            let steps = held.workers.values();
            steps.chain(&held.preparing).cloned().collect()
        };
        join_all(left.iter().map(|worker| worker.gone.cancelled())).await;
    }

    /// Cut the run off because the session ends, and let go of that.
    async fn let_go(self: &Arc<Self>, reason: &str) {
        let paused = self.apply(|run| Ok::<_, String>(run.pause(State::Interrupted, reason)));
        stop_all(paused.unwrap_or_default()).await;
        self.all_gone().await;
        self.cancel.cancel();
        self.lock_session().take();
    }

    /// Whether the session that it ran in is still there for it.
    pub(crate) fn has_session(&self) -> bool {
        self.lock_session().is_some()
    }

    /// The copy of the workflow that the run goes by.
    pub(crate) fn folder(&self) -> PathBuf {
        store::folder(&self.dir, self.copy.load(Relaxed))
    }

    /// Its own folder, in the state of the plugin.
    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    /// Go on by the workflow `new`, which is the copy with this number and has these `prepared`
    /// folders.
    ///
    /// # Errors
    ///
    /// Every reason why it cannot, and then nothing has changed.
    pub(crate) fn goes_by(
        self: &Arc<Self>,
        new: &Workflow,
        copy: u32,
        prepared: BTreeMap<PathBuf, PathBuf>,
    ) -> Result<(), Vec<String>> {
        {
            let mut held = self.held();
            // The run may have gone on since this was looked at.
            let run = held.run.changed(new)?;
            held.stored.goes_by(&run, copy);
            held.stored.record = Record::default();
            held.stored.prepared.extend(prepared);
            held.run = run;
            self.copy.store(copy, Relaxed);
        }
        if let Some(post) = self.post.get() {
            post.limit(new.limits.spend);
        }
        self.change(|run| Ok(run.prepared()))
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
        self.all_gone().await;
    }

    /// [`change`](Self::change), but the workers that have to stop are given back.
    fn apply<E>(
        self: &Arc<Self>,
        with: impl FnOnce(&mut Run) -> Result<Vec<Action>, E>,
    ) -> Result<Vec<Worker>, E> {
        let mut held = self.held();
        let actions = with(&mut held.run)?;
        let session = self.session();
        let mut stopped = Vec::new();
        let mut closing = Vec::new();
        for action in actions {
            match action {
                Action::Prepare => {
                    let worker = self.worker();
                    held.preparing = Some(worker.clone());
                    tokio::spawn(Arc::clone(self).prepare(worker));
                }
                Action::Decide(work) => {
                    let worker = self.worker();
                    held.workers.insert(work, worker.clone());
                    let told = held.stored.steps.entry(work).or_insert_with(Told::now);
                    told.ended_ms = None;
                    tokio::spawn(Arc::clone(self).decide(work, worker));
                }
                Action::Start(work) => {
                    let worker = self.worker();
                    held.workers.insert(work, worker.clone());
                    held.speaks.remove(&work);
                    let told = Told {
                        is_again: held.stored.steps.contains_key(&work),
                        ..Told::now()
                    };
                    held.stored.steps.insert(work, told);
                    tokio::spawn(work_on(Arc::clone(self), work, worker));
                }
                Action::Stop(work) => {
                    if let Some(worker) = held.workers.get(&work) {
                        worker.cancel.cancel();
                        stopped.push(worker.clone());
                    }
                }
                Action::Close(tree) => closing.push(tree),
            }
        }
        if !held.run.is_preparing()
            && let Some(worker) = &held.preparing
        {
            worker.cancel.cancel();
        }
        held.close();
        self.tell(&mut held);
        self.write_down(&mut held);
        let is_over = standing(held.run.state()).is_over();
        drop(held);
        if is_over {
            self.cancel.cancel();
            self.lock_session().take();
        }
        for tree in closing {
            if let Some(session) = &session {
                self.close(tree, Arc::clone(session));
            }
        }
        self.sweep(session);
        Ok(stopped)
    }

    fn worker(&self) -> Worker {
        Worker {
            cancel: self.cancel.child_token(),
            ..Worker::default()
        }
    }

    /// Where the paths of files begin that the run was given.
    fn base(&self) -> PathBuf {
        let session = self.session();
        session.and_then(|it| it.cwd()).unwrap_or_default()
    }

    /// The folders that the step of `work` goes by.
    fn folders(&self, held: &Held, work: usize) -> Folders {
        let step = held.run.record.stages[held.run.record.works[work].stage].step;
        let folders = Plan::new(held.run.workflow()).folders(step, &self.folder());
        folders.at_prepared(&held.stored.prepared)
    }

    fn save(&self) {
        self.write_down(&mut self.held());
    }

    fn write_down(&self, held: &mut Held) {
        self.count(&mut held.stored);
        // Lent and not copied, because both can be large.
        std::mem::swap(&mut held.stored.record, &mut held.run.record);
        let saved = store::save(&self.dir, &held.stored);
        std::mem::swap(&mut held.stored.record, &mut held.run.record);
        if let Err(error) = saved {
            self.warn(&error);
        }
    }

    /// Say in `stored` what the run has used so far.
    fn count(&self, stored: &mut Stored) {
        if let Some(post) = self.post.get() {
            let spent = post.spent();
            (stored.requests, stored.tokens) = (spent.requests, spent.tokens);
            stored.cost_micros = spent.cost_micros;
        }
    }

    /// How `work` ended.
    fn ended(self: &Arc<Self>, work: usize, ended: Ended, said: Option<String>) {
        {
            let mut held = self.held();
            if let Some(told) = held.stored.steps.get_mut(&work) {
                told.said = said;
            }
        }
        // It is a limit that ended the agent then, and no repair of the step helps.
        let limit = match &ended {
            Ended::Failed(_) => self.over_limit(),
            Ended::Finished(_) => None,
        };
        let done = self.change(|run| {
            Ok::<_, String>(match limit {
                Some(reason) => run.pause(State::Limited, &reason),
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

    /// Make a folder where `work` can keep files, and give its real path, which is how the
    /// sandbox knows it.
    fn made_own(&self, work: usize) -> Result<PathBuf, String> {
        let own = self.dir.join("work").join(work.to_string());
        std::fs::create_dir_all(&own)
            .and_then(|()| std::fs::canonicalize(&own))
            .map_err(|error| format!("its folder could not be made: {error}"))
    }

    fn stored(&self, held: &Held) -> Stored {
        let mut stored = held.stored.clone();
        stored.record = held.run.record.clone();
        self.count(&mut stored);
        stored
    }
}

impl Held {
    /// Write down when what works no more has ended.
    fn close(&mut self) {
        let works = &self.run.record.works;
        for (work, told) in &mut self.stored.steps {
            if works[*work].state != Progress::Running && told.ended_ms.is_none() {
                told.ended_ms = Some(store::now_ms());
            }
        }
        if self.run.state().is_paused() {
            self.stored.pause();
        } else {
            self.stored.unpause();
            self.told_paused = false;
        }
        if standing(self.run.state()).is_over() && self.stored.ended_ms.is_none() {
            self.stored.ended_ms = Some(store::now_ms());
        }
        let reported = &mut self.reported;
        // One that works again can fail again, which is news.
        reported.retain(|work| works[*work].state != Progress::Running);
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
        State::Interrupted => WorkflowState::Interrupted,
        State::Limited => WorkflowState::Limited,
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

/// Count the time that the run works, without what it waits for a repair or an answer, and
/// hold it to its limit.
async fn timed(live: Weak<Live>) {
    let mut last = Instant::now();
    loop {
        let wait = {
            let Some(live) = live.upgrade() else {
                return;
            };
            let held = live.held();
            let worked = Duration::from_millis(held.stored.worked_ms);
            let limit = held.run.workflow().limits.time;
            let left = limit.map(|limit| limit.saturating_sub(worked));
            // One that waits looks again now and then, also when it has no time left.
            left.filter(|left| !left.is_zero())
                .map_or(TICK, |left| left.min(TICK))
        };
        tokio::time::sleep(wait).await;
        let Some(live) = live.upgrade() else {
            return;
        };
        let passed = last.elapsed();
        last = Instant::now();
        let over = {
            let mut held = live.held();
            let state = held.run.state();
            if standing(state).is_over() || live.cancel.is_cancelled() {
                return;
            }
            if state != State::Running {
                continue;
            }
            held.stored.worked_ms += u64::try_from(passed.as_millis()).unwrap_or(u64::MAX);
            let worked = Duration::from_millis(held.stored.worked_ms);
            let limit = held.run.workflow().limits.time;
            limit.filter(|limit| worked >= *limit)
        };
        if let Some(limit) = over {
            let reason = format!("it has reached its limit of {}", time_taken(limit));
            let paused = live.change(|run| Ok::<_, String>(run.pause(State::Limited, &reason)));
            paused.ok();
        }
    }
}

#[async_trait]
impl HostedWork for Hosted {
    async fn stop(&self, why: JobStop) {
        match why {
            JobStop::SessionEnded => self.0.let_go("the session ended").await,
            JobStop::Exiting => self.0.let_go(store::EXITED).await,
            JobStop::ByOwner => self.0.stop_for_owner().await,
            _ => self.0.stop("it was stopped").await,
        }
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
pub(crate) fn of(
    session: &(impl servo_agent_plugin_sdk::SessionRef + ?Sized),
) -> Option<Arc<Live>> {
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

/// `line`, with the script in `folder` that it begins with, if it begins with one.
pub(crate) fn script_line(line: &str, folder: &Path) -> String {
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
