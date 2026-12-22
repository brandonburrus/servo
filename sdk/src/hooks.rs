//! The hook seam: what a plugin is asked at each point of the loop, and what it
//! may answer.
//!
//! A hook is the only place a plugin sees a turn while it is happening, and a
//! configured handler sees the session's lifecycle points as a payload. A plugin
//! hook is called in the session's own task, so it must not block: the point it
//! is asked at is a point the session is waiting on. What a plugin hook may
//! change at each point is the point's own event, and nothing else; what it may
//! answer is listed on [`HookOutcome`]. A configured handler receives a
//! read-only [`HookPayload`] through [`Hook::call_payload`].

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
use serde::{Deserialize, Serialize};
use serde_json::Value;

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
    /// Stop at an operation boundary without ending the turn.
    Block { reason: String },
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

    /// Hand every plugin's context the reentrant hook service.
    pub fn set_hook_runner(&self, runner: Option<Arc<dyn HookRunner>>) {
        *lock(&self.cells.runner) = runner.map(Runner);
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

    /// Record whether the endpoint's last answer refused the request for being
    /// longer than the model's window.
    ///
    /// The host sets it when such a failure ends a turn and clears it once the
    /// next reply has been through the `model.response` hooks, so that hook can
    /// still see the failure the reply recovers from. It is the cheap way for a
    /// hook to read what [`ContextInfo::rejected_for_length`](crate::ContextInfo)
    /// says: the handle's `context` copies the session's whole history.
    pub fn set_rejected_for_length(&self, rejected: bool) {
        self.cells
            .rejected_for_length
            .store(rejected, Ordering::Relaxed);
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

    /// `text` with what the host would scrub from it removed. Without a
    /// redactor the text comes back unchanged.
    #[must_use]
    pub fn redact(&self, text: &str) -> String {
        let redactor = lock(&self.cells.redactor).clone();
        match redactor {
            Some(Scrubber(redact)) => redact(text),
            None => text.to_owned(),
        }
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
    /// Whether the last answer refused the request for its length, shared for
    /// the same reason: it is the session's fact, not any plugin's.
    rejected_for_length: AtomicBool,
    /// The model the session asks, shared for the same reason as the window.
    model: Mutex<Option<ModelRef>>,
    /// The handle a hook may use on its own session, when the host gave one.
    session: Mutex<Option<Arc<dyn SessionHandle>>>,
    /// Reentrant hook and elicitation service, when the host gave one.
    runner: Mutex<Option<Runner>>,
    /// The session's own directory, from which each plugin's is named.
    session_dir: Mutex<Option<PathBuf>>,
    /// Where a plugin's warnings go.
    warner: Mutex<Option<Warner>>,
    /// How the host scrubs text it records.
    redactor: Mutex<Option<Scrubber>>,
    /// Whether the session is closing for good.
    ending: AtomicBool,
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

/// How the host takes a plugin's warning: the plugin's id, then the text.
pub type WarnFn = Arc<dyn Fn(&str, &str) + Send + Sync>;

/// How the host scrubs one piece of text of what the session must not record.
pub type RedactFn = Arc<dyn Fn(&str) -> String + Send + Sync>;

/// The host's scrubber, which has no useful `Debug` of its own.
#[derive(Clone)]
struct Scrubber(RedactFn);

#[derive(Clone)]
struct Runner(Arc<dyn HookRunner>);

impl fmt::Debug for Runner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Runner")
    }
}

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
}

