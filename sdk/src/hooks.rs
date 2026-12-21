//! The hook seam: what a plugin is asked at each point of the loop, and what it
//! may answer.
//!
//! A hook is the only place a plugin sees a turn while it is happening. It is
//! called in the turn's own task, so it must not block: the point it is asked at
//! is a point the turn is waiting on. What it may change at each point is the
//! point's own event, and nothing else; what it may stop is listed on
//! [`HookOutcome`].

use std::any::{Any, TypeId};
use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::protocol::{
    BashArgs, CallId, HookPoint, Message, ModelReply, ModelRequest, SessionId, SessionInfo, TurnId,
};
use async_trait::async_trait;

use crate::Result;
use crate::session::{PLUGIN_STATE_DIR, SessionHandle};

/// The provider and model a session is asking, as the config names them.
///
/// The pair is what a price table is keyed by, so a plugin that prices a request
/// looks the table up with exactly these two strings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelRef {
    /// The provider id, as `providers.<id>` in the config.
    pub provider: String,
    /// The model id the provider is asked for.
    pub model: String,
}

/// One plugin's answer to one point of the loop.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum HookOutcome {
    /// Nothing to say: the loop carries on, with whatever the hook changed.
    #[default]
    Continue,
    /// End the turn here, without an error. Only a point in a turn can be stopped.
    Stop {
        /// Why, in the plugin's own words; it is recorded on the turn.
        reason: String,
    },
    /// Refuse the tool call about to run. Only [`HookPoint::ToolBefore`] may deny.
    Deny {
        /// Why, in the plugin's own words; it is what the model reads.
        reason: String,
    },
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
        matches!(self, Self::Deny { .. })
    }
}

/// A `bash` call, as a [`HookPoint::ToolBefore`] hook sees it and may change.
#[derive(Clone, Debug, PartialEq, Eq)]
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

/// What a command produced, as a [`HookPoint::ToolAfter`] hook sees it.
///
/// `text` is what the model is told the command output. Changing it changes the
/// record only for a command whose output was kept inline: a command whose output
/// went to a file has `truncated` set, and the file, the byte count, and the line
/// count all still describe what the command actually wrote.
#[derive(Clone, Debug, PartialEq, Eq)]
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
        }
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

/// The state one session's plugins keep, and the only source of the contexts they
/// are handed.
///
/// The host holds this and mints one context per hook, tagged with the plugin the
/// hook was registered under. A plugin is given the context and never this, and a
/// context cannot be re-tagged: [`SessionCtx::with_state`] therefore reaches the
/// entries of the plugin the host named and no other, whatever the plugin does.
#[derive(Clone, Debug, Default)]
pub struct SessionState {
    cells: Arc<StateMap>,
}

impl SessionState {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Hand every plugin's context a handle on the session the hooks run in.
    ///
    /// It is the same handle a command running in that session is given, so a hook
    /// can start a child or edit the context the way a command can. A host that has
    /// no such handle never sets one, and [`SessionCtx::session`] answers `None`.
    pub fn set_session_handle(&self, session: Option<Arc<dyn SessionHandle>>) {
        *lock(&self.cells.session) = session;
    }

    /// Record the session's own directory in the store, or that the host has none
    /// to give.
    ///
    /// The host sets it once, when it builds the chain, so a hook reads where its
    /// plugin keeps this session's state through [`SessionCtx::plugin_dir`].
    pub fn set_session_dir(&self, dir: Option<PathBuf>) {
        *lock(&self.cells.session_dir) = dir;
    }

    /// Say where a plugin's warnings go: called with the plugin's id and the text.
    pub fn set_warner(&self, warner: WarnFn) {
        *lock(&self.cells.warner) = Some(Warner(warner));
    }

    /// Say how the host scrubs text it is about to record, or that it does not.
    ///
    /// The host sets it when the session gets its redaction boundary and again when
    /// a reload replaces the boundary, so [`SessionCtx::redact`] always uses the one
    /// the session records with.
    pub fn set_redactor(&self, redactor: Option<RedactFn>) {
        *lock(&self.cells.redactor) = redactor.map(Scrubber);
    }

