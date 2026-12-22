//! Running the hooks a plugin registered, at the points the loop offers.
//!
//! The chain is the host's side of [`servo_agent_sdk::Hook`]: it decides the run
//! order, holds each hook to its timeout, and gives each hook a scratch copy of
//! the event, committed only when the hook answers. A hook that raises, panics,
//! runs too long, or gives an answer the point cannot honour follows its
//! [`FaultPolicy`](servo_agent_sdk::FaultPolicy): a fail-closed hook keeps
//! enforcement by stopping or denying where the point can, and otherwise stays
//! active, while a fail-open hook is turned off individually for the session.

use servo_agent_sdk::host::SessionState;
use std::any::Any;
use std::collections::{BTreeMap, BTreeSet};
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::FutureExt;
use futures::future::BoxFuture;
use servo_agent_sdk::{
    CommittedPayload, FaultPolicy, HookPoint, ModelRequestAnswer, ModelRequestInput,
    ModelResponseAnswer, ModelResponseInput, RegisteredHook, SessionCtx, SessionEndAnswer,
    SessionEndInput, SessionId, SessionStartAnswer, SessionStartInput, ToolAfterAnswer,
    ToolAfterInput, ToolBeforeAnswer, ToolBeforeInput, TurnStartAnswer, TurnStartInput,
    UserMessageAnswer, UserMessageInput,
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
    /// Each point's hooks, ascending phase then by plugin id. A point with no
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
    hook: RegisteredHook,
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
            warnings.commit(CommittedPayload::Warning {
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

    /// Publish the session facts every plugin's context reads.
    pub fn set_view(&self, view: servo_agent_sdk::SessionView) {
        self.state.set_view(view);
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

    /// Ask every hook at [`HookPoint::SessionStart`], in order.
    pub async fn run_session_start(
        &self,
        input: SessionStartInput,
        cancel: Option<&CancellationToken>,
    ) -> Verdict {
        self.drive(
            HookPoint::SessionStart,
            input,
            cancel,
            |hook, input, ctx| {
                let hook = hook
                    .session_start_hook()
                    .expect("a SessionStart entry holds a SessionStart hook");
                Box::pin(async move { hook.call(input, &ctx).await })
            },
            |_, answer| match answer {
                SessionStartAnswer::Continue => Step::Continue,
                _ => Step::Continue,
            },
        )
        .await
        .1
    }

    /// Ask every hook at [`HookPoint::SessionEnd`], in order.
    pub async fn run_session_end(
        &self,
        input: SessionEndInput,
        cancel: Option<&CancellationToken>,
    ) -> Verdict {
        self.drive(
            HookPoint::SessionEnd,
            input,
            cancel,
            |hook, input, ctx| {
                let hook = hook
                    .session_end_hook()
                    .expect("a SessionEnd entry holds a SessionEnd hook");
                Box::pin(async move { hook.call(input, &ctx).await })
            },
            |_, answer| match answer {
                SessionEndAnswer::Continue => Step::Continue,
                _ => Step::Continue,
            },
        )
        .await
        .1
    }

    /// Ask every hook at [`HookPoint::TurnStart`], in order.
    pub async fn run_turn_start(
        &self,
        input: TurnStartInput,
        cancel: Option<&CancellationToken>,
    ) -> Verdict {
        self.drive(
            HookPoint::TurnStart,
            input,
            cancel,
            |hook, input, ctx| {
                let hook = hook
                    .turn_start_hook()
                    .expect("a TurnStart entry holds a TurnStart hook");
                Box::pin(async move { hook.call(input, &ctx).await })
            },
            |_, answer| match answer {
                TurnStartAnswer::Continue => Step::Continue,
                TurnStartAnswer::Stop { reason } => Step::Stop(reason),
                _ => Step::Continue,
            },
        )
        .await
        .1
    }

    /// Ask every hook at [`HookPoint::UserMessage`], in order.
    pub async fn run_user_message(
        &self,
        input: UserMessageInput,
        cancel: Option<&CancellationToken>,
    ) -> (UserMessageInput, Verdict) {
        self.drive(
            HookPoint::UserMessage,
            input,
            cancel,
            |hook, input, ctx| {
                let hook = hook
                    .user_message_hook()
                    .expect("a UserMessage entry holds a UserMessage hook");
                Box::pin(async move { hook.call(input, &ctx).await })
            },
            |input, answer| match answer {
                UserMessageAnswer::Continue { patch } => {
                    apply_user_patch(input, patch);
                    Step::Continue
                }
                UserMessageAnswer::Stop { reason, patch } => {
                    apply_user_patch(input, patch);
                    Step::Stop(reason)
                }
                _ => Step::Continue,
            },
        )
        .await
    }

    /// Ask every hook at [`HookPoint::ModelRequest`], in order.
    pub async fn run_model_request(
        &self,
        input: ModelRequestInput,
        cancel: Option<&CancellationToken>,
    ) -> (ModelRequestInput, Verdict) {
        self.drive(
            HookPoint::ModelRequest,
            input,
            cancel,
            |hook, input, ctx| {
                let hook = hook
                    .model_request_hook()
                    .expect("a ModelRequest entry holds a ModelRequest hook");
                Box::pin(async move { hook.call(input, &ctx).await })
            },
            |input, answer| match answer {
                ModelRequestAnswer::Continue { patch } => {
                    apply_request_patch(input, patch);
                    Step::Continue
                }
                ModelRequestAnswer::Stop { reason, patch } => {
                    apply_request_patch(input, patch);
                    Step::Stop(reason)
                }
                _ => Step::Continue,
            },
        )
        .await
    }

    /// Ask every hook at [`HookPoint::ModelResponse`], in order.
    pub async fn run_model_response(
        &self,
        input: ModelResponseInput,
        cancel: Option<&CancellationToken>,
    ) -> Verdict {
        self.drive(
            HookPoint::ModelResponse,
            input,
            cancel,
            |hook, input, ctx| {
                let hook = hook
                    .model_response_hook()
                    .expect("a ModelResponse entry holds a ModelResponse hook");
                Box::pin(async move { hook.call(input, &ctx).await })
            },
            |_, answer| match answer {
                ModelResponseAnswer::Continue => Step::Continue,
                _ => Step::Continue,
            },
        )
        .await
        .1
    }

    /// Ask every hook at [`HookPoint::ToolBefore`], in order.
    pub async fn run_tool_before(
        &self,
        input: ToolBeforeInput,
        cancel: Option<&CancellationToken>,
    ) -> (ToolBeforeInput, Verdict) {
        self.drive(
            HookPoint::ToolBefore,
            input,
            cancel,
            |hook, input, ctx| {
                let hook = hook
                    .tool_before_hook()
                    .expect("a ToolBefore entry holds a ToolBefore hook");
                Box::pin(async move { hook.call(input, &ctx).await })
            },
            |input, answer| match answer {
                ToolBeforeAnswer::Continue { patch } => {
                    apply_call_patch(&mut input.call, patch);
                    Step::Continue
                }
                ToolBeforeAnswer::Deny { reason, patch } => {
                    apply_call_patch(&mut input.call, patch);
                    Step::Deny(reason)
                }
                _ => Step::Continue,
            },
        )
        .await
    }

    /// Ask every hook at [`HookPoint::ToolAfter`], in order.
    pub async fn run_tool_after(
        &self,
        input: ToolAfterInput,
        cancel: Option<&CancellationToken>,
    ) -> (ToolAfterInput, Verdict) {
        self.drive(
            HookPoint::ToolAfter,
            input,
            cancel,
            |hook, input, ctx| {
                let hook = hook
                    .tool_after_hook()
                    .expect("a ToolAfter entry holds a ToolAfter hook");
                Box::pin(async move { hook.call(input, &ctx).await })
            },
            |input, answer| match answer {
                ToolAfterAnswer::Continue { patch } => {
                    if let Some(patch) = patch {
                        input.output.set_text(patch.text);
                    }
                    Step::Continue
                }
                _ => Step::Continue,
            },
        )
        .await
    }

    /// Run one point's hooks over an owned, typed input.
    ///
    /// Each hook gets a clone. Its answer is applied to the authoritative input
    /// only when it returns within the timeout, does not panic, and returns an
    /// answer the point can carry; a fault drops its copy and follows the
    /// hook's [`FaultPolicy`]. The first stop or deny ends the point after its
    /// patch is applied.
    #[allow(clippy::too_many_lines)]
    async fn drive<I, A, F, D>(
        &self,
        point: HookPoint,
        mut input: I,
        cancel: Option<&CancellationToken>,
        call: F,
        decide: D,
    ) -> (I, Verdict)
    where
        I: Clone + Send,
        A: Send,
        F: Fn(RegisteredHook, I, SessionCtx) -> BoxFuture<'static, servo_agent_sdk::Result<A>>
            + Sync,
        D: Fn(&mut I, A) -> Step,
    {
        let Some(entries) = self.points.get(&point) else {
            return (input, Verdict::Continue);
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
            let future = call(entry.hook.clone(), input.clone(), ctx);
            let answer = tokio::select! {
                biased;
                () = cancelled(cancel) => {
                    hook_span.finish("cancelled", false, None);
                    return (input, Verdict::Continue);
                }
                answer = tokio::time::timeout(
                    timeout,
                    AssertUnwindSafe(future).catch_unwind(),
                ) => answer,
            };
            let answer = match answer {
                Ok(Ok(Ok(answer))) => answer,
                Ok(Ok(Err(error))) => {
                    let message = format!("the hook raised: {error}");
                    hook_span.finish("fault", true, Some(&message));
                    if let Some(verdict) = self.fault(entry, point, message) {
                        return (input, verdict);
                    }
                    continue;
                }
                Ok(Err(panic)) => {
                    let message = format!("the hook panicked: {}", panic_message(&*panic));
                    hook_span.finish("fault", true, Some(&message));
                    if let Some(verdict) = self.fault(entry, point, message) {
                        return (input, verdict);
                    }
                    continue;
                }
                Err(_) => {
                    let message =
                        format!("the hook did not answer within {}s", timeout.as_secs_f64());
                    hook_span.finish("fault", true, Some(&message));
                    if let Some(verdict) = self.fault(entry, point, message) {
                        return (input, verdict);
                    }
                    continue;
                }
            };
            match decide(&mut input, answer) {
                Step::Continue => hook_span.finish("continue", false, None),
                Step::Stop(reason) => {
                    hook_span.finish("stop", false, Some(&reason));
                    return (
                        input,
                        Verdict::Stop {
                            plugin: entry.plugin.clone(),
                            reason,
                        },
                    );
                }
                Step::Deny(reason) => {
                    hook_span.finish("deny", false, Some(&reason));
                    return (
                        input,
                        Verdict::Deny {
                            plugin: entry.plugin.clone(),
                            reason,
                        },
                    );
                }
            }
        }
        (input, Verdict::Continue)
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
            self.emitter.commit(CommittedPayload::PluginError {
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
        let point = registered.point();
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
            policy: registered.fault_policy(),
            hook: registered.clone(),
        });
    }
    for entries in points.values_mut() {
        // The sort is stable, so registration order breaks a full tie: a
        // plugin that registers two hooks in one phase runs them in the order
        // it wrote them.
        entries.sort_by(|left, right| {
            left.hook
                .phase()
                .cmp(&right.hook.phase())
                .then_with(|| left.plugin.cmp(&right.plugin))
        });
    }
    points
}

enum Step {
    Continue,
    Stop(String),
    Deny(String),
}

fn apply_user_patch(
    input: &mut UserMessageInput,
    patch: Option<servo_agent_sdk::UserMessagePatch>,
) {
    if let Some(patch) = patch {
        input.input = patch.input;
    }
}

fn apply_request_patch(
    input: &mut servo_agent_sdk::ModelRequestInput,
    patch: Option<servo_agent_sdk::ModelRequestPatch>,
) {
    if let Some(patch) = patch {
        input.request = patch.request;
    }
}

fn apply_call_patch(
    call: &mut servo_agent_sdk::BashCall,
    patch: Option<servo_agent_sdk::ToolBeforePatch>,
) {
    if let Some(patch) = patch {
        call.args = patch.args;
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
