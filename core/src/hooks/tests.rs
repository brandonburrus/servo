use servo_agent_plugin_sdk::EventPayload;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Instant;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{BashArgs, CallId, Event, SessionId};
use servo_agent_plugin_sdk::{
    BashCall, BashOutput, Error, ModelRequest, Result as PluginResult, TurnId,
};
use servo_agent_plugin_sdk::{ConfiguredHook, HookOutcome, HookPayload};

use super::*;
use crate::events::EventSink;
use servo_agent_plugin_sdk::{
    ModelRequestAnswer, ModelRequestHook, ModelRequestInput, ModelResponseAnswer,
    ModelResponseHook, ModelResponseInput, SessionCtx, SessionEndAnswer, SessionEndHook,
    SessionEndInput, SessionStartAnswer, SessionStartHook, SessionStartInput, ToolAfterAnswer,
    ToolAfterHook, ToolAfterInput, ToolBeforeAnswer, ToolBeforeHook, ToolBeforeInput,
    TurnEndAnswer, TurnEndHook, TurnEndInput, TurnReason, TurnStartAnswer, TurnStartHook,
    TurnStartInput, UserMessageAnswer, UserMessageHook, UserMessageInput, UserMessagePatch,
};

fn phase(value: i32) -> servo_agent_plugin_sdk::HookPhase {
    match value.cmp(&0) {
        std::cmp::Ordering::Less => servo_agent_plugin_sdk::HookPhase::Early,
        std::cmp::Ordering::Equal => servo_agent_plugin_sdk::HookPhase::Normal,
        std::cmp::Ordering::Greater => servo_agent_plugin_sdk::HookPhase::Late,
    }
}

/// A sink that keeps what was committed, so a test can read the log.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<EventPayload>>>);

impl EventSink for Log {
    fn write(&self, event: Event) -> std::io::Result<()> {
        self.0.lock().unwrap().push(event.payload);
        Ok(())
    }
}

impl Log {
    fn faults(&self) -> Vec<(String, HookPoint, String)> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .filter_map(|payload| match payload {
                EventPayload::PluginError {
                    plugin,
                    point,
                    message,
                } => Some((plugin.clone(), *point, message.clone())),
                _ => None,
            })
            .collect()
    }

    fn committed(&self) -> usize {
        self.0.lock().unwrap().len()
    }
}

/// A hook that does one thing when asked, and counts being asked.
struct Probe {
    point: HookPoint,
    priority: i32,
    answer: Answer,
    policy: Option<FaultPolicy>,
    asked: Arc<AtomicU32>,
    seen: Arc<Mutex<Vec<String>>>,
}

enum Answer {
    Continue,
    Stop(String),
    /// A stop that says it was for a limit, at the points that can say so.
    Capped,
    Deny(String),
    Raise,
    Panic,
    Sleep(Duration),
}

impl Probe {
    fn new(point: HookPoint, priority: i32, answer: Answer) -> Arc<Self> {
        Arc::new(Self {
            point,
            priority,
            answer,
            policy: None,
            asked: Arc::new(AtomicU32::new(0)),
            seen: Arc::new(Mutex::new(Vec::new())),
        })
    }

    fn with_policy(point: HookPoint, answer: Answer, policy: FaultPolicy) -> Arc<Self> {
        let probe = Self::new(point, 0, answer);
        let mut value = Arc::try_unwrap(probe).ok().expect("unique");
        value.policy = Some(policy);
        Arc::new(value)
    }

    fn asked(&self) -> u32 {
        self.asked.load(Ordering::Relaxed)
    }

