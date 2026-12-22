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
use std::sync::{Arc, Mutex, RwLock, Weak};
use std::time::Duration;
use std::time::Instant;

use futures::FutureExt;
use servo_agent_sdk::{
    ElicitationOutcome, ElicitationRequest, Hook, HookEvent, HookOutcome, HookPayload, HookRunner,
    RegisteredHook, SessionState,
};
use servo_agent_sdk::{EventPayload, HookPoint, SessionId};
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
    /// A handler granted a narrow permission request.
    Allow { plugin: String, reason: String },
    /// A handler escalated a permission or elicitation request to the owner.
    Ask { plugin: String, reason: String },
    /// A handler blocked an operation boundary without ending the turn.
    Block { plugin: String, reason: String },
}

impl Verdict {
    /// Whether the point ended the turn.
    #[must_use]
    pub fn is_stop(&self) -> bool {
        matches!(self, Self::Stop { .. })
    }
}

/// The hooks of one session, in run order.
#[derive(Clone)]
pub struct HookChain {
    inner: Arc<SharedChain>,
}

#[doc(hidden)]
#[async_trait::async_trait]
pub(crate) trait ElicitationHandler: Send + Sync {
    async fn handle(&self, chain: &HookChain, request: ElicitationRequest) -> ElicitationOutcome;
}

pub struct SharedChain {
    /// Each point's hooks, ascending priority then by plugin id. A point with no
    /// hooks is absent rather than empty, which is what makes a chain with no
    /// plugins cost nothing.
    points: RwLock<BTreeMap<HookPoint, Vec<Entry>>>,
    timeouts: RwLock<BTreeMap<String, Duration>>,
    /// The session's plugin state, and the source of the context each hook is
    /// handed: the chain tags a context with the plugin that registered it, which
    /// is what keeps one plugin's state out of another's reach.
    state: SessionState,
    session: SessionId,
    cwd: PathBuf,
    emitter: Emitter,
    /// The session's elicitation service, shared by chains a reload makes.
    elicitation: Mutex<Option<Arc<dyn ElicitationHandler>>>,
    /// The plugins whose hooks are off, because one of them faulted. Shared by the
    /// chains a reload makes, so a fault stays one for the whole session, and with
    /// the handles that ask about it.
    off: Arc<RwLock<HookFaults>>,
}

impl std::fmt::Debug for SharedChain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let keys: Vec<HookPoint> = self
            .points
            .read()
            .expect("hooks lock")
            .keys()
            .copied()
            .collect();
        f.debug_struct("HookChain")
            .field("points", &keys)
            .field("off", &self.off.read().expect("faults lock").count())
            .finish_non_exhaustive()
    }
}

impl std::ops::Deref for HookChain {
    type Target = SharedChain;
    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

/// Reentrant runner held by the session state, holding only a weak reference so
/// the state and the chain do not form a cycle.
struct ChainRunner {
    inner: Weak<SharedChain>,
}

#[async_trait::async_trait]
impl HookRunner for ChainRunner {
    async fn fire(&self, payload: HookPayload) -> HookOutcome {
        let Some(inner) = self.inner.upgrade() else {
            return HookOutcome::Continue;
        };
        let chain = HookChain { inner };
        let payload = chain.with_common(&payload);
        let verdict = chain
            .run_payload(
                HookEvent::Observed { payload: &payload },
                payload.clone(),
                None,
            )
            .await;
        match verdict {
            Verdict::Stop { reason, .. } => HookOutcome::Stop { reason },
            Verdict::Deny { reason, .. } => HookOutcome::Deny { reason },
            Verdict::Allow { reason, .. } => HookOutcome::Allow { reason },
            Verdict::Ask { reason, .. } => HookOutcome::Ask { reason },
            Verdict::Block { reason, .. } => HookOutcome::Block { reason },
            Verdict::Continue => HookOutcome::Continue,
        }
    }

    async fn elicit(&self, request: ElicitationRequest) -> ElicitationOutcome {
        let Some(inner) = self.inner.upgrade() else {
            return ElicitationOutcome::declined("policy", Some("no_owner".to_owned()));
        };
        let chain = HookChain { inner };
        chain.elicit(request).await
    }

