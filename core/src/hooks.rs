//! Running the hooks a plugin registered, at the points the loop offers.
//!
//! The chain is the host's side of [`servo_agent_sdk::Hook`]: it decides the run
//! order, holds each hook to its timeout, and gives each hook a scratch copy of
//! the event, committed only when the hook answers. A hook that raises, panics,
//! runs too long, or gives an answer the point cannot honour follows its
//! [`FaultPolicy`](servo_agent_sdk::FaultPolicy): a fail-closed hook keeps
//! enforcement by stopping or denying where the point can, and otherwise stays
//! active, while a fail-open hook is turned off individually for the session.

use std::any::Any;
use std::collections::{BTreeMap, BTreeSet};
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::FutureExt;
use servo_agent_sdk::Hook;
use servo_agent_sdk::{
    BashCall, BashOutput, EndReason, EventPayload, FaultPolicy, HookEvent, HookOutcome, HookPoint,
    Message, ModelReply, ModelRequest, RegisteredHook, SessionId, SessionInfo, SessionState,
    TurnId,
};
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
    /// Which hooks and plugins are off after a fail-open fault. Shared by the
    /// chains a reload makes, so an off hook stays off for the whole session, and
    /// with the handles that ask about it.
    off: HookFaults,
}

/// Which hooks and plugins the session has turned off after a fault.
///
/// Cloned wherever it is read: the chain writes it, and a session's handles read it
/// to answer [`SessionHandle::hooks_active`](servo_agent_sdk::SessionHandle::hooks_active).
/// Locked only for the lookup and the insert, never across an await.
#[derive(Clone, Debug, Default)]
pub struct HookFaults(Arc<Mutex<FaultState>>);

#[derive(Debug, Default)]
struct FaultState {
    /// Plugins turned off as a whole, including by an explicit command.
    plugins: BTreeSet<String>,
    /// Individual fail-open hooks turned off while their plugin's other hooks,
    /// including gating ones, stay active.
    hooks: BTreeSet<HookKey>,
    /// Plugins that already named a fault in `plugin.error`, once each.
    reported: BTreeSet<String>,
}

/// A hook's identity across a reload: its plugin, point, and registration order
/// among that plugin's hooks at the point.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct HookKey {
    plugin: String,
    point: HookPoint,
    ordinal: usize,
}

impl HookFaults {
    /// Whether `plugin` is off as a whole or any fail-open hook of it is off.
    /// Answers `true` for a plugin whose hooks, including gating ones, all
    /// remain active.
    #[must_use]
    pub fn is_off(&self, plugin: &str) -> bool {
        let state = self.0.lock().expect("the disabled set is never poisoned");
        state.plugins.contains(plugin) || state.hooks.iter().any(|key| key.plugin == plugin)
    }

    #[cfg(test)]
    pub(crate) fn turn_off(&self, plugin: &str) {
        self.0
            .lock()
            .expect("the disabled set is never poisoned")
            .plugins
            .insert(plugin.to_owned());
    }

    fn is_hook_off(&self, key: &HookKey) -> bool {
        let state = self.0.lock().expect("the disabled set is never poisoned");
        state.plugins.contains(&key.plugin) || state.hooks.contains(key)
    }

    /// Record a hook fault, turning a fail-open hook off, and return whether this
    /// is the first fault from its plugin.
    fn note_fault(&self, key: &HookKey, fail_open: bool) -> bool {
        let mut state = self.0.lock().expect("the disabled set is never poisoned");
        if fail_open {
            state.hooks.insert(key.clone());
        }
        state.reported.insert(key.plugin.clone())
    }

    fn count(&self) -> usize {
        let state = self.0.lock().expect("the disabled set is never poisoned");
        let mut plugins = state.plugins.clone();
        plugins.extend(state.hooks.iter().map(|key| key.plugin.clone()));
        plugins.len()
    }
}

