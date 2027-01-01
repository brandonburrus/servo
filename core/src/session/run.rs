//! A run that goes on whether or not anybody watches it, and what it holds its session to.
//!
//! What such a run was started with is in the log, so a session whose process died is held
//! to it again, and so is its end, so that whoever waits for it needs nothing else.

use serde_json::{Map, Value};
use servo_agent_plugin_sdk::{
    ApprovalPolicy, CommandSpec, Event, ModelRef, OnAsk, RunTerms, SpendCap,
};
use tokio::time::Instant;

use super::owner::Waited;
use super::*;
use crate::attention::duration;
use crate::clock::{millis_of, now_ms};
use crate::tree::Tree;

/// Says whether an answer fits the schema of its run. The second argument is why the reply
/// is not a whole answer, when it is not.
pub type AnswerCheck = Arc<dyn Fn(&LastReply, Option<&str>) -> AnswerResult + Send + Sync>;

/// How a run that begins in an open session answers in a schema, for the model that the
/// session is on: the `response_format` of its requests, and the check of its answer.
pub type AnswerForm =
    Arc<dyn Fn(&ModelRef, &Map<String, Value>) -> Result<(Value, AnswerCheck)> + Send + Sync>;

/// Takes back what the run said about approvals, and returns who answers them from then on.
type Released = Box<dyn FnOnce() -> ApprovalReport + Send + Sync>;

/// A run for a session to hold to.
pub struct HeldRun {
    terms: RunTerms,
    /// When it began, for one that the log of its session has.
    began_ms: Option<u64>,
    check: Option<AnswerCheck>,
    released: Option<Released>,
    /// Whether the log leaves out that it approves what is asked.
    approving_while_open: bool,
}

impl fmt::Debug for HeldRun {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HeldRun")
            .field("terms", &self.terms)
            .field("began_ms", &self.began_ms)
            .finish_non_exhaustive()
    }
}

impl HeldRun {
    /// A run that begins now.
    #[must_use]
    pub fn new(terms: RunTerms) -> Self {
        Self {
            terms,
            began_ms: None,
            check: None,
            released: None,
            approving_while_open: false,
        }
    }

    /// The run that `events` say began and has not ended.
    ///
    /// One that a fork copied is of the session it was copied from.
    #[must_use]
    pub fn left_open(events: &[Event]) -> Option<Self> {
        let mut copied_through = 0;
        let mut open = None;
        for event in events {
            match &event.payload {
                EventPayload::SessionCreated { forked_from, .. } => {
                    copied_through = forked_from.as_ref().map_or(0, |from| from.seq);
                }
                _ if event.seq().is_some_and(|seq| seq <= copied_through) => {}
                EventPayload::RunStarted { terms } => {
                    let mut run = Self::new(terms.clone());
                    run.began_ms = Some(event.ts().and_then(millis_of).unwrap_or_default());
                    open = Some(run);
                }
                EventPayload::RunEnded { .. } => open = None,
                _ => {}
            }
        }
        open
    }

    #[must_use]
    pub fn terms(&self) -> &RunTerms {
        &self.terms
    }

    /// The same terms, for whoever opens the session with some of its own.
    pub fn terms_mut(&mut self) -> &mut RunTerms {
        &mut self.terms
    }

    /// Have `tree` hold `session` and everything below it to the run's spend limits.
    ///
    /// Before the log of the session is counted, because what it has since the run began
    /// is part of what the run spent.
    pub fn limit(&self, tree: &Tree, session: &SessionId) {
        let cap = self.terms.limits.into();
        match self.began_ms {
            Some(began) => tree.limit_run_since(session, cap, began),
            None => tree.limit_run(session, cap),
        }
    }

    /// The same run, whose answer `check` looks at.
    #[must_use]
    pub fn checked_by(mut self, check: AnswerCheck) -> Self {
        self.check = Some(check);
        self
    }

    /// The same run, which approves what is asked only in this process, because it is held to
    /// something that its terms do not say. A session opened again after a crash would
    /// otherwise approve what that kept from happening.
    #[must_use]
    pub fn approving_while_open(mut self) -> Self {
        self.approving_while_open = true;
        self
    }

