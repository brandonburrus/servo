use std::sync::{Arc, Mutex, Weak};

use async_trait::async_trait;
use futures::StreamExt;
use servo_agent_plugin_sdk::BackgroundProcesses;
use servo_agent_plugin_sdk::Error;
use servo_agent_plugin_sdk::{
    Input, SessionDriver, SessionId, SessionOps, SessionRef, SessionSnapshot, TurnId, TurnReason,
};

use servo_agent_plugin_sdk::{ChildSpec, EventStream, ModelInfo, Result, Spawned, TurnOutcome};
use tokio::sync::{mpsc, oneshot};

use tokio_util::sync::CancellationToken;

use super::Queue;
use super::{
    Call, Closer, Counted, Desk, Driven, EndReason, Fanout, Idle, LastWords, Mailbox, closing,
    enqueue_next, reached_itself, serve_while_running,
};
use crate::accounts::SpendingSources;
use crate::aside::AsideSeed;
use crate::attention::Watch;
use crate::changes::ChangeSources;
use crate::events::DiscardEvents;
use crate::session::CancelSource;
use crate::session::Ids;
use crate::spending::Budget;
use crate::steer::{Accepted, Steering};

mod provider_key;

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

/// A surface that drives the session is told what its commands would be.
#[tokio::test]
async fn a_driven_session_says_what_the_owner_allowed_by_name() {
    let (calls, _mailbox) = mpsc::unbounded_channel();
    let driven = Driven {
        budget: Budget::nowhere(),
        changes: ChangeSources::default(),
        accounts: SpendingSources::default(),
        queue: Queue::default(),
        aside: AsideSeed::default(),
        names: crate::names::Lookup::default(),
        published: Default::default(),
        approvals: Arc::default(),
        permissions: Arc::default(),
        refresher: None,
        hosted: Arc::new(Hosted(SessionId::from("01J0000000000000000000000A"))),
        calls,
        fanout: None,
        idle: Arc::default(),
        watch: Watch::default(),
        telling: tokio::sync::Mutex::default(),
        offline: Arc::default(),
    };

    assert!(driven.allowed_by_name(&["mcp-hub", "search"].map(str::to_owned)));
    assert!(!driven.allowed_by_name(&["mcp-hub", "delete"].map(str::to_owned)));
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
        budget: Budget::nowhere(),
        changes: ChangeSources::default(),
        accounts: SpendingSources::default(),
        queue: Queue::default(),
        aside: AsideSeed::default(),
        names: crate::names::Lookup::default(),
        published: Default::default(),
        approvals: Arc::default(),
        permissions: Arc::default(),
        refresher: None,
        hosted: Arc::new(Hosted(hosted.clone())),
        calls,
        fanout: Some(Fanout::new(
            Arc::new(DiscardEvents),
            Arc::new(DiscardEvents),
            8,
            Vec::new(),
        )),
        idle: Arc::clone(&idle),
        watch: Watch::default(),
        telling: tokio::sync::Mutex::default(),
        offline: Arc::default(),
    };
    let refused = crate::child::EXECUTING
        .scope(hosted.clone(), async {
            driven.send(Input::new("again")).await
        })
        .await;
    assert!(matches!(refused, Err(Error::Reentrant(_))), "{refused:?}");
    assert_eq!(idle.busy(), 0, "the refused turn was not counted");
}

fn desk<'a>(ids: &'a Ids, queue: &'a Queue, idle: &'a Arc<Idle>) -> Desk<'a> {
    Desk { ids, queue, idle }
}

/// A turn queued behind the one that ended never runs, so a frontend waiting
/// on it is told the session is over rather than handed the previous turn's
/// outcome: the ending is published before the queued counts are released.
#[tokio::test]
async fn a_waiter_is_told_the_session_ended_rather_than_given_the_previous_turn() {
    let id = SessionId::from("01J0000000000000000000000A");
    let idle = Arc::new(Idle::default());
    let running = Counted::by(&idle);
    let queued = Counted::by(&idle);
    let waiting = tokio::spawn({
        let idle = Arc::clone(&idle);
        let id = id.clone();
        async move { idle.wait(&id).await }
    });
    tokio::task::yield_now().await;
    running.finish(TurnOutcome::new(
        TurnId::from("01J0000000000000000000001A"),
        TurnReason::Completed,
        "",
    ));
    idle.end();
    drop(queued);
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
    let running = Counted::by(&idle);
    let waiting = tokio::spawn({
        let idle = Arc::clone(&idle);
        let id = id.clone();
        async move { idle.wait(&id).await }
    });
    tokio::task::yield_now().await;
    idle.end();
    running.finish(TurnOutcome::new(
        TurnId::from("01J0000000000000000000001A"),
        TurnReason::Completed,
        "",
    ));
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
            answer: None,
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
        .send(Call::Interrupt { run: false, reply })
        .expect("the mailbox is open");
    assert!(!closing(&mut Mailbox {
        deferred: &mut held,
        calls: &mut mailbox,
    }));
    assert_eq!(held.len(), 1, "an interrupt is held rather than answered");
}

