//! The hook seam: what a plugin is asked at each point of the loop, and what it
//! may answer.
//!
//! A hook is the only place a plugin sees a turn while it is happening. It is
//! called in the turn's own task, so it must not block: the point it is asked at
//! is a point the turn is waiting on. Each point has its own typed hook trait,
//! owned serializable input, and answer that carries the change the host may
//! apply.
//!
//! A user-configured handler is the other kind of hook ([`ConfiguredHook`]): it
//! sees a point as a read-only [`HookPayload`] and answers with a
//! [`HookOutcome`], and it can change nothing.

use std::any::{Any, TypeId};
use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use crate::protocol::{
    BashArgs, CallId, HookPoint, Message, ModelReply, ModelRequest, NoticeKind, OutputAnnotation,
    SessionId, SessionInfo, SessionView, StopKind, TurnId, TurnReason,
};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::executor::{ExecChild, Executor, SpawnSpec};
use crate::paths::PLUGIN_STATE_DIR;
use crate::protocol::Warning;
use crate::session::SessionOps;
use crate::spend::Spending;
use crate::storage::StorageRoom;
use crate::{Error, Result};

/// A `bash` call, as a [`HookPoint::ToolBefore`] hook sees it and may change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct BashCall {
    /// The call as the model asked for it. A hook may rewrite any of it: the
    /// command that runs is the one this holds when the last hook returns.
    pub args: BashArgs,
    /// The call this belongs to, so a hook can keep per-call state.
    ///
    /// Read it, do not change it: the id has to be the one the reply asked with, or
    /// the next request pairs a result with a call the model never made. Core keeps
    /// its own copy and records the call under that.
    pub call_id: CallId,
}

impl BashCall {
    /// The call `call_id`, running `args`.
    #[must_use]
    pub fn new(args: BashArgs, call_id: CallId) -> Self {
        Self { args, call_id }
    }
}

/// What a command produced, as a [`HookPoint::ToolAfter`] hook sees it.
///
/// `text` is what the model is told the command output. Changing it changes the
/// record only for a command whose output was kept inline: a command whose output
/// went to a file has `truncated` set, and the file, the byte count, and the line
/// count all still describe what the command actually wrote.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct BashOutput {
    pub call_id: CallId,
    /// Absent when the command was killed by a signal, or never got an exit code.
    pub exit_code: Option<i32>,
    pub signal: Option<i32>,
    pub timed_out: bool,
    pub interrupted: bool,
    pub duration_ms: u64,
    /// The output text the model reads, or the tail of it.
    pub text: String,
    /// Whether the full output is in a file rather than in `text`.
    pub truncated: bool,
    /// Where the whole output went, when it did not fit inline.
    pub output_path: Option<PathBuf>,
    /// The bytes and lines the command wrote, which is `text`'s own count unless
    /// it is truncated.
    pub output_bytes: u64,
    pub output_lines: u64,
    /// Whether the output is not text. A hook that makes it text has to say so.
    pub binary: bool,
    /// The background job the command goes on as, when it reached the default time
    /// limit. `text` is then what it printed until now, and no hook runs at its end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<String>,
}

impl BashOutput {
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        call_id: CallId,
        exit_code: Option<i32>,
        signal: Option<i32>,
        timed_out: bool,
        interrupted: bool,
        duration_ms: u64,
        text: String,
        truncated: bool,
        output_path: Option<PathBuf>,
        output_bytes: u64,
        output_lines: u64,
        binary: bool,
    ) -> Self {
        Self {
            call_id,
            exit_code,
            signal,
            timed_out,
            interrupted,
            duration_ms,
            text,
            truncated,
            output_path,
            output_bytes,
            output_lines,
            binary,
            job: None,
        }
    }

    /// The same output, of a command that goes on as background job `job`.
    #[must_use]
    pub fn with_job(mut self, job: Option<String>) -> Self {
        self.job = job;
        self
    }

    /// Replace the output the model reads, keeping the counts honest.
    ///
    /// A truncated output's counts describe the file, not the tail, and a binary
    /// output's describe bytes `text` never showed, so both are left alone:
    /// rewriting a shortened view cannot change what the command wrote.
    pub fn set_text(&mut self, text: impl Into<String>) {
        self.text = text.into();
        if !self.truncated && !self.binary {
            self.output_bytes = self.text.len() as u64;
            self.output_lines = lines_in(&self.text);
            self.binary = self.text.contains('\0');
        }
    }
}

fn lines_in(text: &str) -> u64 {
    if text.is_empty() {
        return 0;
    }
    text.lines().count() as u64
}

/// One configured handler's answer to one point, and what a hook fired from
/// inside another hook is answered with.
///
/// A plugin's own hooks answer with the typed answer of their point instead.
#[non_exhaustive]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum HookOutcome {
    /// Nothing to say: the loop carries on, with whatever the hook changed.
    #[default]
    Continue,
    /// End the turn here, without an error. Only a point in a turn can be stopped.
    Stop {
        /// Why, in the plugin's own words; it is recorded on the turn.
        reason: String,
    },
    /// Refuse the call or request about to run.
    ///
    /// Valid at [`HookPoint::ToolBefore`], [`HookPoint::PermissionRequest`], and
    /// [`HookPoint::McpElicitation`].
    Deny {
        /// Why, in the plugin's own words; it is what the model reads.
        reason: String,
    },
    /// Grant the narrow offered capability once. Valid only at permission requests.
    Allow { reason: String },
    /// Escalate to the owner. Valid only at permission and elicitation requests.
    Ask { reason: String },
    /// Stop at an operation boundary without ending the turn. At
    /// [`HookPoint::PreTurnEnd`] the turn goes on, and the model reads the reason.
    Block { reason: String },
    /// Let the event go on and give the model `text`, which it reads as this handler's and
    /// not as the owner's. Read at [`HookPoint::SessionStart`], [`HookPoint::UserMessage`],
    /// and [`HookPoint::ToolAfter`], and the same as [`Continue`](Self::Continue) elsewhere.
    Context { text: String },
}

impl HookOutcome {
    /// Whether the loop stops at this point.
    #[must_use]
    pub fn is_stop(&self) -> bool {
        matches!(self, Self::Stop { .. })
    }

    /// Whether the call is refused.
    #[must_use]
    pub fn is_deny(&self) -> bool {
        matches!(self, Self::Deny { .. } | Self::Block { .. })
    }

    /// Why the operation that a hook was asked about does not go on, when it does not. For a
    /// caller of [`fire_hook`](crate::SessionHandle::fire_hook).
    #[must_use]
    pub fn refusal(self) -> Option<String> {
        match self {
            Self::Block { reason } | Self::Deny { reason } | Self::Stop { reason } => Some(reason),
            Self::Continue | Self::Allow { .. } | Self::Ask { .. } | Self::Context { .. } => None,
        }
    }
}

/// The state one session's plugins keep, and the only source of the contexts they
/// are handed.
///
/// The host holds this and mints one context per hook, tagged with the plugin the
/// hook was registered under. A plugin is given the context and never this, and a
/// context cannot be re-tagged: [`SessionCtx::with_state`] therefore reaches the
/// entries of the plugin the host named and no other, whatever the plugin does.
#[derive(Clone, Debug, Default)]
#[cfg(any(feature = "host", test))]
pub struct SessionState {
    cells: Arc<StateMap>,
}

#[cfg(any(feature = "host", test))]
impl SessionState {
    #[cfg(any(feature = "host", test))]
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Hand every plugin's context a handle on the session the hooks run in.
    ///
    /// It is the same handle a command running in that session is given, so a hook
    /// can start a child or edit the context the way a command can. A host that has
    /// no such handle never sets one, and [`SessionCtx::session`] answers `None`.
    #[cfg(any(feature = "host", test))]
    pub fn set_session_handle(&self, session: Option<Arc<dyn SessionOps>>) {
        *lock(&self.cells.session) = session;
    }

    /// The handle [`set_session_handle`](Self::set_session_handle) was given.
    #[must_use]
    pub fn session(&self) -> Option<Arc<dyn SessionOps>> {
        lock(&self.cells.session).clone()
    }