    /// The terms as the log has them.
    fn recorded(&self) -> RunTerms {
        let mut terms = self.terms.clone();
        if self.approving_while_open {
            terms.approve = terms
                .approve
                .filter(|approve| *approve == ApprovalPolicy::Never);
        }
        terms
    }

    /// The same run, with `released` called as it ends to say who answers approvals then.
    #[must_use]
    pub fn released_by(
        mut self,
        released: impl FnOnce() -> ApprovalReport + Send + Sync + 'static,
    ) -> Self {
        self.released = Some(Box::new(released));
        self
    }
}

/// Whether a run is at work here that has not ended, for whoever asks how the session
/// stands while a turn holds it.
#[derive(Clone, Debug, Default)]
pub(crate) struct RunAtWork(Arc<AtomicBool>);

impl RunAtWork {
    pub(crate) fn get(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    pub(super) fn set(&self, at_work: bool) {
        self.0.store(at_work, Ordering::SeqCst);
    }
}

/// How the last turn of a run went.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Went {
    reason: TurnReason,
    stopped_by: Option<StoppedBy>,
}

/// How long a run may take.
#[derive(Clone, Debug)]
pub(crate) struct RunTime {
    deadline: Option<Instant>,
    /// When its time to work is up if no question waits from now on, and how long questions
    /// had waited when that was set.
    active: Option<(Instant, Duration)>,
    waited: Arc<Waited>,
}

impl RunTime {
    /// Wait until it is up, which it never is for a run that has all the time it wants.
    pub(crate) async fn up(&self) {
        let deadline = async {
            match self.deadline {
                Some(deadline) => tokio::time::sleep_until(deadline).await,
                None => std::future::pending().await,
            }
        };
        let active = async {
            match self.active {
                Some((at, before)) => self.waited.passed(at, before).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            () = deadline => {}
            () = active => {}
        }
    }
}

/// The run a session is held to.
pub(super) struct Run {
    held: HeldRun,
    time: RunTime,
    /// Its last turn, and how that went once it is over.
    turn: Option<TurnId>,
    /// Whether the next message is the task of an automation.
    awaits_task: bool,
    went: Option<Went>,
    /// The jobs that ran before it, for one that began in a session that goes on. What it
    /// started itself ends with it.
    others: Option<BTreeSet<String>>,
    /// Whether it was interrupted before its first turn.
    is_unwanted: bool,
}

/// What tells the model of `lent`, the commands that its prompt doesn't name.
fn lent_note(lent: &[CommandSpec]) -> Option<String> {
    if lent.is_empty() {
        return None;
    }
    let mut note = "While the run of an automation is at work in this session, you also have \
                    these commands:"
        .to_owned();
    for spec in lent {
        note.push_str(&format!("\n- {}: {}", spec.name, spec.one_line_summary()));
    }
    Some(note)
}

impl Session {
    /// Hold this session, which goes on for something else, to a run that begins with the
    /// next message.
    ///
    /// [`Error::Busy`] says that something is at work here, which would be held to the terms
    /// too, or that a run is.
    pub(crate) fn begin_run(&mut self, terms: RunTerms) -> Result<()> {
        let agents = &self.place.agents;
        let unread = agents.has_unread() && !self.run_given_up;
        let wakes = self.shell.background();
        let wakes = wakes.is_some_and(|background| background.has_pending_wake());
        let at_work = wakes || unread || agents.live() > 0 || self.place.own.is_waiting();
        if self.run.is_some() || at_work {
            return Err(Error::Busy(
                "the session is at work, so no run can begin in it".to_owned(),
            ));
        }
        let answers = self.answers_in(&terms)?;
        self.permissions.check_run(terms.permissions)?;
        self.place
            .tree
            .limit_next_run(&self.settings.session_id, terms.limits.into());
        self.run_limits = false;
        let jobs = self.shell.background();
        let jobs = jobs.map(|background| background.active_ids());
        let mut held = HeldRun::new(terms);
        if let Some((format, check)) = answers {
            held = held.checked_by(check);
            let params = &mut self.settings.params;
            params.insert("response_format".to_owned(), format);
        }
        self.hold_to(held)?;
        if let Some(run) = &mut self.run {
            run.others = Some(jobs.unwrap_or_default().into_iter().collect());
        }
        self.run_given_up = false;
        Ok(())
    }