    fn runs_at(&self, point: HookPoint) -> bool {
        let Some(inner) = self.inner.upgrade() else {
            return false;
        };
        let chain = HookChain { inner };
        chain.entries_at(point).iter().any(|entry| {
            let identity = match entry.hook.configured_handler() {
                true => entry
                    .hook
                    .handler_id()
                    .unwrap_or_else(|| entry.plugin.clone()),
                false => entry.plugin.clone(),
            };
            !chain.is_off(&identity)
        })
    }
}

/// Which plugins' hooks the session has turned off, because one of them faulted.
///
/// Internal plugin hooks are off for the session; a configured handler is off only
/// until reload replaces the configuration. Cloned wherever it is read: the chain
/// writes it, and a session's handles read it to answer
/// [`SessionHandle::hooks_active`](servo_agent_sdk::SessionHandle::hooks_active).
/// Locked only for the lookup and the insert, never across an await.
#[derive(Clone, Debug, Default)]
pub struct HookFaults {
    plugins: Arc<Mutex<BTreeSet<String>>>,
    handlers: Arc<Mutex<BTreeSet<String>>>,
}

impl HookFaults {
    /// Whether `plugin`'s hooks, or the configured handler `plugin`, are off.
    #[must_use]
    pub fn is_off(&self, plugin: &str) -> bool {
        self.plugins
            .lock()
            .expect("the disabled set is never poisoned")
            .contains(plugin)
            || self
                .handlers
                .lock()
                .expect("the disabled handlers are never poisoned")
                .contains(plugin)
    }

    pub(crate) fn turn_off(&self, plugin: &str) {
        self.plugins
            .lock()
            .expect("the disabled set is never poisoned")
            .insert(plugin.to_owned());
    }

    fn turn_off_handler(&self, handler: &str) {
        self.handlers
            .lock()
            .expect("the disabled handlers are never poisoned")
            .insert(handler.to_owned());
    }

    /// Re-enable configured handlers a reload can now replace.
    fn clear_handlers(&self) {
        self.handlers
            .lock()
            .expect("the disabled handlers are never poisoned")
            .clear();
    }

    fn count(&self) -> usize {
        self.plugins.lock().map_or(0, |off| off.len())
            + self.handlers.lock().map_or(0, |off| off.len())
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
        let inner = Arc::new(SharedChain {
            points: RwLock::new(ordered(registered)),
            timeouts: RwLock::new(timeouts.clone()),
            state,
            session,
            cwd,
            emitter,
            elicitation: Mutex::new(None),
            off: Arc::new(RwLock::new(HookFaults::default())),
        });
        inner.state.set_hook_runner(Some(Arc::new(ChainRunner {
            inner: Arc::downgrade(&inner),
        })));
        Self { inner }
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
        let next_points = ordered(registered);
        let old_points = self.points.read().expect("hooks lock").clone();
        let old_timeouts = self.timeouts.read().expect("hooks lock").clone();
        let previous = self.sharing(old_points, old_timeouts);
        let next = self.sharing(next_points.clone(), timeouts.clone());
        let removed = previous.without(&next);
        let added = next.without(&previous);
        *self.inner.points.write().expect("hooks lock") = next_points;
        *self.inner.timeouts.write().expect("hooks lock") = timeouts.clone();
        self.off.read().expect("faults lock").clear_handlers();
        self.state.set_hook_runner(Some(Arc::new(ChainRunner {
            inner: Arc::downgrade(&self.inner),
        })));
        (removed, added)
    }

    /// The hooks of the plugins that have none in `other`.
    fn without(&self, other: &Self) -> Self {
        let points_guard = other.points.read().expect("hooks lock");
        let theirs: BTreeSet<&str> = points_guard
            .values()
            .flatten()
            .map(|entry| entry.plugin.as_str())
            .collect();
        let mine = self.points.read().expect("hooks lock");
        let points = mine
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
        self.sharing(points, self.timeouts.read().expect("hooks lock").clone())
    }