    /// Hand every plugin's context the account the session shares with its tree.
    #[cfg(any(feature = "host", test))]
    pub fn set_spending(&self, spending: Arc<dyn Spending>) {
        *lock(&self.cells.spending) = Some(spending);
    }

    /// Hand every plugin's context the reentrant hook service.
    #[cfg(any(feature = "host", test))]
    pub fn set_hook_runner(&self, runner: Option<Arc<dyn HookRunner>>) {
        *lock(&self.cells.runner) = runner.map(Runner);
    }

    /// What the session's commands run in now, as [`SessionCtx::confinement`] has it.
    #[must_use]
    pub fn confinement(&self) -> Option<Confinement> {
        lock(&self.cells.confinement).clone()
    }

    /// `text` with what the host would scrub from it removed. Without a
    /// redactor the text comes back unchanged.
    #[must_use]
    #[cfg(any(feature = "host", test))]
    pub fn redact(&self, text: &str) -> String {
        self.cells.redact(text)
    }

    /// Record the session's own directory in the store, or that the host has none
    /// to give.
    ///
    /// The host sets it once, when it builds the chain, so a hook reads where its
    /// plugin keeps this session's state through [`SessionCtx::plugin_dir`].
    #[cfg(any(feature = "host", test))]
    pub fn set_session_dir(&self, dir: Option<PathBuf>) {
        *lock(&self.cells.session_dir) = dir;
    }

    /// Say which folder the session has whose work a new one goes on with.
    #[cfg(any(feature = "host", test))]
    pub fn set_handed_off_dir(&self, dir: Option<PathBuf>) {
        *lock(&self.cells.handed_off_dir) = dir;
    }

    /// Say what the processes a plugin starts through [`SessionCtx::spawn`] run in: the
    /// executor of the session's commands, and the environment those have.
    ///
    /// The host sets it again when a reload replaces either.
    #[cfg(any(feature = "host", test))]
    pub fn set_confinement(&self, executor: Arc<dyn Executor>, env: Vec<(String, String)>) {
        *lock(&self.cells.confinement) = Some(Confinement::new(executor, env));
    }

    /// Say where a plugin's warnings go: called with the plugin's id and warning.
    #[cfg(any(feature = "host", test))]
    pub fn set_warner(&self, warner: WarnFn) {
        *lock(&self.cells.warner) = Some(Warner(warner));
    }

    /// Say where a plugin's notices go: called with the kind and the text.
    #[cfg(any(feature = "host", test))]
    pub fn set_noticer(&self, noticer: NoticeFn) {
        *lock(&self.cells.noticer) = Some(Noticer(noticer));
    }

    /// Say where the records that a plugin writes go: called with its id, the kind, and
    /// the data.
    #[cfg(any(feature = "host", test))]
    pub fn set_recorder(&self, recorder: RecordFn) {
        *lock(&self.cells.recorder) = Some(Recorder(recorder));
    }

    /// Say where a plugin's progress goes: called with the kind and the text.
    #[cfg(any(feature = "host", test))]
    pub fn set_progress(&self, progress: NoticeFn) {
        *lock(&self.cells.progress) = Some(Noticer(progress));
    }

    /// Say how the host scrubs text it is about to record, or that it does not.
    ///
    /// The host sets it when the session gets its redaction boundary and again when
    /// a reload replaces the boundary, so [`SessionCtx::redact`] always uses the one
    /// the session records with.
    #[cfg(any(feature = "host", test))]
    pub fn set_redactor(&self, redactor: Option<RedactFn>) {
        *lock(&self.cells.redactor) = redactor.map(Scrubber);
    }

    /// Say who answers what a plugin may do about the files it keeps of this session.
    #[cfg(any(feature = "host", test))]
    pub fn set_storage(&self, storage: StorageFn) {
        *lock(&self.cells.storage) = Some(Storage(storage));
    }

    /// Replace every fact a hook reads about the session.
    ///
    /// The host publishes one consistent view at start, on a model switch, and
    /// when a reply lands, so a hook never sees half of a change.
    #[cfg(any(feature = "host", test))]
    pub fn set_view(&self, view: SessionView) {
        *lock(&self.cells.view) = view;
    }

    /// Record whether the endpoint's last answer refused the request for being
    /// longer than the model's window.
    ///
    /// The host sets it when such a failure ends a turn and clears it once the
    /// next reply has been through the `model.response` hooks, so that hook can
    /// still see the failure the reply recovers from. It is the cheap way for a
    /// hook to read what [`ContextInfo::rejected_for_length`](crate::ContextInfo)
    /// says: the handle's `context` copies the session's whole history.
    #[cfg(any(feature = "host", test))]
    pub fn set_rejected_for_length(&self, rejected: bool) {
        self.cells
            .rejected_for_length
            .store(rejected, Ordering::Relaxed);
    }

    /// Record whether the session is closing for good, so a `SessionEnd`
    /// hook that is also called when a reload removes its plugin can tell the
    /// two apart.
    #[cfg(any(feature = "host", test))]
    pub fn set_ending(&self, ending: bool) {
        self.cells.ending.store(ending, Ordering::Release);
    }

    /// The context `plugin` is handed for this session.
    ///
    /// The host calls this before every hook, so a plugin that is handed a context
    /// twice sees what it left.
    #[must_use]
    #[cfg(any(feature = "host", test))]
    pub fn ctx(&self, id: &SessionId, cwd: &Path, plugin: impl Into<String>) -> SessionCtx {
        SessionCtx {
            id: id.clone(),
            cwd: cwd.to_path_buf(),
            plugin: plugin.into(),
            state: Arc::clone(&self.cells),
        }
    }
}

/// What a hook is given besides the event itself.
#[derive(Clone)]
pub struct SessionCtx {
    id: SessionId,
    cwd: PathBuf,
    plugin: String,
    state: Arc<StateMap>,
}

impl SessionCtx {
    /// The id of the session the hook is running in.
    #[must_use]
    pub fn session_id(&self) -> &SessionId {
        &self.id
    }

    /// The directory the session was started in.
    #[must_use]
    pub fn cwd(&self) -> &Path {
        &self.cwd
    }

    /// What the host has published about the session right now.
    #[must_use]
    pub fn info(&self) -> SessionView {
        let mut view = lock(&self.state.view).clone();
        view.context_window = view.context_window.filter(|tokens| *tokens > 0);
        view
    }

    /// Whether the endpoint's last answer refused the request for being longer
    /// than the model's window. See [`SessionState::set_rejected_for_length`].
    #[must_use]
    pub fn rejected_for_length(&self) -> bool {
        self.state.rejected_for_length.load(Ordering::Relaxed)
    }

    /// `text` with what the host would scrub from it removed: the session's
    /// secrets and anything its redactor recognises as one.
    ///
    /// A hook sees a call's arguments as they will run, credentials included,
    /// while the host scrubs only the copy it records. A plugin that keeps any of
    /// that text itself, such as a label in its own store, passes it through here
    /// first. It is synchronous and cheap. Without a redactor, which is a session
    /// whose secrets plugin is off or a host that never set one, the text comes
    /// back unchanged, so the call is never a reason to refuse to work.
    #[must_use]
    pub fn redact(&self, text: &str) -> String {
        self.state.redact(text)
    }

    /// Where this plugin keeps this session's state: `<session>/plugins/<plugin>`.
    ///
    /// The directory is not created, so a plugin makes it before it writes. The
    /// `macos` executor write-protects the parent, which is what lets a plugin
    /// trust what it finds here: the commands the model runs cannot have edited
    /// it. Absent when the host has no session directory to give, as in a test
    /// that never set one.
    #[must_use]
    pub fn plugin_dir(&self) -> Option<PathBuf> {
        lock(&self.state.session_dir)
            .as_ref()
            .map(|dir| dir.join(PLUGIN_STATE_DIR).join(&self.plugin))
    }

    /// Where this plugin kept the state of the session that handed its work off to this one.
    ///
    /// Only until this session is resumed, so a plugin takes what it needs as soon as it hears
    /// of the session. The other one can still run, so nothing there may be changed that it
    /// writes itself.
    #[must_use]
    pub fn handed_off_dir(&self) -> Option<PathBuf> {
        lock(&self.state.handed_off_dir)
            .as_ref()
            .map(|dir| dir.join(PLUGIN_STATE_DIR).join(&self.plugin))
    }

