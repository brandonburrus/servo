//! Running the hooks a plugin registered, at the points the loop offers.
//!
//! The chain is the host's side of [`servo_agent_sdk::Hook`]: it decides the run
//! order, holds each hook to its timeout, and gives each hook a scratch copy of
//! the event, committed only when the hook answers. A hook that raises, panics,
//! runs too long, or gives an answer the point cannot honour follows its
//! [`FaultPolicy`](servo_agent_sdk::FaultPolicy): a fail-closed hook keeps
//! enforcement by stopping or denying where the point can, and otherwise stays
//! active, while a fail-open hook is turned off individually for the session.
//!
//! User-configured handlers run after a point's plugin hooks have let it go on,
//! on a read-only [`HookPayload`](servo_agent_sdk::HookPayload). They fail open:
//! see [`HookChain::observe`].

use servo_agent_sdk::host::SessionState;
use std::any::Any;
use std::collections::{BTreeMap, BTreeSet};
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, PoisonError, RwLock, Weak};
use std::time::{Duration, Instant};

use futures::FutureExt;
use futures::future::BoxFuture;
use servo_agent_sdk::{
    CommittedPayload, ElicitationOutcome, ElicitationRequest, FaultPolicy, HandlerCtx, HookOutcome,
    HookPayload, HookPoint, HookRunner, ModelRequestAnswer, ModelRequestInput, ModelResponseAnswer,
    ModelResponseInput, NoticeKind, OutputAnnotation, RegisteredHook, SessionCtx, SessionEndAnswer,
    SessionEndInput, SessionId, SessionStartAnswer, SessionStartInput, StopKind, ToolAfterAnswer,
    ToolAfterInput, ToolBeforeAnswer, ToolBeforeInput, TransientPayload, TurnEndAnswer,
    TurnEndInput, TurnStartAnswer, TurnStartInput, UserMessageAnswer, UserMessageInput, Warning,
};
use tokio_util::sync::CancellationToken;

use crate::events::Emitter;

mod handlers;
mod text;

use handlers::{Answer, allowed};
pub use handlers::{HandlerFault, HandlersRun, run_handlers};
pub(crate) use text::{AfterMessage, HookText};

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
    /// A plugin ended the turn or the session, with what the stop was for and how
    /// to go on when whoever made it said.
    Stop {
        plugin: String,
        reason: String,
        kind: Option<StopKind>,
        hint: Option<String>,
    },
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

    /// Why the point ended, or was answered, when it was.
    #[must_use]
    pub fn reason(&self) -> Option<&str> {
        match self {
            Self::Continue => None,
            Self::Stop { reason, .. }
            | Self::Deny { reason, .. }
            | Self::Allow { reason, .. }
            | Self::Ask { reason, .. }
            | Self::Block { reason, .. } => Some(reason),
        }
    }
}

/// The hooks of one session, in run order.
///
/// Cloning shares the chain: a clone is what a plugin hook fires another point
/// through while the session is inside a turn.
#[derive(Clone)]
pub struct HookChain {
    inner: Arc<SharedChain>,
}

/// The session's answer to an MCP elicitation, installed by the session.
#[async_trait::async_trait]
pub(crate) trait ElicitationHandler: Send + Sync {
    async fn handle(&self, chain: &HookChain, request: ElicitationRequest) -> ElicitationOutcome;
}

/// Writes down what a session's log opens with, unless that is there.
type Begins = Arc<OnceLock<Box<dyn Fn() + Send + Sync>>>;

