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
use std::fs::File;
use std::io::{self, Read as _, Seek as _, SeekFrom};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::task::{Context, Poll, Waker, ready};

use async_trait::async_trait;
use futures::FutureExt;
use futures::future::BoxFuture;
use servo_agent_plugin_sdk::BackgroundEntryState;
use servo_agent_plugin_sdk::protocol::RunningWorkflow;
use servo_agent_plugin_sdk::protocol::connection::{
    AskSession, HandoffDraft, HandoffTo, OUTPUT_PART_MOST, OutputPart, SessionAnswer, SessionReply,
    SessionWaited, TellSession, WaitForSession,
};
use servo_agent_plugin_sdk::{
    Activity, AgentInfo, AgentLoad, AnswerResult, Attachment, BTW_PURPOSE, BackgroundProcesses,
    BackgroundWakeEvent, BlobRef, CallId, ChangeSet, ChangeSide, ChangeView, ChildHandle,
    ChildSpec, ConfigApplied, ContentPart, Delivery, EndReason, Error, Event, EventPayload,
    EventStream, FileDiff, HistoryPage, HostedJob, HostedWork, Input, JobPost, LineOutcome,
    ModelInfo, PluginLine, Provider, QuestionId, QuestionReply, QueueId, ReasoningInfo, ReplyEnd,
    Result, RunTerms, SessionDriver, SessionEnd, SessionError, SessionHandle, SessionOps,
    SessionRef, SessionWait, Spawned, SpendingReport, Standing, StartRequest, TurnOutcome, Viewed,
    WakeTrigger, WatchFrom, Watched, Withdrawal, display_safe,
};
use servo_agent_plugin_sdk::{SessionId, SessionSnapshot, TurnId, TurnReason};
use tokio::sync::{Notify, mpsc, oneshot, watch};
use tokio_util::sync::CancellationToken;

use servo_agent_plugin_sdk::{ApprovalDecision, ApprovalId, ApprovalReport};
use servo_agent_plugin_sdk::{
    GlobCheck, GrantDecision, GrantId, PermissionAnswer, PermissionCheck, PermissionId,
    PermissionMode, PermissionPattern, PermissionReport,
};

use crate::accounts::SpendingSources;
use crate::agents::{Doorbell, Stop};
use crate::aside::AsideSeed;
use crate::attached_env::AttachedEnv;
use crate::attention::{Attention, Busy, Ended, Watch};
use crate::background::wake_prompt;
use crate::changes::ChangeSources;
use crate::child::{Children, SharedContext, answer_since, answered, end_reason};
use crate::config::OnAskDetached;
use crate::connection::Attendance;
use crate::events::{Fanout, SinkError};
use crate::names;
use crate::outside::check_outside_name;
use crate::permissions::{Permissions, check_glob, check_permissions};
use crate::queue::{Board, Described};
use crate::session::Approvals;
use crate::session::{
    BlobStore, Ids, LastReply, OffersAsked, Providers, RefreshedPermissions, RunTime, Session,
    SessionRefresher, SessionSettings, blocking, check_attachments, keep_attachments,
    stored_attachment,
};
use crate::session::{CancelCause, CancelSource};
use crate::spending::Budget;
use crate::steer::{Accepted, NotTaken, Steering, handed_over, typed_in};

mod held;
pub(crate) mod own_work;

pub use held::Held;
pub(crate) use own_work::OwnWork;

/// What a frontend asks the task that owns the session.
enum Call {
    /// A turn, named before it runs so the caller can report it.
    Send {
        message: Accepted,
        count: Counted,
        reply: oneshot::Sender<Result<TurnId>>,
    },
    /// Input for the turn that is running, or a turn of its own when none can read it.
    Steer {
        message: Accepted,
        count: Counted,
        reply: oneshot::Sender<Result<Delivery>>,
    },
    /// A turn that goes on with the newest one, which failed.
    Retry {
        count: Counted,
        reply: oneshot::Sender<Result<TurnId>>,
    },
    /// A turn whose answer the caller wants, rather than its name.
    Ask {
        task: String,
        count: Counted,
        reply: mpsc::UnboundedSender<Result<Answered>>,
    },
    /// Cancel the turn that is running, if one is.
    Interrupt {
        /// Whether the run that began with a message ends too.
        run: bool,
        reply: oneshot::Sender<Result<()>>,
    },
    /// Ask another model, from the end of the turn that is running.
    SetModel {
        spec: String,
        reply: oneshot::Sender<Result<ModelInfo>>,
    },
    /// Rebuild config, plugins, and wiring; refused while a turn runs.
    Reload {
        reply: oneshot::Sender<Result<servo_agent_plugin_sdk::ReloadReport>>,
    },
    /// Do the same now, or when the turn that runs is over.
    Apply {
        /// `None` once whoever asked was told that it waits.
        reply: Option<oneshot::Sender<Result<ConfigApplied>>>,
    },
    /// Say what the models it could switch to depend on.
    Offers {
        reply: oneshot::Sender<Result<(Arc<dyn Providers>, OffersAsked)>>,
    },
    /// Change the reasoning effort the next turns ask for.
    SetReasoning {
        effort: Option<String>,
        reply: oneshot::Sender<Result<ReasoningInfo>>,
    },
    /// A turn the session woke itself for after a background job settled.
    Wake {
        input: String,
        trigger: WakeTrigger,
        count: Counted,
    },
    /// A turn that a plugin has the session take, named already.
    OwnTurn {
        turn: TurnId,
        input: String,
        trigger: WakeTrigger,
        count: Counted,
    },
    /// Agents this session started ended, and what they answered is in its mail.
    Mail { count: Counted },
    /// A command for the person, run outside any turn and named once it started.
    Shell {
        command: String,
        /// It was held back, so what waits now came after it.
        first: bool,
        reply: oneshot::Sender<Result<CallId>>,
    },
    /// Hold back what the session is sent from here on, unless it has begun.
    Hold {
        reply: oneshot::Sender<Option<Held>>,
    },
    /// Take nothing more in if nothing runs and `quiet` agrees, and say whether that is so.
    Shut {
        quiet: Box<dyn FnOnce() -> bool + Send>,
        reply: oneshot::Sender<bool>,
    },
    /// Say when the turn that runs is over, and start none until `go_on` is dropped.
    Pause {
        over: oneshot::Sender<()>,
        go_on: oneshot::Receiver<()>,
    },
    /// End the session, and stop driving it.
    End {
        reason: EndReason,
        answer: Option<AnswerResult>,
        reply: oneshot::Sender<Result<()>>,
    },
}

impl Call {
    /// Whether it is a message that a person or a program sent.
    fn is_message(&self) -> bool {
        matches!(self, Self::Send { .. } | Self::Steer { .. })
    }

    /// Whether it is somebody's work for the session, which begins it.
    fn begins(&self) -> bool {
        self.is_message()
            || matches!(
                self,
                Self::Ask { .. } | Self::Retry { .. } | Self::Shell { .. }
            )
    }

    /// The count that it holds from the moment it was sent, if it is to be a turn.
    fn count(&mut self) -> Option<&mut Counted> {
        match self {
            Self::Send { count, .. }
            | Self::Steer { count, .. }
            | Self::Retry { count, .. }
            | Self::Ask { count, .. }
            | Self::Wake { count, .. }
            | Self::OwnTurn { count, .. }
            | Self::Mail { count } => Some(count),
            _ => None,
        }
    }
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
    attached: AttachedEnv,
    owner: Weak<Approvals>,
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
    /// What the session's commands have of the surfaces that are attached to it, for the
    /// [`Server`](crate::connection::Server) that they connect to.
    #[must_use]
    pub fn attached_env(&self) -> AttachedEnv {
        self.attached.clone()
    }

    /// End the session with `reason` and wait for its `session.end` hooks.
    pub async fn close(&self, reason: EndReason) -> Result<()> {
        self.close_with(reason, None).await
    }

    /// [`close`](Self::close), with the checked answer of the run as the last event of
    /// the session.
    pub async fn close_with(&self, reason: EndReason, answer: Option<AnswerResult>) -> Result<()> {
        let (reply, closed) = oneshot::channel();
        let Some(calls) = self.calls.upgrade() else {
            return Err(Error::Other("the session is no longer running".to_owned()));
        };
        if calls
            .send(Call::End {
                reason,
                answer,
                reply,
            })
            .is_err()
        {
            return Err(Error::Other("the session is no longer running".to_owned()));
        }
        closed
            .await
            .map_err(|_| Error::Other("the session is no longer running".to_owned()))?
    }

    /// Take nothing more in if no turn runs or waits and `quiet` agrees, and say whether
    /// that is so. Whoever sends the session something from then on is told that it is no
    /// longer running, and [`close`](Self::close) is left to do.
    ///
    /// Both are looked at where the session takes everything in, so a message that its
    /// sender was told is taken is never one that came too late.
    pub async fn shut_if(&self, quiet: impl FnOnce() -> bool + Send + 'static) -> bool {
        // One that has ended takes nothing in either.
        let Some(calls) = self.calls.upgrade() else {
            return true;
        };
        let (reply, shut) = oneshot::channel();
        let quiet = Box::new(quiet);
        let _ = calls.send(Call::Shut { quiet, reply });
        drop(calls);
        shut.await.unwrap_or(true)
    }

    /// Have the turn that runs be the last one, and refuse whatever it asks the owner, for
    /// as long as what this gives is held.
    #[must_use]
    pub fn last_turn(&self) -> LastTurn {
        if let Some(owner) = self.owner.upgrade() {
            owner.nobody_answers(true);
        }
        let (over, is_over) = oneshot::channel();
        let (held, go_on) = oneshot::channel();
        if let Some(calls) = self.calls.upgrade() {
            let _ = calls.send(Call::Pause { over, go_on });
        }
        LastTurn {
            owner: self.owner.clone(),
            over: Some(is_over),
            _held: held,
        }
    }

    /// Have `attendance` say when nobody is there to answer what the session and its agents
    /// ask, and `on_ask_detached` what becomes of a question then. That is asked each time
    /// the last surface goes, and may read a file.
    ///
    /// Until this is called somebody always is there, as at a session in the process of its
    /// own terminal.
    pub fn attended_by(
        &self,
        attendance: watch::Receiver<Attendance>,
        on_ask_detached: impl Fn() -> OnAskDetached + Send + Sync + 'static,
    ) {
        if let Some(owner) = self.owner.upgrade() {
            owner.attended_by(attendance, Arc::new(on_ask_detached));
        }
    }

    /// Have `act` run when the session has ended and is about to let go of its log and
    /// its lock, however it ended. Once, and at once when that is past. One that is given
    /// later takes the place of an earlier one.
    ///
    /// For what others may take the session by as soon as its lock is free.
    pub fn before_release(&self, act: impl FnOnce() + Send + 'static) {
        self.idle.before_release(Box::new(act));
    }

    /// Have the session say how many surfaces show it, as `attendance` counts them, because
    /// it goes on when they are gone. Without this it is taken to end with its surface.
    pub fn shown_by(&self, attendance: watch::Receiver<Attendance>) {
        self.idle.state().shown_by = Some(attendance);
    }

    /// Run a settled job's wake as a developer turn, as the session does on its
    /// own, for an owner that has taken over the background wake listener to
    /// decide when. Nothing runs once the session has ended.
    pub fn wake(&self, event: &BackgroundWakeEvent) {
        deliver_wake(&self.calls, &self.idle, event);
    }

    /// Run the turn that reads what the session's agents answered, for an owner that
    /// has taken over [`Background::set_answer_listener`](crate::Background::set_answer_listener)
    /// to decide when. No turn runs when a turn has read it all already.
    pub fn read_answers(&self) {
        if let Some(count) = Counted::if_open(&self.idle) {
            send_mail_turn(&self.calls, count);
        }
    }

    /// The first write the session's log refused, as of the last turn that ended
    /// or the close.
    #[must_use]
    pub fn log_failure(&self) -> Option<SinkError> {
        self.idle.state().lost.clone()
    }

    /// What the model said last in the turn that ended last, as the log has it.
    #[must_use]
    pub fn last_reply(&self) -> Option<LastReply> {
        self.idle.state().reply.clone()
    }

    /// Whether `error`, from [`close`](Self::close), says nothing but what
    /// [`log_failure`](Self::log_failure) already does.
    #[must_use]
    pub fn is_log_failure(&self, error: &Error) -> bool {
        self.log_failure()
            .is_some_and(|failure| *error == unlogged(failure))
    }
}

/// The last turn of a session, from [`Closer::last_turn`]. When this is dropped it is not:
/// the owner is asked again, and what waits starts.
#[derive(Debug)]
pub struct LastTurn {
    owner: Weak<Approvals>,
    over: Option<oneshot::Receiver<()>>,
    _held: oneshot::Sender<()>,
}

impl LastTurn {
    /// Wait until it is over, or until the session is.
    pub async fn over(&mut self) {
        if let Some(over) = &mut self.over {
            let _ = over.await;
            self.over = None;
        }
    }
}

