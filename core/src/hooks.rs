//! Running the hooks a plugin registered, at the points the loop offers.
//!
//! The chain is the host's side of [`servo_agent_sdk::Hook`]: it decides the run
//! order, holds each plugin to its timeout, and turns a hook that raises, panics,
//! or runs too long into a plugin that is off for the rest of the session. The
//! loop never learns that a plugin faulted. It reads the verdict, and a point that
//! nobody ended is [`Verdict::Continue`].

use std::any::Any;
use std::collections::{BTreeMap, BTreeSet};
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::FutureExt;
use servo_agent_sdk::{EventPayload, HookPoint, SessionId};
use servo_agent_sdk::{Hook, HookEvent, HookOutcome, RegisteredHook, SessionState};
use tokio_util::sync::CancellationToken;

use crate::events::Emitter;

/// How long a hook may run before the chain gives up on it.
///
/// A hook runs in the turn's own task, so a hook that never returns is a turn that
/// never returns. Five seconds is long enough for a hook that reads a file and
/// short enough that a person sees a pause rather than a hang.
pub const DEFAULT_HOOK_TIMEOUT: Duration = Duration::from_secs(5);

/// One plugin's answer at one point, with the plugin that gave it.
///
/// The loop needs the name: a refused call records who refused it, and a stopped
/// turn records who stopped it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Nobody ended anything. Every hook that ran let the loop go on, and whatever
    /// they changed is in the event.
    Continue,
    /// A plugin ended the turn or the session.
    Stop { plugin: String, reason: String },
    /// A plugin refused the call, so the command does not run.
    Deny { plugin: String, reason: String },
}

impl Verdict {
    /// Whether the point ended the turn.
    #[must_use]
    pub fn is_stop(&self) -> bool {
        matches!(self, Self::Stop { .. })
    }
}

/// The hooks of one session, in run order.
pub struct HookChain {
    /// Each point's hooks, ascending priority then by plugin id. A point with no
    /// hooks is absent rather than empty, which is what makes a chain with no
    /// plugins cost nothing.
    points: BTreeMap<HookPoint, Vec<Entry>>,
    timeouts: BTreeMap<String, Duration>,
    /// The session's plugin state, and the source of the context each hook is
    /// handed: the chain tags a context with the plugin that registered it, which
    /// is what keeps one plugin's state out of another's reach.
    state: SessionState,
    session: SessionId,
    cwd: PathBuf,
    emitter: Emitter,
    /// The plugins whose hooks are off, because one of them faulted. Shared by the
    /// chains a reload makes, so a fault stays one for the whole session, and with
    /// the handles that ask about it.
    off: HookFaults,
}

/// Which plugins' hooks the session has turned off, because one of them faulted.
///
/// Cloned wherever it is read: the chain writes it, and a session's handles read it
/// to answer [`SessionHandle::hooks_active`](servo_agent_sdk::SessionHandle::hooks_active).
/// Locked only for the lookup and the insert, never across an await.
#[derive(Clone, Debug, Default)]
pub struct HookFaults(Arc<Mutex<BTreeSet<String>>>);

impl HookFaults {
    /// Whether `plugin`'s hooks are off.
    #[must_use]
    pub fn is_off(&self, plugin: &str) -> bool {
        self.0
            .lock()
            .expect("the disabled set is never poisoned")
            .contains(plugin)
    }

    pub(crate) fn turn_off(&self, plugin: &str) {
        self.0
            .lock()
            .expect("the disabled set is never poisoned")
            .insert(plugin.to_owned());
    }

    fn count(&self) -> usize {
        self.0.lock().map_or(0, |off| off.len())
    }
}

#[derive(Clone)]
struct Entry {
    plugin: String,
    hook: Arc<dyn Hook>,
}

impl HookChain {
    /// Order the registered hooks and bind them to the session they run in.
    ///
    /// `timeouts` is keyed by plugin id; a plugin it does not name gets
    /// [`DEFAULT_HOOK_TIMEOUT`].
    #[must_use]
    pub fn new(
        registered: &[RegisteredHook],
        timeouts: &BTreeMap<String, Duration>,
        session: SessionId,
        cwd: PathBuf,
        emitter: Emitter,
    ) -> Self {
        let state = SessionState::new();
        // A plugin's warning is the session's: it goes through the same emitter, so
        // it is in the log and on the surface like any other.
        let warnings = emitter.clone();
        state.set_warner(Arc::new(move |plugin: &str, message: &str| {
            warnings.commit(EventPayload::Warning {
                code: plugin.to_owned(),
                message: message.to_owned(),
            });
        }));
        Self {
            points: ordered(registered),
            timeouts: timeouts.clone(),
            state,
            session,
            cwd,
            emitter,
            off: HookFaults::default(),
        }
    }