    /// Whether the session's commands run in a sandbox, and so what
    /// [`spawn`](Self::spawn) starts. Not when the host has no executor to give.
    #[must_use]
    pub fn is_sandboxed(&self) -> bool {
        lock(&self.state.confinement)
            .as_ref()
            .is_some_and(|confinement| confinement.executor.info().sandboxed)
    }

    /// Start a process where the session's commands run, confined as they are.
    ///
    /// It has the environment of those commands, with what `spec` says on top. The folder
    /// that [`SpawnSpec::own_state`] names is writable for it besides, which no command of
    /// the model can ask for. It has to exist inside [`plugin_dir`](Self::plugin_dir), and
    /// to be named by its real path.
    ///
    /// Nothing ends the process but the caller, and nothing it prints is recorded.
    ///
    /// # Errors
    ///
    /// The host has no executor to give, `own_state` is not a folder of this plugin's state,
    /// or the process could not start.
    pub async fn spawn(&self, spec: SpawnSpec) -> Result<Box<dyn ExecChild>> {
        if let Some(own) = &spec.own_state {
            let plugin = self.plugin_dir().and_then(|dir| dir.canonicalize().ok());
            // Through no link, which could lead to a folder that is not the plugin's.
            let inside = own.canonicalize().is_ok_and(|real| {
                real == *own
                    && real.is_dir()
                    && plugin.is_some_and(|dir| real != dir && real.starts_with(dir))
            });
            if !inside {
                return Err(Error::Invalid(format!(
                    "{} is not a folder in the state of the {} plugin",
                    own.display(),
                    self.plugin
                )));
            }
        }
        let Some(confinement) = self.confinement() else {
            return Err(Error::Invalid(
                "this session has nothing to run a process in".to_owned(),
            ));
        };
        confinement.start(spec).await
    }

    /// What the session's commands run in now. A reload can replace it, so a plugin asks
    /// each time it starts something. `None` when the host has no executor to give.
    #[must_use]
    pub fn confinement(&self) -> Option<Confinement> {
        lock(&self.state.confinement).clone()
    }

    /// What this plugin may do about the files it lists as [`Extra`](crate::Extra)s and
    /// keeps for this session.
    ///
    /// Ask before writing more of them. After [`StorageRoom::Trim`], drop the oldest and
    /// ask again, also when there was nothing to drop: the host then makes room elsewhere,
    /// or says to stop. An open session is one that only its plugins can drop files from.
    ///
    /// It measures files on the disk, so call it where blocking is fine and not in an
    /// async task. A host that sets no limit always answers [`StorageRoom::Free`].
    #[must_use]
    pub fn storage(&self) -> StorageRoom {
        let storage = lock(&self.state.storage).clone();
        storage.map_or(StorageRoom::Free, |storage| (storage.0)(&self.plugin))
    }

    /// The session the hooks run in, as a command running there would hold it.
    ///
    /// Absent when the host has no handle to give. A hook runs in the session's own
    /// turn, so the handle is a [`SessionOps`], which cannot drive the session;
    /// `spawn`, `context`, and `edit_context` work.
    #[must_use]
    pub fn session(&self) -> Option<Arc<dyn SessionOps>> {
        lock(&self.state.session).clone()
    }

    /// What the session, everything below it, and the sessions above it have spent,
    /// and the limits on that. Absent when the host keeps no such account.
    #[must_use]
    pub fn spending(&self) -> Option<Arc<dyn Spending>> {
        lock(&self.state.spending).clone()
    }

    /// Fire another hook point from inside this plugin's hook without going
    /// through the session mailbox, which would refuse the reentrant call.
    pub async fn fire_hook(&self, payload: HookPayload) -> HookOutcome {
        let runner = lock(&self.state.runner).clone();
        match runner {
            Some(Runner(runner)) => runner.fire(payload).await,
            None => HookOutcome::Continue,
        }
    }

    /// Ask the session to resolve an MCP elicitation reentrantly.
    pub async fn elicit(&self, request: ElicitationRequest) -> ElicitationOutcome {
        let runner = lock(&self.state.runner).clone();
        match runner {
            Some(Runner(runner)) => runner.elicit(request).await,
            None => ElicitationOutcome::declined("policy", Some("no_owner".to_owned())),
        }
    }

    /// Tell the person something about this plugin's work, as a `warning` the log
    /// records, [redacted](Self::redact). Dropped when the host has nowhere to put it.
    pub fn warn(&self, message: &str, hint: &str) {
        let warner = lock(&self.state.warner).clone();
        if let Some(warner) = warner {
            let warning = Warning::new(self.redact(message), self.redact(hint));
            (warner.0)(&self.plugin, warning);
        }
    }

    /// Tell the person something worth noting that needs no action, recorded
    /// as a `session.notice`, [redacted](Self::redact). Dropped when the host has
    /// nowhere to put it.
    pub fn notice(&self, kind: NoticeKind, message: &str) {
        let noticer = lock(&self.state.noticer).clone();
        if let Some(noticer) = noticer {
            (noticer.0)(kind, &self.redact(message));
        }
    }

    /// Keep a record of this plugin's in the log, as a `plugin.event`.
    ///
    /// The model never reads it, and a surface that does not know the `kind` shows
    /// nothing. `data` holds facts about what was done, such as ids, and never text that
    /// somebody else wrote or a secret: it is written as it is. Dropped when the host has
    /// nowhere to put it.
    pub fn record(&self, kind: &str, data: serde_json::Value) {
        let recorder = lock(&self.state.recorder).clone();
        if let Some(recorder) = recorder {
            (recorder.0)(&self.plugin, kind, data);
        }
    }

    /// Tell the person what this plugin is busy with now, for as long as it is.
    ///
    /// Nothing is recorded. A surface shows it, [redacted](Self::redact), until a
    /// [`notice`](Self::notice) of the same kind, or a [`warn`](Self::warn), says how
    /// it went. Dropped when the host has nowhere to put it.
    pub fn progress(&self, kind: NoticeKind, message: &str) {
        let progress = lock(&self.state.progress).clone();
        if let Some(progress) = progress {
            (progress.0)(kind, &self.redact(message));
        }
    }

    /// Whether this `SessionEnd` belongs to a session closing for good rather
    /// than a reload removing the plugin that registered the hook.
    ///
    /// The host sets it before the session-end hooks of a real close. A reload
    /// that drops a plugin runs that plugin's `SessionEnd` while this is false,
    /// so a hook that owns session-scoped cleanup can leave live state alone.
    #[must_use]
    pub fn session_ending(&self) -> bool {
        self.state.ending.load(Ordering::Acquire)
    }

    /// The id of the plugin this context is tagged with.
    #[must_use]
    pub fn plugin(&self) -> &str {
        &self.plugin
    }

    /// Keep something across the hooks of one session.
    ///
    /// The value is created on first use and kept for the life of the session, so
    /// a hook that counts calls or remembers a file does not have to re-derive it.
    /// A plugin never sees another plugin's value, even of the same type.
    ///
    /// The closure runs with the value locked: awaiting inside it would hold the
    /// lock across a suspension, which is why the guard never outlives the call.
    ///
    /// A panic inside the closure, or in the value's own `Default`, leaves the
    /// session's state usable: the map is only ever locked for a lookup or an
    /// insert of one cell, and a poisoned lock is taken over rather than raised,
    /// because the alternative is one plugin's panic ending every plugin's state.
    pub fn with_state<T, R>(&self, f: impl FnOnce(&mut T) -> R) -> R
    where
        T: Any + Default + Send + Sync,
    {
        let key = (self.plugin.clone(), TypeId::of::<T>());
        let known = lock(&self.state.cells).get(&key).cloned();
        let cell = match known {
            Some(cell) => cell,
            None => {
                // Made before the map is locked again: a `Default` that panics
                // must not take the map it was being stored in with it.
                let fresh: Arc<dyn Any + Send + Sync> = Arc::new(Mutex::new(T::default()));
                Arc::clone(lock(&self.state.cells).entry(key).or_insert(fresh))
            }
        };
        let typed = cell
            .downcast::<Mutex<T>>()
            .expect("the cell is keyed by its own type");
        f(&mut lock(&typed))
    }
}

