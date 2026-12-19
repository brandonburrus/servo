//! The handle a frontend drives a session with, and the task that owns it.
//!
//! A [`Session`] is `&mut` to send a turn, which is exactly what a surface must
//! not be: it sends from a callback, cancels from another, and reads the log while
//! a turn runs. So the session is owned by one task, and every frontend call is a
//! message to it. The task runs one turn at a time and answers what it can while
//! that turn runs: an interrupt cancels it, a send queues behind it, a snapshot
//! comes from the events already written, and a model switch waits for it to end.
//!
//! Nothing here runs a loop of its own. The actor is a mailbox in front of
//! [`Session::send_as`], which is the same loop the headless surface drives.

use std::collections::VecDeque;
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use servo_agent_sdk::{
    BackgroundProcesses, BackgroundWakeEvent, CallId, ChildSpec, Delivery, EndReason, Error,
    EventStream, ModelInfo, QuestionId, QuestionReply, ReasoningInfo, Result, SessionHandle,
    Spawned, TurnOutcome, WakeTrigger,
};
use servo_agent_sdk::{SessionId, SessionSnapshot, TurnId, TurnReason};
use tokio::sync::{Notify, mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use servo_agent_sdk::{ApprovalDecision, ApprovalId, ApprovalReport};

use crate::aside::AsideSeed;
use crate::background::wake_prompt;
use crate::child::{Children, answer_since, answered, end_reason};
use crate::events::{Fanout, SinkError};
use crate::fold::fold;
use crate::session::Approvals;
use crate::session::{Ids, Session};
use crate::steer::Steering;

/// What a frontend asks the task that owns the session.
enum Call {
    /// A turn, named before it runs so the caller can report it.
    Send {
        input: String,
        reply: oneshot::Sender<Result<TurnId>>,
    },
    /// Input for the turn that is running, or a turn of its own when none can read it.
    Steer {
        input: String,
        reply: oneshot::Sender<Result<Delivery>>,
    },
    /// A turn whose answer the caller wants, rather than its name.
    Ask {
        task: String,
        reply: oneshot::Sender<Result<String>>,
    },
    /// Cancel the turn that is running, if one is.
    Interrupt { reply: oneshot::Sender<Result<()>> },
    /// Ask another model, from the end of the turn that is running.
    SetModel {
        spec: String,
        reply: oneshot::Sender<Result<ModelInfo>>,
    },
    /// Rebuild config, plugins, and wiring; refused while a turn runs.
    Reload {
        reply: oneshot::Sender<Result<servo_agent_sdk::ReloadReport>>,
    },
    /// Change the reasoning effort the next turns ask for.
    SetReasoning {
        effort: Option<String>,
        reply: oneshot::Sender<Result<ReasoningInfo>>,
    },
    /// A turn the session woke itself for after a background job settled.
    Wake { input: String, trigger: WakeTrigger },
    /// A command for the person, run outside any turn and named once it started.
    Shell {
        command: String,
        reply: oneshot::Sender<Result<CallId>>,
    },
    /// End the session, and stop driving it.
    End {
        reason: EndReason,
        reply: oneshot::Sender<Result<()>>,
    },
}

/// The way the manager ends a session it opened.
///
/// Kept apart from the handle because ending a session is the manager's to do:
/// a frontend shows a session, it does not decide when the conversation is over.
///
/// It holds the mailbox weakly, because a manager keeps the closer for as long
/// as it keeps the session: a strong sender here would outlive every driving
/// handle, and the task would never learn that the last one went — the turn
/// would run on and the directory would stay locked for the manager's lifetime.
#[derive(Clone)]
pub struct Closer {
    calls: mpsc::WeakUnboundedSender<Call>,
}

impl fmt::Debug for Closer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Closer")
            .field(
                "open",
                &self.calls.upgrade().is_some_and(|calls| !calls.is_closed()),
            )
            .finish()
    }
}

impl Closer {
    /// End the session with `reason` and wait for its `session.end` hooks.
    pub async fn close(&self, reason: EndReason) -> Result<()> {
        let (reply, answer) = oneshot::channel();
        let Some(calls) = self.calls.upgrade() else {
            return Err(Error::Other("the session is no longer running".to_owned()));
        };
        if calls.send(Call::End { reason, reply }).is_err() {
            return Err(Error::Other("the session is no longer running".to_owned()));
        }
        answer
            .await
            .map_err(|_| Error::Other("the session is no longer running".to_owned()))?
    }
}

/// A session that was opened and is now driven by its own task.
#[derive(Debug)]
pub struct Started {
    /// The handle a frontend drives it with.
    pub session: Arc<dyn SessionHandle>,
    /// The way its manager ends it.
    pub closer: Closer,
}

/// Hand a settled-job event to an idle session as a developer turn.
///
/// The idle count is taken before the mailbox send so a frontend waiting on the
/// session is not told it went idle while the wake is still on its way.
fn deliver_wake(calls: &mpsc::WeakUnboundedSender<Call>, idle: &Idle, event: &BackgroundWakeEvent) {
    if !idle.begin_if_open() {
        return;
    }
    let input = wake_prompt(event);
    let delivered = calls.upgrade().is_some_and(|calls| {
        calls
            .send(Call::Wake {
                input,
                trigger: event.trigger(),
            })
            .is_ok()
    });
    if !delivered {
        idle.finish(None);
    }
}

/// Open `session` into a task of its own, and hand back the handle that drives it.
///
/// `hosted` is the same session as a command running inside it sees it, which can
/// start children but cannot drive, and `children` is the process's registry so a
/// shutdown ends them. The task ends the session when every handle on it is gone,
/// which is the `session.end` hook's only chance.
#[must_use]
pub fn start(
    session: Session,
    hosted: Arc<dyn SessionHandle>,
    children: Children,
    fanout: Arc<Fanout>,
) -> Started {
    let ids = session.ids();
    let approvals = session.approvals();
    let aside = session.aside_seed();
    let (calls, mailbox) = mpsc::unbounded_channel();
    let idle = Arc::new(Idle::default());
    if let Some(background) = session.background() {
        let calls = calls.downgrade();
        let idle = Arc::clone(&idle);
        background.set_wake_listener(Some(Arc::new(move |event| {
            deliver_wake(&calls, &idle, &event);
        })));
    }
    // On the session's own runtime even when a child is being built from a
    // command, which runs on the invocation runtime: the driver of that child is
    // the session, so it is supervised where the parent's close and the watcher
    // that answers ctrl-c are polled rather than beside them.
    children.spawn_driver(drive(
        session,
        ids,
        children.clone(),
        mailbox,
        Arc::clone(&idle),
        Arc::clone(&fanout),
    ));
    let closer = Closer {
        calls: calls.downgrade(),
    };
    Started {
        session: Arc::new(Driven {
            approvals,
            aside,
            hosted,
            calls,
            fanout,
            idle,
        }),
        closer,
    }
}

/// A session driven by a task, as the frontend sees it.
struct Driven {
    /// Answered here rather than through the mailbox: the turn that asked is
    /// the one holding the session.
    approvals: Arc<Approvals>,
    /// What a copy of the session is built from, read here for the same reason.
    aside: AsideSeed,
    /// The same session seen by a command running inside it, which can start
    /// children but cannot drive.
    hosted: Arc<dyn SessionHandle>,
    calls: mpsc::UnboundedSender<Call>,
    fanout: Arc<Fanout>,
    idle: Arc<Idle>,
}

impl fmt::Debug for Driven {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Driven")
            .field("id", &self.hosted.id())
            .field("busy", &self.idle.busy())
            .finish_non_exhaustive()
    }
}

#[async_trait]
impl SessionHandle for Driven {
    fn id(&self) -> SessionId {
        self.hosted.id()
    }

    fn depth(&self) -> u8 {
        self.hosted.depth()
    }

    fn model(&self) -> String {
        // The hosted handle shares the session's selector, so a switch reaches
        // this without the mailbox: a frontend asks the model before a turn, and
        // a question that waited behind a running turn would answer too late.
        self.hosted.model()
    }

    fn cwd(&self) -> Option<std::path::PathBuf> {
        self.hosted.cwd()
    }

    fn dir(&self) -> Option<std::path::PathBuf> {
        self.hosted.dir()
    }

    fn hooks_active(&self, plugin: &str) -> bool {
        self.hosted.hooks_active(plugin)
    }

    async fn fire_hook(
        &self,
        payload: servo_agent_sdk::HookPayload,
    ) -> servo_agent_sdk::HookOutcome {
        self.hosted.fire_hook(payload).await
    }

    async fn elicit(
        &self,
        request: servo_agent_sdk::ElicitationRequest,
    ) -> servo_agent_sdk::ElicitationOutcome {
        self.hosted.elicit(request).await
    }

    fn sandbox(&self) -> Option<servo_agent_sdk::SandboxPosture> {
        self.hosted.sandbox()
    }

    fn background(&self) -> Option<Arc<dyn servo_agent_sdk::BackgroundProcesses>> {
        self.hosted.background()
    }

    fn redact_text(&self, text: &str) -> String {
        self.hosted.redact_text(text)
    }

    fn reasoning(&self) -> ReasoningInfo {
        self.hosted.reasoning()
    }

    fn approval_report(&self) -> Option<ApprovalReport> {
        Some(self.approvals.report())
    }

    async fn resolve_approval(
        &self,
        approval_id: &ApprovalId,
        decision: ApprovalDecision,
    ) -> Result<()> {
        self.approvals.resolve_approval(approval_id, decision)
    }

    async fn resolve_question(&self, question_id: &QuestionId, reply: QuestionReply) -> Result<()> {
        self.approvals.resolve_question(question_id, reply)
    }

    async fn spawn(&self, spec: ChildSpec) -> Result<Spawned> {
        self.hosted.spawn(spec).await
    }

    async fn ask(&self, task: &str) -> Result<String> {
        // Through the mailbox like a send: the session the handle was built with is
        // the one seen by a command running inside it, and that one can never ask.
        // Refused before the turn is counted, for the same reason a send is.
        reached_itself(&self.hosted.id())?;
        self.idle.begin();
        let (reply, answer) = oneshot::channel();
        if self
            .calls
            .send(Call::Ask {
                task: task.to_owned(),
                reply,
            })
            .is_err()
        {
            self.idle.finish(None);
            return Err(gone(&"the session"));
        }
        match answer.await {
            Ok(answered) => answered,
            Err(_) => {
                self.idle.finish(None);
                Err(gone(&"the session"))
            }
        }
    }

    async fn send(&self, input: &str) -> Result<TurnId> {
        // Refused before the turn is counted: a command that reaches back for the
        // session it runs inside would otherwise queue a second turn behind the
        // one waiting for it, and leave the count saying a turn it never started.
        reached_itself(&self.hosted.id())?;
        // Counted before the message is sent: a frontend that sends twice and then
        // waits for idle is waiting for both turns, not just the one that started.
        self.idle.begin();
        let (reply, answer) = oneshot::channel();
        if self
            .calls
            .send(Call::Send {
                input: input.to_owned(),
                reply,
            })
            .is_err()
        {
            self.idle.finish(None);
            return Err(gone(&"the session"));
        }
        match answer.await {
            Ok(answered) => answered,
            Err(_) => {
                self.idle.finish(None);
                Err(gone(&"the session"))
            }
        }
    }

    async fn steer(&self, input: &str) -> Result<Delivery> {
        // Refused and counted for the reasons a send is. The count is released
        // again by the task that owns the session when the input is steered, because
        // the turn it joins is already holding the one that keeps the session busy.
        reached_itself(&self.hosted.id())?;
        self.idle.begin();
        let (reply, answer) = oneshot::channel();
        if self
            .calls
            .send(Call::Steer {
                input: input.to_owned(),
                reply,
            })
            .is_err()
        {
            self.idle.finish(None);
            return Err(gone(&"the session"));
        }
        match answer.await {
            Ok(answered) => answered,
            Err(_) => {
                self.idle.finish(None);
                Err(gone(&"the session"))
            }
        }
    }

    async fn subscribe(&self, since: Option<u64>) -> Result<EventStream> {
        Ok(self.fanout.subscribe(since))
    }

    // Through the hosted handle, not the mailbox: the session's task owns the
    // transcript while a turn runs, and the context a command reads is what the
    // session published for exactly that reason. A frontend asking while idle
    // reads the same cell, and an edit is a record in the log either way.
    async fn context(&self) -> Result<servo_agent_sdk::ContextInfo> {
        self.hosted.context().await
    }

    async fn edit_context(&self, edit: servo_agent_sdk::ContextEdit) -> Result<()> {
        self.hosted.edit_context(edit).await
    }

    // The same published cell as the context: what the next request carries is
    // read, not asked for, so it answers while a turn runs.
    async fn system_prompt(&self) -> Result<servo_agent_sdk::PromptReport> {
        self.hosted.system_prompt().await
    }

    // From the committed events the fanout keeps and the log on disk, never from the
    // session the turn that is running owns, so it answers while a turn runs.
    async fn inspect(&self) -> Result<servo_agent_sdk::Inspection> {
        Ok(crate::inspect::inspect_fanout(&self.fanout).await)
    }

    // The same hosted handle: a name is a record in the log, not a call the turn
    // that is running has to answer.
    async fn rename(&self, title: &str) -> Result<()> {
        self.hosted.rename(title).await
    }

    async fn context_text(&self, ids: &[servo_agent_sdk::MsgId]) -> Result<String> {
        self.hosted.context_text(ids).await
    }

    async fn snapshot(&self) -> Result<SessionSnapshot> {
        // From the events already written rather than from the session itself,
        // which the turn that is running owns for as long as it runs.
        Ok(fold(self.fanout.committed()))
    }

    async fn interrupt(&self) -> Result<()> {
        // Refused like a send: a command that reaches back for the session it runs
        // inside would cancel the very turn waiting for it.
        reached_itself(&self.hosted.id())?;
        let (reply, answer) = oneshot::channel();
        if self.calls.send(Call::Interrupt { reply }).is_err() {
            return Err(gone(&"the session"));
        }
        answer.await.map_err(|_| gone(&"the session"))?
    }

    async fn wait_idle(&self) -> Result<TurnOutcome> {
        reached_itself(&self.hosted.id())?;
        self.idle.wait(&self.hosted.id()).await
    }

    async fn set_model(&self, spec: &str) -> Result<ModelInfo> {
        reached_itself(&self.hosted.id())?;
        let (reply, answer) = oneshot::channel();
        if self
            .calls
            .send(Call::SetModel {
                spec: spec.to_owned(),
                reply,
            })
            .is_err()
        {
            return Err(gone(&"the session"));
        }
        answer.await.map_err(|_| gone(&"the session"))?
    }

    async fn reload(&self) -> Result<servo_agent_sdk::ReloadReport> {
        reached_itself(&self.hosted.id())?;
        if self.idle.busy() > 0 {
            return Err(Error::Invalid(
                "the session is busy; wait for the current turn to finish, then reload".to_owned(),
            ));
        }
        let (reply, answer) = oneshot::channel();
        if self.calls.send(Call::Reload { reply }).is_err() {
            return Err(gone(&"the session"));
        }
        answer.await.map_err(|_| gone(&"the session"))?
    }

    async fn set_reasoning(&self, effort: Option<&str>) -> Result<ReasoningInfo> {
        reached_itself(&self.hosted.id())?;
        let (reply, answer) = oneshot::channel();
        if self
            .calls
            .send(Call::SetReasoning {
                effort: effort.map(ToOwned::to_owned),
                reply,
            })
            .is_err()
        {
            return Err(gone(&"the session"));
        }
        answer.await.map_err(|_| gone(&"the session"))?
    }

    async fn run_shell(&self, command: &str) -> Result<CallId> {
        // Refused like a send: a command the model started that reached back for
        // the session it runs inside would wait for the turn that is waiting for it.
        reached_itself(&self.hosted.id())?;
        if command.trim().is_empty() {
            return Err(Error::Invalid("there is no command to run".to_owned()));
        }
        let (reply, answer) = oneshot::channel();
        if self
            .calls
            .send(Call::Shell {
                command: command.to_owned(),
                reply,
            })
            .is_err()
        {
            return Err(gone(&"the session"));
        }
        answer.await.map_err(|_| gone(&"the session"))?
    }

    // From the events already committed and what the session published, not from
    // the mailbox: the session belongs to the turn that is running, and a copy is
    // owed to a person who asked while it ran.
    async fn ephemeral_fork(&self) -> Result<Arc<dyn SessionHandle>> {
        // A handle outlives a close, and what the session published outlives it
        // too: without this a closed session could still be asked things.
        if self.idle.ended() {
            return Err(gone(&self.hosted.id()));
        }
        self.aside.fork(&self.fanout.committed())
    }
}

