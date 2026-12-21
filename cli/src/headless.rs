//! The surface a build has when it links no terminal frontend.
//!
//! `servo run` is not this one. `run` is a command line with flags — a JSONL event
//! stream, `--no-stream`, the exit status the evals read — and those belong to the
//! caller rather than to a frontend. This is the same idea with nothing to
//! configure: open a session through the manager, send the task it was started
//! with, print the answer, and close.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::TurnReason;
use servo_agent_sdk::{
    CreateOpts, EndReason, Error, Frontend, FrontendStart, Opened, Placed, Result, ResumeOpts,
    ResumeTarget, SessionHandle, SessionManager,
};
use tokio::task::JoinHandle;

use crate::manager;
use crate::run;
use crate::style;

/// The one fix every failure that left the log short carries.
const UNWRITABLE: &str = "check that the session directory is writable, then run it again";

/// The non-interactive frontend.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Headless;

#[async_trait]
impl Frontend for Headless {
    fn id(&self) -> &str {
        "headless"
    }

    async fn run(&self, manager: Arc<dyn SessionManager>, start: FrontendStart) -> Result<u8> {
        let here = here()?;
        let opened = open(manager.as_ref(), &start, &here).await?;
        for warning in &opened.warnings {
            eprintln!("{}", style::stderr(format_args!("warning: {warning}")));
        }
        let session = Arc::clone(&opened.session);
        let id = session.id();
        let Some(task) = start.task.as_deref() else {
            // Nothing to run, but the session is open and its log is what a resume
            // would find, so it is named rather than left as a directory.
            // Reported the way a close after a turn is: the session is open, so a
            // close that failed is this run's failure rather than the process's.
            if let Err(error) = manager
                .close(Arc::clone(&session), EndReason::Completed)
                .await
            {
                eprintln!(
                    "{}",
                    style::error(format_args!("the session could not be closed: {error}"))
                );
                eprintln!("{}", style::hint(UNWRITABLE));
                return Ok(1);
            }
            eprintln!("{}", style::resume(&id));
            return Ok(0);
        };
        // Where the session belongs is settled before its first prompt: with
        // `worktree.auto` set, that can be a replacement in a worktree of its own.
        let session = match manager.before_first_send(&session).await {
            Ok(Placed::Kept { note }) => {
                if let Some(note) = note {
                    eprintln!("{}", style::stderr(note));
                }
                session
            }
            Ok(Placed::Moved { opened, note }) => {
                for warning in &opened.warnings {
                    eprintln!("{}", style::stderr(format_args!("warning: {warning}")));
                }
                eprintln!("{}", style::stderr(note));
                // The session it replaces never sent a prompt, so closing it
                // commits nothing and leaves no log behind.
                if let Err(error) = manager.close(session, EndReason::Completed).await {
                    unclosed(&error);
                }
                opened.session
            }
            Err(error) => {
                if let Err(error) = manager.close(Arc::clone(&session), EndReason::Error).await {
                    unclosed(&error);
                }
                eprintln!(
                    "{}",
                    style::error(format_args!("the session could not be placed: {error}"))
                );
                return Ok(1);
            }
        };
        let id = session.id();
        // What the log held before the turn: a resume can carry the failures of
        // the run that ended, and printing those again would blame this one.
        let before = failures(&session).await;
        // Warnings too, and for a reason of their own: a turn that fails without a
        // `model.error` — a reply whose raw bytes could not be written, say — has
        // only a `warning` to say what went wrong, and a frontend that never reads
        // one leaves a caller with an exit code and nothing else.
        let warned = warnings(&session).await.len();
        if let Err(error) = session.send(task).await {
            // The session is open and its log is what a resume reads, so a turn
            // that could not be sent is this run's failure rather than the
            // process's: it is closed and named instead of raised, which would
            // read as a session that never started and point at the configuration.
            let closed = manager.close(Arc::clone(&session), EndReason::Error).await;
            if let Err(error) = closed {
                unclosed(&error);
            }
            eprintln!(
                "{}",
                style::error(format_args!("the turn could not be sent: {error}"))
            );
            eprintln!("{}", style::resume(&id));
            return Ok(1);
        }
        // A turn nothing can stop runs until the process is killed, which is not
        // what Ctrl-C means anywhere else in this build.
        // Watched until the session is closed, not just until the turn ends:
        // closing stops the children's turns too, and that is where a second
        // Ctrl-C is most likely to be needed.
        let watcher = watch_interrupt(Arc::clone(&session));
        let outcome = session.wait_idle().await;
        let outcome = match outcome {
            Ok(outcome) => outcome,
            Err(error) => {
                // The session was open and the turn was sent, so a wait that
                // failed is this run's failure and not a failure to start one: an
                // error out of here would be read as a session that never started
                // and pointed at the configuration, when what ended was the turn.
                // The log says why as well, so it is read out the same way.
                let closed = manager.close(Arc::clone(&session), EndReason::Error).await;
                if let Err(error) = closed {
                    unclosed(&error);
                }
                watcher.abort();
                eprintln!(
                    "{}",
                    style::error(format_args!(
                        "the session ended without answering the turn: {error}"
                    ))
                );
                for error in messages(&session).await.into_iter().skip(before) {
                    eprintln!("{}", style::error(&error));
                }
                for warning in warnings(&session).await.into_iter().skip(warned) {
                    eprintln!("{}", style::stderr(format_args!("warning: {warning}")));
                }
                return Ok(1);
            }
        };
        // Attempted before the close and reported after it: a reader that stopped
        // reading holds the answer's thread on stdout, so the failure comes back
        // here instead of being printed — printed there, it would go into the same
        // full pipe and the close would never be reached. The answer is owed the
        // close, not the other way round.
        let unwritten = write_answer(&outcome.text).await;
        // The turn decides how the session is closed and what the build exits
        // with: a session closed `Completed` over a failed turn tells its
        // `session.end` hooks and the next resume that nothing went wrong.
        let closed = manager
            .close(Arc::clone(&session), end_reason(outcome.reason))
            .await;
        watcher.abort();
        if let Some(unwritten) = unwritten {
            eprintln!("{}", style::stderr(format_args!("warning: {unwritten}")));
        }
        // A provider failure ends the turn `Error` and says why only in the log, so
        // one-shot output that stopped at the exit code would leave a caller with
        // nothing to read. Printed before the resume line, which stays last.
        if outcome.reason == TurnReason::Error {
            for error in messages(&session).await.into_iter().skip(before) {
                eprintln!("{}", style::error(&error));
            }
        }
        // A budget stop leaves nothing in the log a caller can read as a failure,
        // so the exit code alone would say a limit was hit and not which one. Said
        // before the resume line too, which stays last.
        for line in run::stop_lines(outcome.reason, outcome.stopped_by.as_ref()) {
            eprintln!("{line}");
        }
        for warning in warnings(&session).await.into_iter().skip(warned) {
            eprintln!("{}", style::stderr(format_args!("warning: {warning}")));
        }
        // What the build exits with is `servo run`'s answer for the same turn.
        let code = run::exit_code(outcome.reason, outcome.stopped_by.as_ref());
        // A close that failed left the log without the `session.ended` a resume
        // reads, so this run's record is short. It is a failure of this run, not of
        // the process starting, so it is said and counted rather than raised: an
        // error out of here reads as a run that never happened. It outranks only a
        // clean exit, so an interrupt (3) or a budget stop (4) keeps its own code.
        if let Err(error) = closed {
            unclosed(&error);
            return Ok(code.max(1));
        }
        eprintln!("{}", style::resume(&id));
        Ok(code)
    }
}