impl Drop for LastTurn {
    fn drop(&mut self) {
        if let Some(owner) = self.owner.upgrade() {
            owner.nobody_answers(false);
        }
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

    /// Give the session `input`, in the turn that is running or as one of its own, with those
    /// of its attachments that the session's model takes. `false` when it has ended and will
    /// read nothing more, which is decided under the lock that
    /// [`end_if_quiet`](Self::end_if_quiet) ends it under.
    pub(crate) async fn tell(&self, input: Input) -> Result<bool> {
        let driver = &self.driver;
        check_from(&input)?;
        let input = that_fit(&driver.aside, &driver.hosted.id(), input)?;
        let files = kept_files(&driver.aside, &driver.hosted.id(), &input).await?;
        let Some(count) = Counted::if_open(&driver.idle) else {
            return Ok(false);
        };
        let (reply, answer) = oneshot::channel();
        let mut message = Accepted::plain(input);
        message.files = files;
        let call = Call::Steer {
            message,
            count,
            reply,
        };
        if driver.calls.send(call).is_err() {
            return Ok(false);
        }
        match answer.await {
            Ok(answered) => answered.map(|_| true),
            // Dropped unread by a session that ended first.
            Err(_) => Ok(false),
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
    ///
    /// `quiet` runs with the session's count of turns locked, so it must not take a
    /// lock that anything holds while it starts a turn, as a wake that fires does.
    pub(crate) fn end_if_quiet(
        &self,
        judged: Option<&TurnId>,
        quiet: impl FnOnce() -> bool,
    ) -> bool {
        self.driver.idle.end_if_quiet(judged, quiet)
    }

    /// Whether [`end_if_quiet`](Self::end_if_quiet) would end it now.
    pub(crate) fn is_quiet(&self, judged: Option<&TurnId>, quiet: impl FnOnce() -> bool) -> bool {
        self.driver.idle.state().is_quiet(judged, quiet)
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
        send_mail_turn(&self.calls, Counted::taken(&self.idle));
    }

    fn stir(&self) {
        self.idle.notify.notify_waiters();
    }
}

/// Send the turn that reads the session's mail, which counts as running already.
fn send_mail_turn(calls: &mpsc::WeakUnboundedSender<Call>, count: Counted) {
    if let Some(calls) = calls.upgrade() {
        let _ = calls.send(Call::Mail { count });
    }
}

/// Hand a settled-job event to an idle session as a developer turn.
///
/// The idle count is taken before the mailbox send so a frontend waiting on the
/// session is not told it went idle while the wake is still on its way.
fn deliver_wake(
    calls: &mpsc::WeakUnboundedSender<Call>,
    idle: &Arc<Idle>,
    event: &BackgroundWakeEvent,
) {
    let Some(count) = Counted::if_open(idle) else {
        return;
    };
    let call = Call::Wake {
        input: wake_prompt(event),
        trigger: event.trigger(),
        count,
    };
    if let Some(calls) = calls.upgrade() {
        let _ = calls.send(call);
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
    mut session: Session,
    hosted: Arc<dyn SessionOps>,
    children: Children,
    fanout: Option<Arc<Fanout>>,
    shutdown_children: bool,
    interrupt: Option<CancellationToken>,
) -> (Started, tokio::task::JoinHandle<Option<Error>>) {
    let ids = session.ids();
    let approvals = session.approvals();
    let permissions = session.permissions();
    let aside = session.aside_seed();
    let names = session.lookup();
    let refresher = session.refresher().as_ref().map(Arc::downgrade);
    if let (Some(fanout), Some(title)) = (&fanout, session.called()) {
        fanout.call(title);
    }
    if let Some(fanout) = &fanout {
        fanout.share(session.entries());
    }
    let published = session.shared_context().unwrap_or_default();
    let changes = session.change_sources();
    let accounts = session.spending_sources();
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
    session.take_up_questions();
    let queue = Queue::of(&mut session, &hosted);
    session.begin_plugins_log();
    let budget = session.budget();
    let own = session.place().own.clone();
    own.wire(own_work::Wired {
        calls: calls.downgrade(),
        idle: Arc::clone(&idle),
        ids: ids.clone(),
        owner: Arc::downgrade(&approvals),
        background: session
            .background()
            .map(|background| Arc::downgrade(&background))
            .unwrap_or_default(),
        refresher: refresher.clone(),
        driven: std::sync::OnceLock::new(),
    });
    let watch = Watch {
        own,
        attention: reach_owner(&session, &approvals),
        background: session.background(),
        agents: session.agents().clone(),
        fanout: fanout.clone(),
        run: session.run_at_work(),
        owner: Arc::downgrade(&approvals),
    };
    // On the session's own runtime even when a child is being built from a
    // command, which runs on the invocation runtime: the driver of that child is
    // the session, so it is supervised where the parent's close and the watcher
    // that answers ctrl-c are polled rather than beside them.
    let attached = session.place().tree.attached_env();
    let offline = Arc::clone(&session.place().offline);
    let driver = children.spawn_driver(drive(
        session,
        ids,
        children.clone(),
        mailbox,
        Arc::clone(&idle),
        fanout.clone(),
        queue.clone(),
        watch.clone(),
        shutdown_children,
        interrupt,
    ));
    let closer = Closer {
        calls: calls.downgrade(),
        idle: Arc::clone(&idle),
        attached,
        owner: Arc::downgrade(&approvals),
    };
    let driver_handle = Arc::new(Driven {
        approvals,
        permissions,
        budget,
        refresher,
        aside,
        names: names.clone(),
        published,
        changes,
        accounts,
        hosted,
        calls,
        queue,
        fanout,
        idle,
        watch,
        telling: tokio::sync::Mutex::new(()),
        offline,
    });
    let driven: Weak<Driven> = Arc::downgrade(&driver_handle);
    driver_handle.watch.own.is_driven_by(driven.clone());
    names.skills.load_for(driven);
    let started = Started {
        session: driver_handle.clone(),
        closer,
        driver: driver_handle,
    };
    (started, driver)
}

/// Connect `session` to its owner, and hand back what it tells them of its own work.
///
/// An agent tells nothing of that, which is part of the work of the session the owner
/// opened. What it asks them is announced there.
fn reach_owner(session: &Session, approvals: &Arc<Approvals>) -> Attention {
    let attention = session.place().tree.attention();
    approvals.tell_through(attention.clone());
    if session.depth() > 0 {
        return Attention::default();
    }
    attention.speak_through(session.emitter().clone(), approvals);
    attention
}

/// A session driven by a task, as the frontend sees it.
pub(crate) struct Driven {
    /// Answered here rather than through the mailbox: the turn that asked is
    /// the one holding the session.
    approvals: Arc<Approvals>,
    /// Changed here for the same reason: a mode chosen while a turn runs applies
    /// from its next command.
    permissions: Arc<Permissions>,
    /// Set here for the same reason: it holds from the next request.
    budget: Budget,
    /// Reads what config says about them again, for the same reason. The session's own:
    /// it holds the session's files, which are to be let go when the session ends, not
    /// when the last handle on it does.
    refresher: Option<Weak<dyn SessionRefresher>>,
    /// What a copy of the session is built from, read here for the same reason.
    aside: AsideSeed,
    /// The same session seen by a command running inside it, which can start
    /// children but cannot drive.
    hosted: Arc<dyn SessionOps>,
    /// What the session publishes for a reader that cannot ask it.
    /// Where the names in a message are looked up.
    names: names::Lookup,
    published: SharedContext,
    /// Who compares the files, asked here so that it answers while a turn runs.
    changes: ChangeSources,
    /// Who keeps count of what is spent, asked here for the same reason.
    accounts: SpendingSources,
    calls: mpsc::UnboundedSender<Call>,
    /// What waits to be read, for a message to be taken back from.
    queue: Queue,
    fanout: Option<Arc<Fanout>>,
    idle: Arc<Idle>,
    watch: Watch,
    /// Held while a message of another session is taken in.
    telling: tokio::sync::Mutex<()>,
    /// Whether the commands of the session have no network for now.
    offline: Arc<std::sync::atomic::AtomicBool>,
}

impl fmt::Debug for Driven {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Driven")
            .field("id", &self.hosted.id())
            .field("busy", &self.idle.busy())
            .finish_non_exhaustive()
    }
}

impl Driven {
    /// The workflow that is running in it, or that waits for a decision, when one is.
    fn running_workflow(&self) -> Option<RunningWorkflow> {
        let entries = self.hosted.background()?.entries();
        let run = entries.into_iter().find(|entry| {
            matches!(&entry.state, BackgroundEntryState::Workflow(state) if !state.is_over())
        })?;
        Some(RunningWorkflow::new(run.label?, run.at))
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

    fn main_model(&self) -> Option<String> {
        self.hosted.main_model()
    }

    fn cwd(&self) -> Option<std::path::PathBuf> {
        self.hosted.cwd()
    }

    fn dir(&self) -> Option<std::path::PathBuf> {
        self.hosted.dir()
    }

    fn top_id(&self) -> SessionId {
        self.hosted.top_id()
    }

    fn top_plugin_dir(&self, plugin: &str) -> Option<std::path::PathBuf> {
        self.hosted.top_plugin_dir(plugin)
    }

    fn hooks_active(&self, plugin: &str) -> bool {
        self.hosted.hooks_active(plugin)
    }

    fn sandbox(&self) -> Option<servo_agent_plugin_sdk::SandboxPosture> {
        self.hosted.sandbox()
    }

    fn is_offline(&self) -> bool {
        self.hosted.is_offline()
    }

    fn assignment(&self) -> Option<servo_agent_plugin_sdk::Assignment> {
        self.hosted.assignment()
    }

    fn automation(&self) -> Option<servo_agent_plugin_sdk::AutomationRun> {
        self.hosted.automation()
    }

    fn plugin_dir(&self, plugin: &str) -> Option<std::path::PathBuf> {
        self.hosted.plugin_dir(plugin)
    }

    fn read_denied(&self) -> Option<Vec<std::path::PathBuf>> {
        self.hosted.read_denied()
    }

    fn background(&self) -> Option<Arc<dyn servo_agent_plugin_sdk::BackgroundProcesses>> {
        self.hosted.background()
    }

    fn hosted_work(&self, plugin: &str) -> Option<Arc<dyn HostedWork>> {
        self.hosted.hosted_work(plugin)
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

    fn title(&self) -> Option<String> {
        self.fanout.as_ref().and_then(|fanout| fanout.title())
    }

    fn activity(&self) -> Activity {
        // Let go of before anything else is asked: a workflow that ends holds its own lock
        // while it says so here, and asking it how it stands takes that one.
        let (busy, is_over, last, surfaces) = {
            let state = self.idle.state();
            let surfaces = state.shown_by.as_ref().map(|now| now.borrow().surfaces);
            (state.busy > 0, state.ended, state.last.clone(), surfaces)
        };
        // No more turns run from the moment an ending is asked for, and what ends with
        // it can take as long as a hook does. It is over when the log is let go of.
        let ended = match &self.fanout {
            Some(fanout) => fanout.released(),
            None => is_over,
        };
        Activity::default()
            .with_busy(!ended && (busy || is_over))
            .with_ended(ended)
            .with_turn_ms(self.fanout.as_ref().and_then(|fanout| fanout.turn_ms()))
            .with_turn_started_at_ms(
                self.fanout
                    .as_ref()
                    .and_then(|fanout| fanout.turn_started_at_ms()),
            )
            .with_last(last)
            .with_surfaces(surfaces)
            .with_workflow(self.running_workflow())
    }

    fn standing(&self) -> Standing {
        self.watch.standing(|| self.idle.at_work())
    }

    fn waits_for(&self) -> Vec<SessionWait> {
        self.watch.own.waits_for()
    }
}

/// The answer a finished turn gave, with how that answer ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Answered {
    pub(crate) text: String,
    pub(crate) end: ReplyEnd,
}

/// Refuse input that says it came from somewhere no text comes from, or that names files or
/// skills all the same: whoever wrote it is not to choose what the model reads.
/// The least that a read of a saved output is for, so that each gets further.
const OUTPUT_PART_LEAST: usize = 1024;

/// What `file` has from byte `offset` on: at most `limit` bytes, up to the end of a line
/// when there is one among them.
fn part_of(mut file: File, offset: u64, limit: usize) -> io::Result<OutputPart> {
    let bytes = file.metadata()?.len();
    file.seek(SeekFrom::Start(offset))?;
    let mut part = Vec::new();
    file.take(limit as u64).read_to_end(&mut part)?;
    let mut next = offset.saturating_add(part.len() as u64);
    if next < bytes && !part.is_empty() {
        let line = part.iter().rposition(|byte| *byte == b'\n');
        let cut = line.map_or_else(|| whole_characters(&part), |at| at + 1);
        part.truncate(cut);
        next = offset + cut as u64;
    }
    let text = String::from_utf8_lossy(&part);
    Ok(OutputPart::new(
        display_safe(&text),
        (next < bytes).then_some(next),
        bytes,
    ))
}

fn none_saved(seq: u64) -> Error {
    Error::Invalid(format!("no output was saved with event {seq}"))
}

/// What the command that ended with the event `seq`, one of `events`, printed: from byte
/// `offset` on, out of the file that `open` finds at the path the event names.
pub(crate) fn printed(
    events: &[Event],
    open: impl FnOnce(&str) -> Result<File>,
    seq: u64,
    offset: u64,
    limit: Option<usize>,
) -> Result<OutputPart> {
    let ended = events.iter().find(|event| event.seq() == Some(seq));
    let path = ended.and_then(|event| match &event.payload {
        EventPayload::ToolFinished { outcome, .. }
        | EventPayload::ShellFinished { outcome, .. } => outcome.output_path.as_deref(),
        _ => None,
    });
    let path = path.ok_or_else(|| none_saved(seq))?;
    let limit = limit.unwrap_or(OUTPUT_PART_MOST);
    let limit = limit.clamp(OUTPUT_PART_LEAST, OUTPUT_PART_MOST);
    part_of(open(path)?, offset, limit)
        .map_err(|error| Error::Other(format!("{path} could not be read: {error}")))
}

/// How much of `part` is left without a character that it ends in the middle of.
fn whole_characters(part: &[u8]) -> usize {
    let last = part.len().saturating_sub(4);
    let start = part[last..].iter().rposition(|byte| byte & 0xC0 != 0x80);
    match start.map(|at| last + at) {
        Some(at) if at > 0 && std::str::from_utf8(&part[at..]).is_err() => at,
        _ => part.len(),
    }
}

/// Refuse what is no [`Input::send_id`].
fn check_send_id(id: &QueueId) -> Result<()> {
    let name = id.as_str();
    let known = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
    if (1..=64).contains(&name.len()) && name.chars().all(known) && !crate::queue::is_own(id) {
        return Ok(());
    }
    Err(Error::Invalid(
        "a send_id is at most 64 letters, digits, `-`, and `_`, and does not start with `queue_`"
            .to_owned(),
    ))
}

fn check_from(input: &Input) -> Result<()> {
    if let Some(id) = &input.send_id {
        check_send_id(id)?;
    }
    for text in &input.beside {
        check_outside_name(&text.from)?;
    }
    if let Some(terms) = &input.terms {
        check_terms(input, terms)?;
    }
    let Some(from) = &input.from else {
        return Ok(());
    };
    check_outside_name(from)?;
    if servo_agent_plugin_sdk::sending_session(from).is_some() {
        return Err(Error::Invalid(
            "text from another session comes by `session send`".to_owned(),
        ));
    }
    if input.expand.is_empty() && input.excerpts.is_empty() {
        return Ok(());
    }
    Err(Error::Invalid(
        "text from somewhere else names no files and no skills, and has no lines of a file"
            .to_owned(),
    ))
}

/// Refuse a run that a message cannot begin.
fn check_terms(input: &Input, terms: &RunTerms) -> Result<()> {
    let why = if input.from.is_some() {
        "a run begins with a message of the user's, and not with text from somewhere else"
    } else if input.send_id.is_some() {
        // It would be written down as one that waits, without its terms.
        "a message that a run begins with has no send_id"
    } else if terms.approve.is_some() {
        "a run in a session that is open already has no approve"
    } else {
        return Ok(());
    };
    Err(Error::Invalid(why.to_owned()))
}

impl Driven {
    /// Read `limit` bytes of a saved output, for [`SessionDriver::read_output`].
    async fn saved_output(
        &self,
        seq: u64,
        offset: u64,
        limit: Option<usize>,
    ) -> Result<OutputPart> {
        let fanout = self.fanout.clone();
        let fanout =
            fanout.ok_or_else(|| Error::Invalid("this session has no event stream".to_owned()))?;
        let (_, blobs) = keeps(&self.aside, &self.hosted.id())?;
        blocking(move || {
            let page = fanout.history(seq.saturating_add(1), 1);
            let open = |path: &str| match &blobs {
                Some(blobs) => blobs.output(path),
                None => Err(none_saved(seq)),
            };
            printed(&page.events, open, seq, offset, limit)
        })
        .await
    }

    /// Check the names an input marks, and check and store its files, here rather than in
    /// the task that owns the session: the turn that is running holds it, and the caller
    /// is owed a refusal before it hears the input was delivered or queued.
    ///
    /// The session publishes what the check reads whenever it changes. A model it
    /// moves to before the input is read can refuse what this one took: the request
    /// then has a note in place of the file, as for any file already in the
    /// transcript.
    async fn accept(&self, mut input: Input) -> Result<Accepted> {
        input.expand.sort_unstable_by_key(|range| range.start);
        // What comes over a connection says itself where it was typed. In this process it
        // is the first thing the session is sent that was typed before it was there.
        let from = typed_in();
        let elsewhere = match &from {
            Some(from) => from.as_ref().and_then(|from| self.names.typed_in(from)),
            None => self.names.typed_before(),
        };
        let names = &input.expand;
        self.names.check(&input.text, names, elsewhere.as_ref())?;
        self.names
            .check_excerpts(&input.excerpts, elsewhere.as_ref())
            .await?;
        let mut message = Accepted::from_owner(input);
        message.files = kept_files(&self.aside, &self.hosted.id(), &message.input).await?;
        message.elsewhere = match from {
            Some(_) => elsewhere,
            None => self.names.sent(),
        };
        Ok(message)
    }

    /// Queue `input`, which is the unsent message `unsent` if that names one.
    async fn queue_turn(&self, input: Input, unsent: Option<QueueId>) -> Result<TurnId> {
        // Refused before the turn is counted: a command that reaches back for the
        // session it runs inside would otherwise queue a second turn behind the
        // one waiting for it, and leave the count saying a turn it never started.
        reached_itself(&self.hosted.id())?;
        // Counted before the message is sent, and before its files are stored: a
        // frontend that sends twice and then waits for idle is waiting for both turns,
        // not just the one that started.
        let count = Counted::by(&self.idle);
        let mut message = self.accept(input).await?;
        message.queue_id = unsent;
        let (reply, answer) = oneshot::channel();
        let call = Call::Send {
            message,
            count,
            reply,
        };
        if self.calls.send(call).is_err() {
            return Err(gone(&"the session"));
        }
        handed_over();
        match answer.await {
            Ok(answered) => answered,
            Err(_) => Err(gone(&"the session")),
        }
    }

    /// How messages go between this session and the one called `from`, if they do.
    fn messages_with(&self, from: &SessionId) -> Option<crate::config::SessionMessages> {
        let messages = self.aside.get()?.providers?.session_messages();
        let is_owners = self.hosted.depth() == 0 && self.hosted.automation().is_none();
        (!messages.is_off() && is_owners && *from != self.hosted.id()).then_some(messages)
    }

    fn taking<'a>(
        &'a self,
        committed: &'a [Event],
        messages: crate::config::SessionMessages,
    ) -> crate::others::Taking<'a> {
        crate::others::Taking {
            permissions: &self.permissions,
            posture: self.hosted.sandbox(),
            denied: self.hosted.read_denied(),
            committed,
            limit: messages.limit,
            offline: &self.offline,
        }
    }

    /// The last reply `text` for a session that waited for this one and that `closed` keeps
    /// from reading something. An error when it could quote that.
    fn reply_to(
        &self,
        closed: &servo_agent_plugin_sdk::protocol::connection::ReadLimits,
        text: &str,
        message_limit: u64,
    ) -> Result<SessionReply> {
        // The other one could write for it.
        if self.hosted.read_only() {
            return Err(Error::Invalid("that session is read-only".to_owned()));
        }
        let posture = self.hosted.sandbox();
        let is_confined = posture.as_ref().is_some_and(|posture| posture.sandboxed);
        let denied = self.hosted.read_denied();
        let there = crate::others::limits(&self.permissions, denied.clone(), is_confined)?;
        crate::others::may_be_told(closed, &there)?;
        let held = crate::others::Held {
            permissions: &self.permissions,
            posture,
            denied,
            folder: &self.hosted.cwd().unwrap_or_default(),
            is_offline: self.hosted.is_offline(),
        };
        Ok(SessionReply::new(
            crate::others::cut(text),
            held.limits()?,
            crate::others::owner_wrote(&self.said_so_far()),
            message_limit,
        ))
    }

    /// Have a turn read what became of a session that this one waited for. That one's last
    /// reply is a message, so it is taken in as one, and left out where it cannot be.
    pub(crate) async fn hear_of(&self, news: crate::others::News) -> Result<()> {
        // A run of an automation is held to less than the session is.
        while self.watch.run.get() {
            if self.idle.ended() {
                return Err(gone(&self.hosted.id()));
            }
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
        let _taking = self.telling.lock().await;
        let messages = self.messages_with(&news.from);
        let committed = self.said_so_far();
        let taking = messages.map(|messages| self.taking(&committed, messages));
        let (input, trigger) = news.into_turn(taking.as_ref());
        self.watch
            .own
            .queue(self.hosted.redact_text(&input), trigger)?;
        Ok(())
    }

    /// Leave `input` for the turn that runs, or for one of its own.
    async fn hand_in(&self, input: Input) -> Result<Delivery> {
        let message = self.accept(input).await?;
        let (reply, answer) = oneshot::channel();
        // Counted for the reasons a send is, and let go of when the input is steered, because
        // the turn it joins holds the one that keeps the session busy.
        let call = Call::Steer {
            message,
            count: Counted::by(&self.idle),
            reply,
        };
        if self.calls.send(call).is_err() {
            return Err(gone(&"the session"));
        }
        handed_over();
        match answer.await {
            Ok(answered) => answered,
            Err(_) => Err(gone(&"the session")),
        }
    }

    /// The unsent message `id` as it was queued, with its files read back.
    async fn unsent(&self, id: &QueueId) -> Result<Input> {
        let message = self.queue.board.unsent(id).ok_or_else(|| not_waiting(id))?;
        let (_, blobs) = keeps(&self.aside, &self.hosted.id())?;
        message.reread(blobs).await
    }

    /// Every event the session has committed.
    fn said_so_far(&self) -> Vec<Event> {
        let fanout = self.fanout.as_ref();
        let fanout = fanout.expect("a forked session has an event fanout");
        fanout.committed().to_vec()
    }

    /// Ask, keeping how the answer ended: a child's opening turn reports
    /// truncation and interruption differently from a plain complete reply.
    pub(crate) async fn ask_detailed(&self, task: &str) -> Result<Answered> {
        // Through the mailbox like a send: the session the handle was built with is
        // the one seen by a command running inside it, and that one can never ask.
        // Refused before the turn is counted, for the same reason a send is.
        reached_itself(&self.hosted.id())?;
        let (reply, mut answer) = mpsc::unbounded_channel();
        let call = Call::Ask {
            task: task.to_owned(),
            count: Counted::by(&self.idle),
            reply,
        };
        let sent = self.calls.send(call).is_ok();
        match answer.recv().await.filter(|_| sent) {
            Some(answered) => answered,
            None => Err(Error::Other(format!(
                "session {} is gone",
                self.hosted.id()
            ))),
        }
    }
}

#[async_trait]
impl SessionOps for Driven {
    async fn models(&self, refresh: bool) -> Result<servo_agent_plugin_sdk::ModelOffers> {
        reached_itself(&self.hosted.id())?;
        let (reply, answer) = oneshot::channel();
        if self.calls.send(Call::Offers { reply }).is_err() {
            return Err(gone(&"the session"));
        }
        let (providers, asked) = answer.await.map_err(|_| gone(&"the session"))??;
        // Asked here and not by the session, which can go on meanwhile.
        providers.offers(OffersAsked { refresh, ..asked }).await
    }

    async fn fire_hook(
        &self,
        payload: servo_agent_plugin_sdk::HookPayload,
    ) -> servo_agent_plugin_sdk::HookOutcome {
        self.hosted.fire_hook(payload).await
    }

    fn plugin_ctx(&self, plugin: &str) -> Option<servo_agent_plugin_sdk::SessionCtx> {
        self.hosted.plugin_ctx(plugin)
    }

    async fn elicit(
        &self,
        request: servo_agent_plugin_sdk::ElicitationRequest,
    ) -> servo_agent_plugin_sdk::ElicitationOutcome {
        self.hosted.elicit(request).await
    }

    async fn grant_listen(
        &self,
        ports: &[u16],
        command: &str,
        call_id: Option<&servo_agent_plugin_sdk::CallId>,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<Vec<u16>> {
        self.hosted
            .grant_listen(ports, command, call_id, cancel)
            .await
    }

    async fn ask_browser(
        &self,
        wants: servo_agent_plugin_sdk::GrantRequest,
        call_id: Option<&servo_agent_plugin_sdk::CallId>,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<servo_agent_plugin_sdk::BrowserAllowed> {
        self.hosted.ask_browser(wants, call_id, cancel).await
    }

    fn tell_owner(&self, news: servo_agent_plugin_sdk::OwnerNews) {
        self.hosted.tell_owner(news);
    }

    fn goes_on(&self) -> bool {
        self.hosted.goes_on()
    }

    fn stay_open(&self) -> Option<servo_agent_plugin_sdk::StayOpen> {
        self.hosted.stay_open()
    }

    async fn spawn(&self, spec: ChildSpec) -> Result<Spawned> {
        self.hosted.spawn(spec).await
    }

    async fn start_child(&self, spec: ChildSpec) -> Result<Arc<dyn ChildHandle>> {
        self.hosted.start_child(spec).await
    }

    async fn host_job(&self, job: HostedJob) -> Result<Arc<dyn JobPost>> {
        self.hosted.host_job(job).await
    }

    async fn start_turn(&self, turn: servo_agent_plugin_sdk::OwnTurn) -> Result<TurnId> {
        self.hosted.start_turn(turn).await
    }

    async fn ask_owner(
        &self,
        question: servo_agent_plugin_sdk::QuestionRequest,
    ) -> Result<Option<servo_agent_plugin_sdk::QuestionReply>> {
        self.hosted.ask_owner(question).await
    }

    async fn plugin_settings(
        &self,
        plugin: &str,
    ) -> Result<serde_json::Map<String, serde_json::Value>> {
        self.hosted.plugin_settings(plugin).await
    }

    async fn save_plugin_settings(
        &self,
        plugin: &str,
        settings: Vec<(Vec<String>, serde_json::Value)>,
    ) -> Result<std::path::PathBuf> {
        self.hosted.save_plugin_settings(plugin, settings).await
    }

    fn apply_config_later(&self) -> Result<()> {
        self.hosted.apply_config_later()
    }

    fn own_model(
        &self,
        choice: &servo_agent_plugin_sdk::OwnChoice,
    ) -> Result<Arc<dyn servo_agent_plugin_sdk::OwnModel>> {
        self.hosted.own_model(choice)
    }

    fn other_sessions(&self) -> Result<Arc<dyn servo_agent_plugin_sdk::OtherSessions>> {
        self.hosted.other_sessions()
    }

    fn past_sessions(&self) -> Result<Arc<dyn servo_agent_plugin_sdk::PastSessions>> {
        self.hosted.past_sessions()
    }

    fn log_event(&self, plugin: &str, kind: &str, data: serde_json::Value) -> Result<()> {
        self.hosted.log_event(plugin, kind, data)
    }

    async fn stop_job(&self, id: &str, by_owner: bool) -> Result<bool> {
        self.hosted.stop_job(id, by_owner).await
    }

    fn tell_model(&self, told: servo_agent_plugin_sdk::Told) -> Result<()> {
        self.hosted.tell_model(told)
    }

    fn leave_note(&self, line: &str) -> Result<()> {
        self.hosted.leave_note(line)
    }

    async fn run_line(
        &self,
        line: PluginLine,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<LineOutcome> {
        self.hosted.run_line(line, cancel).await
    }

    async fn start_worktree(&self, label: &str) -> Result<servo_agent_plugin_sdk::SharedWorktree> {
        self.hosted.start_worktree(label).await
    }

    async fn end_worktree(
        &self,
        worktree: &servo_agent_plugin_sdk::protocol::AgentWorktree,
    ) -> servo_agent_plugin_sdk::WorktreeLeft {
        self.hosted.end_worktree(worktree).await
    }

    async fn allow_start(
        &self,
        start: StartRequest,
        call_id: Option<&servo_agent_plugin_sdk::CallId>,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<()> {
        self.hosted.allow_start(start, call_id, cancel).await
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

    async fn hold_project(
        &self,
        request: servo_agent_plugin_sdk::HoldRequest,
    ) -> Result<servo_agent_plugin_sdk::ProjectHold> {
        self.hosted.hold_project(request).await
    }

    fn release_project(&self, plugin: &str) -> Result<()> {
        self.hosted.release_project(plugin)
    }

    fn project_hold(&self) -> Option<servo_agent_plugin_sdk::ProjectHold> {
        self.hosted.project_hold()
    }

    fn only_command(&self) -> Option<Arc<str>> {
        self.hosted.only_command()
    }

    fn work_origin(&self) -> Option<servo_agent_plugin_sdk::WorkOrigin> {
        self.hosted.work_origin()
    }

    fn allowed_by_name(&self, argv: &[String]) -> bool {
        self.hosted.allowed_by_name(argv)
    }

    async fn record_take(&self, take: servo_agent_plugin_sdk::ForkTake) -> Result<()> {
        self.hosted.record_take(take).await
    }

    async fn context(&self) -> Result<servo_agent_plugin_sdk::ContextInfo> {
        self.hosted.context().await
    }

    async fn edit_context(&self, edit: servo_agent_plugin_sdk::ContextEdit) -> Result<()> {
        self.hosted.edit_context(edit).await
    }

    async fn warn_owner(
        &self,
        code: &str,
        warning: &servo_agent_plugin_sdk::Warning,
    ) -> Result<()> {
        self.hosted.warn_owner(code, warning).await
    }

    async fn log_warning(
        &self,
        code: &str,
        warning: &servo_agent_plugin_sdk::Warning,
    ) -> Result<()> {
        self.hosted.log_warning(code, warning).await
    }

    // The same hosted handle: a name is a record in the log, not a call the turn
    // that is running has to answer.
    async fn rename(&self, title: &str) -> Result<()> {
        self.hosted.rename(title).await
    }

    async fn context_text(&self, ids: &[servo_agent_plugin_sdk::MsgId]) -> Result<String> {
        self.hosted.context_text(ids).await
    }

    async fn ask_summarizer(
        &self,
        request: servo_agent_plugin_sdk::SummarizerRequest,
    ) -> Result<servo_agent_plugin_sdk::SummarizerReply> {
        self.hosted.ask_summarizer(request).await
    }

    async fn complete(&self, typed: &str) -> Result<servo_agent_plugin_sdk::Completions> {
        Ok(self.names.complete(typed).await)
    }

    async fn complete_reference(&self, typed: &str) -> Result<servo_agent_plugin_sdk::Completions> {
        Ok(self.names.sources.complete_reference(typed).await)
    }

    async fn complete_session(
        &self,
        typed: &str,
        all: bool,
    ) -> Result<servo_agent_plugin_sdk::Completions> {
        // One that takes no part in this has none that could be named.
        match self.hosted.other_sessions() {
            Ok(others) => others.complete(typed, all).await,
            Err(_) => Ok(servo_agent_plugin_sdk::Completions::default().with_absent(true)),
        }
    }
}

impl Driven {
    async fn interrupt_as(&self, run: bool) -> Result<()> {
        // Refused like a send: a command that reaches back for the session it runs
        // inside would cancel the very turn waiting for it.
        reached_itself(&self.hosted.id())?;
        let (reply, answer) = oneshot::channel();
        if self.calls.send(Call::Interrupt { run, reply }).is_err() {
            return Err(gone(&"the session"));
        }
        answer.await.map_err(|_| gone(&"the session"))?
    }
}

#[async_trait]
impl SessionDriver for Driven {
    async fn ask(&self, task: &str) -> Result<String> {
        self.ask_detailed(task).await.map(|answered| answered.text)
    }

    async fn send(&self, input: Input) -> Result<TurnId> {
        check_from(&input)?;
        self.queue_turn(input, None).await
    }

    async fn steer(&self, input: Input) -> Result<Delivery> {
        reached_itself(&self.hosted.id())?;
        check_from(&input)?;
        if input.terms.is_some() {
            return Err(Error::Invalid(
                "a run begins with a turn of its own, so send its message instead".to_owned(),
            ));
        }
        self.hand_in(input).await
    }

    async fn ephemeral_fork(&self) -> Result<Arc<dyn SessionHandle>> {
        // A handle outlives a close, and what the session published outlives it
        // too: without this a closed session could still be asked things.
        if self.idle.ended() {
            return Err(gone(&self.hosted.id()));
        }
        let copy = self.aside.fork(&self.said_so_far(), BTW_PURPOSE)?;
        Ok(copy.session)
    }

    async fn handoff(&self, next: &str, to: &HandoffTo) -> Result<HandoffDraft> {
        reached_itself(&self.hosted.id())?;
        if self.idle.ended() {
            return Err(gone(&self.hosted.id()));
        }
        if self.hosted.depth() > 0 {
            return Err(Error::Invalid(
                "an agent's session cannot be handed off".to_owned(),
            ));
        }
        if self.idle.busy() > 0 {
            return Err(Error::Busy("a turn is running".to_owned()));
        }
        crate::handoff::write(&self.aside, &self.said_so_far(), next, to).await
    }

    async fn answer_other(&self, asked: &AskSession) -> Result<SessionAnswer> {
        let id = self.hosted.id();
        reached_itself(&id)?;
        if self.idle.ended() {
            return Err(gone(&id));
        }
        if asked.from == id || self.hosted.depth() > 0 || self.hosted.automation().is_some() {
            return Err(Error::Invalid("it takes no questions".to_owned()));
        }
        // Without a sandbox its commands could read what the settings close.
        let posture = self.hosted.sandbox();
        let is_confined = posture.is_some_and(|posture| posture.sandboxed);
        let denied = self.hosted.read_denied();
        let closed = crate::others::limits(&self.permissions, denied, is_confined)?;
        crate::others::answer(&self.aside, &self.said_so_far(), asked, &closed).await
    }

    async fn tell_other(&self, told: &TellSession) -> Result<Delivery> {
        let id = self.hosted.id();
        reached_itself(&id)?;
        if self.idle.ended() {
            return Err(gone(&id));
        }
        let messages = self.messages_with(&told.from);
        let messages = messages.ok_or_else(|| Error::Invalid("it takes no messages".to_owned()))?;
        if self.watch.run.get() {
            return Err(Error::Invalid(
                "a run is at work in it: send the message once that is over".to_owned(),
            ));
        }
        // Two at once must not both find the last place free.
        let _taking = self.telling.lock().await;
        let input = crate::others::take_in(told, &self.taking(&self.said_so_far(), messages))?;
        self.hand_in(input).await
    }

    async fn wait_for_end(&self, waits: &WaitForSession) -> Result<SessionWaited> {
        reached_itself(&self.hosted.id())?;
        let messages = self.messages_with(&waits.from);
        let messages =
            messages.ok_or_else(|| Error::Invalid("it can't be waited for".to_owned()))?;
        let how = loop {
            let notified = self.idle.notify.notified();
            futures::pin_mut!(notified);
            notified.as_mut().enable();
            let (ended, last) = {
                let state = self.idle.state();
                (state.ended, state.last.as_ref().map(|last| last.reason))
            };
            if ended || self.standing().finished {
                break match last {
                    Some(TurnReason::Error) => SessionEnd::Failed,
                    Some(TurnReason::Interrupted | TurnReason::Stopped) => SessionEnd::Stopped,
                    _ => SessionEnd::Finished,
                };
            }
            if waits.at_once {
                return Ok(SessionWaited::new(SessionEnd::Working, None));
            }
            let _ = tokio::time::timeout(RECHECK, notified).await;
        };
        let text = self.idle.state().reply.as_ref().map(|it| it.text.clone());
        let Some(text) = text.filter(|text| !waits.at_once && !text.trim().is_empty()) else {
            return Ok(SessionWaited::new(how, None));
        };
        Ok(match self.reply_to(&waits.closed, &text, messages.limit) {
            Ok(reply) => SessionWaited::new(how, Some(reply)),
            Err(why) => SessionWaited::new(how, None).with_left_out(Some(why.to_string())),
        })
    }

    // The same published cell as the context: what the next request carries is
    // read, not asked for, so it answers while a turn runs.
    async fn system_prompt(&self) -> Result<servo_agent_plugin_sdk::PromptReport> {
        self.published.prompt().ok_or_else(|| {
            Error::Other("the session has not published its system prompt".to_owned())
        })
    }

    // From the committed events the fanout keeps and the log on disk, never from the
    // session the turn that is running owns, so it answers while a turn runs.
    async fn inspect(&self) -> Result<servo_agent_plugin_sdk::Inspection> {
        let Some(fanout) = &self.fanout else {
            return Err(Error::Other(
                "this session handle cannot be inspected".to_owned(),
            ));
        };
        Ok(crate::inspect::inspect_fanout(fanout).await)
    }

    async fn change_views(&self) -> Result<Vec<ChangeView>> {
        Ok(self.changes.views(self).await)
    }

    async fn changes(&self, view: &ChangeView) -> Result<ChangeSet> {
        self.changes.files(self, view).await
    }

    async fn spending_report(&self) -> Result<Option<SpendingReport>> {
        self.accounts.report(self).await
    }

    async fn read_output(&self, seq: u64, offset: u64, limit: Option<usize>) -> Result<OutputPart> {
        self.saved_output(seq, offset, limit).await
    }

    async fn read_blob(&self, blob: &BlobRef) -> Result<Vec<u8>> {
        let (_, blobs) = keeps(&self.aside, &self.hosted.id())?;
        let blobs = blobs.ok_or_else(|| Error::Other("this session keeps no files".to_owned()))?;
        let blob = blob.clone();
        blocking(move || stored_attachment(blobs.as_ref(), &blob)).await
    }

    async fn command_changes(&self, calls: &[String]) -> Result<Vec<ChangeSet>> {
        self.changes.commands(self, calls).await
    }

    async fn file_changes(&self, set: &ChangeSet, file: usize, around: u32) -> Result<FileDiff> {
        self.changes.hunks(self, set, file, around).await
    }

    async fn changed_content(
        &self,
        set: &ChangeSet,
        file: usize,
        side: ChangeSide,
    ) -> Result<Vec<u8>> {
        self.changes.content(self, set, file, side).await
    }

    async fn resolve_approval(
        &self,
        approval_id: &ApprovalId,
        decision: ApprovalDecision,
    ) -> Result<()> {
        self.approvals.resolve_approval(approval_id, decision)
    }

    async fn permissions(&self) -> Result<PermissionReport> {
        let sandboxed = self
            .hosted
            .sandbox()
            .is_some_and(|posture| posture.sandboxed);
        // Whoever tells a connected surface about the session takes the answer at once or
        // not at all, so nothing here may wait.
        Ok(self.permissions.report(sandboxed))
    }

    async fn check_permissions(&self, line: &str) -> Result<PermissionCheck> {
        let around = self.published.surroundings();
        let around = around.ok_or_else(|| gone(&self.hosted.id()))?;
        let policy = self.permissions.policy();
        Ok(check_permissions(line, policy, around).await)
    }

    async fn check_glob(
        &self,
        permission_id: &PermissionId,
        item: usize,
        glob: &str,
    ) -> Result<GlobCheck> {
        let item = self.approvals.permission_item(permission_id, item)?;
        let around = self.published.surroundings();
        let around = around.ok_or_else(|| gone(&self.hosted.id()))?;
        Ok(check_glob(&item, glob, &around))
    }

    // These three are the owner's to make, so a command the model started that
    // reached back for its own session is refused, as it is for a send.
    async fn set_permission_mode(&self, mode: PermissionMode) -> Result<()> {
        reached_itself(&self.hosted.id())?;
        let permissions = Arc::clone(&self.permissions);
        off_the_runtime(move || permissions.choose(mode)).await
    }

    async fn set_budget(&self, cost_micros: Option<u64>) -> Result<()> {
        reached_itself(&self.hosted.id())?;
        let budget = self.budget.clone();
        off_the_runtime(move || budget.set(cost_micros)).await
    }

    async fn forget_permission(&self, pattern: Option<&str>) -> Result<usize> {
        reached_itself(&self.hosted.id())?;
        let permissions = Arc::clone(&self.permissions);
        let pattern = pattern.map(str::to_owned);
        off_the_runtime(move || permissions.forget(pattern.as_deref())).await
    }

    async fn resolve_grant(&self, grant_id: &GrantId, decision: GrantDecision) -> Result<()> {
        reached_itself(&self.hosted.id())?;
        self.approvals.resolve_grant(grant_id, decision)
    }

    async fn resolve_permission(
        &self,
        permission_id: &PermissionId,
        answer: PermissionAnswer,
    ) -> Result<()> {
        reached_itself(&self.hosted.id())?;
        self.approvals.resolve_permission(permission_id, answer)
    }

    async fn resolve_permission_always(
        &self,
        permission_id: &PermissionId,
        patterns: Vec<PermissionPattern>,
        write: BoxFuture<'static, Result<()>>,
    ) -> Result<()> {
        reached_itself(&self.hosted.id())?;
        let (written, entries) = oneshot::channel();
        self.approvals
            .resolve_permission_always(permission_id, patterns, entries)?;
        // In a task of its own: the answer counts from here on, whether or not anyone
        // waits for it. The turn is told by `written` going away of a write that failed.
        let writing = tokio::spawn(async move {
            if write.await.is_ok() {
                let _ = written.send(());
            }
        });
        let _ = writing.await;
        Ok(())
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

    async fn watch(&self, from: WatchFrom) -> Result<Watched> {
        self.fanout
            .as_ref()
            .ok_or_else(|| Error::Invalid("this session has no event stream".to_owned()))?
            .watch(from)
    }

    async fn history(&self, before: u64, limit: usize) -> Result<HistoryPage> {
        self.fanout
            .as_ref()
            .map(|fanout| fanout.history(before, limit))
            .ok_or_else(|| Error::Invalid("this session has no event stream".to_owned()))
    }

    async fn view(&self, limit: usize) -> Result<Viewed> {
        let fanout = self.fanout.clone();
        let fanout =
            fanout.ok_or_else(|| Error::Invalid("this session has no event stream".to_owned()))?;
        tokio::task::spawn_blocking(move || fanout.view(limit))
            .await
            .map_err(|error| Error::Other(format!("the log could not be read: {error}")))
    }

    // Not through the mailbox: a message handed over by another task is for a moment in
    // neither place, and an asker that went away in that moment would lose it.
    async fn take_queued(&self, id: &QueueId) -> Result<Input> {
        if self.idle.ended() {
            return Err(gone(&"the session"));
        }
        // Whoever takes a message back sends it again as their own words.
        if let Some(from) = self.queue.board.outside(id) {
            return Err(Error::Invalid(format!(
                "the message came from {from}, so it cannot be taken back to edit; drop it instead"
            )));
        }
        let why = Withdrawal::Taken;
        if let Some(input) = self.queue.withdraw(id, why) {
            return Ok(input);
        }
        // Read before it leaves the list, so one that cannot be given back whole stays.
        let input = self.unsent(id).await?;
        let taken = self.queue.board.withdraw_unsent(id, why);
        taken.then_some(input).ok_or_else(|| not_waiting(id))
    }

    async fn drop_queued(&self, id: &QueueId) -> Result<()> {
        if self.idle.ended() {
            return Err(gone(&"the session"));
        }
        let why = Withdrawal::Dropped;
        let dropped =
            self.queue.withdraw(id, why).is_some() || self.queue.board.withdraw_unsent(id, why);
        dropped.then_some(()).ok_or_else(|| not_waiting(id))
    }

    async fn send_unsent(&self, id: &QueueId) -> Result<TurnId> {
        if self.idle.ended() {
            return Err(gone(&"the session"));
        }
        let input = self.unsent(id).await?;
        self.queue_turn(input, Some(id.clone())).await
    }

    async fn retry_turn(&self) -> Result<TurnId> {
        reached_itself(&self.hosted.id())?;
        let count = Counted::by(&self.idle);
        let (reply, answer) = oneshot::channel();
        if self.calls.send(Call::Retry { count, reply }).is_err() {
            return Err(gone(&"the session"));
        }
        handed_over();
        match answer.await {
            Ok(answered) => answered,
            Err(_) => Err(gone(&"the session")),
        }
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
        self.interrupt_as(false).await
    }

    async fn interrupt_run(&self) -> Result<()> {
        self.interrupt_as(true).await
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

    async fn reload(&self) -> Result<servo_agent_plugin_sdk::ReloadReport> {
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

    async fn apply_config(&self) -> Result<ConfigApplied> {
        reached_itself(&self.hosted.id())?;
        if self.idle.busy() > 0
            && let Some(refresher) = self.refresher.as_ref().and_then(Weak::upgrade)
        {
            let (model, permissions) = (self.model(), Arc::clone(&self.permissions));
            off_the_runtime(move || {
                if let Some(RefreshedPermissions { rules, review }) =
                    refresher.permissions(&model)?
                {
                    permissions.check_review(&rules, &review)?;
                    permissions.configure(&rules);
                    permissions.review_with(review);
                }
                Ok(())
            })
            .await?;
        }
        let (reply, answer) = oneshot::channel();
        let call = Call::Apply { reply: Some(reply) };
        if self.calls.send(call).is_err() {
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
        if typed_in().is_none() {
            self.names.sent();
        }
        let (reply, answer) = oneshot::channel();
        if self
            .calls
            .send(Call::Shell {
                command: command.to_owned(),
                first: false,
                reply,
            })
            .is_err()
        {
            return Err(gone(&"the session"));
        }
        handed_over();
        answer.await.map_err(|_| gone(&"the session"))?
    }

    // From the events already committed and what the session published, not from
    // the mailbox: the session belongs to the turn that is running, and a copy is
    // owed to a person who asked while it ran.
}

/// Do `work` where it may block: getting a reviewer ready can wait for the keychain.
async fn off_the_runtime<T: Send + 'static>(
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| Error::Other(format!("the session could not be changed: {error}")))?
}

/// The model a message's files are checked against, and where they are stored, for the
/// session `id` that publishes `seed`.
fn keeps(
    seed: &AsideSeed,
    id: &SessionId,
) -> Result<(SessionSettings, Option<Arc<dyn BlobStore>>)> {
    let seed = seed.get().ok_or_else(|| gone(id))?;
    let blobs = seed
        .blobs
        .map(|store| store.upgrade().ok_or_else(|| gone(id)));
    Ok((seed.settings, blobs.transpose()?))
}

/// `input` with only the files that the model of that session takes.
fn that_fit(seed: &AsideSeed, id: &SessionId, mut input: Input) -> Result<Input> {
    if !input.attachments.is_empty() {
        let (settings, _) = keeps(seed, id)?;
        let fits = |file: &Attachment| {
            let kind = file.kind();
            kind.is_ok_and(|kind| settings.reasoning.accepts(crate::attachment::part(kind)))
        };
        input.attachments.retain(fits);
    }
    Ok(input)
}

/// Check the files of `input` and store them in that session.
async fn kept_files(seed: &AsideSeed, id: &SessionId, input: &Input) -> Result<Vec<ContentPart>> {
    if input.attachments.is_empty() {
        return Ok(Vec::new());
    }
    let (settings, blobs) = keeps(seed, id)?;
    let kept = keep_attachments(&settings, blobs, input.attachments.clone()).await?;
    Ok(kept.into_iter().map(|(part, ..)| part).collect())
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

fn not_waiting(id: &QueueId) -> Error {
    Error::Invalid(format!(
        "message {id} is no longer waiting: the session has read it, or it was taken back"
    ))
}

/// A turn waiting for the one before it.
///
/// The id was handed back when the turn was queued, so a frontend that sends
/// while another turn runs is not held until its own turn starts. A send that
/// will open the next turn is answered once that turn has started instead.
struct Pending {
    turn: TurnId,
    /// What a turn nobody typed, and one that starts at once, holds is not listed and
    /// cannot be taken back.
    message: Accepted,
    source: TurnSource,
    /// It keeps the session busy until it is over, or is dropped.
    count: Counted,
    /// The caller waiting for this turn's answer, when it asked rather than sent.
    answer: Option<mpsc::UnboundedSender<Result<Answered>>>,
    /// The caller of the send that opens this turn, waiting for it to start.
    start: Option<oneshot::Sender<Result<TurnId>>>,
}

/// What waits to be read: turns of their own, and in `steering` the input for the turn
/// that is running.
///
/// The task that drives the session puts messages in and reads them, and every handle
/// can take one back. Both do it under one lock, along with the list a surface sees,
/// so a message that is listed is there to be taken.
#[derive(Clone, Default)]
struct Queue {
    turns: Arc<Mutex<VecDeque<Pending>>>,
    steering: Steering,
    board: Board,
    /// What is in no list yet, because it cannot be written down yet.
    unrecorded: Arc<Mutex<Unrecorded>>,
    /// Where the session's provider is published, as it is now.
    seed: AsideSeed,
}

/// Messages that wait for the key of the session's provider before they are written down,
/// in the order they were sent, and what is [`Held`] back with them.
///
/// Redaction keeps a key out of the log only once it knows the key, and nobody can take a
/// word back out of the log. A keychain can stand at a prompt for minutes, so the messages
/// wait here while the session goes on with everything else.
#[derive(Default)]
struct Unrecorded {
    calls: VecDeque<Call>,
    /// The key that was asked for last, and the provider it is for.
    key: Option<(Arc<dyn Provider>, Key)>,
    /// Whether everything the session is sent waits here, whatever it waits for.
    held: bool,
    /// Wakes the session's task once that is over.
    waker: Option<Waker>,
}

enum Key {
    Asked(BoxFuture<'static, Result<()>>),
    /// Redaction knows it, or nobody can read it, and then there is nothing to wait for.
    Answered(Result<()>),
}

impl Unrecorded {
    /// Wait for the key of `provider`, asking for it unless that is what was asked for last.
    fn poll_key(&mut self, provider: Arc<dyn Provider>, cx: &mut Context<'_>) -> Poll<()> {
        let key = self.key.take();
        let key = key.filter(|(asked, _)| Arc::ptr_eq(asked, &provider));
        let (_, key) = self.key.insert(key.unwrap_or_else(|| {
            let asked = Arc::clone(&provider);
            let answer = async move { asked.prepare().await };
            (provider, Key::Asked(answer.boxed()))
        }));
        if let Key::Asked(answer) = key {
            let answer = ready!(answer.poll_unpin(cx));
            *key = Key::Answered(answer);
        }
        Poll::Ready(())
    }
}

impl Queue {
    /// The queue of `session`, whose list says what `hosted` lets a person's words say.
    fn of(session: &mut Session, hosted: &Arc<dyn SessionOps>) -> Self {
        let hosted = Arc::clone(hosted);
        let board = Board::telling(
            session.emitter().clone(),
            move |text| hosted.redact_text(text),
            session.begins_log(),
        );
        board.restore(std::mem::take(session.left()));
        let seed = session.aside_seed();
        let checked = seed.clone();
        let steering =
            session
                .steering()
                .checking(Arc::new(move |input: &Input| match checked.get() {
                    Some(seed) => check_attachments(&seed.settings, &input.attachments).map(drop),
                    None => Ok(()),
                }));
        steering.post_on(board.clone());
        let turns: Arc<Mutex<VecDeque<Pending>>> = Arc::default();
        let waiting = Arc::downgrade(&turns);
        board.brought_by(move || {
            let Some(turns) = waiting.upgrade() else {
                return false;
            };
            let turns = turns.lock().unwrap_or_else(PoisonError::into_inner);
            let mut sources = turns.iter().map(|pending| &pending.source);
            sources.any(|source| {
                matches!(
                    source,
                    TurnSource::Developer {
                        trigger: Some(WakeTrigger::Session { .. })
                    }
                )
            })
        });
        Self {
            turns,
            steering,
            board,
            unrecorded: Arc::default(),
            seed,
        }
    }

    fn is_empty(&self) -> bool {
        self.turns().is_empty()
    }

    /// Hand `call` back, unless it is a message that would be written down before redaction
    /// knows the key of the session's provider: it then waits for that, behind every other
    /// that does. One that neither `waits` for its turn nor came over a connection is not
    /// written down before its turn, which reads the key first.
    fn once_keyed(&self, mut call: Call, waits: bool) -> Option<Call> {
        {
            let mut unrecorded = self.unrecorded();
            if unrecorded.held && call.begins() {
                if let Call::Shell { first, .. } = &mut call {
                    *first = true;
                }
                unrecorded.calls.push_back(call);
                return None;
            }
        }
        let (Call::Send { message, .. } | Call::Steer { message, .. }) = &mut call else {
            return Some(call);
        };
        let mut unrecorded = self.unrecorded();
        let first = unrecorded.calls.is_empty();
        if message.waited_for_key || (first && !waits && !message.remote) {
            return Some(call);
        }
        message.waited_for_key = true;
        if first {
            // A refusal was for those who waited for it. Whoever comes later asks again.
            unrecorded.key = None;
            let known = self.seed.provider().is_none_or(|provider| {
                let once = &mut Context::from_waker(Waker::noop());
                unrecorded.poll_key(provider, once).is_ready()
            });
            if known {
                return Some(call);
            }
        }
        unrecorded.calls.push_back(call);
        None
    }

    /// The oldest message that waited for the key, when there is nothing more to wait for.
    async fn keyed(&self) -> Call {
        std::future::poll_fn(|cx| {
            let mut unrecorded = self.unrecorded();
            if unrecorded.held {
                unrecorded.waker = Some(cx.waker().clone());
                return Poll::Pending;
            }
            let Some(oldest) = unrecorded.calls.front() else {
                return Poll::Pending;
            };
            if oldest.is_message()
                && let Some(provider) = self.seed.provider()
            {
                ready!(unrecorded.poll_key(provider, cx));
            }
            let mut call = unrecorded.calls.pop_front();
            if let Some(Call::Send { message, .. } | Call::Steer { message, .. }) = &mut call {
                message.waited_for_key = true;
            }
            call.map_or(Poll::Pending, Poll::Ready)
        })
        .await
    }

    /// Why nobody could read the key that `message` waited for, unless the owner has given
    /// it since or the session asks another provider now.
    fn refusal(&self, message: &Accepted) -> Option<Error> {
        let provider = self.seed.provider()?;
        let unrecorded = self.unrecorded();
        match &unrecorded.key {
            Some((asked, Key::Answered(Err(refused))))
                if message.waited_for_key && Arc::ptr_eq(asked, &provider) =>
            {
                Some(refused.clone())
            }
            _ => None,
        }
    }

    /// Give what waits for the key back to its senders, who were interrupted. Nothing says
    /// that any of it was sent.
    fn give_back(&self) {
        let (calls, held) = {
            let mut unrecorded = self.unrecorded();
            if unrecorded.calls.is_empty() {
                return;
            }
            unrecorded.key = None;
            (std::mem::take(&mut unrecorded.calls), unrecorded.held)
        };
        let why = if held {
            "it was not sent: the session was interrupted while it was settled where it works"
        } else {
            "the message was not sent: the session was interrupted while it waited for the provider's key"
        };
        for call in calls {
            refuse(call, Error::Other(why.to_owned()));
        }
    }

    /// Write a person's `message` down, which the turn `reader` will read, if it `waits` or
    /// its sender counts on it, and describe one that waits for the list.
    ///
    /// One that was unsent is not from here on, and an error if it no longer was.
    fn record(
        &self,
        message: &mut Accepted,
        waits: bool,
        reader: &TurnId,
    ) -> Result<Option<Described>> {
        if let Some(unsent) = &message.queue_id
            && !self.board.claim(unsent)
        {
            return Err(not_waiting(unsent));
        }
        if !waits && !message.remote && message.input.send_id.is_none() {
            return Ok(None);
        }
        let described = self.board.describe(message);
        self.board.record(&described, false, reader)?;
        message.queue_id = Some(described.id.clone());
        Ok(waits.then_some(described))
    }

    /// Put a turn behind the others, or ahead of them if its message says so, listed as
    /// `described` says if it says anything.
    fn push(&self, pending: Pending, described: Option<Described>) {
        let mut turns = self.turns();
        if let Some(described) = described {
            self.board.queued(described, pending.turn.clone());
        }
        if pending.message.input.front {
            turns.push_front(pending);
        } else {
            turns.push_back(pending);
        }
    }

    /// Leave `message` for the running turn, and name that turn.
    fn steer(&self, message: Accepted) -> Result<TurnId, NotTaken> {
        let _turns = self.turns();
        self.steering.offer(message, |turn, message| {
            let described = self.board.describe(message);
            self.board.record(&described, true, turn)?;
            message.queue_id = Some(described.id.clone());
            self.board.steered(described, turn.clone());
            Ok(())
        })
    }

    /// The turn to run next, which is no longer listed: from here on it runs.
    fn next(&self) -> Option<Pending> {
        let mut turns = self.turns();
        let pending = turns.pop_front()?;
        if let Some(id) = &pending.message.queue_id {
            self.board.settled(id);
        }
        Some(pending)
    }

    /// Take the message listed as `id` out, wherever it waits, and record `why`.
    fn withdraw(&self, id: &QueueId, why: Withdrawal) -> Option<Input> {
        // Held while the inbox is looked in too: what a turn leaves there unread moves
        // here under the same lock.
        let mut turns = self.turns();
        let at = turns
            .iter()
            // One whose sender waits for it to start is on its way.
            .position(|pending| {
                pending.start.is_none() && pending.message.queue_id.as_ref() == Some(id)
            });
        match at.and_then(|at| turns.remove(at)) {
            Some(pending) => {
                self.board.withdrawn(id, why);
                Some(pending.message.input)
            }
            // Input in the inbox holds no count: the turn it was for has its own.
            None => self.steering.withdraw(id, why).map(|message| message.input),
        }
    }

    /// Make each input the turn that is over left unread a turn of its own, ahead of what
    /// was queued behind it and in the order they were typed.
    fn requeue_unread(&self, ids: &Ids, idle: &Arc<Idle>) {
        let mut turns = self.turns();
        let mut requeued = Vec::new();
        for message in self.steering.close().into_iter().rev() {
            let turn_id = TurnId::from(ids.next("turn"));
            requeued.extend(message.queue_id.clone().map(|id| (id, turn_id.clone())));
            turns.push_front(Pending {
                turn: turn_id,
                message,
                source: TurnSource::User,
                count: Counted::by(idle),
                answer: None,
                start: None,
            });
        }
        requeued.reverse();
        self.board.requeued(requeued);
    }

    /// Drop every turn that waits, which tells whoever waits for one.
    fn abandon(&self) {
        let turns = std::mem::take(&mut *self.turns());
        self.board.clear();
        let unrecorded = std::mem::take(&mut *self.unrecorded());
        drop((turns, unrecorded));
    }

    fn unrecorded(&self) -> MutexGuard<'_, Unrecorded> {
        self.unrecorded
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn turns(&self) -> MutexGuard<'_, VecDeque<Pending>> {
        self.turns.lock().unwrap_or_else(PoisonError::into_inner)
    }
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
    /// Nothing new: the turn before it failed, and this one goes on with it.
    Retry,
}

/// Queue a turn for a person's `message`, and hand its id back once the message is safe.
fn enqueue(
    message: Accepted,
    count: Counted,
    desk: Desk<'_>,
    reply: oneshot::Sender<Result<TurnId>>,
) {
    let _ = reply.send(queued(message, count, true, desk));
}

/// Queue the turn that opens the session's next run: its sender hears the id
/// once the turn's start is in the log.
fn enqueue_next(
    mut message: Accepted,
    count: Counted,
    desk: Desk<'_>,
    reply: oneshot::Sender<Result<TurnId>>,
) {
    let turn = TurnId::from(desk.ids.next("turn"));
    if let Err(refused) = desk.queue.record(&mut message, false, &turn) {
        drop(count);
        let _ = reply.send(Err(refused));
        return;
    }
    let next = Pending {
        turn,
        message,
        source: TurnSource::User,
        count,
        answer: None,
        start: Some(reply),
    };
    desk.queue.push(next, None);
}

/// Queue steered input as a turn of its own, because no running turn can read it:
/// the session is idle, or the turn has already decided its last reply.
fn enqueue_steered(
    message: Accepted,
    count: Counted,
    waits: bool,
    desk: Desk<'_>,
    reply: oneshot::Sender<Result<Delivery>>,
) {
    let turn = queued(message, count, waits, desk);
    let _ = reply.send(turn.map(Delivery::Queued));
}

/// Put a person's `message` at the back of the queue and name the turn it will run as.
/// One the log did not take is refused, and is no longer counted.
fn queued(mut message: Accepted, count: Counted, waits: bool, desk: Desk<'_>) -> Result<TurnId> {
    let Desk { ids, queue, idle } = desk;
    let turn = TurnId::from(ids.next("turn"));
    let described = queue.record(&mut message, waits, &turn)?;
    // It goes ahead of what a turn that is over left unread, which has to be in the queue
    // for that, and is not while the turn's last hooks run.
    if message.input.front && !queue.steering.is_open() {
        queue.requeue_unread(ids, idle);
    }
    let pending = Pending {
        turn: turn.clone(),
        message,
        source: TurnSource::User,
        count,
        answer: None,
        start: None,
    };
    queue.push(pending, described);
    Ok(turn)
}

/// Queue a turn the harness has the session run, which is listed for nobody.
fn enqueue_harness(input: String, source: TurnSource, turn: TurnId, count: Counted, queue: &Queue) {
    let pending = Pending {
        turn,
        message: Accepted::plain(Input::new(input)),
        source,
        count,
        answer: None,
        start: None,
    };
    queue.push(pending, None);
}

/// Queue a turn the session woke itself for.
fn enqueue_wake(input: String, trigger: WakeTrigger, count: Counted, desk: Desk<'_>) {
    let turn = TurnId::from(desk.ids.next("turn"));
    enqueue_own(turn, input, trigger, count, desk.queue);
}

/// Queue a turn that a plugin asked for, named already.
fn enqueue_own(turn: TurnId, input: String, trigger: WakeTrigger, count: Counted, queue: &Queue) {
    let source = TurnSource::Developer {
        trigger: Some(trigger),
    };
    enqueue_harness(input, source, turn, count, queue);
}

/// Queue a turn that reads the session's mail. By the time it is its turn the mail may
/// have been read by the turn before it, and then it is not run.
fn enqueue_mail(count: Counted, desk: Desk<'_>) {
    let turn = TurnId::from(desk.ids.next("turn"));
    enqueue_harness(String::new(), TurnSource::Mail, turn, count, desk.queue);
}

/// Queue a turn that goes on with the newest one, if that failed. One that is refused is no
/// longer counted.
fn enqueue_retry(
    session: &Session,
    count: Counted,
    desk: Desk<'_>,
    reply: oneshot::Sender<Result<TurnId>>,
) {
    if let Err(refused) = still_idle(desk.queue).and_then(|()| session.can_retry()) {
        drop(count);
        let _ = reply.send(Err(refused));
        return;
    }
    let next = Pending {
        turn: TurnId::from(desk.ids.next("turn")),
        message: Accepted::plain(Input::new(String::new())),
        source: TurnSource::Retry,
        count,
        answer: None,
        start: Some(reply),
    };
    desk.queue.push(next, None);
}

/// Refuse a retry when something else is to run first.
fn still_idle(queue: &Queue) -> Result<()> {
    if queue.is_empty() {
        return Ok(());
    }
    Err(Error::Busy("another turn is about to run".to_owned()))
}

/// Queue a turn whose caller waits for the answer instead of the name.
fn enqueue_ask(
    task: String,
    count: Counted,
    desk: Desk<'_>,
    reply: mpsc::UnboundedSender<Result<Answered>>,
) {
    let ask = Pending {
        turn: TurnId::from(desk.ids.next("turn")),
        message: Accepted::from_owner(Input::new(task)),
        source: TurnSource::User,
        count,
        answer: Some(reply),
        start: None,
    };
    desk.queue.push(ask, None);
}

/// Whether a frontend is waiting on the session being idle.
#[derive(Default)]
struct IdleState {
    /// Turns sent and not finished: one running, the rest queued behind it. What the
    /// owner has the session do between turns counts here too.
    busy: u32,
    /// How many of `busy` are no turn.
    between: u32,
    /// The turn that ended last, which is what a waiting frontend is owed.
    last: Option<Arc<TurnOutcome>>,
    /// Why that turn failed, when it did.
    error: Option<String>,
    /// What the model said last in it.
    reply: Option<LastReply>,
    /// The session has ended and will run no more turn.
    ended: bool,
    /// The first write the log refused, kept where an owner can still read it
    /// once the session it happened to is gone.
    lost: Option<SinkError>,
    /// What an owner does just before the session lets go of its lock.
    before_release: Option<LastAct>,
    /// The session has let go of its lock, or does so next.
    released: bool,
    /// Who is at the process that it goes on in without a surface.
    shown_by: Option<watch::Receiver<Attendance>>,
}

impl IdleState {
    /// Whether nothing runs, `judged` is the turn that ended last, and `quiet` agrees.
    fn is_quiet(&self, judged: Option<&TurnId>, quiet: impl FnOnce() -> bool) -> bool {
        let last = self.last.as_ref().map(|last| &last.turn_id);
        self.busy == 0 && !self.ended && last == judged && quiet()
    }
}

type LastAct = Box<dyn FnOnce() + Send>;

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

    /// Count a command or a model switch, which holds the session without being a turn,
    /// until what this gives is dropped.
    fn between(self: &Arc<Self>) -> Between {
        let mut state = self.state();
        state.busy += 1;
        state.between += 1;
        drop(state);
        Between(Arc::clone(self))
    }

    fn finish_between(&self) {
        let idle = {
            let mut state = self.state();
            state.between = state.between.saturating_sub(1);
            state.busy = state.busy.saturating_sub(1);
            state.busy == 0
        };
        if idle {
            self.notify.notify_waiters();
        }
    }

    fn at_work(&self) -> Busy {
        let state = self.state();
        Busy {
            turns: state.busy.saturating_sub(state.between),
            between: state.between,
        }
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

    fn before_release(&self, act: LastAct) {
        {
            let mut state = self.state();
            if !state.released {
                state.before_release = Some(act);
                return;
            }
        }
        act();
    }

    /// The session lets go of its lock next.
    fn release(&self) {
        let act = {
            let mut state = self.state();
            state.released = true;
            state.before_release.take()
        };
        if let Some(act) = act {
            act();
        }
    }

    fn note_error(&self, error: Option<String>) {
        self.state().error = error;
    }

    fn note_reply(&self, reply: Option<LastReply>) {
        self.state().reply = reply;
    }

    /// What `act` gives, done under the lock that a session ends under. `None` for one that
    /// has ended.
    fn while_open<T>(&self, act: impl FnOnce() -> T) -> Option<T> {
        let state = self.state();
        (!state.ended).then(act)
    }

    /// Nothing more will run if nothing is running and `quiet` agrees, both looked
    /// at under the one lock that lets anything new in.
    fn end_if_quiet(&self, judged: Option<&TurnId>, quiet: impl FnOnce() -> bool) -> bool {
        let mut state = self.state();
        if !state.is_quiet(judged, quiet) {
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
                        last: state.last.as_deref().cloned(),
                        error: state.error.clone(),
                        ended: state.ended,
                    };
                }
            }
            notified.await;
        }
    }

    fn release_turn(&self) {
        let idle = {
            let mut state = self.state();
            debug_assert!(state.busy > 0, "a turn is let go of once");
            state.busy = state.busy.saturating_sub(1);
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
                    return state.last.as_deref().cloned().ok_or_else(|| {
                        Error::Invalid(format!("session {id} has finished no turn to report"))
                    });
                }
            }
            notified.await;
        }
    }

    fn state(&self) -> MutexGuard<'_, IdleState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The count of a turn from the moment it is asked for: with the call that asks for it, with
/// the turn while it waits, and while it runs. It is let go of when it is dropped, whoever
/// drops it.
struct Counted(Arc<Idle>);

impl Counted {
    fn by(idle: &Arc<Idle>) -> Self {
        idle.begin();
        Self(Arc::clone(idle))
    }

    /// `None` for a session that has ended.
    fn if_open(idle: &Arc<Idle>) -> Option<Self> {
        idle.begin_if_open().then(|| Self::taken(idle))
    }

    /// The count that `idle` was given before.
    fn taken(idle: &Arc<Idle>) -> Self {
        Self(Arc::clone(idle))
    }

    /// The turn is over with `outcome`, which whoever waited for it is told.
    fn finish(self, outcome: TurnOutcome) {
        self.0.state().last = Some(Arc::new(outcome));
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        self.0.release_turn();
    }
}

impl fmt::Debug for Counted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Counted")
    }
}

/// What holds the session between turns, counted by [`Idle::between`].
struct Between(Arc<Idle>);

impl Drop for Between {
    fn drop(&mut self) {
        self.0.finish_between();
    }
}

/// What the task that drives a session shares with every handle on it.
#[derive(Clone, Copy)]
struct Desk<'a> {
    ids: &'a Ids,
    queue: &'a Queue,
    idle: &'a Arc<Idle>,
}

/// What a driver owes the session even when it never reaches its own ending.
///
/// A task that unwinds -- a provider that panics is the usual way -- drops its
/// mailbox, and a frontend still holding a handle would otherwise wait for an
/// idle that never comes and read a stream nobody closes. Dropping this is the
/// same last act as [`end`], and both are idempotent, so whichever runs first
/// the session ends once and the waiters hear it.
struct LastWords {
    queue: Queue,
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
        // Over before the turns that wait are dropped, so nobody is told of the one before.
        self.idle.end();
        // A handle keeps the queue, and whoever waits for a turn in it waits for the
        // turn to be dropped.
        self.queue.abandon();
        self.idle.release();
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
    queue: Queue,
    watch: Watch,
    shutdown_children: bool,
    interrupt: Option<CancellationToken>,
) -> Option<Error> {
    // Dropped however this task leaves: the body below catches an unwind, but the
    // teardown that follows it can unwind too, and a frontend still holding a
    // handle must not be left waiting on a session that will never end.
    let _last_words = LastWords {
        queue: queue.clone(),
        idle: Arc::clone(&idle),
        fanout: fanout.clone(),
        background: session.background(),
        mail: session.agents().mail().clone(),
    };
    let desk = Desk {
        ids: &ids,
        queue: &queue,
        idle: &idle,
    };
    let _statuses = watch.attention.follow_statuses();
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
        let serving = turns(&mut session, &mut mailbox, desk, &watch, interrupt.as_ref());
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
            Closing::failed(
                &mut deferred,
                Some(Error::Other(format!(
                    "session {} panicked during a turn",
                    session.id()
                ))),
            )
        }
    };
    // Asked while what waits for its turn still counts.
    let quiet = watch.quiet(|| idle.at_work());
    session.run_ends_with_session(closing.reason, quiet);
    // Over first, so that nobody is told of the turn before by what is dropped here: calls
    // that wait for a turn this session will not run.
    idle.end();
    deferred.clear();
    end(
        fanout.as_deref(),
        session,
        closing,
        &children,
        desk,
        shutdown_children,
    )
    .await
}

/// The calls a frontend has sent: those already held back for the turn in flight
/// to end, and those still in the mailbox. A deferred call keeps the order it
/// arrived in, so the two are read as the one stream they are.
struct Mailbox<'a> {
    deferred: &'a mut VecDeque<Call>,
    calls: &'a mut mpsc::UnboundedReceiver<Call>,
}

impl Mailbox<'_> {
    /// The next call to answer. What waited for the provider's key is older than what
    /// comes in, so it goes first.
    async fn recv(&mut self, queue: &Queue) -> Option<Call> {
        tokio::select! {
            biased;
            call = queue.keyed() => Some(call),
            call = self.calls.recv() => call,
        }
    }
}