/// Refuse a call that would wait for the turn the caller is running.
///
/// A command that reaches back through a handle for the session it runs inside
/// waits for the turn that is waiting for it: the turn cannot end until the
/// command returns, and the command does not return until the turn ends. The
/// switch is deferred until the turn is over, so it is the same wait.
fn reached_itself(hosted: &SessionId) -> Result<()> {
    let executing = crate::child::EXECUTING.try_with(|executing| executing == hosted) == Ok(true);
    if executing {
        return Err(Error::Reentrant(format!(
            "session {hosted} is running the command that asked"
        )));
    }
    Ok(())
}

fn gone(what: &impl fmt::Display) -> Error {
    Error::Other(format!("{what} is no longer running"))
}

/// A turn waiting for the one before it.
///
/// The id was handed back when the turn was queued, so a frontend that sends
/// while another turn runs is not held until its own turn starts.
struct Pending {
    turn: TurnId,
    input: String,
    source: TurnSource,
    /// The caller waiting for this turn's answer, when it asked rather than sent.
    answer: Option<oneshot::Sender<Result<String>>>,
}

/// Who supplied the input a queued turn will run.
///
/// A person's input opens a user message. A wake the harness scheduled names
/// settled background jobs, so it is a developer message: the model reads it,
/// but hooks and title derivation do not mistake it for someone typing.
#[derive(Clone)]
enum TurnSource {
    User,
    Developer { trigger: Option<WakeTrigger> },
}

/// Queue a turn and hand its id back at once.
fn enqueue(
    input: String,
    ids: &Ids,
    queue: &mut VecDeque<Pending>,
    reply: oneshot::Sender<Result<TurnId>>,
) {
    let turn = queued(input, ids, queue, TurnSource::User);
    let _ = reply.send(Ok(turn));
}

/// Queue steered input as a turn of its own, because no running turn can read it:
/// the session is idle, or the turn has already decided its last reply.
fn enqueue_steered(
    input: String,
    ids: &Ids,
    queue: &mut VecDeque<Pending>,
    reply: oneshot::Sender<Result<Delivery>>,
) {
    let turn = queued(input, ids, queue, TurnSource::User);
    let _ = reply.send(Ok(Delivery::Queued(turn)));
}

/// Put `input` at the back of the queue and name the turn it will run as.
fn queued(input: String, ids: &Ids, queue: &mut VecDeque<Pending>, source: TurnSource) -> TurnId {
    let turn = TurnId::from(ids.next("turn"));
    queue.push_back(Pending {
        turn: turn.clone(),
        input,
        source,
        answer: None,
    });
    turn
}

/// Queue a turn the session woke itself for. Its idle count was taken before
/// the call was sent, so it is not taken again here.
fn enqueue_wake(input: String, trigger: WakeTrigger, ids: &Ids, queue: &mut VecDeque<Pending>) {
    let _ = queued(
        input,
        ids,
        queue,
        TurnSource::Developer {
            trigger: Some(trigger),
        },
    );
}

/// Queue a turn whose caller waits for the answer instead of the name.
fn enqueue_ask(
    task: String,
    ids: &Ids,
    queue: &mut VecDeque<Pending>,
    reply: oneshot::Sender<Result<String>>,
) {
    let turn = TurnId::from(ids.next("turn"));
    queue.push_back(Pending {
        turn,
        input: task,
        source: TurnSource::User,
        answer: Some(reply),
    });
}

/// Whether a frontend is waiting on the session being idle.
#[derive(Default)]
struct IdleState {
    /// Turns sent and not finished: one running, the rest queued behind it.
    busy: u32,
    /// The turn that ended last, which is what a waiting frontend is owed.
    last: Option<TurnOutcome>,
    /// The session has ended and will run no more turn.
    ended: bool,
}

#[derive(Default)]
struct Idle {
    state: Mutex<IdleState>,
    notify: Notify,
}

impl Idle {
    fn begin(&self) {
        self.state().busy += 1;
    }

    fn begin_if_open(&self) -> bool {
        let mut state = self.state();
        if state.ended {
            return false;
        }
        state.busy += 1;
        true
    }

    fn busy(&self) -> u32 {
        self.state().busy
    }

    fn ended(&self) -> bool {
        self.state().ended
    }

    /// Nothing more will run, so a waiter is told rather than given the turn
    /// that ended before it.
    fn end(&self) {
        self.state().ended = true;
        self.notify.notify_waiters();
    }

    fn finish(&self, outcome: Option<TurnOutcome>) {
        let idle = {
            let mut state = self.state();
            state.busy = state.busy.saturating_sub(1);
            if let Some(outcome) = outcome {
                state.last = Some(outcome);
            }
            state.busy == 0
        };
        if idle {
            self.notify.notify_waiters();
        }
    }