/// The failures the log has folded, in the order the model reported them.
async fn failures(session: &Arc<dyn SessionHandle>) -> usize {
    session
        .snapshot()
        .await
        .map(|snapshot| snapshot.model_errors.len())
        .unwrap_or_default()
}

/// The warnings the log has folded, in the order it recorded them.
///
/// A warning the turn added is the only account of a failure that never reached
/// the model, so the ones a resume brought are read out and the new ones printed.
async fn warnings(session: &Arc<dyn SessionHandle>) -> Vec<String> {
    session
        .snapshot()
        .await
        .map(|snapshot| snapshot.warnings)
        .unwrap_or_default()
}

/// The failures the log has folded, in the order the model reported them.
async fn messages(session: &Arc<dyn SessionHandle>) -> Vec<String> {
    session
        .snapshot()
        .await
        .map(|snapshot| snapshot.model_errors)
        .unwrap_or_default()
}

/// How a turn ended, as the session it ended is closed.
fn end_reason(reason: TurnReason) -> EndReason {
    match reason {
        TurnReason::Completed | TurnReason::Stopped => EndReason::Completed,
        TurnReason::Interrupted => EndReason::Interrupted,
        TurnReason::Error => EndReason::Error,
    }
}

/// What a Ctrl-C means to a turn that is already running.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CtrlC {
    /// Ask the turn to stop, so it can finish as interrupted and be closed that
    /// way rather than left open mid-turn.
    Interrupt,
    /// The ask was not enough: leave without waiting for the turn to unwind.
    Exit,
}