/// A lock a panic elsewhere cannot make unusable.
///
/// Neither lock here guards an invariant a panic can break: the map is a keyed
/// lookup, and a value is the plugin's own. Taking the guard over keeps a hook
/// that panicked from ending the state of every other hook for the session.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl fmt::Debug for SessionCtx {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionCtx")
            .field("session_id", &self.id)
            .field("cwd", &self.cwd)
            .field("plugin", &self.plugin)
            .finish_non_exhaustive()
    }
}

/// The state every plugin kept in one session, keyed by plugin and type.
#[derive(Debug, Default)]
struct StateMap {
    cells: Mutex<BTreeMap<(String, TypeId), Arc<dyn Any + Send + Sync>>>,
    /// The session facts every hook shares: the model, its API and window, the
    /// last reply's usage, and the session's depth.
    view: Mutex<SessionView>,
    /// Whether the last answer refused the request for its length, shared for
    /// the same reason: it is the session's fact, not any plugin's.
    rejected_for_length: AtomicBool,
    /// The handle a hook may use on its own session, when the host gave one.
    session: Mutex<Option<Arc<dyn SessionOps>>>,
    /// What the session's tree has spent, when the host keeps count.
    spending: Mutex<Option<Arc<dyn Spending>>>,
    /// Reentrant hook and elicitation service, when the host gave one.
    runner: Mutex<Option<Runner>>,
    /// The session's own directory, from which each plugin's is named.
    session_dir: Mutex<Option<PathBuf>>,
    handed_off_dir: Mutex<Option<PathBuf>>,
    /// What the processes a plugin starts run in.
    confinement: Mutex<Option<Confinement>>,
    /// Where a plugin's warnings go.
    warner: Mutex<Option<Warner>>,
    /// Where a plugin's notices go.
    noticer: Mutex<Option<Noticer>>,
    /// Where what a plugin is busy with now goes.
    progress: Mutex<Option<Noticer>>,
    /// Where a plugin's records go.
    recorder: Mutex<Option<Recorder>>,
    /// How the host scrubs text it records.
    redactor: Mutex<Option<Scrubber>>,
    /// Whether the session is closing for good.
    ending: AtomicBool,
    /// How much more a plugin may store.
    storage: Mutex<Option<Storage>>,
}

impl StateMap {
    fn redact(&self, text: &str) -> String {
        let redactor = lock(&self.redactor).clone();
        match redactor {
            Some(Scrubber(redact)) => redact(text),
            None => text.to_owned(),
        }
    }
}

/// The executor of a session's commands, and the environment those have.
///
/// What a project brings runs in it, so that it can do no more than a command of the model.
#[derive(Clone)]
pub struct Confinement {
    executor: Arc<dyn Executor>,
    env: Vec<(String, String)>,
}

impl Confinement {
    /// What starts programs with `executor`, in the environment `env`.
    #[must_use]
    pub fn new(executor: Arc<dyn Executor>, env: Vec<(String, String)>) -> Self {
        Self { executor, env }
    }

    /// The same, with only the variables of the environment that `keep` says yes to. What
    /// a [`SpawnSpec`] adds is not asked about.
    #[must_use]
    pub fn with_env_of(mut self, keep: impl Fn(&str) -> bool) -> Self {
        self.env.retain(|(name, _)| keep(name));
        self
    }

    /// Whether a sandbox holds what this starts.
    #[must_use]
    pub fn is_sandboxed(&self) -> bool {
        self.executor.info().sandboxed
    }

    /// Whether the project is [held](crate::SessionOps::hold_project), so that what this starts
    /// now can never change it.
    #[must_use]
    pub fn is_held(&self) -> bool {
        self.executor.is_held()
    }

    /// Whether a process of this one can do and sees exactly what one of `other` does.
    #[must_use]
    pub fn is_like(&self, other: &Self) -> bool {
        self.env == other.env && self.executor.posture() == other.executor.posture()
    }

    /// Start a process as the session's commands are, with the environment of those and
    /// what `spec` says on top. Nothing ends it but the caller.
    ///
    /// # Errors
    ///
    /// `spec` asks for a folder of a plugin's state, which only [`SessionCtx::spawn`] can
    /// give, or for ports, or the process could not start.
    pub async fn spawn(&self, spec: SpawnSpec) -> Result<Box<dyn ExecChild>> {
        if spec.own_state.is_some() {
            return Err(Error::Invalid(
                "only a session gives a process a folder of a plugin's state".to_owned(),
            ));
        }
        self.start(spec).await
    }

    async fn start(&self, mut spec: SpawnSpec) -> Result<Box<dyn ExecChild>> {
        if !spec.listen.is_empty() {
            return Err(Error::Invalid(
                "a plugin's own process cannot be given local ports to listen on".to_owned(),
            ));
        }
        let own = std::mem::take(&mut spec.env);
        spec.env = self
            .env
            .iter()
            .filter(|(name, _)| !own.iter().any(|(replaced, _)| replaced == name))
            .chain(own.iter())
            .cloned()
            .collect();
        self.executor.prepare().await;
        self.executor.spawn(spec)
    }
}

impl fmt::Debug for Confinement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Confinement")
            .field("executor", &self.executor.id())
            .finish_non_exhaustive()
    }
}

/// How the host takes a plugin's warning: the plugin's id, then the warning.
pub type WarnFn = Arc<dyn Fn(&str, Warning) + Send + Sync>;

/// How the host takes a plugin's notice: the kind, then the text.
pub type NoticeFn = Arc<dyn Fn(NoticeKind, &str) + Send + Sync>;

/// Where a plugin's records go: its id, the kind, and the data.
pub type RecordFn = Arc<dyn Fn(&str, &str, serde_json::Value) + Send + Sync>;

/// How the host scrubs one piece of text of what the session must not record.
pub type RedactFn = Arc<dyn Fn(&str) -> String + Send + Sync>;

/// How the host answers what the plugin with this id may do about the files it keeps.
pub type StorageFn = Arc<dyn Fn(&str) -> StorageRoom + Send + Sync>;

/// The host's answer about storage, which has no useful `Debug` of its own.
#[derive(Clone)]
struct Storage(StorageFn);

impl fmt::Debug for Storage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Storage")
    }
}

/// The host's scrubber, which has no useful `Debug` of its own.
#[derive(Clone)]
struct Scrubber(RedactFn);

impl fmt::Debug for Scrubber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Scrubber")
    }
}

/// A plugin's warning channel, which has no useful `Debug` of its own.
#[derive(Clone)]
struct Warner(WarnFn);

impl fmt::Debug for Warner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Warner")
    }
}

/// Where a plugin's records go, which has no useful `Debug` of its own.
#[derive(Clone)]
struct Recorder(RecordFn);

impl fmt::Debug for Recorder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Recorder")
    }
}

/// A plugin's notice channel, which has no useful `Debug` of its own.
#[derive(Clone)]
struct Noticer(NoticeFn);

impl fmt::Debug for Noticer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Noticer")
    }
}

#[derive(Clone)]
struct Runner(Arc<dyn HookRunner>);

impl fmt::Debug for Runner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Runner")
    }
}

/// The owned, serializable event a configured handler or a reentrant hook sees.
///
/// Fields not meaningful at a point are absent from its JSON. The
/// `hook_event_name` field is the [`HookPoint`] wire name and is always present.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HookPayload {
    #[serde(rename = "hook_event_name")]
    pub point: HookPoint,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depth: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_policy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contribution: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_input: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_output: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signal: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timed_out: Option<bool>,
    /// The background job that a command which reached the default time limit goes on as.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens_before: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaced: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removed_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_cache: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offer: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_changed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_schema: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepted_fields: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_by: Option<Value>,
    /// The text of the reply that is about to end the turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
    /// How often a hook already kept the turn going.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continued: Option<u32>,
}

/// Why a worktree is made.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorktreeSource {
    /// The owner asked for it, with the name and the branch when they gave one.
    Owner(Option<(String, String)>),
    /// A session is to work in one of its own.
    Session,
}