fn lock_all<T>(said: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    said.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A plugin can have something to say before the first turn.
fn begun(begins: &Begins) {
    if let Some(begin) = begins.get() {
        begin();
    }
}

struct SharedChain {
    /// Each point's hooks, ascending phase then by plugin id. A point with no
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
    begins: Begins,
    /// The session's elicitation service, shared by chains a reload makes.
    elicitation: Mutex<Option<Arc<dyn ElicitationHandler>>>,
    /// Which hooks and plugins are off after a fault. Shared by the chains a
    /// reload makes, so an off hook stays off for the whole session, and with
    /// the handles that ask about it.
    off: RwLock<HookFaults>,
}

/// The reentrant runner the session state holds. The reference is weak so the
/// state and the chain do not keep each other alive.
struct ChainRunner {
    inner: Weak<SharedChain>,
}

#[async_trait::async_trait]
impl HookRunner for ChainRunner {
    async fn fire(&self, payload: HookPayload) -> HookOutcome {
        let Some(inner) = self.inner.upgrade() else {
            return HookOutcome::Continue;
        };
        match (HookChain { inner }).observe(payload, None).await {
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
        (HookChain { inner }).elicit(request).await
    }

    fn plugin_ctx(&self, plugin: &str) -> Option<SessionCtx> {
        let inner = self.inner.upgrade()?;
        Some(inner.state.ctx(&inner.session, &inner.cwd, plugin))
    }

    fn runs_at(&self, point: HookPoint) -> bool {
        let Some(inner) = self.inner.upgrade() else {
            return false;
        };
        let chain = HookChain { inner };
        let off = chain.faults();
        chain.entries_at(point).iter().any(|entry| {
            !off.is_hook_off(&entry.key)
                && entry
                    .hook
                    .configured_hook()
                    .is_none_or(|hook| !off.is_handler_off(&hook.handler_id()))
        })
    }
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
    /// Configured handlers turned off by a panic or a timeout, until a reload.
    handlers: BTreeSet<String>,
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
        state.plugins.contains(plugin)
            || state.hooks.iter().any(|key| key.plugin == plugin)
            || state.handlers.contains(plugin)
    }

    #[cfg(test)]
    pub(crate) fn turn_off(&self, plugin: &str) {
        self.0
            .lock()
            .expect("the disabled set is never poisoned")
            .plugins
            .insert(plugin.to_owned());
    }

    fn is_handler_off(&self, handler: &str) -> bool {
        let state = self.0.lock().expect("the disabled set is never poisoned");
        state.handlers.contains(handler)
    }

    fn turn_off_handler(&self, handler: &str) {
        self.0
            .lock()
            .expect("the disabled set is never poisoned")
            .handlers
            .insert(handler.to_owned());
    }

    /// Re-enable the configured handlers a reload replaces.
    fn clear_handlers(&self) {
        self.0
            .lock()
            .expect("the disabled set is never poisoned")
            .handlers
            .clear();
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
        plugins.len() + state.handlers.len()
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
        let begins: Begins = Arc::default();
        // A plugin's warning is the session's: it goes through the same emitter, so
        // it is in the log and on the surface like any other.
        let warnings = emitter.clone();
        let begin = Arc::clone(&begins);
        state.set_warner(Arc::new(move |plugin: &str, warning: Warning| {
            begun(&begin);
            warnings.commit(CommittedPayload::Warning {
                code: plugin.to_owned(),
                message: warning.message,
                hint: Some(warning.hint),
            });
        }));
        let notices = emitter.clone();
        let begin = Arc::clone(&begins);
        state.set_noticer(Arc::new(move |kind: NoticeKind, message: &str| {
            begun(&begin);
            notices.commit(CommittedPayload::Notice {
                kind,
                message: message.to_owned(),
                models: Vec::new(),
            });
        }));
        let records = emitter.clone();
        let begin = Arc::clone(&begins);
        state.set_recorder(Arc::new(
            move |plugin: &str, kind: &str, data: serde_json::Value| {
                begun(&begin);
                records.commit(CommittedPayload::PluginEvent {
                    plugin: plugin.to_owned(),
                    kind: kind.to_owned(),
                    data,
                });
            },
        ));
        let progress = emitter.clone();
        state.set_progress(Arc::new(move |kind: NoticeKind, message: &str| {
            progress.transient(TransientPayload::Progress {
                kind,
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
            begins,
            elicitation: Mutex::new(None),
            off: RwLock::new(HookFaults::default()),
        });
        let chain = Self { inner };
        chain.install_runner();
        chain
    }

    fn install_runner(&self) {
        self.inner.state.set_hook_runner(Some(self.runner()));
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
        let previous = self.sharing(
            read(&self.inner.points).clone(),
            read(&self.inner.timeouts).clone(),
        );
        let next = self.sharing(next_points.clone(), timeouts.clone());
        let removed = previous.without(&next);
        let added = next.without(&previous);
        *write(&self.inner.points) = next_points;
        *write(&self.inner.timeouts) = timeouts.clone();
        self.faults().clear_handlers();
        self.install_runner();
        (removed, added)
    }

    /// The hooks of the plugins that have none in `other`.
    fn without(&self, other: &Self) -> Self {
        let other_points = read(&other.inner.points);
        let theirs: BTreeSet<&str> = other_points
            .values()
            .flatten()
            .map(|entry| entry.plugin.as_str())
            .collect();
        let points = read(&self.inner.points)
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
        self.sharing(points, read(&self.inner.timeouts).clone())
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
                state: self.inner.state.clone(),
                session: self.inner.session.clone(),
                cwd: self.inner.cwd.clone(),
                emitter: self.inner.emitter.clone(),
                begins: Arc::clone(&self.inner.begins),
                elicitation: Mutex::new(
                    self.inner
                        .elicitation
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .clone(),
                ),
                off: RwLock::new(self.faults()),
            }),
        }
    }

    /// Have `begin` open the log before anything that a plugin says or records.
    pub(crate) fn begin_log_with(&self, begin: impl Fn() + Send + Sync + 'static) {
        let _ = self.inner.begins.set(Box::new(begin));
    }

    /// Hand every plugin's context the handle a command in this session gets.
    pub fn set_session_handle(&self, handle: Arc<dyn servo_agent_sdk::SessionOps>) {
        self.inner.state.set_session_handle(Some(handle));
    }

    /// The handle [`set_session_handle`](Self::set_session_handle) was given.
    pub(crate) fn session_handle(&self) -> Option<Arc<dyn servo_agent_sdk::SessionOps>> {
        self.inner.state.session()
    }

    /// Hand every plugin's context the account the session shares with its tree.
    pub(crate) fn set_spending(&self, spending: Arc<dyn servo_agent_sdk::Spending>) {
        self.inner.state.set_spending(spending);
    }

    /// Have `room` answer what every plugin may store.
    pub(crate) fn set_room(&self, room: Arc<crate::storage::Room>) {
        self.inner
            .state
            .set_storage(Arc::new(move |plugin| room.answer(plugin)));
    }

    /// Publish the session facts every plugin's context reads.
    pub fn set_view(&self, view: servo_agent_sdk::SessionView) {
        self.inner.state.set_view(view);
    }

    /// Tell every plugin's context where the session's own directory is, so each
    /// can name the directory it keeps state in.
    pub fn set_session_dir(&self, dir: Option<PathBuf>) {
        self.inner.state.set_session_dir(dir);
    }

    /// Have the processes plugins start run as the session's commands do.
    pub(crate) fn set_confinement(&self, shell: &crate::Shell) {
        let (executor, env) = shell.confinement();
        self.inner.state.set_confinement(executor, env);
    }

    /// Install the session's elicitation handler.
    pub(crate) fn set_elicitation(&self, handler: Arc<dyn ElicitationHandler>) {
        *self
            .inner
            .elicitation
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(handler);
    }

    /// The session's plugin state, for the elicitation service to read the live
    /// redaction boundary.
    pub(crate) fn session_state(&self) -> SessionState {
        self.inner.state.clone()
    }

    /// The reentrant runner a command's handle reaches this chain through.
    #[must_use]
    pub fn runner(&self) -> Arc<dyn HookRunner> {
        Arc::new(ChainRunner {
            inner: Arc::downgrade(&self.inner),
        })
    }

    /// Tell every plugin's context whether the endpoint's last answer refused a
    /// request for being longer than the model's window.
    pub fn set_rejected_for_length(&self, rejected: bool) {
        self.inner.state.set_rejected_for_length(rejected);
    }
    /// The faults this chain records, for a handle to read.
    #[must_use]
    pub fn faults(&self) -> HookFaults {
        read(&self.inner.off).clone()
    }

    /// Record faults in `shared` instead, so a handle built before the session
    /// reads what the session's chain writes. Called once, before any hook runs.
    pub fn share_faults(&mut self, shared: &HookFaults) {
        *write(&self.inner.off) = shared.clone();
    }

    /// Tell every plugin's context whether the session is closing for good.
    pub(crate) fn set_ending(&self, ending: bool) {
        self.inner.state.set_ending(ending);
    }

    /// Tell every plugin's context how the session scrubs what it records.
    pub fn set_redaction(&self, boundary: &crate::RedactionBoundary) {
        let boundary = boundary.clone();
        self.inner
            .state
            .set_redactor(Some(Arc::new(move |text: &str| boundary.redact_text(text))));
    }

    /// The session's plugin state, so a test can ask what a hook left behind.
    #[cfg(test)]
    pub(crate) fn state(&self) -> &SessionState {
        &self.inner.state
    }

    /// Whether no plugin has a hook at any point.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        read(&self.inner.points).values().all(Vec::is_empty)
    }

    /// Whether anything is registered at the point.
    ///
    /// A point nobody hooks costs nothing: the loop asks first, and only builds an
    /// event worth building — a transcript clone, a reply, an output — when the
    /// answer is yes.
    #[must_use]
    pub fn has(&self, point: HookPoint) -> bool {
        read(&self.inner.points)
            .get(&point)
            .is_some_and(|entries| !entries.is_empty())
    }

    fn entries_at(&self, point: HookPoint) -> Vec<Entry> {
        read(&self.inner.points)
            .get(&point)
            .cloned()
            .unwrap_or_default()
    }

    /// Run the configured handlers at the payload's point, in configuration
    /// order, until one of them ends the point.
    ///
    /// The plugin hooks of the point are not asked here: a caller runs them first
    /// and only observes when they let the point go on. A handler fails open. An
    /// `Err`, or an answer the point cannot carry, is reported on
    /// `hook.completed` and leaves the handler on; a panic or a timeout turns
    /// that one handler off until a reload. Every invocation commits one
    /// `hook.completed` before its verdict is acted on.
    pub async fn observe(
        &self,
        payload: HookPayload,
        cancel: Option<&CancellationToken>,
    ) -> Verdict {
        self.observe_for_model(payload, cancel).await.0
    }

    /// [`observe`](Self::observe), with what the handlers give the model to read, in the
    /// order they gave it. A handler that ends the point does not take back what one before
    /// it said, so it is the caller's to drop.
    pub(crate) async fn observe_for_model(
        &self,
        payload: HookPayload,
        cancel: Option<&CancellationToken>,
    ) -> (Verdict, Vec<HookText>) {
        let mut said = Vec::new();
        let point = payload.point;
        let payload = self.with_common(&payload);
        for entry in self.entries_at(point) {
            let Some(hook) = entry.hook.configured_hook() else {
                continue;
            };
            let identity = hook.handler_id();
            let off = self.faults();
            if off.is_hook_off(&entry.key) || off.is_handler_off(&identity) {
                continue;
            }
            let state = self.inner.state.clone();
            let ctx = HandlerCtx::new(&self.inner.cwd)
                .with_session(self.inner.session.clone())
                .with_confinement(self.inner.state.confinement())
                .with_redactor(Arc::new(move |text: &str| state.redact(text)));
            let timeout = allowed(&*hook, &entry.plugin, &read(&self.inner.timeouts));
            let started = Instant::now();
            let hook_span = self.inner.emitter.start_hook_span(point, &identity);
            let answer = tokio::select! {
                biased;
                () = cancelled(cancel) => {
                    hook_span.finish("cancelled", false, None);
                    return (Verdict::Continue, said);
                }
                answer = handlers::ask(&*hook, payload.clone(), &ctx, timeout) => answer,
            };
            let Answer {
                label,
                span,
                verdict,
                context,
            } = match answer {
                Ok(answer) => answer,
                Err(fault) => {
                    if fault.turns_off {
                        off.turn_off_handler(&identity);
                    }
                    let message = Some(fault.message.as_str());
                    self.complete(point, &identity, fault.label, started, message, &ctx);
                    hook_span.finish("fault", true, message);
                    continue;
                }
            };
            let reason = verdict.reason().map(str::to_owned);
            hook_span.finish(span, false, reason.as_deref());
            self.complete(point, &identity, label, started, reason.as_deref(), &ctx);
            said.extend(context);
            if verdict != Verdict::Continue {
                return (verdict, said);
            }
        }
        (Verdict::Continue, said)
    }

    #[allow(clippy::too_many_arguments)]
    fn complete(
        &self,
        point: HookPoint,
        handler: &str,
        outcome: &str,
        started: Instant,
        reason: Option<&str>,
        ctx: &HandlerCtx,
    ) {
        self.inner.emitter.commit(CommittedPayload::HookCompleted {
            event: point,
            handler: handler.to_owned(),
            outcome: outcome.to_owned(),
            duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            reason: reason.map(|reason| ctx.redact(reason)),
        });
    }

    async fn elicit(&self, request: ElicitationRequest) -> ElicitationOutcome {
        let handler = self
            .inner
            .elicitation
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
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
            payload.session_id = Some(self.inner.session.to_string());
        }
        if payload.cwd.is_none() {
            payload.cwd = Some(self.inner.cwd.to_string_lossy().into_owned());
        }
        payload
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
                TurnStartAnswer::Stop { reason, kind, hint } => Step::Stop { reason, kind, hint },
                _ => Step::Continue,
            },
        )
        .await
        .1
    }

    /// Tell every hook at [`HookPoint::TurnEnd`], in order.
    pub async fn run_turn_end(&self, input: TurnEndInput) -> Verdict {
        self.drive(
            HookPoint::TurnEnd,
            input,
            None,
            |hook, input, ctx| {
                let hook = hook
                    .turn_end_hook()
                    .expect("a TurnEnd entry holds a TurnEnd hook");
                Box::pin(async move { hook.call(input, &ctx).await })
            },
            |_, answer| match answer {
                TurnEndAnswer::Continue => Step::Continue,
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
        let (input, verdict, _) = self.run_user_message_for_model(input, cancel).await;
        (input, verdict)
    }

    /// [`run_user_message`](Self::run_user_message), with what the hooks have the model read
    /// after the message.
    pub(crate) async fn run_user_message_for_model(
        &self,
        input: UserMessageInput,
        cancel: Option<&CancellationToken>,
    ) -> (UserMessageInput, Verdict, AfterMessage) {
        let said: Arc<Mutex<AfterMessage>> = Arc::default();
        let hears = Arc::clone(&said);
        let asked = self.drive(
            HookPoint::UserMessage,
            input,
            cancel,
            move |hook, input, ctx| {
                let hook = hook
                    .user_message_hook()
                    .expect("a UserMessage entry holds a UserMessage hook");
                let hears = Arc::clone(&hears);
                Box::pin(async move {
                    let answer = hook.call(input, &ctx).await?;
                    if let UserMessageAnswer::Continue { patch: Some(patch) } = &answer {
                        let text = patch.context.as_ref().and_then(|text| {
                            let text = ctx.redact(text);
                            let (point, plugin) = (HookPoint::UserMessage, ctx.plugin());
                            HookText::of_plugin(point, plugin, &text, patch.quiet)
                        });
                        let mut hears = lock_all(&hears);
                        hears.notes.extend(patch.note.clone());
                        hears.reminders.extend(patch.reminder.clone());
                        hears.texts.extend(text);
                        hears.patches.push(patch.clone());
                    }
                    Ok(answer)
                })
            },
            |input, answer| match answer {
                UserMessageAnswer::Continue { patch } => {
                    apply_user_patch(input, patch);
                    Step::Continue
                }
                UserMessageAnswer::Stop { reason, patch } => {
                    apply_user_patch(input, patch);
                    Step::Stop {
                        reason,
                        kind: None,
                        hint: None,
                    }
                }
                _ => Step::Continue,
            },
        );
        let (input, verdict) = asked.await;
        let said = std::mem::take(&mut *lock_all(&said));
        (input, verdict, said)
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
                ModelRequestAnswer::Stop {
                    reason,
                    patch,
                    kind,
                    hint,
                } => {
                    apply_request_patch(input, patch);
                    Step::Stop { reason, kind, hint }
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
        let (input, _, verdict) = self.run_tool_after_annotated(input, cancel).await;
        (input, verdict)
    }

    /// [`HookChain::run_tool_after`], and what the hooks recorded about the
    /// result, each annotation named with its own hook's plugin.
    pub(crate) async fn run_tool_after_annotated(
        &self,
        input: ToolAfterInput,
        cancel: Option<&CancellationToken>,
    ) -> (ToolAfterInput, Vec<OutputAnnotation>, Verdict) {
        let ((input, annotations), verdict) = self
            .drive(
                HookPoint::ToolAfter,
                (input, Vec::<OutputAnnotation>::new()),
                cancel,
                |hook, (input, _), ctx| {
                    let plugin = hook.plugin().to_owned();
                    let hook = hook
                        .tool_after_hook()
                        .expect("a ToolAfter entry holds a ToolAfter hook");
                    Box::pin(async move { Ok((plugin, hook.call(input, &ctx).await?)) })
                },
                |(input, annotations), (plugin, answer)| match answer {
                    ToolAfterAnswer::Continue { patch } => {
                        if let Some(patch) = patch {
                            input.output.set_text(patch.text);
                            annotations.extend(patch.annotations.into_iter().map(
                                |mut annotation| {
                                    annotation.plugin.clone_from(&plugin);
                                    annotation
                                },
                            ));
                        }
                        Step::Continue
                    }
                    _ => Step::Continue,
                },
            )
            .await;
        (input, annotations, verdict)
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
        for entry in &self.entries_at(point) {
            if entry.hook.configured_hook().is_some() || self.faults().is_hook_off(&entry.key) {
                continue;
            }
            let ctx =
                self.inner
                    .state
                    .ctx(&self.inner.session, &self.inner.cwd, entry.plugin.clone());
            let timeout = read(&self.inner.timeouts)
                .get(&entry.plugin)
                .copied()
                .unwrap_or(DEFAULT_HOOK_TIMEOUT);
            let hook_span = self.inner.emitter.start_hook_span(point, &entry.plugin);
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
                Step::Stop { reason, kind, hint } => {
                    let reason = self.inner.state.redact(&reason);
                    let hint = hint.map(|hint| self.inner.state.redact(&hint));
                    hook_span.finish("stop", false, Some(&reason));
                    return (
                        input,
                        Verdict::Stop {
                            plugin: entry.plugin.clone(),
                            reason,
                            kind,
                            hint,
                        },
                    );
                }
                Step::Deny(reason) => {
                    let reason = self.inner.state.redact(&reason);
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
        // The error a hook raised can quote what it was working on.
        let message = self.inner.state.redact(&message);
        let fail_open = entry.policy == FaultPolicy::FailOpen;
        if self.faults().note_fault(&entry.key, fail_open) {
            self.inner.emitter.commit(CommittedPayload::PluginError {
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
                    kind: Some(StopKind::new(StopKind::HOOK_FAULT)),
                    hint: None,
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
            .field(
                "points",
                &read(&self.inner.points).keys().collect::<Vec<_>>(),
            )
            .field("off", &self.faults().count())
            .finish_non_exhaustive()
    }
}

/// The chain's maps are only swapped whole, so a panic elsewhere cannot leave
/// one half written and the poison carries no information.
fn read<T>(lock: &RwLock<T>) -> std::sync::RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(PoisonError::into_inner)
}

fn write<T>(lock: &RwLock<T>) -> std::sync::RwLockWriteGuard<'_, T> {
    lock.write().unwrap_or_else(PoisonError::into_inner)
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
    Stop {
        reason: String,
        kind: Option<StopKind>,
        hint: Option<String>,
    },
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

/// Whether a point can be blocked without stopping the turn.
fn can_block(point: HookPoint) -> bool {
    matches!(
        point,
        HookPoint::PreCompaction
            | HookPoint::PreTurnEnd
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

pub(crate) fn panic_message(panic: &(dyn Any + Send)) -> String {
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
