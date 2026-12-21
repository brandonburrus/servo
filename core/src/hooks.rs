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
mod tests;