    /// Swap in a reload's hooks, keeping what the session has built up with its
    /// plugins: each one's state, and which are off for having faulted.
    ///
    /// Hands back the hooks of the plugins the reload removed, which are still
    /// owed their `session.end`, and of the ones it added, which are owed their
    /// `session.start`.
    pub fn replace(
        &mut self,
        registered: &[RegisteredHook],
        timeouts: &BTreeMap<String, Duration>,
    ) -> (Self, Self) {
        let next = self.sharing(ordered(registered), timeouts.clone());
        let previous = std::mem::replace(self, next);
        (previous.without(self), self.without(&previous))
    }

    /// The hooks of the plugins that have none in `other`.
    fn without(&self, other: &Self) -> Self {
        let theirs: BTreeSet<&str> = other
            .points
            .values()
            .flatten()
            .map(|entry| entry.plugin.as_str())
            .collect();
        let points = self
            .points
            .iter()
            .map(|(point, entries)| {
                let ours = entries
                    .iter()
                    .filter(|entry| !theirs.contains(entry.plugin.as_str()))
                    .cloned()
                    .collect();
                (*point, ours)
            })
            .collect();
        self.sharing(points, self.timeouts.clone())
    }

    /// A chain of `points` over this session's state.
    fn sharing(
        &self,
        points: BTreeMap<HookPoint, Vec<Entry>>,
        timeouts: BTreeMap<String, Duration>,
    ) -> Self {
        Self {
            points,
            timeouts,
            state: self.state.clone(),
            session: self.session.clone(),
            cwd: self.cwd.clone(),
            emitter: self.emitter.clone(),
            off: self.off.clone(),
        }
    }

    /// Hand every plugin's context the handle a command in this session gets.
    pub fn set_session_handle(&self, handle: Arc<dyn servo_agent_sdk::SessionHandle>) {
        self.state.set_session_handle(Some(handle));
    }

    /// Tell every plugin's context the window of the model the session asks now.
    pub fn set_context_window(&self, tokens: Option<u64>) {
        self.state.set_context_window(tokens);
    }

    /// Tell every plugin's context where the session's own directory is, so each
    /// can name the directory it keeps state in.
    pub fn set_session_dir(&self, dir: Option<PathBuf>) {
        self.state.set_session_dir(dir);
    }

    /// The faults this chain records, for a handle to read.
    #[must_use]
    pub fn faults(&self) -> HookFaults {
        self.off.clone()
    }

    /// Record faults in `shared` instead, so a handle built before the session
    /// reads what the session's chain writes. Called once, before any hook runs.
    pub fn share_faults(&mut self, shared: &HookFaults) {
        self.off = shared.clone();
    }

    /// Tell every plugin's context whether the session is closing for good.
    pub(crate) fn set_ending(&self, ending: bool) {
        self.state.set_ending(ending);
    }

    /// Tell every plugin's context how the session scrubs what it records.
    pub fn set_redaction(&self, boundary: &crate::RedactionBoundary) {
        let boundary = boundary.clone();
        self.state
            .set_redactor(Some(Arc::new(move |text: &str| boundary.redact_text(text))));
    }

    /// Tell every plugin's context the provider and model the session asks now.
    pub fn set_model(&self, provider: &str, model: &str) {
        self.state.set_model(Some(servo_agent_sdk::ModelRef {
            provider: provider.to_owned(),
            model: model.to_owned(),
        }));
    }

    /// The session's plugin state, so a test can ask what a hook left behind.
    #[cfg(test)]
    pub(crate) fn state(&self) -> &SessionState {
        &self.state
    }