/// Run the turns until one of them ends the session, and report why it ended.
///
/// Every way out of the turn loop is this value: the teardown belongs to
/// [`drive`], which is the one place that can promise it runs even when the loop
/// itself unwinds.
async fn turns(
    session: &mut Session,
    mailbox: &mut Mailbox<'_>,
    desk: Desk<'_>,
    watch: &Watch,
    interrupt: Option<&CancellationToken>,
) -> Closing {
    let Desk { queue, idle, .. } = desk;
    let mut last = TurnReason::Completed;
    loop {
        let pending = loop {
            if let Some(pending) = queue.next() {
                break pending;
            }
            // An agent that is stopped and a wake that is called off say nothing, so a
            // run is over when nothing is at work, whoever ended that.
            if watch.quiet(|| idle.at_work()) {
                session.run_is_quiet();
            }
            let look_again =
                still_at_work(watch, idle) || watch.run.get() || session.run_limits_stay();
            let time = session.run_time();
            let interrupted = async {
                match interrupt {
                    Some(token) => token.cancelled().await,
                    None => std::future::pending().await,
                }
            };
            let call = tokio::select! {
                biased;
                () = interrupted => {
                    return Closing::interrupted(mailbox);
                }
                call = mailbox.recv(queue) => call,
                () = until(time.as_ref()) => {
                    let at_work = watch.run.get();
                    session.run_out_of_time();
                    if at_work {
                        watch.attention.stopped();
                    }
                    continue;
                }
                () = tokio::time::sleep(RECHECK), if look_again => continue,
            };
            let Some(call) = call else {
                // Every handle is gone: nothing is left to report an ending to.
                return Closing::gone(mailbox, last);
            };
            if let Some(closing) = serve_idle(call, session, mailbox, desk)
                .await
                .ending(mailbox, last)
            {
                return closing;
            }
        };
        // An ask nobody is waiting on any more is not a turn to start for
        // nothing: the asker dropped its receiver before its turn came up.
        if pending
            .answer
            .as_ref()
            .is_some_and(|reply| reply.is_closed())
        {
            continue;
        }
        if matches!(pending.source, TurnSource::Mail) && !session.agents().mail().waiting() {
            continue;
        }
        // Nor one that a run which was given up still had to come.
        let is_own = matches!(
            pending.source,
            TurnSource::Mail | TurnSource::Developer { .. }
        );
        if is_own && session.run_was_given_up() {
            continue;
        }
        match run(session, pending, mailbox, desk, watch, interrupt).await {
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
                            if let Some(closing) = serve_idle(call, session, mailbox, desk)
                                .await
                                .ending(mailbox, last)
                            {
                                return closing;
                            }
                        }
                        // Every handle went as this turn finished, so the turn a
                        // frontend queued behind it is one nobody will read: it is
                        // dropped with the session rather than started for no one.
                        Err(mpsc::error::TryRecvError::Disconnected) => {
                            return Closing::gone(mailbox, last);
                        }
                        Err(mpsc::error::TryRecvError::Empty) => break,
                    }
                }
            }
            Ran::End(closing) => return *closing,
            Ran::Gone(reason) => {
                // Every handle went while the turn ran, so there is no one to
                // report the ending to and nothing to run next. The reason is the
                // cancelled turn's own: `last` still holds the one before it.
                return Closing::gone(mailbox, reason);
            }
        }
    }
}