    async fn wait(&self, id: &SessionId) -> Result<TurnOutcome> {
        loop {
            // Enabled before the state is read: a turn that ends in between would
            // otherwise wake nobody and the wait would never see it end.
            let notified = self.notify.notified();
            futures::pin_mut!(notified);
            notified.as_mut().enable();
            {
                let state = self.state();
                if state.ended {
                    return Err(Error::Other(format!("{id} is no longer running")));
                }
                if state.busy == 0 {
                    return state.last.clone().ok_or_else(|| {
                        Error::Invalid(format!("session {id} has finished no turn to report"))
                    });
                }
            }
            notified.await;
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, IdleState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What a driver owes the session even when it never reaches its own ending.
///
/// A task that unwinds -- a provider that panics is the usual way -- drops its
/// mailbox, and a frontend still holding a handle would otherwise wait for an
/// idle that never comes and read a stream nobody closes. Dropping this is the
/// same last act as [`end`], and both are idempotent, so whichever runs first
/// the session ends once and the waiters hear it.
struct LastWords {
    idle: Arc<Idle>,
    fanout: Arc<Fanout>,
    background: Option<Arc<crate::Background>>,
}

impl Drop for LastWords {
    fn drop(&mut self) {
        if let Some(background) = &self.background {
            background.set_wake_listener(None);
        }
        self.idle.end();
        self.fanout.release();
    }
}

/// Take every turn the frontend sends, one at a time, until the session ends.
async fn drive(
    mut session: Session,
    ids: Ids,
    children: Children,
    mut calls: mpsc::UnboundedReceiver<Call>,
    idle: Arc<Idle>,
    fanout: Arc<Fanout>,
) {
    // Dropped however this task leaves: the body below catches an unwind, but the
    // teardown that follows it can unwind too, and a frontend still holding a
    // handle must not be left waiting on a session that will never end.
    let _last_words = LastWords {
        idle: Arc::clone(&idle),
        fanout: Arc::clone(&fanout),
        background: session.background(),
    };
    let mut queue: VecDeque<Pending> = VecDeque::new();
    let steering = session.steering();
    // The calls a running turn has to answer after it, held here rather than in
    // the turn: a turn that unwinds would take its own queue with it, and a close
    // waiting in it would be dropped before `end` could answer it. Its caller
    // would hear "no longer running" and go on as though the teardown it asked
    // for had already finished.
    let mut deferred: VecDeque<Call> = VecDeque::new();
    // A provider that panics -- or anything else on the way through a turn --
    // unwinds the body rather than returning from it, and an unwind would take
    // the task with it: the children it spawned would go on working and the
    // session's own hooks would never run. The unwind is caught so the ending
    // below runs either way, and it becomes the reason the session ended.
    let closed = {
        let mut mailbox = Mailbox {
            deferred: &mut deferred,
            calls: &mut calls,
        };
        let serving = turns(
            &mut session,
            &ids,
            &mut mailbox,
            &mut queue,
            &idle,
            &steering,
        );
        futures::pin_mut!(serving);
        futures::FutureExt::catch_unwind(std::panic::AssertUnwindSafe(serving))
            .await
            .ok()
    };
    let closing = match closed {
        Some(closing) => closing,
        None => {
            // The unwind happened inside a turn, which is the one thing that
            // knows which turn it was: finishing it here keeps the log's account
            // of why it ended -- a panic is not a person stopping the session --
            // and gives the calls it announced the results a resume would
            // otherwise have to invent.
            session.abandon_turn().await;
            Closing {
                reason: EndReason::Error,
                // The close that was waiting for the turn went with the unwind,
                // so it is answered from where it was kept instead: the frontend
                // that ended the session hears how the teardown went, and does
                // not go on to resume a log this session still holds.
                ack: owed(&mut deferred),
            }
        }
    };
    end(&fanout, session, closing, &children, &mut queue, &idle).await;
}

/// The close a turn was holding when it unwound, taken out of the queue it was
/// waiting in, along with everything else that was waiting with it.
///
/// The calls behind the close are waiting for a turn this session will not run,
/// so they are dropped here: their answers are the ones a turn that never ran
/// would have given them.
fn owed(deferred: &mut VecDeque<Call>) -> Option<oneshot::Sender<Result<()>>> {
    deferred.drain(..).find_map(|call| match call {
        Call::End { reply, .. } => Some(reply),
        _ => None,
    })
}

/// The calls a frontend has sent: those already held back for the turn in flight
/// to end, and those still in the mailbox. A deferred call keeps the order it
/// arrived in, so the two are read as the one stream they are.
struct Mailbox<'a> {
    deferred: &'a mut VecDeque<Call>,
    calls: &'a mut mpsc::UnboundedReceiver<Call>,
}

/// Run the turns until one of them ends the session, and report why it ended.
///
/// Every way out of the turn loop is this value: the teardown belongs to
/// [`drive`], which is the one place that can promise it runs even when the loop
/// itself unwinds.
async fn turns(
    session: &mut Session,
    ids: &Ids,
    mailbox: &mut Mailbox<'_>,
    queue: &mut VecDeque<Pending>,
    idle: &Idle,
    steering: &Steering,
) -> Closing {
    let mut last = TurnReason::Completed;
    loop {
        while queue.is_empty() {
            let Some(call) = mailbox.calls.recv().await else {
                // Every handle is gone: nothing is left to report an ending to.
                return Closing {
                    reason: end_reason(last),
                    ack: None,
                };
            };
            if let Some(closing) = serve_idle(call, session, ids, mailbox, queue, idle, steering)
                .await
                .ending(last)
            {
                return closing;
            }
        }
        // Idleness was counted when the turn was sent: this turn holds one count,
        // and finishing it releases it.
        let pending = queue.pop_front().expect("the queue is not empty");
        match run(session, pending, ids, mailbox, queue, idle, steering).await {
            Ran::Turn(reason) => {
                last = reason;
                // What is already waiting is answered before the turn that
                // queued behind this one, because a close does not queue: a
                // frontend that ended the session while this turn finished is
                // not asking to start another, and reading the queue first would
                // start one anyway.
                loop {
                    match mailbox.calls.try_recv() {
                        Ok(call) => {
                            if let Some(closing) =
                                serve_idle(call, session, ids, mailbox, queue, idle, steering)
                                    .await
                                    .ending(last)
                            {
                                return closing;
                            }
                        }
                        // Every handle went as this turn finished, so the turn a
                        // frontend queued behind it is one nobody will read: it is
                        // dropped with the session rather than started for no one.
                        Err(mpsc::error::TryRecvError::Disconnected) => {
                            return Closing {
                                reason: end_reason(last),
                                ack: None,
                            };
                        }
                        Err(mpsc::error::TryRecvError::Empty) => break,
                    }
                }
            }
            Ran::End(closing) => return closing,
            Ran::Gone(reason) => {
                // Every handle went while the turn ran, so there is no one to
                // report the ending to and nothing to run next. The reason is the
                // cancelled turn's own: `last` still holds the one before it.
                last = reason;
                return Closing {
                    reason: end_reason(last),
                    ack: None,
                };
            }
        }
    }
}

/// How a turn spent the calls that arrived while it ran.
enum Ran {
    /// It ended with its own reason, and the session is still open.
    Turn(TurnReason),
    /// A close arrived while it ran, so the session ends instead of running the
    /// turn that follows.
    End(Closing),
    /// Every handle was dropped while it ran: there is no one left to take the
    /// turn that follows, and no one to ask for the ending either. It carries the
    /// reason it ended on, which is the interrupted turn's and not the last one's.
    Gone(TurnReason),
}

/// Run one turn, serving the frontend's calls for as long as it takes.
// Each argument is a different handle the task shares with the frontend's calls
// (the ids, the queue, the idle count, the steering inbox); a bundle struct would
// only rename them at the one call site.
#[allow(clippy::too_many_arguments)]
async fn run(
    session: &mut Session,
    pending: Pending,
    ids: &Ids,
    mailbox: &mut Mailbox<'_>,
    queue: &mut VecDeque<Pending>,
    idle: &Idle,
    steering: &Steering,
) -> Ran {
    let Pending {
        turn,
        input,
        source,
        answer,
    } = pending;
    let cancel = CancellationToken::new();
    let cancel_source = session.cancel_source();
    cancel_source.store(0, std::sync::atomic::Ordering::Relaxed);
    let before = session.messages().len();
    // Open before the turn is first polled: a steer that is already in the mailbox
    // when this turn is picked up is answered by the select below, possibly ahead of
    // the turn's own first step, and an inbox not yet open would send it to the queue.
    steering.open(turn.clone());

    let mut left = false;
    let outcome = {
        let sending = async {
            match source {
                TurnSource::User => session.send_as(turn.clone(), &input, &cancel).await,
                TurnSource::Developer { trigger } => {
                    session
                        .send_developer_as(turn.clone(), &input, trigger, &cancel)
                        .await
                }
            }
        };
        futures::pin_mut!(sending);
        loop {
            if left {
                break sending.await;
            }
            tokio::select! {
                done = &mut sending => break done,
                call = mailbox.calls.recv() => match call {
                    Some(call) => {
                        // While this turn runs, only what needs nothing from the
                        // session is answered: the rest waits its end, because a
                        // model switch mid-turn would change the model under the
                        // request already sent.
                        if let Some(waiting) =
                            serve_while_running(
                                call,
                                &cancel,
                                &cancel_source,
                                ids,
                                queue,
                                steering,
                                idle,
                            )
                        {
                            mailbox.deferred.push_back(waiting);
                        }
                    }
                    // The last handle is gone, so nobody will read the answer
                    // or end the session: the turn is stopped rather than run to
                    // completion for no one.
                    None => {
                        left = true;
                        cancel_source.store(2, std::sync::atomic::Ordering::Relaxed);
                        cancel.cancel();
                    }
                },
            }
        }
    };
    // Input steered into this turn that it ended without reading, because it was
    // interrupted, failed, or stopped before its next round, is a turn of its own
    // now. It runs ahead of what queued behind this turn and in the order it was
    // typed, and it is counted before this turn's own count is released so that a
    // waiter is never told the session is idle between the two.
    for input in steering.close().into_iter().rev() {
        idle.begin();
        queue.push_front(Pending {
            turn: TurnId::from(ids.next("turn")),
            input,
            source: TurnSource::User,
            answer: None,
        });
    }
    let (reason, stopped_by) = match &outcome {
        Ok(ran) => (ran.reason, ran.stopped_by.clone()),
        Err(error) => {
            // A model failure is committed as `model.error` before it gets here,
            // but a turn can fail without one -- a reply whose raw bytes could not
            // be written, say -- and then nothing but an exit code would say what
            // went wrong. The warning goes to the log and to whoever is reading.
            session
                .emitter()
                .commit(servo_agent_sdk::EventPayload::Warning {
                    code: "turn.failed".to_owned(),
                    message: error.to_string(),
                });
            (TurnReason::Error, None)
        }
    };
    // A close that arrived while this turn ran ends the session instead of running
    // the turn that follows, and a frontend waiting on it has to hear that: the
    // session is marked over before the last count is released, or a `wait_idle`
    // woken by the release would see it still open and be handed this turn.
    // `closing` says where such a close can be waiting, which is not `deferred`
    // alone.
    if closing(mailbox) {
        idle.end();
    }
    let said = answer_since(&session.messages(), before);
    let finished = TurnOutcome::new(turn, reason, said.clone().unwrap_or_default());
    idle.finish(Some(match stopped_by {
        Some(stopped_by) => finished.with_stopped_by(stopped_by),
        None => finished,
    }));
    // Answered whatever the turn made of itself, and answered after the count was
    // released: a caller that asked is told the turn's answer the same way the
    // event log tells it, with a failure said as the error it is. A turn that
    // failed says so even when the model had already said something, because the
    // text it stopped at is not an answer to the task it was given.
    if let Some(reply) = answer {
        let answer = match outcome {
            Ok(_) => answered(session.id(), said, reason),
            Err(error) => Err(error),
        };
        let _ = reply.send(answer);
    }
    if left {
        return Ran::Gone(reason);
    }
    // The calls that had to wait are answered in the order they arrived. A command
    // asked for as the turn ended was swept in with them, and the session is idle.
    while let Some(call) = mailbox.deferred.pop_front() {
        match serve_idle(call, session, ids, mailbox, queue, idle, steering).await {
            Served::Continue => {}
            Served::End(closing) => return Ran::End(closing),
            Served::Gone => return Ran::Gone(reason),
        }
    }
    Ran::Turn(reason)
}

/// Whether a close is waiting for this turn to end, or for the loop after it.
///
/// The mailbox is read for one instead of only the calls already held: both the
/// turn's completion and a queued close are ready at the same moment, and
/// `select!` is free to take the turn, leaving the close where the loop that has
/// not run yet would find it. A close left there would let a `wait_idle` be handed
/// this turn instead of hearing that the session is over. What is found is held
/// with the rest, in the order it arrived, so it is answered the way this turn
/// would have answered it.
fn closing(mailbox: &mut Mailbox<'_>) -> bool {
    while let Ok(call) = mailbox.calls.try_recv() {
        mailbox.deferred.push_back(call);
    }
    mailbox
        .deferred
        .iter()
        .any(|call| matches!(call, Call::End { .. }))
}

/// Answer a call that arrived while a turn was running, or hand it back to be
/// answered once the turn is over.
#[allow(clippy::too_many_arguments)]
fn serve_while_running(
    call: Call,
    cancel: &CancellationToken,
    cancel_source: &std::sync::atomic::AtomicU8,
    ids: &Ids,
    queue: &mut VecDeque<Pending>,
    steering: &Steering,
    idle: &Idle,
) -> Option<Call> {
    match call {
        Call::Interrupt { reply } => {
            // Interrupting an idle turn is not an error, and this one is running.
            cancel_source.store(1, std::sync::atomic::Ordering::Relaxed);
            cancel.cancel();
            let _ = reply.send(Ok(()));
            None
        }
        Call::Send { input, reply } => {
            enqueue(input, ids, queue, reply);
            None
        }
        Call::Steer { input, reply } => {
            match steering.offer(input) {
                // The running turn will read it, and it already holds the count that
                // keeps the session busy, so the one `steer` took is released: a
                // waiter has no turn of its own to wait for.
                Ok(turn) => {
                    idle.finish(None);
                    let _ = reply.send(Ok(Delivery::Steered(turn)));
                }
                // The turn has decided its last reply, so this is a turn of its own
                // and keeps the count `steer` took for it.
                Err(input) => enqueue_steered(input, ids, queue, reply),
            }
            None
        }
        // Asked for an answer, so it queues like a send: the turn it becomes is
        // the turn behind the one running, and the answer is what that turn said.
        Call::Ask { task, reply } => {
            enqueue_ask(task, ids, queue, reply);
            None
        }
        // Ending the session also stops the turn it is in the middle of, because
        // a frontend that is closing a session is not asking for the answer.
        Call::End { .. } => {
            cancel_source.store(2, std::sync::atomic::Ordering::Relaxed);
            cancel.cancel();
            Some(call)
        }
        Call::SetModel { .. } | Call::SetReasoning { .. } => Some(call),
        // Idle-only: a reload mid-turn would change the prompt and wiring under
        // the turn that is running, so it is refused at once rather than deferred.
        Call::Reload { reply } => {
            let _ = reply.send(Err(Error::Invalid(
                "the session is busy; wait for the current turn to finish, then reload".to_owned(),
            )));
            None
        }
        // A background wake is a turn of its own, queued behind this one. Its
        // idle count was taken when the wake arrived.
        Call::Wake { input, trigger } => {
            enqueue_wake(input, trigger, ids, queue);
            None
        }
        // Idle-only too: a command's result is committed as a message, and one
        // committed while a turn runs would land between its calls and their
        // results. A person's command that is already running is the same answer.
        Call::Shell { reply, .. } => {
            let _ = reply.send(Err(busy()));
            None
        }
    }
}

/// Why a command for a person is refused: something else holds the session.
fn busy() -> Error {
    Error::Invalid(
        "the session is busy; wait for the current turn or command to finish, then run the command"
            .to_owned(),
    )
}

/// What serving a call did.
enum Served {
    /// The session carries on.
    Continue,
    /// The session ends, and the caller that asked for it is owed the result of
    /// the teardown.
    End(Closing),
    /// Every handle went while a command ran for a person, so nobody is left to
    /// report an ending to.
    Gone,
}

impl Served {
    /// How the session ends because of this, when it does. `last` is the turn that
    /// ended last, which names the ending when no one asked for it.
    fn ending(self, last: TurnReason) -> Option<Closing> {
        match self {
            Self::Continue => None,
            Self::End(closing) => Some(closing),
            Self::Gone => Some(Closing {
                reason: end_reason(last),
                ack: None,
            }),
        }
    }
}

/// Answer a call with the session idle, running a person's command in place.
///
/// A command is the one call that holds the session for a while with nothing in
/// the queue, so it is run here, beside the turns, rather than in [`serve`]: it
/// needs the mailbox to answer an interrupt while it runs, and the idle count so
/// `wait_idle` and the refusals that ask whether the session is busy cover it.
// Each argument is a different handle the task shares with the frontend's calls,
// as for `run`; a bundle struct would only rename them at the one call site.
#[allow(clippy::too_many_arguments)]
async fn serve_idle(
    call: Call,
    session: &mut Session,
    ids: &Ids,
    mailbox: &mut Mailbox<'_>,
    queue: &mut VecDeque<Pending>,
    idle: &Idle,
    steering: &Steering,
) -> Served {
    match call {
        Call::Shell { command, reply } => {
            // A turn that is queued has been promised the session next.
            if !queue.is_empty() {
                let _ = reply.send(Err(busy()));
                return Served::Continue;
            }

            let shell_id = CallId::from(ids.next("shell"));
            idle.begin();
            let cancel = CancellationToken::new();
            let mut reply = Some(reply);
            // Told once the command is in the log, which is what "started" means to
            // the person waiting: the same call answers a log that took nothing.
            let started = || {
                if let Some(reply) = reply.take() {
                    let _ = reply.send(Ok(shell_id.clone()));
                }
            };
            let (outcome, left) = hold(
                session.run_shell(&shell_id, &command, &cancel, started),
                &cancel,
                ids,
                mailbox,
                queue,
                idle,
                steering,
            )
            .await;
            // A log that failed after the start was told to the caller took the
            // command's `shell.finished` with it, and nothing is broadcast that the
            // log did not take first, so no event will say the command is over: a
            // frontend would wait on it for good. Nothing more can be recorded
            // either, so the session ends, which is what a frontend reading its
            // stream does see.
            let unlogged = reply.is_none() && outcome.is_err();
            // A command that never started is the only one whose caller is still
            // waiting.
            if let (Some(reply), Err(error)) = (reply, outcome) {
                let _ = reply.send(Err(error));
            }
            finish_idle(mailbox, session, ids, queue, idle, steering, left, unlogged).await
        }
        Call::SetModel { spec, reply } => {
            idle.begin();
            let cancel = CancellationToken::new();
            let (result, left) = hold(
                session.set_model_with_cancel(&spec, Some(&cancel)),
                &cancel,
                ids,
                mailbox,
                queue,
                idle,
                steering,
            )
            .await;
            let _ = reply.send(result.map(|choice| ModelInfo {
                provider: choice.provider,
                model: choice.model,
                api: choice.api,
            }));
            finish_idle(mailbox, session, ids, queue, idle, steering, left, false).await
        }
        call => serve(call, session, ids, queue).await,
    }
}

/// Hold the session idle while a call of its own runs, answering the calls that
/// arrive meanwhile the way a running turn would.
#[allow(clippy::too_many_arguments)]
async fn hold<T>(
    running: impl std::future::Future<Output = T>,
    cancel: &CancellationToken,
    ids: &Ids,
    mailbox: &mut Mailbox<'_>,
    queue: &mut VecDeque<Pending>,
    idle: &Idle,
    steering: &Steering,
) -> (T, bool) {
    futures::pin_mut!(running);
    let mut left = false;
    let outcome = loop {
        if left {
            break running.await;
        }
        tokio::select! {
            done = &mut running => break done,
            call = mailbox.calls.recv() => match call {
                // The same few calls a turn answers while it runs: an interrupt
                // stops it, a send queues behind it, and the rest is refused or
                // waits for it to end.
                Some(call) => {
                    let source = std::sync::atomic::AtomicU8::new(1);
                    if let Some(waiting) = serve_while_running(
                        call,
                        cancel,
                        &source,
                        ids,
                        queue,
                        steering,
                        idle,
                    ) {
                        mailbox.deferred.push_back(waiting);
                    }
                }
                // Nobody will read the answer or end the session, so the call is
                // stopped rather than run for no one.
                None => {
                    left = true;
                    cancel.cancel();
                }
            },
        }
    };
    (outcome, left)
}

#[allow(clippy::too_many_arguments)]
async fn finish_idle(
    mailbox: &mut Mailbox<'_>,
    session: &mut Session,
    ids: &Ids,
    queue: &mut VecDeque<Pending>,
    idle: &Idle,
    steering: &Steering,
    left: bool,
    unlogged: bool,
) -> Served {
    // A close that arrived while it ran ends the session instead of running the
    // turn that follows, and a frontend waiting on it has to hear that, as for a
    // turn.
    if closing(mailbox) {
        idle.end();
    }
    idle.finish(None);
    if left {
        return Served::Gone;
    }
    if unlogged {
        return Served::End(Closing {
            reason: EndReason::Error,
            ack: None,
        });
    }
    // The calls that had to wait are answered in the order they arrived. One of
    // them can be an idle call, swept in with the rest as this one ended, so they
    // are served as an idle session would. That is a call to this function, which
    // an `async fn` cannot make without boxing the future.
    while let Some(call) = mailbox.deferred.pop_front() {
        match Box::pin(serve_idle(
            call, session, ids, mailbox, queue, idle, steering,
        ))
        .await
        {
            Served::Continue => {}
            ended => return ended,
        }
    }
    Served::Continue
}

/// Answer a call with the session idle, which is the only time it can be driven.
async fn serve(
    call: Call,
    session: &mut Session,
    ids: &Ids,
    queue: &mut VecDeque<Pending>,
) -> Served {
    match call {
        Call::Send { input, reply } => {
            enqueue(input, ids, queue, reply);
            Served::Continue
        }
        // Nothing is running to steer, so the input is a turn of its own.
        Call::Steer { input, reply } => {
            enqueue_steered(input, ids, queue, reply);
            Served::Continue
        }
        Call::Ask { task, reply } => {
            enqueue_ask(task, ids, queue, reply);
            Served::Continue
        }
        // Nothing is running, so nothing is cancelled: a frontend's cancel button
        // lands here without knowing what the session was doing.
        Call::Interrupt { reply } => {
            let _ = reply.send(Ok(()));
            Served::Continue
        }
        Call::SetModel { spec, reply } => {
            let result = session.set_model(&spec).await.map(|choice| ModelInfo {
                provider: choice.provider,
                model: choice.model,
                api: choice.api,
            });
            let _ = reply.send(result);
            Served::Continue
        }
        Call::Reload { reply } => {
            let _ = reply.send(session.reload().await);
            Served::Continue
        }
        Call::SetReasoning { effort, reply } => {
            let _ = reply.send(session.set_reasoning(effort.as_deref()));
            Served::Continue
        }
        Call::Wake { input, trigger } => {
            enqueue_wake(input, trigger, ids, queue);
            Served::Continue
        }
        // Run by `serve_idle`, which holds what a command needs, and never reaches
        // this for one; refused rather than dropped should that change.
        Call::Shell { reply, .. } => {
            let _ = reply.send(Err(busy()));
            Served::Continue
        }
        // The end itself is run by `end`, which owns the child-first order and is
        // also the path a dropped mailbox takes.
        Call::End { reason, reply } => Served::End(Closing {
            reason,
            ack: Some(reply),
        }),
    }
}

/// The end of a session: why it ended, and who is owed the result of the teardown.
struct Closing {
    reason: EndReason,
    /// `None` when the mailbox itself closed: the process is ending this session
    /// because every handle on it is gone, so there is no one to report a short
    /// log to.
    ack: Option<oneshot::Sender<Result<()>>>,
}

/// End the session, let go of what it held, and tell the closer how it went.
async fn end(
    fanout: &Fanout,
    mut session: Session,
    closing: Closing,
    children: &Children,
    queue: &mut VecDeque<Pending>,
    idle: &Idle,
) {
    if let Some(background) = session.background() {
        background.set_wake_listener(None);
    }
    // The session is marked over before the queued counts are released: a waiter
    // woken by the last count would otherwise be handed the turn that ended
    // before it, rather than told that the turn it waited for was discarded.
    idle.end();
    // A turn that was queued behind the one that ended never ran, so the id it
    // was given when it was sent names a turn that will not happen: releasing the
    // count is what a waiting frontend sees.
    while queue.pop_front().is_some() {
        idle.finish(None);
    }
    let ended = teardown(&mut session, closing.reason, children).await;
    // The session is over, so what a frontend still holds of it -- its read
    // history, and the writer behind the log -- must not outlive it: a retained
    // handle that kept the log's lock would stop the session being resumed.
    fanout.release();
    // The session's own settings hold the open handle on its directory, and that
    // handle is the lock. Dropping it before the closer is woken is what lets a
    // resume issued straight after `close().await` open the session rather than
    // find it locked.
    drop(session);
    if let Some(ack) = closing.ack {
        let _ = ack.send(ended);
    }
}

/// Shut the children down, run the session's end hooks, and report the first
/// failure on the way out.
async fn teardown(session: &mut Session, reason: EndReason, children: &Children) -> Result<()> {
    // Children first: a child is the parent's to clean up, and a driver left
    // behind is a `session.end` hook that never ran.
    let mut failure = children.shutdown().await;
    // The session stops the commands it hosts itself, before it releases the
    // writer: a command still running when the turn that opened it is over gets
    // to record its `finished`, and one that will not stop is a failure here.
    failure = failure.or(session.end(reason).await.err());
    if failure.is_none() {
        failure = session.log_failure().map(unlogged);
    }
    failure.map_or(Ok(()), Err)
}

/// A sink's last failure, as the error a closer is owed.
pub(crate) fn unlogged(error: SinkError) -> Error {
    Error::Other(format!(
        "the session ended but its log could not be written: {error}"
    ))
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use async_trait::async_trait;
    use futures::StreamExt;
    use servo_agent_sdk::BackgroundProcesses;
    use servo_agent_sdk::Error;
    use servo_agent_sdk::{SessionId, SessionSnapshot, TurnId, TurnReason};

    use servo_agent_sdk::{
        ChildSpec, EventStream, ModelInfo, Result, SessionHandle, Spawned, TurnOutcome,
    };
    use tokio::sync::{mpsc, oneshot};

    use tokio_util::sync::CancellationToken;

    use super::{
        Call, Closer, Driven, EndReason, Fanout, Idle, LastWords, Mailbox, closing, reached_itself,
        serve_while_running,
    };
    use crate::aside::AsideSeed;
    use crate::events::DiscardEvents;
    use crate::session::Ids;
    use crate::steer::Steering;

    /// A command that waits on the session it runs inside waits forever, so the
    /// call is refused rather than left to hang.
    #[tokio::test]
    async fn a_handle_for_the_session_running_the_command_refuses_to_wait() {
        let hosted = SessionId::from("01J0000000000000000000000A");
        let refused = crate::child::EXECUTING
            .scope(hosted.clone(), async { reached_itself(&hosted) })
            .await;
        assert!(matches!(refused, Err(Error::Reentrant(_))), "{refused:?}");
    }

    /// The guard is about this session alone: a command in one session may still
    /// wait for another one that is running.
    #[tokio::test]
    async fn a_command_may_still_wait_for_another_session() {
        let running = SessionId::from("01J0000000000000000000000A");
        let elsewhere = SessionId::from("01J0000000000000000000000B");
        let allowed = crate::child::EXECUTING
            .scope(running, async { reached_itself(&elsewhere) })
            .await;
        assert!(allowed.is_ok(), "{allowed:?}");
    }

    /// A command cannot queue another turn in the session it is running inside,
    /// and the refusal happens before the turn is counted: a busy count left over
    /// from a turn that never started would keep `wait_idle` waiting for it.
    #[tokio::test]
    async fn a_command_cannot_send_into_the_session_it_runs_inside() {
        let hosted = SessionId::from("01J0000000000000000000000A");
        let idle = Arc::new(Idle::default());
        let (calls, _mailbox) = mpsc::unbounded_channel();
        let driven = Driven {
            aside: AsideSeed::default(),
            approvals: Arc::default(),
            hosted: Arc::new(Hosted(hosted.clone())),
            calls,
            fanout: Fanout::new(
                Arc::new(DiscardEvents),
                Arc::new(DiscardEvents),
                8,
                Vec::new(),
            ),
            idle: Arc::clone(&idle),
        };
        let refused = crate::child::EXECUTING
            .scope(hosted.clone(), async { driven.send("again").await })
            .await;
        assert!(matches!(refused, Err(Error::Reentrant(_))), "{refused:?}");
        assert_eq!(idle.busy(), 0, "the refused turn was not counted");
    }

    /// A turn queued behind the one that ended never runs, so a frontend waiting
    /// on it is told the session is over rather than handed the previous turn's
    /// outcome: the ending is published before the queued counts are released.
    #[tokio::test]
    async fn a_waiter_is_told_the_session_ended_rather_than_given_the_previous_turn() {
        let id = SessionId::from("01J0000000000000000000000A");
        let idle = Arc::new(Idle::default());
        idle.begin();
        idle.begin();
        let waiting = tokio::spawn({
            let idle = Arc::clone(&idle);
            let id = id.clone();
            async move { idle.wait(&id).await }
        });
        tokio::task::yield_now().await;
        idle.finish(Some(TurnOutcome::new(
            TurnId::from("01J0000000000000000000001A"),
            TurnReason::Completed,
            "",
        )));
        idle.end();
        idle.finish(None);
        let outcome = waiting.await.expect("the waiter task");
        assert!(
            matches!(outcome, Err(Error::Other(_))),
            "the discarded turn read as {outcome:?}"
        );
    }

    /// A close that arrived while the only turn was running is deferred behind
    /// it, so the session is marked over before that turn's last count is
    /// released: a waiter woken by the release hears the ending rather than
    /// being handed the turn the close was waiting for.
    #[tokio::test]
    async fn a_close_deferred_behind_the_only_turn_is_what_a_waiter_hears() {
        let id = SessionId::from("01J0000000000000000000000A");
        let idle = Arc::new(Idle::default());
        idle.begin();
        let waiting = tokio::spawn({
            let idle = Arc::clone(&idle);
            let id = id.clone();
            async move { idle.wait(&id).await }
        });
        tokio::task::yield_now().await;
        idle.end();
        idle.finish(Some(TurnOutcome::new(
            TurnId::from("01J0000000000000000000001A"),
            TurnReason::Completed,
            "",
        )));
        let outcome = waiting.await.expect("the waiter task");
        assert!(
            matches!(outcome, Err(Error::Other(_))),
            "the deferred close read as {outcome:?}"
        );
    }

    /// A close the turn never saw still counts, because the loop after it is what
    /// would have answered it -- and by then the last idle count is gone.
    #[test]
    fn a_close_left_in_the_mailbox_is_a_close_the_turn_holds() {
        let mut held = std::collections::VecDeque::new();
        let (calls, mut mailbox) = mpsc::unbounded_channel();
        assert!(!closing(&mut Mailbox {
            deferred: &mut held,
            calls: &mut mailbox,
        }));
        let (reply, _answered) = oneshot::channel();
        calls
            .send(Call::End {
                reason: EndReason::Completed,
                reply,
            })
            .expect("the mailbox is open");
        assert!(closing(&mut Mailbox {
            deferred: &mut held,
            calls: &mut mailbox,
        }));
        assert_eq!(held.len(), 1, "the close is held for the end of this turn");
        drop(calls);
        // Nothing is left behind on a second look: a drained mailbox is not a
        // second close.
        assert!(closing(&mut Mailbox {
            deferred: &mut held,
            calls: &mut mailbox,
        }));
        assert_eq!(held.len(), 1, "the call is only ever held once");
    }

    #[test]
    fn a_turn_with_nothing_waiting_on_it_ends_open() {
        let mut held = std::collections::VecDeque::new();
        let (calls, mut mailbox) = mpsc::unbounded_channel();
        let (reply, _answered) = oneshot::channel();
        calls
            .send(Call::Interrupt { reply })
            .expect("the mailbox is open");
        assert!(!closing(&mut Mailbox {
            deferred: &mut held,
            calls: &mut mailbox,
        }));
        assert_eq!(held.len(), 1, "an interrupt is held rather than answered");
    }

    /// A switch asked for in the middle of a turn is not the running turn's to
    /// take: the turn that is going is the one the model was chosen for, and
    /// changing it under that turn would leave the log naming a model that
    /// produced none of it. It is held like a send, un-cancelled and unanswered,
    /// and the loop serves it once the turn is over -- which is the turn that
    /// then runs on the replacement.
    #[test]
    fn a_model_switch_asked_for_during_a_turn_waits_for_the_next_one() {
        let mut queue = std::collections::VecDeque::new();
        let (reply, mut answered) = oneshot::channel();
        let held = serve_while_running(
            Call::SetModel {
                spec: "beta/other".to_owned(),
                reply,
            },
            &CancellationToken::new(),
            &std::sync::atomic::AtomicU8::new(0),
            &Ids::new(),
            &mut queue,
            &Steering::default(),
            &Idle::default(),
        );
        assert!(
            matches!(held, Some(Call::SetModel { .. })),
            "the switch is handed back to be served after the turn"
        );
        assert!(queue.is_empty(), "a switch is not a turn waiting to be run");
        assert!(
            answered.try_recv().is_err(),
            "nothing is told the switch happened while the turn is still running"
        );
    }

    /// A reasoning change is like a model switch: it changes the next turn, so
    /// one asked for while a turn runs waits for that turn to end.
    #[test]
    fn a_reasoning_change_asked_for_during_a_turn_waits_for_the_next_one() {
        let mut queue = std::collections::VecDeque::new();
        let (reply, mut answered) = oneshot::channel();
        let held = serve_while_running(
            Call::SetReasoning {
                effort: Some("high".to_owned()),
                reply,
            },
            &CancellationToken::new(),
            &std::sync::atomic::AtomicU8::new(0),
            &Ids::new(),
            &mut queue,
            &Steering::default(),
            &Idle::default(),
        );
        assert!(
            matches!(held, Some(Call::SetReasoning { .. })),
            "the change is handed back to be served after the turn"
        );
        assert!(queue.is_empty(), "a change is not a turn waiting to be run");
        assert!(
            answered.try_recv().is_err(),
            "nothing is told the change happened while the turn is still running"
        );
    }

    /// A command run for a person is refused wherever it is asked from inside the
    /// session that is running a command: the session answers only once that
    /// command is over, and the command is waiting for the answer.
    #[tokio::test]
    async fn a_command_cannot_run_a_shell_command_in_the_session_it_runs_inside() {
        let hosted = SessionId::from("01J0000000000000000000000A");
        let (calls, mut mailbox) = mpsc::unbounded_channel();
        let driven = Driven {
            approvals: Arc::default(),
            hosted: Arc::new(Hosted(hosted.clone())),
            calls,
            fanout: Fanout::new(
                Arc::new(DiscardEvents),
                Arc::new(DiscardEvents),
                8,
                Vec::new(),
            ),
            idle: Arc::new(Idle::default()),
            aside: AsideSeed::default(),
        };
        let refused = crate::child::EXECUTING
            .scope(hosted, async { driven.run_shell("ls").await })
            .await;
        assert!(matches!(refused, Err(Error::Reentrant(_))), "{refused:?}");
        assert!(mailbox.try_recv().is_err(), "the session was not asked");
    }

    /// A line with nothing in it is not a command, and the session is not woken to
    /// record that it ran one.
    #[tokio::test]
    async fn a_command_with_nothing_in_it_is_refused_before_the_session_is_asked() {
        let hosted = SessionId::from("01J0000000000000000000000A");
        let (calls, mut mailbox) = mpsc::unbounded_channel();
        let driven = Driven {
            approvals: Arc::default(),
            hosted: Arc::new(Hosted(hosted)),
            calls,
            fanout: Fanout::new(
                Arc::new(DiscardEvents),
                Arc::new(DiscardEvents),
                8,
                Vec::new(),
            ),
            idle: Arc::new(Idle::default()),
            aside: AsideSeed::default(),
        };
        for empty in ["", "  \n\t "] {
            let refused = driven.run_shell(empty).await;
            assert!(matches!(refused, Err(Error::Invalid(_))), "{refused:?}");
        }
        assert!(mailbox.try_recv().is_err(), "the session was not asked");
    }

    /// A turn owns the session while it runs, and a command committed in the middle
    /// of one would land between a call and its result: it is refused at once, not
    /// held for later.
    #[test]
    fn a_shell_command_asked_for_during_a_turn_is_refused_at_once() {
        let mut queue = std::collections::VecDeque::new();
        let (reply, mut answered) = oneshot::channel();
        let held = serve_while_running(
            Call::Shell {
                command: "ls".to_owned(),
                reply,
            },
            &CancellationToken::new(),
            &std::sync::atomic::AtomicU8::new(0),
            &Ids::new(),
            &mut queue,
            &Steering::default(),
            &Idle::default(),
        );
        assert!(held.is_none(), "a command is refused rather than deferred");
        assert!(queue.is_empty());
        let answer = answered.try_recv().expect("answered at once");
        assert!(
            matches!(&answer, Err(Error::Invalid(message)) if message.contains("the session is busy")),
            "{answer:?}"
        );
    }

    /// An interrupt that arrives while a command runs is what stops it.
    #[test]
    fn an_interrupt_during_a_command_cancels_it() {
        let cancel = CancellationToken::new();
        let (reply, mut answered) = oneshot::channel();
        let held = serve_while_running(
            Call::Interrupt { reply },
            &cancel,
            &std::sync::atomic::AtomicU8::new(0),
            &Ids::new(),
            &mut std::collections::VecDeque::new(),
            &Steering::default(),
            &Idle::default(),
        );
        assert!(held.is_none());
        assert!(cancel.is_cancelled());
        assert!(answered.try_recv().expect("answered").is_ok());
    }

    /// A command asked for just as the one before it ended is swept in with the
    /// calls held for that end, and is run when they are answered: the session was
    /// idle when it arrived, so refusing it as busy would fail a person who typed
    /// the next command ahead.
    #[tokio::test]
    async fn a_command_that_raced_the_end_of_the_one_before_is_run_not_refused() {
        use crate::{Emitter, EventSink, LocalExecutor, RetryPolicy, SYSTEM_PROMPT_WARN_LIMIT};
        use crate::{Session, SessionSettings, Shell, ShellSettings};

        #[derive(Default)]
        struct Counts(Mutex<Vec<String>>);
        impl EventSink for Counts {
            fn write(&self, event: servo_agent_sdk::Event) -> std::io::Result<()> {
                if let servo_agent_sdk::EventPayload::ShellFinished { command, .. } = event.payload
                {
                    self.0.lock().expect("commands").push(command);
                }
                Ok(())
            }
        }

        let cwd = std::env::temp_dir();
        let finished = Arc::new(Counts::default());
        let mut session = Session::start(
            SessionSettings {
                session_id: "sess_1".into(),
                parent_id: None,
                depth: 0,
                cwd: cwd.display().to_string(),
                model: "test".to_owned(),
                provider: "test".to_owned(),
                api: "chat_completions".to_owned(),
                executor: "none".to_owned(),
                servo_version: "0.0.0".to_owned(),
                plugins: Vec::new(),
                params: serde_json::Map::new(),
                retry: RetryPolicy::immediate(),
                blobs: None,
                providers: None,
                dispatcher: None,
                hooks: Vec::new(),
                hook_timeouts: std::collections::BTreeMap::new(),
                session_dir: None,
                reasoning: crate::config::ReasoningProfile::default(),
                reasoning_effort: None,
            },
            crate::prompt::render(
                &servo_agent_sdk::PromptEnv::new("linux", "x86_64", ".", "2026-12-09"),
                &servo_agent_sdk::Contributions::default(),
                &[],
                SYSTEM_PROMPT_WARN_LIMIT,
            ),
            Arc::new(NoProvider),
            Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
            Emitter::new(Arc::clone(&finished) as Arc<dyn EventSink>),
        );
        let (calls, mut inbox) = mpsc::unbounded_channel();
        let mut deferred = std::collections::VecDeque::new();
        let (second_reply, mut second) = oneshot::channel();
        deferred.push_back(Call::Shell {
            command: "echo second".to_owned(),
            reply: second_reply,
        });
        let mut mailbox = Mailbox {
            deferred: &mut deferred,
            calls: &mut inbox,
        };
        let (first_reply, mut first) = oneshot::channel();
        let idle = Idle::default();

        let served = super::serve_idle(
            Call::Shell {
                command: "echo first".to_owned(),
                reply: first_reply,
            },
            &mut session,
            &Ids::new(),
            &mut mailbox,
            &mut std::collections::VecDeque::new(),
            &idle,
            &Steering::default(),
        )
        .await;

        assert!(matches!(served, super::Served::Continue));
        assert!(first.try_recv().expect("answered").is_ok());
        assert!(
            second.try_recv().expect("answered").is_ok(),
            "the second was run, not refused"
        );
        assert_eq!(
            *finished.0.lock().expect("commands"),
            ["echo first", "echo second"],
            "in the order they arrived"
        );
        assert_eq!(idle.busy(), 0, "nothing is left counted");
        drop(calls);
    }

    /// Never asked: no turn runs in these tests.
    struct NoProvider;

    #[async_trait]
    impl servo_agent_sdk::Provider for NoProvider {
        fn id(&self) -> &str {
            "chat_completions"
        }

        fn encode(
            &self,
            _: &servo_agent_sdk::ModelRequest,
        ) -> Result<servo_agent_sdk::WireRequest> {
            Err(Error::Other("no model".to_owned()))
        }

        fn encoder_version(&self) -> u32 {
            0
        }

        async fn send(
            &self,
            _: servo_agent_sdk::WireRequest,
            _: CancellationToken,
        ) -> Result<futures::stream::BoxStream<'static, Result<servo_agent_sdk::ModelDelta>>>
        {
            Err(Error::Other("no model".to_owned()))
        }
    }

    /// A session that only has to exist for a handle to be built on it.
    struct Hosted(SessionId);

    #[async_trait]
    impl SessionHandle for Hosted {
        fn id(&self) -> SessionId {
            self.0.clone()
        }

        fn depth(&self) -> u8 {
            0
        }

        async fn spawn(&self, _spec: ChildSpec) -> Result<Spawned> {
            Err(Error::Other("nothing to spawn".to_owned()))
        }

        async fn ask(&self, _task: &str) -> Result<String> {
            Err(Error::Other("nothing to ask".to_owned()))
        }

        async fn send(&self, _input: &str) -> Result<TurnId> {
            Err(Error::Other("nothing to send".to_owned()))
        }

        async fn subscribe(&self, _since: Option<u64>) -> Result<EventStream> {
            Err(Error::Other("nothing to read".to_owned()))
        }

        async fn snapshot(&self) -> Result<SessionSnapshot> {
            Err(Error::Other("nothing to read".to_owned()))
        }

        async fn interrupt(&self) -> Result<()> {
            Ok(())
        }

        async fn wait_idle(&self) -> Result<TurnOutcome> {
            Err(Error::Other("no turn to report".to_owned()))
        }

        async fn set_model(&self, _spec: &str) -> Result<ModelInfo> {
            Err(Error::Other("nothing to switch".to_owned()))
        }

        async fn set_reasoning(
            &self,
            _effort: Option<&str>,
        ) -> Result<servo_agent_sdk::ReasoningInfo> {
            Err(Error::Other("nothing to change".to_owned()))
        }
    }

    /// A manager keeps the closer for as long as it keeps the session, so the
    /// closer cannot be what keeps the mailbox open: a session whose last driving
    /// handle went has to learn that rather than wait for its manager to end it.
    #[tokio::test]
    async fn a_closer_does_not_keep_a_session_whose_handles_went_alive() {
        let (calls, mut mailbox) = mpsc::unbounded_channel();
        let closer = Closer {
            calls: calls.downgrade(),
        };
        drop(calls);
        assert!(
            mailbox.recv().await.is_none(),
            "the mailbox closes with the last handle"
        );
        let refused = closer.close(EndReason::Completed).await;
        assert!(refused.is_err(), "there is no session left to close");
    }

    /// A driver that unwinds never reaches its own ending, so the guard it holds
    /// does the same last act: the session is over for anyone still waiting, and
    /// the stream a frontend is reading ends rather than hanging.
    #[tokio::test]
    async fn a_driver_that_unwinds_still_ends_the_session() {
        let id = SessionId::from("01J0000000000000000000000A");
        let idle = Arc::new(Idle::default());
        idle.begin();
        let fanout = Arc::new(Fanout::new(
            Arc::new(DiscardEvents),
            Arc::new(DiscardEvents),
            8,
            Vec::new(),
        ));
        let mut stream = fanout.subscribe(None);
        drop(LastWords {
            idle: Arc::clone(&idle),
            fanout: Arc::clone(&fanout),
            background: None,
        });
        let waited = idle.wait(&id).await;
        assert!(matches!(waited, Err(Error::Other(_))), "{waited:?}");
        assert!(
            stream.next().await.is_none(),
            "the stream a frontend was reading ends with the driver"
        );
    }

    #[tokio::test]
    async fn dropping_the_driver_guard_clears_the_background_wake_listener() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let background = crate::Background::new(
            Arc::new(crate::LocalExecutor::new()),
            Vec::new(),
            std::time::Duration::from_millis(10),
            dir.path(),
        );
        background.set_wake_listener(Some(Arc::new(|_| {})));
        let idle = Arc::new(Idle::default());
        let fanout = Fanout::new(
            Arc::new(DiscardEvents),
            Arc::new(DiscardEvents),
            8,
            Vec::new(),
        );
        drop(LastWords {
            idle,
            fanout,
            background: Some(Arc::clone(&background)),
        });
        let error = background
            .wake(servo_agent_sdk::BackgroundWake::All)
            .await
            .unwrap_err();
        assert!(
            matches!(&error, Error::Invalid(message) if message.contains("no session is listening")),
            "{error:?}"
        );
    }

    /// A host that builds no child: a context read or edit starts none.
    struct NoChildren;

    #[async_trait]
    impl crate::child::ChildHost for NoChildren {
        async fn build(
            self: Arc<Self>,
            _request: crate::child::ChildRequest<'_>,
        ) -> Result<crate::session::Session> {
            Err(Error::Other("no child here".to_owned()))
        }
    }

    /// A frontend's handle answers for the hooks of the session it drives from what
    /// the hosted handle reads.
    #[tokio::test]
    async fn a_frontend_handle_reports_the_hooks_the_session_turned_off() {
        let faults = crate::HookFaults::default();
        let (calls, _mailbox) = mpsc::unbounded_channel();
        let driven = Driven {
            hosted: crate::child::CurrentSession::handle(
                crate::child::Hosting::new(
                    SessionId::from("01J0000000000000000000000A"),
                    0,
                    "/work",
                )
                .with_faults(faults.clone()),
                Arc::new(NoChildren),
                crate::events::Emitter::new(Arc::new(DiscardEvents)),
                crate::child::Children::new(),
            ),
            calls,
            fanout: Fanout::new(
                Arc::new(DiscardEvents),
                Arc::new(DiscardEvents),
                8,
                Vec::new(),
            ),
            idle: Arc::new(Idle::default()),
            approvals: Arc::default(),
            aside: AsideSeed::default(),
        };
        assert!(driven.hooks_active("checkpoints"));

        faults.turn_off("checkpoints");

        assert!(!driven.hooks_active("checkpoints"));
        assert!(driven.hooks_active("jobs"));
    }

    /// A frontend's handle names the directory the hosted session was given, so a
    /// slash command can find where its plugin keeps the session's state.
    #[tokio::test]
    async fn a_frontend_handle_names_the_directory_of_the_session_it_drives() {
        let (calls, _mailbox) = mpsc::unbounded_channel();
        let driven = |hosting: crate::child::Hosting| Driven {
            hosted: crate::child::CurrentSession::handle(
                hosting,
                Arc::new(NoChildren),
                crate::events::Emitter::new(Arc::new(DiscardEvents)),
                crate::child::Children::new(),
            ),
            calls: calls.clone(),
            fanout: Fanout::new(
                Arc::new(DiscardEvents),
                Arc::new(DiscardEvents),
                8,
                Vec::new(),
            ),
            idle: Arc::new(Idle::default()),
            approvals: Arc::default(),
            aside: AsideSeed::default(),
        };
        let id = || SessionId::from("01J0000000000000000000000A");

        let named = driven(crate::child::Hosting::new(id(), 0, "/work").with_dir("/s/sessions/A"));
        assert_eq!(named.dir(), Some(std::path::PathBuf::from("/s/sessions/A")));
        assert_eq!(
            named.plugin_dir("checkpoints"),
            Some(std::path::PathBuf::from(
                "/s/sessions/A/plugins/checkpoints"
            ))
        );
        assert_eq!(
            driven(crate::child::Hosting::new(id(), 0, "/work")).dir(),
            None
        );
    }

    /// A frontend's handle reads and edits the context through the session's own
    /// handle, so the one slash command that compacts needs nothing a command does
    /// not have; before the session holds a message there is nothing to name.
    #[tokio::test]
    async fn a_frontend_reads_and_edits_the_context_of_the_session_it_drives() {
        let id = SessionId::from("01J0000000000000000000000A");
        let shared = crate::child::SharedContext::default();
        let emitter = crate::events::Emitter::new(Arc::new(DiscardEvents));
        let hosted = crate::child::CurrentSession::handle(
            crate::child::Hosting::new(id, 0, "/work").with_context(shared.clone()),
            Arc::new(NoChildren),
            emitter,
            crate::child::Children::new(),
        );
        let (calls, _mailbox) = mpsc::unbounded_channel();
        let driven = Driven {
            aside: AsideSeed::default(),
            hosted,
            calls,
            fanout: Fanout::new(
                Arc::new(DiscardEvents),
                Arc::new(DiscardEvents),
                8,
                Vec::new(),
            ),
            idle: Arc::new(Idle::default()),
            approvals: Arc::default(),
        };

        assert!(
            driven.context().await.expect("readable").entries.is_empty(),
            "a session with no message has none to name"
        );
        assert!(
            driven
                .edit_context(servo_agent_sdk::ContextEdit::pin(vec!["msg_1".into()]))
                .await
                .is_err(),
            "so a pin of one is refused"
        );

        shared.set(servo_agent_sdk::ContextInfo {
            entries: vec![servo_agent_sdk::ContextEntry {
                id: "msg_1".into(),
                role: "user",
                bytes: 5,
                steered: false,
            }],
            ..Default::default()
        });
        driven
            .edit_context(servo_agent_sdk::ContextEdit::pin(vec!["msg_1".into()]))
            .await
            .expect("a held message can be pinned");
        let info = driven.context().await.expect("readable");
        assert_eq!(info.entries.len(), 1);
        assert_eq!(info.edits.len(), 1, "the edit is the log's");
    }

    /// A frontend reads the prompt the session published, without the mailbox, so it
    /// answers while a turn runs; before the session has published one there is
    /// nothing to show and the handle says so.
    #[tokio::test]
    async fn a_frontend_reads_the_prompt_the_session_published() {
        let id = SessionId::from("01J0000000000000000000000A");
        let shared = crate::child::SharedContext::default();
        let hosted = crate::child::CurrentSession::handle(
            crate::child::Hosting::new(id, 0, "/work").with_context(shared.clone()),
            Arc::new(NoChildren),
            crate::events::Emitter::new(Arc::new(DiscardEvents)),
            crate::child::Children::new(),
        );
        let (calls, _mailbox) = mpsc::unbounded_channel();
        let driven = Driven {
            aside: AsideSeed::default(),
            hosted,
            calls,
            fanout: Fanout::new(
                Arc::new(DiscardEvents),
                Arc::new(DiscardEvents),
                8,
                Vec::new(),
            ),
            // A turn is running: the mailbox would not be read until it ended.
            idle: Arc::new({
                let idle = Idle::default();
                idle.begin();
                idle
            }),
            approvals: Arc::default(),
        };

        let refused = driven.system_prompt().await.expect_err("nothing published");
        assert!(refused.to_string().contains("system prompt"), "{refused}");

        let mut report = servo_agent_sdk::PromptReport::default();
        report.text = "You are servo.".to_owned();
        shared.set_prompt(report.clone());
        assert_eq!(driven.system_prompt().await.expect("published"), report);
    }

    /// A frontend inspects the session from the events its fanout holds, so it answers
    /// while a turn is running, without going through the mailbox the turn is holding.
    #[tokio::test]
    async fn a_frontend_inspects_the_session_while_a_turn_runs() {
        use servo_agent_sdk::{ContentPart, Event, EventPayload, MsgId};
        let history = vec![Event::committed(
            1,
            "2026-12-09T10:00:00.000Z",
            EventPayload::UserMessage {
                msg_id: MsgId::from("msg_1"),
                content: vec![ContentPart::Text {
                    text: "go".to_owned(),
                }],
                steered: false,
            },
        )];
        let (calls, _mailbox) = mpsc::unbounded_channel();
        let idle = Idle::default();
        idle.begin();
        let driven = Driven {
            aside: AsideSeed::default(),
            hosted: crate::child::CurrentSession::handle(
                crate::child::Hosting::new(
                    SessionId::from("01J0000000000000000000000A"),
                    0,
                    "/work",
                ),
                Arc::new(NoChildren),
                crate::events::Emitter::new(Arc::new(DiscardEvents)),
                crate::child::Children::new(),
            ),
            calls,
            fanout: Fanout::new(Arc::new(DiscardEvents), Arc::new(DiscardEvents), 8, history),
            idle: Arc::new(idle),
            approvals: Arc::default(),
        };

        let inspection = driven
            .inspect()
            .await
            .expect("a driven session is inspected");
        assert_eq!(inspection.messages.len(), 1);
        assert_eq!(inspection.messages[0].id, MsgId::from("msg_1"));
        assert_eq!(
            inspection.unread.as_deref(),
            Some("this session keeps no log on disk"),
            "a fanout over no file says so"
        );
    }

    /// A name is a record, not a turn: it is committed through the hosted handle
    /// while a turn is running, and never queued behind it in the mailbox.
    #[tokio::test]
    async fn a_session_is_named_while_a_turn_runs_without_going_through_the_mailbox() {
        struct Keep(std::sync::Mutex<Vec<servo_agent_sdk::EventPayload>>);
        impl crate::events::EventSink for Keep {
            fn write(&self, event: servo_agent_sdk::Event) -> std::io::Result<()> {
                self.0.lock().expect("the record").push(event.payload);
                Ok(())
            }
        }
        let keep = Arc::new(Keep(std::sync::Mutex::new(Vec::new())));
        let hosted = crate::child::CurrentSession::handle(
            crate::child::Hosting::new(SessionId::from("01J0000000000000000000000A"), 0, "/work")
                .with_identity(crate::session::Identity::created()),
            Arc::new(NoChildren),
            crate::events::Emitter::new(keep.clone()),
            crate::child::Children::new(),
        );
        let (calls, mut mailbox) = mpsc::unbounded_channel();
        let idle = Arc::new(Idle::default());
        idle.begin();
        let driven = Driven {
            aside: AsideSeed::default(),
            hosted,
            calls,
            fanout: Fanout::new(
                Arc::new(DiscardEvents),
                Arc::new(DiscardEvents),
                8,
                Vec::new(),
            ),
            idle,
            approvals: Arc::default(),
        };

        driven.rename("  a name ").await.expect("a rename");

        assert_eq!(
            *keep.0.lock().expect("the record"),
            vec![servo_agent_sdk::EventPayload::SessionRenamed {
                title: "a name".to_owned(),
                generated: false,
            }]
        );
        assert!(mailbox.try_recv().is_err(), "the turn was not asked");
    }

    /// A command cannot interrupt the session it runs inside either: the turn it
    /// would cancel is the one waiting for it to return.
    #[tokio::test]
    async fn a_command_cannot_interrupt_the_session_it_runs_inside() {
        let hosted = SessionId::from("01J0000000000000000000000A");
        let idle = Arc::new(Idle::default());
        let (calls, _mailbox) = mpsc::unbounded_channel();
        let driven = Driven {
            aside: AsideSeed::default(),
            approvals: Arc::default(),
            hosted: Arc::new(Hosted(hosted.clone())),
            calls,
            fanout: Fanout::new(
                Arc::new(DiscardEvents),
                Arc::new(DiscardEvents),
                8,
                Vec::new(),
            ),
            idle,
        };
        let refused = crate::child::EXECUTING
            .scope(hosted, async { driven.interrupt().await })
            .await;
        assert!(matches!(refused, Err(Error::Reentrant(_))), "{refused:?}");
    }

    /// A turn cannot ask its own session either: the turn that would answer is
    /// the one waiting for the ask to come back.
    #[tokio::test]
    async fn a_command_cannot_ask_the_session_it_runs_inside() {
        let hosted = SessionId::from("01J0000000000000000000000A");
        let idle = Arc::new(Idle::default());
        let (calls, _mailbox) = mpsc::unbounded_channel();
        let driven = Driven {
            aside: AsideSeed::default(),
            approvals: Arc::default(),
            hosted: Arc::new(Hosted(hosted.clone())),
            calls,
            fanout: Fanout::new(
                Arc::new(DiscardEvents),
                Arc::new(DiscardEvents),
                8,
                Vec::new(),
            ),
            idle,
        };
        let refused = crate::child::EXECUTING
            .scope(hosted, async { driven.ask("hello").await })
            .await;
        assert!(matches!(refused, Err(Error::Reentrant(_))), "{refused:?}");
    }

    /// A command cannot change the reasoning effort of the session whose turn
    /// is waiting for it: the change would wait for that same turn.
    #[tokio::test]
    async fn a_command_cannot_change_the_reasoning_of_the_session_it_runs_inside() {
        let hosted = SessionId::from("01J0000000000000000000000A");
        let idle = Arc::new(Idle::default());
        let (calls, _mailbox) = mpsc::unbounded_channel();
        let driven = Driven {
            aside: AsideSeed::default(),
            approvals: Arc::default(),
            hosted: Arc::new(Hosted(hosted.clone())),
            calls,
            fanout: Fanout::new(
                Arc::new(DiscardEvents),
                Arc::new(DiscardEvents),
                8,
                Vec::new(),
            ),
            idle,
        };
        let refused = crate::child::EXECUTING
            .scope(hosted, async { driven.set_reasoning(Some("high")).await })
            .await;
        assert!(matches!(refused, Err(Error::Reentrant(_))), "{refused:?}");
    }

    /// Steering is an input to the turn the caller is running inside, so the
    /// command that reaches back for it is refused like one that sends.
    #[tokio::test]
    async fn a_command_cannot_steer_the_session_it_runs_inside() {
        let hosted = SessionId::from("01J0000000000000000000000A");
        let idle = Arc::new(Idle::default());
        let (calls, _mailbox) = mpsc::unbounded_channel();
        let driven = Driven {
            aside: AsideSeed::default(),
            approvals: Arc::default(),
            hosted: Arc::new(Hosted(hosted.clone())),
            calls,
            fanout: Fanout::new(
                Arc::new(DiscardEvents),
                Arc::new(DiscardEvents),
                8,
                Vec::new(),
            ),
            idle: Arc::clone(&idle),
        };
        let refused = crate::child::EXECUTING
            .scope(hosted, async { driven.steer("hello").await })
            .await;
        assert!(matches!(refused, Err(Error::Reentrant(_))), "{refused:?}");
        assert_eq!(idle.busy(), 0, "a refused steer is not counted as a turn");
    }

    /// An input the running turn takes is released from the count `steer` made
    /// for it: the turn it joined already holds the one that keeps the session
    /// busy, so a waiter must not be left waiting for a turn that was never made.
    #[test]
    fn steered_input_the_running_turn_takes_does_not_stay_counted() {
        let steering = Steering::default();
        steering.open(servo_agent_sdk::TurnId::from("turn_1"));
        let idle = Idle::default();
        idle.begin(); // the running turn's own count
        idle.begin(); // the one `steer` took before asking the actor
        let mut queue = std::collections::VecDeque::new();
        let (reply, mut answered) = oneshot::channel();
        let held = serve_while_running(
            Call::Steer {
                input: "use the v2 api".to_owned(),
                reply,
            },
            &CancellationToken::new(),
            &std::sync::atomic::AtomicU8::new(0),
            &Ids::new(),
            &mut queue,
            &steering,
            &idle,
        );
        assert!(held.is_none(), "a steer is answered at once");
        assert!(queue.is_empty(), "it joined the turn instead of queueing");
        assert_eq!(
            answered.try_recv().expect("answered at once").unwrap(),
            servo_agent_sdk::Delivery::Steered(servo_agent_sdk::TurnId::from("turn_1"))
        );
        assert_eq!(idle.busy(), 1, "only the running turn is still counted");
        assert_eq!(steering.pop().as_deref(), Some("use the v2 api"));
    }

    /// Once the running turn has decided its last reply, an input has nowhere to
    /// go but a turn of its own, and it keeps the count `steer` took for it.
    #[test]
    fn steered_input_the_turn_cannot_take_is_queued_and_stays_counted() {
        let steering = Steering::default();
        steering.open(servo_agent_sdk::TurnId::from("turn_1"));
        assert!(steering.close_if_empty(), "the last reply is decided");
        let idle = Idle::default();
        idle.begin();
        idle.begin();
        let mut queue = std::collections::VecDeque::new();
        let (reply, mut answered) = oneshot::channel();
        let held = serve_while_running(
            Call::Steer {
                input: "one more thing".to_owned(),
                reply,
            },
            &CancellationToken::new(),
            &std::sync::atomic::AtomicU8::new(0),
            &Ids::new(),
            &mut queue,
            &steering,
            &idle,
        );
        assert!(held.is_none());
        let servo_agent_sdk::Delivery::Queued(turn) = answered
            .try_recv()
            .expect("answered at once")
            .expect("not an error")
        else {
            panic!("the inbox was shut, so the input is queued");
        };
        assert_eq!(queue.len(), 1);
        assert_eq!(
            queue[0].turn, turn,
            "the id handed back names the queued turn"
        );
        assert_eq!(queue[0].input, "one more thing");
        assert_eq!(idle.busy(), 2, "the queued turn is waited for");
    }

    /// Outside a turn nothing is executing, so every wait is allowed.
    #[tokio::test]
    async fn a_frontend_between_turns_is_allowed_to_wait() {
        let hosted = SessionId::from("01J0000000000000000000000A");
        assert!(reached_itself(&hosted).is_ok());
    }

    /// The handle a session is hosted on is a name for it, not a way into it: it
    /// says where the session sits and nothing else, so a command holding it can
    /// neither start nor read nor wait on a turn. A stop it is asked for is the
    /// one thing it answers, because nothing is running for it to cancel.
    #[tokio::test]
    async fn a_hosted_handle_is_a_name_for_a_session_and_not_a_way_into_it() {
        let hosted = Hosted(SessionId::from("01J0000000000000000000000A"));
        assert_eq!(hosted.id().as_str(), "01J0000000000000000000000A");
        assert_eq!(hosted.depth(), 0, "a hosted session is nobody's child");
        assert!(hosted.interrupt().await.is_ok(), "nothing was running");
        let refused = [
            hosted.send("hello").await.err(),
            hosted.ask("hello").await.err(),
            hosted.subscribe(None).await.err(),
            hosted.snapshot().await.err(),
            hosted.wait_idle().await.err(),
            hosted.set_model("beta/other").await.err(),
            hosted.spawn(ChildSpec::new("do it")).await.err(),
        ];
        assert!(
            refused
                .iter()
                .all(|error| matches!(error, Some(Error::Other(_)))),
            "a hosted handle answered as {refused:?}"
        );
    }

    /// What a turn does, and what it says while doing it.
    ///
    /// The shape a test needs is the shape a real provider can take: one that
    /// answers, one that never does until it is cancelled, and one that unwinds
    /// the way a plugin bug does.
    mod through_a_driver {
        use std::collections::VecDeque;
        use std::io;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Arc, Mutex};
        use std::time::Duration;

        use async_trait::async_trait;
        use futures::StreamExt;
        use futures::stream::BoxStream;
        use servo_agent_sdk::{
            BackgroundProcesses, BackgroundState, BackgroundStatus, BackgroundWake,
            BackgroundWakeEvent, ContentPart, Event, EventPayload, FinishReason, HookPoint,
            Message, ModelDelta, ModelRequest, PromptEnv, TurnReason, Usage, WireRequest,
        };
        use servo_agent_sdk::{Hook, Provider, SessionHandle, StreamItem};
        use tokio::sync::Notify;
        use tokio_util::sync::CancellationToken;

        use super::super::{Call, Children, Closer, EndReason, Fanout, Idle, deliver_wake, start};
        use crate::background::wake_prompt;
        use crate::session::{Session, SessionSettings};
        use crate::{
            Emitter, EventSink, LocalExecutor, RetryPolicy, SYSTEM_PROMPT_WARN_LIMIT, Shell,
            ShellSettings,
        };

        /// What one attempt does.
        enum Reply {
            /// Never answers, so the turn can only end by being cancelled.
            Silence,
            /// Waits for the gate, then unwinds the way a plugin bug does.
            Unwinds(Arc<Notify>),
            /// Waits for the gate, then answers, so a test can hold a turn open
            /// while another call arrives.
            Gated(Arc<Notify>),
            /// Answers in one delta, so the turn completes.
            Answers,
            /// Says something and then fails, the way a stream that dies part way
            /// through does.
            SaysThenFails,
            /// Answers with one tool call and finishes, so the turn has a call the
            /// log names. What it does not have is a result for it, unless the
            /// session repairs the turn: a frontend that unwinds on the reply is
            /// the way the call is announced and never run.
            Calls,
        }

        /// A provider that plays the script and tells the test when a turn got as
        /// far as asking the model.
        struct Scripted {
            script: Mutex<VecDeque<Reply>>,
            requests: Mutex<Vec<ModelRequest>>,
            entered: Arc<Notify>,
        }

        impl Scripted {
            fn new(script: impl IntoIterator<Item = Reply>) -> Arc<Self> {
                Arc::new(Self {
                    script: Mutex::new(script.into_iter().collect()),
                    requests: Mutex::new(Vec::new()),
                    entered: Arc::new(Notify::new()),
                })
            }

            /// The gate a test waits on to know the turn is running rather than
            /// queued: a turn that has not asked the model has not started.
            fn entered(&self) -> Arc<Notify> {
                Arc::clone(&self.entered)
            }

            fn requests(&self) -> Vec<ModelRequest> {
                self.requests
                    .lock()
                    .expect("the test owns its lock")
                    .clone()
            }
        }

        #[async_trait]
        impl Provider for Scripted {
            fn id(&self) -> &str {
                "test"
            }

            fn encode(&self, req: &ModelRequest) -> servo_agent_sdk::Result<WireRequest> {
                self.requests
                    .lock()
                    .expect("the test owns its lock")
                    .push(req.clone());
                Ok(WireRequest {
                    body: b"{}".to_vec(),
                })
            }

            fn encoder_version(&self) -> u32 {
                0
            }

            async fn send(
                &self,
                _wire: WireRequest,
                _cancel: CancellationToken,
            ) -> servo_agent_sdk::Result<BoxStream<'static, servo_agent_sdk::Result<ModelDelta>>>
            {
                self.entered.notify_one();
                let next = self
                    .script
                    .lock()
                    .expect("the test does not poison its own lock")
                    .pop_front();
                match next {
                    Some(Reply::Silence) => Ok(Box::pin(futures::stream::pending())),
                    Some(Reply::Unwinds(gate)) => {
                        gate.notified().await;
                        panic!("the provider fell over");
                    }
                    Some(Reply::Gated(gate)) => {
                        gate.notified().await;
                        Ok(Box::pin(futures::stream::iter(vec![
                            Ok(ModelDelta::Text {
                                text: "ok".to_owned(),
                            }),
                            Ok(ModelDelta::Finish {
                                finish_reason: FinishReason::new(FinishReason::STOP),
                                usage: Usage::default(),
                            }),
                        ])))
                    }
                    // Running out of script fails the turn: a loop that asks the
                    // model one time too many is a test failure, not a hang.
                    None => Err(servo_agent_sdk::Error::Other(
                        "the script ran out".to_owned(),
                    )),
                    Some(Reply::Answers) => Ok(Box::pin(futures::stream::iter(vec![
                        Ok(ModelDelta::Text {
                            text: "ok".to_owned(),
                        }),
                        Ok(ModelDelta::Finish {
                            finish_reason: FinishReason::new(FinishReason::STOP),
                            usage: Usage::default(),
                        }),
                    ]))),
                    Some(Reply::Calls) => Ok(Box::pin(futures::stream::iter(vec![
                        Ok(ModelDelta::ToolCall {
                            index: 0,
                            id: Some(servo_agent_sdk::CallId::from("call_1")),
                            name: Some("bash".to_owned()),
                            arguments: Some(
                                r#"{"command":"true","description":"check"}"#.to_owned(),
                            ),
                        }),
                        Ok(ModelDelta::Finish {
                            finish_reason: FinishReason::new(FinishReason::TOOL_CALLS),
                            usage: Usage::default(),
                        }),
                    ]))),
                    Some(Reply::SaysThenFails) => Ok(Box::pin(futures::stream::iter(vec![
                        Ok(ModelDelta::Text {
                            text: "half an answer".to_owned(),
                        }),
                        Err(servo_agent_sdk::Error::Other("the stream broke".to_owned())),
                    ]))),
                }
            }
        }

        /// The handle changes the effort on an idle session and reports what is
        /// in force; the next request carries it.
        #[tokio::test]
        async fn setting_reasoning_through_the_handle_changes_the_next_request() {
            let high = servo_agent_sdk::ReasoningEffort::parse("high").unwrap();
            let profile = crate::config::ReasoningProfile {
                supported: vec![high.clone()],
                default: None,
                ..Default::default()
            };
            let provider = Scripted::new([Reply::Answers]);
            let driven = driven_with_reasoning(
                Arc::clone(&provider),
                Arc::new(Ended::default()),
                None,
                profile,
            );
            let info = driven
                .session
                .set_reasoning(Some("high"))
                .await
                .expect("the level is supported");
            assert_eq!(info.effort.as_deref(), Some("high"));
            assert_eq!(info.supported, vec!["high".to_owned()]);
            assert_eq!(driven.session.reasoning().effort.as_deref(), Some("high"));
            let refused = driven
                .session
                .set_reasoning(Some("low"))
                .await
                .expect_err("low is not declared")
                .to_string();
            assert!(refused.contains("supported: high"), "{refused}");
            tokio::time::timeout(
                Duration::from_secs(5),
                driven.closer.close(EndReason::Completed),
            )
            .await
            .expect("the driver closes")
            .expect("nothing failed on the way out");
        }

        /// An ask that arrives at the driver is run as a turn, and the answer that
        /// turn gave goes back to the caller rather than being dropped with it.
        #[tokio::test]
        async fn an_ask_is_answered_by_the_turn_the_driver_runs() {
            let driven = driven(Scripted::new([Reply::Answers]), Arc::new(Ended::default()));

            let said = driven
                .session
                .ask("hello")
                .await
                .expect("the driver answers what it was asked");
            assert_eq!(said, "ok");
            tokio::time::timeout(
                Duration::from_secs(5),
                driven.closer.close(EndReason::Completed),
            )
            .await
            .expect("the driver closes")
            .expect("nothing failed on the way out");
        }

        /// A turn that said something and then failed is a failed turn. The
        /// asker is told the failure: handed the text it stopped at, it would
        /// take a half answer for the whole one and never learn the turn ended
        /// badly.
        #[tokio::test]
        async fn an_ask_is_told_the_failure_the_turn_ended_on() {
            let driven = driven(
                Scripted::new([Reply::SaysThenFails]),
                Arc::new(Ended::default()),
            );

            let said = driven.session.ask("hello").await;
            assert!(said.is_err(), "{said:?}");
            tokio::time::timeout(
                Duration::from_secs(5),
                driven.closer.close(EndReason::Completed),
            )
            .await
            .expect("the driver closes")
            .expect("nothing failed on the way out");
        }

        /// A sink that keeps the events, and that can be told to fall over the
        /// way a frontend bug does — once, after the event it died on — so a test
        /// can watch what the session does with a frontend that is still there to
        /// unwind on the next event.
        #[derive(Default)]
        struct Kept {
            events: Mutex<Vec<Event>>,
            falls_over: AtomicBool,
        }

        impl Kept {
            fn events(&self) -> Vec<Event> {
                self.events
                    .lock()
                    .expect("the test does not poison its own lock")
                    .clone()
            }
        }

        impl EventSink for Kept {
            fn write(&self, event: Event) -> io::Result<()> {
                self.events
                    .lock()
                    .expect("the test does not poison its own lock")
                    .push(event);
                if self.falls_over.swap(false, Ordering::SeqCst) {
                    panic!("the sink fell over");
                }
                Ok(())
            }
        }

        /// A hook that says whether the session's end ran, standing in for the
        /// child teardown that runs beside it.
        #[derive(Default)]
        struct Ended(AtomicBool);

        #[async_trait]
        impl Hook for Ended {
            fn point(&self) -> HookPoint {
                HookPoint::SessionEnd
            }

            async fn call(
                &self,
                _event: &mut servo_agent_sdk::HookEvent<'_>,
                _ctx: &servo_agent_sdk::SessionCtx,
            ) -> servo_agent_sdk::Result<servo_agent_sdk::HookOutcome> {
                self.0.store(true, Ordering::SeqCst);
                Ok(servo_agent_sdk::HookOutcome::Continue)
            }
        }

        fn settings(
            cwd: &std::path::Path,
            ended: &Arc<Ended>,
            reasoning: crate::config::ReasoningProfile,
            hooks: Vec<servo_agent_sdk::RegisteredHook>,
        ) -> SessionSettings {
            SessionSettings {
                session_id: "sess_1".into(),
                parent_id: None,
                depth: 0,
                cwd: cwd.display().to_string(),
                model: "test".to_owned(),
                provider: "test".to_owned(),
                api: "chat_completions".to_owned(),
                executor: "none".to_owned(),
                servo_version: "0.0.0".to_owned(),
                plugins: Vec::new(),
                params: serde_json::Map::new(),
                retry: RetryPolicy::immediate(),
                blobs: None,
                providers: None,
                dispatcher: None,
                hooks: std::iter::once(servo_agent_sdk::RegisteredHook::new(
                    "test",
                    Arc::clone(ended) as Arc<dyn Hook>,
                ))
                .chain(hooks)
                .collect(),
                hook_timeouts: std::collections::BTreeMap::new(),
                session_dir: None,
                reasoning,
                reasoning_effort: None,
            }
        }

        /// A driven session, with what a test needs to watch it.
        struct Driven {
            session: Arc<dyn SessionHandle>,
            closer: Closer,
            stream: servo_agent_sdk::EventStream,
            keeps: Arc<Kept>,
            ended: Arc<Ended>,
            background: Option<Arc<dyn BackgroundProcesses>>,
        }

        impl Driven {
            fn background(&self) -> Arc<dyn BackgroundProcesses> {
                Arc::clone(self.background.as_ref().expect("a session directory"))
            }
        }

        fn driven(provider: Arc<Scripted>, ended: Arc<Ended>) -> Driven {
            driven_through(provider, ended, None)
        }

        /// The same session drawn through a frontend a test picks: what the fanout
        /// hands each event to once the log has it. `None` is the log's own sink,
        /// which is what a test that is not about the frontend wants.
        fn driven_through(
            provider: Arc<Scripted>,
            ended: Arc<Ended>,
            frontend: Option<Arc<dyn EventSink>>,
        ) -> Driven {
            driven_with_reasoning(
                provider,
                ended,
                frontend,
                crate::config::ReasoningProfile::default(),
            )
        }

        fn driven_with_reasoning(
            provider: Arc<Scripted>,
            ended: Arc<Ended>,
            frontend: Option<Arc<dyn EventSink>>,
            reasoning: crate::config::ReasoningProfile,
        ) -> Driven {
            driven_with_hooks(provider, ended, frontend, reasoning, Vec::new())
        }

        /// The same session with plugin hooks registered beside the one that
        /// watches its end.
        fn driven_with_hooks(
            provider: Arc<Scripted>,
            ended: Arc<Ended>,
            frontend: Option<Arc<dyn EventSink>>,
            reasoning: crate::config::ReasoningProfile,
            hooks: Vec<servo_agent_sdk::RegisteredHook>,
        ) -> Driven {
            driven_in(provider, ended, frontend, reasoning, hooks, None)
        }

        /// The same session with its own directory, so a test can drive the
        /// session-owned background process service.
        fn driven_with_background(
            provider: Arc<Scripted>,
            ended: Arc<Ended>,
            session_dir: std::path::PathBuf,
        ) -> Driven {
            driven_in(
                provider,
                ended,
                None,
                crate::config::ReasoningProfile::default(),
                Vec::new(),
                Some(session_dir),
            )
        }

        fn driven_in(
            provider: Arc<Scripted>,
            ended: Arc<Ended>,
            frontend: Option<Arc<dyn EventSink>>,
            reasoning: crate::config::ReasoningProfile,
            hooks: Vec<servo_agent_sdk::RegisteredHook>,
            session_dir: Option<std::path::PathBuf>,
        ) -> Driven {
            driven_with_providers(
                provider,
                ended,
                frontend,
                reasoning,
                hooks,
                session_dir,
                None,
            )
        }

        #[allow(clippy::too_many_arguments)]
        fn driven_with_providers(
            provider: Arc<Scripted>,
            ended: Arc<Ended>,
            frontend: Option<Arc<dyn EventSink>>,
            reasoning: crate::config::ReasoningProfile,
            hooks: Vec<servo_agent_sdk::RegisteredHook>,
            session_dir: Option<std::path::PathBuf>,
            providers: Option<Arc<dyn crate::session::Providers>>,
        ) -> Driven {
            let cwd = match &session_dir {
                Some(dir) => {
                    let work = dir.join("work");
                    std::fs::create_dir_all(&work).expect("the work directory");
                    work
                }
                None => std::env::temp_dir(),
            };
            let keeps = Arc::new(Kept::default());
            // The session writes through the fanout the driver releases, so the
            // stream a test reads is the one a frontend would have read.
            let fanout = Fanout::new(
                Arc::clone(&keeps) as Arc<dyn EventSink>,
                frontend.unwrap_or_else(|| Arc::clone(&keeps) as Arc<dyn EventSink>),
                8,
                Vec::new(),
            );
            let stream = fanout.subscribe(None);
            let as_provider: Arc<dyn Provider> = Arc::clone(&provider) as Arc<dyn Provider>;
            let selector =
                crate::child::ReasoningSelector::new(servo_agent_sdk::ReasoningInfo::default());
            let mut session_settings = settings(&cwd, &ended, reasoning, hooks);
            session_settings.session_dir = session_dir.clone();
            session_settings.providers = providers;
            let mut shell_settings = ShellSettings::new(&cwd);
            shell_settings.session_dir = session_dir;
            let mut session = Session::start(
                session_settings,
                crate::prompt::render(
                    &PromptEnv::new("linux", "x86_64", ".", "2026-12-09"),
                    &servo_agent_sdk::Contributions::default(),
                    &[],
                    SYSTEM_PROMPT_WARN_LIMIT,
                ),
                as_provider,
                Shell::new(Arc::new(LocalExecutor::new()), shell_settings),
                Emitter::new(Arc::clone(&fanout) as Arc<dyn EventSink>),
            );
            session.share_reasoning(&selector);
            let background = session
                .background()
                .map(|bg| bg as Arc<dyn BackgroundProcesses>);
            let hosted = Arc::new(Unused(provider.id().to_owned(), selector));
            let started = start(session, hosted, Children::new(), fanout);
            Driven {
                session: started.session,
                closer: started.closer,
                stream,
                keeps,
                ended,
                background,
            }
        }

        /// Enough of a handle for `start` to have something to give a command,
        /// which none of these turns runs.
        struct Unused(String, crate::child::ReasoningSelector);

        #[async_trait]
        impl SessionHandle for Unused {
            fn id(&self) -> servo_agent_sdk::SessionId {
                servo_agent_sdk::SessionId::from(&*self.0)
            }

            fn reasoning(&self) -> servo_agent_sdk::ReasoningInfo {
                self.1.get()
            }

            fn depth(&self) -> u8 {
                0
            }

            async fn spawn(
                &self,
                _spec: servo_agent_sdk::ChildSpec,
            ) -> servo_agent_sdk::Result<servo_agent_sdk::Spawned> {
                Err(servo_agent_sdk::Error::Other("nothing to spawn".to_owned()))
            }

            async fn ask(&self, _task: &str) -> servo_agent_sdk::Result<String> {
                Err(servo_agent_sdk::Error::Other("nothing to ask".to_owned()))
            }

            async fn send(&self, _input: &str) -> servo_agent_sdk::Result<servo_agent_sdk::TurnId> {
                Err(servo_agent_sdk::Error::Other("nothing to send".to_owned()))
            }

            async fn subscribe(
                &self,
                _since: Option<u64>,
            ) -> servo_agent_sdk::Result<servo_agent_sdk::EventStream> {
                Err(servo_agent_sdk::Error::Other("nothing to read".to_owned()))
            }

            async fn snapshot(&self) -> servo_agent_sdk::Result<servo_agent_sdk::SessionSnapshot> {
                Err(servo_agent_sdk::Error::Other("nothing to read".to_owned()))
            }

            async fn interrupt(&self) -> servo_agent_sdk::Result<()> {
                Ok(())
            }

            async fn wait_idle(&self) -> servo_agent_sdk::Result<servo_agent_sdk::TurnOutcome> {
                Err(servo_agent_sdk::Error::Other(
                    "no turn to report".to_owned(),
                ))
            }

            async fn set_model(
                &self,
                _spec: &str,
            ) -> servo_agent_sdk::Result<servo_agent_sdk::ModelInfo> {
                Err(servo_agent_sdk::Error::Other(
                    "nothing to switch".to_owned(),
                ))
            }

            async fn set_reasoning(
                &self,
                _effort: Option<&str>,
            ) -> servo_agent_sdk::Result<servo_agent_sdk::ReasoningInfo> {
                Err(servo_agent_sdk::Error::Other(
                    "nothing to change".to_owned(),
                ))
            }
        }

        /// An interrupt that lands on a turn that is running cancels that turn: the
        /// session is told to stop, not to close, so the next turn runs.
        #[tokio::test(flavor = "multi_thread")]
        async fn interrupting_a_running_turn_leaves_the_session_open() {
            let ended = Arc::new(Ended::default());
            let provider = Scripted::new([Reply::Silence, Reply::Answers]);
            let entered = provider.entered();
            let driven = driven(Arc::clone(&provider), Arc::clone(&ended));

            driven
                .session
                .send("hello")
                .await
                .expect("the turn is queued");
            // The turn has asked the model, so it is running rather than queued.
            entered.notified().await;
            driven
                .session
                .interrupt()
                .await
                .expect("the ask is answered");
            let stopped = tokio::time::timeout(Duration::from_secs(5), driven.session.wait_idle())
                .await
                .expect("the cancelled turn ends")
                .expect("a turn ended");
            assert_eq!(
                stopped.reason,
                TurnReason::Interrupted,
                "the handle's interrupt is what stopped it"
            );

            // The session is still open: the turn after the one an interrupt ended
            // runs, and the close it did not ask for does not happen.
            driven
                .session
                .send("again")
                .await
                .expect("the session takes it");
            let ran = tokio::time::timeout(Duration::from_secs(5), driven.session.wait_idle())
                .await
                .expect("the second turn ends")
                .expect("a turn ended");
            assert_eq!(ran.reason, TurnReason::Completed);
            assert!(
                driven.closer.close(EndReason::Completed).await.is_ok(),
                "closing the session it never asked to end still works"
            );
        }

        /// A hook that ends the turn at `point` the way the budgeting plugin does.
        struct Refuses(HookPoint, &'static str);

        #[async_trait]
        impl Hook for Refuses {
            fn point(&self) -> HookPoint {
                self.0
            }

            async fn call(
                &self,
                _event: &mut servo_agent_sdk::HookEvent<'_>,
                _ctx: &servo_agent_sdk::SessionCtx,
            ) -> servo_agent_sdk::Result<servo_agent_sdk::HookOutcome> {
                Ok(servo_agent_sdk::HookOutcome::Stop {
                    reason: self.1.to_owned(),
                })
            }
        }

        /// A frontend that only waits for the session to be idle learns which
        /// plugin ended the turn from the outcome, the way a reader of the log
        /// does from `turn.finished`.
        #[tokio::test]
        async fn a_waiter_is_told_which_plugin_stopped_the_turn_and_why() {
            let driven = driven_with_hooks(
                Scripted::new([Reply::Answers]),
                Arc::new(Ended::default()),
                None,
                crate::config::ReasoningProfile::default(),
                vec![servo_agent_sdk::RegisteredHook::new(
                    "budgeting",
                    Arc::new(Refuses(
                        HookPoint::ModelRequest,
                        "budget reached: 1 of 1 requests",
                    )),
                )],
            );
            driven
                .session
                .send("hello")
                .await
                .expect("the turn is queued");
            let outcome = tokio::time::timeout(Duration::from_secs(5), driven.session.wait_idle())
                .await
                .expect("the stopped turn ends")
                .expect("a turn ended");

            assert_eq!(outcome.reason, TurnReason::Stopped);
            assert_eq!(
                outcome.stopped_by,
                Some(servo_agent_sdk::StoppedBy {
                    plugin: "budgeting".to_owned(),
                    reason: "budget reached: 1 of 1 requests".to_owned(),
                })
            );
            assert!(
                driven.closer.close(EndReason::Completed).await.is_ok(),
                "a session whose turn was stopped still closes"
            );
        }

        struct AnyModel {
            provider: Arc<Scripted>,
        }

        impl std::fmt::Debug for AnyModel {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("AnyModel")
            }
        }

        impl crate::session::Providers for AnyModel {
            fn resolve(
                &self,
                spec: &str,
            ) -> std::result::Result<
                (
                    Arc<dyn servo_agent_sdk::Provider>,
                    crate::session::ModelChoice,
                    crate::config::ReasoningProfile,
                ),
                servo_agent_sdk::Error,
            > {
                let (provider, model) = spec.split_once('/').expect("provider/model");
                Ok((
                    Arc::clone(&self.provider) as Arc<dyn servo_agent_sdk::Provider>,
                    crate::session::ModelChoice {
                        provider: provider.to_owned(),
                        model: model.to_owned(),
                        api: "chat_completions".to_owned(),
                    },
                    crate::config::ReasoningProfile::default(),
                ))
            }
        }

        /// A hook that holds a model switch open does not hold the actor's
        /// mailbox: an interrupt reaches it, cancels the switch, and answers the
        /// caller without committing the new model.
        #[tokio::test(flavor = "multi_thread")]
        async fn an_interrupt_stops_a_stalled_model_switch() {
            struct Stalled {
                entered: Arc<Notify>,
                release: Arc<Notify>,
            }

            #[async_trait]
            impl Hook for Stalled {
                fn point(&self) -> HookPoint {
                    HookPoint::PreModelSwitch
                }

                async fn call(
                    &self,
                    _event: &mut servo_agent_sdk::HookEvent<'_>,
                    _ctx: &servo_agent_sdk::SessionCtx,
                ) -> servo_agent_sdk::Result<servo_agent_sdk::HookOutcome> {
                    self.entered.notify_one();
                    self.release.notified().await;
                    Ok(servo_agent_sdk::HookOutcome::Continue)
                }
            }

            let entered = Arc::new(Notify::new());
            let release = Arc::new(Notify::new());
            let provider = Scripted::new([Reply::Answers]);
            let driven = driven_with_providers(
                Arc::clone(&provider),
                Arc::new(Ended::default()),
                None,
                crate::config::ReasoningProfile::default(),
                vec![servo_agent_sdk::RegisteredHook::new(
                    "stalled",
                    Arc::new(Stalled {
                        entered: Arc::clone(&entered),
                        release,
                    }),
                )],
                None,
                Some(Arc::new(AnyModel { provider })),
            );
            driven
                .session
                .send("hello")
                .await
                .expect("the turn is queued");
            tokio::time::timeout(Duration::from_secs(5), driven.session.wait_idle())
                .await
                .expect("the first turn ends")
                .expect("a turn ended");

            let switching = {
                let session = Arc::clone(&driven.session);
                tokio::spawn(async move { session.set_model("beta/other").await })
            };
            tokio::time::timeout(Duration::from_secs(5), entered.notified())
                .await
                .expect("the switch reached its hook");
            tokio::time::timeout(Duration::from_secs(1), driven.session.interrupt())
                .await
                .expect("the interrupt reaches the actor while the hook is stalled")
                .expect("an interrupt between turns is answered");
            let result = tokio::time::timeout(Duration::from_secs(1), switching)
                .await
                .expect("the stopped switch returns")
                .expect("the task did not panic");
            assert!(
                matches!(&result, Err(servo_agent_sdk::Error::Invalid(message)) if message.contains("interrupted")),
                "the interrupted switch answered {result:?}"
            );
            let snapshot = driven.session.snapshot().await.expect("a snapshot");
            assert_eq!(
                snapshot.session.expect("the session is started").model,
                "test"
            );
            driven
                .closer
                .close(EndReason::Completed)
                .await
                .expect("the session closes");
        }

        /// A turn that failed or finished has no plugin behind it, so a frontend
        /// that exits differently for one plugin's stop is never misled by another
        /// ending.
        #[tokio::test]
        async fn a_turn_nothing_stopped_names_no_plugin() {
            let driven = driven(
                Scripted::new([Reply::SaysThenFails, Reply::Answers]),
                Arc::new(Ended::default()),
            );
            driven.session.send("hello").await.expect("queued");
            let failed = tokio::time::timeout(Duration::from_secs(5), driven.session.wait_idle())
                .await
                .expect("the failed turn ends")
                .expect("a turn ended");
            assert_eq!(failed.reason, TurnReason::Error);
            assert_eq!(failed.stopped_by, None);

            driven.session.send("again").await.expect("queued");
            let finished = tokio::time::timeout(Duration::from_secs(5), driven.session.wait_idle())
                .await
                .expect("the second turn ends")
                .expect("a turn ended");
            assert_eq!(finished.reason, TurnReason::Completed);
            assert_eq!(finished.stopped_by, None);
        }

        /// A provider that unwinds ends the session through the driver: the turn
        /// it was in is closed as an error, the frontend waiting on the session is
        /// released, the stream it is reading ends, and the end hooks run.
        #[tokio::test(flavor = "multi_thread")]
        async fn a_panic_in_a_turn_is_recorded_and_torn_down_by_the_driver() {
            let ended = Arc::new(Ended::default());
            let gate = Arc::new(Notify::new());
            let provider = Scripted::new([Reply::Unwinds(Arc::clone(&gate))]);
            let entered = provider.entered();
            let driven = driven(Arc::clone(&provider), Arc::clone(&ended));

            driven
                .session
                .send("hello")
                .await
                .expect("the turn is queued");
            entered.notified().await;
            let waiting = {
                let session = Arc::clone(&driven.session);
                tokio::spawn(async move { session.wait_idle().await })
            };
            // The gate lets the provider unwind now that someone is waiting on the
            // turn the unwind will end.
            tokio::time::sleep(Duration::from_millis(20)).await;
            gate.notify_one();

            let waited = tokio::time::timeout(Duration::from_secs(5), waiting)
                .await
                .expect("the waiter is released")
                .expect("the waiting task did not panic");
            assert!(
                waited.is_err(),
                "the turn a panic ended says so: {waited:?}"
            );
            // The reader a frontend would have had is told how the turn ended
            // before the stream ends, not left with an unexplained silence.
            let mut stream = driven.stream;
            let mut after = Vec::new();
            while let Some(item) = tokio::time::timeout(Duration::from_secs(5), stream.next())
                .await
                .expect("the stream ends rather than hanging")
            {
                after.push(item);
            }
            assert!(
                after.iter().any(|item| matches!(
                    item,
                    StreamItem::Event { event, .. }
                        if matches!(
                            event.payload,
                            EventPayload::TurnFinished {
                                reason: TurnReason::Error,
                                ..
                            }
                        )
                )),
                "the reader is told the turn the panic ended: {after:?}"
            );
            assert!(
                driven.keeps.events().iter().any(|event| matches!(
                    event.payload,
                    EventPayload::TurnFinished {
                        reason: TurnReason::Error,
                        ..
                    }
                )),
                "the turn the panic left open is recorded as an error"
            );
            assert!(
                driven.ended.0.load(Ordering::SeqCst),
                "the session's end ran, which is where the children are torn down"
            );
        }

        /// A close that arrived while a turn ran is answered even when that turn
        /// unwinds: the frontend that ended the session has to hear that the
        /// teardown finished, or it goes on to resume a log the session still
        /// holds. The sink falls over on the turn's last event, which is after
        /// the close was taken out of the mailbox and before it was served.
        #[tokio::test(flavor = "multi_thread")]
        async fn a_close_deferred_behind_a_turn_that_unwinds_is_still_answered() {
            let ended = Arc::new(Ended::default());
            let provider = Scripted::new([Reply::Silence]);
            let entered = provider.entered();
            let driven = driven(Arc::clone(&provider), Arc::clone(&ended));

            driven
                .session
                .send("hello")
                .await
                .expect("the turn is queued");
            entered.notified().await;
            driven.keeps.falls_over.store(true, Ordering::SeqCst);
            let closer = driven.closer.clone();
            let closing = tokio::spawn(async move { closer.close(EndReason::Completed).await });

            // Answered either way: by the ending, or by the actor telling a
            // closer that arrived after it that the session is no longer
            // running. What matters below is that the ending itself ran.
            let answered = tokio::time::timeout(Duration::from_secs(5), closing)
                .await
                .expect("the close is answered rather than left hanging")
                .expect("the closing task did not panic");
            let _ = answered;
            assert!(
                driven.ended.0.load(Ordering::SeqCst),
                "the session's end ran, which is where the children are torn down"
            );
        }

        /// A frontend bug does not go away on the next draw. The reply it
        /// unwound on announced a call that was never run, so the repair after the
        /// unwind writes a result for it -- through the same fanout, outside the
        /// guard the turn's unwind was caught in. A sink that is asked again takes
        /// the ending with it: the children are never torn down, the session's end
        /// hooks never run, and the close that was waiting is never answered.
        #[tokio::test(flavor = "multi_thread")]
        async fn a_frontend_that_keeps_unwinding_still_answers_the_close() {
            /// A sink that falls over while the call runs and stays down: the
            /// reply reaches the log, the call starts, and every drawing after that
            /// unwinds. The deltas before it are the live broadcast rather than
            /// records, so it lets those through.
            #[derive(Default)]
            struct AlwaysFalls(AtomicBool);

            impl EventSink for AlwaysFalls {
                fn write(&self, event: Event) -> io::Result<()> {
                    if matches!(event.payload, EventPayload::ToolStarted { .. }) {
                        self.0.store(true, Ordering::SeqCst);
                    }
                    if event.is_committed() && self.0.load(Ordering::SeqCst) {
                        panic!("the frontend fell over")
                    }
                    Ok(())
                }
            }

            let ended = Arc::new(Ended::default());
            let frontend = Arc::new(AlwaysFalls::default());
            let driven = driven_through(
                Scripted::new([Reply::Calls]),
                Arc::clone(&ended),
                Some(Arc::clone(&frontend) as Arc<dyn EventSink>),
            );
            driven
                .session
                .send("hello")
                .await
                .expect("the turn is queued");
            let closer = driven.closer.clone();
            let closing = tokio::spawn(async move { closer.close(EndReason::Completed).await });

            // Answered either way: by the ending, or by the actor telling a
            // closer that arrived after it that the session is no longer
            // running. What matters below is that the ending itself ran.
            let answered = tokio::time::timeout(Duration::from_secs(5), closing)
                .await
                .expect("the close is answered rather than left hanging")
                .expect("the closing task did not panic");
            let _ = answered;
            assert!(
                driven.ended.0.load(Ordering::SeqCst),
                "the session's end ran, which is where the children are torn down"
            );
        }

        /// The handle a frontend holds answers about the session it drives, and
        /// the session it was built on is only a name for it: its own events are
        /// what a snapshot reads, its own stream is what a second reader gets, an
        /// interrupt between turns is not an error, and a child is the hosted
        /// handle's to start -- which a session hosted on a name has none of.
        #[tokio::test(flavor = "multi_thread")]
        async fn a_handle_answers_about_the_session_it_drives() {
            let ended = Arc::new(Ended::default());
            let provider = Scripted::new([]);
            let driven = driven(Arc::clone(&provider), Arc::clone(&ended));

            assert_eq!(driven.session.id().as_str(), provider.id());
            assert_eq!(driven.session.depth(), 0, "a driven session is not a child");
            let snapshot = driven.session.snapshot().await.expect("a snapshot");
            assert!(
                snapshot.session.is_none(),
                "a session that has not spoken has no record on disk yet, and the \
                 snapshot is the log"
            );
            assert!(
                snapshot.messages.is_empty(),
                "the session has said nothing yet"
            );
            assert!(
                driven.session.subscribe(Some(0)).await.is_ok(),
                "a second reader reads the same session"
            );
            // Nothing has run, so there is no turn to report and no model to
            // switch: both are said rather than answered with something made up.
            assert!(matches!(
                driven.session.wait_idle().await,
                Err(servo_agent_sdk::Error::Invalid(_))
            ));
            assert!(driven.session.set_model("beta/other").await.is_err());
            // A cancel button pressed between turns lands on nothing.
            assert!(
                driven.session.interrupt().await.is_ok(),
                "nothing was running to cancel"
            );
            let refused = [driven
                .session
                .spawn(servo_agent_sdk::ChildSpec::new("do it"))
                .await];
            assert!(
                refused
                    .iter()
                    .all(|attempt| matches!(attempt, Err(servo_agent_sdk::Error::Other(_)))),
                "the session took what it should have refused: {refused:?}"
            );
            driven
                .closer
                .close(EndReason::Completed)
                .await
                .expect("the session closes");
        }

        /// The handle a session is hosted on refuses every turn it is asked for
        /// rather than forwarding one: a command holding it can read the session's
        /// name and nothing else, which is what keeps a turn from being reached
        /// through the session that is waiting on it.
        #[tokio::test]
        async fn a_hosted_handle_refuses_the_turns_it_is_asked_for() {
            let hosted = Unused(
                "01J0000000000000000000000A".to_owned(),
                crate::child::ReasoningSelector::new(servo_agent_sdk::ReasoningInfo::default()),
            );
            assert_eq!(hosted.id().as_str(), "01J0000000000000000000000A");
            assert_eq!(hosted.depth(), 0);
            assert!(hosted.interrupt().await.is_ok(), "nothing was running");
            let refused = [
                hosted.send("hello").await.err(),
                hosted.ask("hello").await.err(),
                hosted.subscribe(None).await.err(),
                hosted.snapshot().await.err(),
                hosted.wait_idle().await.err(),
                hosted.set_model("beta/other").await.err(),
                hosted
                    .spawn(servo_agent_sdk::ChildSpec::new("do it"))
                    .await
                    .err(),
            ];
            assert!(
                refused
                    .iter()
                    .all(|error| matches!(error, Some(servo_agent_sdk::Error::Other(_)))),
                "a hosted handle answered as {refused:?}"
            );
        }

        fn latest_user_text(request: &ModelRequest) -> String {
            latest_text(request, |message| matches!(message, Message::User { .. }))
        }

        fn latest_developer_text(request: &ModelRequest) -> String {
            latest_text(request, |message| {
                matches!(message, Message::Developer { .. })
            })
        }

        fn latest_text(request: &ModelRequest, wanted: impl Fn(&Message) -> bool) -> String {
            request
                .messages
                .iter()
                .rev()
                .find_map(|message| match message {
                    Message::User { content, .. } if wanted(message) => Some(
                        content
                            .iter()
                            .filter_map(|part| match part {
                                ContentPart::Text { text } => Some(text.as_str()),
                                _ => None,
                            })
                            .collect::<String>(),
                    ),
                    Message::Developer { content } if wanted(message) => Some(content.clone()),
                    _ => None,
                })
                .unwrap_or_default()
        }

        fn wait_argv(release: &std::path::Path) -> Vec<String> {
            vec![
                "/bin/sh".to_owned(),
                "-c".to_owned(),
                "while [ ! -f \"$1\" ]; do sleep 0.01; done".to_owned(),
                "sh".to_owned(),
                release.display().to_string(),
            ]
        }

        fn background_status(state: BackgroundState) -> BackgroundStatus {
            BackgroundStatus {
                state,
                truncated: false,
                log: std::path::PathBuf::new(),
                started_at_ms: 0,
                ended_at_ms: None,
                unverified: None,
            }
        }

        #[test]
        fn wake_prompt_names_each_settled_job_and_its_outcome() {
            let mut unverified = background_status(BackgroundState::Running);
            unverified.unverified = Some("the guard was unreadable".to_owned());
            let event = BackgroundWakeEvent {
                jobs: vec![
                    (
                        "build".to_owned(),
                        background_status(BackgroundState::Exited(servo_agent_sdk::ExitStatus {
                            code: Some(0),
                            signal: None,
                        })),
                    ),
                    (
                        "watch".to_owned(),
                        background_status(BackgroundState::Killed(servo_agent_sdk::ExitStatus {
                            code: None,
                            signal: Some(9),
                        })),
                    ),
                    (
                        "wait".to_owned(),
                        background_status(BackgroundState::Running),
                    ),
                    ("odd".to_owned(), unverified),
                ],
            };
            assert_eq!(
                wake_prompt(&event),
                "Background jobs you asked to wake on settled:\n\
                 - build: exited 0\n\
                 - watch: killed by signal 9\n\
                 - wait: still running\n\
                 - odd: unverified: the guard was unreadable\n\
                 Use `job list` or `job logs <id>` for details, then continue."
            );
        }

        #[tokio::test]
        async fn deliver_wake_releases_its_count_when_no_turn_can_run() {
            let event = BackgroundWakeEvent {
                jobs: vec![(
                    "build".to_owned(),
                    background_status(BackgroundState::Running),
                )],
            };

            let idle = Idle::default();
            idle.end();
            let (calls, mut mailbox) = tokio::sync::mpsc::unbounded_channel();
            deliver_wake(&calls.downgrade(), &idle, &event);
            assert_eq!(idle.busy(), 0);
            assert!(mailbox.try_recv().is_err(), "an ended session runs nothing");

            let idle = Idle::default();
            let (calls, mailbox) = tokio::sync::mpsc::unbounded_channel();
            drop(mailbox);
            deliver_wake(&calls.downgrade(), &idle, &event);
            assert_eq!(idle.busy(), 0, "a dropped mailbox releases its count");

            let idle = Idle::default();
            let (calls, mut mailbox) = tokio::sync::mpsc::unbounded_channel();
            deliver_wake(&calls.downgrade(), &idle, &event);
            assert_eq!(idle.busy(), 1);
            match mailbox.try_recv().expect("the wake is sent") {
                Call::Wake { input, trigger } => {
                    assert!(input.contains("- build: still running"));
                    assert_eq!(
                        trigger,
                        servo_agent_sdk::WakeTrigger::BackgroundJobs { count: 1 }
                    );
                }
                _ => panic!("unexpected call"),
            }
            idle.finish(None);
            assert_eq!(idle.busy(), 0);
        }

        #[tokio::test]
        async fn a_settled_job_wakes_an_idle_session_with_a_developer_message() {
            let dir = tempfile::tempdir().expect("a temporary directory");
            let work = dir.path().join("work");
            let release = work.join("release");
            let provider = Scripted::new([Reply::Answers]);
            let entered = provider.entered();
            let asked = entered.notified();
            let driven = driven_with_background(
                Arc::clone(&provider),
                Arc::new(Ended::default()),
                dir.path().to_path_buf(),
            );
            let background = driven.background();
            background
                .start("build", &wait_argv(&release), &work)
                .await
                .unwrap();
            background
                .wake(BackgroundWake::Job("build".to_owned()))
                .await
                .unwrap();
            std::fs::write(&release, "go").unwrap();
            tokio::time::timeout(Duration::from_secs(5), asked)
                .await
                .expect("the wake starts a turn");
            driven
                .session
                .wait_idle()
                .await
                .expect("the woken turn completes");

            let requests = provider.requests();
            assert_eq!(requests.len(), 1);
            assert!(
                latest_user_text(&requests[0]).is_empty(),
                "a wake is not a user message"
            );
            let prompt = latest_developer_text(&requests[0]);
            assert!(prompt.contains("Background jobs you asked to wake on settled:"));
            assert!(prompt.contains("- build: exited 0"));
            assert!(prompt.contains("Use `job list` or `job logs <id>`"));
            let events = driven.keeps.events();
            assert!(events.iter().any(|event| matches!(
                &event.payload,
                EventPayload::DeveloperMessage { content, trigger: Some(trigger), .. }
                    if content.contains("- build: exited 0")
                        && *trigger == servo_agent_sdk::WakeTrigger::BackgroundJobs { count: 1 }
            )));
            assert!(
                !events
                    .iter()
                    .any(|event| matches!(event.payload, EventPayload::UserMessage { .. }))
            );

            driven
                .closer
                .close(EndReason::Completed)
                .await
                .expect("the session closes");
        }

        #[tokio::test]
        async fn a_wake_while_a_turn_runs_queues_its_turn_behind_it() {
            let dir = tempfile::tempdir().expect("a temporary directory");
            let work = dir.path().join("work");
            let release = work.join("release");
            let gate = Arc::new(Notify::new());
            let provider = Scripted::new([Reply::Gated(Arc::clone(&gate)), Reply::Answers]);
            let driven = driven_with_background(
                Arc::clone(&provider),
                Arc::new(Ended::default()),
                dir.path().to_path_buf(),
            );
            let background = driven.background();
            let entered = provider.entered();
            let asked = entered.notified();
            driven.session.send("first").await.unwrap();
            tokio::time::timeout(Duration::from_secs(5), asked)
                .await
                .expect("the first turn reaches the model");

            background
                .start("build", &wait_argv(&release), &work)
                .await
                .unwrap();
            background
                .wake(BackgroundWake::Job("build".to_owned()))
                .await
                .unwrap();
            std::fs::write(&release, "go").unwrap();
            background
                .wait("build", Some(Duration::from_secs(2)))
                .await
                .unwrap();
            tokio::time::sleep(Duration::from_millis(50)).await;
            assert_eq!(
                provider.requests().len(),
                1,
                "the wake waits for the running turn"
            );

            gate.notify_one();
            tokio::time::timeout(Duration::from_secs(5), driven.session.wait_idle())
                .await
                .expect("both turns finish")
                .expect("neither turn failed");
            let requests = provider.requests();
            assert_eq!(requests.len(), 2);
            assert_eq!(latest_user_text(&requests[0]), "first");
            assert_eq!(
                requests[1]
                    .messages
                    .iter()
                    .filter(|message| matches!(message, Message::User { .. }))
                    .count(),
                1,
                "the wake adds no user message"
            );
            let woke = latest_developer_text(&requests[1]);
            assert!(woke.contains("- build: exited 0"), "{woke}");

            driven
                .closer
                .close(EndReason::Completed)
                .await
                .expect("the session closes");
        }

        #[tokio::test]
        async fn closing_a_session_clears_its_wake_listener() {
            let dir = tempfile::tempdir().expect("a temporary directory");
            let work = dir.path().join("work");
            let release = work.join("release");
            let provider = Scripted::new([]);
            let driven = driven_with_background(
                Arc::clone(&provider),
                Arc::new(Ended::default()),
                dir.path().to_path_buf(),
            );
            let background = driven.background();
            background
                .start("build", &wait_argv(&release), &work)
                .await
                .unwrap();
            background.wake(BackgroundWake::All).await.unwrap();

            tokio::time::timeout(
                Duration::from_secs(5),
                driven.closer.close(EndReason::Completed),
            )
            .await
            .expect("the session closes")
            .expect("nothing failed on the way out");
            let error = background.wake(BackgroundWake::All).await.unwrap_err();
            assert!(
                matches!(&error, servo_agent_sdk::Error::Invalid(message) if message.contains("no session is listening")),
                "{error:?}"
            );
            assert!(provider.requests().is_empty());
        }
    }