    /// Whether no plugin has a hook at any point.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.points.values().all(Vec::is_empty)
    }

    /// Whether anything is registered at the point.
    ///
    /// A point nobody hooks costs nothing: the loop asks first, and only builds an
    /// event worth building — a transcript clone, a reply, an output — when the
    /// answer is yes.
    #[must_use]
    pub fn has(&self, point: HookPoint) -> bool {
        self.points
            .get(&point)
            .is_some_and(|entries| !entries.is_empty())
    }

    /// Ask every hook of the point the event names, in order.
    ///
    /// The first `stop` or `deny` ends the point: whatever runs after it was never
    /// meant to see a turn that is over. A hook that faults is reported once, in
    /// the log, and the point carries on as if that hook had said `continue`.
    ///
    /// `cancel` is the turn's token, where the caller has one. A hook runs in the
    /// turn's own task, so a hook that waits for something the session has stopped
    /// answering would hold the turn open until its timeout; the point gives up on
    /// it as soon as the turn is cancelled instead, and the caller's own
    /// cancellation check decides what the turn does next.
    pub async fn run(
        &self,
        mut event: HookEvent<'_>,
        cancel: Option<&CancellationToken>,
    ) -> Verdict {
        let point = event.point();
        let Some(entries) = self.points.get(&point) else {
            return Verdict::Continue;
        };
        for entry in entries {
            if self.is_off(&entry.plugin) {
                continue;
            }
            let ctx = self
                .state
                .ctx(&self.session, &self.cwd, entry.plugin.clone());
            let timeout = self
                .timeouts
                .get(&entry.plugin)
                .copied()
                .unwrap_or(DEFAULT_HOOK_TIMEOUT);
            let hook_span = self.emitter.start_hook_span(point, &entry.plugin);
            let answer = tokio::select! {
                biased;
                () = cancelled(cancel) => {
                    // The turn is over, so what the point would have said no longer
                    // has a turn to say it for.
                    hook_span.finish("cancelled", false, None);
                    return Verdict::Continue;
                }
                answer = tokio::time::timeout(
                    timeout,
                    // Built inside the guard: a hook written without `async_trait`
                    // can panic before it hands back a future, and that is a fault
                    // like any other rather than an unwind through the turn.
                    AssertUnwindSafe(async { entry.hook.call(&mut event, &ctx).await })
                        .catch_unwind(),
                ) => answer,
            };
            let outcome = match answer {
                Ok(Ok(Ok(outcome))) => outcome,
                Ok(Ok(Err(error))) => {
                    let message = format!("the hook raised: {error}");
                    hook_span.finish("fault", true, Some(&message));
                    self.fault(&entry.plugin, point, message);
                    continue;
                }
                Ok(Err(panic)) => {
                    let message = format!("the hook panicked: {}", panic_message(&*panic));
                    hook_span.finish("fault", true, Some(&message));
                    self.fault(&entry.plugin, point, message);
                    continue;
                }
                Err(_) => {
                    let message =
                        format!("the hook did not answer within {}s", timeout.as_secs_f64());
                    hook_span.finish("fault", true, Some(&message));
                    self.fault(&entry.plugin, point, message);
                    continue;
                }
            };
            match outcome {
                HookOutcome::Continue => hook_span.finish("continue", false, None),
                HookOutcome::Stop { reason } if can_stop(point) => {
                    hook_span.finish("stop", false, Some(&reason));
                    return Verdict::Stop {
                        plugin: entry.plugin.clone(),
                        reason,
                    };
                }
                HookOutcome::Deny { reason } if point == HookPoint::ToolBefore => {
                    hook_span.finish("deny", false, Some(&reason));
                    return Verdict::Deny {
                        plugin: entry.plugin.clone(),
                        reason,
                    };
                }
                // An answer the point cannot honour is a plugin that does not know
                // the contract, which is the same problem as one that panicked:
                // neither can be trusted for the rest of the session.
                other => {
                    let message = format!("{other:?} is not an answer at {point}");
                    hook_span.finish("fault", true, Some(&message));
                    self.fault(&entry.plugin, point, message);
                }
            }
        }
        Verdict::Continue
    }

    fn is_off(&self, plugin: &str) -> bool {
        self.off.is_off(plugin)
    }

    /// Turn one plugin's hooks off and say so in the log.
    ///
    /// The next point skips it, so a plugin that faults once cannot fault again: a
    /// hook that hangs would otherwise hang every point of the session.
    fn fault(&self, plugin: &str, point: HookPoint, message: String) {
        self.off.turn_off(plugin);
        self.emitter.commit(EventPayload::PluginError {
            plugin: plugin.to_owned(),
            point,
            message,
        });
    }
}

impl std::fmt::Debug for HookChain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HookChain")
            .field("points", &self.points.keys().collect::<Vec<_>>())
            .field("off", &self.off.count())
            .finish_non_exhaustive()
    }
}