    /// Record the context window of the model the session asks now, in tokens,
    /// or that it is unknown.
    ///
    /// The host sets it at start and again when a model switch or a reload changes
    /// it, so a hook reads what the next request will be measured against.
    pub fn set_context_window(&self, tokens: Option<u64>) {
        // A window of zero is no window: the config refuses one, so zero is free to
        // mean unknown.
        self.cells
            .context_window
            .store(tokens.unwrap_or(0), Ordering::Relaxed);
    }

    /// Record whether the session is closing for good, so a `SessionEnd`
    /// hook that is also called when a reload removes its plugin can tell the
    /// two apart.
    pub fn set_ending(&self, ending: bool) {
        self.cells.ending.store(ending, Ordering::Release);
    }

    /// Record the model the session asks now, or that it is not known yet.
    ///
    /// The host sets it at start and again when a model switch changes it, so a
    /// hook reads the model the next request goes to.
    pub fn set_model(&self, model: Option<ModelRef>) {
        *lock(&self.cells.model) = model;
    }

    /// The context `plugin` is handed for this session.
    ///
    /// The host calls this before every hook, so a plugin that is handed a context
    /// twice sees what it left.
    #[must_use]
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

    /// The context window of the model the session asks, in tokens, when the
    /// config states it.
    #[must_use]
    pub fn context_window(&self) -> Option<u64> {
        Some(self.state.context_window.load(Ordering::Relaxed)).filter(|tokens| *tokens > 0)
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
        let redactor = lock(&self.state.redactor).clone();
        match redactor {
            Some(Scrubber(redact)) => redact(text),
            None => text.to_owned(),
        }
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

    /// The provider and model the session asks, when the host has said.
    #[must_use]
    pub fn model(&self) -> Option<ModelRef> {
        lock(&self.state.model).clone()
    }

    /// The session the hooks run in, as a command running there would hold it.
    ///
    /// Absent when the host has no handle to give. A hook runs in the session's own
    /// turn, so [`ask`](SessionHandle::ask) and the driving calls are refused for the
    /// same reason a command's are; `spawn`, `context`, and `edit_context` work.
    #[must_use]
    pub fn session(&self) -> Option<Arc<dyn SessionHandle>> {
        lock(&self.state.session).clone()
    }

    /// Tell the person something about this plugin's work, as a `warning` the log
    /// records. Dropped when the host has nowhere to put it.
    pub fn warn(&self, message: &str) {
        let warner = lock(&self.state.warner).clone();
        if let Some(warner) = warner {
            (warner.0)(&self.plugin, message);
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
    /// The model's context window, shared by every plugin because it is the
    /// session's fact and not any plugin's. Zero is unknown.
    context_window: AtomicU64,
    /// The model the session asks, shared for the same reason as the window.
    model: Mutex<Option<ModelRef>>,
    /// The handle a hook may use on its own session, when the host gave one.
    session: Mutex<Option<Arc<dyn SessionHandle>>>,
    /// The session's own directory, from which each plugin's is named.
    session_dir: Mutex<Option<PathBuf>>,
    /// Where a plugin's warnings go.
    warner: Mutex<Option<Warner>>,
    /// How the host scrubs text it records.
    redactor: Mutex<Option<Scrubber>>,
    /// Whether the session is closing for good.
    ending: AtomicBool,
}

/// How the host takes a plugin's warning: the plugin's id, then the text.
pub type WarnFn = Arc<dyn Fn(&str, &str) + Send + Sync>;

/// How the host scrubs one piece of text of what the session must not record.
pub type RedactFn = Arc<dyn Fn(&str) -> String + Send + Sync>;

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

/// The point of the loop a hook is being asked at, and what it may change there.
///
/// One point is one variant. The borrows are the turn's own: a variant that hands
/// out `&mut` is the point's permission to change that thing, and a variant that
/// hands out `&` cannot change it at all.
#[non_exhaustive]
pub enum HookEvent<'a> {
    /// The session is about to run its first turn.
    SessionStart { session: &'a SessionInfo },
    /// The session is over.
    SessionEnd {
        session: &'a SessionInfo,
        reason: EndReason,
    },
    /// A turn is starting, with the transcript the next request would send.
    ///
    /// That is the whole of what a live session holds: everything else a reader of
    /// the log can see is derived from it, and a session does not re-derive it every
    /// turn. A hook that needs the log's own view asks for a snapshot through the
    /// session API when there is one.
    TurnStart {
        turn: &'a TurnId,
        messages: &'a [Message],
    },
    /// The input about to be committed as a user message: the one that opens the
    /// turn, or one steered into it while it runs.
    UserMessage { input: &'a mut String },
    /// The request about to be encoded and sent.
    ModelRequest { request: &'a mut ModelRequest },
    /// The reply that came back, before its calls run. It is read-only: a reply is
    /// what the model said, and a plugin that changed it would be putting words in
    /// the model's mouth in the transcript.
    ModelResponse { reply: &'a ModelReply },
    /// A `bash` call that is about to run.
    ToolBefore { call: &'a mut BashCall },
    /// What a `bash` call produced, before it is recorded.
    ToolAfter { output: &'a mut BashOutput },
}

impl HookEvent<'_> {
    /// Which point this is.
    ///
    /// A hook registered for one point uses it to say so; a hook registered for
    /// several branches on it.
    #[must_use]
    pub fn point(&self) -> HookPoint {
        match self {
            Self::SessionStart { .. } => HookPoint::SessionStart,
            Self::SessionEnd { .. } => HookPoint::SessionEnd,
            Self::TurnStart { .. } => HookPoint::TurnStart,
            Self::UserMessage { .. } => HookPoint::UserMessage,
            Self::ModelRequest { .. } => HookPoint::ModelRequest,
            Self::ModelResponse { .. } => HookPoint::ModelResponse,
            Self::ToolBefore { .. } => HookPoint::ToolBefore,
            Self::ToolAfter { .. } => HookPoint::ToolAfter,
        }
    }
}

impl fmt::Debug for HookEvent<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("HookEvent").field(&self.point()).finish()
    }
}

/// Why a session ended, as [`HookPoint::SessionEnd`] reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

/// One plugin's answer at one point.
///
/// Called in the turn's task, in ascending [`priority`](Hook::priority) order,
/// then by plugin id. A hook writes to a scratch copy of the event; the host
/// commits its changes only when it returns an honourable answer (`Continue`,
/// `Stop` where allowed, or `Deny` at `ToolBefore`). An error, panic, timeout,
/// invalid answer, or cancellation discards the copy and follows
/// [`fault_policy`](Hook::fault_policy): enforcement fails closed, while an
/// observer fails open and is turned off for the rest of the session.
#[async_trait]
pub trait Hook: Send + Sync + 'static {
    /// Which point this hook is for.
    fn point(&self) -> HookPoint;

    /// Where in the point's chain it runs: lower first.
    ///
    /// Two hooks of one plugin order by this and nothing else, so a plugin that
    /// both rewrites a call and checks it can say which happens first.
    fn priority(&self) -> i32 {
        0
    }

    /// What a fault in this hook means to the loop.
    ///
    /// The default treats a hook on a point that can end the action as
    /// enforcement and fails closed; observers at read-only points fail open. A
    /// hook on a gating point that only observes or records state overrides this
    /// to [`FaultPolicy::FailOpen`].
    fn fault_policy(&self) -> FaultPolicy {
        match self.point() {
            HookPoint::TurnStart
            | HookPoint::UserMessage
            | HookPoint::ModelRequest
            | HookPoint::ToolBefore => FaultPolicy::FailClosed,
            _ => FaultPolicy::FailOpen,
        }
    }

    /// Answer the point, and change what the point allows changing.
    async fn call(&self, event: &mut HookEvent<'_>, ctx: &SessionCtx) -> Result<HookOutcome>;
}

/// A [`Hook`] and the plugin that registered it.
#[derive(Clone)]
pub struct RegisteredHook {
    plugin: String,
    hook: Arc<dyn Hook>,
}

impl RegisteredHook {
    /// A hook, tagged with the plugin that registered it.
    #[must_use]
    pub fn new(plugin: impl Into<String>, hook: Arc<dyn Hook>) -> Self {
        Self {
            plugin: plugin.into(),
            hook,
        }
    }

    /// The id of the plugin that registered it.
    #[must_use]
    pub fn plugin(&self) -> &str {
        &self.plugin
    }

    /// The hook itself.
    #[must_use]
    pub fn hook(&self) -> Arc<dyn Hook> {
        Arc::clone(&self.hook)
    }
}

impl fmt::Debug for RegisteredHook {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RegisteredHook")
            .field("plugin", &self.plugin)
            .field("point", &self.hook.point())
            .field("priority", &self.hook.priority())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests;