    #[tokio::test]
    async fn reload_is_refused_while_the_driver_is_busy_or_mid_turn() {
        let hosted = SessionId::from("01J0000000000000000000000A");
        let idle = Arc::new(Idle::default());
        let (calls, _mailbox) = mpsc::unbounded_channel();
        let driven = Driven {
            aside: AsideSeed::default(),
            approvals: Arc::default(),
            hosted: Arc::new(Hosted(hosted.clone())),
            calls,
            fanout: Fanout::new(
                Arc::new(DiscardEvents),
                Arc::new(DiscardEvents),
                8,
                Vec::new(),
            ),
            idle: Arc::clone(&idle),
        };
        idle.begin();
        let refused = driven
            .reload()
            .await
            .expect_err("a busy driver refuses reload");
        assert!(
            matches!(&refused, Error::Invalid(message) if message.contains("the session is busy")),
            "{refused:?}"
        );
        idle.finish(None);

        let mut queue = std::collections::VecDeque::new();
        let (reply, mut answered) = oneshot::channel();
        let held = serve_while_running(
            Call::Reload { reply },
            &CancellationToken::new(),
            &std::sync::atomic::AtomicU8::new(0),
            &Ids::new(),
            &mut queue,
            &Steering::default(),
            &Idle::default(),
        );
        assert!(held.is_none(), "a reload is refused rather than queued");
        assert!(queue.is_empty());
        let answer = answered.try_recv().expect("the reload is answered at once");
        assert!(
            matches!(&answer, Err(Error::Invalid(message)) if message.contains("the session is busy")),
            "{answer:?}"
        );
    }
}