/// The first Ctrl-C is an ask, the second is a decision.
fn on_ctrl_c(seen: &mut bool) -> CtrlC {
    if *seen {
        CtrlC::Exit
    } else {
        *seen = true;
        CtrlC::Interrupt
    }
}

/// Give Ctrl-C to the running turn, the way `servo run` does.
///
/// The signal may be the only thing that can stop a process with no frontend to
/// close it, so it is handed to the session rather than left to the default
/// handler.
fn watch_interrupt(session: Arc<dyn SessionHandle>) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut seen = false;
        #[cfg(unix)]
        let mut signals = {
            use tokio::signal::unix::{SignalKind, signal};
            match signal(SignalKind::interrupt()) {
                Ok(signals) => signals,
                Err(_) => return,
            }
        };
        loop {
            #[cfg(unix)]
            let arrived = signals.recv().await.is_some();
            #[cfg(not(unix))]
            let arrived = tokio::signal::ctrl_c().await.is_ok();
            if !arrived {
                return;
            }
            match on_ctrl_c(&mut seen) {
                CtrlC::Interrupt => {
                    // Dispatched rather than awaited: the actor answers an
                    // interrupt only while it is between turns, and the wait for
                    // one to land must not stand in front of the second Ctrl-C.
                    let session = Arc::clone(&session);
                    tokio::spawn(async move {
                        let _ = session.interrupt().await;
                    });
                }
                CtrlC::Exit => std::process::exit(3),
            }
        }
    })
}

/// Open the session the start describes, resuming when it named one.
async fn open(manager: &dyn SessionManager, start: &FrontendStart, here: &Path) -> Result<Opened> {
    match &start.resume {
        Some(target) => {
            // A resumed session keeps the model it was opened with unless it is
            // asked for another: `-m` on a resume is an ask like it is on a create.
            // It reaches the manager rather than being set afterwards, because the
            // stored provider is chosen during the resume: a provider that has
            // since been removed or lost its key would fail before a later switch
            // ever ran, and the model asked for is the one to open on.
            let mut opts = ResumeOpts::new(target.clone(), here);
            if let Some(model) = start.model.clone() {
                opts = opts.with_model(model);
            }
            manager
                .resume(opts)
                .await
                .map_err(|error| refused(target, here, error))
        }
        None => {
            let mut opts = CreateOpts::none().with_cwd(here);
            if let Some(model) = start.model.clone() {
                opts = opts.with_model(model);
            }
            manager.create(opts).await
        }
    }
}

/// A resume that found nothing to resume, said the way the target reads.
///
/// Only an absence is rewritten. A session another process holds, or a config that
/// would not load, is the answer the caller needs: calling either of those "no
/// session to resume" would point at the wrong problem.
fn refused(target: &ResumeTarget, here: &Path, error: Error) -> Error {
    let absent = matches!(&error, Error::Invalid(message) if message == manager::NO_SESSION);
    match target {
        ResumeTarget::Latest if absent => {
            Error::Invalid(format!("no session to resume in {}", here.display()))
        }
        _ => error,
    }
}

/// How long the answer is given to reach stdout before the run stops waiting on
/// it.
///
/// Nothing about the answer is worth the run never closing: the session's log is
/// what a resume reads, so a reader that stopped reading costs the output, not the
/// log. The same window a shutdown gives a cancelled command.
const ANSWER_DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);

/// The answer, written so a closed stdout is a failed write and not a panic.
///
/// The `print!` macros panic when the pipe they write to is gone, and a run that
/// unwound there would skip the close: no `session.end` hooks, and a log the next
/// resume has to repair, over output nobody is left to read. A closed pipe is the
/// reader's problem, the way the stream sink treats it, so the run carries on to
/// the close and says what could not be written.
///
/// Written on a thread of its own rather than on this runtime's only thread: a
/// pipe whose reader stopped reading fills and blocks the write, and a surface
/// that blocked on it here would be one whose close, whose deadline, and whose
/// ctrl-c watcher are no longer polled. The wait for it is bounded for the same
/// reason: a reader that never drains is given up on, and the run closes the
/// session it has rather than being held by output nobody is reading.
///
/// A thread and not a blocking task: a blocking task is still the runtime's to
/// wait for when the runtime is dropped, so a write stuck on a stalled reader
/// would outlast the run even after the deadline above. A thread the run does not
/// join is the process's, and the process ends it on the way out.
/// A close that failed left the log without the `session.ended` a resume reads,
/// so the record of this run is short. Said rather than raised: the run is
/// already over, and an error out of here reads as one that never started.
fn unclosed(error: &Error) {
    eprintln!(
        "{}",
        style::error(format_args!("the session could not be closed: {error}"))
    );
    eprintln!("{}", style::hint(UNWRITABLE));
}