/// Each point's hooks in the order they run.
fn ordered(registered: &[RegisteredHook]) -> BTreeMap<HookPoint, Vec<Entry>> {
    let mut points: BTreeMap<HookPoint, Vec<Entry>> = BTreeMap::new();
    for registered in registered {
        points
            .entry(registered.hook().point())
            .or_default()
            .push(Entry {
                plugin: registered.plugin().to_owned(),
                hook: registered.hook(),
            });
    }
    for entries in points.values_mut() {
        // The sort is stable, so registration order breaks a full tie: a
        // plugin that registers two hooks at one priority runs them in the
        // order it wrote them.
        entries.sort_by(|left, right| {
            left.hook
                .priority()
                .cmp(&right.hook.priority())
                .then_with(|| left.plugin.cmp(&right.plugin))
        });
    }
    points
}

/// Whether a point in the loop can end its turn.
///
/// A turn has nothing to stop before it starts and nothing to stop once the reply
/// is committed. What a plugin can end is the start of a turn, the input it
/// carries, and the request it is about to send.
fn can_stop(point: HookPoint) -> bool {
    matches!(
        point,
        HookPoint::TurnStart | HookPoint::UserMessage | HookPoint::ModelRequest
    )
}

/// Waits for the turn to be cancelled, or for a caller that has no token.
async fn cancelled(cancel: Option<&CancellationToken>) {
    match cancel {
        Some(cancel) => cancel.cancelled().await,
        None => std::future::pending::<()>().await,
    }
}