    /// A chain of `points` over this session's state.
    fn sharing(
        &self,
        points: BTreeMap<HookPoint, Vec<Entry>>,
        timeouts: BTreeMap<String, Duration>,
    ) -> Self {
        Self {
            inner: Arc::new(SharedChain {
                points: RwLock::new(points),
                timeouts: RwLock::new(timeouts),
                state: self.state.clone(),
                session: self.session.clone(),
                cwd: self.cwd.clone(),
                emitter: self.emitter.clone(),
                elicitation: Mutex::new(
                    self.elicitation
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .clone(),
                ),
                off: Arc::clone(&self.off),
            }),
        }
    }

    /// Hand every plugin's context the handle a command in this session gets.
    pub fn set_session_handle(&self, handle: Arc<dyn servo_agent_sdk::SessionHandle>) {
        self.state.set_session_handle(Some(handle));
    }

    /// Install the session's elicitation handler.
    pub(crate) fn set_elicitation(&self, handler: Arc<dyn ElicitationHandler>) {
        *self
            .elicitation
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(handler);
    }

    /// The session's plugin state, for the elicitation service to read live
    /// redaction and context.
    pub(crate) fn session_state(&self) -> SessionState {
        self.state.clone()
    }

    /// The reentrant runner a command handle uses to reach this chain directly.
    #[must_use]
    pub fn runner(&self) -> Arc<dyn HookRunner> {
        Arc::new(ChainRunner {
            inner: Arc::downgrade(&self.inner),
        })
    }

    /// Tell every plugin's context the window of the model the session asks now.
    pub fn set_context_window(&self, tokens: Option<u64>) {
        self.state.set_context_window(tokens);
    }

    /// Tell every plugin's context whether the endpoint's last answer refused a
    /// request for being longer than the model's window.
    pub fn set_rejected_for_length(&self, rejected: bool) {
        self.state.set_rejected_for_length(rejected);
    }

    /// Tell every plugin's context where the session's own directory is, so each
    /// can name the directory it keeps state in.
    pub fn set_session_dir(&self, dir: Option<PathBuf>) {
        self.state.set_session_dir(dir);
    }

    /// The faults this chain records, for a handle to read.
    #[must_use]
    pub fn faults(&self) -> HookFaults {
        self.off.read().expect("faults lock").clone()
    }

    /// Record faults in `shared` instead, so a handle built before the session
    /// reads what the session's chain writes. Called once, before any hook runs.
    pub fn share_faults(&mut self, shared: &HookFaults) {
        *self.inner.off.write().expect("faults lock") = shared.clone();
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
        self.points
            .read()
            .expect("hooks lock")
            .values()
            .all(Vec::is_empty)
    }