/// Wait until `time` is up, for good when there is none.
async fn until(time: Option<&RunTime>) {
    match time {
        Some(time) => time.up().await,
        None => std::future::pending().await,
    }
}

/// Whether the work in hand goes on although no turn runs. Once it does not, the owner is
/// told that it is over.
///
/// It has to be looked at again while it does: a wake finishes a moment after the turn it
/// started, and an agent the owner stopped says nothing.
fn still_at_work(watch: &Watch, idle: &Idle) -> bool {
    let Some(work) = watch.work() else {
        return false;
    };
    !watch.standing(|| idle.at_work()).finished || !watch.over(work)
}

/// How a turn spent the calls that arrived while it ran.
enum Ran {
    /// It ended with its own reason, and the session is still open.
    Turn(TurnReason),
    /// A close arrived while it ran, so the session ends instead of running the
    /// turn that follows.
    End(Box<Closing>),
    /// Every handle was dropped while it ran: there is no one left to take the
    /// turn that follows, and no one to ask for the ending either. It carries the
    /// reason it ended on, which is the interrupted turn's and not the last one's.
    Gone(TurnReason),
}

/// Run one turn, serving the frontend's calls for as long as it takes.
async fn run(
    session: &mut Session,
    pending: Pending,
    mailbox: &mut Mailbox<'_>,
    desk: Desk<'_>,
    watch: &Watch,
    interrupt: Option<&CancellationToken>,
) -> Ran {
    let Desk { ids, queue, idle } = desk;
    let attention = &watch.attention;
    let Pending {
        turn,
        mut message,
        source,
        count,
        answer,
        start,
    } = pending;
    let beside = std::mem::take(&mut message.input.beside);
    let has_beside = !beside.is_empty();
    for text in beside {
        session.read_beside_first(text.from, text.text);
    }
    if let Some(reply) = start {
        let started = turn.clone();
        session.on_turn_started(move |outcome| {
            let _ = reply.send(outcome.map(|()| started));
        });
    }
    let sent = message.sent;
    let refused = queue.refusal(&message);
    attention.turn_starts(sent, session.agents());
    let cancel = CancellationToken::new();
    let cancel_source = session.cancel_source();
    cancel_source.set(CancelCause::Interrupt);
    let before = session.entries().len();
    // Open before the turn is first polled: a steer that is already in the mailbox
    // when this turn is picked up is answered by the select below, possibly ahead of
    // the turn's own first step, and an inbox not yet open would send it to the queue.
    queue.steering.open(turn.clone());
    session.run_goes_on(
        &turn,
        matches!(source, TurnSource::User | TurnSource::Retry),
    );
    if session.run_is_unwanted() {
        cancel_source.set(CancelCause::RunInterrupted);
        cancel.cancel();
    }
    let time = session.run_time();

    let mut left = false;
    let mut abandoned = false;
    let mut interrupted = false;
    let mut out_of_time = false;
    let outcome = {
        let sending = async {
            match source {
                TurnSource::User => {
                    session
                        .send_accepted(turn.clone(), message, refused, &cancel)
                        .await
                }
                TurnSource::Developer { trigger } => {
                    session
                        .send_developer_as(turn.clone(), &message.input.text, trigger, &cancel)
                        .await
                }
                TurnSource::Mail => session.read_mail_as(turn.clone(), &cancel).await,
                TurnSource::Retry => session.retry_as(turn.clone(), &cancel).await,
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
                () = until(time.as_ref()), if !out_of_time => {
                    out_of_time = true;
                    cancel_source.set(CancelCause::OutOfTime);
                    cancel.cancel();
                }
                call = mailbox.recv(queue) => match call {
                    Some(call) => {
                        // While this turn runs, only what needs nothing from the
                        // session is answered: the rest waits its end, because a
                        // model switch mid-turn would change the model under the
                        // request already sent.
                        if let Some(waiting) =
                            serve_while_running(call, &cancel, &cancel_source, desk)
                        {
                            mailbox.deferred.push_back(waiting);
                        }
                    }
                    // The last handle is gone, so nobody will read the answer
                    // or end the session: the turn is stopped rather than run to
                    // completion for no one.
                    None => {
                        left = true;
                        cancel_source.set(CancelCause::SessionEnd);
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
            attention.stopped();
            let error = Error::Other(format!("session {} panicked during its turn", session.id()));
            if let Some(reply) = answer {
                let _ = reply.send(Err(error.clone()));
            }
            let mut closing = Closing::failed(mailbox.deferred, Some(error));
            closing.turn = Some(count);
            return Ran::End(Box::new(closing));
        }
    };
    if has_beside {
        session.forget_beside();
    }
    let truncated = session.last_reply_truncated();
    let refused = session.last_reply_refused();
    // Input steered into this turn that it ended without reading, because it was
    // interrupted, failed, or stopped before its next round, is a turn of its own
    // now. It runs ahead of what queued behind this turn and in the order it was
    // typed, and it is counted before this turn's own count is released so that a
    // waiter is never told the session is idle between the two.
    if !interrupted {
        queue.requeue_unread(ids, idle);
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
                .commit(servo_agent_plugin_sdk::CommittedPayload::Warning {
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
    // A turn that was done when the time came up keeps what it earned.
    let out_of_time = out_of_time && reason == TurnReason::Interrupted;
    let ended = if out_of_time {
        Ended::WithError
    } else {
        Ended::of(reason, stopped_by.as_ref())
    };
    let unread = sent.filter(|_| session.entries().len() == before);
    if let Some(fanout) = &watch.fanout {
        fanout.share(session.entries());
    }
    attention.turn_over(ended, unread);
    // Recorded before the count is released, because whoever sees that the session is
    // finished reads in the log how its run went.
    if out_of_time {
        session.run_out_of_time();
    } else if !session.run_turn_over(reason, stopped_by.as_ref(), ended == Ended::WithError)
        && watch.quiet(|| idle.at_work().without_this_turn())
    {
        session.run_is_quiet();
    }
    if cancel_source.get() == CancelCause::RunInterrupted {
        session.run_interrupted();
    }
    if ended == Ended::WithError {
        attention.stopped();
    }
    let said = answer_since(session.entries(), before);
    let finished = TurnOutcome::new(turn, reason, said.clone().unwrap_or_default());
    // Before the count is released: an owner woken by it reads this next.
    idle.note_failure(session.log_failure());
    idle.note_error(outcome.as_ref().err().map(ToString::to_string));
    idle.note_reply(session.last_reply());
    count.finish(match stopped_by {
        Some(stopped_by) => finished.with_stopped_by(stopped_by),
        None => finished,
    });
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
        return Ran::End(Box::new(Closing::interrupted(mailbox)));
    }
    if left {
        return Ran::Gone(reason);
    }
    // The calls that had to wait are answered in the order they arrived. A command
    // asked for as the turn ended was swept in with them, and the session is idle.
    while let Some(call) = mailbox.deferred.pop_front() {
        match serve_idle(call, session, mailbox, desk).await {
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
fn serve_while_running(
    call: Call,
    cancel: &CancellationToken,
    cancel_source: &CancelSource,
    desk: Desk<'_>,
) -> Option<Call> {
    let queue = desk.queue;
    match admitted(call, true, queue)? {
        Call::Interrupt { run, reply } => {
            // Interrupting an idle turn is not an error, and this one is running.
            cancel_source.set(match run {
                true => CancelCause::RunInterrupted,
                false => CancelCause::Interrupt,
            });
            cancel.cancel();
            queue.give_back();
            let _ = reply.send(Ok(()));
            None
        }
        Call::Send {
            message,
            count,
            reply,
        } => {
            enqueue(message, count, desk, reply);
            None
        }
        Call::Steer {
            message,
            count,
            reply,
        } => {
            match queue.steer(message) {
                // The running turn will read it, and it already holds the count that
                // keeps the session busy, so the one `steer` took is released: a
                // waiter has no turn of its own to wait for.
                Ok(turn) => {
                    drop(count);
                    let _ = reply.send(Ok(Delivery::Steered(turn)));
                }
                // The turn has decided its last reply, so this is a turn of its own
                // and keeps the count `steer` took for it.
                Err(NotTaken::Shut(message)) => {
                    enqueue_steered(*message, count, true, desk, reply);
                }
                Err(NotTaken::Unlogged(error)) => {
                    drop(count);
                    let _ = reply.send(Err(error));
                }
            }
            None
        }
        // Asked for an answer, so it queues like a send: the turn it becomes is
        // the turn behind the one running, and the answer is what that turn said.
        Call::Ask { task, count, reply } => {
            enqueue_ask(task, count, desk, reply);
            None
        }
        Call::Retry { count, reply } => {
            drop(count);
            let _ = reply.send(Err(Error::Busy(
                "a turn runs already, so there is none to try again".to_owned(),
            )));
            None
        }
        // Ending the session also stops the turn it is in the middle of, because
        // a frontend that is closing a session is not asking for the answer.
        call @ Call::End { .. } => {
            cancel_source.set(CancelCause::SessionEnd);
            cancel.cancel();
            Some(call)
        }
        call @ (Call::SetModel { .. }
        | Call::SetReasoning { .. }
        | Call::Offers { .. }
        | Call::Pause { .. }) => Some(call),
        Call::Shut { reply, .. } => {
            let _ = reply.send(false);
            None
        }
        // Idle-only: a reload mid-turn would change the prompt and wiring under
        // the turn that is running, so it is refused at once rather than deferred.
        Call::Reload { reply } => {
            let _ = reply.send(Err(Error::Invalid(
                "the session is busy; wait for the current turn to finish, then reload".to_owned(),
            )));
            None
        }
        // Whoever asked need not wait for the turn, only the reload does.
        Call::Apply { reply } => {
            if let Some(reply) = reply {
                let _ = reply.send(Ok(ConfigApplied::AfterTurn));
            }
            Some(Call::Apply { reply: None })
        }
        // A background wake is a turn of its own, queued behind this one.
        Call::Wake {
            input,
            trigger,
            count,
        } => {
            enqueue_wake(input, trigger, count, desk);
            None
        }
        Call::OwnTurn {
            turn,
            input,
            trigger,
            count,
        } => {
            enqueue_own(turn, input, trigger, count, queue);
            None
        }
        Call::Mail { count } => {
            enqueue_mail(count, desk);
            None
        }
        // Idle-only too: a command's result is committed as a message, and one
        // committed while a turn runs would land between its calls and their
        // results. A person's command that is already running is the same answer.
        Call::Shell { reply, .. } => {
            let _ = reply.send(Err(busy()));
            None
        }
        Call::Hold { reply } => {
            let _ = reply.send(None);
            None
        }
    }
}

/// Hand back `call`, unless it is a message that has to wait for the provider's key, as
/// [`Queue::once_keyed`] says, or one with a file the session's model does not take, which
/// is refused: the files were checked before the call was sent, while the session was free
/// to change model.
///
/// One that repeats a message the session has is answered as that one was.
fn admitted(call: Call, waits: bool, queue: &Queue) -> Option<Call> {
    let call = unrepeated(call, queue)?;
    let checked = match &call {
        Call::Send { message, .. } if waits && message.input.terms.is_some() => Err(Error::Busy(
            "a turn runs or waits already, so no run can begin now".to_owned(),
        )),
        Call::Send { message, .. } | Call::Steer { message, .. } => {
            queue.steering.admit(&message.input)
        }
        _ => Ok(()),
    };
    match checked {
        Ok(()) => queue.once_keyed(call, waits),
        Err(error) => {
            refuse(call, error);
            None
        }
    }
}

/// Hand back `call`, unless it is a message under a name that its sender gave to one before,
/// which it is told the turn of. It is no longer counted.
fn unrepeated(call: Call, queue: &Queue) -> Option<Call> {
    let (Call::Send { message, .. } | Call::Steer { message, .. }) = &call else {
        return Some(call);
    };
    let first = message.input.send_id.as_ref();
    let Some((turn, steered)) = first.and_then(|id| queue.board.sent(id)) else {
        return Some(call);
    };
    match call {
        Call::Send { reply, .. } => drop(reply.send(Ok(turn))),
        Call::Steer { reply, .. } if steered => drop(reply.send(Ok(Delivery::Steered(turn)))),
        Call::Steer { reply, .. } => drop(reply.send(Ok(Delivery::Queued(turn)))),
        _ => {}
    }
    None
}

/// Tell who sent `call` why the session did not take it. It is no longer counted then.
fn refuse(call: Call, why: Error) {
    match call {
        Call::Send { reply, .. } => drop(reply.send(Err(why))),
        Call::Steer { reply, .. } => drop(reply.send(Err(why))),
        Call::Ask { reply, .. } => drop(reply.send(Err(why))),
        Call::Retry { reply, .. } => drop(reply.send(Err(why))),
        Call::Shell { reply, .. } => drop(reply.send(Err(why))),
        _ => {}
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
    End(Box<Closing>),
    /// Every handle went while a command ran for a person, so nobody is left to
    /// report an ending to.
    Gone,
}

impl Served {
    /// How the session ends because of this, when it does. `last` is the turn that
    /// ended last, which names the ending when no one asked for it.
    fn ending(self, mailbox: &mut Mailbox<'_>, last: TurnReason) -> Option<Closing> {
        match self {
            Self::Continue => None,
            Self::End(closing) => Some(*closing),
            Self::Gone => Some(Closing::gone(mailbox, last)),
        }
    }
}

/// Answer a call with the session idle, which is the only time it can be driven.
///
/// A command, a model switch, and a pause hold the session for a while with nothing in the
/// queue. They need the mailbox to answer an interrupt while they run, and the idle count so
/// `wait_idle` and the refusals that ask whether the session is busy cover them.
async fn serve_idle(
    call: Call,
    session: &mut Session,
    mailbox: &mut Mailbox<'_>,
    desk: Desk<'_>,
) -> Served {
    let Desk { ids, queue, idle } = desk;
    let Some(call) = admitted(call, !queue.is_empty(), queue) else {
        return Served::Continue;
    };
    match call {
        Call::Shell {
            command,
            first,
            reply,
        } => {
            // A turn that is queued has been promised the session next, and so has a message
            // that waits for the provider's key.
            if !queue.is_empty() || !(first || queue.unrecorded().calls.is_empty()) {
                let _ = reply.send(Err(busy()));
                return Served::Continue;
            }

            let shell_id = CallId::from(ids.next("shell"));
            let counted = idle.between();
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
                mailbox,
                desk,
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
            finish_idle(mailbox, session, desk, counted, left, unlogged).await
        }
        Call::SetModel { spec, reply } => {
            let counted = idle.between();
            let cancel = CancellationToken::new();
            let (result, left) = hold(
                session.set_model_with_cancel(&spec, Some(&cancel)),
                &cancel,
                mailbox,
                desk,
            )
            .await;
            let _ = reply.send(
                result.map(|choice| ModelInfo::new(choice.provider, choice.model, choice.api)),
            );
            finish_idle(mailbox, session, desk, counted, left, false).await
        }
        Call::Pause { over, go_on } => {
            let counted = idle.between();
            let cancel = CancellationToken::new();
            let paused = async {
                let _ = over.send(());
                tokio::select! {
                    _ = go_on => {}
                    () = cancel.cancelled() => {}
                }
            };
            let ((), left) = hold(paused, &cancel, mailbox, desk).await;
            finish_idle(mailbox, session, desk, counted, left, false).await
        }
        // The last of several reads the config as all of them left it.
        Call::Apply { reply: None }
            if mailbox
                .deferred
                .iter()
                .any(|later| matches!(later, Call::Apply { .. })) =>
        {
            Served::Continue
        }
        Call::Shut { quiet, reply } => {
            let shut = idle.busy() == 0 && quiet();
            let _ = reply.send(shut);
            if !shut {
                return Served::Continue;
            }
            // Whoever sent what comes in now is told that the session is gone, which it is
            // as soon as the one who had it shut closes it.
            loop {
                match mailbox.recv(queue).await {
                    Some(Call::End {
                        reason,
                        answer,
                        reply,
                    }) => break Served::End(Box::new(Closing::asked(reason, answer, reply))),
                    Some(_) => {}
                    None => break Served::Gone,
                }
            }
        }
        Call::Send {
            mut message,
            count,
            reply,
        } => {
            if let Some(terms) = message.input.terms.take()
                && let Err(why) = session.begin_run(*terms)
            {
                drop(count);
                let _ = reply.send(Err(why));
                return Served::Continue;
            }
            if queue.is_empty() {
                enqueue_next(message, count, desk, reply);
            } else {
                enqueue(message, count, desk, reply);
            }
            Served::Continue
        }
        // Nothing is running to steer, so the input is a turn of its own.
        Call::Steer {
            message,
            count,
            reply,
        } => {
            enqueue_steered(message, count, !queue.is_empty(), desk, reply);
            Served::Continue
        }
        Call::Ask { task, count, reply } => {
            enqueue_ask(task, count, desk, reply);
            Served::Continue
        }
        Call::Retry { count, reply } => {
            enqueue_retry(session, count, desk, reply);
            Served::Continue
        }
        // Nothing is running, so nothing is cancelled: a frontend's cancel button
        // lands here without knowing what the session was doing.
        Call::Interrupt { run, reply } => {
            queue.give_back();
            if run {
                session.run_interrupted();
            }
            let _ = reply.send(Ok(()));
            Served::Continue
        }
        Call::Reload { reply } => {
            let _ = reply.send(session.reload().await);
            Served::Continue
        }
        Call::Apply { reply: Some(reply) } => {
            let _ = reply.send(session.apply_config().await.map(ConfigApplied::Now));
            Served::Continue
        }
        Call::Apply { reply: None } => {
            match session.apply_config().await {
                Ok(report) => session.config_applied(report),
                Err(error) => session.config_not_applied(&error),
            }
            Served::Continue
        }
        Call::Offers { reply } => {
            let _ = reply.send(session.offers_asked());
            Served::Continue
        }
        Call::SetReasoning { effort, reply } => {
            let _ = reply.send(session.set_reasoning(effort.as_deref()));
            Served::Continue
        }
        Call::Wake {
            input,
            trigger,
            count,
        } => {
            enqueue_wake(input, trigger, count, desk);
            Served::Continue
        }
        Call::OwnTurn {
            turn,
            input,
            trigger,
            count,
        } => {
            enqueue_own(turn, input, trigger, count, queue);
            Served::Continue
        }
        Call::Mail { count } => {
            enqueue_mail(count, desk);
            Served::Continue
        }
        Call::Hold { reply } => {
            let begun = !queue.is_empty()
                || !session.entries().is_empty()
                || session.agents().live() > 0
                || session.agents().has_unread();
            // Dropped when nobody waits for it any more, which lets go of it.
            let _ = reply.send((!begun).then(|| Held::back(session, queue, idle)));
            Served::Continue
        }
        // The end itself is run by `end`, which owns the child-first order and is
        // also the path a dropped mailbox takes.
        Call::End {
            reason,
            answer,
            reply,
        } => Served::End(Box::new(Closing::asked(reason, answer, reply))),
    }
}

/// Hold the session idle while a call of its own runs, answering the calls that
/// arrive meanwhile the way a running turn would.
async fn hold<T>(
    running: impl std::future::Future<Output = T>,
    cancel: &CancellationToken,
    mailbox: &mut Mailbox<'_>,
    desk: Desk<'_>,
) -> (T, bool) {
    futures::pin_mut!(running);
    let mut left = false;
    let outcome = loop {
        if left {
            break running.await;
        }
        tokio::select! {
            done = &mut running => break done,
            call = mailbox.recv(desk.queue) => match call {
                // The same few calls a turn answers while it runs: an interrupt
                // stops it, a send queues behind it, and the rest is refused or
                // waits for it to end.
                Some(call) => {
                    let source = CancelSource::default();
                    if let Some(waiting) = serve_while_running(call, cancel, &source, desk) {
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

async fn finish_idle(
    mailbox: &mut Mailbox<'_>,
    session: &mut Session,
    desk: Desk<'_>,
    counted: Between,
    left: bool,
    unlogged: bool,
) -> Served {
    // A close that arrived while it ran ends the session instead of running the
    // turn that follows, and a frontend waiting on it has to hear that, as for a
    // turn.
    if closing(mailbox) {
        desk.idle.end();
    }
    drop(counted);
    if left {
        return Served::Gone;
    }
    if unlogged {
        return Served::End(Box::new(Closing::failed(mailbox.deferred, None)));
    }
    // The calls that had to wait are answered in the order they arrived. One of
    // them can be an idle call, swept in with the rest as this one ended, so they
    // are served as an idle session would. That is a call to this function, which
    // an `async fn` cannot make without boxing the future.
    while let Some(call) = mailbox.deferred.pop_front() {
        match Box::pin(serve_idle(call, session, mailbox, desk)).await {
            Served::Continue => {}
            ended => return ended,
        }
    }
    Served::Continue
}

/// The end of a session: why it ended, and who is owed the result of the teardown.
struct Closing {
    reason: EndReason,
    /// The checked answer of the run that ends with the session.
    answer: Option<AnswerResult>,
    /// `None` when the mailbox itself closed: the process is ending this session
    /// because every handle on it is gone, so there is no one to report a short
    /// log to.
    ack: Option<oneshot::Sender<Result<()>>>,
    /// Why the driver is ending when it caught an unwind in a turn it could
    /// name, reported to whoever supervises it after teardown.
    failure: Option<Error>,
    /// The turn that it unwound in, which counts until the session is over.
    turn: Option<Counted>,
}

impl Closing {
    /// The end that somebody asked for.
    fn asked(
        reason: EndReason,
        answer: Option<AnswerResult>,
        reply: oneshot::Sender<Result<()>>,
    ) -> Self {
        Self {
            reason,
            answer,
            ack: Some(reply),
            failure: None,
            turn: None,
        }
    }

    /// The session ends although nobody asked in time. A close that waits in `deferred` is
    /// this one then, so whoever asked hears how the teardown went, and does not go on to
    /// resume a log that this session still holds.
    fn unasked(reason: EndReason, deferred: &mut VecDeque<Call>) -> Self {
        let close = deferred
            .iter()
            .position(|call| matches!(call, Call::End { .. }));
        match close.and_then(|at| deferred.remove(at)) {
            Some(Call::End { answer, reply, .. }) => Self::asked(reason, answer, reply),
            _ => Self {
                reason,
                answer: None,
                ack: None,
                failure: None,
                turn: None,
            },
        }
    }

    /// The session cannot go on. `failure` is an unwind that was caught.
    fn failed(deferred: &mut VecDeque<Call>, failure: Option<Error>) -> Self {
        Self {
            answer: None,
            failure,
            ..Self::unasked(EndReason::Error, deferred)
        }
    }

    fn interrupted(mailbox: &mut Mailbox<'_>) -> Self {
        closing(mailbox);
        Self::unasked(EndReason::Interrupted, mailbox.deferred)
    }

    /// Every handle went. The end that one of them asked for counts, and without one it is
    /// the `last` turn that names it.
    fn gone(mailbox: &mut Mailbox<'_>, last: TurnReason) -> Self {
        closing(mailbox);
        let asked = mailbox.deferred.iter().find_map(|call| match call {
            Call::End { reason, .. } => Some(*reason),
            _ => None,
        });
        Self::unasked(asked.unwrap_or_else(|| end_reason(last)), mailbox.deferred)
    }
}

/// End the session, let go of what it held, and tell the closer how it went.
async fn end(
    fanout: Option<&Fanout>,
    mut session: Session,
    closing: Closing,
    children: &Children,
    desk: Desk<'_>,
    shutdown_children: bool,
) -> Option<Error> {
    if let Some(background) = session.background() {
        background.set_wake_listener(None);
    }
    session.agents().mail().set_doorbell(None);
    // The session is marked over before the queued counts are released: a waiter
    // woken by the last count would otherwise be handed the turn that ended
    // before it, rather than told that the turn it waited for was discarded.
    let Desk { queue, idle, .. } = desk;
    idle.end();
    drop(closing.turn);
    // A turn that was queued behind the one that ended never ran, so the id it
    // was given when it was sent names a turn that will not happen: letting go of its
    // count is what a waiting frontend sees.
    queue.abandon();
    let ended = teardown(
        &mut session,
        closing.reason,
        closing.answer,
        children,
        shutdown_children,
    )
    .await;
    idle.note_failure(session.log_failure());
    idle.release();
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
    answer: Option<AnswerResult>,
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
    failure = failure.or(session.end_with(reason, answer).await.err());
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