    /// What a run with `terms` answers in, when that is a schema.
    fn answers_in(&self, terms: &RunTerms) -> Result<Option<(Value, AnswerCheck)>> {
        let Some(schema) = &terms.output_schema else {
            return Ok(None);
        };
        let form = self
            .answer_form
            .as_ref()
            .ok_or_else(|| Error::Invalid("this session cannot answer in a schema".to_owned()))?;
        let model = ModelRef::new(&self.settings.provider, &self.settings.model);
        form(&model, schema).map(Some)
    }

    /// Have runs that begin in this session answer in a schema by `form`.
    pub fn answer_with(&mut self, form: AnswerForm) {
        self.answer_form = Some(form);
    }

    /// Hold this session to `run` until it ends.
    ///
    /// One that begins now is recorded first. Its spend limits are not set here, see
    /// [`HeldRun::limit`].
    pub fn hold_to(&mut self, run: HeldRun) -> Result<()> {
        let begins = run.began_ms.is_none();
        if begins {
            self.ensure_created();
            self.emitter.commit(CommittedPayload::RunStarted {
                terms: run.recorded(),
            });
            if let Some(failure) = self.emitter.failure() {
                return Err(crate::actor::unlogged(failure));
            }
        }
        let gone = run
            .began_ms
            .map_or(0, |began| now_ms().saturating_sub(began));
        let waited = self.approvals.waited();
        let time = RunTime {
            deadline: run
                .terms
                .max_time_ms
                .map(|most| Instant::now() + Duration::from_millis(most.saturating_sub(gone))),
            // The log does not say how much of the time before a crash was work.
            active: run.terms.max_active_ms.map(|most| {
                (
                    Instant::now() + Duration::from_millis(most),
                    waited.so_far(),
                )
            }),
            waited,
        };
        self.approvals.hold_to(&run.terms);
        self.permissions.hold_run(&run.terms, begins);
        self.place.set_automation(run.terms.automation.clone());
        let lent = self.lend_for_run();
        self.run_note = lent_note(&lent).filter(|_| begins);
        if run.terms.on_ask == Some(OnAsk::Fail) {
            self.permissions.end_run_on_ask();
        }
        self.run_at_work.set(begins);
        self.run = Some(Run {
            awaits_task: begins && run.terms.automation.is_some(),
            held: run,
            time,
            turn: None,
            went: None,
            others: None,
            is_unwanted: false,
        });
        self.settle_network();
        Ok(())
    }

    /// Have the commands that only the run of an automation has, when it is one's, and give
    /// back those that the session is without otherwise.
    fn lend_for_run(&self) -> Vec<CommandSpec> {
        match (&self.settings.dispatcher, self.place.automation()) {
            (Some(dispatcher), Some(_)) => dispatcher.lend(),
            _ => Vec::new(),
        }
    }

    /// Says whether a run is at work, for whoever has no way into the session.
    pub(crate) fn run_at_work(&self) -> RunAtWork {
        self.run_at_work.clone()
    }

    /// The time that the run has.
    pub(crate) fn run_time(&self) -> Option<RunTime> {
        self.run.as_ref().map(|run| run.time.clone())
    }

    /// `turn` starts, which is the run's while there is one. A `person` who says something
    /// after it gets a session without its limits.
    pub(crate) fn run_goes_on(&mut self, turn: &TurnId, person: bool) {
        self.run_given_up &= !person;
        if let Some(run) = &mut self.run {
            run.turn = Some(turn.clone());
            run.went = None;
            self.run_at_work.set(true);
        } else if person {
            self.lift_run_limits();
        }
    }