    /// Whether anything is registered at the point.
    ///
    /// A point nobody hooks costs nothing: the loop asks first, and only builds an
    /// event worth building — a transcript clone, a reply, an output — when the
    /// answer is yes.
    #[must_use]
    pub fn has(&self, point: HookPoint) -> bool {
        self.points
            .read()
            .expect("hooks lock")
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
    pub async fn run(&self, event: HookEvent<'_>, cancel: Option<&CancellationToken>) -> Verdict {
        self.run_inner(event, None, cancel).await
    }

    /// Run a point where configured handlers see an explicitly built payload,
    /// while internal plugin hooks still receive the rich event.
    pub async fn run_payload(
        &self,
        event: HookEvent<'_>,
        payload: HookPayload,
        cancel: Option<&CancellationToken>,
    ) -> Verdict {
        self.run_inner(event, Some(payload), cancel).await
    }

    async fn run_inner(
        &self,
        mut event: HookEvent<'_>,
        explicit: Option<HookPayload>,
        cancel: Option<&CancellationToken>,
    ) -> Verdict {
        let verdict = self.run_inner_only(&mut event, cancel).await;
        if !matches!(verdict, Verdict::Continue) {
            return verdict;
        }
        let payload = explicit.unwrap_or_else(|| payload_for(&event));
        self.run_configured_only(&mut event, &payload, cancel).await
    }

    /// Run only the plugin hooks at the event's point.
    pub async fn run_inner_only(
        &self,
        event: &mut HookEvent<'_>,
        cancel: Option<&CancellationToken>,
    ) -> Verdict {
        let point = event.point();
        let entries = self.entries_at(point);
        // Internal plugin hooks run first so configured handlers observe their edits.
        for entry in entries.iter().filter(|e| !e.hook.configured_handler()) {
            if self.is_off(&entry.plugin) {
                continue;
            }
            if let Some(verdict) = self.run_one(entry, event, None, cancel, point).await {
                return verdict;
            }
        }
        Verdict::Continue
    }

    /// Run only configured handlers, seeing `payload` as it stands now.
    pub async fn run_configured_only(
        &self,
        event: &mut HookEvent<'_>,
        payload: &HookPayload,
        cancel: Option<&CancellationToken>,
    ) -> Verdict {
        let point = event.point();
        let entries = self.entries_at(point);
        let configured = self.with_common(payload);
        for entry in entries.iter().filter(|e| e.hook.configured_handler()) {
            let identity = entry
                .hook
                .handler_id()
                .unwrap_or_else(|| entry.plugin.clone());
            if self.is_off(&identity) {
                continue;
            }
            if let Some(verdict) = self
                .run_one(entry, event, Some(&configured), cancel, point)
                .await
            {
                return verdict;
            }
        }
        Verdict::Continue
    }

    fn entries_at(&self, point: HookPoint) -> Vec<Entry> {
        self.points
            .read()
            .expect("hooks lock")
            .get(&point)
            .cloned()
            .unwrap_or_default()
    }

    async fn run_one(
        &self,
        entry: &Entry,
        event: &mut HookEvent<'_>,
        payload: Option<&HookPayload>,
        cancel: Option<&CancellationToken>,
        point: HookPoint,
    ) -> Option<Verdict> {
        let configured = entry.hook.configured_handler();
        let identity = if configured {
            entry
                .hook
                .handler_id()
                .unwrap_or_else(|| entry.plugin.clone())
        } else {
            entry.plugin.clone()
        };
        let ctx = self
            .state
            .ctx(&self.session, &self.cwd, entry.plugin.clone());
        let timeout = self.timeout_for(entry);
        let started = Instant::now();
        let hook_span = self.emitter.start_hook_span(point, &identity);
        let future = async {
            match payload {
                Some(payload) => entry.hook.call_payload(payload, &ctx).await,
                None => entry.hook.call(event, &ctx).await,
            }
        };
        let answer = tokio::select! {
            biased;
            () = cancelled(cancel) => {
                hook_span.finish("cancelled", false, None);
                return None;
            }
            answer = tokio::time::timeout(
                timeout,
                AssertUnwindSafe(future).catch_unwind(),
            ) => answer,
        };
        let outcome = match answer {
            Ok(Ok(Ok(outcome))) => outcome,
            Ok(Ok(Err(error))) => {
                let message = format!("the hook raised: {error}");
                hook_span.finish("fault", true, Some(&message));
                if configured {
                    self.complete(point, &identity, "error", started, Some(&message), &ctx);
                } else {
                    self.fault(&entry.plugin, point, message);
                }
                return None;
            }
            Ok(Err(panic)) => {
                let message = format!("the hook panicked: {}", panic_message(&*panic));
                hook_span.finish("fault", true, Some(&message));
                if configured {
                    self.off
                        .read()
                        .expect("faults lock")
                        .turn_off_handler(&identity);
                    self.complete(point, &identity, "error", started, Some(&message), &ctx);
                } else {
                    self.fault(&entry.plugin, point, message);
                }
                return None;
            }
            Err(_) => {
                let message = format!("the hook did not answer within {}s", timeout.as_secs_f64());
                hook_span.finish("fault", true, Some(&message));
                if configured {
                    self.off
                        .read()
                        .expect("faults lock")
                        .turn_off_handler(&identity);
                    self.complete(point, &identity, "timeout", started, Some(&message), &ctx);
                } else {
                    self.fault(&entry.plugin, point, message);
                }
                return None;
            }
        };
        let (label, reason, verdict) = match outcome {
            HookOutcome::Continue => {
                hook_span.finish("continue", false, None);
                ("continued", None, None)
            }
            HookOutcome::Stop { reason } if can_stop(point) => {
                hook_span.finish("stop", false, Some(&reason));
                (
                    "stopped",
                    Some(reason.clone()),
                    Some(Verdict::Stop {
                        plugin: identity.clone(),
                        reason,
                    }),
                )
            }
            HookOutcome::Deny { reason }
                if matches!(
                    point,
                    HookPoint::ToolBefore
                        | HookPoint::PermissionRequest
                        | HookPoint::McpElicitation
                ) =>
            {
                hook_span.finish("deny", false, Some(&reason));
                (
                    "denied",
                    Some(reason.clone()),
                    Some(Verdict::Deny {
                        plugin: identity.clone(),
                        reason,
                    }),
                )
            }
            HookOutcome::Allow { reason } if point == HookPoint::PermissionRequest => {
                hook_span.finish("allow", false, Some(&reason));
                (
                    "allowed",
                    Some(reason.clone()),
                    Some(Verdict::Allow {
                        plugin: identity.clone(),
                        reason,
                    }),
                )
            }
            HookOutcome::Ask { reason }
                if matches!(
                    point,
                    HookPoint::PermissionRequest | HookPoint::McpElicitation
                ) =>
            {
                hook_span.finish("ask", false, Some(&reason));
                (
                    "asked",
                    Some(reason.clone()),
                    Some(Verdict::Ask {
                        plugin: identity.clone(),
                        reason,
                    }),
                )
            }
            HookOutcome::Block { reason } if can_block(point) => {
                hook_span.finish("block", false, Some(&reason));
                (
                    "denied",
                    Some(reason.clone()),
                    Some(Verdict::Block {
                        plugin: identity.clone(),
                        reason,
                    }),
                )
            }
            other => {
                let message = format!("{other:?} is not an answer at {point}");
                hook_span.finish("fault", true, Some(&message));
                if configured {
                    self.complete(point, &identity, "error", started, Some(&message), &ctx);
                } else {
                    self.fault(&entry.plugin, point, message);
                }
                return None;
            }
        };
        if configured {
            self.complete(point, &identity, label, started, reason.as_deref(), &ctx);
        }
        verdict
    }

    fn timeout_for(&self, entry: &Entry) -> Duration {
        let plugin_cap = self
            .timeouts
            .read()
            .expect("hooks lock")
            .get(&entry.plugin)
            .copied();
        if entry.hook.configured_handler() {
            let own = entry.hook.timeout().unwrap_or(DEFAULT_HOOK_TIMEOUT);
            plugin_cap.map_or(own, |cap| own.min(cap))
        } else {
            entry
                .hook
                .timeout()
                .or(plugin_cap)
                .unwrap_or(DEFAULT_HOOK_TIMEOUT)
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn complete(
        &self,
        point: HookPoint,
        handler: &str,
        outcome: &str,
        started: Instant,
        reason: Option<&str>,
        ctx: &servo_agent_sdk::SessionCtx,
    ) {
        let reason = reason.map(|reason| ctx.redact(reason));
        self.emitter.commit(EventPayload::HookCompleted {
            event: point,
            handler: handler.to_owned(),
            outcome: outcome.to_owned(),
            duration_ms: started.elapsed().as_millis() as u64,
            reason,
        });
    }

    async fn elicit(&self, request: ElicitationRequest) -> ElicitationOutcome {
        let handler = self
            .elicitation
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        match handler {
            Some(handler) => handler.handle(self, request).await,
            None => ElicitationOutcome::declined("policy", Some("no_owner".to_owned())),
        }
    }

    /// Fill the common configured-handler fields without overwriting what the
    /// caller already built.
    pub(crate) fn with_common(&self, payload: &HookPayload) -> HookPayload {
        let mut payload = payload.clone();
        if payload.session_id.is_none() {
            payload.session_id = Some(self.session.to_string());
        }
        if payload.cwd.is_none() {
            payload.cwd = Some(self.cwd.to_string_lossy().into_owned());
        }
        payload
    }

    fn is_off(&self, plugin: &str) -> bool {
        self.off.read().expect("faults lock").is_off(plugin)
    }

    /// Turn one plugin's hooks off and say so in the log.
    ///
    /// The next point skips it, so a plugin that faults once cannot fault again: a
    /// hook that hangs would otherwise hang every point of the session.
    fn fault(&self, plugin: &str, point: HookPoint, message: String) {
        self.off.read().expect("faults lock").turn_off(plugin);
        self.emitter.commit(EventPayload::PluginError {
            plugin: plugin.to_owned(),
            point,
            message,
        });
    }
}

impl std::fmt::Debug for HookChain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(&*self.inner, f)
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

fn payload_for(event: &HookEvent<'_>) -> HookPayload {
    match event {
        HookEvent::Observed { payload } => (*payload).clone(),
        HookEvent::UserMessage { input } => {
            let mut payload = HookPayload::new(HookPoint::UserMessage);
            payload.prompt = Some((*input).clone());
            payload.source = Some("user".to_owned());
            payload
        }
        HookEvent::ToolBefore { call } => {
            let mut payload = HookPayload::new(HookPoint::ToolBefore);
            payload.call_id = Some(call.call_id.as_str().to_owned());
            payload.tool_name = Some("bash".to_owned());
            payload.tool_input = serde_json::to_value(&call.args).ok();
            payload
        }
        HookEvent::ToolAfter { output } => {
            let mut payload = HookPayload::new(HookPoint::ToolAfter);
            payload.call_id = Some(output.call_id.as_str().to_owned());
            payload.tool_name = Some("bash".to_owned());
            payload.tool_output = Some(serde_json::json!({
                "text": output.text,
                "binary": output.binary,
                "output_bytes": output.output_bytes,
                "output_lines": output.output_lines,
            }));
            payload.exit_code = output.exit_code;
            payload.signal = output.signal;
            payload.timed_out = Some(output.timed_out);
            payload.truncated = Some(output.truncated);
            payload.output_path = output
                .output_path
                .as_ref()
                .map(|path| path.display().to_string());
            payload
        }
        HookEvent::SessionEnd { reason, .. } => {
            let mut payload = HookPayload::new(HookPoint::SessionEnd);
            payload.reason = Some(reason.as_str().to_owned());
            payload
        }
        HookEvent::SessionStart { .. } => HookPayload::new(HookPoint::SessionStart),
        HookEvent::TurnStart { turn, .. } => {
            let mut payload = HookPayload::new(HookPoint::TurnStart);
            payload.turn_id = Some(turn.as_str().to_owned());
            payload
        }
        HookEvent::ModelRequest { .. } => HookPayload::new(HookPoint::ModelRequest),
        HookEvent::ModelResponse { .. } => HookPayload::new(HookPoint::ModelResponse),
        _ => HookPayload::new(event.point()),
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

/// Whether a point can be blocked without stopping the turn.
fn can_block(point: HookPoint) -> bool {
    matches!(
        point,
        HookPoint::PreCompaction
            | HookPoint::PermissionRequest
            | HookPoint::WorktreeCreate
            | HookPoint::WorktreeRemove
            | HookPoint::PreModelSwitch
            | HookPoint::McpElicitation
            | HookPoint::UserMessage
            | HookPoint::ToolBefore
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
    /// A configured handler answers a read-only payload with its own identity and
    /// timeout. Its plugin is always `hooks`, so identity is what the log names.
    struct Handler {
        point: HookPoint,
        priority: i32,
        id: String,
        answer: Answer,
        timeout: Option<Duration>,
        asked: Arc<AtomicU32>,
        payloads: Arc<Mutex<Vec<HookPayload>>>,
    }

    impl Handler {
        fn new(point: HookPoint, priority: i32, id: &str, answer: Answer) -> Arc<Self> {
            Arc::new(Self {
                point,
                priority,
                id: id.to_owned(),
                answer,
                timeout: None,
                asked: Arc::new(AtomicU32::new(0)),
                payloads: Arc::new(Mutex::new(Vec::new())),
            })
        }

        fn with_timeout(self: Arc<Self>, timeout: Duration) -> Arc<Self> {
            Arc::new(Self {
                point: self.point,
                priority: self.priority,
                id: self.id.clone(),
                answer: match &self.answer {
                    Answer::Outcome(outcome) => Answer::Outcome(outcome.clone()),
                    Answer::Raise => Answer::Raise,
                    Answer::Panic => Answer::Panic,
                    Answer::Sleep(how_long) => Answer::Sleep(*how_long),
                },
                timeout: Some(timeout),
                asked: Arc::clone(&self.asked),
                payloads: Arc::clone(&self.payloads),
            })
        }

        fn asked(&self) -> u32 {
            self.asked.load(Ordering::Relaxed)
        }
    }

    #[async_trait]
    impl Hook for Handler {
        fn point(&self) -> HookPoint {
            self.point
        }

        fn priority(&self) -> i32 {
            self.priority
        }

        fn timeout(&self) -> Option<Duration> {
            self.timeout
        }

        fn configured_handler(&self) -> bool {
            true
        }

        fn handler_id(&self) -> Option<String> {
            Some(self.id.clone())
        }

        async fn call(&self, _: &mut HookEvent<'_>, _: &SessionCtx) -> PluginResult<HookOutcome> {
            unreachable!("configured handlers only receive payloads")
        }

        async fn call_payload(
            &self,
            payload: &HookPayload,
            _: &SessionCtx,
        ) -> PluginResult<HookOutcome> {
            self.asked.fetch_add(1, Ordering::Relaxed);
            self.payloads.lock().unwrap().push(payload.clone());
            match &self.answer {
                Answer::Outcome(outcome) => Ok(outcome.clone()),
                Answer::Raise => Err(Error::Other("the handler raised on purpose".to_owned())),
                Answer::Panic => panic!("the handler panicked on purpose"),
                Answer::Sleep(how_long) => {
                    tokio::time::sleep(*how_long).await;
                    Ok(HookOutcome::Continue)
                }
            }
        }
    }

    struct Redactor;

    impl servo_agent_sdk::Redactor for Redactor {
        fn id(&self) -> &str {
            "hooks-test-redactor"
        }

        fn redact(&self, text: &str, known: &[String]) -> servo_agent_sdk::Redaction {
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
            servo_agent_sdk::Redaction {
                text: output,
                count,
            }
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
            .map(|handler| RegisteredHook::new("hooks", handler))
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
            i32::MAX,
            "command#0",
            Answer::Outcome(HookOutcome::Continue),
        );
        let blocker = Handler::new(
            HookPoint::ToolBefore,
            i32::MAX,
            "http#1",
            Answer::Outcome(HookOutcome::Block {
                reason: "not this command".to_owned(),
            }),
        );
        let after = Handler::new(
            HookPoint::ToolBefore,
            i32::MAX,
            "command#2",
            Answer::Outcome(HookOutcome::Continue),
        );
        let internal = Probe::new(
            HookPoint::ToolBefore,
            0,
            Answer::Outcome(HookOutcome::Continue),
        );
        let log = Log::default();
        let registered = vec![
            RegisteredHook::new("hooks", Arc::clone(&first) as Arc<dyn Hook>),
            RegisteredHook::new("hooks", Arc::clone(&blocker) as Arc<dyn Hook>),
            RegisteredHook::new("hooks", Arc::clone(&after) as Arc<dyn Hook>),
            RegisteredHook::new("internal", internal),
        ];
        let chain = HookChain::new(
            &registered,
            &BTreeMap::new(),
            SessionId::from("sess_1"),
            PathBuf::from("/work"),
            Emitter::new(Arc::new(log.clone())),
        );
        let mut payload = HookPayload::new(HookPoint::ToolBefore);
        payload.tool_input = Some(serde_json::json!({"command": "rm -rf /"}));

        let verdict = chain
            .run_payload(
                HookEvent::Observed { payload: &payload },
                payload.clone(),
                None,
            )
            .await;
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
    async fn configured_handlers_see_the_event_after_internal_hooks_edit_it() {
        struct Shout;

        #[async_trait]
        impl Hook for Shout {
            fn point(&self) -> HookPoint {
                HookPoint::UserMessage
            }

            async fn call(
                &self,
                event: &mut HookEvent<'_>,
                _: &SessionCtx,
            ) -> PluginResult<HookOutcome> {
                if let HookEvent::UserMessage { input } = event {
                    **input = format!("{input}!");
                }
                Ok(HookOutcome::Continue)
            }
        }

        let handler = Handler::new(
            HookPoint::UserMessage,
            i32::MAX,
            "command#0",
            Answer::Outcome(HookOutcome::Continue),
        );
        let log = Log::default();
        let registered = vec![
            RegisteredHook::new("hooks", Arc::clone(&handler) as Arc<dyn Hook>),
            RegisteredHook::new("shout", Arc::new(Shout)),
        ];
        let chain = HookChain::new(
            &registered,
            &BTreeMap::new(),
            SessionId::from("sess_1"),
            PathBuf::from("/work"),
            Emitter::new(Arc::new(log.clone())),
        );

        let mut input = "hello".to_owned();
        assert_eq!(
            chain
                .run(HookEvent::UserMessage { input: &mut input }, None)
                .await,
            Verdict::Continue
        );
        assert_eq!(input, "hello!", "the internal hook changed the event");
        let seen = handler.payloads.lock().unwrap()[0].clone();
        assert_eq!(seen.prompt.as_deref(), Some("hello!"));
    }

    #[tokio::test]
    async fn a_raising_configured_handler_stays_on_but_panic_and_timeout_turn_off_until_reload() {
        let raiser = Handler::new(HookPoint::UserMessage, i32::MAX, "command#0", Answer::Raise);
        let panicker = Handler::new(HookPoint::UserMessage, i32::MAX, "http#1", Answer::Panic);
        let slow = Handler::new(
            HookPoint::UserMessage,
            i32::MAX,
            "command#2",
            Answer::Sleep(Duration::from_secs(30)),
        )
        .with_timeout(Duration::from_millis(10));
        let handlers = vec![
            RegisteredHook::new("hooks", Arc::clone(&raiser) as Arc<dyn Hook>),
            RegisteredHook::new("hooks", Arc::clone(&panicker) as Arc<dyn Hook>),
            RegisteredHook::new("hooks", Arc::clone(&slow) as Arc<dyn Hook>),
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
            let mut input = "hi".to_owned();
            assert_eq!(
                chain
                    .run(HookEvent::UserMessage { input: &mut input }, None)
                    .await,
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
        let mut input = "again".to_owned();
        chain
            .run(HookEvent::UserMessage { input: &mut input }, None)
            .await;
        assert_eq!(raiser.asked(), 3);
        assert_eq!(panicker.asked(), 2);
        assert_eq!(slow.asked(), 2);
    }

    #[tokio::test]
    async fn configured_handler_completion_redacts_its_reason() {
        let blocker = Handler::new(
            HookPoint::ToolBefore,
            i32::MAX,
            "command#0",
            Answer::Outcome(HookOutcome::Block {
                reason: "the secret is out".to_owned(),
            }),
        );
        let (chain, log) = configured_chain(vec![blocker], BTreeMap::new());
        let boundary = crate::RedactionBoundary::new(Some(Arc::new(Redactor)), None);
        chain.set_redaction(&boundary);
        let mut call = bash_call("ls");
        let verdict = chain
            .run(HookEvent::ToolBefore { call: &mut call }, None)
            .await;
        assert!(matches!(verdict, Verdict::Block { .. }));
        let entries = completed(&log);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].3.as_deref(), Some("the [redacted] is out"));
    }

    #[tokio::test]
    async fn a_cancelled_configured_handler_is_not_reported_or_disabled() {
        let slow = Handler::new(
            HookPoint::ToolBefore,
            i32::MAX,
            "command#0",
            Answer::Sleep(Duration::from_secs(30)),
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
        let mut call = bash_call("ls");
        let verdict = tokio::time::timeout(
            Duration::from_secs(2),
            chain.run(HookEvent::ToolBefore { call: &mut call }, Some(&cancel)),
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
            i32::MAX,
            "command#0",
            Answer::Sleep(Duration::from_secs(30)),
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
        let payload = HookPayload::new(HookPoint::SessionEnd);
        let mut ending = HookEvent::Observed { payload: &payload };
        removed
            .run_configured_only(&mut ending, &payload, None)
            .await;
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
            i32::MAX,
            "command#0",
            Answer::Sleep(Duration::from_secs(30)),
        )
        .with_timeout(Duration::from_secs(50));
        let (chain, log) = configured_chain(
            vec![Arc::clone(&slow)],
            BTreeMap::from([("hooks".to_owned(), Duration::from_millis(10))]),
        );
        let mut call = bash_call("ls");
        let started = Instant::now();
        let verdict = chain
            .run(HookEvent::ToolBefore { call: &mut call }, None)
            .await;
        assert_eq!(verdict, Verdict::Continue);
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(completed(&log)[0].2, "timeout");
        assert!(chain.faults().is_off("command#0"));
    }
}
