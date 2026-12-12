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
use servo_plugin_api::{
    ChildSpec, EndReason, Error, EventStream, ModelInfo, Result, SessionHandle, Spawned,
    TurnOutcome,
};
use servo_protocol::{SessionId, SessionSnapshot, TurnId, TurnReason};
use tokio::sync::{Notify, mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::child::{Children, answer_since, end_reason};
use crate::events::{Fanout, SinkError};
use crate::fold::fold;
use crate::session::{Ids, Session};

/// What a frontend asks the task that owns the session.
enum Call {
    /// A turn, named before it runs so the caller can report it.
    Send {
        input: String,
        reply: oneshot::Sender<Result<TurnId>>,
    },
    /// Cancel the turn that is running, if one is.
    Interrupt { reply: oneshot::Sender<Result<()>> },
    /// Ask another model, from the end of the turn that is running.
    SetModel {
        spec: String,
        reply: oneshot::Sender<Result<ModelInfo>>,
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
    let (calls, mailbox) = mpsc::unbounded_channel();
    let idle = Arc::new(Idle::default());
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

    async fn spawn(&self, spec: ChildSpec) -> Result<Spawned> {
        self.hosted.spawn(spec).await
    }

    async fn ask(&self, task: &str) -> Result<String> {
        self.hosted.ask(task).await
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

    async fn subscribe(&self, since: Option<u64>) -> Result<EventStream> {
        Ok(self.fanout.subscribe(since))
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
}

/// Queue a turn and hand its id back at once.
fn enqueue(
    input: String,
    ids: &Ids,
    queue: &mut VecDeque<Pending>,
    reply: oneshot::Sender<Result<TurnId>>,
) {
    let turn = TurnId::from(ids.next("turn"));
    let _ = reply.send(Ok(turn.clone()));
    queue.push_back(Pending { turn, input });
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

    fn busy(&self) -> u32 {
        self.state().busy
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
}

impl Drop for LastWords {
    fn drop(&mut self) {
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
    };
    let mut queue: VecDeque<Pending> = VecDeque::new();
    // A provider that panics -- or anything else on the way through a turn --
    // unwinds the body rather than returning from it, and an unwind would take
    // the task with it: the children it spawned would go on working and the
    // session's own hooks would never run. The unwind is caught so the ending
    // below runs either way, and it becomes the reason the session ended.
    let closed = {
        let serving = turns(&mut session, &ids, &mut calls, &mut queue, &idle);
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
            session.abandon_turn();
            Closing {
                reason: EndReason::Error,
                ack: None,
            }
        }
    };
    end(&fanout, session, closing, &children, &mut queue, &idle).await;
}

/// Run the turns until one of them ends the session, and report why it ended.
///
/// Every way out of the turn loop is this value: the teardown belongs to
/// [`drive`], which is the one place that can promise it runs even when the loop
/// itself unwinds.
async fn turns(
    session: &mut Session,
    ids: &Ids,
    calls: &mut mpsc::UnboundedReceiver<Call>,
    queue: &mut VecDeque<Pending>,
    idle: &Idle,
) -> Closing {
    let mut last = TurnReason::Completed;
    loop {
        while queue.is_empty() {
            let Some(call) = calls.recv().await else {
                // Every handle is gone: nothing is left to report an ending to.
                return Closing {
                    reason: end_reason(last),
                    ack: None,
                };
            };
            if let Served::End(closing) = serve(call, session, ids, queue).await {
                return closing;
            }
        }
        // Idleness was counted when the turn was sent: this turn holds one count,
        // and finishing it releases it.
        let pending = queue.pop_front().expect("the queue is not empty");
        match run(session, pending, ids, calls, queue, idle).await {
            Ran::Turn(reason) => {
                last = reason;
                // What is already waiting is answered before the turn that
                // queued behind this one, because a close does not queue: a
                // frontend that ended the session while this turn finished is
                // not asking to start another, and reading the queue first would
                // start one anyway.
                loop {
                    match calls.try_recv() {
                        Ok(call) => {
                            if let Served::End(closing) = serve(call, session, ids, queue).await {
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
async fn run(
    session: &mut Session,
    pending: Pending,
    ids: &Ids,
    calls: &mut mpsc::UnboundedReceiver<Call>,
    queue: &mut VecDeque<Pending>,
    idle: &Idle,
) -> Ran {
    let Pending { turn, input } = pending;
    let cancel = CancellationToken::new();
    let before = session.messages().len();

    let mut deferred: VecDeque<Call> = VecDeque::new();
    let mut left = false;
    let outcome = {
        let sending = session.send_as(turn.clone(), &input, &cancel);
        futures::pin_mut!(sending);
        loop {
            if left {
                break sending.await;
            }
            tokio::select! {
                done = &mut sending => break done,
                call = calls.recv() => match call {
                    Some(call) => {
                        // While this turn runs, only what needs nothing from the
                        // session is answered: the rest waits its end, because a
                        // model switch mid-turn would change the model under the
                        // request already sent.
                        if let Some(waiting) = serve_while_running(call, &cancel, ids, queue) {
                            deferred.push_back(waiting);
                        }
                    }
                    // The last handle is gone, so nobody will read the answer
                    // or end the session: the turn is stopped rather than run to
                    // completion for no one.
                    None => {
                        left = true;
                        cancel.cancel();
                    }
                },
            }
        }
    };
    let reason = match &outcome {
        Ok(ran) => ran.reason,
        Err(error) => {
            // A model failure is committed as `model.error` before it gets here,
            // but a turn can fail without one -- a reply whose raw bytes could not
            // be written, say -- and then nothing but an exit code would say what
            // went wrong. The warning goes to the log and to whoever is reading.
            session
                .emitter()
                .commit(servo_protocol::EventPayload::Warning {
                    code: "turn.failed".to_owned(),
                    message: error.to_string(),
                });
            TurnReason::Error
        }
    };
    // A close that arrived while this turn ran ends the session instead of running
    // the turn that follows, and a frontend waiting on it has to hear that: the
    // session is marked over before the last count is released, or a `wait_idle`
    // woken by the release would see it still open and be handed this turn.
    // `closing` says where such a close can be waiting, which is not `deferred`
    // alone.
    if closing(&mut deferred, calls) {
        idle.end();
    }
    idle.finish(Some(TurnOutcome {
        turn_id: turn,
        reason,
        text: answer_since(&session.messages(), before).unwrap_or_default(),
    }));
    if left {
        return Ran::Gone(reason);
    }
    // The calls that had to wait are answered in the order they arrived.
    while let Some(call) = deferred.pop_front() {
        if let Served::End(closing) = serve(call, session, ids, queue).await {
            return Ran::End(closing);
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
fn closing(deferred: &mut VecDeque<Call>, calls: &mut mpsc::UnboundedReceiver<Call>) -> bool {
    while let Ok(call) = calls.try_recv() {
        deferred.push_back(call);
    }
    deferred.iter().any(|call| matches!(call, Call::End { .. }))
}

/// Answer a call that arrived while a turn was running, or hand it back to be
/// answered once the turn is over.
fn serve_while_running(
    call: Call,
    cancel: &CancellationToken,
    ids: &Ids,
    queue: &mut VecDeque<Pending>,
) -> Option<Call> {
    match call {
        Call::Interrupt { reply } => {
            // Interrupting an idle turn is not an error, and this one is running.
            cancel.cancel();
            let _ = reply.send(Ok(()));
            None
        }
        Call::Send { input, reply } => {
            enqueue(input, ids, queue, reply);
            None
        }
        // Ending the session also stops the turn it is in the middle of, because
        // a frontend that is closing a session is not asking for the answer.
        Call::End { .. } => {
            cancel.cancel();
            Some(call)
        }
        Call::SetModel { .. } => Some(call),
    }
}

/// What serving a call did.
enum Served {
    /// The session carries on.
    Continue,
    /// The session ends, and the caller that asked for it is owed the result of
    /// the teardown.
    End(Closing),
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
        // Nothing is running, so nothing is cancelled: a frontend's cancel button
        // lands here without knowing what the session was doing.
        Call::Interrupt { reply } => {
            let _ = reply.send(Ok(()));
            Served::Continue
        }
        Call::SetModel { spec, reply } => {
            let _ = reply.send(session.set_model(&spec).map(|choice| ModelInfo {
                provider: choice.provider,
                model: choice.model,
                api: choice.api,
            }));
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
    use std::sync::Arc;

    use async_trait::async_trait;
    use futures::StreamExt;
    use servo_plugin_api::Error;
    use servo_protocol::{SessionId, SessionSnapshot, TurnId, TurnReason};

    use servo_plugin_api::{
        ChildSpec, EventStream, ModelInfo, Result, SessionHandle, Spawned, TurnOutcome,
    };
    use tokio::sync::{mpsc, oneshot};

    use tokio_util::sync::CancellationToken;

    use super::{
        Call, Closer, Driven, EndReason, Fanout, Idle, LastWords, closing, reached_itself,
        serve_while_running,
    };
    use crate::events::DiscardEvents;
    use crate::session::Ids;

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
            hosted: Arc::new(Hosted(hosted.clone())),
            calls,
            fanout: Fanout::new(Arc::new(DiscardEvents), 8, Vec::new()),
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
        idle.finish(Some(TurnOutcome {
            turn_id: TurnId::from("01J0000000000000000000001A"),
            reason: TurnReason::Completed,
            text: String::new(),
        }));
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
        idle.finish(Some(TurnOutcome {
            turn_id: TurnId::from("01J0000000000000000000001A"),
            reason: TurnReason::Completed,
            text: String::new(),
        }));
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
        assert!(!closing(&mut held, &mut mailbox));
        let (reply, _answered) = oneshot::channel();
        calls
            .send(Call::End {
                reason: EndReason::Completed,
                reply,
            })
            .expect("the mailbox is open");
        assert!(closing(&mut held, &mut mailbox));
        assert_eq!(held.len(), 1, "the close is held for the end of this turn");
        drop(calls);
        // Nothing is left behind on a second look: a drained mailbox is not a
        // second close.
        assert!(closing(&mut held, &mut mailbox));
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
        assert!(!closing(&mut held, &mut mailbox));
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
            &Ids::new(),
            &mut queue,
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
        let fanout = Arc::new(Fanout::new(Arc::new(DiscardEvents), 8, Vec::new()));
        let mut stream = fanout.subscribe(None);
        drop(LastWords {
            idle: Arc::clone(&idle),
            fanout: Arc::clone(&fanout),
        });
        let waited = idle.wait(&id).await;
        assert!(matches!(waited, Err(Error::Other(_))), "{waited:?}");
        assert!(
            stream.next().await.is_none(),
            "the stream a frontend was reading ends with the driver"
        );
    }

    /// A command cannot interrupt the session it runs inside either: the turn it
    /// would cancel is the one waiting for it to return.
    #[tokio::test]
    async fn a_command_cannot_interrupt_the_session_it_runs_inside() {
        let hosted = SessionId::from("01J0000000000000000000000A");
        let idle = Arc::new(Idle::default());
        let (calls, _mailbox) = mpsc::unbounded_channel();
        let driven = Driven {
            hosted: Arc::new(Hosted(hosted.clone())),
            calls,
            fanout: Fanout::new(Arc::new(DiscardEvents), 8, Vec::new()),
            idle,
        };
        let refused = crate::child::EXECUTING
            .scope(hosted, async { driven.interrupt().await })
            .await;
        assert!(matches!(refused, Err(Error::Reentrant(_))), "{refused:?}");
    }

    /// Outside a turn nothing is executing, so every wait is allowed.
    #[tokio::test]
    async fn a_frontend_between_turns_is_allowed_to_wait() {
        let hosted = SessionId::from("01J0000000000000000000000A");
        assert!(reached_itself(&hosted).is_ok());
    }
}