    /// The turn that started last is over. Say whether it ended the run.
    pub(crate) fn run_turn_over(
        &mut self,
        reason: TurnReason,
        stopped_by: Option<&StoppedBy>,
        failed: bool,
    ) -> bool {
        let Some(run) = &mut self.run else {
            return false;
        };
        let went = Went {
            reason,
            stopped_by: stopped_by.cloned(),
        };
        let unanswered = stopped_by
            .and_then(|by| by.kind.as_ref())
            .is_some_and(|kind| kind.as_str() == StopKind::PERMISSION);
        if failed || unanswered {
            self.end_run(went);
            return true;
        }
        run.went = Some(went);
        false
    }

    /// Nothing is at work any more, which ends the run if it has had a turn.
    pub(crate) fn run_is_quiet(&mut self) {
        if let Some(went) = self.run.as_mut().and_then(|run| run.went.take()) {
            self.end_run(went);
        }
        if self.run.is_none() {
            self.lift_run_limits();
        }
    }

    /// Whoever began the run in this session wants no more of it. What it started is stopped,
    /// also where no turn is left to stop.
    ///
    /// While the message that began it still waits for its turn, that turn ends it, so that it
    /// is not left to run on its own.
    pub(crate) fn run_interrupted(&mut self) {
        let Some(run) = self.run.as_mut().filter(|run| run.others.is_some()) else {
            return;
        };
        if run.turn.is_none() {
            run.is_unwanted = true;
            return;
        }
        self.end_run(Went {
            reason: TurnReason::Interrupted,
            stopped_by: None,
        });
        self.run_given_up = true;
    }

    /// Whether the run was interrupted before its first turn, which has just begun.
    pub(crate) fn run_is_unwanted(&self) -> bool {
        self.run.as_ref().is_some_and(|run| run.is_unwanted)
    }

    /// Whether the last run was given up, and nobody said anything since. What it started has
    /// no turn any more: a report of an agent waits for the next message.
    pub(crate) fn run_was_given_up(&self) -> bool {
        self.run_given_up
    }

    /// The time of the run is up. What it started is stopped, because no limit holds that.
    pub(crate) fn run_out_of_time(&mut self) {
        let Some(run) = &mut self.run else {
            return;
        };
        let terms = &run.held.terms;
        let most = terms
            .max_time_ms
            .into_iter()
            .chain(terms.max_active_ms)
            .min()
            .unwrap_or_default();
        let went = Went {
            reason: TurnReason::Stopped,
            stopped_by: Some(out_of_time(most)),
        };
        self.place.agents.ask_all_to_stop(StopAgents::Owner);
        let others = run.others.take();
        self.stop_jobs(others.as_ref(), "the time of the run is up");
        self.end_run(went);
    }

    /// Stop the jobs of a session that goes on, without a turn to tell the model of it. Those
    /// among `others` go on too. `why` starts what is said of one that cannot be stopped.
    fn stop_jobs(&self, others: Option<&BTreeSet<String>>, why: &'static str) {
        let Some(background) = self.shell.background() else {
            return;
        };
        let jobs = others.map(|others| {
            let mut jobs = background.active_ids();
            jobs.retain(|job| !others.contains(job));
            jobs
        });
        background.call_off_wakes();
        let emitter = self.emitter.clone();
        // A job is given time to end by itself, which nobody has to wait for.
        tokio::spawn(async move {
            let stopped = match jobs {
                None => background.stop_all().await,
                Some(jobs) => {
                    let each = jobs.iter().map(|job| background.kill(job));
                    let each = futures::future::join_all(each).await;
                    each.into_iter().try_for_each(|one| one.map(drop))
                }
            };
            if let Err(error) = stopped {
                emitter.commit(CommittedPayload::Warning {
                    code: "background_jobs".to_owned(),
                    message: format!("{why}, but {error}"),
                    hint: Some("stop the jobs that /jobs still lists yourself".to_owned()),
                });
            }
        });
    }