    async fn before(&self, ctx: &SessionCtx) -> PluginResult<()> {
        self.asked.fetch_add(1, Ordering::Relaxed);
        self.seen.lock().unwrap().push(ctx.plugin().to_owned());
        match &self.answer {
            Answer::Raise => Err(Error::Other("the probe raised on purpose".to_owned())),
            Answer::Panic => panic!("the probe panicked on purpose"),
            Answer::Sleep(how_long) => {
                tokio::time::sleep(*how_long).await;
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

macro_rules! read_only_probe {
    ($trait:ident, $input:ty, $answer:ty, $continue:expr) => {
        #[async_trait]
        impl $trait for Probe {
            fn phase(&self) -> servo_agent_plugin_sdk::HookPhase {
                phase(self.priority)
            }

            fn fault_policy(&self) -> FaultPolicy {
                self.policy.unwrap_or(FaultPolicy::FailOpen)
            }

            async fn call(&self, _: $input, ctx: &SessionCtx) -> PluginResult<$answer> {
                self.before(ctx).await?;
                Ok($continue)
            }
        }
    };
}

read_only_probe!(
    SessionStartHook,
    SessionStartInput,
    SessionStartAnswer,
    SessionStartAnswer::Continue
);
read_only_probe!(
    SessionEndHook,
    SessionEndInput,
    SessionEndAnswer,
    SessionEndAnswer::Continue
);
read_only_probe!(
    TurnEndHook,
    TurnEndInput,
    TurnEndAnswer,
    TurnEndAnswer::Continue
);
read_only_probe!(
    ModelResponseHook,
    ModelResponseInput,
    ModelResponseAnswer,
    ModelResponseAnswer::Continue
);

#[async_trait]
impl TurnStartHook for Probe {
    fn phase(&self) -> servo_agent_plugin_sdk::HookPhase {
        phase(self.priority)
    }

    fn fault_policy(&self) -> FaultPolicy {
        self.policy.unwrap_or(FaultPolicy::FailClosed)
    }

    async fn call(&self, _: TurnStartInput, ctx: &SessionCtx) -> PluginResult<TurnStartAnswer> {
        self.before(ctx).await?;
        Ok(match &self.answer {
            Answer::Stop(reason) => TurnStartAnswer::stop(reason.clone()),
            Answer::Capped => TurnStartAnswer::stop_for(limit(), "capped", "raise the cap"),
            _ => TurnStartAnswer::Continue,
        })
    }
}

#[async_trait]
impl UserMessageHook for Probe {
    fn phase(&self) -> servo_agent_plugin_sdk::HookPhase {
        phase(self.priority)
    }

    fn fault_policy(&self) -> FaultPolicy {
        self.policy.unwrap_or(FaultPolicy::FailClosed)
    }

    async fn call(&self, _: UserMessageInput, ctx: &SessionCtx) -> PluginResult<UserMessageAnswer> {
        self.before(ctx).await?;
        Ok(match &self.answer {
            Answer::Stop(reason) => UserMessageAnswer::stop(reason.clone()),
            _ => UserMessageAnswer::unchanged(),
        })
    }
}

#[async_trait]
impl ModelRequestHook for Probe {
    fn phase(&self) -> servo_agent_plugin_sdk::HookPhase {
        phase(self.priority)
    }

    fn fault_policy(&self) -> FaultPolicy {
        self.policy.unwrap_or(FaultPolicy::FailClosed)
    }

    async fn call(
        &self,
        _: ModelRequestInput,
        ctx: &SessionCtx,
    ) -> PluginResult<ModelRequestAnswer> {
        self.before(ctx).await?;
        Ok(match &self.answer {
            Answer::Stop(reason) => ModelRequestAnswer::stop(reason.clone()),
            Answer::Capped => ModelRequestAnswer::stop_for(limit(), "capped", "raise the cap"),
            _ => ModelRequestAnswer::unchanged(),
        })
    }
}

#[async_trait]
impl ToolBeforeHook for Probe {
    fn phase(&self) -> servo_agent_plugin_sdk::HookPhase {
        phase(self.priority)
    }

    fn fault_policy(&self) -> FaultPolicy {
        self.policy.unwrap_or(FaultPolicy::FailClosed)
    }

    async fn call(&self, _: ToolBeforeInput, ctx: &SessionCtx) -> PluginResult<ToolBeforeAnswer> {
        self.before(ctx).await?;
        Ok(match &self.answer {
            Answer::Deny(reason) => ToolBeforeAnswer::deny(reason.clone()),
            _ => ToolBeforeAnswer::unchanged(),
        })
    }
}

#[async_trait]
impl ToolAfterHook for Probe {
    fn phase(&self) -> servo_agent_plugin_sdk::HookPhase {
        phase(self.priority)
    }

    fn fault_policy(&self) -> FaultPolicy {
        self.policy.unwrap_or(FaultPolicy::FailOpen)
    }

    async fn call(&self, _: ToolAfterInput, ctx: &SessionCtx) -> PluginResult<ToolAfterAnswer> {
        self.before(ctx).await?;
        Ok(ToolAfterAnswer::unchanged())
    }
}

fn registered(plugin: &'static str, probe: Arc<Probe>) -> RegisteredHook {
    match probe.point {
        HookPoint::SessionStart => RegisteredHook::session_start(plugin, probe),
        HookPoint::SessionEnd => RegisteredHook::session_end(plugin, probe),
        HookPoint::TurnStart => RegisteredHook::turn_start(plugin, probe),
        HookPoint::TurnEnd => RegisteredHook::turn_end(plugin, probe),
        HookPoint::UserMessage => RegisteredHook::user_message(plugin, probe),
        HookPoint::ModelRequest => RegisteredHook::model_request(plugin, probe),
        HookPoint::ModelResponse => RegisteredHook::model_response(plugin, probe),
        HookPoint::ToolBefore => RegisteredHook::tool_before(plugin, probe),
        HookPoint::ToolAfter => RegisteredHook::tool_after(plugin, probe),
        _ => unreachable!("tests use a declared point"),
    }
}

fn chain(
    hooks: Vec<(&'static str, Arc<Probe>)>,
    timeouts: BTreeMap<String, Duration>,
) -> (HookChain, Log) {
    chain_of(
        hooks
            .into_iter()
            .map(|(plugin, probe)| (plugin, registered(plugin, probe)))
            .collect(),
        timeouts,
    )
}

fn chain_of(
    hooks: Vec<(&'static str, RegisteredHook)>,
    timeouts: BTreeMap<String, Duration>,
) -> (HookChain, Log) {
    let log = Log::default();
    let registered: Vec<RegisteredHook> = hooks.into_iter().map(|(_, hook)| hook).collect();
    let chain = HookChain::new(
        &registered,
        &timeouts,
        SessionId::from("sess_1"),
        PathBuf::from("/work"),
        Emitter::new(Arc::new(log.clone())),
    );
    (chain, log)
}

fn bash_call(command: &str) -> BashCall {
    BashCall::new(
        BashArgs::new(command.to_owned(), "a command".to_owned(), None, None),
        CallId::from("call_1"),
    )
}

fn bash_output(text: &str) -> BashOutput {
    BashOutput::new(
        CallId::from("call_1"),
        Some(0),
        None,
        false,
        false,
        1,
        text.to_owned(),
        false,
        None,
        text.len() as u64,
        1,
        false,
    )
}

fn model_request() -> ModelRequest {
    ModelRequest::new(
        "prompt".to_owned(),
        Vec::new(),
        Vec::new(),
        Default::default(),
        None,
        false,
        Default::default(),
    )
}

async fn at(chain: &HookChain, point: HookPoint) -> Verdict {
    match point {
        HookPoint::TurnStart => {
            let turn = TurnId::from("turn_1");
            chain
                .run_turn_start(TurnStartInput::new(turn, Vec::new()), None)
                .await
        }
        HookPoint::TurnEnd => {
            let turn = TurnId::from("turn_1");
            let reason = TurnReason::Completed;
            chain.run_turn_end(TurnEndInput::new(turn, reason)).await
        }
        HookPoint::UserMessage => {
            chain
                .run_user_message(UserMessageInput::new("before"), None)
                .await
                .1
        }
        HookPoint::ModelRequest => {
            chain
                .run_model_request(ModelRequestInput::new(model_request()), None)
                .await
                .1
        }
        HookPoint::ToolBefore => {
            chain
                .run_tool_before(ToolBeforeInput::new(bash_call("ls")), None)
                .await
                .1
        }
        other => panic!("no sample event for {other}"),
    }
}

enum EditAnswer {
    Continue,
    Stop,
    Deny,
    Raise,
    Panic,
    Sleep(Duration),
    RaiseThenContinue,
}

/// Writes to the input before answering in the configured way.
struct Edit {
    point: HookPoint,
    priority: i32,
    value: &'static str,
    answer: EditAnswer,
    policy: Option<FaultPolicy>,
    asked: Arc<AtomicU32>,
}

impl Edit {
    fn new(point: HookPoint, priority: i32, value: &'static str, answer: EditAnswer) -> Arc<Self> {
        Arc::new(Self {
            point,
            priority,
            value,
            answer,
            policy: None,
            asked: Arc::new(AtomicU32::new(0)),
        })
    }

    fn with_policy(
        point: HookPoint,
        priority: i32,
        value: &'static str,
        answer: EditAnswer,
        policy: FaultPolicy,
    ) -> Arc<Self> {
        let mut edit = Arc::try_unwrap(Self::new(point, priority, value, answer))
            .ok()
            .expect("unique");
        edit.policy = Some(policy);
        Arc::new(edit)
    }

    fn asked(&self) -> u32 {
        self.asked.load(Ordering::Relaxed)
    }

    async fn before(&self) -> PluginResult<u32> {
        let call = self.asked.fetch_add(1, Ordering::Relaxed);
        match &self.answer {
            EditAnswer::Raise => Err(Error::Other("the editor raised on purpose".to_owned())),
            EditAnswer::Panic => panic!("the editor panicked on purpose"),
            EditAnswer::Sleep(duration) => {
                tokio::time::sleep(*duration).await;
                Ok(call)
            }
            EditAnswer::RaiseThenContinue if call == 0 => {
                Err(Error::Other("the editor raised once".to_owned()))
            }
            _ => Ok(call),
        }
    }
}

fn registered_edit(plugin: &'static str, edit: Arc<Edit>) -> RegisteredHook {
    match edit.point {
        HookPoint::UserMessage => RegisteredHook::user_message(plugin, edit),
        HookPoint::ModelRequest => RegisteredHook::model_request(plugin, edit),
        HookPoint::ToolBefore => RegisteredHook::tool_before(plugin, edit),
        HookPoint::ToolAfter => RegisteredHook::tool_after(plugin, edit),
        other => panic!("no editor point {other:?}"),
    }
}

#[async_trait]
impl UserMessageHook for Edit {
    fn phase(&self) -> servo_agent_plugin_sdk::HookPhase {
        phase(self.priority)
    }

    fn fault_policy(&self) -> FaultPolicy {
        self.policy.unwrap_or(FaultPolicy::FailClosed)
    }

    async fn call(&self, _: UserMessageInput, _: &SessionCtx) -> PluginResult<UserMessageAnswer> {
        self.before().await?;
        Ok(match &self.answer {
            EditAnswer::Stop => UserMessageAnswer::stop_with("edited stop", self.value),
            EditAnswer::Deny => UserMessageAnswer::changed(self.value),
            _ => UserMessageAnswer::changed(self.value),
        })
    }
}

#[async_trait]
impl ModelRequestHook for Edit {
    fn phase(&self) -> servo_agent_plugin_sdk::HookPhase {
        phase(self.priority)
    }

    fn fault_policy(&self) -> FaultPolicy {
        self.policy.unwrap_or(FaultPolicy::FailClosed)
    }

    async fn call(
        &self,
        input: ModelRequestInput,
        _: &SessionCtx,
    ) -> PluginResult<ModelRequestAnswer> {
        self.before().await?;
        let mut request = input.request;
        request.system_prompt = self.value.to_owned();
        Ok(match &self.answer {
            EditAnswer::Stop => ModelRequestAnswer::stop_with("edited stop", request),
            _ => ModelRequestAnswer::changed(request),
        })
    }
}

#[async_trait]
impl ToolBeforeHook for Edit {
    fn phase(&self) -> servo_agent_plugin_sdk::HookPhase {
        phase(self.priority)
    }

    fn fault_policy(&self) -> FaultPolicy {
        self.policy.unwrap_or(FaultPolicy::FailClosed)
    }

    async fn call(&self, input: ToolBeforeInput, _: &SessionCtx) -> PluginResult<ToolBeforeAnswer> {
        self.before().await?;
        let mut args = input.call.args;
        args.command = self.value.to_owned();
        Ok(match &self.answer {
            EditAnswer::Deny => ToolBeforeAnswer::deny_with("edited deny", args),
            _ => ToolBeforeAnswer::changed(args),
        })
    }
}

#[async_trait]
impl ToolAfterHook for Edit {
    fn phase(&self) -> servo_agent_plugin_sdk::HookPhase {
        phase(self.priority)
    }

    fn fault_policy(&self) -> FaultPolicy {
        self.policy.unwrap_or(FaultPolicy::FailOpen)
    }

    async fn call(&self, _: ToolAfterInput, _: &SessionCtx) -> PluginResult<ToolAfterAnswer> {
        self.before().await?;
        Ok(match &self.answer {
            EditAnswer::Continue | EditAnswer::RaiseThenContinue => {
                ToolAfterAnswer::changed(self.value)
            }
            EditAnswer::Deny => ToolAfterAnswer::changed(self.value),
            _ => ToolAfterAnswer::changed(self.value),
        })
    }
}

/// Appends to the user message a hook is offered.
struct Append {
    suffix: &'static str,
}

#[async_trait]
impl UserMessageHook for Append {
    fn phase(&self) -> servo_agent_plugin_sdk::HookPhase {
        servo_agent_plugin_sdk::HookPhase::Late
    }

    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailClosed
    }

    async fn call(
        &self,
        input: UserMessageInput,
        _: &SessionCtx,
    ) -> PluginResult<UserMessageAnswer> {
        let mut text = input.input;
        text.push_str(self.suffix);
        Ok(UserMessageAnswer::Continue {
            patch: Some(UserMessagePatch::new(text)),
        })
    }
}

#[tokio::test]
async fn hooks_run_in_phase_order_then_by_plugin_id() {
    /// Says its own name when asked, into one list shared with the others.
    struct Recorder {
        priority: i32,
        order: Arc<Mutex<Vec<String>>>,
    }

    #[async_trait]
    impl UserMessageHook for Recorder {
        fn phase(&self) -> servo_agent_plugin_sdk::HookPhase {
            phase(self.priority)
        }

        async fn call(
            &self,
            _: UserMessageInput,
            ctx: &SessionCtx,
        ) -> PluginResult<UserMessageAnswer> {
            self.order.lock().unwrap().push(ctx.plugin().to_owned());
            Ok(UserMessageAnswer::unchanged())
        }
    }

    let order = Arc::new(Mutex::new(Vec::new()));
    let recorder = |plugin: &str, priority: i32| {
        let hook = Arc::new(Recorder {
            priority,
            order: Arc::clone(&order),
        });
        RegisteredHook::user_message(plugin, hook)
    };
    // Registered out of order on purpose: the chain sorts, it does not
    // depend on how a static list happened to be written.
    let registered = vec![
        recorder("late", 10),
        recorder("zeta", 0),
        recorder("early", -5),
        recorder("alpha", 0),
    ];
    let chain = HookChain::new(
        &registered,
        &BTreeMap::new(),
        SessionId::from("sess_1"),
        PathBuf::from("/work"),
        Emitter::new(Arc::new(Log::default())),
    );

    let (_, verdict) = chain
        .run_user_message(UserMessageInput::new("hi"), None)
        .await;
    assert_eq!(verdict, Verdict::Continue);
    assert_eq!(
        *order.lock().unwrap(),
        vec![
            "early".to_owned(),
            "alpha".to_owned(),
            "zeta".to_owned(),
            "late".to_owned()
        ]
    );
}

#[tokio::test]
async fn a_stop_ends_the_point_and_names_its_plugin() {
    let stopper = Probe::new(
        HookPoint::UserMessage,
        0,
        Answer::Stop("not now".to_owned()),
    );
    let after = Probe::new(HookPoint::UserMessage, 1, Answer::Continue);
    let (chain, log) = chain(
        vec![("stopper", stopper), ("after", Arc::clone(&after))],
        BTreeMap::new(),
    );

    let (_, verdict) = chain
        .run_user_message(UserMessageInput::new("hi"), None)
        .await;
    assert_eq!(
        verdict,
        Verdict::Stop {
            plugin: "stopper".to_owned(),
            reason: "not now".to_owned(),
            kind: None,
            hint: None,
        }
    );
    assert_eq!(after.asked(), 0, "a hook after the stop does not run");
    assert_eq!(log.committed(), 0, "a stop is not a fault");
}

/// A hook runs in the turn's own task, so one that waits for something the
/// session has stopped answering would hold the turn open until its timeout.
/// A cancelled turn is observed while the hook is still running, and a hook cut
/// short that way is not a plugin that faulted.
#[tokio::test(start_paused = true)]
async fn a_cancelled_turn_stops_waiting_for_a_hook() {
    let slow = Probe::new(
        HookPoint::ToolBefore,
        0,
        Answer::Sleep(std::time::Duration::from_secs(60)),
    );
    let (chain, log) = chain(vec![("slow", Arc::clone(&slow))], BTreeMap::new());
    let cancel = CancellationToken::new();
    tokio::spawn({
        let cancel = cancel.clone();
        async move {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            cancel.cancel();
        }
    });

    let (_, verdict) = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        chain.run_tool_before(ToolBeforeInput::new(bash_call("ls")), Some(&cancel)),
    )
    .await
    .expect("the cancellation ends the point, not the hook's own timeout");
    assert_eq!(verdict, Verdict::Continue);
    assert_eq!(slow.asked(), 1, "the hook had started");
    assert!(
        log.faults().is_empty(),
        "a hook the turn stopped waiting for did not fault: {:?}",
        log.faults()
    );
}

#[tokio::test]
async fn a_deny_at_tool_before_refuses_the_call() {
    let guard = Probe::new(
        HookPoint::ToolBefore,
        0,
        Answer::Deny("that deletes the repo".to_owned()),
    );
    let (chain, log) = chain(vec![("guard", guard)], BTreeMap::new());

    let (_, verdict) = chain
        .run_tool_before(ToolBeforeInput::new(bash_call("rm -rf /")), None)
        .await;
    assert_eq!(
        verdict,
        Verdict::Deny {
            plugin: "guard".to_owned(),
            reason: "that deletes the repo".to_owned(),
        }
    );
    assert_eq!(log.committed(), 0, "a deny is not a fault");
}

/// The default policy at every point that can end or block an action is
/// fail-closed: the fault stops the point, the hook stays active, and the
/// plugin is named in the log once however many times it faults.
#[tokio::test]
async fn a_fault_at_a_gating_point_fails_closed_and_stays_active() {
    for (point, denies) in [
        (HookPoint::TurnStart, false),
        (HookPoint::UserMessage, false),
        (HookPoint::ModelRequest, false),
        (HookPoint::ToolBefore, true),
    ] {
        let broken = Probe::new(point, 0, Answer::Raise);
        let (chain, log) = chain(vec![("guarded", Arc::clone(&broken))], BTreeMap::new());

        for attempt in 1..=2 {
            let verdict = at(&chain, point).await;
            let reason = if denies {
                match verdict {
                    Verdict::Deny { plugin, reason } => {
                        assert_eq!(plugin, "guarded");
                        reason
                    }
                    other => panic!("{point:?} attempt {attempt}: {other:?}"),
                }
            } else {
                match verdict {
                    Verdict::Stop { plugin, reason, .. } => {
                        assert_eq!(plugin, "guarded");
                        reason
                    }
                    other => panic!("{point:?} attempt {attempt}: {other:?}"),
                }
            };
            assert!(
                reason.contains("the hook faulted") && reason.contains("raised on purpose"),
                "{point:?}: {reason}"
            );
        }
        assert_eq!(broken.asked(), 2, "{point:?}: the hook remained active");
        let faults = log.faults();
        assert_eq!(faults.len(), 1, "{point:?}: reported once: {faults:?}");
        assert_eq!(faults[0].0, "guarded");
        assert_eq!(faults[0].1, point);
    }
}

#[tokio::test]
async fn a_panicking_guard_fails_closed_and_stays_active() {
    let broken = Probe::new(HookPoint::UserMessage, 0, Answer::Panic);
    let (chain, log) = chain(vec![("guarded", Arc::clone(&broken))], BTreeMap::new());

    for _ in 0..2 {
        let verdict = at(&chain, HookPoint::UserMessage).await;
        let Verdict::Stop { plugin, reason, .. } = verdict else {
            panic!("expected a stop, got {verdict:?}");
        };
        assert_eq!(plugin, "guarded");
        assert!(reason.contains("panicked on purpose"), "{reason}");
    }
    assert_eq!(broken.asked(), 2);
    assert_eq!(log.faults().len(), 1);
}

#[tokio::test]
async fn a_slow_guard_times_out_and_fails_closed() {
    let sleepy = Probe::new(
        HookPoint::UserMessage,
        0,
        Answer::Sleep(Duration::from_secs(30)),
    );
    let (chain, log) = chain(
        vec![("sleepy", Arc::clone(&sleepy))],
        BTreeMap::from([("sleepy".to_owned(), Duration::from_millis(10))]),
    );

    for _ in 0..2 {
        let verdict = at(&chain, HookPoint::UserMessage).await;
        let Verdict::Stop { plugin, reason, .. } = verdict else {
            panic!("expected a stop, got {verdict:?}");
        };
        assert_eq!(plugin, "sleepy");
        assert!(reason.contains("did not answer"), "{reason}");
    }
    assert_eq!(sleepy.asked(), 2);
    assert_eq!(log.faults().len(), 1);
}

/// A hook that opts into fail-open is disabled on its own: the rest of the
/// point, including a gating hook from the same plugin, keeps running.
#[tokio::test]
async fn a_fail_open_fault_disables_only_that_hook() {
    let observer = Probe::with_policy(HookPoint::UserMessage, Answer::Raise, FaultPolicy::FailOpen);
    let gate = Probe::new(HookPoint::UserMessage, 1, Answer::Continue);
    let (mut chain, log) = chain_of(
        vec![
            ("both", registered("both", Arc::clone(&observer))),
            ("both", registered("both", Arc::clone(&gate))),
        ],
        BTreeMap::new(),
    );
    let shared = HookFaults::default();
    chain.share_faults(&shared);
    assert!(!shared.is_off("both"), "nothing has faulted yet");
    let runner = chain.runner();
    assert!(runner.has_hooks_of("both") && !runner.has_hooks_of("another"));

    assert_eq!(at(&chain, HookPoint::UserMessage).await, Verdict::Continue);
    assert_eq!(observer.asked(), 1);
    assert_eq!(gate.asked(), 1);
    assert!(shared.is_off("both"));
    assert!(!shared.is_off("another"), "only the plugin that faulted");

    assert_eq!(at(&chain, HookPoint::UserMessage).await, Verdict::Continue);
    assert_eq!(observer.asked(), 1, "the failed hook stayed off");
    assert_eq!(gate.asked(), 2, "the gating hook still ran");
    let faults = log.faults();
    assert_eq!(faults.len(), 1);
    assert_eq!(faults[0].0, "both");
    assert_eq!(faults[0].1, HookPoint::UserMessage);
}

/// A turn is over whatever a hook says of it, so nothing that goes wrong there stops
/// anything.
#[tokio::test]
async fn every_hook_hears_that_a_turn_ended_whatever_another_does() {
    let broken = Probe::new(HookPoint::TurnEnd, 0, Answer::Raise);
    let after = Probe::new(HookPoint::TurnEnd, 1, Answer::Raise);
    let (chain, log) = chain(
        vec![
            ("broken", Arc::clone(&broken)),
            ("after", Arc::clone(&after)),
        ],
        BTreeMap::new(),
    );
    assert_eq!(at(&chain, HookPoint::TurnEnd).await, Verdict::Continue);
    assert_eq!((broken.asked(), after.asked()), (1, 1));
    assert_eq!(log.faults().len(), 2);
}

#[tokio::test]
async fn one_fault_names_a_plugin_once_even_with_several_failing_hooks() {
    let first = Probe::with_policy(HookPoint::UserMessage, Answer::Raise, FaultPolicy::FailOpen);
    let second = Probe::with_policy(HookPoint::UserMessage, Answer::Panic, FaultPolicy::FailOpen);
    let (chain, log) = chain_of(
        vec![
            ("many", registered("many", Arc::clone(&first))),
            ("many", registered("many", Arc::clone(&second))),
        ],
        BTreeMap::new(),
    );

    assert_eq!(at(&chain, HookPoint::UserMessage).await, Verdict::Continue);
    assert_eq!((first.asked(), second.asked()), (1, 1));
    assert_eq!(log.faults().len(), 1);

    assert_eq!(at(&chain, HookPoint::UserMessage).await, Verdict::Continue);
    assert_eq!((first.asked(), second.asked()), (1, 1));
    assert_eq!(log.faults().len(), 1);
}

/// A verdict commits the changes the hooks made while reaching it.
#[tokio::test]
async fn a_verdict_commits_the_changes_that_came_with_it() {
    let editor = Edit::new(HookPoint::UserMessage, 0, "first", EditAnswer::Continue);
    let append = Arc::new(Append { suffix: "-second" });
    let (chain, log) = chain_of(
        vec![
            ("editor", registered_edit("editor", editor)),
            ("append", RegisteredHook::user_message("append", append)),
        ],
        BTreeMap::new(),
    );
    let (input, verdict) = chain
        .run_user_message(UserMessageInput::new("before"), None)
        .await;
    assert_eq!(verdict, Verdict::Continue);
    assert_eq!(input.input, "first-second");
    assert!(log.faults().is_empty());

    let stopper = Edit::new(HookPoint::UserMessage, 0, "stopped", EditAnswer::Stop);
    let (chain, log) = chain_of(
        vec![("editor", registered_edit("editor", stopper))],
        BTreeMap::new(),
    );
    let (input, verdict) = chain
        .run_user_message(UserMessageInput::new("before"), None)
        .await;
    assert_eq!(
        verdict,
        Verdict::Stop {
            plugin: "editor".to_owned(),
            reason: "edited stop".to_owned(),
            kind: None,
            hint: None,
        }
    );
    assert_eq!(input.input, "stopped");
    assert!(log.faults().is_empty());

    let denier = Edit::new(HookPoint::ToolBefore, 0, "denied-command", EditAnswer::Deny);
    let (chain, log) = chain_of(
        vec![("editor", registered_edit("editor", denier))],
        BTreeMap::new(),
    );
    let (input, verdict) = chain
        .run_tool_before(ToolBeforeInput::new(bash_call("ls")), None)
        .await;
    assert_eq!(
        verdict,
        Verdict::Deny {
            plugin: "editor".to_owned(),
            reason: "edited deny".to_owned(),
        }
    );
    assert_eq!(input.call.args.command, "denied-command");
    assert!(log.faults().is_empty());
}

/// Every way a hook can fail leaves the input as it was before that hook.
#[tokio::test]
async fn a_fault_discards_the_changes_made_before_it() {
    let cases = [
        ("raised", EditAnswer::Raise),
        ("panicked", EditAnswer::Panic),
    ];
    for (name, answer) in cases {
        let editor = Edit::new(HookPoint::UserMessage, 0, "partial", answer);
        let (chain, log) = chain_of(
            vec![("editor", registered_edit("editor", editor))],
            BTreeMap::new(),
        );
        let (input, verdict) = chain
            .run_user_message(UserMessageInput::new("before"), None)
            .await;
        let Verdict::Stop { plugin, reason, .. } = verdict else {
            panic!("{name}: expected a stop, got {verdict:?}");
        };
        assert_eq!(plugin, "editor", "{name}");
        assert!(reason.contains("the hook faulted"), "{name}: {reason}");
        assert_eq!(input.input, "before", "{name}: partial change survived");
        assert_eq!(log.faults().len(), 1, "{name}");
    }

    let timed = Edit::new(
        HookPoint::UserMessage,
        0,
        "partial",
        EditAnswer::Sleep(Duration::from_secs(30)),
    );
    let (chain, log) = chain_of(
        vec![("editor", registered_edit("editor", timed))],
        BTreeMap::from([("editor".to_owned(), Duration::from_millis(10))]),
    );
    let (input, verdict) = chain
        .run_user_message(UserMessageInput::new("before"), None)
        .await;
    assert!(matches!(verdict, Verdict::Stop { .. }), "{verdict:?}");
    assert_eq!(input.input, "before");
    assert_eq!(log.faults().len(), 1);

    // A fail-open gating hook is allowed to fail, but its change still
    // belongs to the attempt that faulted.
    let editor = Edit::with_policy(
        HookPoint::UserMessage,
        0,
        "partial",
        EditAnswer::Raise,
        FaultPolicy::FailOpen,
    );
    let (chain, log) = chain_of(
        vec![("editor", registered_edit("editor", Arc::clone(&editor)))],
        BTreeMap::new(),
    );
    let (input, verdict) = chain
        .run_user_message(UserMessageInput::new("before"), None)
        .await;
    assert_eq!(verdict, Verdict::Continue);
    assert_eq!(input.input, "before");
    assert_eq!(editor.asked(), 1);
    assert_eq!(log.faults().len(), 1);

    let observer = Edit::new(HookPoint::ToolAfter, 0, "partial", EditAnswer::Raise);
    let (chain, log) = chain_of(
        vec![("observer", registered_edit("observer", observer))],
        BTreeMap::new(),
    );
    let (input, verdict) = chain
        .run_tool_after(ToolAfterInput::new(bash_output("kept")), None)
        .await;
    assert_eq!(verdict, Verdict::Continue);
    assert_eq!(input.output.text, "kept");
    assert_eq!(log.faults().len(), 1);
}

/// A fail-closed hook at an observer point has no verdict to give, so it
/// continues and stays registered for the next invocation.
#[tokio::test]
async fn a_fail_closed_redactor_survives_a_fault_and_applies_later() {
    let redactor = Edit::with_policy(
        HookPoint::ToolAfter,
        0,
        "redacted",
        EditAnswer::RaiseThenContinue,
        FaultPolicy::FailClosed,
    );
    let observer = Probe::new(HookPoint::ToolAfter, 1, Answer::Continue);
    let (mut chain, log) = chain_of(
        vec![
            (
                "redactor",
                registered_edit("redactor", Arc::clone(&redactor)),
            ),
            ("observer", registered("observer", Arc::clone(&observer))),
        ],
        BTreeMap::new(),
    );
    let shared = HookFaults::default();
    chain.share_faults(&shared);

    let (input, verdict) = chain
        .run_tool_after(ToolAfterInput::new(bash_output("secret")), None)
        .await;
    assert_eq!(verdict, Verdict::Continue);
    assert_eq!(
        input.output.text, "secret",
        "the failed redactor changed nothing"
    );
    assert_eq!((redactor.asked(), observer.asked()), (1, 1));
    assert!(!shared.is_off("redactor"));
    assert_eq!(log.faults().len(), 1);

    let (input, verdict) = chain
        .run_tool_after(ToolAfterInput::new(bash_output("secret")), None)
        .await;
    assert_eq!(verdict, Verdict::Continue);
    assert_eq!(input.output.text, "redacted");
    assert_eq!((redactor.asked(), observer.asked()), (2, 2));
    assert_eq!(log.faults().len(), 1, "the plugin already named its fault");
}

#[tokio::test]
async fn a_fail_open_hook_stays_off_across_a_reload() {
    let observer = Probe::with_policy(HookPoint::UserMessage, Answer::Raise, FaultPolicy::FailOpen);
    let registered = vec![registered("flaky", Arc::clone(&observer))];
    let log = Log::default();
    let mut chain = HookChain::new(
        &registered,
        &BTreeMap::new(),
        SessionId::from("sess_1"),
        PathBuf::from("/work"),
        Emitter::new(Arc::new(log.clone())),
    );

    assert_eq!(at(&chain, HookPoint::UserMessage).await, Verdict::Continue);
    assert_eq!(observer.asked(), 1);
    assert!(chain.faults().is_off("flaky"));

    let _ = chain.replace(&registered, &BTreeMap::new());
    assert_eq!(at(&chain, HookPoint::UserMessage).await, Verdict::Continue);
    assert_eq!(observer.asked(), 1, "the disabled hook stayed disabled");
    assert_eq!(log.faults().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_cancelled_turn_discards_the_change_it_started() {
    let editor = Edit::new(
        HookPoint::ToolBefore,
        0,
        "partial",
        EditAnswer::Sleep(Duration::from_secs(60)),
    );
    let (chain, log) = chain_of(
        vec![("slow", registered_edit("slow", Arc::clone(&editor)))],
        BTreeMap::new(),
    );
    let cancel = CancellationToken::new();
    tokio::spawn({
        let cancel = cancel.clone();
        async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            cancel.cancel();
        }
    });

    let (input, verdict) = tokio::time::timeout(
        Duration::from_secs(2),
        chain.run_tool_before(ToolBeforeInput::new(bash_call("ls")), Some(&cancel)),
    )
    .await
    .expect("the cancellation ends the point");
    assert_eq!(verdict, Verdict::Continue);
    assert_eq!(editor.asked(), 1);
    assert_eq!(
        input.call.args.command, "ls",
        "the partial change was dropped"
    );
    assert!(
        log.faults().is_empty(),
        "cancellation is not a fault: {:?}",
        log.faults()
    );
}

#[tokio::test]
async fn a_chain_with_no_hooks_answers_nothing() {
    let (chain, log) = chain(Vec::new(), BTreeMap::new());
    assert!(chain.is_empty());

    let (_, verdict) = chain
        .run_user_message(UserMessageInput::new("hi"), None)
        .await;
    assert_eq!(verdict, Verdict::Continue);
    assert_eq!(log.committed(), 0);
}

#[tokio::test]
async fn a_hook_asked_twice_sees_the_state_it_left() {
    struct Counter(Arc<AtomicU32>);

    #[async_trait]
    impl UserMessageHook for Counter {
        async fn call(
            &self,
            _: UserMessageInput,
            ctx: &SessionCtx,
        ) -> PluginResult<UserMessageAnswer> {
            ctx.with_state(|count: &mut u32| *count += 1);
            self.0
                .store(ctx.with_state(|count: &mut u32| *count), Ordering::Relaxed);
            Ok(UserMessageAnswer::unchanged())
        }
    }

    let seen = Arc::new(AtomicU32::new(0));
    let log = Log::default();
    let registered = vec![RegisteredHook::user_message(
        "counter",
        Arc::new(Counter(Arc::clone(&seen))),
    )];
    let chain = HookChain::new(
        &registered,
        &BTreeMap::new(),
        SessionId::from("sess_1"),
        PathBuf::from("/work"),
        Emitter::new(Arc::new(log)),
    );

    for _ in 0..2 {
        let (_, verdict) = chain
            .run_user_message(UserMessageInput::new("hi"), None)
            .await;
        assert_eq!(verdict, Verdict::Continue);
    }
    assert_eq!(seen.load(Ordering::Relaxed), 2);
    // The chain hands the directory it was told to every plugin's context,
    // each named by its own id.
    let ctx = chain
        .state()
        .ctx(&SessionId::from("sess_1"), "/work".as_ref(), "counter");
    assert_eq!(ctx.plugin_dir(), None, "until the host says");
    chain.set_session_dir(Some(PathBuf::from("/s/sessions/sess_1")));
    assert_eq!(
        ctx.plugin_dir(),
        Some(PathBuf::from("/s/sessions/sess_1/plugins/counter"))
    );
    // The chain keeps the state, so this is a context the host would mint for
    // the same plugin: a different one would read zero.
    let host = chain.state();
    assert_eq!(
        host.ctx(&SessionId::from("sess_1"), "/work".as_ref(), "counter")
            .with_state(|c: &mut u32| *c),
        2
    );
    assert_eq!(
        host.ctx(&SessionId::from("sess_1"), "/work".as_ref(), "other")
            .with_state(|c: &mut u32| *c),
        0,
        "another plugin's context read the counter"
    );
}

/// A panic is reported with whatever it carried, and one that carried nothing
/// is still reported rather than left blank.
#[test]
fn a_panic_is_reported_with_what_it_carried() {
    let text: Box<dyn std::any::Any + Send> = Box::new("raised a str");
    assert_eq!(panic_message(&*text), "raised a str");
    let owned: Box<dyn std::any::Any + Send> = Box::new(String::from("raised a string"));
    assert_eq!(panic_message(&*owned), "raised a string");
    let silent: Box<dyn std::any::Any + Send> = Box::new(5_u32);
    assert_eq!(panic_message(&*silent), "a panic that carries no message");
}

/// A chain says which points it holds and how many hooks it has turned off,
/// which is what a stuck turn is diagnosed from.
#[test]
fn a_chain_describes_the_points_it_holds() {
    let (chain, _log) = chain(
        vec![(
            "jobs",
            Probe::new(HookPoint::TurnStart, 0, Answer::Continue),
        )],
        BTreeMap::new(),
    );
    let printed = format!("{chain:?}");
    assert!(printed.contains("TurnStart"), "{printed}");
    assert!(printed.contains("off: 0"), "{printed}");
}

/// A configured handler answers a read-only payload with its own identity and
/// timeout. Its plugin is always `hooks`, so identity is what the log names.
struct Handler {
    point: HookPoint,
    id: String,
    answer: Reply,
    timeout: Duration,
    asked: Arc<AtomicU32>,
    payloads: Arc<Mutex<Vec<HookPayload>>>,
}

#[derive(Clone)]
enum Reply {
    Outcome(HookOutcome),
    Raise,
    Panic,
    Sleep(Duration),
}

impl Handler {
    fn new(point: HookPoint, id: &str, answer: Reply) -> Arc<Self> {
        Arc::new(Self {
            point,
            id: id.to_owned(),
            answer,
            timeout: DEFAULT_HOOK_TIMEOUT,
            asked: Arc::new(AtomicU32::new(0)),
            payloads: Arc::new(Mutex::new(Vec::new())),
        })
    }

    fn with_timeout(self: Arc<Self>, timeout: Duration) -> Arc<Self> {
        Arc::new(Self {
            point: self.point,
            id: self.id.clone(),
            answer: self.answer.clone(),
            timeout,
            asked: Arc::clone(&self.asked),
            payloads: Arc::clone(&self.payloads),
        })
    }

    fn asked(&self) -> u32 {
        self.asked.load(Ordering::Relaxed)
    }

    fn registered(self: &Arc<Self>) -> RegisteredHook {
        RegisteredHook::configured("hooks", Arc::clone(self) as Arc<dyn ConfiguredHook>)
    }
}

#[async_trait]
impl ConfiguredHook for Handler {
    fn point(&self) -> HookPoint {
        self.point
    }

    fn handler_id(&self) -> String {
        self.id.clone()
    }

    fn timeout(&self) -> Duration {
        self.timeout
    }

    async fn call(
        &self,
        payload: HookPayload,
        _: &servo_agent_plugin_sdk::HandlerCtx,
    ) -> PluginResult<HookOutcome> {
        self.asked.fetch_add(1, Ordering::Relaxed);
        self.payloads.lock().unwrap().push(payload);
        match &self.answer {
            Reply::Outcome(outcome) => Ok(outcome.clone()),
            Reply::Raise => Err(Error::Other("the handler raised on purpose".to_owned())),
            Reply::Panic => panic!("the handler panicked on purpose"),
            Reply::Sleep(how_long) => {
                tokio::time::sleep(*how_long).await;
                Ok(HookOutcome::Continue)
            }
        }
    }
}

/// The handlers of one point, asked the way the session asks them.
async fn observed(chain: &HookChain, point: HookPoint) -> Verdict {
    chain.observe(HookPayload::new(point), None).await
}

struct Redactor;

impl servo_agent_plugin_sdk::Redactor for Redactor {
    fn id(&self) -> &str {
        "hooks-test-redactor"
    }

    fn redact(&self, text: &str, known: &[String]) -> servo_agent_plugin_sdk::Redaction {
        let mut output = text.to_owned();
        let mut count = 0;
        for needle in known.iter().map(String::as_str).chain(["secret"]) {
            if needle.is_empty() {
                continue;
            }
            let hits = output.matches(needle).count();
            if hits > 0 {
                count += hits;
                output = output.replace(needle, "[redacted]");
            }
        }
        servo_agent_plugin_sdk::Redaction::new(output, count)
    }
}

fn completed(log: &Log) -> Vec<(String, String, String, Option<String>)> {
    log.0
        .lock()
        .unwrap()
        .iter()
        .filter_map(|payload| match payload {
            EventPayload::HookCompleted {
                event,
                handler,
                outcome,
                reason,
                ..
            } => Some((
                format!("{event:?}"),
                handler.clone(),
                outcome.clone(),
                reason.clone(),
            )),
            _ => None,
        })
        .collect()
}

fn configured_chain(
    handlers: Vec<Arc<Handler>>,
    timeouts: BTreeMap<String, Duration>,
) -> (HookChain, Log) {
    let log = Log::default();
    let registered: Vec<RegisteredHook> = handlers
        .into_iter()
        .map(|handler| handler.registered())
        .collect();
    let chain = HookChain::new(
        &registered,
        &timeouts,
        SessionId::from("sess_1"),
        PathBuf::from("/work"),
        Emitter::new(Arc::new(log.clone())),
    );
    (chain, log)
}

#[tokio::test]
async fn configured_handlers_report_once_in_order_and_short_circuit_on_block() {
    let first = Handler::new(
        HookPoint::ToolBefore,
        "command#0",
        Reply::Outcome(HookOutcome::Continue),
    );
    let blocker = Handler::new(
        HookPoint::ToolBefore,
        "http#1",
        Reply::Outcome(HookOutcome::Block {
            reason: "not this command".to_owned(),
        }),
    );
    let after = Handler::new(
        HookPoint::ToolBefore,
        "command#2",
        Reply::Outcome(HookOutcome::Continue),
    );
    let internal = Probe::new(HookPoint::ToolBefore, 0, Answer::Continue);
    let log = Log::default();
    let registered_hooks = vec![
        first.registered(),
        blocker.registered(),
        after.registered(),
        registered("internal", internal),
    ];
    let chain = HookChain::new(
        &registered_hooks,
        &BTreeMap::new(),
        SessionId::from("sess_1"),
        PathBuf::from("/work"),
        Emitter::new(Arc::new(log.clone())),
    );
    let (_, verdict) = chain
        .run_tool_before(ToolBeforeInput::new(bash_call("rm -rf /")), None)
        .await;
    assert_eq!(verdict, Verdict::Continue, "a plugin hook lets it go on");
    let verdict = observed(&chain, HookPoint::ToolBefore).await;
    assert_eq!(
        verdict,
        Verdict::Block {
            plugin: "http#1".to_owned(),
            reason: "not this command".to_owned(),
        }
    );
    assert_eq!(first.asked(), 1);
    assert_eq!(blocker.asked(), 1);
    assert_eq!(after.asked(), 0, "a block ends the point");
    assert_eq!(
        completed(&log)
            .into_iter()
            .map(|(_, handler, outcome, _)| (handler, outcome))
            .collect::<Vec<_>>(),
        vec![
            ("command#0".to_owned(), "continued".to_owned()),
            ("http#1".to_owned(), "denied".to_owned())
        ],
        "only configured handlers are reported, in run order"
    );
    assert!(log.faults().is_empty(), "a block is not a fault");
    assert_eq!(
        first.payloads.lock().unwrap()[0].session_id.as_deref(),
        Some("sess_1")
    );
    assert_eq!(
        first.payloads.lock().unwrap()[0].cwd.as_deref(),
        Some("/work")
    );
}

#[tokio::test]
async fn a_raising_configured_handler_stays_on_but_panic_and_timeout_turn_off_until_reload() {
    let raiser = Handler::new(HookPoint::UserMessage, "command#0", Reply::Raise);
    let panicker = Handler::new(HookPoint::UserMessage, "http#1", Reply::Panic);
    let slow = Handler::new(
        HookPoint::UserMessage,
        "command#2",
        Reply::Sleep(Duration::from_secs(30)),
    )
    .with_timeout(Duration::from_millis(10));
    let handlers = vec![
        raiser.registered(),
        panicker.registered(),
        slow.registered(),
    ];
    let log = Log::default();
    let timeouts = BTreeMap::new();
    let mut chain = HookChain::new(
        &handlers,
        &timeouts,
        SessionId::from("sess_1"),
        PathBuf::from("/work"),
        Emitter::new(Arc::new(log.clone())),
    );

    for _ in 0..2 {
        assert_eq!(
            observed(&chain, HookPoint::UserMessage).await,
            Verdict::Continue
        );
    }
    assert_eq!(raiser.asked(), 2, "a handler error leaves it enabled");
    assert_eq!(panicker.asked(), 1, "a panic disables only that handler");
    assert_eq!(slow.asked(), 1, "a timeout disables only that handler");
    assert!(chain.faults().is_off("http#1"));
    assert!(chain.faults().is_off("command#2"));
    assert!(!chain.faults().is_off("command#0"));
    assert!(
        log.faults().is_empty(),
        "configured handlers do not fault their plugin"
    );
    let outcomes: Vec<(String, String)> = completed(&log)
        .into_iter()
        .map(|(_, handler, outcome, _)| (handler, outcome))
        .collect();
    assert_eq!(
        outcomes,
        vec![
            ("command#0".to_owned(), "error".to_owned()),
            ("http#1".to_owned(), "error".to_owned()),
            ("command#2".to_owned(), "timeout".to_owned()),
            ("command#0".to_owned(), "error".to_owned()),
        ]
    );

    chain.replace(&handlers, &timeouts);
    assert!(
        !chain.faults().is_off("http#1"),
        "reload re-enables a handler"
    );
    assert!(!chain.faults().is_off("command#2"));
    observed(&chain, HookPoint::UserMessage).await;
    assert_eq!(raiser.asked(), 3);
    assert_eq!(panicker.asked(), 2);
    assert_eq!(slow.asked(), 2);
}

#[tokio::test]
async fn configured_handler_completion_redacts_its_reason() {
    let blocker = Handler::new(
        HookPoint::ToolBefore,
        "command#0",
        Reply::Outcome(HookOutcome::Block {
            reason: "the secret is out".to_owned(),
        }),
    );
    let (chain, log) = configured_chain(vec![blocker], BTreeMap::new());
    let boundary = crate::RedactionBoundary::new(Some(Arc::new(Redactor)), None);
    chain.set_redaction(&boundary);
    let verdict = observed(&chain, HookPoint::ToolBefore).await;
    assert!(matches!(verdict, Verdict::Block { .. }));
    let entries = completed(&log);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].3.as_deref(), Some("the [redacted] is out"));
}

/// Scrub what the hooks of `chain` say with [`Redactor`].
fn scrubbed(chain: HookChain) -> HookChain {
    let boundary = crate::RedactionBoundary::new(Some(Arc::new(Redactor)), None);
    chain.set_redaction(&boundary);
    chain
}

/// A verdict's reason goes wherever the session puts it: the log, a surface, another
/// process, the model. So it leaves the chain as any of them may have it.
#[tokio::test]
async fn a_configured_handlers_verdict_holds_no_secret() {
    let reason = || "the secret is out".to_owned();
    for (point, outcome) in [
        (HookPoint::TurnStart, HookOutcome::Stop { reason: reason() }),
        (
            HookPoint::UserMessage,
            HookOutcome::Block { reason: reason() },
        ),
        (
            HookPoint::ToolBefore,
            HookOutcome::Deny { reason: reason() },
        ),
        (
            HookPoint::PermissionRequest,
            HookOutcome::Allow { reason: reason() },
        ),
        (
            HookPoint::PermissionRequest,
            HookOutcome::Ask { reason: reason() },
        ),
    ] {
        let handler = Handler::new(point, "command#0", Reply::Outcome(outcome.clone()));
        let (chain, _) = configured_chain(vec![handler], BTreeMap::new());
        let chain = scrubbed(chain);

        let verdict = format!("{:?}", observed(&chain, point).await);
        assert!(verdict.contains("the [redacted] is out"), "{verdict}");

        // A plugin that fires the point is told the same.
        let ctx = chain
            .state()
            .ctx(&SessionId::from("sess_1"), Path::new("/work"), "other");
        let told = format!("{:?}", ctx.fire_hook(HookPayload::new(point)).await);
        assert!(told.contains("the [redacted] is out"), "{told}");
    }
}

#[tokio::test]
async fn a_plugin_hooks_verdict_holds_no_secret() {
    for (point, answer) in [
        (
            HookPoint::TurnStart,
            Answer::Stop("the secret is out".to_owned()),
        ),
        (
            HookPoint::ToolBefore,
            Answer::Deny("the secret is out".to_owned()),
        ),
    ] {
        let (chain, _) = chain(
            vec![("guard", Probe::new(point, 0, answer))],
            BTreeMap::new(),
        );
        let verdict = format!("{:?}", at(&scrubbed(chain), point).await);
        assert!(verdict.contains("the [redacted] is out"), "{verdict}");
    }
}

/// The advice that comes with a stop is written by the same plugin as its reason.
#[tokio::test]
async fn the_hint_of_a_stop_holds_no_secret() {
    let probe = Probe::new(HookPoint::TurnStart, 0, Answer::Capped);
    let (chain, _) = chain(vec![("guard", probe)], BTreeMap::new());
    let boundary = crate::RedactionBoundary::new(Some(Arc::new(Redactor)), None)
        .with_seeds(["raise", "capped"]);
    chain.set_redaction(&boundary);
    assert_eq!(
        at(&chain, HookPoint::TurnStart).await,
        Verdict::Stop {
            plugin: "guard".to_owned(),
            reason: "[redacted]".to_owned(),
            kind: Some(limit()),
            hint: Some("[redacted] the cap".to_owned()),
        }
    );
}

/// An error a hook raises can quote what it was working on.
#[tokio::test]
async fn what_a_hook_faulted_with_holds_no_secret() {
    for point in [HookPoint::TurnStart, HookPoint::ToolBefore] {
        let probe = Probe::with_policy(point, Answer::Raise, FaultPolicy::FailClosed);
        let (chain, log) = chain(vec![("guard", probe)], BTreeMap::new());
        let boundary = crate::RedactionBoundary::new(Some(Arc::new(Redactor)), None)
            .with_seeds(["on purpose"]);
        chain.set_redaction(&boundary);

        let verdict = format!("{:?}", at(&chain, point).await);
        assert!(verdict.contains("raised [redacted]"), "{verdict}");
        let faults = log.faults();
        assert_eq!(faults.len(), 1);
        assert!(faults[0].2.contains("raised [redacted]"), "{faults:?}");
    }
}

/// What a plugin tells the person about its own work is recorded and shown like the rest.
#[tokio::test]
async fn a_plugins_warning_and_notice_hold_no_secret() {
    let (chain, log) = chain(Vec::new(), BTreeMap::new());
    let chain = scrubbed(chain);
    let ctx = chain
        .state()
        .ctx(&SessionId::from("sess_1"), Path::new("/work"), "guard");
    ctx.warn("the secret is out", "change the secret");
    ctx.notice(NoticeKind::Feedback, "the secret is out");
    ctx.progress(NoticeKind::Feedback, "reading the secret");

    let said = format!("{:?}", log.0.lock().unwrap());
    assert_eq!(said.matches("[redacted]").count(), 4, "{said}");
    assert!(!said.contains("secret"), "{said}");
}

#[tokio::test]
async fn a_cancelled_configured_handler_is_not_reported_or_disabled() {
    let slow = Handler::new(
        HookPoint::ToolBefore,
        "command#0",
        Reply::Sleep(Duration::from_secs(30)),
    );
    let (chain, log) = configured_chain(vec![Arc::clone(&slow)], BTreeMap::new());
    let cancel = CancellationToken::new();
    tokio::spawn({
        let cancel = cancel.clone();
        async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            cancel.cancel();
        }
    });
    let verdict = tokio::time::timeout(
        Duration::from_secs(2),
        chain.observe(HookPayload::new(HookPoint::ToolBefore), Some(&cancel)),
    )
    .await
    .expect("cancellation ends the wait");
    assert_eq!(verdict, Verdict::Continue);
    assert_eq!(slow.asked(), 1);
    assert!(completed(&log).is_empty());
    assert!(!chain.faults().is_off("command#0"));
}

#[tokio::test]
async fn a_removed_plugin_keeps_its_old_timeout_for_session_end() {
    let slow = Handler::new(
        HookPoint::SessionEnd,
        "command#0",
        Reply::Sleep(Duration::from_secs(30)),
    )
    .with_timeout(Duration::from_secs(30));
    let (mut chain, log) = configured_chain(
        vec![Arc::clone(&slow)],
        BTreeMap::from([("hooks".to_owned(), Duration::from_millis(10))]),
    );
    let (removed, _added) = chain.replace(
        &[],
        &BTreeMap::from([("hooks".to_owned(), Duration::from_secs(5))]),
    );
    let started = Instant::now();
    observed(&removed, HookPoint::SessionEnd).await;
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "the removed chain used the reload's timeout"
    );
    assert_eq!(completed(&log)[0].2, "timeout");
    assert!(removed.faults().is_off("command#0"));
}

#[tokio::test]
async fn configured_handler_timeout_is_capped_by_the_plugin_timeout() {
    let slow = Handler::new(
        HookPoint::ToolBefore,
        "command#0",
        Reply::Sleep(Duration::from_secs(30)),
    )
    .with_timeout(Duration::from_secs(50));
    let (chain, log) = configured_chain(
        vec![Arc::clone(&slow)],
        BTreeMap::from([("hooks".to_owned(), Duration::from_millis(10))]),
    );
    let started = Instant::now();
    let verdict = observed(&chain, HookPoint::ToolBefore).await;
    assert_eq!(verdict, Verdict::Continue);
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(completed(&log)[0].2, "timeout");
    assert!(chain.faults().is_off("command#0"));
}

fn limit() -> StopKind {
    StopKind::new(StopKind::LIMIT)
}

#[tokio::test]
async fn a_tagged_stop_keeps_its_kind_and_hint_at_each_point_that_takes_one() {
    for point in [HookPoint::TurnStart, HookPoint::ModelRequest] {
        let capped = Probe::new(point, 0, Answer::Capped);
        let (chain, _) = chain(vec![("capper", capped)], BTreeMap::new());

        assert_eq!(
            at(&chain, point).await,
            Verdict::Stop {
                plugin: "capper".to_owned(),
                reason: "capped".to_owned(),
                kind: Some(limit()),
                hint: Some("raise the cap".to_owned()),
            },
            "{point:?}"
        );
    }
}

/// The host is the one that stops a turn for a faulted fail-closed hook, so it is
/// the one that says so: without the kind, a fault reads as a clean finish.
#[tokio::test]
async fn a_stop_made_for_a_fault_is_tagged_hook_fault() {
    for point in [
        HookPoint::TurnStart,
        HookPoint::UserMessage,
        HookPoint::ModelRequest,
    ] {
        let broken = Probe::new(point, 0, Answer::Raise);
        let (chain, _) = chain(vec![("guarded", broken)], BTreeMap::new());

        let Verdict::Stop { kind, hint, .. } = at(&chain, point).await else {
            panic!("{point:?}: expected a stop");
        };
        assert_eq!(kind, Some(StopKind::new(StopKind::HOOK_FAULT)), "{point:?}");
        assert_eq!(hint, None, "{point:?}: the surface words its own advice");
    }
}

#[tokio::test]
async fn an_elicitation_nobody_can_answer_is_declined_and_says_why() {
    let (chain, _log) = chain(Vec::new(), BTreeMap::new());
    let request: servo_agent_plugin_sdk::ElicitationRequest =
        serde_json::from_value(serde_json::json!({
            "server": "docs", "request_id": "r1", "mode": "form", "message": "name?"
        }))
        .expect("a request");

    let outcome = chain.elicit(request).await;

    assert_eq!(outcome.action, "decline");
    assert_eq!(outcome.source, "policy");
    assert_eq!(outcome.reason.as_deref(), Some("no_owner"));
    assert!(outcome.content.is_none());
}

/// Ask `handlers` about a worktree with no session open.
async fn outside(handlers: &[Arc<Handler>], cap: Option<Duration>) -> HandlersRun {
    let registered: Vec<_> = handlers.iter().map(Handler::registered).collect();
    let timeouts = cap
        .map(|cap| ("hooks".to_owned(), cap))
        .into_iter()
        .collect();
    let redaction = crate::RedactionBoundary::new(Some(Arc::new(Redactor)), None);
    let payload = HookPayload::new(HookPoint::WorktreeRemove);
    run_handlers(
        &registered,
        &timeouts,
        payload,
        Path::new("/repo"),
        &redaction,
        None,
    )
    .await
}

#[tokio::test]
async fn handlers_outside_a_session_are_asked_until_one_blocks() {
    let point = HookPoint::WorktreeRemove;
    let elsewhere = Handler::new(HookPoint::WorktreeCreate, "command#0", Reply::Raise);
    let raises = Handler::new(point, "command#1", Reply::Raise);
    let panics = Handler::new(point, "command#2", Reply::Panic);
    let blocks = Handler::new(
        point,
        "command#3",
        Reply::Outcome(HookOutcome::Block {
            reason: "it holds a secret".to_owned(),
        }),
    );
    let last = Handler::new(point, "command#4", Reply::Outcome(HookOutcome::Continue));

    let all = [&elsewhere, &raises, &panics, &blocks, &last].map(Arc::clone);
    let run = outside(&all, None).await;

    let reason = run.verdict.reason().expect("blocked");
    assert!(!reason.contains("secret"), "{reason}");
    assert!(matches!(&run.verdict, Verdict::Block { plugin, .. } if plugin == "command#3"));
    let failed: Vec<&str> = run
        .faults
        .iter()
        .map(|fault| fault.handler.as_str())
        .collect();
    assert_eq!(failed, ["command#1", "command#2"]);
    assert_eq!((elsewhere.asked(), last.asked()), (0, 0));
    let payloads = blocks.payloads.lock().unwrap();
    assert_eq!(payloads[0].cwd.as_deref(), Some("/repo"));
    assert_eq!(payloads[0].session_id, None);
}

#[tokio::test(start_paused = true)]
async fn a_handler_outside_a_session_that_takes_too_long_or_answers_wrong_blocks_nothing() {
    let point = HookPoint::WorktreeRemove;
    let slow = Handler::new(point, "http#0", Reply::Sleep(Duration::from_secs(60)))
        .with_timeout(Duration::from_secs(30));
    let allows = Handler::new(
        point,
        "command#1",
        Reply::Outcome(HookOutcome::Allow {
            reason: "fine".to_owned(),
        }),
    );

    let run = outside(&[slow, allows], Some(Duration::from_secs(2))).await;

    assert_eq!(run.verdict, Verdict::Continue);
    let said: Vec<&str> = run
        .faults
        .iter()
        .map(|fault| fault.message.as_str())
        .collect();
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(said[0].contains("within 2s"), "{said:?}");
    assert!(said[1].contains("is not an answer"), "{said:?}");
}

/// Tells the model something after the message it is offered.
struct Tells(&'static str);

#[async_trait]
impl UserMessageHook for Tells {
    async fn call(
        &self,
        input: UserMessageInput,
        _: &SessionCtx,
    ) -> PluginResult<UserMessageAnswer> {
        let patch = UserMessagePatch::new(input.input).with_context(Some(self.0.to_owned()));
        Ok(UserMessageAnswer::Continue { patch: Some(patch) })
    }
}

#[tokio::test]
async fn a_hook_has_the_model_read_something_after_a_message() {
    let hooks = [("early", " two are open "), ("late", "  ")];
    let hooks = hooks.map(|(plugin, text)| {
        (
            plugin,
            RegisteredHook::user_message(plugin, Arc::new(Tells(text))),
        )
    });
    let (chain, _) = chain_of(hooks.into(), BTreeMap::new());
    let input = UserMessageInput::new("fix it");
    let (edited, verdict, said) = chain.run_user_message_for_model(input, None).await;
    assert_eq!(edited.input, "fix it");
    assert!(matches!(verdict, Verdict::Continue), "{verdict:?}");
    let [text] = said.texts.as_slice() else {
        panic!("a blank one says nothing: {said:?}");
    };
    let framed = text.framed();
    assert!(
        framed.contains("two are open") && framed.contains("early"),
        "{framed}"
    );
}

/// What a plugin says or records before the first turn comes after the log's own opening.
#[tokio::test]
async fn a_plugin_records_what_it_did() {
    let (chain, log) = chain_of(Vec::new(), BTreeMap::new());
    let begins = Emitter::new(Arc::new(log.clone()));
    chain.begin_log_with(move || {
        begins.commit(CommittedPayload::Notice {
            kind: NoticeKind::Feedback,
            message: "opens".to_owned(),
            models: Vec::new(),
        });
    });
    let runner = chain.runner();
    let ctx = runner.plugin_ctx("watcher").expect("it has one");
    assert_eq!(ctx.plugin(), "watcher");
    ctx.record("merged", serde_json::json!({ "number": 312 }));
    let payloads = log.0.lock().unwrap().clone();
    let [opens, EventPayload::PluginEvent { plugin, kind, data }] = payloads.as_slice() else {
        panic!("{payloads:?}");
    };
    assert!(matches!(opens, EventPayload::Notice { .. }));
    assert_eq!((plugin.as_str(), kind.as_str()), ("watcher", "merged"));
    assert_eq!(data["number"], 312);
    drop(chain);
    assert!(runner.plugin_ctx("watcher").is_none(), "it is over");
    assert!(!runner.has_hooks_of("watcher"));
}