fn panic_message(panic: &(dyn Any + Send)) -> String {
    if let Some(text) = panic.downcast_ref::<&str>() {
        (*text).to_owned()
    } else if let Some(text) = panic.downcast_ref::<String>() {
        text.clone()
    } else {
        "a panic that carries no message".to_owned()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use async_trait::async_trait;
    use servo_agent_sdk::{BashArgs, CallId, Event, SessionId};
    use servo_agent_sdk::{BashCall, Error, Result as PluginResult};

    use super::*;
    use crate::events::EventSink;
    use servo_agent_sdk::SessionCtx;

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
        asked: Arc<AtomicU32>,
        seen: Arc<Mutex<Vec<String>>>,
    }

    enum Answer {
        Outcome(HookOutcome),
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
                asked: Arc::new(AtomicU32::new(0)),
                seen: Arc::new(Mutex::new(Vec::new())),
            })
        }

        fn asked(&self) -> u32 {
            self.asked.load(Ordering::Relaxed)
        }
    }

    #[async_trait]
    impl Hook for Probe {
        fn point(&self) -> HookPoint {
            self.point
        }

        fn priority(&self) -> i32 {
            self.priority
        }

        async fn call(&self, _: &mut HookEvent<'_>, ctx: &SessionCtx) -> PluginResult<HookOutcome> {
            self.asked.fetch_add(1, Ordering::Relaxed);
            self.seen.lock().unwrap().push(ctx.plugin().to_owned());
            match &self.answer {
                Answer::Outcome(outcome) => Ok(outcome.clone()),
                Answer::Raise => Err(Error::Other("the probe raised on purpose".to_owned())),
                Answer::Panic => panic!("the probe panicked on purpose"),
                Answer::Sleep(how_long) => {
                    tokio::time::sleep(*how_long).await;
                    Ok(HookOutcome::Continue)
                }
            }
        }
    }

    fn chain(
        hooks: Vec<(&str, Arc<Probe>)>,
        timeouts: BTreeMap<String, Duration>,
    ) -> (HookChain, Log) {
        let log = Log::default();
        let registered: Vec<RegisteredHook> = hooks
            .into_iter()
            .map(|(plugin, probe)| RegisteredHook::new(plugin, probe))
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

    fn bash_call(command: &str) -> BashCall {
        BashCall {
            args: BashArgs {
                command: command.to_owned(),
                description: "a command".to_owned(),
                dir: None,
                timeout: None,
            },
            call_id: CallId::from("call_1"),
        }
    }

    #[tokio::test]
    async fn hooks_run_in_priority_order_then_by_plugin_id() {
        /// Says its own name when asked, into one list shared with the others.
        struct Recorder {
            point: HookPoint,
            priority: i32,
            order: Arc<Mutex<Vec<String>>>,
        }

        #[async_trait]
        impl Hook for Recorder {
            fn point(&self) -> HookPoint {
                self.point
            }

            fn priority(&self) -> i32 {
                self.priority
            }

            async fn call(
                &self,
                _: &mut HookEvent<'_>,
                ctx: &SessionCtx,
            ) -> PluginResult<HookOutcome> {
                self.order.lock().unwrap().push(ctx.plugin().to_owned());
                Ok(HookOutcome::Continue)
            }
        }

        let order = Arc::new(Mutex::new(Vec::new()));
        let recorder = |plugin: &str, priority: i32| {
            let hook = Arc::new(Recorder {
                point: HookPoint::UserMessage,
                priority,
                order: Arc::clone(&order),
            });
            RegisteredHook::new(plugin, hook)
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

        let mut input = "hi".to_owned();
        assert_eq!(
            chain
                .run(HookEvent::UserMessage { input: &mut input }, None)
                .await,
            Verdict::Continue
        );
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
            Answer::Outcome(HookOutcome::Stop {
                reason: "not now".to_owned(),
            }),
        );
        let after = Probe::new(
            HookPoint::UserMessage,
            1,
            Answer::Outcome(HookOutcome::Continue),
        );
        let (chain, log) = chain(
            vec![("stopper", stopper), ("after", Arc::clone(&after))],
            BTreeMap::new(),
        );

        let mut input = "hi".to_owned();
        assert_eq!(
            chain
                .run(HookEvent::UserMessage { input: &mut input }, None)
                .await,
            Verdict::Stop {
                plugin: "stopper".to_owned(),
                reason: "not now".to_owned(),
            }
        );
        assert_eq!(after.asked(), 0, "a hook after the stop does not run");
        assert_eq!(log.committed(), 0, "a stop is not a fault");
    }

    /// A hook runs in the turn's own task, so one that waits for something the
    /// session has stopped answering would hold the turn open until its timeout.
    /// A cancelled turn is observed while the hook is still running, and a hook cut
    /// short that way is not a plugin that faulted.
    #[tokio::test]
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

        let mut call = bash_call("ls");
        let verdict = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            chain.run(HookEvent::ToolBefore { call: &mut call }, Some(&cancel)),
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
            Answer::Outcome(HookOutcome::Deny {
                reason: "that deletes the repo".to_owned(),
            }),
        );
        let (chain, log) = chain(vec![("guard", guard)], BTreeMap::new());

        let mut call = bash_call("rm -rf /");
        assert_eq!(
            chain
                .run(HookEvent::ToolBefore { call: &mut call }, None)
                .await,
            Verdict::Deny {
                plugin: "guard".to_owned(),
                reason: "that deletes the repo".to_owned(),
            }
        );
        assert_eq!(log.committed(), 0, "a deny is not a fault");
    }

    #[tokio::test]
    async fn an_answer_the_point_cannot_honour_turns_the_plugin_off() {
        let confused = Probe::new(
            HookPoint::UserMessage,
            0,
            Answer::Outcome(HookOutcome::Deny {
                reason: "wrong point".to_owned(),
            }),
        );
        let (chain, log) = chain(vec![("confused", Arc::clone(&confused))], BTreeMap::new());

        let mut input = "hi".to_owned();
        assert_eq!(
            chain
                .run(HookEvent::UserMessage { input: &mut input }, None)
                .await,
            Verdict::Continue
        );
        let faults = log.faults();
        assert_eq!(faults.len(), 1);
        assert_eq!(faults[0].0, "confused");
        assert_eq!(faults[0].1, HookPoint::UserMessage);
        assert!(
            faults[0].2.contains("is not an answer"),
            "{:?}",
            faults[0].2
        );

        // Off for the rest of the session, at every point.
        let mut input = "again".to_owned();
        assert_eq!(
            chain
                .run(HookEvent::UserMessage { input: &mut input }, None)
                .await,
            Verdict::Continue
        );
        assert_eq!(confused.asked(), 1);
    }

    #[tokio::test]
    async fn a_panicking_hook_is_turned_off_and_the_point_goes_on() {
        let broken = Probe::new(HookPoint::UserMessage, 0, Answer::Panic);
        let fine = Probe::new(
            HookPoint::UserMessage,
            1,
            Answer::Outcome(HookOutcome::Continue),
        );
        let (chain, log) = chain(
            vec![("broken", broken), ("fine", Arc::clone(&fine))],
            BTreeMap::new(),
        );

        let mut input = "hi".to_owned();
        assert_eq!(
            chain
                .run(HookEvent::UserMessage { input: &mut input }, None)
                .await,
            Verdict::Continue
        );
        assert_eq!(fine.asked(), 1, "the point carries on after a panic");
        let faults = log.faults();
        assert_eq!(faults.len(), 1);
        assert_eq!(faults[0].0, "broken");
        assert!(faults[0].2.contains("panicked"), "{:?}", faults[0].2);
    }

    #[tokio::test]
    async fn a_hook_that_raises_is_turned_off() {
        let failing = Probe::new(HookPoint::UserMessage, 0, Answer::Raise);
        let (chain, log) = chain(vec![("failing", failing)], BTreeMap::new());

        let mut input = "hi".to_owned();
        assert_eq!(
            chain
                .run(HookEvent::UserMessage { input: &mut input }, None)
                .await,
            Verdict::Continue
        );
        let faults = log.faults();
        assert_eq!(faults.len(), 1);
        assert!(faults[0].2.contains("raised"), "{:?}", faults[0].2);
    }

    #[tokio::test]
    async fn a_fault_is_recorded_where_the_chain_was_told_to_share_it() {
        let failing = Probe::new(HookPoint::UserMessage, 0, Answer::Raise);
        let (mut chain, _) = chain(vec![("failing", failing)], BTreeMap::new());
        let shared = HookFaults::default();
        chain.share_faults(&shared);
        assert!(!shared.is_off("failing"), "nothing has faulted yet");

        let mut input = "hi".to_owned();
        chain
            .run(HookEvent::UserMessage { input: &mut input }, None)
            .await;

        assert!(shared.is_off("failing"));
        assert!(!shared.is_off("another"), "only the plugin that faulted");
        assert!(
            chain.faults().is_off("failing"),
            "the chain reads what it wrote"
        );
    }

    #[tokio::test]
    async fn a_slow_hook_times_out_and_is_turned_off() {
        let sleepy = Probe::new(
            HookPoint::UserMessage,
            0,
            Answer::Sleep(Duration::from_secs(30)),
        );
        let (chain, log) = chain(
            vec![("sleepy", sleepy)],
            BTreeMap::from([("sleepy".to_owned(), Duration::from_millis(10))]),
        );

        let mut input = "hi".to_owned();
        assert_eq!(
            chain
                .run(HookEvent::UserMessage { input: &mut input }, None)
                .await,
            Verdict::Continue
        );
        let faults = log.faults();
        assert_eq!(faults.len(), 1);
        assert!(faults[0].2.contains("did not answer"), "{:?}", faults[0].2);
    }

    #[tokio::test]
    async fn a_chain_with_no_hooks_answers_nothing() {
        let (chain, log) = chain(Vec::new(), BTreeMap::new());
        assert!(chain.is_empty());

        let mut input = "hi".to_owned();
        assert_eq!(
            chain
                .run(HookEvent::UserMessage { input: &mut input }, None)
                .await,
            Verdict::Continue
        );
        assert_eq!(log.committed(), 0);
    }

    #[tokio::test]
    async fn a_hook_asked_twice_sees_the_state_it_left() {
        struct Counter(Arc<AtomicU32>);

        #[async_trait]
        impl Hook for Counter {
            fn point(&self) -> HookPoint {
                HookPoint::UserMessage
            }

            async fn call(
                &self,
                _: &mut HookEvent<'_>,
                ctx: &SessionCtx,
            ) -> PluginResult<HookOutcome> {
                ctx.with_state(|count: &mut u32| *count += 1);
                self.0
                    .store(ctx.with_state(|count: &mut u32| *count), Ordering::Relaxed);
                Ok(HookOutcome::Continue)
            }
        }

        let seen = Arc::new(AtomicU32::new(0));
        let log = Log::default();
        let registered = vec![RegisteredHook::new(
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
            let mut input = "hi".to_owned();
            assert_eq!(
                chain
                    .run(HookEvent::UserMessage { input: &mut input }, None)
                    .await,
                Verdict::Continue
            );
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
                Probe::new(
                    HookPoint::TurnStart,
                    0,
                    Answer::Outcome(HookOutcome::Continue),
                ),
            )],
            BTreeMap::new(),
        );
        let printed = format!("{chain:?}");
        assert!(printed.contains("TurnStart"), "{printed}");
        assert!(printed.contains("off: 0"), "{printed}");
    }
}