impl HookPayload {
    /// What [`HookPoint::WorktreeCreate`] says: the folder and the repository that a worktree
    /// is made from, and its name and branch when the owner asked for one.
    #[must_use]
    pub fn worktree_create(made: WorktreeSource, cwd: &Path, root: Option<&Path>) -> Self {
        let mut payload = Self::new(HookPoint::WorktreeCreate);
        let (source, named) = match made {
            WorktreeSource::Owner(named) => ("manual", named),
            WorktreeSource::Session => ("auto", None),
        };
        payload.source = Some(source.to_owned());
        payload.cwd = Some(cwd.display().to_string());
        payload.root = root.map(|root| root.display().to_string());
        (payload.name, payload.branch) = named.unzip();
        payload
    }

    /// What [`HookPoint::WorktreeRemove`] says: the worktree at `path` goes, which `cwd`
    /// asked for.
    #[must_use]
    pub fn worktree_remove(
        path: &Path,
        cwd: &Path,
        root: Option<&Path>,
        branch: Option<&str>,
    ) -> Self {
        let mut payload = Self::new(HookPoint::WorktreeRemove);
        payload.path = Some(path.display().to_string());
        payload.cwd = Some(cwd.display().to_string());
        payload.root = root.map(|root| root.display().to_string());
        payload.branch = branch.map(str::to_owned);
        payload
    }

    #[must_use]
    pub fn new(point: HookPoint) -> Self {
        Self {
            point,
            session_id: None,
            source: None,
            cwd: None,
            root: None,
            branch: None,
            name: None,
            path: None,
            depth: None,
            approval_policy: None,
            contribution: None,
            kind: None,
            bytes: None,
            truncated: None,
            prompt: None,
            turn_id: None,
            reason: None,
            call_id: None,
            tool_name: None,
            tool_input: None,
            tool_output: None,
            exit_code: None,
            signal: None,
            timed_out: None,
            job: None,
            output_path: None,
            trigger: None,
            tokens_before: None,
            replaced: None,
            merged: None,
            removed_bytes: None,
            summary_bytes: None,
            prompt_cache: None,
            approval_id: None,
            detail: None,
            offer: None,
            from: None,
            to: None,
            reasoning_changed: None,
            server: None,
            request_id: None,
            mode: None,
            message: None,
            requested_schema: None,
            url: None,
            action: None,
            accepted_fields: None,
            stopped_by: None,
            answer: None,
            continued: None,
        }
    }

    /// The text a configured handler's matcher searches, chosen by point.
    #[must_use]
    pub fn subject(&self) -> String {
        match self.point {
            HookPoint::Headless => self.approval_policy.clone(),
            HookPoint::InstructionsLoaded => self.path.clone(),
            HookPoint::SessionStart | HookPoint::SessionEnd | HookPoint::Interrupt => {
                self.source.clone().or_else(|| self.reason.clone())
            }
            HookPoint::UserMessage => self.prompt.clone(),
            HookPoint::PreTurnEnd => self.answer.clone(),
            HookPoint::TurnEnd => self.reason.clone(),
            HookPoint::ToolBefore | HookPoint::ToolAfter => self.tool_name.clone(),
            HookPoint::PreCompaction | HookPoint::PostCompaction => self.trigger.clone(),
            HookPoint::PermissionRequest => self.kind.clone(),
            HookPoint::WorktreeCreate => self
                .name
                .clone()
                .or_else(|| (self.source.as_deref() == Some("auto")).then(|| "auto".to_owned())),
            HookPoint::WorktreeRemove => self.path.clone(),
            HookPoint::PreModelSwitch | HookPoint::PostModelSwitch => model_label(self.to.as_ref()),
            HookPoint::McpElicitation | HookPoint::McpElicitationResult => self.server.clone(),
            _ => self
                .name
                .clone()
                .or_else(|| self.tool_name.clone())
                .or_else(|| self.contribution.clone()),
        }
        .unwrap_or_default()
    }
}

fn model_label(model: Option<&Value>) -> Option<String> {
    let model = model?.as_object()?;
    let provider = model.get("provider")?.as_str()?;
    let name = model.get("model")?.as_str()?;
    Some(format!("{provider}/{name}"))
}

/// An MCP elicitation request offered to a hook or the owner.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ElicitationRequest {
    pub server: String,
    pub request_id: String,
    pub mode: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_schema: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

impl ElicitationRequest {
    /// A request with no schema and no URL.
    #[must_use]
    pub fn new(
        server: impl Into<String>,
        request_id: impl Into<String>,
        mode: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            server: server.into(),
            request_id: request_id.into(),
            mode: mode.into(),
            message: message.into(),
            requested_schema: None,
            url: None,
        }
    }

    with_fields!(
        with_requested_schema => requested_schema: Option<Value>,
        with_url => url: Option<String>,
    );
}

/// The resolution of an MCP elicitation.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ElicitationOutcome {
    pub action: String,
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl ElicitationOutcome {
    #[must_use]
    pub fn accepted(source: impl Into<String>, content: Option<Value>) -> Self {
        Self {
            action: "accept".to_owned(),
            source: source.into(),
            content,
            reason: None,
        }
    }

    #[must_use]
    pub fn declined(source: impl Into<String>, reason: Option<String>) -> Self {
        Self {
            action: "decline".to_owned(),
            source: source.into(),
            content: None,
            reason,
        }
    }

    #[must_use]
    pub fn cancelled(source: impl Into<String>, reason: Option<String>) -> Self {
        Self {
            action: "cancel".to_owned(),
            source: source.into(),
            content: None,
            reason,
        }
    }
}

/// Reentrant hook and elicitation services a plugin can reach from inside a hook.
#[async_trait]
pub trait HookRunner: Send + Sync {
    async fn fire(&self, payload: HookPayload) -> HookOutcome;
    async fn elicit(&self, request: ElicitationRequest) -> ElicitationOutcome;

    /// Whether an enabled hook may run at `point`.
    ///
    /// A host uses this to avoid naming a session before firing a hook that has
    /// nothing to run. A runner that does not know its registrations assumes it may.
    fn runs_at(&self, _point: HookPoint) -> bool {
        true
    }

    /// Whether `plugin` is loaded with a hook of its own. A runner that does not know its
    /// registrations assumes it is.
    fn has_hooks_of(&self, _plugin: &str) -> bool {
        true
    }

    /// The context that the hooks of `plugin` get.
    fn plugin_ctx(&self, _plugin: &str) -> Option<SessionCtx> {
        None
    }
}

/// Why a session ended, as [`HookPoint::SessionEnd`] reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum EndReason {
    /// The frontend finished with it.
    Completed,
    /// The turn was cancelled.
    Interrupted,
    /// The session ended on an error.
    Error,
}

impl EndReason {
    /// The wire name, in the shape the log spells reasons.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Interrupted => "interrupted",
            Self::Error => "error",
        }
    }
}

/// What the host does when a hook faults.
///
/// A fault is an `Err`, a panic, a timeout, or an answer the point cannot honour.
/// A cancellation is not a fault: it discards the scratch copy and returns
/// `Continue`, leaving the caller's cancellation check to decide the turn.
/// Either way the hook's changes to the event are discarded: a hook writes to a
/// scratch copy, and only a valid `Continue`, `Stop`, or `Deny` is committed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum FaultPolicy {
    /// Keep enforcement: end the action at points that can end it (`Stop` at a
    /// turn point, `Deny` at `ToolBefore`), and at every other point leave the
    /// hook active and discard its change. The hook is not turned off.
    FailClosed,
    /// Turn this hook off for the rest of the session and carry on, so an
    /// observer or bookkeeping hook cannot take a turn down.
    #[default]
    FailOpen,
}

/// Where a hook runs in its point's chain.
///
/// Four named phases replace magic numbers, distinct from the manifest's
/// [`PluginPriority`](crate::PluginPriority), because the two order different
/// things. Lower phases run first; ties break by plugin id, then registration
/// order.
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum HookPhase {
    /// Before ordinary hooks: redaction and input reshaping.
    Early,
    /// The default.
    #[default]
    Normal,
    /// After ordinary hooks: accounting and throttling.
    Late,
    /// Last: observers and snapshots that read the final result.
    Last,
}