impl HookPayload {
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
    /// Any other point, with an owned serializable payload.
    Observed { payload: &'a HookPayload },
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
            Self::Observed { payload } => payload.point,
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

/// One plugin's answer at one point.
///
/// Called in the session's task, in ascending [`priority`](Hook::priority) order,
/// then by plugin id. Internal hooks run before configured user handlers, and a
/// non-`Continue` internal answer short-circuits the configured pass. A panic or
/// a timeout disables that hook until `/reload`; an internal plugin fault
/// disables the plugin for the rest of the session and records `plugin.error`,
/// while a configured handler's `Err` is fail-open and still reported through
/// `hook.completed`. The session carries on as if the hook had said
/// [`HookOutcome::Continue`].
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

    /// Longest this hook may run, when it needs longer than the host default.
    fn timeout(&self) -> Option<std::time::Duration> {
        None
    }

    /// Whether this hook is a configured user handler, reported per invocation.
    fn configured_handler(&self) -> bool {
        false
    }

    /// The configured handler identity (`<type>#<index>`) when this hook is one.
    fn handler_id(&self) -> Option<String> {
        None
    }

    /// Answer the point from a read-only payload copy.
    ///
    /// Configured handlers receive the event after internal hooks have run and
    /// can see it but never change it.
    async fn call_payload(&self, _payload: &HookPayload, _ctx: &SessionCtx) -> Result<HookOutcome> {
        Ok(HookOutcome::Continue)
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
mod tests {
    use super::*;

    #[test]
    fn state_is_per_plugin_and_outlives_one_hook_call() {
        let state = SessionState::new();
        let mine = state.ctx(&SessionId::from("sess_1"), "/work".as_ref(), "jobs");
        mine.with_state(|count: &mut u32| *count += 1);
        mine.with_state(|count: &mut u32| *count += 1);
        assert_eq!(mine.with_state(|count: &mut u32| *count), 2);

        // The same session, another plugin's view: a fresh value of the same type.
        let theirs = state.ctx(&SessionId::from("sess_1"), "/work".as_ref(), "hello");
        assert_eq!(theirs.with_state(|count: &mut u32| *count), 0);
        assert_eq!(mine.with_state(|count: &mut u32| *count), 2);
    }

    /// The window belongs to the session, not to a plugin: every plugin's context
    /// reads the one value the host last set, and an unset window is unknown.
    #[test]
    fn every_context_reads_the_models_window_the_host_last_set() {
        let state = SessionState::new();
        let id = SessionId::from("sess_1");
        let first = state.ctx(&id, "/work".as_ref(), "context");
        let second = state.ctx(&id, "/work".as_ref(), "compaction");
        assert_eq!(first.context_window(), None);

        state.set_context_window(Some(200_000));
        assert_eq!(first.context_window(), Some(200_000));
        assert_eq!(second.context_window(), Some(200_000));

        state.set_context_window(None);
        assert_eq!(
            first.context_window(),
            None,
            "a switch to an unknown window"
        );
    }

    /// Like the window, the over-limit flag is the session's fact: every
    /// plugin's context reads the one value the host last set.
    #[test]
    fn every_context_reads_whether_the_last_request_was_refused_for_its_length() {
        let state = SessionState::new();
        let id = SessionId::from("sess_1");
        let first = state.ctx(&id, "/work".as_ref(), "context");
        let second = state.ctx(&id, "/work".as_ref(), "compaction");
        assert!(!first.rejected_for_length(), "false until the host says");

        state.set_rejected_for_length(true);
        assert!(first.rejected_for_length());
        assert!(second.rejected_for_length());

        state.set_rejected_for_length(false);
        assert!(!first.rejected_for_length(), "the next reply clears it");
    }

    /// The model belongs to the session too: absent until the host says, replaced
    /// by a switch, and the same for every plugin's context.
    #[test]
    fn every_context_reads_the_model_the_host_last_set() {
        let state = SessionState::new();
        let id = SessionId::from("sess_1");
        let first = state.ctx(&id, "/work".as_ref(), "budgeting");
        let second = state.ctx(&id, "/work".as_ref(), "context");
        assert_eq!(first.model(), None, "unknown until the host says");

        let sonnet = ModelRef {
            provider: "anthropic".to_owned(),
            model: "sonnet".to_owned(),
        };
        state.set_model(Some(sonnet.clone()));
        assert_eq!(first.model(), Some(sonnet));
        assert_eq!(second.model().map(|m| m.model), Some("sonnet".to_owned()));

        let local = ModelRef {
            provider: "local".to_owned(),
            model: "qwen".to_owned(),
        };
        state.set_model(Some(local.clone()));
        assert_eq!(first.model(), Some(local), "a switch replaces it");

        state.set_model(None);
        assert_eq!(second.model(), None, "a switch to no known model");
    }

    /// Redaction belongs to the session: every plugin's context scrubs through what
    /// the host last set, and a host that set nothing leaves the text alone.
    #[test]
    fn a_context_redacts_through_what_the_host_set_and_leaves_text_alone_otherwise() {
        let state = SessionState::new();
        let id = SessionId::from("sess_1");
        let first = state.ctx(&id, "/work".as_ref(), "checkpoints");
        let second = state.ctx(&id, "/work".as_ref(), "jobs");
        assert_eq!(
            first.redact("key sk-live-1"),
            "key sk-live-1",
            "until the host says"
        );

        state.set_redactor(Some(Arc::new(|text: &str| {
            text.replace("sk-live-1", "[redacted]")
        })));
        assert_eq!(first.redact("key sk-live-1"), "key [redacted]");
        assert_eq!(second.redact("key sk-live-1"), "key [redacted]");
        assert_eq!(first.redact("nothing here"), "nothing here");

        state.set_redactor(None);
        assert_eq!(
            first.redact("key sk-live-1"),
            "key sk-live-1",
            "a host that withdraws it"
        );
    }

    /// A plugin's directory is named from the session's, and by the plugin the
    /// context was minted for, so one plugin cannot be handed another's.
    #[test]
    fn a_plugins_directory_is_the_sessions_own_with_the_plugins_id() {
        let state = SessionState::new();
        let id = SessionId::from("sess_1");
        let checkpoints = state.ctx(&id, "/work".as_ref(), "checkpoints");
        assert_eq!(checkpoints.plugin_dir(), None, "until the host says");

        state.set_session_dir(Some(PathBuf::from("/s/sessions/sess_1")));
        assert_eq!(
            checkpoints.plugin_dir(),
            Some(PathBuf::from("/s/sessions/sess_1/plugins/checkpoints"))
        );
        let jobs = state.ctx(&id, "/work".as_ref(), "jobs");
        assert_eq!(
            jobs.plugin_dir(),
            Some(PathBuf::from("/s/sessions/sess_1/plugins/jobs"))
        );

        state.set_session_dir(None);
        assert_eq!(checkpoints.plugin_dir(), None, "a host that withdraws it");
    }

    /// A hook has no handle on a session that did not give it one, and a warning
    /// has nowhere to go until the host says where.
    #[test]
    fn a_context_has_no_session_and_no_warning_channel_until_the_host_sets_them() {
        let state = SessionState::new();
        let ctx = state.ctx(&SessionId::from("sess_1"), "/work".as_ref(), "compaction");
        assert!(ctx.session().is_none());
        ctx.warn("dropped on the floor");

        let heard = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&heard);
        state.set_warner(Arc::new(move |plugin: &str, message: &str| {
            sink.lock().unwrap().push(format!("{plugin}: {message}"));
        }));
        ctx.warn("the window is unknown");
        assert_eq!(
            *heard.lock().unwrap(),
            ["compaction: the window is unknown"],
            "tagged with the plugin the context was minted for"
        );
    }

    struct PanicsOnDefault;

    impl Default for PanicsOnDefault {
        fn default() -> Self {
            panic!("a plugin's default value blew up");
        }
    }

    #[test]
    fn a_panicking_default_does_not_poison_the_session() {
        let state = SessionState::new();
        let ctx = state.ctx(&SessionId::from("sess_1"), "/work".as_ref(), "jobs");
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            ctx.with_state(|_: &mut PanicsOnDefault| ())
        }));
        assert!(panicked.is_err());