/// Whatever ends a session while a close waits answers that close, and only that one.
#[test]
fn every_ending_answers_the_close_that_waits() {
    type End = fn(&mut Mailbox<'_>) -> super::Closing;
    let endings: [(End, EndReason); 3] = [
        (super::Closing::interrupted, EndReason::Interrupted),
        (
            |mailbox| super::Closing::gone(mailbox, TurnReason::Error),
            EndReason::Completed,
        ),
        (
            |mailbox| super::Closing::failed(mailbox.deferred, None),
            EndReason::Error,
        ),
    ];
    for (ending, reason) in endings {
        for early in [true, false] {
            let mut held = std::collections::VecDeque::new();
            let (calls, mut mailbox) = mpsc::unbounded_channel();
            let (reply, mut answered) = oneshot::channel();
            let close = Call::End {
                reason: EndReason::Completed,
                answer: None,
                reply,
            };
            if early {
                held.push_back(close);
            } else {
                calls.send(close).expect("the mailbox is open");
            }
            let mut mailbox = Mailbox {
                deferred: &mut held,
                calls: &mut mailbox,
            };
            let found = closing(&mut mailbox);
            let closing = ending(&mut mailbox);
            assert!(found);
            assert_eq!(closing.reason, reason);
            let ack = closing.ack.expect("the close is answered");
            ack.send(Ok(())).expect("its sender waits");
            assert!(answered.try_recv().expect("answered").is_ok());
            assert!(held.is_empty());
        }
    }
}

/// A switch asked for in the middle of a turn is not the running turn's to
/// take: the turn that is going is the one the model was chosen for, and
/// changing it under that turn would leave the log naming a model that
/// produced none of it. It is held like a send, un-cancelled and unanswered,
/// and the loop serves it once the turn is over -- which is the turn that
/// then runs on the replacement.
#[test]
fn a_model_switch_asked_for_during_a_turn_waits_for_the_next_one() {
    let queue = Queue::default();
    let (reply, mut answered) = oneshot::channel();
    let held = serve_while_running(
        Call::SetModel {
            spec: "beta/other".to_owned(),
            reply,
        },
        &CancellationToken::new(),
        &CancelSource::default(),
        desk(&Ids::new(), &queue, &Arc::default()),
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
    let queue = Queue::default();
    let (reply, mut answered) = oneshot::channel();
    let held = serve_while_running(
        Call::SetReasoning {
            effort: Some("high".to_owned()),
            reply,
        },
        &CancellationToken::new(),
        &CancelSource::default(),
        desk(&Ids::new(), &queue, &Arc::default()),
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
        budget: Budget::nowhere(),
        changes: ChangeSources::default(),
        accounts: SpendingSources::default(),
        queue: Queue::default(),
        approvals: Arc::default(),
        permissions: Arc::default(),
        refresher: None,
        hosted: Arc::new(Hosted(hosted.clone())),
        calls,
        fanout: Some(Fanout::new(
            Arc::new(DiscardEvents),
            Arc::new(DiscardEvents),
            8,
            Vec::new(),
        )),
        idle: Arc::new(Idle::default()),
        aside: AsideSeed::default(),
        names: crate::names::Lookup::default(),
        published: Default::default(),
        watch: Watch::default(),
        telling: tokio::sync::Mutex::default(),
        offline: Arc::default(),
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
        budget: Budget::nowhere(),
        changes: ChangeSources::default(),
        accounts: SpendingSources::default(),
        queue: Queue::default(),
        approvals: Arc::default(),
        permissions: Arc::default(),
        refresher: None,
        hosted: Arc::new(Hosted(hosted)),
        calls,
        fanout: Some(Fanout::new(
            Arc::new(DiscardEvents),
            Arc::new(DiscardEvents),
            8,
            Vec::new(),
        )),
        idle: Arc::new(Idle::default()),
        aside: AsideSeed::default(),
        names: crate::names::Lookup::default(),
        published: Default::default(),
        watch: Watch::default(),
        telling: tokio::sync::Mutex::default(),
        offline: Arc::default(),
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
    let queue = Queue::default();
    let (reply, mut answered) = oneshot::channel();
    let held = serve_while_running(
        Call::Shell {
            command: "ls".to_owned(),
            first: false,
            reply,
        },
        &CancellationToken::new(),
        &CancelSource::default(),
        desk(&Ids::new(), &queue, &Arc::default()),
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
        Call::Interrupt { run: false, reply },
        &cancel,
        &CancelSource::default(),
        desk(&Ids::new(), &Queue::default(), &Arc::default()),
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
        fn write(&self, event: servo_agent_plugin_sdk::Event) -> std::io::Result<()> {
            if let servo_agent_plugin_sdk::EventPayload::ShellFinished { command, .. } =
                event.payload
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
            automation: None,
            purpose: None,
            handed_off_from: None,
            source: None,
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
            &servo_agent_plugin_sdk::PromptEnv::new("linux", "x86_64", "."),
            &servo_agent_plugin_sdk::Contributions::default(),
            &[],
            SYSTEM_PROMPT_WARN_LIMIT,
        )
        .await,
        Arc::new(NoProvider),
        Shell::new(Arc::new(LocalExecutor::new()), ShellSettings::new(&cwd)),
        Emitter::new(Arc::clone(&finished) as Arc<dyn EventSink>),
    );
    let (calls, mut inbox) = mpsc::unbounded_channel();
    let mut deferred = std::collections::VecDeque::new();
    let (second_reply, mut second) = oneshot::channel();
    deferred.push_back(Call::Shell {
        command: "echo second".to_owned(),
        first: false,
        reply: second_reply,
    });
    let mut mailbox = Mailbox {
        deferred: &mut deferred,
        calls: &mut inbox,
    };
    let (first_reply, mut first) = oneshot::channel();
    let idle = Arc::new(Idle::default());

    let served = super::serve_idle(
        Call::Shell {
            command: "echo first".to_owned(),
            first: false,
            reply: first_reply,
        },
        &mut session,
        &mut mailbox,
        desk(&Ids::new(), &Queue::default(), &idle),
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
impl servo_agent_plugin_sdk::Provider for NoProvider {
    fn id(&self) -> &str {
        "chat_completions"
    }

    fn encode(
        &self,
        _: &servo_agent_plugin_sdk::ModelRequest,
    ) -> Result<servo_agent_plugin_sdk::WireRequest> {
        Err(Error::Other("no model".to_owned()))
    }

    fn encoder_version(&self) -> u32 {
        0
    }

    async fn send(
        &self,
        _: servo_agent_plugin_sdk::WireRequest,
        _: CancellationToken,
    ) -> Result<futures::stream::BoxStream<'static, Result<servo_agent_plugin_sdk::ModelDelta>>>
    {
        Err(Error::Other("no model".to_owned()))
    }
}

/// A session that only has to exist for a handle to be built on it.
struct Hosted(SessionId);

#[async_trait]
impl SessionRef for Hosted {
    fn id(&self) -> SessionId {
        self.0.clone()
    }

    fn depth(&self) -> u8 {
        0
    }
}

#[async_trait]
impl SessionOps for Hosted {
    async fn spawn(&self, _spec: ChildSpec) -> Result<Spawned> {
        Err(Error::Other("nothing to spawn".to_owned()))
    }

    fn allowed_by_name(&self, argv: &[String]) -> bool {
        argv == ["mcp-hub", "search"]
    }
}

#[async_trait]
impl SessionDriver for Hosted {
    async fn ask(&self, _task: &str) -> Result<String> {
        Err(Error::Other("nothing to ask".to_owned()))
    }

    async fn send(&self, _input: servo_agent_plugin_sdk::Input) -> Result<TurnId> {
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
    ) -> Result<servo_agent_plugin_sdk::ReasoningInfo> {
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
        idle: Arc::default(),
        attached: crate::AttachedEnv::default(),
        owner: Weak::new(),
    };
    drop(calls);
    assert!(
        mailbox.recv().await.is_none(),
        "the mailbox closes with the last handle"
    );
    let refused = closer.close(EndReason::Completed).await;
    assert!(refused.is_err(), "there is no session left to close");
}

/// The ending itself can fall over, and what an owner has to do before the session lets go
/// is done all the same.
#[test]
fn the_last_words_tell_the_owner_once() {
    let told = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let idle = Arc::new(Idle::default());
    let count = Arc::clone(&told);
    idle.before_release(Box::new(move || {
        count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }));
    let last = || LastWords {
        queue: Queue::default(),
        idle: Arc::clone(&idle),
        fanout: None,
        background: None,
        mail: Default::default(),
    };
    drop(last());
    drop(last());
    assert_eq!(told.load(std::sync::atomic::Ordering::SeqCst), 1);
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
        queue: Queue::default(),
        idle: Arc::clone(&idle),
        fanout: Some(Arc::clone(&fanout)),
        background: None,
        mail: Default::default(),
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
        queue: Queue::default(),
        idle,
        fanout: Some(fanout),
        background: Some(Arc::clone(&background)),
        mail: Default::default(),
    });
    let error = background
        .wake(servo_agent_plugin_sdk::BackgroundWake::All)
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
        budget: Budget::nowhere(),
        changes: ChangeSources::default(),
        accounts: SpendingSources::default(),
        queue: Queue::default(),
        hosted: crate::child::CurrentSession::handle(
            crate::child::Hosting::new(SessionId::from("01J0000000000000000000000A"), 0, "/work")
                .with_faults(faults.clone()),
            Arc::new(NoChildren),
            crate::events::Emitter::new(Arc::new(DiscardEvents)),
            crate::child::Children::new(),
        ),
        calls,
        fanout: Some(Fanout::new(
            Arc::new(DiscardEvents),
            Arc::new(DiscardEvents),
            8,
            Vec::new(),
        )),
        idle: Arc::new(Idle::default()),
        approvals: Arc::default(),
        permissions: Arc::default(),
        refresher: None,
        aside: AsideSeed::default(),
        names: crate::names::Lookup::default(),
        published: Default::default(),
        watch: Watch::default(),
        telling: tokio::sync::Mutex::default(),
        offline: Arc::default(),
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
        budget: Budget::nowhere(),
        changes: ChangeSources::default(),
        accounts: SpendingSources::default(),
        queue: Queue::default(),
        hosted: crate::child::CurrentSession::handle(
            hosting,
            Arc::new(NoChildren),
            crate::events::Emitter::new(Arc::new(DiscardEvents)),
            crate::child::Children::new(),
        ),
        calls: calls.clone(),
        fanout: Some(Fanout::new(
            Arc::new(DiscardEvents),
            Arc::new(DiscardEvents),
            8,
            Vec::new(),
        )),
        idle: Arc::new(Idle::default()),
        approvals: Arc::default(),
        permissions: Arc::default(),
        refresher: None,
        aside: AsideSeed::default(),
        names: crate::names::Lookup::default(),
        published: Default::default(),
        watch: Watch::default(),
        telling: tokio::sync::Mutex::default(),
        offline: Arc::default(),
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

    // A run can lose the network after the handle was made.
    let hosting = crate::child::Hosting::new(id(), 0, "/work");
    let offline = Arc::clone(&hosting.place().offline);
    let handle = driven(hosting);
    assert!(!handle.is_offline());
    offline.store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(handle.is_offline());

    // What a read-only session says last could have another one write for it, as a message of
    // its could.
    let reply = |read_only| {
        let place = crate::Place {
            read_only,
            ..crate::Place::default()
        };
        let hosting = crate::child::Hosting::new(id(), 0, "/work").with_place(place);
        let limits = servo_agent_plugin_sdk::protocol::connection::ReadLimits::default();
        let reply = driven(hosting).reply_to(&limits, "done", 20);
        reply.map(|reply| reply.text).map_err(|why| why.to_string())
    };
    // Nothing here says what confines either, which is asked only after that.
    assert!(!reply(false).expect_err("unknown").contains("read-only"));
    assert!(reply(true).expect_err("left out").contains("read-only"));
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
        budget: Budget::nowhere(),
        changes: ChangeSources::default(),
        accounts: SpendingSources::default(),
        queue: Queue::default(),
        aside: AsideSeed::default(),
        names: crate::names::Lookup::default(),
        published: Default::default(),
        hosted,
        calls,
        fanout: Some(Fanout::new(
            Arc::new(DiscardEvents),
            Arc::new(DiscardEvents),
            8,
            Vec::new(),
        )),
        idle: Arc::new(Idle::default()),
        approvals: Arc::default(),
        permissions: Arc::default(),
        refresher: None,
        watch: Watch::default(),
        telling: tokio::sync::Mutex::default(),
        offline: Arc::default(),
    };

    assert!(
        driven.context().await.expect("readable").entries.is_empty(),
        "a session with no message has none to name"
    );
    assert!(
        driven
            .edit_context(servo_agent_plugin_sdk::ContextEdit::pin(vec![
                "msg_1".into()
            ]))
            .await
            .is_err(),
        "so a pin of one is refused"
    );

    shared.set(
        servo_agent_plugin_sdk::ContextInfo::default().with_entries(vec![
            servo_agent_plugin_sdk::ContextEntry::new("msg_1", "user", 5),
        ]),
    );
    driven
        .edit_context(servo_agent_plugin_sdk::ContextEdit::pin(vec![
            "msg_1".into(),
        ]))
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
        budget: Budget::nowhere(),
        changes: ChangeSources::default(),
        accounts: SpendingSources::default(),
        queue: Queue::default(),
        aside: AsideSeed::default(),
        names: crate::names::Lookup::default(),
        published: shared.clone(),
        hosted,
        calls,
        fanout: Some(Fanout::new(
            Arc::new(DiscardEvents),
            Arc::new(DiscardEvents),
            8,
            Vec::new(),
        )),
        // A turn is running: the mailbox would not be read until it ended.
        idle: Arc::new({
            let idle = Idle::default();
            idle.begin();
            idle
        }),
        approvals: Arc::default(),
        permissions: Arc::default(),
        refresher: None,
        watch: Watch::default(),
        telling: tokio::sync::Mutex::default(),
        offline: Arc::default(),
    };

    let refused = driven.system_prompt().await.expect_err("nothing published");
    assert!(refused.to_string().contains("system prompt"), "{refused}");

    let mut report = servo_agent_plugin_sdk::PromptReport::default();
    report.text = "You are servo.".to_owned();
    shared.set_prompt(report.clone());
    assert_eq!(driven.system_prompt().await.expect("published"), report);
}

/// A frontend inspects the session from the events its fanout holds, so it answers
/// while a turn is running, without going through the mailbox the turn is holding.
#[tokio::test]
async fn a_frontend_inspects_the_session_while_a_turn_runs() {
    use servo_agent_plugin_sdk::{ContentPart, Event, MsgId};
    let history = vec![Event::committed(
        1,
        "2026-12-09T10:00:00.000Z",
        servo_agent_plugin_sdk::CommittedPayload::UserMessage {
            keyed: Vec::new(),
            typed: None,
            drafted: false,
            msg_id: MsgId::from("msg_1"),
            content: vec![ContentPart::Text {
                text: "go".to_owned(),
            }],
            steered: false,
            queue_id: None,
        },
    )];
    let (calls, _mailbox) = mpsc::unbounded_channel();
    let idle = Idle::default();
    idle.begin();
    let driven = Driven {
        budget: Budget::nowhere(),
        changes: ChangeSources::default(),
        accounts: SpendingSources::default(),
        queue: Queue::default(),
        aside: AsideSeed::default(),
        names: crate::names::Lookup::default(),
        published: Default::default(),
        hosted: crate::child::CurrentSession::handle(
            crate::child::Hosting::new(SessionId::from("01J0000000000000000000000A"), 0, "/work"),
            Arc::new(NoChildren),
            crate::events::Emitter::new(Arc::new(DiscardEvents)),
            crate::child::Children::new(),
        ),
        calls,
        fanout: Some(Fanout::new(
            Arc::new(DiscardEvents),
            Arc::new(DiscardEvents),
            8,
            history,
        )),
        idle: Arc::new(idle),
        approvals: Arc::default(),
        permissions: Arc::default(),
        refresher: None,
        watch: Watch::default(),
        telling: tokio::sync::Mutex::default(),
        offline: Arc::default(),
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
    struct Keep(std::sync::Mutex<Vec<servo_agent_plugin_sdk::EventPayload>>);
    impl crate::events::EventSink for Keep {
        fn write(&self, event: servo_agent_plugin_sdk::Event) -> std::io::Result<()> {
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
        budget: Budget::nowhere(),
        changes: ChangeSources::default(),
        accounts: SpendingSources::default(),
        queue: Queue::default(),
        aside: AsideSeed::default(),
        names: crate::names::Lookup::default(),
        published: Default::default(),
        hosted,
        calls,
        fanout: Some(Fanout::new(
            Arc::new(DiscardEvents),
            Arc::new(DiscardEvents),
            8,
            Vec::new(),
        )),
        idle,
        approvals: Arc::default(),
        permissions: Arc::default(),
        refresher: None,
        watch: Watch::default(),
        telling: tokio::sync::Mutex::default(),
        offline: Arc::default(),
    };

    driven.rename("  a name ").await.expect("a rename");

    assert_eq!(
        *keep.0.lock().expect("the record"),
        vec![servo_agent_plugin_sdk::EventPayload::SessionRenamed {
            title: "a name".to_owned(),
            generated: false,
        }]
    );
    // What became of the changes of a fork is written the same way: whoever takes them keeps
    // every turn from starting, and waiting for one would be waiting for ever.
    let snapshot = "abc".to_owned();
    let back = servo_agent_plugin_sdk::ForkTake::Untaken {
        snapshot: snapshot.clone(),
    };
    driven.record_take(back).await.expect("a record");
    assert_eq!(
        keep.0.lock().expect("the record").last(),
        Some(&servo_agent_plugin_sdk::EventPayload::ForkUntaken { snapshot })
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
        budget: Budget::nowhere(),
        changes: ChangeSources::default(),
        accounts: SpendingSources::default(),
        queue: Queue::default(),
        aside: AsideSeed::default(),
        names: crate::names::Lookup::default(),
        published: Default::default(),
        approvals: Arc::default(),
        permissions: Arc::default(),
        refresher: None,
        hosted: Arc::new(Hosted(hosted.clone())),
        calls,
        fanout: Some(Fanout::new(
            Arc::new(DiscardEvents),
            Arc::new(DiscardEvents),
            8,
            Vec::new(),
        )),
        idle,
        watch: Watch::default(),
        telling: tokio::sync::Mutex::default(),
        offline: Arc::default(),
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
        budget: Budget::nowhere(),
        changes: ChangeSources::default(),
        accounts: SpendingSources::default(),
        queue: Queue::default(),
        aside: AsideSeed::default(),
        names: crate::names::Lookup::default(),
        published: Default::default(),
        approvals: Arc::default(),
        permissions: Arc::default(),
        refresher: None,
        hosted: Arc::new(Hosted(hosted.clone())),
        calls,
        fanout: Some(Fanout::new(
            Arc::new(DiscardEvents),
            Arc::new(DiscardEvents),
            8,
            Vec::new(),
        )),
        idle,
        watch: Watch::default(),
        telling: tokio::sync::Mutex::default(),
        offline: Arc::default(),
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
        budget: Budget::nowhere(),
        changes: ChangeSources::default(),
        accounts: SpendingSources::default(),
        queue: Queue::default(),
        aside: AsideSeed::default(),
        names: crate::names::Lookup::default(),
        published: Default::default(),
        approvals: Arc::default(),
        permissions: Arc::default(),
        refresher: None,
        hosted: Arc::new(Hosted(hosted.clone())),
        calls,
        fanout: Some(Fanout::new(
            Arc::new(DiscardEvents),
            Arc::new(DiscardEvents),
            8,
            Vec::new(),
        )),
        idle,
        watch: Watch::default(),
        telling: tokio::sync::Mutex::default(),
        offline: Arc::default(),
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
        budget: Budget::nowhere(),
        changes: ChangeSources::default(),
        accounts: SpendingSources::default(),
        queue: Queue::default(),
        aside: AsideSeed::default(),
        names: crate::names::Lookup::default(),
        published: Default::default(),
        approvals: Arc::default(),
        permissions: Arc::default(),
        refresher: None,
        hosted: Arc::new(Hosted(hosted.clone())),
        calls,
        fanout: Some(Fanout::new(
            Arc::new(DiscardEvents),
            Arc::new(DiscardEvents),
            8,
            Vec::new(),
        )),
        idle: Arc::clone(&idle),
        watch: Watch::default(),
        telling: tokio::sync::Mutex::default(),
        offline: Arc::default(),
    };
    let refused = crate::child::EXECUTING
        .scope(hosted, async { driven.steer(Input::new("hello")).await })
        .await;
    assert!(matches!(refused, Err(Error::Reentrant(_))), "{refused:?}");
    assert_eq!(idle.busy(), 0, "a refused steer is not counted as a turn");
}

fn said(text: &str) -> Accepted {
    Accepted::plain(Input::new(text))
}

fn steered_by(steering: Steering) -> Queue {
    Queue {
        steering,
        ..Queue::default()
    }
}

/// An input the running turn takes is released from the count `steer` made
/// for it: the turn it joined already holds the one that keeps the session
/// busy, so a waiter must not be left waiting for a turn that was never made.
#[test]
fn steered_input_the_running_turn_takes_does_not_stay_counted() {
    let steering = Steering::default();
    steering.open(servo_agent_plugin_sdk::TurnId::from("turn_1"));
    let idle = Arc::default();
    let _running = Counted::by(&idle);
    let queue = steered_by(steering);
    let (reply, mut answered) = oneshot::channel();
    let held = serve_while_running(
        Call::Steer {
            message: said("use the v2 api"),
            count: Counted::by(&idle),
            reply,
        },
        &CancellationToken::new(),
        &CancelSource::default(),
        desk(&Ids::new(), &queue, &idle),
    );
    assert!(held.is_none(), "a steer is answered at once");
    assert!(queue.is_empty(), "it joined the turn instead of queueing");
    assert_eq!(
        answered.try_recv().expect("answered at once").unwrap(),
        servo_agent_plugin_sdk::Delivery::Steered(servo_agent_plugin_sdk::TurnId::from("turn_1"))
    );
    assert_eq!(idle.busy(), 1, "only the running turn is still counted");
    let waiting = queue.steering.close().remove(0);
    assert_eq!(waiting.input, Input::new("use the v2 api"));
}

/// Once the running turn has decided its last reply, an input has nowhere to
/// go but a turn of its own, and it keeps the count `steer` took for it.
#[test]
fn steered_input_the_turn_cannot_take_is_queued_and_stays_counted() {
    let steering = Steering::default();
    steering.open(servo_agent_plugin_sdk::TurnId::from("turn_1"));
    assert!(steering.close_if_empty(), "the last reply is decided");
    let idle = Arc::default();
    let _running = Counted::by(&idle);
    let queue = steered_by(steering);
    let (reply, mut answered) = oneshot::channel();
    let held = serve_while_running(
        Call::Steer {
            message: said("one more thing"),
            count: Counted::by(&idle),
            reply,
        },
        &CancellationToken::new(),
        &CancelSource::default(),
        desk(&Ids::new(), &queue, &idle),
    );
    assert!(held.is_none());
    let servo_agent_plugin_sdk::Delivery::Queued(turn) = answered
        .try_recv()
        .expect("answered at once")
        .expect("not an error")
    else {
        panic!("the inbox was shut, so the input is queued");
    };
    let next = queue.next().expect("it is queued");
    assert_eq!(next.turn, turn, "the id handed back names the queued turn");
    assert_eq!(next.message.input.text, "one more thing");
    assert!(queue.next().is_none(), "once");
    assert_eq!(idle.busy(), 2, "the queued turn is waited for");
}

/// Input a turn leaves unread moves from its inbox to the queue, and is listed all
/// along. Whoever takes it back meanwhile finds it in one or the other.
#[test]
fn a_message_can_be_taken_back_while_it_moves() {
    let ids = Ids::new();
    let turn = servo_agent_plugin_sdk::TurnId::from("turn_1");
    for _ in 0..2_000 {
        let queue = Queue::default();
        queue.steering.post_on(queue.board.clone());
        queue.steering.open(turn.clone());
        queue.steer(said("mine")).expect("the inbox is open");
        let id = servo_agent_plugin_sdk::QueueId::new("queue_1");
        let idle = Arc::default();
        let taken = std::thread::scope(|threads| {
            let taking =
                threads.spawn(|| queue.withdraw(&id, servo_agent_plugin_sdk::Withdrawal::Taken));
            queue.requeue_unread(&ids, &idle);
            taking.join().expect("it does not panic")
        });
        assert_eq!(taken, Some(Input::new("mine")));
        assert!(queue.is_empty() && queue.steering.close().is_empty());
        assert_eq!(idle.busy(), 0, "nothing is left to wait for");
    }
}

/// A message that starts at once is on its way when its sender is told of it, so it has
/// a name in the log and is not there to be taken back.
#[test]
fn a_message_that_starts_at_once_cannot_be_taken_back() {
    let queue = Queue::default();
    let idle = Arc::default();
    let message = Accepted {
        remote: true,
        ..said("go")
    };
    let (reply, _answer) = oneshot::channel();
    enqueue_next(
        message,
        Counted::by(&idle),
        desk(&Ids::new(), &queue, &idle),
        reply,
    );
    let id = servo_agent_plugin_sdk::QueueId::new("queue_1");
    let taken = queue.withdraw(&id, servo_agent_plugin_sdk::Withdrawal::Taken);
    assert_eq!(taken, None);
    let next = queue.next().expect("it is still there to run");
    assert_eq!(next.message.queue_id, Some(id));
    assert_eq!(idle.busy(), 1);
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
        hosted.send(Input::new("hello")).await.err(),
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
    use servo_agent_plugin_sdk::TextDelta;

    use std::collections::VecDeque;
    use std::io;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use async_trait::async_trait;
    use futures::StreamExt;
    use futures::stream::BoxStream;
    use servo_agent_plugin_sdk::{
        BackgroundProcesses, BackgroundState, BackgroundStatus, BackgroundWake,
        BackgroundWakeEvent, ContentPart, Event, EventPayload, FinishReason, Input, Message,
        ModelDelta, ModelRequest, PromptEnv, TurnReason, Usage, WireRequest,
    };
    use servo_agent_plugin_sdk::{
        Provider, SessionDriver, SessionHandle, SessionOps, SessionRef, StreamItem,
    };
    use tokio::sync::Notify;
    use tokio_util::sync::CancellationToken;

    use super::super::{Call, Children, Closer, EndReason, Fanout, Idle, deliver_wake, start};
    use super::Error;
    use crate::background::wake_prompt;
    use crate::session::{Session, SessionSettings};
    use crate::{
        Emitter, EventSink, LocalExecutor, RetryPolicy, SYSTEM_PROMPT_WARN_LIMIT, Shell,
        ShellSettings,
    };

    mod queue_order;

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

        fn encode(&self, req: &ModelRequest) -> servo_agent_plugin_sdk::Result<WireRequest> {
            self.requests
                .lock()
                .expect("the test owns its lock")
                .push(req.clone());
            Ok(WireRequest::new(b"{}".to_vec()))
        }

        fn encoder_version(&self) -> u32 {
            0
        }

        async fn send(
            &self,
            _wire: WireRequest,
            _cancel: CancellationToken,
        ) -> servo_agent_plugin_sdk::Result<
            BoxStream<'static, servo_agent_plugin_sdk::Result<ModelDelta>>,
        > {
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
                        Ok(ModelDelta::Text(TextDelta::new("ok"))),
                        Ok(ModelDelta::Finish {
                            finish_reason: FinishReason::new(FinishReason::STOP),
                            usage: Usage::default(),
                        }),
                    ])))
                }
                // Running out of script fails the turn: a loop that asks the
                // model one time too many is a test failure, not a hang.
                None => Err(servo_agent_plugin_sdk::Error::Other(
                    "the script ran out".to_owned(),
                )),
                Some(Reply::Answers) => Ok(Box::pin(futures::stream::iter(vec![
                    Ok(ModelDelta::Text(TextDelta::new("ok"))),
                    Ok(ModelDelta::Finish {
                        finish_reason: FinishReason::new(FinishReason::STOP),
                        usage: Usage::default(),
                    }),
                ]))),
                Some(Reply::Calls) => Ok(Box::pin(futures::stream::iter(vec![
                    Ok(ModelDelta::ToolCall {
                        index: 0,
                        id: Some(servo_agent_plugin_sdk::CallId::from("call_1")),
                        name: Some("bash".to_owned()),
                        arguments: Some(r#"{"command":"true","description":"check"}"#.to_owned()),
                        opaque: None,
                    }),
                    Ok(ModelDelta::Finish {
                        finish_reason: FinishReason::new(FinishReason::TOOL_CALLS),
                        usage: Usage::default(),
                    }),
                ]))),
                Some(Reply::SaysThenFails) => Ok(Box::pin(futures::stream::iter(vec![
                    Ok(ModelDelta::Text(TextDelta::new("half an answer"))),
                    Err(servo_agent_plugin_sdk::Error::Other(
                        "the stream broke".to_owned(),
                    )),
                ]))),
            }
        }
    }

    /// The handle changes the effort on an idle session and reports what is
    /// in force; the next request carries it.
    #[tokio::test]
    async fn setting_reasoning_through_the_handle_changes_the_next_request() {
        let high = servo_agent_plugin_sdk::ReasoningEffort::parse("high").unwrap();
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

    /// What an owner keeps for as long as the session holds its lock goes before the
    /// session lets go of anything, however it came to its end.
    #[tokio::test]
    async fn an_owner_is_told_once_before_the_session_lets_go() {
        let told = |driven: &Driven| {
            let ended = Arc::new(Mutex::new(Vec::new()));
            let (said, session) = (Arc::clone(&ended), Arc::downgrade(&driven.session));
            driven.closer.before_release(move || {
                let session = session.upgrade();
                let over = session.map(|session| session.activity().ended);
                said.lock().expect("one at a time").push(over);
            });
            ended
        };
        let nothing = || driven(Scripted::new([]), Arc::new(Ended::default()));

        let closed = nothing();
        let ended = told(&closed);
        closed
            .closer
            .close(EndReason::Completed)
            .await
            .expect("nothing failed on the way out");
        assert_eq!(*ended.lock().expect("it was told"), [Some(false)]);
        assert!(closed.session.activity().ended);
        assert_eq!(*told(&closed).lock().expect("it is over"), [Some(true)]);

        // Nobody holds it any more, so there is nobody to say how it ended.
        let let_go = nothing();
        let ended = told(&let_go);
        let mut stream = let_go.stream;
        drop(let_go.session);
        while stream.next().await.is_some() {}
        assert_eq!(*ended.lock().expect("it was told"), [None]);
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

    /// The turn after a failed one asks the model again with what the log has. Nothing of the
    /// owner's is said twice, and the reply that broke off is followed by words for the
    /// model alone, because some models refuse to go on from their own.
    #[tokio::test]
    async fn a_failed_turn_is_tried_again_without_a_new_message() {
        let provider = Scripted::new([Reply::SaysThenFails, Reply::Answers]);
        let driven = driven(Arc::clone(&provider), Arc::new(Ended::default()));
        let session = &driven.session;
        let refused = session.retry_turn().await;
        assert!(
            matches!(refused, Err(Error::NotAvailable(_))),
            "no turn yet: {refused:?}"
        );

        let failed = session.send(Input::new("hello")).await.expect("sent");
        let ended = session.wait_idle().await.expect("it ends");
        assert_eq!(ended.reason, TurnReason::Error);
        let turn = session.retry_turn().await.expect("tried again");
        assert_ne!(turn, failed);
        let ended = session.wait_idle().await.expect("it ends");
        assert_eq!((ended.turn_id, ended.reason), (turn, TurnReason::Completed));

        let asked = provider.requests();
        let last = &asked.last().expect("a second request").messages;
        let users = last
            .iter()
            .filter(|message| matches!(message, Message::User { .. }));
        assert_eq!(users.count(), 1, "{last:?}");
        assert!(
            matches!(last.last(), Some(Message::Developer { .. })),
            "{last:?}"
        );

        let refused = session.retry_turn().await;
        assert!(
            matches!(refused, Err(Error::NotAvailable(_))),
            "it went well: {refused:?}"
        );
    }

    /// A retry never runs beside another turn, or after it.
    #[tokio::test]
    async fn a_turn_that_runs_is_not_tried_again() {
        let gate = Arc::new(Notify::new());
        let provider = Scripted::new([Reply::SaysThenFails, Reply::Gated(Arc::clone(&gate))]);
        let entered = provider.entered();
        let driven = driven(provider, Arc::new(Ended::default()));
        let session = &driven.session;
        session.send(Input::new("hello")).await.expect("sent");
        session.wait_idle().await.expect("it ends");
        entered.notified().await;
        session.send(Input::new("again")).await.expect("sent");
        entered.notified().await;
        let refused = session.retry_turn().await;
        assert!(matches!(refused, Err(Error::Busy(_))), "{refused:?}");
        gate.notify_one();
        let ended = session.wait_idle().await.expect("nothing else is counted");
        assert_eq!(ended.reason, TurnReason::Completed);
    }

    /// A sink that keeps the events, and that can be told to fall over the
    /// way a frontend bug does — once, after the event it died on — so a test
    /// can watch what the session does with a frontend that is still there to
    /// unwind on the next event.
    #[derive(Default)]
    struct Kept {
        events: Mutex<Vec<Event>>,
        falls_over: AtomicBool,
        refuses: AtomicBool,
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
            if self.refuses.load(Ordering::SeqCst) {
                return Err(io::Error::other("the disk is full"));
            }
            Ok(())
        }
    }

    /// A hook that says whether the session's end ran, standing in for the
    /// child teardown that runs beside it.
    #[derive(Default)]
    struct Ended(AtomicBool);

    #[async_trait]
    impl servo_agent_plugin_sdk::SessionEndHook for Ended {
        async fn call(
            &self,
            _: servo_agent_plugin_sdk::SessionEndInput,
            _ctx: &servo_agent_plugin_sdk::SessionCtx,
        ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::SessionEndAnswer> {
            self.0.store(true, Ordering::SeqCst);
            Ok(servo_agent_plugin_sdk::SessionEndAnswer::Continue)
        }
    }

    fn settings(
        cwd: &std::path::Path,
        ended: &Arc<Ended>,
        reasoning: crate::config::ReasoningProfile,
        hooks: Vec<servo_agent_plugin_sdk::RegisteredHook>,
    ) -> SessionSettings {
        SessionSettings {
            session_id: "sess_1".into(),
            parent_id: None,
            depth: 0,
            automation: None,
            purpose: None,
            handed_off_from: None,
            source: None,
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
            hooks: std::iter::once(servo_agent_plugin_sdk::RegisteredHook::session_end(
                "test",
                Arc::clone(ended) as Arc<dyn servo_agent_plugin_sdk::SessionEndHook>,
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
        driver: std::sync::Weak<crate::actor::Driven>,
        closer: Closer,
        stream: servo_agent_plugin_sdk::EventStream,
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
        hooks: Vec<servo_agent_plugin_sdk::RegisteredHook>,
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
        hooks: Vec<servo_agent_plugin_sdk::RegisteredHook>,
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
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn driven_with_providers(
        provider: Arc<Scripted>,
        ended: Arc<Ended>,
        frontend: Option<Arc<dyn EventSink>>,
        reasoning: crate::config::ReasoningProfile,
        hooks: Vec<servo_agent_plugin_sdk::RegisteredHook>,
        session_dir: Option<std::path::PathBuf>,
        providers: Option<Arc<dyn crate::session::Providers>>,
        refresher: Option<Arc<dyn crate::session::SessionRefresher>>,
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
            crate::child::ReasoningSelector::new(servo_agent_plugin_sdk::ReasoningInfo::default());
        let mut session_settings = settings(&cwd, &ended, reasoning, hooks);
        session_settings.session_dir = session_dir.clone();
        session_settings.providers = providers;
        let mut shell_settings = ShellSettings::new(&cwd);
        shell_settings.session_dir = session_dir;
        let mut session = Session::start(
            session_settings,
            futures::FutureExt::now_or_never(crate::prompt::render(
                &PromptEnv::new("linux", "x86_64", "."),
                &servo_agent_plugin_sdk::Contributions::default(),
                &[],
                SYSTEM_PROMPT_WARN_LIMIT,
            ))
            .expect("a prompt with nothing to wait for renders at once"),
            as_provider,
            Shell::new(Arc::new(LocalExecutor::new()), shell_settings),
            Emitter::new(Arc::clone(&fanout) as Arc<dyn EventSink>),
        );
        session.share_reasoning(&selector);
        if let Some(refresher) = refresher {
            session.set_refresher(refresher);
        }
        let background = session
            .background()
            .map(|bg| bg as Arc<dyn BackgroundProcesses>);
        let hosted = Arc::new(Unused(provider.id().to_owned(), selector));
        let started = start(session, hosted, Children::new(), fanout);
        Driven {
            driver: Arc::downgrade(&started.driver),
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
    impl SessionRef for Unused {
        fn id(&self) -> servo_agent_plugin_sdk::SessionId {
            servo_agent_plugin_sdk::SessionId::from(&*self.0)
        }

        fn reasoning(&self) -> servo_agent_plugin_sdk::ReasoningInfo {
            self.1.get()
        }

        fn depth(&self) -> u8 {
            0
        }
    }

    #[async_trait]
    impl SessionOps for Unused {
        async fn spawn(
            &self,
            _spec: servo_agent_plugin_sdk::ChildSpec,
        ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::Spawned> {
            Err(servo_agent_plugin_sdk::Error::Other(
                "nothing to spawn".to_owned(),
            ))
        }
    }

    #[async_trait]
    impl SessionDriver for Unused {
        async fn ask(&self, _task: &str) -> servo_agent_plugin_sdk::Result<String> {
            Err(servo_agent_plugin_sdk::Error::Other(
                "nothing to ask".to_owned(),
            ))
        }

        async fn send(
            &self,
            _input: servo_agent_plugin_sdk::Input,
        ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::TurnId> {
            Err(servo_agent_plugin_sdk::Error::Other(
                "nothing to send".to_owned(),
            ))
        }

        async fn subscribe(
            &self,
            _since: Option<u64>,
        ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::EventStream> {
            Err(servo_agent_plugin_sdk::Error::Other(
                "nothing to read".to_owned(),
            ))
        }

        async fn snapshot(
            &self,
        ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::SessionSnapshot> {
            Err(servo_agent_plugin_sdk::Error::Other(
                "nothing to read".to_owned(),
            ))
        }

        async fn interrupt(&self) -> servo_agent_plugin_sdk::Result<()> {
            Ok(())
        }

        async fn wait_idle(
            &self,
        ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::TurnOutcome> {
            Err(servo_agent_plugin_sdk::Error::Other(
                "no turn to report".to_owned(),
            ))
        }

        async fn set_model(
            &self,
            _spec: &str,
        ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::ModelInfo> {
            Err(servo_agent_plugin_sdk::Error::Other(
                "nothing to switch".to_owned(),
            ))
        }

        async fn set_reasoning(
            &self,
            _effort: Option<&str>,
        ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::ReasoningInfo> {
            Err(servo_agent_plugin_sdk::Error::Other(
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
            .send(Input::new("hello"))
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
            .send(Input::new("again"))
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

    /// A refused message starts no turn, so nothing is ever recorded to answer
    /// the send with: it is answered with the refusal instead of left waiting.
    #[tokio::test]
    async fn a_send_the_session_refuses_is_answered_rather_than_left_waiting() {
        let driven = driven(Scripted::new([Reply::Answers]), Arc::new(Ended::default()));
        // This session has no blob store, so it cannot take any file.
        let input = servo_agent_plugin_sdk::Input::new("look").with_attachments(vec![
            servo_agent_plugin_sdk::Attachment::new("a.png", b"\x89PNG\r\n\x1a\n".to_vec()),
        ]);

        let sent = tokio::time::timeout(Duration::from_secs(5), driven.session.send(input))
            .await
            .expect("the send is answered");

        let error = sent.expect_err("the file is refused");
        assert!(error.to_string().contains("blob store"), "{error}");
        driven
            .session
            .send(Input::new("again"))
            .await
            .expect("the session takes the next message");
    }

    fn settled_job() -> BackgroundWakeEvent {
        BackgroundWakeEvent::new(vec![(
            "build".to_owned(),
            background_status(BackgroundState::Running),
        )])
    }

    /// An owner that decides when a settled job is heard hands it over itself,
    /// and the turn is the developer turn the session would have run.
    #[tokio::test]
    async fn a_wake_handed_to_the_closer_runs_as_a_developer_turn() {
        let driven = driven(Scripted::new([Reply::Answers]), Arc::new(Ended::default()));

        driven.closer.wake(&settled_job());
        let outcome = driven.session.wait_idle().await.expect("the woken turn");

        assert_eq!(outcome.reason, TurnReason::Completed);
        assert!(
            driven
                .keeps
                .events()
                .iter()
                .any(|event| matches!(&event.payload, EventPayload::DeveloperMessage { .. })),
            "the wake is a developer message"
        );
    }

    #[tokio::test]
    async fn a_closer_reports_the_write_the_log_refused() {
        let driven = driven(Scripted::new([Reply::Answers]), Arc::new(Ended::default()));
        driven.keeps.refuses.store(true, Ordering::SeqCst);

        let _ = driven.session.send(Input::new("hello")).await;
        let _ = driven.session.wait_idle().await;
        let during = driven.closer.log_failure().expect("named while open");
        let closed = driven
            .closer
            .close(EndReason::Error)
            .await
            .expect_err("a short log is reported");

        assert!(during.to_string().contains("the disk is full"), "{during}");
        assert!(driven.closer.is_log_failure(&closed), "{closed}");
        assert!(
            driven.closer.log_failure().is_some(),
            "named after the close"
        );
    }

    #[tokio::test]
    async fn a_closer_of_a_whole_log_names_no_failure() {
        let driven = driven(Scripted::new([Reply::Answers]), Arc::new(Ended::default()));

        driven
            .session
            .send(Input::new("hello"))
            .await
            .expect("sent");
        driven.session.wait_idle().await.expect("the turn");

        assert!(driven.closer.log_failure().is_none());
        let other = servo_agent_plugin_sdk::Error::Other("a child".to_owned());
        assert!(!driven.closer.is_log_failure(&other));
    }

    /// Holds a turn before its start is recorded.
    struct Gate {
        entered: Arc<Notify>,
        release: Arc<Notify>,
    }

    #[async_trait]
    impl servo_agent_plugin_sdk::TurnStartHook for Gate {
        async fn call(
            &self,
            _: servo_agent_plugin_sdk::TurnStartInput,
            _ctx: &servo_agent_plugin_sdk::SessionCtx,
        ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::TurnStartAnswer> {
            self.entered.notify_one();
            self.release.notified().await;
            Ok(servo_agent_plugin_sdk::TurnStartAnswer::Continue)
        }
    }

    /// A send that opens the next turn is not answered with an id until the
    /// turn's start is in the log: a surface that processes a command once the
    /// send returns cannot otherwise record it before `turn.started`.
    #[tokio::test]
    async fn a_send_is_answered_only_once_the_turn_is_started() {
        let entered = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let driven = driven_with_hooks(
            Scripted::new([Reply::Answers]),
            Arc::new(Ended::default()),
            None,
            crate::config::ReasoningProfile::default(),
            vec![servo_agent_plugin_sdk::RegisteredHook::turn_start(
                "gate",
                Arc::new(Gate {
                    entered: Arc::clone(&entered),
                    release: Arc::clone(&release),
                }),
            )],
        );
        let mut sending = Box::pin(driven.session.send(Input::new("hello")));
        tokio::select! {
            biased;
            answer = &mut sending => panic!("the send was answered before its turn started: {answer:?}"),
            () = entered.notified() => {}
        }
        assert!(
            !driven
                .keeps
                .events()
                .iter()
                .any(|event| matches!(event.payload, EventPayload::TurnStarted { .. })),
            "the turn start reached the log before the gate opened"
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(20), &mut sending)
                .await
                .is_err(),
            "the send was answered while the turn was still starting"
        );
        release.notify_one();
        let turn = tokio::time::timeout(Duration::from_secs(5), &mut sending)
            .await
            .expect("the started turn is answered")
            .expect("the turn started");
        assert!(
            driven.keeps.events().iter().any(|event| matches!(
                &event.payload,
                EventPayload::TurnStarted { turn_id } if *turn_id == turn
            )),
            "the turn start was not recorded before the send was answered"
        );
        tokio::time::timeout(Duration::from_secs(5), driven.session.wait_idle())
            .await
            .expect("the turn ends")
            .expect("a turn ended");
    }

    /// A hook that ends the turn the way the budgeting plugin does.
    struct Refuses(&'static str);

    #[async_trait]
    impl servo_agent_plugin_sdk::ModelRequestHook for Refuses {
        async fn call(
            &self,
            _: servo_agent_plugin_sdk::ModelRequestInput,
            _ctx: &servo_agent_plugin_sdk::SessionCtx,
        ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::ModelRequestAnswer> {
            Ok(servo_agent_plugin_sdk::ModelRequestAnswer::stop(
                self.0.to_owned(),
            ))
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
            vec![servo_agent_plugin_sdk::RegisteredHook::model_request(
                "budgeting",
                Arc::new(Refuses("budget reached: 1 of 1 requests")),
            )],
        );
        driven
            .session
            .send(Input::new("hello"))
            .await
            .expect("the turn is queued");
        let outcome = tokio::time::timeout(Duration::from_secs(5), driven.session.wait_idle())
            .await
            .expect("the stopped turn ends")
            .expect("a turn ended");

        assert_eq!(outcome.reason, TurnReason::Stopped);
        assert_eq!(
            outcome.stopped_by,
            Some(servo_agent_plugin_sdk::StoppedBy::new(
                "budgeting".to_owned(),
                "budget reached: 1 of 1 requests".to_owned()
            ))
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
                Arc<dyn servo_agent_plugin_sdk::Provider>,
                crate::session::ModelChoice,
                crate::config::ReasoningProfile,
            ),
            servo_agent_plugin_sdk::Error,
        > {
            let (provider, model) = spec.split_once('/').expect("provider/model");
            Ok((
                Arc::clone(&self.provider) as Arc<dyn servo_agent_plugin_sdk::Provider>,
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
        impl servo_agent_plugin_sdk::ConfiguredHook for Stalled {
            fn point(&self) -> servo_agent_plugin_sdk::HookPoint {
                servo_agent_plugin_sdk::HookPoint::PreModelSwitch
            }

            fn handler_id(&self) -> String {
                "command#0".to_owned()
            }

            fn timeout(&self) -> Duration {
                crate::DEFAULT_HOOK_TIMEOUT
            }

            async fn call(
                &self,
                _payload: servo_agent_plugin_sdk::HookPayload,
                _ctx: &servo_agent_plugin_sdk::HandlerCtx,
            ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::HookOutcome> {
                self.entered.notify_one();
                self.release.notified().await;
                Ok(servo_agent_plugin_sdk::HookOutcome::Continue)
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
            vec![servo_agent_plugin_sdk::RegisteredHook::configured(
                "stalled",
                Arc::new(Stalled {
                    entered: Arc::clone(&entered),
                    release,
                }),
            )],
            None,
            Some(Arc::new(AnyModel { provider })),
            None,
        );
        driven
            .session
            .send("hello".into())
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
            matches!(&result, Err(servo_agent_plugin_sdk::Error::Invalid(message)) if message.contains("interrupted")),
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

    /// Warns as the session ends, which is as late as a plugin can write an event.
    struct LastWords;

    #[async_trait]
    impl servo_agent_plugin_sdk::SessionEndHook for LastWords {
        async fn call(
            &self,
            _: servo_agent_plugin_sdk::SessionEndInput,
            ctx: &servo_agent_plugin_sdk::SessionCtx,
        ) -> servo_agent_plugin_sdk::Result<servo_agent_plugin_sdk::SessionEndAnswer> {
            ctx.warn("one more thing", "nothing to do");
            Ok(servo_agent_plugin_sdk::SessionEndAnswer::Continue)
        }
    }

    #[tokio::test]
    async fn the_checked_answer_is_the_last_event_of_the_session() {
        let last_words =
            servo_agent_plugin_sdk::RegisteredHook::session_end("late", Arc::new(LastWords));
        for answer in [
            Some(servo_agent_plugin_sdk::protocol::AnswerResult::fits(
                serde_json::json!({"ok": true}),
            )),
            None,
        ] {
            let driven = driven_with_hooks(
                Scripted::new([Reply::Answers]),
                Arc::new(Ended::default()),
                // One of its own, or what the log keeps would hold every event twice.
                Some(Arc::new(Kept::default())),
                crate::config::ReasoningProfile::default(),
                vec![last_words.clone()],
            );
            driven
                .session
                .send(Input::new("hello"))
                .await
                .expect("queued");
            driven.session.wait_idle().await.expect("the turn ends");
            driven
                .closer
                .close_with(EndReason::Completed, answer.clone())
                .await
                .expect("the session closes");
            let events = driven.keeps.events();
            let results: Vec<usize> = events
                .iter()
                .enumerate()
                .filter(|(_, event)| matches!(event.payload, EventPayload::RunResult { .. }))
                .map(|(at, _)| at)
                .collect();
            match answer {
                Some(_) => assert_eq!(results, [events.len() - 1]),
                None => assert!(results.is_empty(), "a session without one has none"),
            }
            assert!(
                events.iter().any(|event| matches!(
                    &event.payload,
                    EventPayload::Warning { message, .. } if message == "one more thing"
                )),
                "the hook had its say"
            );
        }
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
        driven
            .session
            .send(Input::new("hello"))
            .await
            .expect("queued");
        let failed = tokio::time::timeout(Duration::from_secs(5), driven.session.wait_idle())
            .await
            .expect("the failed turn ends")
            .expect("a turn ended");
        assert_eq!(failed.reason, TurnReason::Error);
        assert_eq!(failed.stopped_by, None);

        driven
            .session
            .send(Input::new("again"))
            .await
            .expect("queued");
        let finished = tokio::time::timeout(Duration::from_secs(5), driven.session.wait_idle())
            .await
            .expect("the second turn ends")
            .expect("a turn ended");
        assert_eq!(finished.reason, TurnReason::Completed);
        assert_eq!(finished.stopped_by, None);
    }

    /// Counts how often it was asked, and never builds anything.
    #[derive(Default)]
    struct Unbuildable {
        refreshes: AtomicUsize,
        permissions: AtomicUsize,
    }

    impl crate::session::SessionRefresher for Unbuildable {
        fn refresh(
            &self,
            _: &SessionSettings,
            _: servo_agent_plugin_sdk::Registering,
        ) -> servo_agent_plugin_sdk::Result<crate::session::SessionRefresh> {
            self.refreshes.fetch_add(1, Ordering::SeqCst);
            Err(servo_agent_plugin_sdk::Error::Invalid(
                "no such plugin".to_owned(),
            ))
        }

        fn permissions(
            &self,
            _: &str,
        ) -> servo_agent_plugin_sdk::Result<Option<crate::session::RefreshedPermissions>> {
            use servo_agent_plugin_sdk::{CommandGlob, Contributions, PermissionVerdict};

            self.permissions.fetch_add(1, Ordering::SeqCst);
            let dir = tempfile::tempdir().expect("a config directory");
            let sources = crate::config::Sources::new(dir.path())
                .with_env("SERVO_BASE_URL", "https://main.test/v1");
            let config = crate::config::load(&sources, Some("main/big")).expect("a config");
            let providers =
                crate::provider::ConfiguredProviders::new(config, Default::default(), None);
            Ok(Some(crate::session::RefreshedPermissions {
                rules: crate::config::PermissionsConfig {
                    commands: vec![crate::config::CommandRule {
                        glob: CommandGlob::parse("git push").expect("a glob"),
                        verdict: PermissionVerdict::Ask,
                        source: None,
                        from_project: false,
                    }],
                    ..Default::default()
                },
                review: crate::review::ReviewSource::new(
                    providers,
                    &Contributions::default(),
                    false,
                ),
            }))
        }
    }

    /// Whoever asks an idle session is told that the config does not load. Whoever asks
    /// during a turn is not there any more when it turns out, so the log says it, and says
    /// it once for all that was changed meanwhile. The permissions do not wait.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_config_that_cannot_be_applied_is_refused_or_warned_of_and_changes_nothing() {
        let gate = Arc::new(Notify::new());
        let provider = Scripted::new([Reply::Gated(Arc::clone(&gate))]);
        let entered = provider.entered();
        let refresher = Arc::new(Unbuildable::default());
        let driven = driven_with_providers(
            Arc::clone(&provider),
            Arc::new(Ended::default()),
            Some(Arc::new(crate::DiscardEvents)),
            crate::config::ReasoningProfile::default(),
            Vec::new(),
            None,
            None,
            Some(Arc::clone(&refresher) as Arc<dyn crate::session::SessionRefresher>),
        );
        let entries = async || {
            let report = driven.session.permissions().await.expect("a report");
            report.entries.len()
        };
        let warnings = || {
            let warned = |event: &Event| match &event.payload {
                EventPayload::Warning { code, message, .. } if code == "config_not_applied" => {
                    Some(message.clone())
                }
                _ => None,
            };
            let events = driven.keeps.events();
            events.iter().filter_map(warned).collect::<Vec<_>>()
        };

        let refused = driven.session.apply_config().await;
        assert!(
            matches!(&refused, Err(servo_agent_plugin_sdk::Error::Invalid(why)) if why == "no such plugin"),
            "{refused:?}"
        );
        assert_eq!(refresher.permissions.load(Ordering::SeqCst), 0);
        assert_eq!(entries().await, 0);

        driven.session.send("hello".into()).await.expect("a turn");
        entered.notified().await;
        for _ in 0..2 {
            let applied = driven.session.apply_config().await;
            assert!(
                matches!(
                    applied,
                    Ok(servo_agent_plugin_sdk::ConfigApplied::AfterTurn)
                ),
                "{applied:?}"
            );
        }
        assert_eq!(
            entries().await,
            1,
            "the running turn has the new permissions"
        );
        assert_eq!(refresher.refreshes.load(Ordering::SeqCst), 1);
        assert!(warnings().is_empty());

        gate.notify_one();
        tokio::time::timeout(Duration::from_secs(5), async {
            while warnings().is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the log says that it was not applied");
        // Answered after everything that was left for the end of the turn.
        let _ = driven.session.set_reasoning(None).await;
        assert_eq!(
            warnings(),
            ["the changed config was not applied: no such plugin"]
        );
        assert_eq!(refresher.refreshes.load(Ordering::SeqCst), 2);
    }

    /// What reads the config again holds the session's files, and whoever still has a
    /// handle on a session that ended keeps none of them.
    #[tokio::test]
    async fn a_session_that_ended_lets_go_of_what_reads_its_config() {
        let refresher = Arc::new(Unbuildable::default());
        let driven = driven_with_providers(
            Scripted::new([]),
            Arc::new(Ended::default()),
            None,
            crate::config::ReasoningProfile::default(),
            Vec::new(),
            None,
            None,
            Some(Arc::clone(&refresher) as Arc<dyn crate::session::SessionRefresher>),
        );
        let still_there = Arc::clone(&driven.session);
        assert!(driven.closer.close(EndReason::Completed).await.is_ok());
        assert_eq!(Arc::strong_count(&refresher), 1);
        assert!(still_there.apply_config().await.is_err());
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
            .send(Input::new("hello"))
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
            .send(Input::new("hello"))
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
            .send(Input::new("hello"))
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
            Err(servo_agent_plugin_sdk::Error::Invalid(_))
        ));
        assert!(driven.session.set_model("beta/other").await.is_err());
        // A cancel button pressed between turns lands on nothing.
        assert!(
            driven.session.interrupt().await.is_ok(),
            "nothing was running to cancel"
        );
        let refused = [driven
            .session
            .spawn(servo_agent_plugin_sdk::ChildSpec::new("do it"))
            .await];
        assert!(
            refused
                .iter()
                .all(|attempt| matches!(attempt, Err(servo_agent_plugin_sdk::Error::Other(_)))),
            "the session took what it should have refused: {refused:?}"
        );
        driven
            .closer
            .close(EndReason::Completed)
            .await
            .expect("the session closes");
    }

    /// What a plugin does through the session it was handed reaches that session's own work.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_driven_session_passes_on_what_a_plugin_asks_of_it() {
        let provider = Scripted::new([]);
        let driven = driven(provider, Arc::new(Ended::default()));
        let cancel = tokio_util::sync::CancellationToken::new();
        let limit = Duration::from_secs(5);
        let line =
            servo_agent_plugin_sdk::PluginLine::new("workflows", "true", "Test", "/nowhere", limit);
        let ran = driven.session.run_line(line, &cancel).await;
        assert!(ran.is_err(), "it may not run in a folder of somebody else");
        assert!(driven.session.start_worktree("convert").await.is_err());
        let gone =
            servo_agent_plugin_sdk::protocol::AgentWorktree::new("/no", "agents/a", "abc", None);
        let left = driven.session.end_worktree(&gone).await;
        assert_eq!(left, servo_agent_plugin_sdk::WorktreeLeft::default());
        let closed = driven.closer.close(EndReason::Completed).await;
        closed.expect("the session closes");
    }

    /// A message for an agent leaves out a file that its model cannot take, and still arrives.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_message_for_an_agent_arrives_without_files_its_model_does_not_take() {
        let provider = Scripted::new([Reply::Answers]);
        let driven = driven(Arc::clone(&provider), Arc::new(Ended::default()));
        let started = crate::actor::Started {
            session: Arc::clone(&driven.session),
            closer: driven.closer.clone(),
            driver: driven.driver.upgrade().expect("it runs"),
        };
        let files = vec![crate::Attachment::new("what.bin", vec![0, 1, 2])];
        assert!(
            started
                .tell(Input::new("listen").with_attachments(files))
                .await
                .expect("it is told")
        );
        driven.session.wait_idle().await.expect("it answers");
        assert_eq!(latest_user_text(&provider.requests()[0]), "listen");
        let closed = driven.closer.close(EndReason::Completed).await;
        closed.expect("the session closes");
    }

    /// The handle a session is hosted on refuses every turn it is asked for
    /// rather than forwarding one: a command holding it can read the session's
    /// name and nothing else, which is what keeps a turn from being reached
    /// through the session that is waiting on it.
    #[tokio::test]
    async fn a_hosted_handle_refuses_the_turns_it_is_asked_for() {
        let hosted = Unused(
            "01J0000000000000000000000A".to_owned(),
            crate::child::ReasoningSelector::new(servo_agent_plugin_sdk::ReasoningInfo::default()),
        );
        assert_eq!(hosted.id().as_str(), "01J0000000000000000000000A");
        assert_eq!(hosted.depth(), 0);
        assert!(hosted.interrupt().await.is_ok(), "nothing was running");
        let refused = [
            hosted.send(Input::new("hello")).await.err(),
            hosted.ask("hello").await.err(),
            hosted.subscribe(None).await.err(),
            hosted.snapshot().await.err(),
            hosted.wait_idle().await.err(),
            hosted.set_model("beta/other").await.err(),
            hosted
                .spawn(servo_agent_plugin_sdk::ChildSpec::new("do it"))
                .await
                .err(),
        ];
        assert!(
            refused
                .iter()
                .all(|error| matches!(error, Some(servo_agent_plugin_sdk::Error::Other(_)))),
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
        BackgroundStatus::new(state, std::path::PathBuf::new(), 0)
    }

    #[test]
    fn wake_prompt_names_each_settled_job_and_its_outcome() {
        let mut unverified = background_status(BackgroundState::Running);
        unverified.unverified = Some("the guard was unreadable".to_owned());
        let event = BackgroundWakeEvent::new(vec![
            (
                "build".to_owned(),
                background_status(BackgroundState::Exited(
                    servo_agent_plugin_sdk::ExitStatus::new(Some(0), None),
                )),
            ),
            (
                "watch".to_owned(),
                background_status(BackgroundState::Killed(
                    servo_agent_plugin_sdk::ExitStatus::new(None, Some(9)),
                )),
            ),
            (
                "wait".to_owned(),
                background_status(BackgroundState::Running),
            ),
            ("odd".to_owned(), unverified),
        ]);
        assert_eq!(
            wake_prompt(&event),
            "Background jobs you asked to wake on ended:\n\
                 - build: exited 0\n\
                 - watch: killed by signal 9\n\
                 - wait: still running\n\
                 - odd: unverified: the guard was unreadable\n\
                 Use job logs <id> for the output, then continue."
        );
    }

    #[tokio::test]
    async fn deliver_wake_releases_its_count_when_no_turn_can_run() {
        let event = BackgroundWakeEvent::new(vec![(
            "build".to_owned(),
            background_status(BackgroundState::Running),
        )]);

        let idle = Arc::new(Idle::default());
        idle.end();
        let (calls, mut mailbox) = tokio::sync::mpsc::unbounded_channel();
        deliver_wake(&calls.downgrade(), &idle, &event);
        assert_eq!(idle.busy(), 0);
        assert!(mailbox.try_recv().is_err(), "an ended session runs nothing");

        let idle = Arc::default();
        let (calls, mailbox) = tokio::sync::mpsc::unbounded_channel();
        drop(mailbox);
        deliver_wake(&calls.downgrade(), &idle, &event);
        assert_eq!(idle.busy(), 0, "a dropped mailbox releases its count");

        let idle = Arc::default();
        let (calls, mut mailbox) = tokio::sync::mpsc::unbounded_channel();
        deliver_wake(&calls.downgrade(), &idle, &event);
        assert_eq!(idle.busy(), 1);
        match mailbox.try_recv().expect("the wake is sent") {
            Call::Wake {
                input,
                trigger,
                count: _,
            } => {
                assert!(input.contains("- build: still running"));
                assert_eq!(
                    trigger,
                    servo_agent_plugin_sdk::WakeTrigger::BackgroundJobs { count: 1 }
                );
            }
            _ => panic!("unexpected call"),
        }
        assert_eq!(idle.busy(), 0, "and the call that is dropped its own");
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
        assert!(prompt.contains("Background jobs you asked to wake on ended:"));
        assert!(prompt.contains("- build: exited 0"));
        assert!(prompt.contains("Use job logs <id>"));
        let events = driven.keeps.events();
        assert!(events.iter().any(|event| matches!(
            &event.payload,
            EventPayload::DeveloperMessage { content, trigger: Some(trigger), .. }
                if content.contains("- build: exited 0")
                    && *trigger == servo_agent_plugin_sdk::WakeTrigger::BackgroundJobs { count: 1 }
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
        driven.session.send(Input::new("first")).await.unwrap();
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
            matches!(&error, servo_agent_plugin_sdk::Error::Invalid(message) if message.contains("no session is listening")),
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
        budget: Budget::nowhere(),
        changes: ChangeSources::default(),
        accounts: SpendingSources::default(),
        queue: Queue::default(),
        aside: AsideSeed::default(),
        names: crate::names::Lookup::default(),
        published: Default::default(),
        approvals: Arc::default(),
        permissions: Arc::default(),
        refresher: None,
        hosted: Arc::new(Hosted(hosted.clone())),
        calls,
        fanout: Some(Fanout::new(
            Arc::new(DiscardEvents),
            Arc::new(DiscardEvents),
            8,
            Vec::new(),
        )),
        idle: Arc::clone(&idle),
        watch: Watch::default(),
        telling: tokio::sync::Mutex::default(),
        offline: Arc::default(),
    };
    let running = Counted::by(&idle);
    let refused = driven
        .reload()
        .await
        .expect_err("a busy driver refuses reload");
    assert!(
        matches!(&refused, Error::Invalid(message) if message.contains("the session is busy")),
        "{refused:?}"
    );
    drop(running);

    let queue = Queue::default();
    let (reply, mut answered) = oneshot::channel();
    let held = serve_while_running(
        Call::Reload { reply },
        &CancellationToken::new(),
        &CancelSource::default(),
        desk(&Ids::new(), &queue, &Arc::default()),
    );
    assert!(held.is_none(), "a reload is refused rather than queued");
    assert!(queue.is_empty());
    let answer = answered.try_recv().expect("the reload is answered at once");
    assert!(
        matches!(&answer, Err(Error::Invalid(message)) if message.contains("the session is busy")),
        "{answer:?}"
    );
}

/// The same check for a message that would wait its turn, before its sender is told
/// that it does.
#[test]
fn a_message_the_model_no_longer_takes_is_refused_rather_than_acknowledged() {
    let queue = steered_by(Steering::default().checking(Arc::new(|_: &Input| {
        Err(Error::Invalid("no image input".to_owned()))
    })));
    let idle = Arc::default();
    let (reply, mut answered) = oneshot::channel();
    let held = serve_while_running(
        Call::Send {
            message: said("look"),
            count: Counted::by(&idle),
            reply,
        },
        &CancellationToken::new(),
        &CancelSource::default(),
        desk(&Ids::new(), &queue, &idle),
    );
    assert!(held.is_none(), "it is answered at once");
    assert!(queue.is_empty());
    let refused = answered.try_recv().expect("answered at once");
    assert!(matches!(refused, Err(Error::Invalid(_))), "{refused:?}");
    assert_eq!(idle.busy(), 0, "it is not left counted");
}

/// A model switch can land while a steer's files are being stored, so the task
/// that owns the session checks them again before it answers.
#[test]
fn steered_input_the_model_no_longer_takes_is_refused_rather_than_queued() {
    let steering = Steering::default().checking(Arc::new(|_: &Input| {
        Err(Error::Invalid("no image input".to_owned()))
    }));
    let idle = Arc::default();
    let _running = Counted::by(&idle);
    let queue = steered_by(steering);
    let (reply, mut answered) = oneshot::channel();
    let held = serve_while_running(
        Call::Steer {
            message: said("look"),
            count: Counted::by(&idle),
            reply,
        },
        &CancellationToken::new(),
        &CancelSource::default(),
        desk(&Ids::new(), &queue, &idle),
    );

    assert!(held.is_none(), "a steer is answered at once");
    assert!(queue.is_empty());
    let refused = answered.try_recv().expect("answered at once");
    assert!(matches!(refused, Err(Error::Invalid(_))), "{refused:?}");
    assert_eq!(idle.busy(), 1, "the refused steer is not left counted");
}

#[test]
fn a_part_of_an_output_ends_where_a_line_or_a_character_does() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("out.txt");
    let read = |text: &str, offset, limit| {
        std::fs::write(&path, text).expect("written");
        let file = std::fs::File::open(&path).expect("it is there");
        let part = super::part_of(file, offset, limit).expect("it is read");
        (part.text, part.next)
    };
    let part = |text: &str, next| (text.to_owned(), next);
    assert_eq!(read("one\ntwo\nthree", 0, 9), part("one\ntwo\n", Some(8)));
    assert_eq!(read("one\ntwo\nthree", 8, 9), part("three", None));
    assert_eq!(read("one\ntwo", 0, 7), part("one\ntwo", None));
    assert_eq!(read("aéé", 0, 4), part("aé", Some(3)));
    assert_eq!(read("aéé", 3, 4), part("é", None));
    assert_eq!(read("aéé", 0, 3), part("aé", Some(3)));
    assert_eq!(read("one", 9, 4), part("", None));
}

/// The methods of the block of `source` that starts with `opening`.
fn methods<'a>(source: &'a str, opening: &str) -> std::collections::BTreeSet<&'a str> {
    let start = source.find(opening).expect("the block is there");
    let block = &source[start..];
    let block = &block[..block.find("\n}\n").expect("the block ends")];
    let declared = block.lines().filter_map(|line| {
        let line = line.strip_prefix("    ")?;
        let line = line.strip_prefix("async ").unwrap_or(line);
        line.strip_prefix("fn ")?.split(['(', '<']).next()
    });
    declared.collect()
}

// Nearly every method of these traits has a default, so the compiler does not say
// when a surface's handle leaves one to it.
#[test]
fn a_surfaces_handle_has_every_method_of_the_session_traits() {
    let traits = include_str!("../../../plugin-sdk/src/session.rs");
    let driven = include_str!("../actor.rs");
    for name in ["SessionRef", "SessionOps"] {
        let declared = methods(traits, &format!("pub trait {name}:"));
        let written = methods(driven, &format!("impl {name} for Driven {{"));
        assert!(!declared.is_empty(), "{name} declares methods");
        let left: Vec<_> = declared.difference(&written).collect();
        assert!(left.is_empty(), "`Driven` leaves out of {name}: {left:?}");
    }
}