impl HookPhase {
    /// The lowercase name shown in listings.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Early => "early",
            Self::Normal => "normal",
            Self::Late => "late",
            Self::Last => "last",
        }
    }
}

impl fmt::Display for HookPhase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The session is about to run its first turn.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct SessionStartInput {
    pub session: SessionInfo,
}

impl SessionStartInput {
    #[must_use]
    pub fn new(session: SessionInfo) -> Self {
        Self { session }
    }
}

/// The session is over.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct SessionEndInput {
    pub session: SessionInfo,
    pub reason: EndReason,
}

impl SessionEndInput {
    #[must_use]
    pub fn new(session: SessionInfo, reason: EndReason) -> Self {
        Self { session, reason }
    }
}

/// A turn is starting, with the transcript the next request would send.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct TurnStartInput {
    pub turn: TurnId,
    pub messages: Vec<Message>,
}

impl TurnStartInput {
    #[must_use]
    pub fn new(turn: TurnId, messages: Vec<Message>) -> Self {
        Self { turn, messages }
    }
}

/// A turn has ended, whatever it ended as.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct TurnEndInput {
    pub turn: TurnId,
    pub reason: TurnReason,
}

impl TurnEndInput {
    #[must_use]
    pub fn new(turn: TurnId, reason: TurnReason) -> Self {
        Self { turn, reason }
    }
}

/// The input about to be committed as a user message: the one that opens the
/// turn, or one steered into it while it runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct UserMessageInput {
    pub input: String,
    /// Where it came from, such as an issue or an email, when it is not the owner's own
    /// words. It is then never evidence that the owner asked for something.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// What the owner typed. `input` can hold more, such as a file they mentioned or the text
    /// of a skill, which somebody else may have written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub typed: Option<String>,
}

impl UserMessageInput {
    #[must_use]
    pub fn new(input: impl Into<String>) -> Self {
        Self {
            input: input.into(),
            from: None,
            typed: None,
        }
    }

    /// The same input, for which the owner typed `typed`.
    #[must_use]
    pub fn with_typed(mut self, typed: impl Into<String>) -> Self {
        self.typed = Some(typed.into());
        self
    }

    /// The same input, which came `from` somewhere else than its owner.
    #[must_use]
    pub fn with_from(mut self, from: Option<String>) -> Self {
        self.from = from;
        self
    }
}

/// The request about to be encoded and sent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ModelRequestInput {
    pub request: ModelRequest,
}

impl ModelRequestInput {
    #[must_use]
    pub fn new(request: ModelRequest) -> Self {
        Self { request }
    }
}

/// The reply that came back, before its calls run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ModelResponseInput {
    pub reply: ModelReply,
}

impl ModelResponseInput {
    #[must_use]
    pub fn new(reply: ModelReply) -> Self {
        Self { reply }
    }
}

/// A `bash` call that is about to run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ToolBeforeInput {
    pub call: BashCall,
}

impl ToolBeforeInput {
    #[must_use]
    pub fn new(call: BashCall) -> Self {
        Self { call }
    }
}

/// What a `bash` call produced, before it is recorded.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ToolAfterInput {
    pub output: BashOutput,
}

impl ToolAfterInput {
    #[must_use]
    pub fn new(output: BashOutput) -> Self {
        Self { output }
    }
}

/// A change a hook returns for the input about to be committed as a user
/// message. The host applies it only when the hook's answer is valid.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct UserMessagePatch {
    pub input: String,
    /// What the model reads after the message as a note of Servo's, for what a plugin that
    /// ships with Servo knows itself. The model takes it at its word, so nothing goes in it
    /// that somebody else wrote; that is what `context` is for. A surface shows nothing of
    /// it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// The same, for what the model only has to have read: it is not sent again while the
    /// model still has it word for word.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reminder: Option<String>,
    /// What the model reads after the message, as words that nobody vouches for: between two
    /// lines which say that they are not the owner's. It is there only when the message is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
    /// Whether only the model needs the `context`, because the person sees what it is about
    /// in another way. A surface shows no line for it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quiet: bool,
    /// Runs once the texts above are in the conversation.
    #[serde(skip)]
    told: Option<WhenTold>,
}

type ToldFn = Box<dyn FnOnce() + Send>;

/// What a hook does once the model is told what its patch says.
#[derive(Clone)]
struct WhenTold(Arc<Mutex<Option<ToldFn>>>);

impl fmt::Debug for WhenTold {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("WhenTold")
    }
}

impl PartialEq for WhenTold {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for WhenTold {}

impl UserMessagePatch {
    #[must_use]
    pub fn new(input: impl Into<String>) -> Self {
        Self {
            input: input.into(),
            note: None,
            reminder: None,
            context: None,
            quiet: false,
            told: None,
        }
    }

    /// Have `then` run once the message was taken and the model is told the note, the
    /// reminder, and the context with it.
    ///
    /// A message can still be refused after a hook answered: by a configured handler, by a
    /// limit, or because the owner interrupts. Then nothing of the patch is told and `then`
    /// never runs. So a hook that says something once forgets it here, not in its answer.
    /// `then` runs between two steps of the session, so it has to be quick.
    #[must_use]
    pub fn when_told(mut self, then: impl FnOnce() + Send + 'static) -> Self {
        self.told = Some(WhenTold(Arc::new(Mutex::new(Some(Box::new(then))))));
        self
    }

    /// Run what [`when_told`](Self::when_told) was given. For the host, and for a plugin's
    /// tests that stand in for it.
    pub fn was_told(&self) {
        let then = self.told.as_ref().and_then(|told| {
            let mut then = told.0.lock().unwrap_or_else(PoisonError::into_inner);
            then.take()
        });
        if let Some(then) = then {
            then();
        }
    }

    with_fields!(
        with_note => note: Option<String>,
        with_reminder => reminder: Option<String>,
        with_context => context: Option<String>,
        with_quiet => quiet: bool,
    );
}

/// A change a hook returns for the request about to be sent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ModelRequestPatch {
    pub request: ModelRequest,
}

impl ModelRequestPatch {
    #[must_use]
    pub fn new(request: ModelRequest) -> Self {
        Self { request }
    }
}

/// A change a hook returns for the call about to run. The call id is not part
/// of the patch: it has to be the one the reply asked with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ToolBeforePatch {
    pub args: BashArgs,
}

impl ToolBeforePatch {
    #[must_use]
    pub fn new(args: BashArgs) -> Self {
        Self { args }
    }
}

/// A change a hook returns for the output the model reads. The host applies it
/// through [`BashOutput::set_text`], keeping the counts honest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ToolAfterPatch {
    pub text: String,
    /// What this hook records about the result. The host adds them to what
    /// earlier hooks recorded, names each with this hook's plugin, redacts the
    /// strings in its data, and keeps no more than 16 KiB of them for one call.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub annotations: Vec<OutputAnnotation>,
}

impl ToolAfterPatch {
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            annotations: Vec::new(),
        }
    }

    #[must_use]
    pub fn with_annotation(mut self, annotation: OutputAnnotation) -> Self {
        self.annotations.push(annotation);
        self
    }
}

/// One answer at [`HookPoint::SessionStart`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum SessionStartAnswer {
    /// Carry on.
    Continue,
}

/// One answer at [`HookPoint::SessionEnd`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum SessionEndAnswer {
    /// Carry on.
    Continue,
}

/// One answer at [`HookPoint::TurnStart`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum TurnStartAnswer {
    /// Carry on with the turn.
    Continue,
    /// End the turn here, without an error.
    Stop {
        /// Why, in the plugin's own words; it is recorded on the turn.
        reason: String,
        /// What the stop was for, which a host decides by.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kind: Option<StopKind>,
        /// How a person can go on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hint: Option<String>,
    },
}

impl TurnStartAnswer {
    /// End the turn.
    #[must_use]
    pub fn stop(reason: impl Into<String>) -> Self {
        Self::Stop {
            reason: reason.into(),
            kind: None,
            hint: None,
        }
    }
    /// End the turn, saying what the stop was for and how to go on.
    #[must_use]
    pub fn stop_for(kind: StopKind, reason: impl Into<String>, hint: impl Into<String>) -> Self {
        Self::Stop {
            reason: reason.into(),
            kind: Some(kind),
            hint: Some(hint.into()),
        }
    }
}