    /// The session ends with `reason`, and so does a run that is still at work. `quiet` is
    /// whether nothing was left of it to do.
    ///
    /// One that nobody went on with here stays open: its session can be opened again.
    pub(crate) fn run_ends_with_session(&mut self, reason: EndReason, quiet: bool) {
        if !self.run_at_work.get() {
            return;
        }
        let Some(run) = &mut self.run else {
            return;
        };
        let went = run.went.take().filter(|_| quiet).unwrap_or(Went {
            reason: match reason {
                EndReason::Error => TurnReason::Error,
                _ => TurnReason::Interrupted,
            },
            stopped_by: None,
        });
        self.end_run(went);
    }

    /// Record that the run went like `went`, and be an ordinary session from here on.
    ///
    /// Its spend limits stay, and its commands stay offline, until nothing it started is at
    /// work or a person says something: what goes on after a failure must not have what the
    /// run could not.
    fn end_run(&mut self, went: Went) {
        let Some(run) = self.run.take() else {
            return;
        };
        if let Some(others) = &run.others {
            self.place.agents.ask_all_to_stop(StopAgents::Owner);
            self.stop_jobs(Some(others), "the run is over");
        }
        let HeldRun {
            terms,
            check,
            released,
            ..
        } = run.held;
        let result = check
            .filter(|_| went.reason == TurnReason::Completed)
            .map(|check| check(&self.last_reply().unwrap_or_default(), self.cut_short()));
        self.permissions.release_run();
        self.place.set_automation(None);
        if let Some(dispatcher) = &self.settings.dispatcher {
            dispatcher.end_loan();
        }
        self.approvals.hold_to(&RunTerms::default());
        if let Some(released) = released {
            self.approvals.set_report(released());
        }
        // Whoever reads that the run is over finds a session that nothing of it holds any more.
        self.emitter.commit(CommittedPayload::RunEnded {
            turn_id: run.turn,
            reason: went.reason,
            stopped_by: went.stopped_by,
            result,
        });
        if terms.output_schema.is_some() {
            self.settings.params.remove("response_format");
            self.publish_aside();
        }
        self.run_limits = !terms.limits.is_empty() || terms.offline;
        self.run_at_work.set(false);
    }

    /// Whether the message that is read now is the task of an automation, which only the first
    /// one of its run is.
    pub(crate) fn takes_task(&mut self) -> bool {
        let run = self.run.as_mut();
        run.is_some_and(|run| std::mem::take(&mut run.awaits_task))
    }

    /// Whether limits of a run that is over still hold.
    pub(crate) fn run_limits_stay(&self) -> bool {
        self.run_limits
    }

    fn lift_run_limits(&mut self) {
        if std::mem::take(&mut self.run_limits) {
            self.place
                .tree
                .limit_run(&self.settings.session_id, SpendCap::default());
            self.settle_network();
        }
    }

    /// Have the commands reach the network again, unless a run or another session that wrote
    /// still keeps them from it.
    pub(crate) fn settle_network(&self) {
        let by_run = self.run.as_ref().map(|run| run.held.terms.offline);
        self.permissions
            .settle_offline(&self.place.offline, |before| {
                by_run.unwrap_or(self.run_limits && before)
            });
    }

    /// Why the last reply is not a whole answer. Its text can still be valid JSON, as `12`
    /// is of `123`.
    fn cut_short(&self) -> Option<&'static str> {
        if self.turn.last_reply_refused {
            Some("the model, or the endpoint's content filter, refused to answer")
        } else if self.turn.last_reply_truncated {
            Some("the answer was cut off at the output token limit")
        } else {
            None
        }
    }
}

/// What stops a run whose time is up.
fn out_of_time(most_ms: u64) -> StoppedBy {
    let mut stopped_by = StoppedBy::new(
        RUN_ID.to_owned(),
        format!(
            "time limit reached: {}, the limit on this run",
            duration(most_ms)
        ),
    );
    stopped_by.kind = Some(StopKind::new(StopKind::LIMIT));
    stopped_by.hint = Some("send a message to go on".to_owned());
    stopped_by
}

/// Who stopped a turn when the run itself did.
const RUN_ID: &str = "core.run";

#[cfg(test)]
mod tests;
