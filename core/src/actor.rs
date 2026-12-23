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
    AgentInfo, AgentLoad, BackgroundProcesses, BackgroundWakeEvent, CallId, ChildHandle, ChildSpec,
    Delivery, EndReason, Error, EventStream, Input, ModelInfo, QuestionId, QuestionReply,
    ReasoningInfo, ReplyEnd, Result, SessionDriver, SessionError, SessionHandle, SessionOps,
    SessionRef, Spawned, TurnOutcome, WakeTrigger,
};
use servo_agent_sdk::{SessionId, SessionSnapshot, TurnId, TurnReason};
use tokio::sync::{Notify, mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use servo_agent_sdk::{ApprovalDecision, ApprovalId, ApprovalReport};

use crate::agents::{Doorbell, Stop};
use crate::aside::AsideSeed;
use crate::background::wake_prompt;
use crate::child::{Children, SharedContext, answer_since, answered, end_reason};
use crate::events::{Fanout, SinkError};
use crate::session::Approvals;
use crate::session::{Ids, Session, check_attachments, keep_attachments};
use crate::steer::{Steered, Steering};

/// What a frontend asks the task that owns the session.
enum Call {
    /// A turn, named before it runs so the caller can report it.
    Send {
        input: Input,
        reply: oneshot::Sender<Result<TurnId>>,
    },
    /// Input for the turn that is running, or a turn of its own when none can read it.
    Steer {
        input: Steered,
        reply: oneshot::Sender<Result<Delivery>>,
    },
    /// A turn whose answer the caller wants, rather than its name.
    Ask {
        task: String,
        reply: mpsc::UnboundedSender<Result<Answered>>,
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
    /// Agents this session started ended, and what they answered is in its mail.
    Mail,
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
    idle: Arc<Idle>,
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

    /// Run a settled job's wake as a developer turn, as the session does on its
    /// own, for an owner that has taken over the background wake listener to
    /// decide when. Nothing runs once the session has ended.
    pub fn wake(&self, event: &BackgroundWakeEvent) {
        deliver_wake(&self.calls, &self.idle, event);
    }

    /// Wait for a turn the session takes by itself to end, such as one that reads an
    /// agent's answer. `seen` is the last turn the caller knows of. `None` once there
    /// is none to wait for: the session has ended, or it is idle and `waiting` says
    /// nothing it started has anything more to say.
    pub async fn next_turn(
        &self,
        seen: Option<&TurnId>,
        waiting: impl Fn() -> bool,
    ) -> Option<TurnOutcome> {
        loop {
            let notified = self.idle.notify.notified();
            futures::pin_mut!(notified);
            notified.as_mut().enable();
            // Asked first: what has nothing more to say has counted its turn by then.
            let waits = waiting();
            {
                let state = self.idle.state();
                if state.ended {
                    return None;
                }
                if state.busy == 0 {
                    let last = state.last.as_ref();
                    if last.map(|last| &last.turn_id) != seen {
                        return last.cloned();
                    }
                    if !waits {
                        return None;
                    }
                }
            }
            let _ = tokio::time::timeout(RECHECK, notified).await;
        }
    }

    /// The first write the session's log refused, as of the last turn that ended
    /// or the close.
    #[must_use]
    pub fn log_failure(&self) -> Option<SinkError> {
        self.idle.state().lost.clone()
    }

    /// Whether `error`, from [`close`](Self::close), says nothing but what
    /// [`log_failure`](Self::log_failure) already does.
    #[must_use]
    pub fn is_log_failure(&self, error: &Error) -> bool {
        self.log_failure()
            .is_some_and(|failure| *error == unlogged(failure))
    }
}

/// A session that was opened and is now driven by its own task.
#[derive(Debug)]
pub struct Started {
    /// The handle a frontend drives it with.
    pub session: Arc<dyn SessionHandle>,
    /// The way its manager ends it.
    pub closer: Closer,
    /// The concrete driver, for a caller that needs how an answer ended.
    driver: Arc<Driven>,
}

impl Started {
    /// Ask this session, keeping how its answer ended.
    pub(crate) async fn ask_detailed(&self, task: &str) -> Result<Answered> {
        self.driver.ask_detailed(task).await
    }

    /// Give the session `text`, in the turn that is running or as one of its own.
    /// `false` when it has ended and will read nothing more, which is decided under
    /// the lock [`end_if_quiet`](Self::end_if_quiet) ends it under.
    pub(crate) async fn tell(&self, text: &str) -> Result<bool> {
        let idle = &self.driver.idle;
        if !idle.begin_if_open() {
            return Ok(false);
        }
        let (reply, answer) = oneshot::channel();
        let input = Steered::plain(Input::new(text));
        if self
            .driver
            .calls
            .send(Call::Steer { input, reply })
            .is_err()
        {
            idle.finish(None);
            return Ok(false);
        }
        match answer.await {
            Ok(answered) => answered.map(|_| true),
            // Dropped unread by a session that ended first.
            Err(_) => {
                idle.finish(None);
                Ok(false)
            }
        }
    }

    /// Wait until no turn is running or queued, and say how the last one ended.
    pub(crate) async fn settled(&self) -> Settled {
        self.driver.idle.settled().await
    }

    /// Whether a turn is running or queued.
    pub(crate) fn busy(&self) -> bool {
        self.driver.idle.busy() > 0
    }

    /// The turn that ended last.
    pub(crate) fn last_turn(&self) -> Option<TurnId> {
        self.driver.idle.last_turn()
    }

    /// End the session's intake if it has nothing left to do: no turn, none that
    /// ended after `judged`, and none of what `quiet` looks for. Whoever tells it
    /// something afterwards is told it has ended.
    pub(crate) fn end_if_quiet(
        &self,
        judged: Option<&TurnId>,
        quiet: impl FnOnce() -> bool,
    ) -> bool {
        self.driver.idle.end_if_quiet(judged, quiet)
    }

    /// Wait for something about the session to change after `look` found it
    /// unfinished. `look` runs with the wait already armed, so a change in between
    /// is not missed.
    pub(crate) async fn until<T>(&self, mut look: impl FnMut() -> Option<T>) -> T {
        loop {
            let notified = self.driver.idle.notify.notified();
            futures::pin_mut!(notified);
            notified.as_mut().enable();
            if let Some(found) = look() {
                return found;
            }
            // An armed job wake finishes a moment after the turn it started, and
            // says nothing when it does.
            let _ = tokio::time::timeout(RECHECK, notified).await;
        }
    }
}

/// How often a session that waits on its jobs is looked at again.
const RECHECK: std::time::Duration = std::time::Duration::from_millis(100);

/// How a session stands once nothing runs in it.
#[derive(Clone, Debug)]
pub(crate) struct Settled {
    /// The turn that ended last.
    pub(crate) last: Option<TurnOutcome>,
    /// Why that turn failed, when it did.
    pub(crate) error: Option<String>,
    /// The session has ended, whether or not that turn did.
    pub(crate) ended: bool,
}

/// Rings a session that has mail by sending it the turn that reads it.
struct MailBell {
    calls: mpsc::WeakUnboundedSender<Call>,
    idle: Arc<Idle>,
}

impl Doorbell for MailBell {
    fn hold(&self) -> bool {
        self.idle.begin_if_open()
    }

    fn ring(&self) {
        let sent = self
            .calls
            .upgrade()
            .is_some_and(|calls| calls.send(Call::Mail).is_ok());
        if !sent {
            self.idle.finish(None);
        }
    }

    fn stir(&self) {
        self.idle.notify.notify_waiters();
    }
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
    hosted: Arc<dyn SessionOps>,
    children: Children,
    fanout: Arc<Fanout>,
) -> Started {
    launch(session, hosted, children, Some(fanout), true, None).0
}

/// Start the driver task for `session` and hand back the handle and the task
/// that runs it, so a child's supervisor can observe how its driver ended.
pub(crate) fn launch(
    session: Session,
    hosted: Arc<dyn SessionOps>,
    children: Children,
    fanout: Option<Arc<Fanout>>,
    shutdown_children: bool,
    interrupt: Option<CancellationToken>,
) -> (Started, tokio::task::JoinHandle<Option<Error>>) {
    let ids = session.ids();
    let approvals = session.approvals();
    let aside = session.aside_seed();
    let published = session.shared_context().unwrap_or_default();
    let (calls, mailbox) = mpsc::unbounded_channel();
    let idle = Arc::new(Idle::default());
    if let Some(background) = session.background() {
        let calls = calls.downgrade();
        let idle = Arc::clone(&idle);
        background.set_wake_listener(Some(Arc::new(move |event| {
            deliver_wake(&calls, &idle, &event);
        })));
    }
    let mail = session.agents().mail().clone();
    mail.set_doorbell(Some(Arc::new(MailBell {
        calls: calls.downgrade(),
        idle: Arc::clone(&idle),
    })));
    // On the session's own runtime even when a child is being built from a
    // command, which runs on the invocation runtime: the driver of that child is
    // the session, so it is supervised where the parent's close and the watcher
    // that answers ctrl-c are polled rather than beside them.
    let driver = children.spawn_driver(drive(
        session,
        ids,
        children.clone(),
        mailbox,
        Arc::clone(&idle),
        fanout.clone(),
        shutdown_children,
        interrupt,
    ));
    let closer = Closer {
        calls: calls.downgrade(),
        idle: Arc::clone(&idle),
    };
    let driver_handle = Arc::new(Driven {
        approvals,
        aside,
        published,
        hosted,
        calls,
        fanout,
        idle,
    });
    let started = Started {
        session: driver_handle.clone(),
        closer,
        driver: driver_handle,
    };
    (started, driver)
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
    hosted: Arc<dyn SessionOps>,
    /// What the session publishes for a reader that cannot ask it.
    published: SharedContext,
    calls: mpsc::UnboundedSender<Call>,
    fanout: Option<Arc<Fanout>>,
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
impl SessionRef for Driven {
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
}

/// The answer a finished turn gave, with how that answer ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Answered {
    pub(crate) text: String,
    pub(crate) end: ReplyEnd,
}

impl Driven {
    /// Check and store a steered input's files, here rather than in the task that
    /// owns the session: the turn that is running holds it, and the caller is
    /// owed a refusal before it hears the input was delivered.
    ///
    /// The session publishes what the check reads whenever it changes, and a model
    /// switch or a reload waits for the running turn, so the turn that reads the
    /// input normally asks the model it was checked against. One that lands while
    /// the files are being written leaves the request a note in place of a file
    /// the new model refuses, as for any file already in the transcript.
    async fn accept(&self, input: Input) -> Result<Steered> {
        if input.attachments.is_empty() {
            return Ok(Steered::plain(input));
        }
        let seed = self.aside.get().ok_or_else(|| gone(&self.hosted.id()))?;
        let blobs = seed
            .blobs
            .map(|store| store.upgrade().ok_or_else(|| gone(&self.hosted.id())))
            .transpose()?;
        let files = keep_attachments(&seed.settings, blobs, input.attachments.clone())
            .await?
            .into_iter()
            .map(|(part, ..)| part)
            .collect();
        Ok(Steered { input, files })
    }

    /// Ask, keeping how the answer ended: a child's opening turn reports
    /// truncation and interruption differently from a plain complete reply.
    pub(crate) async fn ask_detailed(&self, task: &str) -> Result<Answered> {
        // Through the mailbox like a send: the session the handle was built with is
        // the one seen by a command running inside it, and that one can never ask.
        // Refused before the turn is counted, for the same reason a send is.
        reached_itself(&self.hosted.id())?;
        self.idle.begin();
        let (reply, mut answer) = mpsc::unbounded_channel();
        if self
            .calls
            .send(Call::Ask {
                task: task.to_owned(),
                reply,
            })
            .is_err()
        {
            self.idle.finish(None);
            return Err(Error::Other(format!(
                "session {} is gone",
                self.hosted.id()
            )));
        }
        match answer.recv().await {
            Some(answered) => answered,
            None => {
                self.idle.finish(None);
                Err(Error::Other(format!(
                    "session {} is gone",
                    self.hosted.id()
                )))
            }
        }
    }
}

#[async_trait]
impl SessionOps for Driven {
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

    async fn spawn(&self, spec: ChildSpec) -> Result<Spawned> {
        self.hosted.spawn(spec).await
    }

    async fn start_child(&self, spec: ChildSpec) -> Result<Arc<dyn ChildHandle>> {
        self.hosted.start_child(spec).await
    }

    async fn agents(&self) -> Result<Vec<AgentInfo>> {
        self.hosted.agents().await
    }

    async fn agent(&self, id: &str) -> Result<Option<Arc<dyn ChildHandle>>> {
        self.hosted.agent(id).await
    }

    fn agent_load(&self) -> AgentLoad {
        self.hosted.agent_load()
    }

    fn read_only(&self) -> bool {
        self.hosted.read_only()
    }

    async fn context(&self) -> Result<servo_agent_sdk::ContextInfo> {
        self.hosted.context().await
    }

    async fn edit_context(&self, edit: servo_agent_sdk::ContextEdit) -> Result<()> {
        self.hosted.edit_context(edit).await
    }

    // The same hosted handle: a name is a record in the log, not a call the turn
    // that is running has to answer.
    async fn rename(&self, title: &str) -> Result<()> {
        self.hosted.rename(title).await
    }

    async fn context_text(&self, ids: &[servo_agent_sdk::MsgId]) -> Result<String> {
        self.hosted.context_text(ids).await
    }
}

#[async_trait]
impl SessionDriver for Driven {
    async fn ask(&self, task: &str) -> Result<String> {
        self.ask_detailed(task).await.map(|answered| answered.text)
    }

    async fn send(&self, input: Input) -> Result<TurnId> {
        // Refused before the turn is counted: a command that reaches back for the
        // session it runs inside would otherwise queue a second turn behind the
        // one waiting for it, and leave the count saying a turn it never started.
        reached_itself(&self.hosted.id())?;
        // Counted before the message is sent: a frontend that sends twice and then
        // waits for idle is waiting for both turns, not just the one that started.
        self.idle.begin();
        let (reply, answer) = oneshot::channel();
        if self.calls.send(Call::Send { input, reply }).is_err() {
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

    async fn steer(&self, input: Input) -> Result<Delivery> {
        // Refused and counted for the reasons a send is. The count is released
        // again by the task that owns the session when the input is steered, because
        // the turn it joins is already holding the one that keeps the session busy.
        reached_itself(&self.hosted.id())?;
        let input = self.accept(input).await?;
        self.idle.begin();
        let (reply, answer) = oneshot::channel();
        if self.calls.send(Call::Steer { input, reply }).is_err() {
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

    async fn ephemeral_fork(&self) -> Result<Arc<dyn SessionHandle>> {
        // A handle outlives a close, and what the session published outlives it
        // too: without this a closed session could still be asked things.
        if self.idle.ended() {
            return Err(gone(&self.hosted.id()));
        }
        self.aside.fork(
            &self
                .fanout
                .as_ref()
                .expect("a forked session has an event fanout")
                .committed(),
        )
    }

    // The same published cell as the context: what the next request carries is
    // read, not asked for, so it answers while a turn runs.
    async fn system_prompt(&self) -> Result<servo_agent_sdk::PromptReport> {
        self.published.prompt().ok_or_else(|| {
            Error::Other("the session has not published its system prompt".to_owned())
        })
    }

    // From the committed events the fanout keeps and the log on disk, never from the
    // session the turn that is running owns, so it answers while a turn runs.
    async fn inspect(&self) -> Result<servo_agent_sdk::Inspection> {
        let Some(fanout) = &self.fanout else {
            return Err(Error::Other(
                "this session handle cannot be inspected".to_owned(),
            ));
        };
        Ok(crate::inspect::inspect_fanout(fanout).await)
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

    async fn subscribe(&self, since: Option<u64>) -> Result<EventStream> {
        self.fanout
            .as_ref()
            .map(|fanout| fanout.subscribe(since))
            .ok_or_else(|| Error::Invalid("this session has no event stream".to_owned()))
    }

    // Through the hosted handle, not the mailbox: the session's task owns the
    // transcript while a turn runs, and the context a command reads is what the
    // session published for exactly that reason. A frontend asking while idle
    // reads the same cell, and an edit is a record in the log either way.

    async fn snapshot(&self) -> Result<SessionSnapshot> {
        // From the events already written rather than from the session itself,
        // which the turn that is running owns for as long as it runs.
        self.fanout
            .as_ref()
            .map(|fanout| fanout.snapshot())
            .ok_or_else(|| Error::Invalid("this session has no event stream".to_owned()))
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
        return Err(SessionError::Reentrant(format!(
            "session {hosted} is running the command that asked"
        ))
        .into());
    }
    Ok(())
}

fn gone(what: &impl fmt::Display) -> Error {
    Error::Other(format!("{what} is no longer running"))
}

/// A turn waiting for the one before it.
///
/// The id was handed back when the turn was queued, so a frontend that sends
/// while another turn runs is not held until its own turn starts. A send that
/// will open the next turn is answered once that turn has started instead.
struct Pending {
    turn: TurnId,
    input: Input,
    source: TurnSource,
    /// The caller waiting for this turn's answer, when it asked rather than sent.
    answer: Option<mpsc::UnboundedSender<Result<Answered>>>,
    /// The caller of the send that opens this turn, waiting for it to start.
    start: Option<oneshot::Sender<Result<TurnId>>>,
}

/// Who supplied the input a queued turn will run.
///
/// A person's input opens a user message. A wake the harness scheduled names
/// settled background jobs, so it is a developer message: the model reads it,
/// but hooks and title derivation do not mistake it for someone typing.
#[derive(Clone)]
enum TurnSource {
    User,
    Developer {
        trigger: Option<WakeTrigger>,
    },
    /// What the session's agents answered, read from its mail as the turn starts.
    Mail,
}

/// Queue a turn and hand its id back at once.
fn enqueue(
    input: Input,
    ids: &Ids,
    queue: &mut VecDeque<Pending>,
    reply: oneshot::Sender<Result<TurnId>>,
) {
    let turn = queued(input, ids, queue, TurnSource::User);
    let _ = reply.send(Ok(turn));
}

/// Queue the turn that opens the session's next run: its sender hears the id
/// once the turn's start is in the log.
fn enqueue_next(
    input: Input,
    ids: &Ids,
    queue: &mut VecDeque<Pending>,
    reply: oneshot::Sender<Result<TurnId>>,
) {
    queue.push_back(Pending {
        turn: TurnId::from(ids.next("turn")),
        input,
        source: TurnSource::User,
        answer: None,
        start: Some(reply),
    });
}

/// Queue steered input as a turn of its own, because no running turn can read it:
/// the session is idle, or the turn has already decided its last reply.
fn enqueue_steered(
    input: Input,
    ids: &Ids,
    queue: &mut VecDeque<Pending>,
    reply: oneshot::Sender<Result<Delivery>>,
) {
    let turn = queued(input, ids, queue, TurnSource::User);
    let _ = reply.send(Ok(Delivery::Queued(turn)));
}

/// Put `input` at the back of the queue and name the turn it will run as.
fn queued(input: Input, ids: &Ids, queue: &mut VecDeque<Pending>, source: TurnSource) -> TurnId {
    let turn = TurnId::from(ids.next("turn"));
    queue.push_back(Pending {
        turn: turn.clone(),
        input,
        source,
        answer: None,
        start: None,
    });
    turn
}

/// Queue a turn the session woke itself for. Its idle count was taken before
/// the call was sent, so it is not taken again here.
fn enqueue_wake(input: String, trigger: WakeTrigger, ids: &Ids, queue: &mut VecDeque<Pending>) {
    let _ = queued(
        Input::new(input),
        ids,
        queue,
        TurnSource::Developer {
            trigger: Some(trigger),
        },
    );
}

/// Queue a turn that reads the session's mail. Its idle count was taken when the
/// mail arrived. By the time it is its turn the mail may have been read by the turn
/// before it, and then it is not run.
fn enqueue_mail(ids: &Ids, queue: &mut VecDeque<Pending>) {
    let _ = queued(Input::new(String::new()), ids, queue, TurnSource::Mail);
}

/// Queue a turn whose caller waits for the answer instead of the name.
fn enqueue_ask(
    task: String,
    ids: &Ids,
    queue: &mut VecDeque<Pending>,
    reply: mpsc::UnboundedSender<Result<Answered>>,
) {
    let turn = TurnId::from(ids.next("turn"));
    queue.push_back(Pending {
        turn,
        input: Input::new(task),
        source: TurnSource::User,
        answer: Some(reply),
        start: None,
    });
}

/// Whether a frontend is waiting on the session being idle.
#[derive(Default)]
struct IdleState {
    /// Turns sent and not finished: one running, the rest queued behind it.
    busy: u32,
    /// The turn that ended last, which is what a waiting frontend is owed.
    last: Option<TurnOutcome>,
    /// Why that turn failed, when it did.
    error: Option<String>,
    /// The session has ended and will run no more turn.
    ended: bool,
    /// The first write the log refused, kept where an owner can still read it
    /// once the session it happened to is gone.
    lost: Option<SinkError>,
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

    fn note_failure(&self, failure: Option<SinkError>) {
        if failure.is_some() {
            self.state().lost = failure;
        }
    }

    /// Nothing more will run, so a waiter is told rather than given the turn
    /// that ended before it.
    fn end(&self) {
        self.state().ended = true;
        self.notify.notify_waiters();
    }

    fn note_error(&self, error: Option<String>) {
        self.state().error = error;
    }

    /// Nothing more will run if nothing is running and `quiet` agrees, both looked
    /// at under the one lock that lets anything new in.
    fn end_if_quiet(&self, judged: Option<&TurnId>, quiet: impl FnOnce() -> bool) -> bool {
        let mut state = self.state();
        let last = state.last.as_ref().map(|last| &last.turn_id);
        if state.busy > 0 || state.ended || last != judged || !quiet() {
            return false;
        }
        state.ended = true;
        drop(state);
        self.notify.notify_waiters();
        true
    }

    fn last_turn(&self) -> Option<TurnId> {
        self.state().last.as_ref().map(|last| last.turn_id.clone())
    }

    async fn settled(&self) -> Settled {
        loop {
            let notified = self.notify.notified();
            futures::pin_mut!(notified);
            notified.as_mut().enable();
            {
                let state = self.state();
                if state.ended || state.busy == 0 {
                    return Settled {
                        last: state.last.clone(),
                        error: state.error.clone(),
                        ended: state.ended,
                    };
                }
            }
            notified.await;
        }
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
    fanout: Option<Arc<Fanout>>,
    background: Option<Arc<crate::Background>>,
    mail: crate::agents::Mail,
}

impl Drop for LastWords {
    fn drop(&mut self) {
        if let Some(background) = &self.background {
            background.set_wake_listener(None);
        }
        self.mail.set_doorbell(None);
        self.idle.end();
        if let Some(fanout) = &self.fanout {
            fanout.release();
        }
    }
}

/// Take every turn the frontend sends, one at a time, until the session ends.
#[allow(clippy::too_many_arguments)]
async fn drive(
    mut session: Session,
    ids: Ids,
    children: Children,
    mut calls: mpsc::UnboundedReceiver<Call>,
    idle: Arc<Idle>,
    fanout: Option<Arc<Fanout>>,
    shutdown_children: bool,
    interrupt: Option<CancellationToken>,
) -> Option<Error> {
    // Dropped however this task leaves: the body below catches an unwind, but the
    // teardown that follows it can unwind too, and a frontend still holding a
    // handle must not be left waiting on a session that will never end.
    let _last_words = LastWords {
        idle: Arc::clone(&idle),
        fanout: fanout.clone(),
        background: session.background(),
        mail: session.agents().mail().clone(),
    };
    let mut queue: VecDeque<Pending> = VecDeque::new();
    let seed = session.aside_seed();
    let steering = session
        .steering()
        .checking(Arc::new(move |input: &Input| match seed.get() {
            Some(seed) => check_attachments(&seed.settings, &input.attachments).map(drop),
            None => Ok(()),
        }));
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
            interrupt.as_ref(),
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
                failure: Some(Error::Other(format!(
                    "session {} panicked during a turn",
                    session.id()
                ))),
            }
        }
    };
    end(
        fanout.as_deref(),
        session,
        closing,
        &children,
        &mut queue,
        &idle,
        shutdown_children,
    )
    .await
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
#[allow(clippy::too_many_arguments)]
async fn turns(
    session: &mut Session,
    ids: &Ids,
    mailbox: &mut Mailbox<'_>,
    queue: &mut VecDeque<Pending>,
    idle: &Idle,
    steering: &Steering,
    interrupt: Option<&CancellationToken>,
) -> Closing {
    let mut last = TurnReason::Completed;
    loop {
        while queue.is_empty() {
            let call = match interrupt {
                Some(token) => {
                    tokio::select! {
                        biased;
                        () = token.cancelled() => {
                            return Closing {
                                reason: EndReason::Interrupted,
                                ack: None,
                                failure: None,
                            };
                        }
                        call = mailbox.calls.recv() => call,
                    }
                }
                None => mailbox.calls.recv().await,
            };
            let Some(call) = call else {
                // Every handle is gone: nothing is left to report an ending to.
                return Closing {
                    reason: end_reason(last),
                    ack: None,
                    failure: None,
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
        // An ask nobody is waiting on any more is not a turn to start for
        // nothing: the asker dropped its receiver before its turn came up.
        if pending
            .answer
            .as_ref()
            .is_some_and(|reply| reply.is_closed())
        {
            idle.finish(None);
            continue;
        }
        if matches!(pending.source, TurnSource::Mail) && !session.agents().mail().waiting() {
            idle.finish(None);
            continue;
        }
        match run(
            session, pending, ids, mailbox, queue, idle, steering, interrupt,
        )
        .await
        {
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
                                failure: None,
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
                    failure: None,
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
    interrupt: Option<&CancellationToken>,
) -> Ran {
    let Pending {
        turn,
        input,
        source,
        answer,
        start,
    } = pending;
    if let Some(reply) = start {
        let started = turn.clone();
        session.on_turn_started(move |outcome| {
            let _ = reply.send(outcome.map(|()| started));
        });
    }
    let cancel = CancellationToken::new();
    let cancel_source = session.cancel_source();
    cancel_source.store(0, std::sync::atomic::Ordering::Relaxed);
    let before = session.entries().len();
    // Open before the turn is first polled: a steer that is already in the mailbox
    // when this turn is picked up is answered by the select below, possibly ahead of
    // the turn's own first step, and an inbox not yet open would send it to the queue.
    steering.open(turn.clone());

    let mut left = false;
    let mut abandoned = false;
    let mut interrupted = false;
    let outcome = {
        let sending = async {
            match source {
                TurnSource::User => {
                    session
                        .send_as_with(turn.clone(), &input.text, input.attachments, &cancel)
                        .await
                }
                TurnSource::Developer { trigger } => {
                    session
                        .send_developer_as(turn.clone(), &input.text, trigger, &cancel)
                        .await
                }
                TurnSource::Mail => session.read_mail_as(turn.clone(), &cancel).await,
            }
        };
        let dropped = async {
            match &answer {
                Some(reply) => reply.closed().await,
                None => std::future::pending::<()>().await,
            }
        };
        futures::pin_mut!(sending);
        futures::pin_mut!(dropped);
        loop {
            if left || abandoned {
                break futures::FutureExt::catch_unwind(std::panic::AssertUnwindSafe(
                    sending.as_mut(),
                ))
                .await;
            }
            let polling =
                futures::FutureExt::catch_unwind(std::panic::AssertUnwindSafe(sending.as_mut()));
            futures::pin_mut!(polling);
            tokio::select! {
                // The turn is tried first: an answer that is ready in the same
                // poll its asker gives up is a finished turn, not an abandoned one.
                biased;
                done = &mut polling => break done,
                _ = &mut dropped, if !abandoned && answer.is_some() => {
                    // The asker went away before the turn finished: stop it
                    // instead of running a turn to an answer nobody will read.
                    abandoned = true;
                    cancel.cancel();
                }
                () = async {
                    match interrupt {
                        Some(token) => token.cancelled().await,
                        None => std::future::pending::<()>().await,
                    }
                }, if interrupt.is_some() && !left && !interrupted => {
                    interrupted = true;
                    cancel.cancel();
                }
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
    let outcome = match outcome {
        Ok(outcome) => outcome,
        Err(_) => {
            // A turn that unwound is stopped where it is: the log is told the turn
            // is abandoned and the session ends on an error, while the caller that
            // asked still hears the panic rather than waiting on a closed session.
            session.abandon_turn().await;
            let error = Error::Other(format!("session {} panicked during its turn", session.id()));
            if let Some(reply) = answer {
                let _ = reply.send(Err(error.clone()));
            }
            return Ran::End(Closing {
                reason: EndReason::Error,
                ack: owed(mailbox.deferred),
                failure: Some(error),
            });
        }
    };
    let truncated = session.last_reply_truncated();
    let refused = session.last_reply_refused();
    // Input steered into this turn that it ended without reading, because it was
    // interrupted, failed, or stopped before its next round, is a turn of its own
    // now. It runs ahead of what queued behind this turn and in the order it was
    // typed, and it is counted before this turn's own count is released so that a
    // waiter is never told the session is idle between the two.
    let steered = if interrupted {
        Vec::new()
    } else {
        steering.close()
    };
    for Steered { input, .. } in steered.into_iter().rev() {
        let turn_id = TurnId::from(ids.next("turn"));
        session
            .emitter()
            .transient(servo_agent_sdk::TransientPayload::SteeringRequeued {
                from_turn: turn.clone(),
                turn_id: turn_id.clone(),
            });
        idle.begin();
        queue.push_front(Pending {
            turn: turn_id,
            input,
            source: TurnSource::User,
            answer: None,
            start: None,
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
                .commit(servo_agent_sdk::CommittedPayload::Warning {
                    code: "turn.failed".to_owned(),
                    message: error.to_string(),
                    hint: Some(
                        "check the model and provider settings, then retry the prompt".to_owned(),
                    ),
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
    let said = answer_since(session.entries(), before);
    let finished = TurnOutcome::new(turn, reason, said.clone().unwrap_or_default());
    // Before the count is released: an owner woken by it reads this next.
    idle.note_failure(session.log_failure());
    idle.note_error(outcome.as_ref().err().map(ToString::to_string));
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
            Ok(_) => answered(session.id(), said, reason).map(|text| Answered {
                text,
                end: reply_end(reason, truncated, refused),
            }),
            Err(error) => Err(error),
        };
        let _ = reply.send(answer);
    }
    if interrupted {
        return Ran::End(Closing {
            reason: EndReason::Interrupted,
            ack: None,
            failure: None,
        });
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

/// How an answer ended, for a caller that needs to tell a complete reply from
/// one a limit cut or an interrupt stopped.
fn reply_end(reason: TurnReason, truncated: bool, refused: bool) -> ReplyEnd {
    match reason {
        TurnReason::Completed if refused => ReplyEnd::Refused,
        TurnReason::Completed if truncated => ReplyEnd::Truncated,
        TurnReason::Completed => ReplyEnd::Complete,
        _ => ReplyEnd::Interrupted,
    }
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
            if let Err(error) = steering.admit(&input.input) {
                idle.finish(None);
                let _ = reply.send(Err(error));
                return None;
            }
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
                Err(steered) => enqueue_steered(steered.input, ids, queue, reply),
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
        Call::Mail => {
            enqueue_mail(ids, queue);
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
                failure: None,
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
            let _ = reply.send(
                result.map(|choice| ModelInfo::new(choice.provider, choice.model, choice.api)),
            );
            finish_idle(mailbox, session, ids, queue, idle, steering, left, false).await
        }
        Call::Steer { input, reply } => match steering.admit(&input.input) {
            Ok(()) => serve(Call::Steer { input, reply }, session, ids, queue).await,
            Err(error) => {
                idle.finish(None);
                let _ = reply.send(Err(error));
                Served::Continue
            }
        },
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
            failure: None,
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
            if queue.is_empty() {
                enqueue_next(input, ids, queue, reply);
            } else {
                enqueue(input, ids, queue, reply);
            }
            Served::Continue
        }
        // Nothing is running to steer, so the input is a turn of its own.
        Call::Steer { input, reply } => {
            enqueue_steered(input.input, ids, queue, reply);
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
            let result = session
                .set_model(&spec)
                .await
                .map(|choice| ModelInfo::new(choice.provider, choice.model, choice.api));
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
        Call::Mail => {
            enqueue_mail(ids, queue);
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
            failure: None,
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
    /// Why the driver is ending when it caught an unwind in a turn it could
    /// name, reported to whoever supervises it after teardown.
    failure: Option<Error>,
}

/// End the session, let go of what it held, and tell the closer how it went.
#[allow(clippy::too_many_arguments)]
async fn end(
    fanout: Option<&Fanout>,
    mut session: Session,
    closing: Closing,
    children: &Children,
    queue: &mut VecDeque<Pending>,
    idle: &Idle,
    shutdown_children: bool,
) -> Option<Error> {
    if let Some(background) = session.background() {
        background.set_wake_listener(None);
    }
    session.agents().mail().set_doorbell(None);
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
    let ended = teardown(&mut session, closing.reason, children, shutdown_children).await;
    idle.note_failure(session.log_failure());
    // The session is over, so what a frontend still holds of it -- its read
    // history, and the writer behind the log -- must not outlive it: a retained
    // handle that kept the log's lock would stop the session being resumed.
    if let Some(fanout) = fanout {
        fanout.release();
    }
    // The session's own settings hold the open handle on its directory, and that
    // handle is the lock. Dropping it before the closer is woken is what lets a
    // resume issued straight after `close().await` open the session rather than
    // find it locked.
    drop(session);
    let failed = closing.failure.or_else(|| ended.clone().err());
    if let Some(ack) = closing.ack {
        let _ = ack.send(ended);
    }
    failed
}

/// Shut the children down, run the session's end hooks, and report the first
/// failure on the way out.
async fn teardown(
    session: &mut Session,
    reason: EndReason,
    children: &Children,
    shutdown_children: bool,
) -> Result<()> {
    // Agents first of all: ending one writes to this session's log and may commit
    // the work it left behind, which takes both of them still being whole.
    session
        .agents()
        .stop_all(if shutdown_children || children.is_stopping() {
            Stop::Exiting
        } else {
            Stop::ParentEnded
        })
        .await;
    // Children next: a child is the parent's to clean up, and a driver left
    // behind is a `session.end` hook that never ran. A child does not own the
    // process's other children, so it ends only itself.
    let mut failure = if shutdown_children {
        children.shutdown().await
    } else {
        None
    };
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
mod tests;