/// Write the answer to stdout, and say what to tell the caller when it did not.
///
/// Handed back rather than printed here: the caller closes the session before it
/// says anything, and a warning printed from inside this function would be
/// printed first — onto the very pipe the write could not finish through.
async fn write_answer(text: &str) -> Option<String> {
    let answer = text.to_owned();
    let (wrote, writing) = tokio::sync::oneshot::channel();
    let started = std::thread::Builder::new()
        .name("answer".to_owned())
        .spawn(move || {
            let _ = wrote.send(write_answer_blocking(&answer));
        });
    if let Err(error) = started {
        return Some(format!(
            "the answer could not be written to stdout: {error}"
        ));
    }
    match tokio::time::timeout(ANSWER_DEADLINE, writing).await {
        Ok(Ok(Ok(()))) => None,
        Ok(Ok(Err(_)) | Err(_)) => Some("the answer could not be written to stdout".to_owned()),
        // The thread is left where it is, holding stdout until it returns: nothing
        // this run does can take it back, and the session's close does not need it.
        Err(_) => Some("the answer was not written to stdout in time".to_owned()),
    }
}

/// The write itself, which is the part that can block on a reader.
fn write_answer_blocking(text: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    let text = servo_agent_sdk::display_safe(text);
    let mut out = std::io::stdout().lock();
    out.write_all(text.as_bytes())
        .and_then(|()| {
            if text.is_empty() || text.ends_with('\n') {
                Ok(())
            } else {
                out.write_all(b"\n")
            }
        })
        .and_then(|()| out.flush())
}