#[derive(Clone)]
struct Entry {
    key: HookKey,
    plugin: String,
    policy: FaultPolicy,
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
    /// Each hook writes to a scratch copy of the event. Its changes are committed
    /// only when it returns an answer the point can honour; an error, panic,
    /// timeout, cancellation, or invalid answer drops the scratch copy. The first
    /// `stop` or `deny` ends the point, and its changes are committed first.
    ///
    /// A fault follows the hook's [`FaultPolicy`]: [`FaultPolicy::FailClosed`]
    /// keeps the hook active and, where the point can end the action, returns a
    /// stop or deny naming the fault; [`FaultPolicy::FailOpen`] turns that hook
    /// off and continues. Each plugin names its first fault in one `plugin.error`.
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
            if self.off.is_hook_off(&entry.key) {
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
            let mut staged = Staged::from_event(&event);
            let answer = tokio::select! {
                biased;
                () = cancelled(cancel) => {
                    // The turn is over, so what the point would have said no longer
                    // has a turn to say it for. The scratch copy is dropped.
                    hook_span.finish("cancelled", false, None);
                    return Verdict::Continue;
                }
                answer = tokio::time::timeout(
                    timeout,
                    // Built inside the guard: a hook written without `async_trait`
                    // can panic before it hands back a future, and that is a fault
                    // like any other rather than an unwind through the turn.
                    AssertUnwindSafe(async {
                        let mut staged_event = staged.as_event();
                        entry.hook.call(&mut staged_event, &ctx).await
                    })
                        .catch_unwind(),
                ) => answer,
            };
            let outcome = match answer {
                Ok(Ok(Ok(outcome))) => outcome,
                Ok(Ok(Err(error))) => {
                    let message = format!("the hook raised: {error}");
                    hook_span.finish("fault", true, Some(&message));
                    if let Some(verdict) = self.fault(entry, point, message) {
                        return verdict;
                    }
                    continue;
                }
                Ok(Err(panic)) => {
                    let message = format!("the hook panicked: {}", panic_message(&*panic));
                    hook_span.finish("fault", true, Some(&message));
                    if let Some(verdict) = self.fault(entry, point, message) {
                        return verdict;
                    }
                    continue;
                }
                Err(_) => {
                    let message =
                        format!("the hook did not answer within {}s", timeout.as_secs_f64());
                    hook_span.finish("fault", true, Some(&message));
                    if let Some(verdict) = self.fault(entry, point, message) {
                        return verdict;
                    }
                    continue;
                }
            };
            match outcome {
                HookOutcome::Continue => {
                    let change = staged.into_change();
                    commit(&mut event, change);
                    hook_span.finish("continue", false, None);
                }
                HookOutcome::Stop { reason } if can_stop(point) => {
                    let change = staged.into_change();
                    commit(&mut event, change);
                    hook_span.finish("stop", false, Some(&reason));
                    return Verdict::Stop {
                        plugin: entry.plugin.clone(),
                        reason,
                    };
                }
                HookOutcome::Deny { reason } if point == HookPoint::ToolBefore => {
                    let change = staged.into_change();
                    commit(&mut event, change);
                    hook_span.finish("deny", false, Some(&reason));
                    return Verdict::Deny {
                        plugin: entry.plugin.clone(),
                        reason,
                    };
                }
                // An answer the point cannot honour is a fault like an error or a
                // panic. The scratch copy is dropped, and the policy decides.
                other => {
                    let message = format!("{other:?} is not an answer at {point}");
                    hook_span.finish("fault", true, Some(&message));
                    if let Some(verdict) = self.fault(entry, point, message) {
                        return verdict;
                    }
                }
            }
        }
        Verdict::Continue
    }

    /// Apply one hook's fault policy and report the plugin's first fault.
    ///
    /// A fail-closed hook stays active and stops the turn or denies the call at
    /// the points that can carry that verdict. At other points the action has no
    /// verdict to stop it, so the hook stays active and the scratch copy is
    /// dropped. A fail-open hook is turned off and the point goes on.
    fn fault(&self, entry: &Entry, point: HookPoint, message: String) -> Option<Verdict> {
        let fail_open = entry.policy == FaultPolicy::FailOpen;
        if self.off.note_fault(&entry.key, fail_open) {
            self.emitter.commit(EventPayload::PluginError {
                plugin: entry.plugin.clone(),
                point,
                message: message.clone(),
            });
        }
        if !fail_open {
            if can_stop(point) {
                return Some(Verdict::Stop {
                    plugin: entry.plugin.clone(),
                    reason: format!("the hook faulted: {message}"),
                });
            }
            if point == HookPoint::ToolBefore {
                return Some(Verdict::Deny {
                    plugin: entry.plugin.clone(),
                    reason: format!("the hook faulted: {message}"),
                });
            }
        }
        None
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
    let mut ordinals: BTreeMap<(String, HookPoint), usize> = BTreeMap::new();
    for registered in registered {
        let plugin = registered.plugin().to_owned();
        let point = registered.hook().point();
        let next = ordinals.entry((plugin.clone(), point)).or_default();
        let ordinal = *next;
        *next += 1;
        points.entry(point).or_default().push(Entry {
            key: HookKey {
                plugin: plugin.clone(),
                point,
                ordinal,
            },
            plugin,
            policy: registered.hook().fault_policy(),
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

/// A hook's private copy of the event. Mutable payloads are cloned; read-only
/// fields stay borrowed, so a transcript is not copied for every hook.
enum Staged<'a> {
    SessionStart {
        session: &'a SessionInfo,
    },
    SessionEnd {
        session: &'a SessionInfo,
        reason: EndReason,
    },
    TurnStart {
        turn: &'a TurnId,
        messages: &'a [Message],
    },
    UserMessage(String),
    ModelRequest(ModelRequest),
    ModelResponse {
        reply: &'a ModelReply,
    },
    ToolBefore(BashCall),
    ToolAfter(BashOutput),
}

/// What a successful hook changed in its scratch copy.
enum Change {
    None,
    UserMessage(String),
    ModelRequest(ModelRequest),
    ToolBefore(BashCall),
    ToolAfter(BashOutput),
}

impl<'a> Staged<'a> {
    fn from_event(event: &'a HookEvent<'_>) -> Self {
        match event {
            HookEvent::SessionStart { session } => Self::SessionStart { session },
            HookEvent::SessionEnd { session, reason } => Self::SessionEnd {
                session,
                reason: *reason,
            },
            HookEvent::TurnStart { turn, messages } => Self::TurnStart { turn, messages },
            HookEvent::UserMessage { input } => Self::UserMessage((**input).clone()),
            HookEvent::ModelRequest { request } => Self::ModelRequest((**request).clone()),
            HookEvent::ModelResponse { reply } => Self::ModelResponse { reply },
            HookEvent::ToolBefore { call } => Self::ToolBefore((**call).clone()),
            HookEvent::ToolAfter { output } => Self::ToolAfter((**output).clone()),
            _ => unreachable!("the host offers only the points HookEvent documents"),
        }
    }

    fn as_event(&mut self) -> HookEvent<'_> {
        match self {
            Self::SessionStart { session } => HookEvent::SessionStart { session },
            Self::SessionEnd { session, reason } => HookEvent::SessionEnd {
                session,
                reason: *reason,
            },
            Self::TurnStart { turn, messages } => HookEvent::TurnStart { turn, messages },
            Self::UserMessage(input) => HookEvent::UserMessage { input },
            Self::ModelRequest(request) => HookEvent::ModelRequest { request },
            Self::ModelResponse { reply } => HookEvent::ModelResponse { reply },
            Self::ToolBefore(call) => HookEvent::ToolBefore { call },
            Self::ToolAfter(output) => HookEvent::ToolAfter { output },
        }
    }

    fn into_change(self) -> Change {
        match self {
            Self::UserMessage(input) => Change::UserMessage(input),
            Self::ModelRequest(request) => Change::ModelRequest(request),
            Self::ToolBefore(call) => Change::ToolBefore(call),
            Self::ToolAfter(output) => Change::ToolAfter(output),
            Self::SessionStart { .. }
            | Self::SessionEnd { .. }
            | Self::TurnStart { .. }
            | Self::ModelResponse { .. } => Change::None,
        }
    }
}

fn commit(event: &mut HookEvent<'_>, change: Change) {
    match change {
        Change::None => {}
        Change::UserMessage(value) => {
            if let HookEvent::UserMessage { input } = event {
                **input = value;
            }
        }
        Change::ModelRequest(value) => {
            if let HookEvent::ModelRequest { request } = event {
                **request = value;
            }
        }
        Change::ToolBefore(value) => {
            if let HookEvent::ToolBefore { call } = event {
                **call = value;
            }
        }
        Change::ToolAfter(value) => {
            if let HookEvent::ToolAfter { output } = event {
                **output = value;
            }
        }
    }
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
        chain_of(
            hooks
                .into_iter()
                .map(|(plugin, probe)| (plugin, probe as Arc<dyn Hook>))
                .collect(),
            timeouts,
        )
    }

    fn chain_of(
        hooks: Vec<(&str, Arc<dyn Hook>)>,
        timeouts: BTreeMap<String, Duration>,
    ) -> (HookChain, Log) {
        let log = Log::default();
        let registered: Vec<RegisteredHook> = hooks
            .into_iter()
            .map(|(plugin, hook)| RegisteredHook::new(plugin, hook))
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

    fn bash_output(text: &str) -> BashOutput {
        BashOutput {
            call_id: CallId::from("call_1"),
            exit_code: Some(0),
            signal: None,
            timed_out: false,
            interrupted: false,
            duration_ms: 1,
            text: text.to_owned(),
            truncated: false,
            output_path: None,
            output_bytes: text.len() as u64,
            output_lines: 1,
            binary: false,
        }
    }

    fn model_request() -> ModelRequest {
        ModelRequest {
            system_prompt: "prompt".to_owned(),
            messages: Vec::new(),
            tools: Vec::new(),
            params: Default::default(),
            reasoning_effort: None,
            cache_markers: false,
            media: Default::default(),
        }
    }

    async fn at(chain: &HookChain, point: HookPoint) -> Verdict {
        match point {
            HookPoint::TurnStart => {
                let turn = TurnId::from("turn_1");
                let messages = Vec::new();
                chain
                    .run(
                        HookEvent::TurnStart {
                            turn: &turn,
                            messages: &messages,
                        },
                        None,
                    )
                    .await
            }
            HookPoint::UserMessage => {
                let mut input = "before".to_owned();
                chain
                    .run(HookEvent::UserMessage { input: &mut input }, None)
                    .await
            }
            HookPoint::ModelRequest => {
                let mut request = model_request();
                chain
                    .run(
                        HookEvent::ModelRequest {
                            request: &mut request,
                        },
                        None,
                    )
                    .await
            }
            HookPoint::ToolBefore => {
                let mut call = bash_call("ls");
                chain
                    .run(HookEvent::ToolBefore { call: &mut call }, None)
                    .await
            }
            other => panic!("no sample event for {other}"),
        }
    }

    /// Wraps a hook with an explicit policy, for testing an override.
    struct ForcedPolicy<H> {
        inner: Arc<H>,
        policy: FaultPolicy,
    }

    #[async_trait]
    impl<H: Hook> Hook for ForcedPolicy<H> {
        fn point(&self) -> HookPoint {
            self.inner.point()
        }

        fn priority(&self) -> i32 {
            self.inner.priority()
        }

        fn fault_policy(&self) -> FaultPolicy {
            self.policy
        }

        async fn call(
            &self,
            event: &mut HookEvent<'_>,
            ctx: &SessionCtx,
        ) -> PluginResult<HookOutcome> {
            self.inner.call(event, ctx).await
        }
    }

    fn forced<H: Hook>(inner: Arc<H>, policy: FaultPolicy) -> Arc<dyn Hook> {
        Arc::new(ForcedPolicy { inner, policy })
    }

    enum EditAnswer {
        Continue,
        Stop,
        Deny,
        Raise,
        Panic,
        Invalid,
        Sleep(Duration),
        RaiseThenContinue,
    }

    /// Writes to the event before answering in the configured way.
    struct Edit {
        point: HookPoint,
        priority: i32,
        value: &'static str,
        answer: EditAnswer,
        asked: Arc<AtomicU32>,
    }

    impl Edit {
        fn new(
            point: HookPoint,
            priority: i32,
            value: &'static str,
            answer: EditAnswer,
        ) -> Arc<Self> {
            Arc::new(Self {
                point,
                priority,
                value,
                answer,
                asked: Arc::new(AtomicU32::new(0)),
            })
        }

        fn asked(&self) -> u32 {
            self.asked.load(Ordering::Relaxed)
        }
    }

    #[async_trait]
    impl Hook for Edit {
        fn point(&self) -> HookPoint {
            self.point
        }

        fn priority(&self) -> i32 {
            self.priority
        }

        async fn call(
            &self,
            event: &mut HookEvent<'_>,
            _: &SessionCtx,
        ) -> PluginResult<HookOutcome> {
            let call = self.asked.fetch_add(1, Ordering::Relaxed);
            match event {
                HookEvent::UserMessage { input } => **input = self.value.to_owned(),
                HookEvent::ModelRequest { request } => {
                    request.system_prompt = self.value.to_owned();
                }
                HookEvent::ToolBefore { call } => call.args.command = self.value.to_owned(),
                HookEvent::ToolAfter { output } => output.set_text(self.value),
                _ => {}
            }
            match &self.answer {
                EditAnswer::Continue => Ok(HookOutcome::Continue),
                EditAnswer::Stop => Ok(HookOutcome::Stop {
                    reason: "edited stop".to_owned(),
                }),
                EditAnswer::Deny => Ok(HookOutcome::Deny {
                    reason: "edited deny".to_owned(),
                }),
                EditAnswer::Raise => Err(Error::Other("the editor raised on purpose".to_owned())),
                EditAnswer::Panic => panic!("the editor panicked on purpose"),
                EditAnswer::Invalid => Ok(HookOutcome::Deny {
                    reason: "wrong point".to_owned(),
                }),
                EditAnswer::Sleep(duration) => {
                    tokio::time::sleep(*duration).await;
                    Ok(HookOutcome::Continue)
                }
                EditAnswer::RaiseThenContinue if call == 0 => {
                    Err(Error::Other("the editor raised once".to_owned()))
                }
                EditAnswer::RaiseThenContinue => Ok(HookOutcome::Continue),
            }
        }
    }

    /// Appends to the user message a hook is offered.
    struct Append {
        suffix: &'static str,
    }

    #[async_trait]
    impl Hook for Append {
        fn point(&self) -> HookPoint {
            HookPoint::UserMessage
        }

        fn priority(&self) -> i32 {
            1
        }

        async fn call(
            &self,
            event: &mut HookEvent<'_>,
            _: &SessionCtx,
        ) -> PluginResult<HookOutcome> {
            if let HookEvent::UserMessage { input } = event {
                input.push_str(self.suffix);
            }
            Ok(HookOutcome::Continue)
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
                        Verdict::Stop { plugin, reason } => {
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
            let Verdict::Stop { plugin, reason } = verdict else {
                panic!("expected a stop, got {verdict:?}");
            };
            assert_eq!(plugin, "guarded");
            assert!(reason.contains("panicked on purpose"), "{reason}");
        }
        assert_eq!(broken.asked(), 2);
        assert_eq!(log.faults().len(), 1);
    }

    #[tokio::test]
    async fn an_unhonourable_answer_from_a_guard_fails_closed() {
        let confused = Probe::new(
            HookPoint::UserMessage,
            0,
            Answer::Outcome(HookOutcome::Deny {
                reason: "wrong point".to_owned(),
            }),
        );
        let (chain, log) = chain(vec![("confused", Arc::clone(&confused))], BTreeMap::new());

        let verdict = at(&chain, HookPoint::UserMessage).await;
        let Verdict::Stop { plugin, reason } = verdict else {
            panic!("expected a stop, got {verdict:?}");
        };
        assert_eq!(plugin, "confused");
        assert!(reason.contains("is not an answer"), "{reason}");
        let faults = log.faults();
        assert_eq!(faults.len(), 1);
        assert_eq!(faults[0].0, "confused");
        assert_eq!(faults[0].1, HookPoint::UserMessage);
        assert!(
            faults[0].2.contains("is not an answer"),
            "{:?}",
            faults[0].2
        );

        let _ = at(&chain, HookPoint::UserMessage).await;
        assert_eq!(
            confused.asked(),
            2,
            "a guard that faulted is still the guard"
        );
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
            let Verdict::Stop { plugin, reason } = verdict else {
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
        let observer = Probe::new(HookPoint::UserMessage, 0, Answer::Raise);
        let gate = Probe::new(
            HookPoint::UserMessage,
            1,
            Answer::Outcome(HookOutcome::Continue),
        );
        let (mut chain, log) = chain_of(
            vec![
                ("both", forced(Arc::clone(&observer), FaultPolicy::FailOpen)),
                ("both", Arc::clone(&gate) as Arc<dyn Hook>),
            ],
            BTreeMap::new(),
        );
        let shared = HookFaults::default();
        chain.share_faults(&shared);
        assert!(!shared.is_off("both"), "nothing has faulted yet");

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

    #[tokio::test]
    async fn one_fault_names_a_plugin_once_even_with_several_failing_hooks() {
        let first = Probe::new(HookPoint::UserMessage, 0, Answer::Raise);
        let second = Probe::new(HookPoint::UserMessage, 1, Answer::Panic);
        let (chain, log) = chain_of(
            vec![
                ("many", forced(Arc::clone(&first), FaultPolicy::FailOpen)),
                ("many", forced(Arc::clone(&second), FaultPolicy::FailOpen)),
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
            vec![("editor", editor), ("append", append as Arc<dyn Hook>)],
            BTreeMap::new(),
        );
        let mut input = "before".to_owned();
        assert_eq!(
            chain
                .run(HookEvent::UserMessage { input: &mut input }, None)
                .await,
            Verdict::Continue
        );
        assert_eq!(input, "first-second");
        assert!(log.faults().is_empty());

        let stopper = Edit::new(HookPoint::UserMessage, 0, "stopped", EditAnswer::Stop);
        let (chain, log) = chain_of(vec![("editor", stopper)], BTreeMap::new());
        let mut input = "before".to_owned();
        assert_eq!(
            chain
                .run(HookEvent::UserMessage { input: &mut input }, None)
                .await,
            Verdict::Stop {
                plugin: "editor".to_owned(),
                reason: "edited stop".to_owned(),
            }
        );
        assert_eq!(input, "stopped");
        assert!(log.faults().is_empty());

        let denier = Edit::new(HookPoint::ToolBefore, 0, "denied-command", EditAnswer::Deny);
        let (chain, log) = chain_of(vec![("editor", denier)], BTreeMap::new());
        let mut call = bash_call("ls");
        assert_eq!(
            chain
                .run(HookEvent::ToolBefore { call: &mut call }, None)
                .await,
            Verdict::Deny {
                plugin: "editor".to_owned(),
                reason: "edited deny".to_owned(),
            }
        );
        assert_eq!(call.args.command, "denied-command");
        assert!(log.faults().is_empty());
    }

    /// Every way a hook can fail leaves the event as it was before that hook.
    #[tokio::test]
    async fn a_fault_discards_the_changes_made_before_it() {
        let cases = [
            ("raised", EditAnswer::Raise),
            ("panicked", EditAnswer::Panic),
            ("invalid", EditAnswer::Invalid),
        ];
        for (name, answer) in cases {
            let editor = Edit::new(HookPoint::UserMessage, 0, "partial", answer);
            let (chain, log) = chain_of(vec![("editor", editor)], BTreeMap::new());
            let mut input = "before".to_owned();
            let verdict = chain
                .run(HookEvent::UserMessage { input: &mut input }, None)
                .await;
            let Verdict::Stop { plugin, reason } = verdict else {
                panic!("{name}: expected a stop, got {verdict:?}");
            };
            assert_eq!(plugin, "editor", "{name}");
            assert!(reason.contains("the hook faulted"), "{name}: {reason}");
            assert_eq!(input, "before", "{name}: partial change survived");
            assert_eq!(log.faults().len(), 1, "{name}");
        }

        let timed = Edit::new(
            HookPoint::UserMessage,
            0,
            "partial",
            EditAnswer::Sleep(Duration::from_secs(30)),
        );
        let (chain, log) = chain_of(
            vec![("editor", timed)],
            BTreeMap::from([("editor".to_owned(), Duration::from_millis(10))]),
        );
        let mut input = "before".to_owned();
        let verdict = chain
            .run(HookEvent::UserMessage { input: &mut input }, None)
            .await;
        assert!(matches!(verdict, Verdict::Stop { .. }), "{verdict:?}");
        assert_eq!(input, "before");
        assert_eq!(log.faults().len(), 1);

        // A fail-open gating hook is allowed to fail, but its change still
        // belongs to the attempt that faulted.
        let editor = Edit::new(HookPoint::UserMessage, 0, "partial", EditAnswer::Raise);
        let (chain, log) = chain_of(
            vec![("editor", forced(Arc::clone(&editor), FaultPolicy::FailOpen))],
            BTreeMap::new(),
        );
        let mut input = "before".to_owned();
        assert_eq!(
            chain
                .run(HookEvent::UserMessage { input: &mut input }, None)
                .await,
            Verdict::Continue
        );
        assert_eq!(input, "before");
        assert_eq!(editor.asked(), 1);
        assert_eq!(log.faults().len(), 1);

        let observer = Edit::new(HookPoint::ToolAfter, 0, "partial", EditAnswer::Invalid);
        let (chain, log) = chain_of(vec![("observer", observer)], BTreeMap::new());
        let mut output = bash_output("kept");
        assert_eq!(
            chain
                .run(
                    HookEvent::ToolAfter {
                        output: &mut output
                    },
                    None
                )
                .await,
            Verdict::Continue
        );
        assert_eq!(output.text, "kept");
        assert_eq!(log.faults().len(), 1);
    }

    /// A fail-closed hook at an observer point has no verdict to give, so it
    /// continues and stays registered for the next invocation.
    #[tokio::test]
    async fn a_fail_closed_redactor_survives_a_fault_and_applies_later() {
        let redactor = Edit::new(
            HookPoint::ToolAfter,
            0,
            "redacted",
            EditAnswer::RaiseThenContinue,
        );
        let observer = Probe::new(
            HookPoint::ToolAfter,
            1,
            Answer::Outcome(HookOutcome::Continue),
        );
        let (mut chain, log) = chain_of(
            vec![
                (
                    "redactor",
                    forced(Arc::clone(&redactor), FaultPolicy::FailClosed),
                ),
                ("observer", Arc::clone(&observer) as Arc<dyn Hook>),
            ],
            BTreeMap::new(),
        );
        let shared = HookFaults::default();
        chain.share_faults(&shared);

        let mut output = bash_output("secret");
        assert_eq!(
            chain
                .run(
                    HookEvent::ToolAfter {
                        output: &mut output
                    },
                    None
                )
                .await,
            Verdict::Continue
        );
        assert_eq!(output.text, "secret", "the failed redactor changed nothing");
        assert_eq!((redactor.asked(), observer.asked()), (1, 1));
        assert!(!shared.is_off("redactor"));
        assert_eq!(log.faults().len(), 1);

        let mut output = bash_output("secret");
        assert_eq!(
            chain
                .run(
                    HookEvent::ToolAfter {
                        output: &mut output
                    },
                    None
                )
                .await,
            Verdict::Continue
        );
        assert_eq!(output.text, "redacted");
        assert_eq!((redactor.asked(), observer.asked()), (2, 2));
        assert_eq!(log.faults().len(), 1, "the plugin already named its fault");
    }

    #[tokio::test]
    async fn a_fail_open_hook_stays_off_across_a_reload() {
        let observer = Probe::new(HookPoint::UserMessage, 0, Answer::Raise);
        let registered = vec![RegisteredHook::new(
            "flaky",
            forced(Arc::clone(&observer), FaultPolicy::FailOpen),
        )];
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
            vec![("slow", Arc::clone(&editor) as Arc<dyn Hook>)],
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

        let mut call = bash_call("ls");
        let verdict = tokio::time::timeout(
            Duration::from_secs(2),
            chain.run(HookEvent::ToolBefore { call: &mut call }, Some(&cancel)),
        )
        .await
        .expect("the cancellation ends the point");
        assert_eq!(verdict, Verdict::Continue);
        assert_eq!(editor.asked(), 1);
        assert_eq!(call.args.command, "ls", "the partial change was dropped");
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
