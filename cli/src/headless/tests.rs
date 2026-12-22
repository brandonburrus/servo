use async_trait::async_trait;
use std::collections::VecDeque;
use std::sync::Mutex;

use servo_agent_plugin_budgeting::PLUGIN_ID;
use servo_agent_sdk::{
    ChildSpec, EventStream, ListFilter, Listing, ModelInfo, SessionId, SessionSnapshot, Spawned,
    StoppedBy, TurnId, TurnOutcome,
};
use servo_agent_sdk::{SessionControl, SessionDriver, SessionOps, SessionRef, Sessions};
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
            stopped_by: Some(StoppedBy::new(plugin.to_owned(), reason.to_owned())),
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
impl SessionRef for LocalSession {
    fn id(&self) -> SessionId {
        self.id.clone()
    }

    fn depth(&self) -> u8 {
        0
    }
}

#[async_trait]
impl SessionOps for LocalSession {
    async fn spawn(&self, _spec: ChildSpec) -> Result<Spawned> {
        Err(Error::Invalid(
            "a local session starts no children".to_owned(),
        ))
    }

    async fn ask(&self, _task: &str) -> Result<String> {
        Err(Error::Invalid("a local session has no ask".to_owned()))
    }

    async fn send(&self, input: servo_agent_sdk::Input) -> Result<TurnId> {
        let mut state = self.state.lock().unwrap();
        if let Some(reason) = state.closed {
            return Err(Error::Invalid(format!(
                "session {} is closed: {reason:?}",
                self.id
            )));
        }
        match &state.plan {
            Some(plan) if plan.input == input.text => {}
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
}

#[async_trait]
impl SessionDriver for LocalSession {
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
impl Sessions for LocalManager {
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
    async fn fork(&self, _opts: servo_agent_sdk::ForkOpts) -> Result<servo_agent_sdk::Forked> {
        Err(Error::Invalid("this manager cannot fork".to_owned()))
    }
}

#[async_trait]
impl SessionControl for LocalManager {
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
}

/// A host over `manager`, which places a session as well as opening it.
fn host(manager: &Arc<LocalManager>) -> FrontendHost {
    FrontendHost::new(manager.clone()).with_control(manager.clone())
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
        .run(host(&manager), start("hello"))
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
        .run(host(&manager), start("hello"))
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
        .run(host(&manager), start("hello"))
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
        .run(host(&manager), start("hello"))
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
        .run(host(&manager), start("hello"))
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
        .run(host(&manager), start("hello"))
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
        .run(host(&manager), start("hello"))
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
        let stopped_by =
            stopped_by.map(|(plugin, reason)| StoppedBy::new(plugin.to_owned(), reason.to_owned()));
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
        .run(host(&manager), start("hello"))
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
            .scripting([
                LocalTurn::new("hello", "").stopped(PLUGIN_ID, "budget reached: 2 of 2 requests")
            ])
            .refusing_close("the session directory is read-only"),
    );
    let ending = ending_the_first_turn(Arc::clone(&manager));
    let code = Headless
        .run(host(&manager), start("hello"))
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