/// One answer at [`HookPoint::TurnEnd`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum TurnEndAnswer {
    /// Carry on.
    Continue,
}

/// One answer at [`HookPoint::UserMessage`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum UserMessageAnswer {
    /// Carry on, optionally replacing the message.
    Continue { patch: Option<UserMessagePatch> },
    /// End the turn here, after committing any patch.
    Stop {
        reason: String,
        patch: Option<UserMessagePatch>,
    },
}

impl UserMessageAnswer {
    /// Carry on without changing the message.
    #[must_use]
    pub fn unchanged() -> Self {
        Self::Continue { patch: None }
    }
    /// Carry on with a changed message.
    #[must_use]
    pub fn changed(input: impl Into<String>) -> Self {
        Self::Continue {
            patch: Some(UserMessagePatch::new(input)),
        }
    }
    /// End the turn without changing the message.
    #[must_use]
    pub fn stop(reason: impl Into<String>) -> Self {
        Self::Stop {
            reason: reason.into(),
            patch: None,
        }
    }
    /// End the turn after changing the message.
    #[must_use]
    pub fn stop_with(reason: impl Into<String>, input: impl Into<String>) -> Self {
        Self::Stop {
            reason: reason.into(),
            patch: Some(UserMessagePatch::new(input)),
        }
    }
}

/// One answer at [`HookPoint::ModelRequest`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum ModelRequestAnswer {
    /// Carry on, optionally replacing the request.
    Continue { patch: Option<ModelRequestPatch> },
    /// End the turn here, after committing any patch.
    Stop {
        reason: String,
        patch: Option<ModelRequestPatch>,
        /// What the stop was for, which a host decides by.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kind: Option<StopKind>,
        /// How a person can go on.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hint: Option<String>,
    },
}

impl ModelRequestAnswer {
    /// Carry on without changing the request.
    #[must_use]
    pub fn unchanged() -> Self {
        Self::Continue { patch: None }
    }
    /// Carry on with a changed request.
    #[must_use]
    pub fn changed(request: ModelRequest) -> Self {
        Self::Continue {
            patch: Some(ModelRequestPatch::new(request)),
        }
    }
    /// End the turn without changing the request.
    #[must_use]
    pub fn stop(reason: impl Into<String>) -> Self {
        Self::Stop {
            reason: reason.into(),
            patch: None,
            kind: None,
            hint: None,
        }
    }
    /// End the turn, saying what the stop was for and how to go on.
    #[must_use]
    pub fn stop_for(kind: StopKind, reason: impl Into<String>, hint: impl Into<String>) -> Self {
        Self::Stop {
            reason: reason.into(),
            patch: None,
            kind: Some(kind),
            hint: Some(hint.into()),
        }
    }
    /// End the turn after changing the request.
    #[must_use]
    pub fn stop_with(reason: impl Into<String>, request: ModelRequest) -> Self {
        Self::Stop {
            reason: reason.into(),
            patch: Some(ModelRequestPatch::new(request)),
            kind: None,
            hint: None,
        }
    }
}

/// One answer at [`HookPoint::ModelResponse`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum ModelResponseAnswer {
    /// Carry on.
    Continue,
}

/// One answer at [`HookPoint::ToolBefore`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum ToolBeforeAnswer {
    /// Let the call run, optionally with rewritten arguments.
    Continue { patch: Option<ToolBeforePatch> },
    /// Refuse the call; the command does not run.
    Deny {
        /// Why, in the plugin's own words; it is what the model reads.
        reason: String,
        patch: Option<ToolBeforePatch>,
    },
}

impl ToolBeforeAnswer {
    /// Let the call run unchanged.
    #[must_use]
    pub fn unchanged() -> Self {
        Self::Continue { patch: None }
    }
    /// Let the call run with changed arguments.
    #[must_use]
    pub fn changed(args: BashArgs) -> Self {
        Self::Continue {
            patch: Some(ToolBeforePatch::new(args)),
        }
    }
    /// Refuse the call.
    #[must_use]
    pub fn deny(reason: impl Into<String>) -> Self {
        Self::Deny {
            reason: reason.into(),
            patch: None,
        }
    }
    /// Refuse the call after changing its arguments.
    #[must_use]
    pub fn deny_with(reason: impl Into<String>, args: BashArgs) -> Self {
        Self::Deny {
            reason: reason.into(),
            patch: Some(ToolBeforePatch::new(args)),
        }
    }
}

/// One answer at [`HookPoint::ToolAfter`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum ToolAfterAnswer {
    /// Carry on, optionally replacing the text the model reads.
    Continue { patch: Option<ToolAfterPatch> },
}

impl ToolAfterAnswer {
    /// Carry on without changing the output.
    #[must_use]
    pub fn unchanged() -> Self {
        Self::Continue { patch: None }
    }
    /// Carry on with changed output text.
    #[must_use]
    pub fn changed(text: impl Into<String>) -> Self {
        Self::Continue {
            patch: Some(ToolAfterPatch::new(text)),
        }
    }
}

/// A hook asked before the first turn: a place to warm clients and reap what a
/// previous process left behind.
#[async_trait]
pub trait SessionStartHook: Send + Sync + 'static {
    /// Id of the plugin that registered the hook, for diagnostics.
    fn phase(&self) -> HookPhase {
        HookPhase::Normal
    }
    /// What a fault in this hook means to the loop.
    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailOpen
    }
    /// Answer the point.
    async fn call(&self, input: SessionStartInput, ctx: &SessionCtx) -> Result<SessionStartAnswer>;
}

/// A hook asked when the session ends.
#[async_trait]
pub trait SessionEndHook: Send + Sync + 'static {
    fn phase(&self) -> HookPhase {
        HookPhase::Normal
    }
    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailOpen
    }
    async fn call(&self, input: SessionEndInput, ctx: &SessionCtx) -> Result<SessionEndAnswer>;
}

/// A hook asked when a turn starts, with the transcript the next request sends.
#[async_trait]
pub trait TurnStartHook: Send + Sync + 'static {
    fn phase(&self) -> HookPhase {
        HookPhase::Normal
    }
    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailClosed
    }
    async fn call(&self, input: TurnStartInput, ctx: &SessionCtx) -> Result<TurnStartAnswer>;
}

/// A hook told that a turn ended, once its end is in the log. The next turn waits for it.
#[async_trait]
pub trait TurnEndHook: Send + Sync + 'static {
    fn phase(&self) -> HookPhase {
        HookPhase::Normal
    }
    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailOpen
    }
    async fn call(&self, input: TurnEndInput, ctx: &SessionCtx) -> Result<TurnEndAnswer>;
}

/// A hook asked before a user message is committed.
#[async_trait]
pub trait UserMessageHook: Send + Sync + 'static {
    fn phase(&self) -> HookPhase {
        HookPhase::Normal
    }
    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailClosed
    }
    async fn call(&self, input: UserMessageInput, ctx: &SessionCtx) -> Result<UserMessageAnswer>;
}

/// A hook asked before a request is encoded and sent.
#[async_trait]
pub trait ModelRequestHook: Send + Sync + 'static {
    fn phase(&self) -> HookPhase {
        HookPhase::Normal
    }
    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailClosed
    }
    async fn call(&self, input: ModelRequestInput, ctx: &SessionCtx) -> Result<ModelRequestAnswer>;
}

/// A hook asked when the model's reply arrives, before its calls run.
#[async_trait]
pub trait ModelResponseHook: Send + Sync + 'static {
    fn phase(&self) -> HookPhase {
        HookPhase::Normal
    }
    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailOpen
    }
    async fn call(
        &self,
        input: ModelResponseInput,
        ctx: &SessionCtx,
    ) -> Result<ModelResponseAnswer>;
}

/// A hook asked before a `bash` call runs.
#[async_trait]
pub trait ToolBeforeHook: Send + Sync + 'static {
    fn phase(&self) -> HookPhase {
        HookPhase::Normal
    }
    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailClosed
    }
    async fn call(&self, input: ToolBeforeInput, ctx: &SessionCtx) -> Result<ToolBeforeAnswer>;
}