        // The shared map was not held while the default ran, so it is still usable.
        ctx.with_state(|count: &mut u32| *count += 1);
        assert_eq!(ctx.with_state(|count: &mut u32| *count), 1);
    }

    #[test]
    fn a_rewritten_output_keeps_its_counts_honest() {
        let mut output = BashOutput {
            call_id: CallId::from("call_1"),
            exit_code: Some(0),
            signal: None,
            timed_out: false,
            interrupted: false,
            duration_ms: 5,
            text: "one\n".to_owned(),
            truncated: false,
            output_path: None,
            output_bytes: 4,
            output_lines: 1,
            binary: false,
        };
        output.set_text("one\ntwo\nthree");
        assert_eq!(output.output_bytes, 13);
        assert_eq!(output.output_lines, 3);

        // A truncated output's counts describe the file, not the tail.
        output.truncated = true;
        output.output_path = Some(PathBuf::from("/s/out.txt"));
        output.set_text("tail");
        assert_eq!(output.output_bytes, 13, "the file still says what it wrote");
        assert_eq!(output.output_lines, 3);

        // A binary output's counts are the command's, and `text` is a description
        // of bytes it never showed, so a rewrite leaves them alone too.
        output.truncated = false;
        output.output_path = None;
        output.binary = true;
        output.set_text("<binary output, 900 bytes>");
        assert_eq!(output.output_bytes, 13, "the bytes are still the command's");
        assert_eq!(output.output_lines, 3);
    }

    #[test]
    fn the_point_is_read_back_from_the_event() {
        let mut input = "hi".to_owned();
        assert_eq!(
            HookEvent::UserMessage { input: &mut input }.point(),
            HookPoint::UserMessage
        );
        let mut call = BashCall {
            args: BashArgs {
                command: "ls".to_owned(),
                description: "list".to_owned(),
                dir: None,
                timeout: None,
            },
            call_id: CallId::from("call_1"),
        };
        assert_eq!(
            HookEvent::ToolBefore { call: &mut call }.point(),
            HookPoint::ToolBefore
        );
    }
    /// Every configurable point's payload has a fixed wire name and fixed field
    /// names: a handler reads these keys, so renaming one breaks every hook.
    #[test]
    fn configured_payloads_are_pinned_on_the_wire() {
        let payload = |point, fill: &dyn Fn(&mut HookPayload)| {
            let mut payload = HookPayload::new(point);
            payload.session_id = Some("sess_1".to_owned());
            payload.cwd = Some("/work".to_owned());
            fill(&mut payload);
            payload
        };
        let payloads = vec![
            payload(HookPoint::Headless, &|p| {
                p.approval_policy = Some("always".to_owned());
                p.depth = Some(1);
            }),
            payload(HookPoint::InstructionsLoaded, &|p| {
                p.trigger = Some("startup".to_owned());
                p.contribution = Some("instructions".to_owned());
                p.kind = Some("context_file".to_owned());
                p.path = Some("AGENTS.md".to_owned());
                p.bytes = Some(42);
                p.truncated = Some(false);
            }),
            payload(HookPoint::SessionStart, &|p| {
                p.source = Some("startup".to_owned());
            }),
            payload(HookPoint::SessionEnd, &|p| {
                p.reason = Some("completed".to_owned());
            }),
            payload(HookPoint::UserMessage, &|p| {
                p.prompt = Some("hello".to_owned());
                p.source = Some("user".to_owned());
            }),
            payload(HookPoint::TurnEnd, &|p| {
                p.turn_id = Some("turn_1".to_owned());
                p.reason = Some("completed".to_owned());
            }),
            payload(HookPoint::Interrupt, &|p| {
                p.turn_id = Some("turn_1".to_owned());
                p.source = Some("turn".to_owned());
            }),
            payload(HookPoint::ToolBefore, &|p| {
                p.call_id = Some("call_1".to_owned());
                p.tool_name = Some("bash".to_owned());
                p.tool_input = Some(serde_json::json!({"command": "ls"}));
            }),
            payload(HookPoint::ToolAfter, &|p| {
                p.call_id = Some("call_1".to_owned());
                p.tool_name = Some("bash".to_owned());
                p.tool_input = Some(serde_json::json!({"command": "ls"}));
                p.tool_output = Some(serde_json::json!("out"));
                p.exit_code = Some(0);
                p.timed_out = Some(false);
                p.truncated = Some(false);
            }),
            payload(HookPoint::PreCompaction, &|p| {
                p.trigger = Some("manual".to_owned());
                p.tokens_before = Some(1_200);
            }),
            payload(HookPoint::PostCompaction, &|p| {
                p.trigger = Some("auto".to_owned());
                p.replaced = Some(2);
                p.merged = Some(1);
                p.removed_bytes = Some(100);
                p.summary_bytes = Some(50);
                p.tokens_before = Some(1_200);
                p.prompt_cache = Some(true);
            }),
            payload(HookPoint::PermissionRequest, &|p| {
                p.approval_id = Some("apr_1".to_owned());
                p.call_id = Some("call_1".to_owned());
                p.kind = Some("sandbox.escalation".to_owned());
                p.detail = Some(serde_json::json!({"exit_code": 1}));
                p.offer = Some(serde_json::json!({"write": ["/out"]}));
            }),
            payload(HookPoint::WorktreeCreate, &|p| {
                p.source = Some("manual".to_owned());
                p.name = Some("feature".to_owned());
                p.root = Some("/repo".to_owned());
                p.branch = Some("feature".to_owned());
            }),
            payload(HookPoint::WorktreeRemove, &|p| {
                p.path = Some("/repo/.worktree/feature".to_owned());
                p.root = Some("/repo".to_owned());
                p.branch = Some("feature".to_owned());
            }),
            payload(HookPoint::PreModelSwitch, &|p| {
                p.from = Some(serde_json::json!({"provider": "anthropic", "model": "old"}));
                p.to = Some(serde_json::json!({"provider": "anthropic", "model": "new"}));
                p.reasoning_changed = Some(true);
            }),
            payload(HookPoint::PostModelSwitch, &|p| {
                p.from = Some(serde_json::json!({"provider": "anthropic", "model": "old"}));
                p.to = Some(serde_json::json!({"provider": "anthropic", "model": "new"}));
                p.reasoning_changed = Some(false);
            }),
            payload(HookPoint::McpElicitation, &|p| {
                p.server = Some("fixture".to_owned());
                p.request_id = Some("answer".to_owned());
                p.mode = Some("form".to_owned());
                p.message = Some("Need your name".to_owned());
                p.requested_schema = Some(serde_json::json!({"type": "object"}));
            }),
            payload(HookPoint::McpElicitationResult, &|p| {
                p.server = Some("fixture".to_owned());
                p.request_id = Some("answer".to_owned());
                p.mode = Some("form".to_owned());
                p.action = Some("accept".to_owned());
                p.source = Some("user".to_owned());
                p.accepted_fields = Some(vec!["name".to_owned()]);
            }),
        ];
        let json = serde_json::to_string_pretty(&payloads).expect("the payloads serialize");
        insta::assert_snapshot!(json);
    }
}