fn here() -> Result<PathBuf> {
    std::env::current_dir()
        .map_err(|error| Error::Other(format!("the working directory is unreadable: {error}")))
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use servo_agent_plugin_budgeting::PLUGIN_ID;
    use servo_agent_sdk::{
        ChildSpec, EventStream, ListFilter, Listing, ModelInfo, SessionId, SessionSnapshot,
        Spawned, StoppedBy, TurnId, TurnOutcome,
    };
    use tokio::sync::Notify;

    use super::*;

    #[derive(Clone)]
    struct LocalTurn {
        input: String,
        reply: String,
        reason: TurnReason,
        stopped_by: Option<StoppedBy>,
    }

    impl LocalTurn {
        fn new(input: &str, reply: &str) -> Self {
            Self {
                input: input.to_owned(),
                reply: reply.to_owned(),
                reason: TurnReason::Completed,
                stopped_by: None,
            }
        }

        /// A turn `plugin` ended before the model answered, for `reason`.
        fn stopped(self, plugin: &str, reason: &str) -> Self {
            Self {
                reason: TurnReason::Stopped,
                stopped_by: Some(StoppedBy {
                    plugin: plugin.to_owned(),
                    reason: reason.to_owned(),
                }),
                ..self
            }
        }

        fn interrupted(self) -> Self {
            Self {
                reason: TurnReason::Interrupted,
                ..self
            }
        }
    }

    struct SessionState {
        plan: Option<LocalTurn>,
        busy: bool,
        outcome: Option<TurnOutcome>,
        closed: Option<EndReason>,
        refuse_wait: Option<String>,
    }

    /// The handful of session behavior the headless tests observe, without the
    /// testkit crate that a published crate cannot depend on.
    struct LocalSession {
        id: SessionId,
        state: Mutex<SessionState>,
        idle: Notify,
    }

    impl LocalSession {
        fn new(id: &str, plan: Option<LocalTurn>, refuse_wait: Option<String>) -> Self {
            Self {
                id: SessionId::from(id),
                state: Mutex::new(SessionState {
                    plan,
                    busy: false,
                    outcome: None,
                    closed: None,
                    refuse_wait,
                }),
                idle: Notify::new(),
            }
        }

        fn is_busy(&self) -> bool {
            self.state.lock().unwrap().busy
        }

        fn closed(&self) -> Option<EndReason> {
            self.state.lock().unwrap().closed
        }

        fn finish_turn(&self) {
            let plan = self
                .state
                .lock()
                .unwrap()
                .plan
                .take()
                .expect("the session finished a turn it was never sent");
            let outcome = TurnOutcome::new(TurnId::from("turn-1"), plan.reason, plan.reply);
            let outcome = match plan.stopped_by {
                Some(stopped_by) => outcome.with_stopped_by(stopped_by),
                None => outcome,
            };
            let mut state = self.state.lock().unwrap();
            state.busy = false;
            state.outcome = Some(outcome);
            self.idle.notify_waiters();
        }
    }

    #[async_trait]
    impl SessionHandle for LocalSession {
        fn id(&self) -> SessionId {
            self.id.clone()
        }

        fn depth(&self) -> u8 {
            0
        }

        async fn spawn(&self, _spec: ChildSpec) -> Result<Spawned> {
            Err(Error::Invalid(
                "a local session starts no children".to_owned(),
            ))
        }

        async fn ask(&self, _task: &str) -> Result<String> {
            Err(Error::Invalid("a local session has no ask".to_owned()))
        }

        async fn send(&self, input: &str) -> Result<TurnId> {
            let mut state = self.state.lock().unwrap();
            if let Some(reason) = state.closed {
                return Err(Error::Invalid(format!(
                    "session {} is closed: {reason:?}",
                    self.id
                )));
            }
            match &state.plan {
                Some(plan) if plan.input == input => {}
                Some(plan) => {
                    return Err(Error::Invalid(format!(
                        "session {} was sent {input:?} but its script answers {:?}",
                        self.id, plan.input
                    )));
                }
                None => {
                    return Err(Error::Invalid(format!(
                        "session {} was sent {input:?} with nothing left in its script",
                        self.id
                    )));
                }
            }
            state.busy = true;
            Ok(TurnId::from("turn-1"))
        }

        async fn subscribe(&self, _since: Option<u64>) -> Result<EventStream> {
            Err(Error::Invalid("a local session has no stream".to_owned()))
        }

        async fn snapshot(&self) -> Result<SessionSnapshot> {
            Ok(SessionSnapshot::default())
        }

        async fn interrupt(&self) -> Result<()> {
            Ok(())
        }

        async fn wait_idle(&self) -> Result<TurnOutcome> {
            if let Some(message) = self.state.lock().unwrap().refuse_wait.clone() {
                return Err(Error::Other(message));
            }
            loop {
                let idle = self.idle.notified();
                tokio::pin!(idle);
                idle.as_mut().enable();
                {
                    let state = self.state.lock().unwrap();
                    if !state.busy
                        && let Some(outcome) = &state.outcome
                    {
                        return Ok(outcome.clone());
                    }
                }
                idle.await;
            }
        }

        async fn set_model(&self, _spec: &str) -> Result<ModelInfo> {
            Err(Error::Invalid(
                "a local session has no model switch".to_owned(),
            ))
        }
    }

    /// What the manager answers when the run asks where its session belongs.
    enum Placing {
        /// A replacement in a worktree, which takes over the first session's script.
        Move(String),
        /// git could not make the worktree.
        Fail(String),
    }

    struct LocalManager {
        sessions: Mutex<Vec<Arc<LocalSession>>>,
        script: Mutex<VecDeque<LocalTurn>>,
        refuse_wait: Option<String>,
        refuse_close: Option<String>,
        placing: Mutex<Option<Placing>>,
    }

    impl LocalManager {
        fn new() -> Self {
            Self {
                sessions: Mutex::new(Vec::new()),
                script: Mutex::new(VecDeque::new()),
                refuse_wait: None,
                refuse_close: None,
                placing: Mutex::new(None),
            }
        }

        fn placing(self, placing: Placing) -> Self {
            *self.placing.lock().unwrap() = Some(placing);
            self
        }

        fn scripting(mut self, turns: impl IntoIterator<Item = LocalTurn>) -> Self {
            self.script = Mutex::new(turns.into_iter().collect());
            self
        }

        fn refusing_wait(mut self, message: impl Into<String>) -> Self {
            self.refuse_wait = Some(message.into());
            self
        }

        fn refusing_close(mut self, message: impl Into<String>) -> Self {
            self.refuse_close = Some(message.into());
            self
        }

        fn opened(&self) -> Vec<Arc<LocalSession>> {
            self.sessions.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl SessionManager for LocalManager {
        async fn create(&self, _opts: CreateOpts) -> Result<Opened> {
            let plan = self.script.lock().unwrap().pop_front();
            let local = Arc::new(LocalSession::new(
                "local-session",
                plan,
                self.refuse_wait.clone(),
            ));
            self.sessions.lock().unwrap().push(Arc::clone(&local));
            Ok(Opened {
                session: local,
                warnings: Vec::new(),
            })
        }

        async fn resume(&self, _opts: ResumeOpts) -> Result<Opened> {
            Err(Error::Invalid("a local manager resumes nothing".to_owned()))
        }

        async fn list(&self, _filter: ListFilter) -> Result<Listing> {
            Ok(Listing::default())
        }

        fn models(&self) -> Vec<String> {
            Vec::new()
        }

        async fn before_first_send(&self, session: &Arc<dyn SessionHandle>) -> Result<Placed> {
            let placing = self.placing.lock().unwrap().take();
            match placing {
                None => Ok(Placed::Kept { note: None }),
                Some(Placing::Fail(message)) => Err(Error::Invalid(message)),
                Some(Placing::Move(note)) => {
                    let plan = self
                        .opened()
                        .iter()
                        .find(|local| local.id() == session.id())
                        .and_then(|local| local.state.lock().unwrap().plan.take());
                    let moved = Arc::new(LocalSession::new(
                        "moved-session",
                        plan,
                        self.refuse_wait.clone(),
                    ));
                    self.sessions.lock().unwrap().push(Arc::clone(&moved));
                    Ok(Placed::Moved {
                        opened: Opened {
                            session: moved,
                            warnings: Vec::new(),
                        },
                        note,
                    })
                }
            }
        }

        async fn close(&self, session: Arc<dyn SessionHandle>, reason: EndReason) -> Result<()> {
            if let Some(message) = &self.refuse_close {
                return Err(Error::Other(message.clone()));
            }
            for local in self.sessions.lock().unwrap().iter() {
                if local.id() == session.id() {
                    local.state.lock().unwrap().closed = Some(reason);
                }
            }
            Ok(())
        }
    }

    /// A start with a task to run and nothing else asked for.
    fn start(task: &str) -> FrontendStart {
        FrontendStart {
            task: Some(task.to_owned()),
            ..FrontendStart::default()
        }
    }

    /// End the first turn the run sends, the way a provider would answer it.
    fn ending_the_first_turn(manager: Arc<LocalManager>) -> JoinHandle<()> {
        tokio::spawn(async move {
            loop {
                if let Some(session) = manager.opened().iter().find(|local| local.is_busy()) {
                    session.finish_turn();
                    return;
                }
                tokio::task::yield_now().await;
            }
        })
    }

    #[tokio::test]
    async fn a_turn_that_could_not_be_sent_is_closed_as_an_error_and_exits_one() {
        // A session with no script refuses the turn it is sent, which is the
        // surface finding out that the session it opened cannot be asked.
        let manager = Arc::new(LocalManager::new());
        let code = Headless
            .run(manager.clone(), start("hello"))
            .await
            .expect("a run whose turn could not be sent still reports its own failure");
        assert_eq!(code, 1);
        assert_eq!(
            manager.opened()[0].closed(),
            Some(EndReason::Error),
            "a session whose turn was never sent is closed as the error it is"
        );
    }

    #[tokio::test]
    async fn a_session_that_could_not_be_waited_on_is_read_out_and_closed_as_an_error() {
        let manager = Arc::new(
            LocalManager::new()
                .scripting([LocalTurn::new("hello", "hi")])
                .refusing_wait("the log went missing"),
        );
        let code = Headless
            .run(manager.clone(), start("hello"))
            .await
            .expect("a run whose wait failed reports its own failure");
        assert_eq!(code, 1);
        assert_eq!(
            manager.opened()[0].closed(),
            Some(EndReason::Error),
            "a turn nothing could wait for is not a run that succeeded"
        );
    }

    #[tokio::test]
    async fn a_close_that_failed_exits_one_over_a_turn_that_succeeded() {
        let manager = Arc::new(
            LocalManager::new()
                .scripting([LocalTurn::new("hello", "hi")])
                .refusing_close("the session directory is read-only"),
        );
        let ending = ending_the_first_turn(Arc::clone(&manager));
        let code = Headless
            .run(manager.clone(), start("hello"))
            .await
            .expect("a run whose close failed reports its own failure");
        ending.await.expect("the turn the run waited for was ended");
        assert_eq!(
            code, 1,
            "a turn that succeeded still exits one when its log did not"
        );
        assert_eq!(
            manager.opened()[0].closed(),
            None,
            "a close that failed recorded nothing, which is what the run reports"
        );
    }

    #[tokio::test]
    async fn a_close_that_failed_after_an_interrupt_still_exits_three() {
        let manager = Arc::new(
            LocalManager::new()
                .scripting([LocalTurn::new("hello", "hi").interrupted()])
                .refusing_close("the session directory is read-only"),
        );
        let ending = ending_the_first_turn(Arc::clone(&manager));
        let code = Headless
            .run(manager.clone(), start("hello"))
            .await
            .expect("a run whose close failed reports its own failure");
        ending.await.expect("the turn the run waited for was ended");
        assert_eq!(
            code,
            crate::run::exit_code(TurnReason::Interrupted, None),
            "a close that failed does not turn an interrupted run into a failure"
        );
        assert_eq!(code, 3);
    }

    /// A session the manager moved into a worktree is the one the task goes to,
    /// and the one it replaced, which committed nothing, is closed.
    #[tokio::test]
    async fn a_session_moved_into_a_worktree_runs_the_task_there() {
        let manager = Arc::new(
            LocalManager::new()
                .scripting([LocalTurn::new("hello", "hi")])
                .placing(Placing::Move("Working in worktree `/w`".to_owned())),
        );
        let ending = ending_the_first_turn(Arc::clone(&manager));
        let code = Headless
            .run(manager.clone(), start("hello"))
            .await
            .expect("a run");
        ending.await.expect("the turn the run waited for was ended");
        assert_eq!(code, 0);
        let opened = manager.opened();
        assert_eq!(opened.len(), 2, "the replacement was opened");
        assert_eq!(opened[0].closed(), Some(EndReason::Completed));
        assert_eq!(opened[1].id().as_str(), "moved-session");
        assert_eq!(
            opened[1].closed(),
            Some(EndReason::Completed),
            "the replacement ran the turn and was closed after it"
        );
    }

    /// A placement git could not make fails the run before anything is sent,
    /// rather than quietly running in the checkout the setting meant to keep clean.
    #[tokio::test]
    async fn a_session_that_could_not_be_placed_fails_without_a_turn() {
        let manager = Arc::new(
            LocalManager::new()
                .scripting([LocalTurn::new("hello", "hi")])
                .placing(Placing::Fail("git worktree failed".to_owned())),
        );
        let ending = ending_the_first_turn(Arc::clone(&manager));
        let code = Headless
            .run(manager.clone(), start("hello"))
            .await
            .expect("a run that reports its own failure");
        ending.abort();
        assert_eq!(code, 1);
        assert_eq!(manager.opened()[0].closed(), Some(EndReason::Error));
        assert!(
            manager.opened()[0].state.lock().unwrap().plan.is_some(),
            "the task was never sent"
        );
    }

    #[test]
    fn the_first_ctrl_c_interrupts_and_the_second_leaves() {
        let mut seen = false;
        assert_eq!(on_ctrl_c(&mut seen), CtrlC::Interrupt);
        assert_eq!(on_ctrl_c(&mut seen), CtrlC::Exit);
    }

    #[test]
    fn a_resume_that_failed_for_another_reason_is_not_called_absent() {
        let here = Path::new("/work");
        let held = refused(
            &ResumeTarget::Latest,
            here,
            Error::Locked("session 01J is open in another process".to_owned()),
        );
        assert!(
            held.to_string().contains("another process"),
            "a held session read as {held}"
        );
        let absent = refused(
            &ResumeTarget::Latest,
            here,
            Error::Invalid(manager::NO_SESSION.to_owned()),
        );
        assert_eq!(absent.to_string(), "Invalid: no session to resume in /work");
        // An id names the session it wants, so an absence is already the answer.
        let named = refused(
            &ResumeTarget::Id("01J".to_owned()),
            here,
            Error::Invalid(manager::NO_SESSION.to_owned()),
        );
        assert_eq!(
            named.to_string(),
            format!("Invalid: {}", manager::NO_SESSION)
        );
    }

    #[test]
    fn an_interrupted_turn_closes_interrupted_and_exits_three() {
        assert_eq!(end_reason(TurnReason::Interrupted), EndReason::Interrupted);
        assert_eq!(crate::run::exit_code(TurnReason::Interrupted, None), 3);
    }

    /// Run one scripted turn through the frontend and say what it exits with.
    async fn exit_of(turn: LocalTurn) -> u8 {
        let manager = Arc::new(LocalManager::new().scripting([turn]));
        let ending = ending_the_first_turn(Arc::clone(&manager));
        let code = Headless
            .run(manager.clone(), start("hello"))
            .await
            .expect("a run that finished reports its own code");
        ending.await.expect("the turn the run waited for was ended");
        code
    }

    /// `servo run` answers for a turn the same way, so a script that reads its
    /// exit code reads this one: only an error is 1, and a turn a plugin stopped
    /// is a turn that ended rather than one that failed, unless the budget is the
    /// plugin, which is 4.
    #[tokio::test]
    async fn the_exit_code_is_the_one_servo_run_gives_the_same_turn() {
        let turns = [
            (LocalTurn::new("hello", "hi"), TurnReason::Completed, None),
            (
                LocalTurn::new("hello", "hi").interrupted(),
                TurnReason::Interrupted,
                None,
            ),
            (
                LocalTurn::new("hello", "hi").stopped("curfew", "quiet hours"),
                TurnReason::Stopped,
                Some(("curfew", "quiet hours")),
            ),
            (
                LocalTurn::new("hello", "hi").stopped(PLUGIN_ID, "budget reached: 2 of 2 requests"),
                TurnReason::Stopped,
                Some((PLUGIN_ID, "budget reached: 2 of 2 requests")),
            ),
            (
                LocalTurn::new("hello", "hi").stopped(
                    PLUGIN_ID,
                    "budget cannot be checked: could not read events.jsonl: denied",
                ),
                TurnReason::Stopped,
                Some((
                    PLUGIN_ID,
                    "budget cannot be checked: could not read events.jsonl: denied",
                )),
            ),
        ];
        for (turn, reason, stopped_by) in turns {
            let stopped_by = stopped_by.map(|(plugin, reason)| StoppedBy {
                plugin: plugin.to_owned(),
                reason: reason.to_owned(),
            });
            assert_eq!(
                exit_of(turn).await,
                crate::run::exit_code(reason, stopped_by.as_ref()),
                "{reason:?} by {stopped_by:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_turn_the_budget_stopped_exits_four_and_closes_completed() {
        let manager = Arc::new(LocalManager::new().scripting([
            LocalTurn::new("hello", "").stopped(PLUGIN_ID, "budget reached: 2 of 2 requests"),
        ]));
        let ending = ending_the_first_turn(Arc::clone(&manager));
        let code = Headless
            .run(manager.clone(), start("hello"))
            .await
            .expect("a stopped run reports its own code");
        ending.await.expect("the turn the run waited for was ended");
        assert_eq!(code, 4);
        assert_eq!(
            manager.opened()[0].closed(),
            Some(EndReason::Completed),
            "a stop is a turn that ended, not one that failed: the session closes as it did"
        );
    }

    #[tokio::test]
    async fn a_turn_another_plugin_stopped_still_exits_zero() {
        let code = exit_of(LocalTurn::new("hello", "").stopped("curfew", "quiet hours")).await;
        assert_eq!(code, 0);
    }

    /// A close that failed over a budget stop is a short log, which the run says;
    /// the code is still the one that tells a script the budget ended it.
    #[tokio::test]
    async fn a_close_that_failed_over_a_budget_stop_still_exits_four() {
        let manager = Arc::new(
            LocalManager::new()
                .scripting([LocalTurn::new("hello", "")
                    .stopped(PLUGIN_ID, "budget reached: 2 of 2 requests")])
                .refusing_close("the session directory is read-only"),
        );
        let ending = ending_the_first_turn(Arc::clone(&manager));
        let code = Headless
            .run(manager.clone(), start("hello"))
            .await
            .expect("a run whose close failed reports its own failure");
        ending.await.expect("the turn the run waited for was ended");
        assert_eq!(code, 4);
    }

    #[test]
    fn a_stopped_turn_closes_the_session_completed() {
        assert_eq!(end_reason(TurnReason::Completed), EndReason::Completed);
        assert_eq!(end_reason(TurnReason::Stopped), EndReason::Completed);
        assert_eq!(end_reason(TurnReason::Error), EndReason::Error);
    }
}