/// A hook asked after a `bash` call ran, before its output is recorded.
#[async_trait]
pub trait ToolAfterHook: Send + Sync + 'static {
    fn phase(&self) -> HookPhase {
        HookPhase::Normal
    }
    fn fault_policy(&self) -> FaultPolicy {
        FaultPolicy::FailOpen
    }
    async fn call(&self, input: ToolAfterInput, ctx: &SessionCtx) -> Result<ToolAfterAnswer>;
}

/// What a [`ConfiguredHook`] is given besides the event.
///
/// A handler can run where no session is open, as when `servo worktree rm` removes a
/// worktree, so this has only what is there in both cases.
#[derive(Clone)]
#[non_exhaustive]
pub struct HandlerCtx {
    session: Option<SessionId>,
    cwd: PathBuf,
    redactor: Option<Scrubber>,
    confinement: Option<Confinement>,
}

impl HandlerCtx {
    /// A context in `cwd`, with no session, that scrubs nothing.
    #[must_use]
    pub fn new(cwd: impl Into<PathBuf>) -> Self {
        Self {
            session: None,
            cwd: cwd.into(),
            redactor: None,
            confinement: None,
        }
    }

    /// The same context, whose handlers can start programs as commands of the model run.
    #[must_use]
    pub fn with_confinement(mut self, confinement: Option<Confinement>) -> Self {
        self.confinement = confinement;
        self
    }

    /// What the model's commands run in here. `None` when the host has nothing to give, and
    /// then a program that belongs in it does not run.
    #[must_use]
    pub fn confinement(&self) -> Option<&Confinement> {
        self.confinement.as_ref()
    }

    /// The same context in the session `session`.
    #[must_use]
    pub fn with_session(mut self, session: SessionId) -> Self {
        self.session = Some(session);
        self
    }

    /// The same context, whose text `redactor` scrubs.
    #[must_use]
    pub fn with_redactor(mut self, redactor: RedactFn) -> Self {
        self.redactor = Some(Scrubber(redactor));
        self
    }

    /// The session the handler runs in. `None` outside a session.
    #[must_use]
    pub fn session_id(&self) -> Option<&SessionId> {
        self.session.as_ref()
    }

    /// The directory of the session, or the one the command was run in.
    #[must_use]
    pub fn cwd(&self) -> &Path {
        &self.cwd
    }

    /// `text` with what the host would scrub from it removed. Without a redactor the
    /// text comes back unchanged.
    #[must_use]
    pub fn redact(&self, text: &str) -> String {
        match &self.redactor {
            Some(Scrubber(redact)) => redact(text),
            None => text.to_owned(),
        }
    }
}

impl fmt::Debug for HandlerCtx {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HandlerCtx")
            .field("session_id", &self.session)
            .field("cwd", &self.cwd)
            .finish_non_exhaustive()
    }
}

/// One user-configured handler, run at the point it names.
///
/// A handler sees a read-only [`HookPayload`] after every plugin hook at the
/// point has let it go on, in configuration order. Unlike a plugin's own gating
/// hooks, a handler fails open: an `Err` or an answer the point cannot carry is
/// reported on `hook.completed` and the handler stays on, while a panic or a
/// timeout turns that one handler off until `/reload`. A failure never allows.
///
/// [`HookPoint::WorktreeRemove`] is also reached outside a session. There is no log
/// there, so what went wrong is told to the person instead.
#[async_trait]
pub trait ConfiguredHook: Send + Sync + 'static {
    /// The point the handler is configured for.
    fn point(&self) -> HookPoint;
    /// `<type>#<index>`, as `hook.completed` names the handler.
    fn handler_id(&self) -> String;
    /// What people and the model know the handler by, such as the name of its script.
    fn name(&self) -> String {
        self.handler_id()
    }
    /// The longest the handler may run; the plugin's `hook_timeout_s` caps it.
    fn timeout(&self) -> Duration;
    /// Answer the point.
    async fn call(&self, payload: HookPayload, ctx: &HandlerCtx) -> Result<HookOutcome>;
}

/// One point's hook and the plugin that registered it.
#[derive(Clone)]
pub struct RegisteredHook {
    plugin: String,
    hook: HookKind,
}

#[derive(Clone)]
enum HookKind {
    SessionStart(Arc<dyn SessionStartHook>),
    SessionEnd(Arc<dyn SessionEndHook>),
    TurnStart(Arc<dyn TurnStartHook>),
    TurnEnd(Arc<dyn TurnEndHook>),
    UserMessage(Arc<dyn UserMessageHook>),
    ModelRequest(Arc<dyn ModelRequestHook>),
    ModelResponse(Arc<dyn ModelResponseHook>),
    ToolBefore(Arc<dyn ToolBeforeHook>),
    ToolAfter(Arc<dyn ToolAfterHook>),
    Configured(Arc<dyn ConfiguredHook>),
}

macro_rules! registered_points {
    ($($trait:ident, $variant:ident, $ctor:ident, $getter:ident, $point:ident);* $(;)?) => {
        impl RegisteredHook {
            $(
                /// Tag a hook with the plugin that registered it.
                #[must_use]
                pub fn $ctor(plugin: impl Into<String>, hook: Arc<dyn $trait>) -> Self {
                    Self { plugin: plugin.into(), hook: HookKind::$variant(hook) }
                }
                /// The hook for this point, when it was registered for it.
                #[must_use]
                pub fn $getter(&self) -> Option<Arc<dyn $trait>> {
                    match &self.hook {
                        HookKind::$variant(hook) => Some(Arc::clone(hook)),
                        _ => None,
                    }
                }
            )*
            /// Which point this hook answers.
            #[must_use]
            pub fn point(&self) -> HookPoint {
                match &self.hook {
                    $(HookKind::$variant(_) => HookPoint::$point,)*
                    HookKind::Configured(hook) => hook.point(),
                }
            }
            /// Where in the point's chain the hook runs.
            #[must_use]
            pub fn phase(&self) -> HookPhase {
                match &self.hook {
                    $(HookKind::$variant(hook) => hook.phase(),)*
                    HookKind::Configured(_) => HookPhase::Last,
                }
            }
            /// What a fault in the hook means to the loop.
            #[must_use]
            pub fn fault_policy(&self) -> FaultPolicy {
                match &self.hook {
                    $(HookKind::$variant(hook) => hook.fault_policy(),)*
                    HookKind::Configured(_) => FaultPolicy::FailOpen,
                }
            }
        }
    };
}

registered_points! {
    SessionStartHook, SessionStart, session_start, session_start_hook, SessionStart;
    SessionEndHook, SessionEnd, session_end, session_end_hook, SessionEnd;
    TurnStartHook, TurnStart, turn_start, turn_start_hook, TurnStart;
    TurnEndHook, TurnEnd, turn_end, turn_end_hook, TurnEnd;
    UserMessageHook, UserMessage, user_message, user_message_hook, UserMessage;
    ModelRequestHook, ModelRequest, model_request, model_request_hook, ModelRequest;
    ModelResponseHook, ModelResponse, model_response, model_response_hook, ModelResponse;
    ToolBeforeHook, ToolBefore, tool_before, tool_before_hook, ToolBefore;
    ToolAfterHook, ToolAfter, tool_after, tool_after_hook, ToolAfter;
}

impl RegisteredHook {
    /// The id of the plugin that registered it.
    #[must_use]
    pub fn plugin(&self) -> &str {
        &self.plugin
    }

    /// Tag a user-configured handler with the plugin that registered it.
    #[must_use]
    pub fn configured(plugin: impl Into<String>, hook: Arc<dyn ConfiguredHook>) -> Self {
        Self {
            plugin: plugin.into(),
            hook: HookKind::Configured(hook),
        }
    }

    /// The configured handler, when this is one.
    #[must_use]
    pub fn configured_hook(&self) -> Option<Arc<dyn ConfiguredHook>> {
        match &self.hook {
            HookKind::Configured(hook) => Some(Arc::clone(hook)),
            _ => None,
        }
    }
}

impl fmt::Debug for RegisteredHook {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RegisteredHook")
            .field("plugin", &self.plugin)
            .field("point", &self.point())
            .field("phase", &self.phase())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests;
